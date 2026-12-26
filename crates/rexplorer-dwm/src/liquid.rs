//! The glass itself, drawn with the public composition library that `dwm.exe` uses for its own
//! materials.
//!
//! Glass bends what is behind it near its rim. No effect of the library can do that directly, so
//! the rim is cut into a few straight pieces: each shows the picture behind it stretched and
//! shifted, and together they follow the curve of a lens.

use std::sync::{LazyLock, Mutex, Once, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Foundation::PropertyValue;
use windows::Graphics::Effects::{IGraphicsEffect, IGraphicsEffectSource};
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectSourceParameter, CompositionLinearGradientBrush, Compositor,
    ContainerVisual, SpriteVisual, Visual,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1ColorMatrix, CLSID_D2D1GaussianBlur, CLSID_D2D12DAffineTransform,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::core::{HSTRING, Interface, Result, h};
use windows_numerics::{Vector2, Vector3};

use crate::effect::effect;

/// Width of the rim that bends, and how far inside its outer edge looks, at 96 dpi.
const RIM: f32 = 12.0;
const DEPTH: f32 = 34.0;
/// Straight pieces that make up the curve.
const PIECES: u8 = 2;
/// Light enough to recognize what is behind.
const BLUR: f32 = 2.4;
/// The library only bends a picture that some effect has already been through: too little to be seen.
const HARDLY: f32 = 0.3;
/// Colors behind come out a little stronger.
const SATURATION: f32 = 1.35;
/// Height of the reflection, which must not grow with the window.
const SHEEN_HEIGHT: f32 = 32.0;

/// Color laid over what is behind, and light reflected along the top.
struct Tint {
    color: [f32; 3],
    amount: f32,
    sheen: f32,
}

const LIGHT: Tint = Tint {
    color: [0.97, 0.97, 0.98],
    amount: 0.42,
    sheen: 0.45,
};
const DARK: Tint = Tint {
    color: [0.10, 0.10, 0.11],
    amount: 0.42,
    sheen: 0.21,
};

/// What the glass depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub dpi: u32,
    /// Invisible part of the window on the left, right and top.
    pub hidden: [i32; 3],
}

/// Tells the glass made since the DLL was loaded. A window keeps its glass when the DLL leaves, and
/// the next one, maybe newer, must not take it for its own.
static STAMP: LazyLock<u128> = LazyLock::new(|| {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos())
});

/// Fills `sprite` with glass, unless it already holds the right one.
pub fn dress(sprite: &SpriteVisual, frame: Frame, dark: bool) -> Result<()> {
    let name = HSTRING::from(format!("{} {frame:?} {dark}", *STAMP));
    let children = sprite.cast::<ContainerVisual>()?.Children()?;
    if children.Count()? == 1 && children.First()?.Current()?.Comment()? == name {
        return Ok(());
    }
    let glass = build(&sprite.Compositor()?, frame, dark)?;
    glass.SetComment(&name)?;
    children.RemoveAll()?;
    children.InsertAtTop(&glass)
}

/// Removes our glass, if any.
pub fn undress(sprite: &SpriteVisual) -> Result<()> {
    let children = sprite.cast::<ContainerVisual>()?.Children()?;
    if children.Count()? > 0 {
        children.RemoveAll()?;
    }
    Ok(())
}

/// A brush that shows nothing, once sure that the glass can be made with the same compositor.
pub fn nothing(sample: &CompositionBrush) -> Result<CompositionBrush> {
    let compositor = sample.Compositor()?;
    build(
        &compositor,
        Frame {
            dpi: 96,
            hidden: [0; 3],
        },
        false,
    )?;
    compositor
        .CreateColorBrushWithColor(Color::default())?
        .cast()
}

/// Forgets the brushes made so far: the graphics card was reset.
pub fn forget() {
    KNOWN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .0
        .clear();
}

/// Keeps COM running, and with it the libraries behind our brushes. It stops when the last thread
/// using it ends, which would leave us with objects that lead nowhere. `dwm.exe` always has such a
/// thread; this makes sure of it, and also lets the threads that never asked for COM draw.
fn keep_com() {
    static ONCE: Once = Once::new();

    ONCE.call_once(|| {
        // SAFETY: No condition. Never undone: windows may keep our glass after the DLL leaves.
        let _ = unsafe { CoIncrementMTAUsage() };
    });
}

/// `seen = scale * place + shift`, along one axis.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Map {
    scale: f32,
    shift: f32,
}

const STRAIGHT: Map = Map {
    scale: 1.0,
    shift: 0.0,
};

/// One straight piece of the curve, from the outer edge to the inside.
#[derive(Clone, Copy, Debug)]
struct Piece {
    start: f32,
    end: f32,
    map: Map,
}

/// Cuts the lens into pieces. A place at distance `x` of the edge shows what is at
/// `x + depth * (1 - x / rim)²`.
fn curve(rim: f32, depth: f32) -> Vec<Piece> {
    let seen = |x: f32| x + depth * (1.0 - x / rim).powi(2);
    let step = rim / f32::from(PIECES);
    (0..PIECES)
        .map(|index| {
            let start = step * f32::from(index);
            let end = start + step;
            let scale = (seen(end) - seen(start)) / step;
            Piece {
                start,
                end,
                map: Map {
                    scale,
                    shift: scale.mul_add(-start, seen(start)),
                },
            }
        })
        .collect()
}

impl Piece {
    /// The same piece on the opposite edge of an area of the given width.
    fn mirrored(self, width: f32) -> Self {
        let Map { scale, shift } = self.map;
        Self {
            start: width - self.end,
            end: width - self.start,
            map: Map {
                scale,
                shift: scale.mul_add(-width, width) - shift,
            },
        }
    }
}

fn build(compositor: &Compositor, frame: Frame, dark: bool) -> Result<Visual> {
    keep_com();
    let tint = if dark { &DARK } else { &LIGHT };
    let scale = f32::from(u16::try_from(frame.dpi).unwrap_or(96)) / 96.0;
    let [left, right, top] = frame
        .hidden
        .map(|side| f32::from(u16::try_from(side).unwrap_or(0)));
    let brushes = Brushes {
        compositor,
        dpi: frame.dpi,
        scale,
    };

    let glass = compositor.CreateContainerVisual()?;
    glass.SetRelativeSizeAdjustment(size(1.0, 1.0))?;
    glass.SetSize(size(-left - right, -top))?;
    glass.SetOffset(place(left, top))?;
    let parts = glass.Children()?;

    let pieces = curve(RIM * scale, DEPTH * scale);
    let rim = RIM * scale;
    // Enough to hold what the outer edge looks at.
    let room = ((RIM + DEPTH) * scale).ceil() + 4.0;

    // A strip along the left, the right, or the whole top; `clip` is what it really covers.
    let strip = |edge: Edge, on_top: bool, x: Map, y: Map, clip: [f32; 4]| -> Result<()> {
        let part = compositor.CreateSpriteVisual()?;
        part.SetBrush(&brushes.bent(x, y)?)?;
        let whole = |yes: bool| if yes { 1.0 } else { 0.0 };
        let (wide, tall) = (edge == Edge::Both, !on_top);
        part.SetRelativeSizeAdjustment(size(whole(wide), whole(tall)))?;
        part.SetSize(size(
            if wide { 0.0 } else { room },
            if tall { 0.0 } else { room },
        ))?;
        if edge == Edge::Right {
            part.SetOffset(place(-room, 0.0))?;
            part.SetRelativeOffsetAdjustment(place(1.0, 0.0))?;
        }
        let [left, top, right, bottom] = clip;
        part.SetClip(&compositor.CreateInsetClipWithInsets(left, top, right, bottom)?)?;
        parts.InsertAtTop(&part)
    };
    let sides = pieces
        .iter()
        .flat_map(|&piece| [(Edge::Left, piece), (Edge::Right, piece.mirrored(room))]);

    // Each part also sees those already there, so none may look where another has been drawn: from
    // the corners to the middle, and from the outside to the inside.
    for y in &pieces {
        for (edge, x) in sides.clone() {
            let clip = [x.start, y.start, room - x.end, room - y.end];
            strip(edge, true, x.map, y.map, clip)?;
        }
    }
    for y in &pieces {
        let clip = [rim, y.start, rim, room - y.end];
        strip(Edge::Both, true, STRAIGHT, y.map, clip)?;
    }
    for (edge, x) in sides {
        let clip = [x.start, rim, room - x.end, 0.0];
        strip(edge, false, x.map, STRAIGHT, clip)?;
    }

    // A single pass over everything, middle included: were each part blurred on its own, their limits
    // would show.
    let color = compositor.CreateSpriteVisual()?;
    color.SetRelativeSizeAdjustment(size(1.0, 1.0))?;
    color.SetBrush(&brushes.tinted(tint, dark)?)?;
    parts.InsertAtTop(&color)?;

    let sheen = compositor.CreateSpriteVisual()?;
    sheen.SetRelativeSizeAdjustment(size(1.0, 0.0))?;
    sheen.SetSize(size(0.0, SHEEN_HEIGHT * scale))?;
    sheen.SetBrush(&gradient(
        compositor,
        size(0.0, 1.0),
        &[
            (0.0, tint.sheen),
            (0.12, tint.sheen * 0.4),
            (0.5, 0.03),
            (1.0, 0.0),
        ],
    )?)?;
    parts.InsertAtTop(&sheen)?;

    // Light caught by the edge, stronger near the corners.
    let line = compositor.CreateSpriteVisual()?;
    line.SetRelativeSizeAdjustment(size(1.0, 0.0))?;
    line.SetSize(size(-16.0 * scale, scale.round().max(1.0)))?;
    line.SetOffset(place(8.0 * scale, 0.0))?;
    line.SetBrush(&gradient(
        compositor,
        size(1.0, 0.0),
        &[
            (0.0, 0.0),
            (0.05, 0.9),
            (0.35, 0.45),
            (0.7, 0.35),
            (0.95, 0.8),
            (1.0, 0.0),
        ],
    )?)?;
    parts.InsertAtTop(&line)?;

    glass.cast()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    Left,
    Right,
    Both,
}

const fn size(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

const fn place(x: f32, y: f32) -> Vector3 {
    Vector3 { x, y, z: 0.0 }
}

/// White, more or less opaque from the start to `end`.
fn gradient(
    compositor: &Compositor,
    end: Vector2,
    stops: &[(f32, f32)],
) -> Result<CompositionLinearGradientBrush> {
    let brush = compositor.CreateLinearGradientBrush()?;
    brush.SetStartPoint(size(0.0, 0.0))?;
    brush.SetEndPoint(end)?;
    let list = brush.ColorStops()?;
    for &(offset, opacity) in stops {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // From 0 to 255.
        let white = Color {
            A: (opacity * 255.0) as u8,
            R: 255,
            G: 255,
            B: 255,
        };
        list.Append(&compositor.CreateColorGradientStopWithOffsetAndColor(offset, white)?)?;
    }
    Ok(brush)
}

/// Brushes already made, by compositor and settings. Every window shares them. They belong to the
/// thread that draws the windows, the only one that comes here.
struct Known(Vec<(usize, String, CompositionBrush)>);

// SAFETY: Behind a lock, and only used by the thread described above.
unsafe impl Send for Known {}

static KNOWN: Mutex<Known> = Mutex::new(Known(Vec::new()));

struct Brushes<'a> {
    compositor: &'a Compositor,
    dpi: u32,
    scale: f32,
}

impl Brushes<'_> {
    /// What is behind, bent.
    fn bent(&self, x: Map, y: Map) -> Result<CompositionBrush> {
        self.shared(&format!("{x:?} {y:?}"), |source| {
            let matrix = [
                1.0 / x.scale,
                0.0,
                0.0,
                1.0 / y.scale,
                -x.shift / x.scale,
                -y.shift / y.scale,
            ];
            // Interpolation, border, matrix, sharpness.
            let properties = vec![
                PropertyValue::CreateUInt32(1)?,
                PropertyValue::CreateUInt32(1)?,
                PropertyValue::CreateSingleArray(&matrix)?,
                PropertyValue::CreateSingle(0.0)?,
            ];
            effect(
                CLSID_D2D12DAffineTransform,
                properties,
                &blur(HARDLY, &source)?,
            )
        })
    }

    /// What is below, blurred under the tint.
    fn tinted(&self, tint: &Tint, dark: bool) -> Result<CompositionBrush> {
        let name = if dark { "dark" } else { "light" };
        self.shared(name, |source| {
            let matrix = color_matrix(tint);
            // Matrix, premultiplied colors, limits.
            let properties = vec![
                PropertyValue::CreateSingleArray(&matrix)?,
                PropertyValue::CreateUInt32(1)?,
                PropertyValue::CreateBoolean(true)?,
            ];
            effect(
                CLSID_D2D1ColorMatrix,
                properties,
                &blur(BLUR * self.scale, &source)?,
            )
        })
    }

    /// Finds a brush by its name, or makes it from the effect given by `describe`.
    fn shared(
        &self,
        name: &str,
        describe: impl FnOnce(IGraphicsEffectSource) -> Result<IGraphicsEffect>,
    ) -> Result<CompositionBrush> {
        let owner = self.compositor.as_raw() as usize;
        let name = format!("{} {name}", self.dpi);
        let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((.., brush)) = known
            .0
            .iter()
            .find(|(compositor, other, _)| *compositor == owner && *other == name)
        {
            return Ok(brush.clone());
        }
        let behind = h!("behind");
        let source = CompositionEffectSourceParameter::Create(behind)?.cast()?;
        let brush = self
            .compositor
            .CreateEffectFactory(&describe(source)?)?
            .CreateBrush()?;
        // The other brush that the library offers sees through the whole window, but blurs too much.
        brush.SetSourceParameter(behind, &self.compositor.CreateBackdropBrush()?)?;
        let brush: CompositionBrush = brush.cast()?;
        known.0.push((owner, name, brush.clone()));
        Ok(brush)
    }
}

/// Stronger colors, then the tint over them. One row per input, one column per output.
fn color_matrix(tint: &Tint) -> [f32; 20] {
    const BRIGHTNESS: [f32; 3] = [0.2126, 0.7152, 0.0722];

    let mut matrix = [0.0; 20];
    for (input, brightness) in BRIGHTNESS.into_iter().enumerate() {
        for output in 0..3 {
            let own = if input == output { SATURATION } else { 0.0 };
            matrix[input * 4 + output] =
                brightness.mul_add(1.0 - SATURATION, own) * (1.0 - tint.amount);
        }
    }
    for (place, color) in matrix[16..].iter_mut().zip(tint.color) {
        *place = color * tint.amount;
    }
    matrix[19] = 1.0;
    matrix
}

fn blur(radius: f32, source: &IGraphicsEffectSource) -> Result<IGraphicsEffect> {
    // Radius, balance between speed and quality, edges repeated outside.
    let properties = vec![
        PropertyValue::CreateSingle(radius)?,
        PropertyValue::CreateUInt32(1)?,
        PropertyValue::CreateUInt32(1)?,
    ];
    effect(CLSID_D2D1GaussianBlur, properties, source)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::MutexGuard;
    use windows::System::DispatcherQueueController;
    use windows::Win32::System::WinRT::{
        CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
        DispatcherQueueOptions,
    };

    /// A compositor on this thread. Only one test at a time may have it: the brushes are shared, and
    /// `dwm.exe` has a single thread that uses them.
    pub struct Stage {
        pub compositor: Compositor,
        _queue: DispatcherQueueController,
        _turn: MutexGuard<'static, ()>,
    }

    impl Stage {
        pub fn new() -> Self {
            static TURN: Mutex<()> = Mutex::new(());

            let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
            keep_com();
            // SAFETY: The size is that of the structure.
            let queue = unsafe {
                CreateDispatcherQueueController(DispatcherQueueOptions {
                    dwSize: 12,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_STA,
                })
            };
            Self {
                compositor: Compositor::new().unwrap(),
                _queue: queue.unwrap(),
                _turn: turn,
            }
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            forget();
        }
    }

    #[test]
    fn the_curve_has_no_gap() {
        let pieces = curve(12.0, 34.0);
        let seen = |map: Map, x: f32| map.scale.mul_add(x, map.shift);
        let close = |a: f32, b: f32| (a - b).abs() < 0.001;
        // The outer edge looks deep inside, and the inner one right in front.
        assert!(close(seen(pieces[0].map, 0.0), 34.0));
        assert!(close(seen(pieces[1].map, 12.0), 12.0));
        assert!(close(seen(pieces[0].map, 6.0), seen(pieces[1].map, 6.0)));
        // On the right, everything is seen from the other side.
        let other = pieces[0].mirrored(50.0);
        assert!(close(other.start, 44.0) && close(other.end, 50.0));
        assert!(close(seen(other.map, 50.0), 50.0 - 34.0));
    }

    #[test]
    fn windows_accepts_the_glass() {
        let stage = Stage::new();
        let compositor = &stage.compositor;
        let sprite = compositor.CreateSpriteVisual().unwrap();
        let glass = || {
            let children = sprite
                .cast::<ContainerVisual>()
                .unwrap()
                .Children()
                .unwrap();
            assert_eq!(children.Count().unwrap(), 1);
            children.First().unwrap().Current().unwrap()
        };
        let frame = Frame {
            dpi: 144,
            hidden: [8, 8, 0],
        };

        dress(&sprite, frame, false).unwrap();
        let first = glass();
        let brushes = KNOWN.lock().unwrap().0.len();
        dress(&sprite, frame, false).unwrap();
        assert_eq!(glass(), first, "the same glass is kept");

        dress(&sprite, frame, true).unwrap();
        assert_ne!(glass(), first, "a dark theme needs another one");
        assert_eq!(KNOWN.lock().unwrap().0.len(), brushes + 1, "only the tint");

        let second = glass();
        let older = format!("0 {frame:?} true");
        second.SetComment(&HSTRING::from(older)).unwrap();
        dress(&sprite, frame, true).unwrap();
        assert_ne!(glass(), second, "the one left by another DLL is replaced");

        undress(&sprite).unwrap();
        let children = sprite
            .cast::<ContainerVisual>()
            .unwrap()
            .Children()
            .unwrap();
        assert_eq!(children.Count().unwrap(), 0);

        let sample = compositor.CreateColorBrush().unwrap().cast().unwrap();
        nothing(&sample).unwrap();
    }

    /// On leaving, a glass is dropped from our own thread while the one that draws waits.
    #[test]
    fn another_thread_can_drop_a_glass() {
        let stage = Stage::new();
        let root = stage.compositor.CreateContainerVisual().unwrap();
        let frame = Frame {
            dpi: 96,
            hidden: [7, 7, 0],
        };
        for _ in 0..50 {
            let sprite = stage.compositor.CreateSpriteVisual().unwrap();
            root.Children().unwrap().InsertAtTop(&sprite).unwrap();
            dress(&sprite, frame, false).unwrap();
            let children = root.Children().unwrap();
            std::thread::spawn(move || {
                children.Remove(&sprite).unwrap();
                drop(sprite);
            })
            .join()
            .unwrap();
            assert_eq!(root.Children().unwrap().Count().unwrap(), 0);
        }
    }

    /// Like `dwm.exe`: one compositor, and threads that take turns to make, change and drop glasses.
    #[test]
    fn threads_can_take_turns_for_a_long_time() {
        const THREADS: u32 = 4;
        const TURNS: u32 = 150;

        let stage = Stage::new();
        let root = stage.compositor.CreateContainerVisual().unwrap();
        let children = root.Children().unwrap();
        let sprites: Mutex<Vec<SpriteVisual>> = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for thread in 0..THREADS {
                let (sprites, children, compositor) = (&sprites, &children, &stage.compositor);
                scope.spawn(move || {
                    for turn in 0..TURNS {
                        let mut sprites = sprites.lock().unwrap();
                        if sprites.len() > 12 {
                            let old = sprites.remove(0);
                            children.Remove(&old).unwrap();
                        }
                        let sprite = compositor.CreateSpriteVisual().unwrap();
                        children.InsertAtTop(&sprite).unwrap();
                        sprites.push(sprite);
                        let frame = Frame {
                            dpi: 96 + 24 * (turn % 3),
                            hidden: [7, 7, 0],
                        };
                        for sprite in sprites.iter() {
                            dress(sprite, frame, (turn + thread) % 2 == 0).unwrap();
                        }
                        if turn % 50 == 49 {
                            forget();
                        }
                    }
                });
            }
        });
        sprites.into_inner().unwrap().clear();
    }
}
