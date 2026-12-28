// Rexplorer Unified Optical Liquid Glass WGSL shader.
//
// Shared by EVERY glass surface across the entire design system:
//   mode 0.0 -> Full-window crisp backdrop wallpaper
//   mode 1.0 -> Convex Liquid Glass surface (panels, buttons, context menus)
//   mode 2.0 -> Recessed Liquid Glass well (inputs, search bars, trays, tracks)
//   mode 3.0 -> High-refraction Liquid Glass droplet (slider thumb, toggle thumb, gliding pills)

struct Uniforms {
    // xy = widget top-left in physical window px, zw = widget size in physical px
    widget_rect: vec4<f32>,
    // xy = full window viewport size in physical px, zw = cursor position in physical window px (-1000 if outside)
    viewport_cursor: vec4<f32>,
    // rgb = surface tint, a = tint opacity
    tint: vec4<f32>,
    // rgb = accent / focus color, a = accent tint wash (0..1)
    accent: vec4<f32>,
    // x = corner radius (px), y = refraction (0..1), z = dispersion (0..1), w = specular (0..1)
    optics: vec4<f32>,
    // x = blur (0..1), y = grain (0..0.05), z = is_dark (1/0), w = backdrop aspect (tex_w / tex_h)
    extra: vec4<f32>,
    // x = hover_t (0..1), y = press_t (0..1), z = focus_t (0..1), w = pulse_t (0..1)
    anim: vec4<f32>,
    // x = mode (0..3), y = opacity (0..1), z = bevel_scale, w = inset_px
    flags: vec4<f32>,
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

fn sample_backdrop(win_uv: vec2<f32>, viewport_size: vec2<f32>, tex_aspect: f32) -> vec3<f32> {
    return textureSampleLevel(
        backdrop_tex,
        backdrop_sampler,
        cover_uv(win_uv, viewport_size, tex_aspect),
        0.0,
    ).rgb;
}

fn sample_blurred(win_uv: vec2<f32>, radius_px: f32, viewport_size: vec2<f32>, tex_aspect: f32) -> vec3<f32> {
    if radius_px <= 0.25 {
        return sample_backdrop(win_uv, viewport_size, tex_aspect);
    }

    let step_uv = vec2<f32>(radius_px) / max(viewport_size, vec2<f32>(1.0));
    var acc = sample_backdrop(win_uv, viewport_size, tex_aspect) * 0.24;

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
        acc += sample_backdrop(win_uv + offsets[i] * step_uv, viewport_size, tex_aspect) * 0.065;
        acc += sample_backdrop(win_uv + offsets[i] * step_uv * 0.48, viewport_size, tex_aspect) * 0.03;
    }
    return acc;
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 += vec3<f32>(dot(p3, p3.yzx + vec3<f32>(33.33)));
    return fract((p3.x + p3.y) * p3.z);
}

// Composites `src` (straight RGB, coverage `a`) over `dst` (straight RGBA).
//
// Every lighting layer goes through this, so a surface behaves the same over an opaque refracted
// backdrop (`dst.a == 1`) and over the live desktop, where `dst.a` is the real glass opacity.
fn over(dst: vec4<f32>, src: vec3<f32>, a: f32) -> vec4<f32> {
    let sa = clamp(a, 0.0, 1.0);
    let out_a = sa + dst.a * (1.0 - sa);
    if out_a < 0.0001 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>((src * sa + dst.rgb * dst.a * (1.0 - sa)) / out_a, out_a);
}

// Refracted, dispersed and frosted sample of the backdrop behind the current pixel.
fn refracted_backdrop(
    window_uv: vec2<f32>,
    viewport_size: vec2<f32>,
    centered: vec2<f32>,
    half_size: vec2<f32>,
    n2d: vec2<f32>,
    rim_t: f32,
    is_recessed: bool,
    is_droplet: bool,
) -> vec3<f32> {
    let refraction = clamp(u.optics.y, 0.0, 1.0);
    let dispersion = clamp(u.optics.z, 0.0, 1.0);
    let blur = clamp(u.extra.x, 0.0, 1.0);
    let tex_aspect = u.extra.w;

    let gain = select(select(30.0, 40.0, is_droplet), -8.0, is_recessed);
    // Slight magnification, bounded by the short side: on a long bar, what is behind would show
    // far from its place.
    let reach = vec2<f32>(min(half_size.x, half_size.y));
    let swell = clamp(centered, -reach, reach) * 0.02;
    let bend_px = -(n2d * pow(rim_t, 2.0) * gain + swell) * refraction;
    let uv = window_uv + bend_px / viewport_size;
    let chroma_uv = n2d * pow(rim_t, 1.8) * 5.0 * dispersion / viewport_size;
    let blur_px = blur * 10.0 * mix(1.0, 0.3, rim_t);

    let middle = sample_blurred(uv, blur_px, viewport_size, tex_aspect);
    // Away from the rim, the three colors come from the same place.
    if max(abs(n2d.x), abs(n2d.y)) * pow(rim_t, 1.8) * 5.0 * dispersion < 0.1 {
        return middle;
    }
    return vec3<f32>(
        sample_blurred(uv + chroma_uv, blur_px, viewport_size, tex_aspect).r,
        middle.g,
        sample_blurred(uv - chroma_uv, blur_px, viewport_size, tex_aspect).b,
    );
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let widget_size = max(u.widget_rect.zw, vec2<f32>(1.0, 1.0));
    let viewport_size = max(u.viewport_cursor.xy, vec2<f32>(1.0, 1.0));
    let window_px = in.position.xy;
    let local_px = window_px - u.widget_rect.xy;
    let window_uv = window_px / viewport_size;

    let mode = u.flags.x;
    let opacity = clamp(u.flags.y, 0.0, 1.0);
    let bevel_scale = max(u.flags.z, 0.2);
    let inset_px = max(u.flags.w, 0.5);
    let is_dark = u.extra.z > 0.5;
    let tex_aspect = u.extra.w;
    let has_backdrop = tex_aspect > 0.01;

    if mode < 0.5 {
        if !has_backdrop {
            discard;
        }
        let bg = sample_backdrop(window_uv, viewport_size, tex_aspect);
        return vec4<f32>(mix(bg, u.tint.rgb, clamp(u.tint.a, 0.0, 0.85)), opacity);
    }

    let is_recessed = mode > 1.5 && mode < 2.5;
    let is_droplet = mode >= 2.5;
    let half_size = max(widget_size * 0.5 - vec2<f32>(inset_px), vec2<f32>(1.0));
    let centered = local_px - widget_size * 0.5;
    let radius = u.optics.x;
    let dist = sd_rounded_box(centered, half_size, radius);
    let mask = 1.0 - smoothstep(-0.6, 0.6, dist);

    let hover_t = clamp(u.anim.x, 0.0, 1.0);
    let press_t = clamp(u.anim.y, 0.0, 1.0);
    let focus_t = clamp(u.anim.z, 0.0, 1.0);
    let pulse_t = clamp(u.anim.w, 0.0, 1.0);
    let specular = clamp(u.optics.w, 0.0, 1.0);

    // Tight drop shadow, confined to the inset margin and faded before the quad edge. Computed
    // outside the shape only: on translucent glass a shadow underneath reads as dirt.
    var shadow = 0.0;
    if !is_recessed && inset_px > 1.2 {
        let edge = min(
            min(local_px.x, widget_size.x - local_px.x),
            min(local_px.y, widget_size.y - local_px.y),
        );
        let offset_y = min(inset_px * 0.3, 2.0);
        let d = sd_rounded_box(centered - vec2<f32>(0.0, offset_y), half_size, radius);
        shadow = exp(-max(d, 0.0) / max(inset_px * 0.45, 1.0))
            * smoothstep(0.0, inset_px, edge)
            * select(0.10, 0.22, is_droplet)
            * (1.0 - mask);
    }
    if mask <= 0.001 {
        if shadow * opacity <= 0.003 {
            discard;
        }
        return vec4<f32>(0.0, 0.0, 0.0, shadow * opacity);
    }

    let n2d = sdf_normal(centered, half_size, radius);
    let bevel = clamp(min(half_size.x, half_size.y) * 0.5 * bevel_scale, 5.0, 34.0);
    let rim_t = clamp(1.0 + dist / bevel, 0.0001, 1.0);
    let v = clamp((centered.y + half_size.y) / (half_size.y * 2.0), 0.0, 1.0);
    let depth = max(-dist, 0.0);
    // One-pixel line hugging the inside of the silhouette.
    let line = 1.0 - smoothstep(0.7, 1.7, depth);
    let white = vec3<f32>(1.0);
    let black = vec3<f32>(0.0);

    // 1. Body: refracted backdrop when there is one, otherwise nothing but the tint itself.
    var c = vec4<f32>(u.tint.rgb, 0.0);
    if has_backdrop {
        c = vec4<f32>(
            refracted_backdrop(window_uv, viewport_size, centered, half_size, n2d, rim_t, is_recessed, is_droplet),
            1.0,
        );
    }
    c = over(c, u.tint.rgb, u.tint.a);

    // 2. Accent fill, lit from above.
    if u.accent.a > 0.001 {
        let lit = mix(mix(u.accent.rgb, white, 0.10), mix(u.accent.rgb, black, 0.08), v);
        c = over(c, lit, u.accent.a);
    }

    if is_recessed {
        // 3a. Well: soft shadow under the top lip, faint light on the bottom lip.
        let lip = exp(-max(centered.y + half_size.y, 0.0) / 2.5);
        c = over(c, black, lip * select(0.05, 0.16, is_dark));
        c = over(c, white, line * max(n2d.y, 0.0) * select(0.35, 0.10, is_dark));
        c = over(c, select(black, white, is_dark), line * select(0.07, 0.05, is_dark));
        c = over(c, select(black, white, is_dark), hover_t * 0.03);
        let ring = 1.0 - smoothstep(1.4, 2.6, depth);
        c = over(c, u.accent.rgb, ring * focus_t * (0.85 + pulse_t * 0.15));
    } else {
        // 3b. Slab: light falls from the top edge, slides along the rim, follows the cursor there.
        let sheen = pow(1.0 - v, 3.0) * specular;
        c = over(c, white, sheen * select(0.18, 0.045, is_dark));

        var glint = 0.0;
        let cursor_px = u.viewport_cursor.zw;
        if cursor_px.x > -500.0 {
            let rel = (window_px - cursor_px) / 110.0;
            glint = exp(-dot(rel, rel) * 2.0) * specular;
        }
        let top = pow(max(-n2d.y, 0.0), 1.5);
        let bottom = pow(max(n2d.y, 0.0), 2.0);
        if is_dark {
            c = over(c, white, line * (0.09 + specular * (top * 0.20 + bottom * 0.05) + glint * 0.22));
        } else {
            c = over(c, white, line * specular * top * 0.8);
            c = over(c, black, line * (0.07 + bottom * 0.05));
        }
        c = over(c, white, hover_t * select(0.22, 0.05, is_dark));
        c = over(c, black, press_t * 0.10);
    }

    // 4. Micro-grain against banding.
    let noise = (hash12(window_px) - 0.5) * clamp(u.extra.y, 0.0, 0.05);
    c = vec4<f32>(clamp(c.rgb + vec3<f32>(noise), vec3<f32>(0.0), white), c.a);

    // Anti-aliased edge over the shadow.
    let out = over(vec4<f32>(0.0, 0.0, 0.0, shadow), c.rgb, c.a * mask);
    return vec4<f32>(out.rgb, out.a * opacity);
}
