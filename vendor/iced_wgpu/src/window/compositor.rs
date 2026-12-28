//! Connect a window with a renderer.
use crate::core::Color;
use crate::graphics::color;
use crate::graphics::compositor;
use crate::graphics::error;
use crate::graphics::{self, Shell, Viewport};
use crate::settings::{self, Settings};
use crate::window::copied::{self, Copied};
use rexplorer_core::dwm::WindowHandle;
use crate::{Engine, Renderer};

/// Rexplorer: the processor draws, for want of a graphics card.
static SOFTWARE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Rexplorer: whether the processor draws, for want of a graphics card. Known
/// once the first window is open.
pub fn is_software() -> bool {
    SOFTWARE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Rexplorer: the frames go through [`Copied`].
static COPIED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Rexplorer: whether each frame is copied from the graphics card, which makes
/// them a bit slower. Known once the first window is open.
pub fn is_copied() -> bool {
    COPIED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Rexplorer: which windows no longer show what they should.
#[derive(Debug, Clone, Copy)]
struct Changes {
    /// Goes up with each change.
    version: u64,
    /// Last change that concerned every window.
    all: u64,
    /// Last change of a single window.
    one: (isize, u64),
    /// Window always drawn again, the others only after a change.
    moving: Option<isize>,
}

static CHANGES: std::sync::Mutex<Changes> = std::sync::Mutex::new(Changes {
    version: 1,
    all: 1,
    one: (0, 0),
    moving: None,
});

/// Rexplorer: has every window drawn when iced asks for it, as usual.
pub fn draw_all() {
    if let Ok(mut changes) = CHANGES.lock() {
        changes.version += 1;
        changes.all = changes.version;
        changes.moving = None;
    }
}

/// Rexplorer: iced redraws every window after each message. Until the next
/// [`draw_all`], those already up to date keep their picture, except `window`.
pub fn draw_only(window: isize) {
    if let Ok(mut changes) = CHANGES.lock() {
        changes.moving = Some(window);
    }
}

/// Rexplorer: has `window` drawn once more in spite of [`draw_only`]. Meant for
/// one window at a time.
pub fn draw_once(window: isize) {
    if let Ok(mut changes) = CHANGES.lock() {
        changes.version += 1;
        changes.one = (window, changes.version);
    }
}

/// Rexplorer: a window to draw in.
#[derive(Debug)]
pub struct Surface {
    window: Option<WindowHandle>,
    frames: Frames,
    /// Version it shows.
    drawn: Option<u64>,
}

/// Rexplorer: where the frames of a window go.
#[derive(Debug)]
enum Frames {
    /// Straight to the screen.
    Direct(wgpu::Surface<'static>),
    /// Through a copy.
    Copied(Copied),
}

/// A window graphics backend for iced powered by `wgpu`.
pub struct Compositor {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    engine: Engine,
    settings: Settings,
}

/// A compositor error.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The surface creation failed.
    #[error("the surface creation failed: {0}")]
    SurfaceCreationFailed(#[from] wgpu::CreateSurfaceError),
    /// The surface is not compatible.
    #[error("the surface is not compatible")]
    IncompatibleSurface,
    /// No adapter was found for the options requested.
    #[error("no adapter was found for the options requested: {0:?}")]
    NoAdapterFound(String),
    /// No device request succeeded.
    #[error("no device request succeeded: {0:?}")]
    RequestDeviceFailed(Vec<(wgpu::Limits, wgpu::RequestDeviceError)>),
}

impl From<Error> for graphics::Error {
    fn from(error: Error) -> Self {
        Self::GraphicsAdapterNotFound {
            backend: "wgpu",
            reason: error::Reason::RequestFailed(error.to_string()),
        }
    }
}

/// Rexplorer: what draws, for the windows alike `compatible_surface`.
struct Selected {
    instance: wgpu::Instance,
    compatible_surface: Option<wgpu::Surface<'static>>,
    adapter: wgpu::Adapter,
    is_copied: bool,
}

/// Rexplorer: tries one backend after the other. Opening them all at once, as
/// wgpu does, loads every graphics driver and keeps them in memory.
async fn select<W: compositor::Window>(
    allowed: wgpu::Backends,
    window: Option<W>,
) -> Result<Selected, Error> {
    let window = window.map(std::sync::Arc::new);
    let is_software = |selected: &Selected| {
        selected.adapter.get_info().device_type == wgpu::DeviceType::Cpu
    };

    for backend in [wgpu::Backends::VULKAN, wgpu::Backends::DX12] {
        if let Ok(selected) = open(allowed & backend, window.clone()).await
            && !is_software(&selected)
        {
            return Ok(selected);
        }
    }
    // OpenGL drivers, those of virtual machines above all, may draw opaque
    // windows. Their pictures are copied to Windows instead.
    if let Ok(selected) =
        open(allowed & wgpu::Backends::GL, window.clone()).await
        && !is_software(&selected)
        && rexplorer_core::composition::is_available()
    {
        return Ok(Selected {
            is_copied: true,
            ..selected
        });
    }
    // DirectX 12 draws even without a graphics card.
    match open(wgpu::Backends::DX12, window.clone()).await {
        Ok(selected) => Ok(selected),
        Err(_) => open(allowed, window).await,
    }
}

/// Rexplorer: opens some backends, and picks the best graphics card.
async fn open<W: compositor::Window>(
    backends: wgpu::Backends,
    window: Option<std::sync::Arc<W>>,
) -> Result<Selected, Error> {
    if backends.is_empty() {
        return Err(Error::NoAdapterFound("no backend".to_owned()));
    }
    let instance = wgpu::util::new_instance_with_webgpu_detection(
        &wgpu::InstanceDescriptor {
            backends,
            flags: if cfg!(feature = "strict-assertions") {
                wgpu::InstanceFlags::debugging()
            } else {
                wgpu::InstanceFlags::empty()
            },
            // With a plain window handle, DirectX 12 only draws opaque
            // windows.
            backend_options: wgpu::BackendOptions {
                dx12: wgpu::Dx12BackendOptions {
                    presentation_system:
                        wgpu::wgt::Dx12SwapchainKind::DxgiFromVisual,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await;

    let compatible_surface = window
        .map(|window| instance.create_surface(window))
        .transpose()?;

    let adapter_options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::from_env()
            .unwrap_or(wgpu::PowerPreference::HighPerformance),
        compatible_surface: compatible_surface.as_ref(),
        force_fallback_adapter: false,
    };

    let adapter = instance
        .request_adapter(&adapter_options)
        .await
        .map_err(|_error| {
            Error::NoAdapterFound(format!("{adapter_options:?}"))
        })?;

    Ok(Selected {
        instance,
        compatible_surface,
        adapter,
        is_copied: false,
    })
}

impl Compositor {
    /// Requests a new [`Compositor`] with the given [`Settings`].
    ///
    /// Returns `None` if no compatible graphics adapter could be found.
    pub async fn request<W: compositor::Window>(
        settings: Settings,
        compatible_window: Option<W>,
        shell: Shell,
    ) -> Result<Self, Error> {
        log::info!("{settings:#?}");

        let Selected {
            instance,
            compatible_surface,
            adapter,
            is_copied,
        } = select(settings.backends, compatible_window).await?;

        COPIED.store(is_copied, std::sync::atomic::Ordering::Relaxed);
        SOFTWARE.store(
            adapter.get_info().device_type == wgpu::DeviceType::Cpu,
            std::sync::atomic::Ordering::Relaxed,
        );

        log::info!("Selected: {:#?}", adapter.get_info());

        let (format, alpha_mode) = compatible_surface
            .as_ref()
            .and_then(|surface| {
                let capabilities = surface.get_capabilities(&adapter);

                let formats = capabilities.formats.iter().copied();

                log::info!("Available formats: {formats:#?}");

                let mut formats = formats.filter(|format| {
                    format.required_features() == wgpu::Features::empty()
                });

                let format = if color::GAMMA_CORRECTION {
                    formats.find(wgpu::TextureFormat::is_srgb)
                } else {
                    formats.find(|format| !wgpu::TextureFormat::is_srgb(format))
                };

                let format = format.or_else(|| {
                    log::warn!("No format found!");

                    capabilities.formats.first().copied()
                });

                let alpha_modes = capabilities.alpha_modes;

                log::info!("Available alpha modes: {alpha_modes:#?}");

                let preferred_alpha = if alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
                {
                    // Rexplorer: first, because DirectX 12 announces the other
                    // one and then refuses it.
                    wgpu::CompositeAlphaMode::PreMultiplied
                } else if alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
                {
                    wgpu::CompositeAlphaMode::PostMultiplied
                } else {
                    wgpu::CompositeAlphaMode::Auto
                };

                format.zip(Some(preferred_alpha))
            })
            .ok_or(Error::IncompatibleSurface)?;

        let format = if is_copied { copied::FORMAT } else { format };

        log::info!(
            "Selected format: {format:?} with alpha mode: {alpha_mode:?}, copied: {is_copied}"
        );

        #[cfg(target_arch = "wasm32")]
        let limits = [wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter.limits())];

        #[cfg(not(target_arch = "wasm32"))]
        let limits =
            [wgpu::Limits::default(), wgpu::Limits::downlevel_defaults()];

        let limits = limits.into_iter().map(|limits| wgpu::Limits {
            max_bind_groups: 2,
            max_non_sampler_bindings: 2048,
            ..limits
        });

        let mut errors = Vec::new();

        for required_limits in limits {
            let result = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some(
                        "iced_wgpu::window::compositor device descriptor",
                    ),
                    required_features: wgpu::Features::empty(),
                    required_limits: required_limits.clone(),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(
                    ),
                })
                .await;

            match result {
                Ok((device, queue)) => {
                    let engine = Engine::new(
                        &adapter,
                        device,
                        queue,
                        format,
                        settings.antialiasing,
                        shell,
                    );

                    return Ok(Compositor {
                        instance,
                        adapter,
                        format,
                        alpha_mode,
                        engine,
                        settings,
                    });
                }
                Err(error) => {
                    errors.push((required_limits, error));
                }
            }
        }

        Err(Error::RequestDeviceFailed(errors))
    }
}

/// Creates a [`Compositor`] with the given [`Settings`] and window.
pub async fn new<W: compositor::Window>(
    settings: Settings,
    compatible_window: W,
    shell: Shell,
) -> Result<Compositor, Error> {
    Compositor::request(settings, Some(compatible_window), shell).await
}

/// Presents the given primitives with the given [`Compositor`].
pub fn present(
    renderer: &mut Renderer,
    surface: &mut wgpu::Surface<'static>,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    match surface.get_current_texture() {
        Ok(frame) => {
            let view = &frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());

            let _submission = renderer.present(
                Some(background_color),
                frame.texture.format(),
                view,
                viewport,
            );

            // Present the frame
            on_pre_present();
            frame.present();

            Ok(())
        }
        Err(error) => match error {
            wgpu::SurfaceError::Timeout => {
                Err(compositor::SurfaceError::Timeout)
            }
            wgpu::SurfaceError::Outdated => {
                Err(compositor::SurfaceError::Outdated)
            }
            wgpu::SurfaceError::Lost => Err(compositor::SurfaceError::Lost),
            wgpu::SurfaceError::OutOfMemory => {
                Err(compositor::SurfaceError::OutOfMemory)
            }
            wgpu::SurfaceError::Other => Err(compositor::SurfaceError::Other),
        },
    }
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        _display: impl compositor::Display,
        compatible_window: impl compositor::Window,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        match backend {
            None | Some("wgpu") => {
                let mut settings = Settings::from(settings);

                if let Some(backends) = wgpu::Backends::from_env() {
                    settings.backends = backends;
                }

                if let Some(present_mode) = settings::present_mode_from_env() {
                    settings.present_mode = present_mode;
                }

                Ok(new(settings, compatible_window, shell).await?)
            }
            Some(backend) => Err(graphics::Error::GraphicsAdapterNotFound {
                backend: "wgpu",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.engine.clone(),
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let handle = window.window_handle().ok().and_then(|handle| {
            match handle.as_raw() {
                wgpu::rwh::RawWindowHandle::Win32(handle) => {
                    WindowHandle::from_raw(handle.hwnd.get())
                }
                _ => None,
            }
        });
        let frames = if is_copied() {
            Frames::Copied(Copied::new(handle))
        } else {
            Frames::Direct(
                self.instance
                    .create_surface(window)
                    .expect("Create surface"),
            )
        };
        let mut surface = Surface {
            window: handle,
            frames,
            drawn: None,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface.drawn = None;
        let surface = match &mut surface.frames {
            Frames::Direct(surface) => surface,
            Frames::Copied(copied) => {
                let waits = !matches!(
                    self.settings.present_mode,
                    wgpu::PresentMode::AutoNoVsync
                        | wgpu::PresentMode::Immediate
                        | wgpu::PresentMode::Mailbox
                );
                copied.configure(&self.engine.device, width, height, waits);
                return;
            }
        };
        surface.configure(
            &self.engine.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                present_mode: self.settings.present_mode,
                width,
                height,
                alpha_mode: self.alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: 1,
            },
        );
    }

    fn information(&self) -> compositor::Information {
        let information = self.adapter.get_info();

        compositor::Information {
            adapter: information.name,
            backend: format!("{:?}", information.backend),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        let window = surface.window.map(WindowHandle::as_raw);
        let changes = CHANGES.lock().ok().map(|changes| *changes);
        let is_up_to_date = changes.is_some_and(|changes| {
            let one = if window == Some(changes.one.0) {
                changes.one.1
            } else {
                0
            };
            changes.moving.is_some()
                && changes.moving != window
                && surface.drawn >= Some(changes.all.max(one))
        });
        if is_up_to_date {
            return Ok(());
        }
        let result = match &mut surface.frames {
            Frames::Direct(surface) => present(
                renderer,
                surface,
                viewport,
                background_color,
                on_pre_present,
            ),
            Frames::Copied(copied) => copied.present(
                &self.engine.device,
                &self.engine.queue,
                renderer,
                viewport,
                background_color,
                on_pre_present,
            ),
        };
        surface.drawn = changes
            .filter(|_| result.is_ok())
            .map(|changes| changes.version);
        result
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        renderer.screenshot(viewport, background_color)
    }
}
