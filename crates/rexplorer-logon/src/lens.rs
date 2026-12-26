//! Rounded glass for a field or a button: the same lens as the title bars, on its four sides.

use std::sync::{Mutex, PoisonError};

use windows::Foundation::PropertyValue;
use windows::Graphics::Effects::{IGraphicsEffect, IGraphicsEffectSource};
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectSourceParameter, CompositionGeometry,
    CompositionLinearGradientBrush, Compositor, Visual,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1ColorMatrix, CLSID_D2D1GaussianBlur, CLSID_D2D12DAffineTransform,
};
use windows::core::{HSTRING, Interface, Result, h};
use windows_numerics::{Vector2, Vector3};

use crate::effect::effect;

/// Width of the rim that bends, and how far inside its outer edge looks.
const RIM: f32 = 9.0;
const DEPTH: f32 = 15.0;
/// Enough to hold what the outer edge looks at.
const ROOM: f32 = RIM + DEPTH + 3.0;
/// Straight pieces that make up the curve on each side.
const PIECES: u8 = 2;
const BLUR: f32 = 2.0;
/// The library only bends a picture that some effect has already been through.
const HARDLY: f32 = 0.3;
/// Stronger colors under a thin white veil.
const SATURATION: f32 = 1.4;
const VEIL: f32 = 0.16;

/// `seen = scale * place + shift`, along one axis.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Map {
    scale: f32,
    shift: f32,
}

/// Part of the glass along one axis.
#[derive(Clone, Copy, Debug)]
struct Band {
    side: Side,
    map: Map,
    /// What is hidden at each end of the part.
    clip: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Start,
    End,
    Middle,
}

/// The two rims, then what is between them. A place at distance `x` of the edge shows what is at
/// `x + DEPTH * (1 - x / RIM)²`.
fn bands() -> Vec<Band> {
    let seen = |x: f32| x + DEPTH * (1.0 - x / RIM).powi(2);
    let step = RIM / f32::from(PIECES);
    let mut bands = Vec::new();
    for index in 0..PIECES {
        let start = step * f32::from(index);
        let end = start + step;
        let scale = (seen(end) - seen(start)) / step;
        let shift = scale.mul_add(-start, seen(start));
        bands.push(Band {
            side: Side::Start,
            map: Map { scale, shift },
            clip: [start, ROOM - end],
        });
        bands.push(Band {
            side: Side::End,
            map: Map {
                scale,
                shift: scale.mul_add(-ROOM, ROOM) - shift,
            },
            clip: [ROOM - end, start],
        });
    }
    bands.push(Band {
        side: Side::Middle,
        map: Map {
            scale: 1.0,
            shift: 0.0,
        },
        clip: [RIM, RIM],
    });
    bands
}

/// Makes the glass that covers `host`. Its corners have this radius, or less when the ends are then
/// fully round.
pub fn build(host: &Visual, radius: f32) -> Result<Visual> {
    let compositor = &host.Compositor()?;
    // The size of the element, followed by the library itself.
    let follow = compositor.CreateExpressionAnimationWithExpression(h!("host.Size"))?;
    follow.SetReferenceParameter(h!("host"), host)?;

    let glass = compositor.CreateContainerVisual()?;
    glass.StartAnimation(h!("Size"), &follow)?;
    let outline = compositor.CreateRoundedRectangleGeometry()?;
    let radius = format!("Min(Min(host.Size.X, host.Size.Y) * 0.5, {radius:.1})");
    let round = compositor.CreateExpressionAnimationWithExpression(&HSTRING::from(format!(
        "Vector2({radius}, {radius})"
    )))?;
    round.SetReferenceParameter(h!("host"), host)?;
    outline.StartAnimation(h!("CornerRadius"), &round)?;
    outline.StartAnimation(h!("Size"), &follow)?;
    let outline: CompositionGeometry = outline.cast()?;
    glass.SetClip(&compositor.CreateGeometricClipWithGeometry(&outline)?)?;
    let parts = glass.Children()?;

    // Each part also sees those already there, so none may look where another has been drawn: the
    // corners first, then the sides, and from the outside to the inside.
    let bands = bands();
    let mut pairs: Vec<_> = bands
        .iter()
        .flat_map(|y| bands.iter().map(move |x| (x, y)))
        .filter(|(x, y)| x.side != Side::Middle || y.side != Side::Middle)
        .collect();
    pairs.sort_by_key(|(x, y)| x.side == Side::Middle || y.side == Side::Middle);
    for (x, y) in pairs {
        let part = compositor.CreateSpriteVisual()?;
        part.SetBrush(&bent(compositor, x.map, y.map)?)?;
        let along = |band: &Band| match band.side {
            Side::Start => (0.0, ROOM, 0.0, 0.0),
            Side::End => (0.0, ROOM, 1.0, -ROOM),
            Side::Middle => (1.0, 0.0, 0.0, 0.0),
        };
        let ((wide, width, right, left), (tall, height, bottom, top)) = (along(x), along(y));
        part.SetRelativeSizeAdjustment(size(wide, tall))?;
        part.SetSize(size(width, height))?;
        part.SetRelativeOffsetAdjustment(place(right, bottom))?;
        part.SetOffset(place(left, top))?;
        part.SetClip(
            &compositor.CreateInsetClipWithInsets(x.clip[0], y.clip[0], x.clip[1], y.clip[1])?,
        )?;
        parts.InsertAtTop(&part)?;
    }

    let color = compositor.CreateSpriteVisual()?;
    color.SetRelativeSizeAdjustment(size(1.0, 1.0))?;
    color.SetBrush(&veiled(compositor)?)?;
    parts.InsertAtTop(&color)?;

    let sheen = compositor.CreateSpriteVisual()?;
    sheen.SetRelativeSizeAdjustment(size(1.0, 1.0))?;
    sheen.SetBrush(&gradient(
        compositor,
        size(0.0, 1.0),
        &[(0.0, 0.26), (0.35, 0.06), (0.7, 0.0), (1.0, 0.08)],
    )?)?;
    parts.InsertAtTop(&sheen)?;

    // Light caught by the edge, from the top left to the bottom right.
    let edge = compositor.CreateShapeVisual()?;
    edge.SetRelativeSizeAdjustment(size(1.0, 1.0))?;
    let line = compositor.CreateSpriteShapeWithGeometry(&outline)?;
    // Half of it falls outside of the clip.
    line.SetStrokeThickness(2.4)?;
    line.SetStrokeBrush(&gradient(
        compositor,
        size(1.0, 1.0),
        &[(0.0, 0.85), (0.3, 0.25), (0.65, 0.18), (1.0, 0.6)],
    )?)?;
    edge.Shapes()?.Append(&line)?;
    parts.InsertAtTop(&edge)?;

    glass.cast()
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

/// Brushes already made, shared by every glass of the page. Emptied before the DLL lets go.
struct Known(Vec<(usize, String, CompositionBrush)>);

// SAFETY: Behind a lock, and only used by the thread of the page.
unsafe impl Send for Known {}

static KNOWN: Mutex<Known> = Mutex::new(Known(Vec::new()));

pub fn forget() {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.0.clear();
}

fn bent(compositor: &Compositor, x: Map, y: Map) -> Result<CompositionBrush> {
    shared(compositor, &format!("{x:?} {y:?}"), |source| {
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

/// What is below, blurred under the veil.
fn veiled(compositor: &Compositor) -> Result<CompositionBrush> {
    const BRIGHTNESS: [f32; 3] = [0.2126, 0.7152, 0.0722];

    shared(compositor, "veil", |source| {
        let mut matrix = [0.0; 20];
        for (input, brightness) in BRIGHTNESS.into_iter().enumerate() {
            for output in 0..3 {
                let own = if input == output { SATURATION } else { 0.0 };
                matrix[input * 4 + output] =
                    brightness.mul_add(1.0 - SATURATION, own) * (1.0 - VEIL);
            }
        }
        matrix[16..19].fill(VEIL);
        matrix[19] = 1.0;
        // Matrix, premultiplied colors, limits.
        let properties = vec![
            PropertyValue::CreateSingleArray(&matrix)?,
            PropertyValue::CreateUInt32(1)?,
            PropertyValue::CreateBoolean(true)?,
        ];
        effect(CLSID_D2D1ColorMatrix, properties, &blur(BLUR, &source)?)
    })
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

/// Finds a brush by its name, or makes it from the effect given by `describe`.
fn shared(
    compositor: &Compositor,
    name: &str,
    describe: impl FnOnce(IGraphicsEffectSource) -> Result<IGraphicsEffect>,
) -> Result<CompositionBrush> {
    let owner = compositor.as_raw() as usize;
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((.., brush)) = known
        .0
        .iter()
        .find(|(compositor, other, _)| *compositor == owner && other == name)
    {
        return Ok(brush.clone());
    }
    let behind = h!("behind");
    let source = CompositionEffectSourceParameter::Create(behind)?.cast()?;
    let brush = compositor
        .CreateEffectFactory(&describe(source)?)?
        .CreateBrush()?;
    brush.SetSourceParameter(behind, &compositor.CreateBackdropBrush()?)?;
    let brush: CompositionBrush = brush.cast()?;
    known.0.push((owner, name.to_owned(), brush.clone()));
    Ok(brush)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_mirror_each_other() {
        let bands = bands();
        let seen = |band: &Band, x: f32| band.map.scale.mul_add(x, band.map.shift);
        let close = |a: f32, b: f32| (a - b).abs() < 0.001;
        for pair in bands[..bands.len() - 1].chunks(2) {
            let [start, end] = pair else { unreachable!() };
            assert!(close(start.clip[0], end.clip[1]) && close(start.clip[1], end.clip[0]));
            for x in [0.0, 3.0, 7.5] {
                assert!(close(seen(end, ROOM - x), ROOM - seen(start, x)));
            }
        }
        // The curve meets the straight middle.
        assert!(close(seen(&bands[usize::from(PIECES) * 2 - 2], RIM), RIM));
    }
}
