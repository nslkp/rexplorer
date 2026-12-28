//! Sounds and videos, decoded and played by Windows itself.
//!
//! [`probe`], [`waveform`] and [`tags`] read the disk: call them away from the interface thread. A
//! [`Player`] works on its own threads, and answers at once.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11Multithread,
};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioClock, IAudioRenderClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eMultimedia, eRender,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType, IMFSample,
    IMFSourceReader, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_VIDEO_ROTATION, MF_PD_DURATION,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_CONSTANTS, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION, MFAudioFormat_Float,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFCreateWaveFormatExFromMFMediaType, MFMediaType_Audio, MFMediaType_Video, MFSTARTUP_LITE,
    MFShutdown, MFStartup, MFVideoFormat_RGB32,
};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_Author, PKEY_Music_AlbumTitle, PKEY_Music_DisplayArtist, PKEY_Title,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::IShellItem2;
use windows::core::{GUID, Interface, PCWSTR, Result};

use crate::desktop::apps::shell_item;
use crate::desktop::{take_com_string, to_wide_null, with_com};

/// Sound given in advance to the sound card.
const BUFFER: Duration = Duration::from_millis(200);
/// Pause of the threads between two looks at what is left to play.
const PACE: Duration = Duration::from_millis(12);
/// A picture this late is skipped.
const LATE: Duration = Duration::from_millis(80);

/// What a file holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Media {
    pub duration: Duration,
    pub has_sound: bool,
    /// Size of the pictures, as they are shown.
    pub video: Option<(u32, u32)>,
}

/// Who made a sound or a video. Empty when the file does not tell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
}

/// Picture of a video. The fourth byte of each pixel means nothing.
#[derive(Debug, Clone)]
pub struct Frame {
    /// Different for every picture.
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub bgrx: Arc<Vec<u8>>,
}

/// Where a [`Player`] is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct State {
    pub position: Duration,
    pub duration: Duration,
    pub is_playing: bool,
}

// Windows ----------------------------------------------------------------------------------------

/// Media engine of Windows, ready on the current thread.
struct Session {
    has_com: bool,
}

impl Session {
    fn enter() -> Result<Self> {
        // SAFETY: Both calls are balanced below, on the same thread.
        unsafe {
            let has_com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let session = Self { has_com };
            if let Err(err) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                if session.has_com {
                    CoUninitialize();
                }
                std::mem::forget(session);
                return Err(err);
            }
            Ok(session)
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: Balances `enter`.
        unsafe {
            let _ = MFShutdown();
            if self.has_com {
                CoUninitialize();
            }
        }
    }
}

const fn stream(index: MF_SOURCE_READER_CONSTANTS) -> u32 {
    index.0.cast_unsigned()
}

const SOUND: u32 = stream(MF_SOURCE_READER_FIRST_AUDIO_STREAM);
const PICTURES: u32 = stream(MF_SOURCE_READER_FIRST_VIDEO_STREAM);

/// Reader of one stream of a file, already decoded.
struct Reader {
    source: IMFSourceReader,
    stream: u32,
}

/// Decoded data and when it is meant to be played.
struct Sample {
    data: IMFSample,
    time: Duration,
}

impl Reader {
    fn open(path: &Path, stream: u32, graphics: Option<&IMFDXGIDeviceManager>) -> Result<Self> {
        let path = to_wide_null(&path.to_string_lossy());
        // SAFETY: `path` is NUL-terminated and every object is alive.
        unsafe {
            let mut attributes: Option<IMFAttributes> = None;
            MFCreateAttributes(&raw mut attributes, 3)?;
            if let Some(attributes) = &attributes
                && stream == PICTURES
            {
                attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
                if let Some(graphics) = graphics {
                    attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, graphics)?;
                    attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                }
            }
            let source = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), attributes.as_ref())?;
            source.SetStreamSelection(self::stream(MF_SOURCE_READER_ALL_STREAMS), false)?;
            source.SetStreamSelection(stream, true)?;
            Ok(Self { source, stream })
        }
    }

    /// Sound of `path`, as floating point samples.
    fn sound(path: &Path) -> Result<Self> {
        let reader = Self::open(path, SOUND, None)?;
        // SAFETY: Every object is alive.
        unsafe {
            let kind = media_type(&MFMediaType_Audio, &MFAudioFormat_Float)?;
            reader.source.SetCurrentMediaType(SOUND, None, &kind)?;
        }
        Ok(reader)
    }

    /// Pictures of `path`, no larger than `largest` on each side.
    fn pictures(
        path: &Path,
        largest: u32,
        graphics: Option<&IMFDXGIDeviceManager>,
    ) -> Result<Self> {
        let reader = Self::open(path, PICTURES, graphics)?;
        // SAFETY: Every object is alive.
        unsafe {
            let native = reader.source.GetNativeMediaType(PICTURES, 0)?;
            let (width, height) = shown_size(&native)?;
            let (width, height) = fit(width, height, largest);
            let kind = media_type(&MFMediaType_Video, &MFVideoFormat_RGB32)?;
            kind.SetUINT64(
                &MF_MT_FRAME_SIZE,
                u64::from(width) << 32 | u64::from(height),
            )?;
            reader.source.SetCurrentMediaType(PICTURES, None, &kind)?;
        }
        Ok(reader)
    }

    fn duration(&self) -> Duration {
        // SAFETY: Reads one attribute of a live object.
        unsafe {
            self.source
                .GetPresentationAttribute(stream(MF_SOURCE_READER_MEDIASOURCE), &MF_PD_DURATION)
        }
        .ok()
        .and_then(|value| u64::try_from(&value).ok())
        .map_or(Duration::ZERO, from_ticks)
    }

    fn seek(&self, to: Duration) -> Result<()> {
        let ticks = i64::try_from(to.as_nanos() / 100).unwrap_or(i64::MAX);
        // SAFETY: The null format means a time in ticks, which the variant holds.
        unsafe {
            self.source
                .SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(ticks))
        }
    }

    /// Next data, or `None` at the end of the file.
    fn next(&self) -> Result<Option<Sample>> {
        let end = (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0).cast_unsigned();
        loop {
            let (mut flags, mut time, mut data) = (0_u32, 0_i64, None);
            // SAFETY: Every pointer is valid during the call.
            unsafe {
                self.source.ReadSample(
                    self.stream,
                    0,
                    None,
                    Some(&raw mut flags),
                    Some(&raw mut time),
                    Some(&raw mut data),
                )?;
            }
            if let Some(data) = data {
                let time = from_ticks(u64::try_from(time).unwrap_or_default());
                return Ok(Some(Sample { data, time }));
            }
            if flags & end != 0 {
                return Ok(None);
            }
        }
    }
}

fn from_ticks(ticks: u64) -> Duration {
    Duration::from_micros(ticks / 10)
}

unsafe fn media_type(major: &GUID, sub: &GUID) -> Result<IMFMediaType> {
    // SAFETY: The caller entered a `Session`.
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        kind.SetGUID(&MF_MT_SUBTYPE, sub)?;
        Ok(kind)
    }
}

/// Size of the pictures once upright: phones film sideways and note by how much.
fn shown_size(native: &IMFMediaType) -> Result<(u32, u32)> {
    // SAFETY: Reads attributes of a live object.
    let (size, rotation) = unsafe {
        (
            native.GetUINT64(&MF_MT_FRAME_SIZE)?,
            native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or_default(),
        )
    };
    let width = u32::try_from(size >> 32).unwrap_or_default();
    let height = u32::try_from(size & 0xFFFF_FFFF).unwrap_or_default();
    Ok(if rotation % 180 == 90 {
        (height, width)
    } else {
        (width, height)
    })
}

/// Largest size with the same shape, in even numbers as video likes them.
fn fit(width: u32, height: u32, largest: u32) -> (u32, u32) {
    let (width, height) = (width.max(2), height.max(2));
    let longest = width.max(height);
    let scale = |side: u32| {
        let side = if longest > largest {
            u64::from(side) * u64::from(largest) / u64::from(longest)
        } else {
            u64::from(side)
        };
        (u32::try_from(side).unwrap_or(largest) & !1).max(2)
    };
    (scale(width), scale(height))
}

/// Lets the graphics card decode the videos.
fn graphics() -> Result<IMFDXGIDeviceManager> {
    // SAFETY: Every pointer is valid during its call, and each object is checked before its use.
    unsafe {
        let mut device: Option<ID3D11Device> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            None,
        )?;
        let device = device.ok_or_else(windows::core::Error::empty)?;
        // The decoder uses it from its own threads.
        let _ = device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager)?;
        let manager: IMFDXGIDeviceManager = manager.ok_or_else(windows::core::Error::empty)?;
        manager.ResetDevice(&device, token)?;
        Ok(manager)
    }
}

/// Gives the bytes of `buffer` to `read`.
fn with_bytes<T>(buffer: &IMFMediaBuffer, read: impl FnOnce(&[u8]) -> T) -> Result<T> {
    let (mut data, mut len) = (std::ptr::null_mut(), 0_u32);
    // SAFETY: Between `Lock` and `Unlock`, `data` points to `len` readable bytes.
    unsafe {
        buffer.Lock(&raw mut data, None, Some(&raw mut len))?;
        let bytes = if data.is_null() {
            &[]
        } else {
            std::slice::from_raw_parts(data, len as usize)
        };
        let result = read(bytes);
        buffer.Unlock()?;
        Ok(result)
    }
}

/// Appends the sound of `sample` to `sound`.
fn append_sound(sample: &Sample, sound: &mut Vec<f32>) -> Result<()> {
    // SAFETY: The sample is alive.
    let buffer = unsafe { sample.data.ConvertToContiguousBuffer()? };
    with_bytes(&buffer, |bytes| {
        let values = bytes.as_chunks::<4>().0;
        sound.extend(values.iter().map(|value| f32::from_le_bytes(*value)));
    })
}

// Reading ----------------------------------------------------------------------------------------

/// What `path` holds, or `None` when Windows cannot play it.
#[must_use]
pub fn probe(path: &Path) -> Option<Media> {
    let _session = Session::enter().ok()?;
    let sound = Reader::sound(path).ok();
    let pictures = Reader::pictures(path, 256, None).ok();
    let video = pictures.as_ref().and_then(|reader| {
        // SAFETY: Reads the type of a live object.
        let native = unsafe { reader.source.GetNativeMediaType(PICTURES, 0) }.ok()?;
        shown_size(&native).ok()
    });
    let duration = sound.as_ref().or(pictures.as_ref())?.duration();
    Some(Media {
        duration,
        has_sound: sound.is_some(),
        video,
    })
}

#[must_use]
pub fn tags(path: &Path) -> Tags {
    with_com(|| {
        let Ok(item) = shell_item::<IShellItem2>(&path.to_string_lossy()) else {
            return Tags::default();
        };
        let read = |key| {
            // SAFETY: Reads one property of a live item; the string is then owned here.
            unsafe { item.GetString(key) }.map_or_else(|_| String::new(), take_com_string)
        };
        let mut artist = read(&PKEY_Music_DisplayArtist);
        if artist.is_empty() {
            artist = read(&PKEY_Author);
        }
        Tags {
            title: read(&PKEY_Title),
            artist,
            album: read(&PKEY_Music_AlbumTitle),
        }
    })
}

/// Loudness of a sound along its `duration`, in `count` parts from 0 to 1. `go_on` is asked now and
/// then whether the result is still wanted.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // Only drawn.
pub fn waveform(
    path: &Path,
    duration: Duration,
    count: usize,
    go_on: impl Fn() -> bool,
) -> Option<Vec<f32>> {
    let _session = Session::enter().ok()?;
    let reader = Reader::sound(path).ok()?;
    let mut parts = vec![(0.0_f32, 0_u32); count];
    let mut sound = Vec::new();
    while let Some(sample) = reader.next().ok()? {
        if !go_on() {
            return None;
        }
        let place = sample.time.as_secs_f32() / duration.as_secs_f32().max(0.001) * count as f32;
        let part = &mut parts[(place as usize).min(count - 1)];
        sound.clear();
        append_sound(&sample, &mut sound).ok()?;
        part.0 += sound.iter().map(|value| value * value).sum::<f32>();
        part.1 += u32::try_from(sound.len()).unwrap_or_default();
    }
    let levels: Vec<f32> = parts
        .iter()
        .map(|(sum, len)| (sum / (*len).max(1) as f32).sqrt())
        .collect();
    let loudest = levels.iter().copied().fold(0.0001, f32::max);
    // The ear hears quiet parts louder than their numbers say.
    Some(
        levels
            .iter()
            .map(|level| (level / loudest).powf(0.7))
            .collect(),
    )
}

// Playing ----------------------------------------------------------------------------------------

/// Time of the sound, that the pictures follow.
#[derive(Debug, Clone, Copy)]
struct Clock {
    at: Duration,
    /// Since when it runs; it is stopped otherwise.
    since: Option<Instant>,
}

impl Clock {
    fn now(self) -> Duration {
        self.at + self.since.map_or(Duration::ZERO, |since| since.elapsed())
    }
}

struct Control {
    clock: Clock,
    duration: Duration,
    is_playing: bool,
    volume: f32,
    /// Changes at each jump to another time.
    jump: u64,
    target: Duration,
    /// The sound card sets the clock, once it really plays.
    sound_leads: bool,
    is_closed: bool,
    frame: Option<Frame>,
}

struct Shared {
    control: Mutex<Control>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait(&self, control: MutexGuard<'_, Control>, at_most: Duration) {
        drop(self.changed.wait_timeout(control, at_most));
    }
}

/// Plays one file. Dropping it stops everything.
pub struct Player {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player").finish_non_exhaustive()
    }
}

impl Player {
    /// Opens `path`, described by `media`, stopped at its beginning. Pictures are no larger than
    /// `largest` on each side.
    #[must_use]
    pub fn new(path: &Path, media: Media, volume: f32, largest: u32) -> Self {
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                clock: Clock {
                    at: Duration::ZERO,
                    since: None,
                },
                duration: media.duration,
                is_playing: false,
                volume,
                jump: 1,
                target: Duration::ZERO,
                sound_leads: media.has_sound,
                is_closed: false,
                frame: None,
            }),
            changed: Condvar::new(),
        });
        if media.has_sound {
            let (shared, path) = (Arc::clone(&shared), path.to_path_buf());
            thread::spawn(move || {
                if let Err(err) = play_sound(&shared, &path) {
                    tracing::warn!(%err, "The sound stopped");
                }
                // The pictures go on without it.
                let mut control = shared.lock();
                control.sound_leads = false;
                if control.is_playing && control.clock.since.is_none() {
                    control.clock.since = Some(Instant::now());
                }
            });
        }
        if media.video.is_some() {
            let (shared, path) = (Arc::clone(&shared), path.to_path_buf());
            thread::spawn(move || {
                if let Err(err) = play_pictures(&shared, &path, largest) {
                    tracing::warn!(%err, "The video stopped");
                }
            });
        }
        Self { shared }
    }

    #[must_use]
    pub fn state(&self) -> State {
        let mut control = self.shared.lock();
        let mut position = control.clock.now();
        if control.duration > Duration::ZERO && position >= control.duration {
            position = control.duration;
            if control.is_playing {
                control.is_playing = false;
                control.clock = Clock {
                    at: position,
                    since: None,
                };
                self.shared.changed.notify_all();
            }
        }
        State {
            position,
            duration: control.duration,
            is_playing: control.is_playing,
        }
    }

    /// Plays, from the beginning if it was over.
    pub fn play(&self) {
        let state = self.state();
        if state.duration > Duration::ZERO && state.position >= state.duration {
            self.seek(Duration::ZERO);
        }
        let mut control = self.shared.lock();
        control.is_playing = true;
        if !control.sound_leads && control.clock.since.is_none() {
            control.clock.since = Some(Instant::now());
        }
        self.shared.changed.notify_all();
    }

    pub fn pause(&self) {
        let mut control = self.shared.lock();
        control.is_playing = false;
        control.clock = Clock {
            at: control.clock.now(),
            since: None,
        };
        self.shared.changed.notify_all();
    }

    pub fn seek(&self, to: Duration) {
        let mut control = self.shared.lock();
        let to = to.min(control.duration);
        control.jump += 1;
        control.target = to;
        control.clock = Clock {
            at: to,
            since: (control.is_playing && !control.sound_leads).then(Instant::now),
        };
        self.shared.changed.notify_all();
    }

    /// Loudness, from 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        self.shared.lock().volume = volume.clamp(0.0, 1.0);
    }

    /// Picture to show now, if this is a video.
    #[must_use]
    pub fn frame(&self) -> Option<Frame> {
        self.shared.lock().frame.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.lock().is_closed = true;
        self.shared.changed.notify_all();
    }
}

/// Sound card, ready to receive samples.
struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: IAudioClock,
    /// Samples it can hold, for each channel.
    capacity: u32,
    is_running: bool,
}

impl Output {
    fn open(kind: &IMFMediaType) -> Result<Self> {
        // SAFETY: Every object is alive, and the format is freed once the client has copied it.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mut format: *mut WAVEFORMATEX = std::ptr::null_mut();
            MFCreateWaveFormatExFromMFMediaType(kind, &raw mut format, None, 0)?;
            let ready = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                i64::try_from(BUFFER.as_nanos() / 100).unwrap_or_default(),
                0,
                format,
                None,
            );
            CoTaskMemFree(Some(format.cast_const().cast()));
            ready?;
            Ok(Self {
                render: client.GetService()?,
                clock: client.GetService()?,
                capacity: client.GetBufferSize()?,
                client,
                is_running: false,
            })
        }
    }

    fn start(&mut self) -> Result<()> {
        if !self.is_running {
            // SAFETY: The client is alive.
            unsafe { self.client.Start()? };
            self.is_running = true;
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        if self.is_running {
            // SAFETY: The client is alive.
            unsafe { self.client.Stop()? };
            self.is_running = false;
        }
        Ok(())
    }

    /// Forgets what is not played yet.
    fn clear(&mut self) -> Result<()> {
        self.stop()?;
        // SAFETY: The client is alive and stopped.
        unsafe { self.client.Reset() }
    }

    /// Samples not played yet, for each channel.
    fn waiting(&self) -> Result<u32> {
        // SAFETY: The client is alive.
        unsafe { self.client.GetCurrentPadding() }
    }

    /// Time played since the last [`Self::clear`].
    fn played(&self) -> Result<Duration> {
        let mut position = 0;
        // SAFETY: The clock is alive and the pointer valid.
        let frequency = unsafe {
            self.clock.GetPosition(&raw mut position, None)?;
            self.clock.GetFrequency()?.max(1)
        };
        let nanos = u128::from(position) * 1_000_000_000 / u128::from(frequency);
        Ok(Duration::from_nanos(
            u64::try_from(nanos).unwrap_or(u64::MAX),
        ))
    }

    /// Gives `sound`, that holds `count` samples for each channel.
    fn write(&self, sound: &[f32], count: u32, volume: f32) -> Result<()> {
        // SAFETY: Windows lends room for `count` samples of every channel, which is what `sound`
        // holds, in the format given at the opening.
        unsafe {
            let target = self.render.GetBuffer(count)?.cast::<[u8; 4]>();
            for (index, value) in sound.iter().enumerate() {
                target.add(index).write((value * volume).to_le_bytes());
            }
            self.render.ReleaseBuffer(count, 0)
        }
    }
}

fn play_sound(shared: &Shared, path: &Path) -> Result<()> {
    let _session = Session::enter()?;
    let reader = Reader::sound(path)?;
    // SAFETY: Reads attributes of live objects.
    let (kind, channels, rate) = unsafe {
        let kind = reader.source.GetCurrentMediaType(SOUND)?;
        let channels = kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1);
        let rate = kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?.max(1);
        (kind, channels as usize, rate)
    };
    let mut output = Output::open(&kind)?;
    let (mut jump, mut start) = (0, Duration::ZERO);
    let mut ready: Vec<f32> = Vec::new();
    let mut is_over = false;
    loop {
        let control = shared.lock();
        if control.is_closed {
            return output.stop();
        }
        if control.jump != jump {
            jump = control.jump;
            start = control.target;
            drop(control);
            output.clear()?;
            ready.clear();
            reader.seek(start)?;
            is_over = false;
            // Files are cut in pieces: the first one may begin a little before.
            if let Some(sample) = reader.next()? {
                append_sound(&sample, &mut ready)?;
                let early = start.saturating_sub(sample.time).as_secs_f64() * f64::from(rate);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let early = (early as usize * channels).min(ready.len());
                ready.drain(..early);
            }
            continue;
        }
        if !control.is_playing {
            if output.is_running {
                drop(control);
                output.stop()?;
            } else {
                shared.wait(control, Duration::from_secs(1));
            }
            continue;
        }
        let volume = control.volume;
        drop(control);

        let step = (|| -> Result<(Duration, bool)> {
            let waiting = output.waiting()?;
            let room = output.capacity.saturating_sub(waiting) as usize * channels;
            while ready.len() < room && !is_over {
                match reader.next()? {
                    Some(sample) => append_sound(&sample, &mut ready)?,
                    None => is_over = true,
                }
            }
            let count = room.min(ready.len()) / channels;
            if count > 0 {
                let len = count * channels;
                output.write(
                    &ready[..len],
                    u32::try_from(count).unwrap_or_default(),
                    volume,
                )?;
                ready.drain(..len);
            }
            output.start()?;
            Ok((
                output.played()?,
                waiting == 0 && is_over && ready.is_empty(),
            ))
        })();
        let mut control = shared.lock();
        match step {
            Ok(_) if control.jump != jump || !control.is_playing => {}
            Ok((played, false)) => {
                let now = start + played;
                control.clock = Clock {
                    at: now,
                    since: Some(Instant::now()),
                };
            }
            // Its real length is known now; a video may go on in silence.
            Ok((played, true)) => {
                if control.frame.is_none() {
                    control.duration = start + played;
                }
                if control.clock.since.is_none() {
                    control.clock.since = Some(Instant::now());
                }
            }
            // The headphones were unplugged, for example: goes on with what is left.
            Err(err) => {
                tracing::debug!(%err, "The sound card went away");
                control.target = control.clock.now();
                control.jump += 1;
                drop(control);
                output = Output::open(&kind)?;
                continue;
            }
        }
        shared.wait(control, PACE);
    }
}

fn play_pictures(shared: &Shared, path: &Path, largest: u32) -> Result<()> {
    let _session = Session::enter()?;
    let open = |graphics| -> Result<Reader> {
        let reader = Reader::pictures(path, largest, graphics)?;
        // Some cards accept a format, then fail to decode it.
        reader.next()?;
        Ok(reader)
    };
    let card = graphics().ok();
    let reader = match card.as_ref().map(|card| open(Some(card))) {
        Some(Ok(reader)) => reader,
        _ => open(None)?,
    };
    // SAFETY: Reads the type of a live object.
    let kind = unsafe { reader.source.GetCurrentMediaType(PICTURES)? };
    let mut jump = 0;
    let mut next: Option<Sample> = None;
    // After a jump, a picture is due even if nothing plays.
    let mut is_due = false;
    let mut is_over = false;
    loop {
        let control = shared.lock();
        if control.is_closed {
            return Ok(());
        }
        if control.jump != jump {
            jump = control.jump;
            let target = control.target;
            drop(control);
            reader.seek(target)?;
            next = None;
            (is_due, is_over) = (true, false);
            continue;
        }
        let (now, target, is_playing) = (control.clock.now(), control.target, control.is_playing);
        if let Some(sample) = next.take_if(|_| is_due || is_playing) {
            // A jump lands on a complete picture, often long before what was asked.
            let is_early = is_due && sample.time + Duration::from_millis(15) < target;
            let is_late = !is_due && sample.time + LATE < now;
            if !is_due && sample.time > now {
                let left = sample.time.saturating_sub(now);
                next = Some(sample);
                shared.wait(control, left.min(PACE));
                continue;
            }
            drop(control);
            next = reader.next()?;
            is_over = next.is_none();
            // The last picture is always worth showing.
            if (is_early || is_late) && !is_over {
                continue;
            }
            is_due = false;
            let frame = picture(&sample, &kind)?;
            shared.lock().frame = Some(frame);
        } else if next.is_none() && !is_over {
            drop(control);
            next = reader.next()?;
            is_over = next.is_none();
        } else {
            shared.wait(control, Duration::from_secs(1));
        }
    }
}

/// Copies a decoded picture, of the size in `kind`.
fn picture(sample: &Sample, kind: &IMFMediaType) -> Result<Frame> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    // SAFETY: Between `Lock2D` and `Unlock2D`, line `y` starts `y * pitch` bytes after the first one,
    // and holds `width` pixels of four bytes.
    unsafe {
        let size = kind.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let width = u32::try_from(size >> 32).unwrap_or_default();
        let height = u32::try_from(size & 0xFFFF_FFFF).unwrap_or_default();
        let buffer: IMF2DBuffer = sample.data.ConvertToContiguousBuffer()?.cast()?;
        let (mut first, mut pitch) = (std::ptr::null_mut::<u8>(), 0);
        buffer.Lock2D(&raw mut first, &raw mut pitch)?;
        let line = width as usize * 4;
        let mut bgrx = Vec::with_capacity(line * height as usize);
        for y in 0..height as usize {
            let start = first.offset(y.cast_signed() * pitch as isize);
            bgrx.extend_from_slice(std::slice::from_raw_parts(start, line));
        }
        buffer.Unlock2D()?;
        Ok(Frame {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            bgrx: Arc::new(bgrx),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two seconds of a pure sound: silent, then loud.
    fn write_sound(path: &Path) {
        const RATE: u32 = 22_050;
        let mut data = Vec::new();
        for index in 0..RATE * 2 {
            let is_high = index / 25 % 2 == 0;
            let loudness = if index < RATE { 0 } else { 8_000_i16 };
            let value = if is_high { loudness } else { -loudness };
            data.extend(value.to_le_bytes());
        }
        let len = u32::try_from(data.len()).unwrap();
        let mut file = b"RIFF".to_vec();
        file.extend((36 + len).to_le_bytes());
        file.extend(b"WAVEfmt ");
        file.extend(16_u32.to_le_bytes());
        file.extend([1, 0, 1, 0]);
        file.extend(RATE.to_le_bytes());
        file.extend((RATE * 2).to_le_bytes());
        file.extend([2, 0, 16, 0]);
        file.extend(b"data");
        file.extend(len.to_le_bytes());
        file.extend(data);
        std::fs::write(path, file).unwrap();
    }

    #[test]
    fn sizes_keep_their_shape() {
        assert_eq!(fit(3840, 2160, 1280), (1280, 720));
        assert_eq!(fit(641, 361, 1280), (640, 360));
        assert_eq!(fit(1080, 1920, 960), (540, 960));
    }

    #[test]
    fn plays_a_sound_and_jumps() {
        let path = std::env::temp_dir().join(format!("rexplorer-son-{}.wav", std::process::id()));
        write_sound(&path);
        let media = probe(&path).expect("playable");
        assert!(media.has_sound && media.video.is_none());
        assert!((1.9..2.1).contains(&media.duration.as_secs_f32()));

        let wave = waveform(&path, media.duration, 8, || true).expect("waveform");
        assert!(wave[1] < 0.05 && wave[6] > 0.9, "{wave:?}");
        assert!(waveform(&path, media.duration, 8, || false).is_none());

        // Silent: tests must not be heard.
        let player = Player::new(&path, media, 0.0, 256);
        assert!(!player.state().is_playing);
        player.play();
        thread::sleep(Duration::from_millis(600));
        let at = player.state().position;
        assert!(
            at > Duration::from_millis(100) && at < Duration::from_millis(700),
            "{at:?}"
        );
        player.pause();
        let at = player.state().position;
        thread::sleep(Duration::from_millis(80));
        assert_eq!(player.state().position, at);
        player.seek(Duration::from_millis(1_700));
        player.play();
        thread::sleep(Duration::from_millis(900));
        let state = player.state();
        assert!(
            !state.is_playing && state.position == state.duration,
            "{state:?}"
        );
        drop(player);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn refuses_what_is_no_media() {
        let path = std::env::temp_dir().join(format!("rexplorer-faux-{}.mp4", std::process::id()));
        std::fs::write(&path, "nothing to play").unwrap();
        assert_eq!(probe(&path), None);
        let _ = std::fs::remove_file(&path);
    }

    /// Plays the file of `RX_MEDIA`, and tells how it goes.
    #[test]
    #[ignore = "needs a file"]
    fn plays_a_real_file() {
        let path = std::path::PathBuf::from(std::env::var_os("RX_MEDIA").expect("RX_MEDIA"));
        let started = Instant::now();
        let media = probe(&path).expect("playable");
        println!("{media:?} probe {:?}", started.elapsed());
        let player = Player::new(&path, media, 0.0, 1280);
        let started = Instant::now();
        while player.frame().is_none() && started.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(2));
        }
        println!("first picture {:?}", started.elapsed());
        player.play();
        let (mut last, mut seen) = (0, 0);
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3) {
            if let Some(frame) = player.frame()
                && frame.id != last
            {
                last = frame.id;
                seen += 1;
            }
            thread::sleep(Duration::from_millis(3));
        }
        println!("{seen} pictures in 3 s, {:?}", player.state());
        player.pause();
        let started = Instant::now();
        player.seek(media.duration.mul_f32(0.5));
        while player.frame().is_some_and(|frame| frame.id == last)
            && started.elapsed() < Duration::from_secs(5)
        {
            thread::sleep(Duration::from_millis(2));
        }
        println!("jump {:?}", started.elapsed());
        if let (Some(frame), Some(out)) = (player.frame(), std::env::var_os("RX_OUT")) {
            println!("{}x{}", frame.width, frame.height);
            std::fs::write(out, &**frame.bgrx).unwrap();
        }
    }
}
