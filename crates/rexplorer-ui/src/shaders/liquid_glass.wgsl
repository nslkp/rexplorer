// Rexplorer Optical Liquid Glass WGSL shader.
//
// Implements true SDF convex-bevel lens refraction, RGB chromatic dispersion,
// directional specular rim catchlights,
// cursor-reactive glint, multi-tap optical blur, and subtle film micro-grain
// over a live GPU backdrop texture.

struct Uniforms {
    // xy = viewport size (physical px), zw = cursor UV in 0..1 (-1 if outside)
    size_cursor: vec4<f32>,
    // xy = primary draggable glass lens center (px), zw = half-size (px)
    lens_rect: vec4<f32>,
    // xy = secondary floating glass pill center (px), zw = half-size (px)
    pill_rect: vec4<f32>,
    // rgb = glass tint color, a = tint opacity
    tint: vec4<f32>,
    // x = corner radius (px), y = refraction (0..1), z = dispersion (0..1), w = specular (0..1)
    optics: vec4<f32>,
    // x = blur (0..1), y = grain (0..0.05), z = is_dark (1/0), w = backdrop aspect (tex_w / tex_h)
    extra: vec4<f32>,
    // xy = true unclipped canvas top-left in physical window px, zw = unused
    canvas_origin: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

@group(0) @binding(1)
var backdrop_tex: texture_2d<f32>;

@group(0) @binding(2)
var backdrop_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );

    var out: VertexOut;
    out.position = vec4<f32>(positions[idx], 0.0, 1.0);
    out.uv = uvs[idx];
    return out;
}

fn sd_rounded_box(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let r = min(radius, min(half_size.x, half_size.y));
    let q = abs(p) - half_size + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn sdf_normal(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> vec2<f32> {
    let eps = 0.75;
    let dx = sd_rounded_box(p + vec2<f32>(eps, 0.0), half_size, radius)
           - sd_rounded_box(p - vec2<f32>(eps, 0.0), half_size, radius);
    let dy = sd_rounded_box(p + vec2<f32>(0.0, eps), half_size, radius)
           - sd_rounded_box(p - vec2<f32>(0.0, eps), half_size, radius);
    let g = vec2<f32>(dx, dy);
    let len = length(g);
    if len < 0.0001 {
        return vec2<f32>(0.0, -1.0);
    }
    return g / len;
}

// Aspect-preserving cover UV mapping so any backdrop wallpaper fills cleanly without distortion.
fn cover_uv(uv: vec2<f32>, viewport_size: vec2<f32>, tex_aspect: f32) -> vec2<f32> {
    let vp_aspect = viewport_size.x / max(viewport_size.y, 1.0);
    var mapped = uv;
    if vp_aspect > tex_aspect {
        let scale = tex_aspect / vp_aspect;
        mapped.y = (uv.y - 0.5) * scale + 0.5;
    } else {
        let scale = vp_aspect / max(tex_aspect, 0.001);
        mapped.x = (uv.x - 0.5) * scale + 0.5;
    }
    return clamp(mapped, vec2<f32>(0.001), vec2<f32>(0.999));
}

fn sample_backdrop(uv: vec2<f32>, viewport_size: vec2<f32>, tex_aspect: f32) -> vec3<f32> {
    return textureSampleLevel(backdrop_tex, backdrop_sampler, cover_uv(uv, viewport_size, tex_aspect), 0.0).rgb;
}

// 9-tap circular optical blur at a given UV and pixel radius.
fn sample_blurred(uv: vec2<f32>, radius_px: f32, viewport_size: vec2<f32>, tex_aspect: f32) -> vec3<f32> {
    if radius_px <= 0.25 {
        return sample_backdrop(uv, viewport_size, tex_aspect);
    }

    let step_uv = vec2<f32>(radius_px) / max(viewport_size, vec2<f32>(1.0));
    var acc = sample_backdrop(uv, viewport_size, tex_aspect) * 0.24;

    // Inner & outer ring taps for smooth isotropic optical glass frost.
    var offsets = array<vec2<f32>, 8>(
        vec2<f32>(1.0, 0.0),
        vec2<f32>(-1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, -1.0),
        vec2<f32>(0.7071, 0.7071),
        vec2<f32>(-0.7071, 0.7071),
        vec2<f32>(0.7071, -0.7071),
        vec2<f32>(-0.7071, -0.7071),
    );

    for (var i = 0; i < 8; i = i + 1) {
        acc += sample_backdrop(uv + offsets[i] * step_uv, viewport_size, tex_aspect) * 0.065;
        acc += sample_backdrop(uv + offsets[i] * step_uv * 0.48, viewport_size, tex_aspect) * 0.03;
    }
    return acc;
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 += vec3<f32>(dot(p3, p3.yzx + vec3<f32>(33.33)));
    return fract((p3.x + p3.y) * p3.z);
}

// Evaluates a single optical Liquid Glass slab over `bg_rgb` and returns the composited color.
fn composite_glass_lens(
    bg_rgb: vec3<f32>,
    px: vec2<f32>,
    uv: vec2<f32>,
    center: vec2<f32>,
    half_size: vec2<f32>,
    radius: f32,
    viewport_size: vec2<f32>,
) -> vec3<f32> {
    let local = px - center;
    let dist = sd_rounded_box(local, half_size, radius);

    let refraction = clamp(u.optics.y, 0.0, 1.0);
    let dispersion = clamp(u.optics.z, 0.0, 1.0);
    let specular = clamp(u.optics.w, 0.0, 1.0);
    let blur = clamp(u.extra.x, 0.0, 1.0);
    let grain = clamp(u.extra.y, 0.0, 0.05);
    let is_dark = u.extra.z > 0.5;
    let tex_aspect = u.extra.w;

    // 1. Soft ambient & contact drop shadow cast onto the backdrop outside the glass.
    let shadow_dist = sd_rounded_box(local - vec2<f32>(0.0, 9.0), half_size, radius);
    let ambient_shadow = exp(-max(shadow_dist, 0.0) / 26.0) * select(0.18, 0.42, is_dark);
    let contact_shadow = exp(-max(dist, 0.0) / 5.5) * select(0.10, 0.24, is_dark);
    let shadowed_bg = bg_rgb * (1.0 - clamp(ambient_shadow + contact_shadow, 0.0, 0.65));

    let mask = 1.0 - smoothstep(-0.75, 0.75, dist);
    if mask <= 0.001 {
        return shadowed_bg;
    }

    // 2. Convex SDF bevel lens profile & true 2D refraction normal.
    let bevel = clamp(min(half_size.x, half_size.y) * 0.44, 16.0, 44.0);
    let edge_t = clamp(-dist / bevel, 0.0, 1.0); // 0 at outer rim, 1 in flat optical core
    let n2d = sdf_normal(local, half_size, radius);

    // Spherical-cap lens curvature: strong optical bending right across the curved bevel,
    // easing into subtle crystal magnification inside the slab.
    let rim_t = max(1.0 - edge_t, 0.0001);
    let rim_curve = pow(rim_t, 2.15);
    let dome_bend = sqrt(max(1.0 - edge_t * edge_t, 0.0001)) * (1.0 - edge_t);
    let refract_px = -n2d * (rim_curve * 38.0 + dome_bend * 12.0) * refraction
                   - local * (0.028 * refraction);
    let refracted_uv = uv + refract_px / max(viewport_size, vec2<f32>(1.0));

    // 3. True RGB chromatic dispersion (separate R / G / B lens offsets along the refracted rim).
    let chroma_px = n2d * (pow(rim_t, 1.75) * 7.5 * dispersion);
    let chroma_uv = chroma_px / max(viewport_size, vec2<f32>(1.0));

    // Keep the refracted bevel slightly crisper so optical distortion reads unmistakably,
    // while giving the central glass body clean optical frost blur.
    let blur_px = blur * 9.5 * mix(0.24, 1.0, smoothstep(0.0, 0.85, edge_t));

    let col_r = sample_blurred(refracted_uv + chroma_uv, blur_px, viewport_size, tex_aspect).r;
    let col_g = sample_blurred(refracted_uv, blur_px, viewport_size, tex_aspect).g;
    let col_b = sample_blurred(refracted_uv - chroma_uv, blur_px, viewport_size, tex_aspect).b;
    var glass_rgb = vec3<f32>(col_r, col_g, col_b);

    // 4. Subtle internal optical brightness boost (real glass concentrates light slightly).
    let core_boost = select(1.03, 1.06, is_dark);
    glass_rgb *= core_boost;

    // 5. Clean low-opacity glass tint (crystal clear, never muddy opaque gray).
    let tint_alpha = clamp(u.tint.a, 0.02, 0.82);
    glass_rgb = mix(glass_rgb, u.tint.rgb, tint_alpha);

    let cursor_uv = u.size_cursor.zw;

    // 6. Directional specular rim catchlights (razor-thin optical edge, zero thick 1px white box).
    let light_top_left = normalize(vec2<f32>(-0.62, -0.78));
    let light_bot_right = normalize(vec2<f32>(0.58, 0.81));

    let hairline = exp(-max(-dist, 0.0) / 1.55);
    let inner_bevel_glow = exp(-max(-dist - 1.5, 0.0) / 7.0) * (1.0 - edge_t);

    let spec_primary = pow(max(dot(n2d, light_top_left), 0.0001), 2.3) * hairline * 0.72;
    let spec_secondary = pow(max(dot(n2d, light_bot_right), 0.0001), 2.8) * hairline * 0.34;
    let subtle_edge = hairline * select(0.11, 0.075, is_dark);

    // Interactive cursor specular reflection sliding across the glass dome & rim.
    var cursor_sheen = 0.0;
    if cursor_uv.x >= 0.0 && cursor_uv.y >= 0.0 {
        let cursor_px = cursor_uv * viewport_size;
        let to_cursor = (px - cursor_px) / max(min(half_size.x, half_size.y) * 1.15, 40.0);
        let spot = exp(-dot(to_cursor, to_cursor) * 2.8);
        let delta = cursor_px - px;
        let dir_to_cursor = delta / max(length(delta), 0.001);
        let rim_catch = pow(max(dot(n2d, dir_to_cursor), 0.0001), 2.0) * hairline * 0.42;
        cursor_sheen = (spot * 0.14 + rim_catch) * specular;
    }

    let spec_color = vec3<f32>(0.97, 0.99, 1.0);
    let spec_total = (spec_primary + spec_secondary + subtle_edge) * specular
                   + inner_bevel_glow * specular * 0.08
                   + cursor_sheen;
    glass_rgb = mix(glass_rgb, spec_color, clamp(spec_total, 0.0, 0.78));

    // 7. Whisper-fine inner dark lip on the far side for crisp depth separation on bright wallpapers.
    let shadow_lip = pow(max(dot(n2d, vec2<f32>(0.35, 0.93)), 0.0001), 3.0)
                   * hairline
                   * select(0.14, 0.20, is_dark);
    glass_rgb *= (1.0 - shadow_lip);

    // 8. Subtle optical film micro-grain to eliminate color banding.
    let noise = (hash12(px) - 0.5) * grain;
    glass_rgb = clamp(glass_rgb + vec3<f32>(noise), vec3<f32>(0.0), vec3<f32>(1.0));

    return mix(shadowed_bg, glass_rgb, mask);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let viewport_size = max(u.size_cursor.xy, vec2<f32>(1.0, 1.0));
    let px = in.position.xy - u.canvas_origin.xy;
    let uv = clamp(px / viewport_size, vec2<f32>(0.0), vec2<f32>(1.0));
    let tex_aspect = u.extra.w;

    // Outer rounded frame clip for the optical testbed canvas itself.
    let frame_half = viewport_size * 0.5;
    let frame_dist = sd_rounded_box(px - frame_half, frame_half - vec2<f32>(0.5), 16.0);
    let frame_mask = 1.0 - smoothstep(-0.75, 0.75, frame_dist);
    if frame_mask <= 0.001 {
        discard;
    }

    // Crisp unblurred backdrop image.
    var color = sample_backdrop(uv, viewport_size, tex_aspect);

    // Secondary floating glass dock/pill (always present at bottom to compare pill optics).
    if u.pill_rect.z > 4.0 && u.pill_rect.w > 4.0 {
        let pill_radius = min(u.pill_rect.w, u.optics.x);
        color = composite_glass_lens(
            color,
            px,
            uv,
            u.pill_rect.xy,
            u.pill_rect.zw,
            pill_radius,
            viewport_size,
        );
    }

    // Primary interactive draggable Liquid Glass lens.
    if u.lens_rect.z > 4.0 && u.lens_rect.w > 4.0 {
        color = composite_glass_lens(
            color,
            px,
            uv,
            u.lens_rect.xy,
            u.lens_rect.zw,
            u.optics.x,
            viewport_size,
        );
    }

    return vec4<f32>(color, frame_mask);
}
