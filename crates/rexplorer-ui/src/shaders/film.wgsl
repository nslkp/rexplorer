struct Uniforms {
    // Position and size of the picture, in pixels of the window.
    rect: vec4<f32>,
    // Radius of the corners, opacity.
    look: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var picture_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let half = u.rect.zw * 0.5;
    let from_center = at.xy - u.rect.xy - half;
    let corner = abs(from_center) - half + u.look.x;
    let distance = length(max(corner, vec2<f32>(0.0)))
        + min(max(corner.x, corner.y), 0.0) - u.look.x;
    let inside = clamp(0.5 - distance, 0.0, 1.0);
    let place = (at.xy - u.rect.xy) / u.rect.zw;
    let color = textureSampleLevel(picture, picture_sampler, place, 0.0).rgb;
    return vec4<f32>(color, inside * u.look.y);
}
