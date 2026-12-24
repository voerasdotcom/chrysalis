// Everything is premultiplied sRGB, blended without conversion, as window systems do.
struct Globals {
    size: vec2f,    // target size in pixels
    scale: f32,     // instance space to target pixels
    spread: f32,    // blur sample distance
}
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var atlas: texture_2d<f32>;
// Image or blurred scene, depending on the batch.
@group(1) @binding(0) var tex: texture_2d<f32>;

const RECT = 0u;
const GLYPH = 1u;
const IMAGE = 2u;
const GLASS = 3u;

struct Inst {
    @location(0) rect: vec4f,
    @location(1) uv: vec4f,         // glyph, image: origin and size. glass: edge width, rim width
    @location(2) p: vec4f,          // radius, border, shadow blur, shadow dy
    @location(3) q: vec4f,          // glyph: is colour. image: sin yaw, cos yaw, view distance. glass: bend, tint, rim, highlight
    @location(4) fill0: vec4f,
    @location(5) fill1: vec4f,
    @location(6) border0: vec4f,
    @location(7) border1: vec4f,
    @location(8) shadow: vec4f,
    @location(9) kind: u32,
}

struct Vary {
    @builtin(position) pos: vec4f,
    @location(0) local: vec2f,      // from the centre
    @location(1) uv: vec2f,
    @location(2) fill: vec4f,
    @location(3) border: vec4f,
    @location(4) @interpolate(flat) shadow: vec4f,
    @location(5) @interpolate(flat) half: vec2f,
    @location(6) @interpolate(flat) p: vec4f,
    @location(7) @interpolate(flat) q: vec4f,
    @location(8) @interpolate(flat) edge: vec2f,
    @location(9) @interpolate(flat) kind: u32,
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, i: Inst) -> Vary {
    let corner = vec2f(f32(vi & 1u), f32(vi >> 1u)) - 0.5;
    var margin = 0.0;
    if i.kind != GLYPH { margin = 1.0 / g.scale + select(0.0, i.p.z + abs(i.p.w), i.shadow.a > 0.0); }
    let local = corner * (i.rect.zw + 2.0 * margin);
    let t = local / max(i.rect.zw, vec2f(1e-3)) + 0.5;
    var pos = local;
    var w = 1.0;
    if i.kind == IMAGE && i.q.x != 0.0 {
        // Positive yaw turns the right edge away from the viewer.
        w = max(1.0 + local.x * i.q.x / i.q.z, 0.05);
        pos = vec2f(local.x * i.q.y, local.y) / w;
    }
    let ndc = (pos + i.rect.xy + i.rect.zw * 0.5) * g.scale / g.size * 2.0 - 1.0;
    var o: Vary;
    o.pos = vec4f(ndc.x * w, -ndc.y * w, 0.0, w);
    o.local = local;
    o.uv = i.uv.xy + t * i.uv.zw;
    o.fill = mix(i.fill0, i.fill1, t.y);
    o.border = mix(i.border0, i.border1, t.y);
    o.shadow = i.shadow;
    o.half = i.rect.zw * 0.5;
    o.p = i.p;
    o.q = i.q;
    o.edge = i.uv.xy;
    o.kind = i.kind;
    return o;
}

fn premul(c: vec4f) -> vec4f {
    let k = saturate(c);
    return vec4f(k.rgb * k.a, k.a);
}

fn over(top: vec4f, below: vec4f) -> vec4f { return top + below * (1.0 - top.a); }

/// Rounded box: distance, then outward normal.
fn box(p: vec2f, half: vec2f, radius: f32) -> vec3f {
    let r = min(radius, min(half.x, half.y));
    let q = abs(p) - half + r;
    let s = select(vec2f(-1.0), vec2f(1.0), p >= vec2f(0.0));
    let m = max(q, vec2f(0.0));
    let l = length(m);
    if l > 0.0 { return vec3f(l - r, m / l * s); }
    if q.x > q.y { return vec3f(q.x - r, s.x, 0.0); }
    return vec3f(q.y - r, 0.0, s.y);
}

/// Less than one 8-bit step, so flat colours stay exact and gradients do not band.
fn noise(p: vec2f) -> f32 {
    return (fract(52.9829189 * fract(dot(p, vec2f(0.06711056, 0.00583715)))) - 0.5) * 0.98 / 255.0;
}

@fragment
fn fs(v: Vary) -> @location(0) vec4f {
    // Derivatives have to be taken outside of branches.
    let du = dpdx(v.uv) * 0.75;
    let dv = dpdy(v.uv) * 0.75;
    let px = max(fwidth(v.local), vec2f(1e-4));

    if v.kind == GLYPH {
        let c = textureSampleLevel(atlas, samp, v.uv, 0.0);
        if v.q.x > 0.0 { return c * v.fill.a; }
        return premul(v.fill) * c.a;
    }

    let d = box(v.local, v.half, v.p.x);
    let aa = length(d.yz * px);
    let cover = saturate(0.5 - d.x / aa);
    let n = noise(v.pos.xy);
    var c = premul(v.fill);

    if v.kind == IMAGE {
        c *= textureSampleGrad(tex, samp, v.uv, du, dv);
        return vec4f(max(c.rgb + n * c.a, vec3f(0.0)), c.a) * cover;
    }

    if v.kind == GLASS {
        let bend = pow(saturate(1.0 + d.x / v.edge.x), 2.5) * v.q.x;
        var s = textureSampleLevel(tex, samp, (v.pos.xy - d.yz * bend * g.scale) / g.size, 0.0).rgb;
        s = max(mix(vec3f(dot(s, vec3f(0.3, 0.59, 0.11))), s, 1.25), vec3f(0.0));
        s = mix(s, v.fill.rgb, saturate(v.q.y * v.fill.a));
        let lit = dot(d.yz, normalize(vec2f(-0.5, -0.85)));
        let rim = 1.0 - smoothstep(0.0, v.edge.y, -d.x);
        s += rim * v.q.z * mix(0.22, 0.12 + 0.55 * lit * lit, v.q.w);
        // Light caught by the bevel along the top.
        s += v.q.w * v.q.z * 0.14 * max(lit, 0.0) * pow(saturate(1.0 + d.x / v.edge.x), 2.0);
        c = vec4f(saturate(s + n * 1.5), 1.0);
    } else if v.p.y > 0.0 {
        c = over(premul(v.border) * saturate(0.5 + (d.x + v.p.y) / aa), c);
    }
    c *= cover;

    if v.shadow.a > 0.0 && cover < 1.0 {
        let s = box(v.local - vec2f(0.0, v.p.w), v.half, v.p.x + v.p.z * 0.5).x;
        let a = 1.0 - smoothstep(-v.p.z, v.p.z, s);
        c = c + premul(v.shadow) * a * (1.0 - cover);
    }
    return vec4f(max(c.rgb + n * c.a, vec3f(0.0)), c.a);
}

// Dual Kawase blur.
struct Full { @builtin(position) pos: vec4f, @location(0) uv: vec2f }

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> Full {
    let uv = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
    return Full(vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

fn at(uv: vec2f) -> vec3f { return textureSampleLevel(tex, samp, uv, 0.0).rgb; }

@fragment
fn fs_down(v: Full) -> @location(0) vec4f {
    let h = g.spread / vec2f(textureDimensions(tex));
    let k = vec2f(h.x, -h.y);
    let c = at(v.uv) * 4.0 + at(v.uv + h) + at(v.uv - h) + at(v.uv + k) + at(v.uv - k);
    return vec4f(c / 8.0 + noise(v.pos.xy), 1.0);
}

@fragment
fn fs_up(v: Full) -> @location(0) vec4f {
    let h = 0.5 * g.spread / vec2f(textureDimensions(tex));
    let k = vec2f(h.x, -h.y);
    let x = vec2f(h.x * 2.0, 0.0);
    let y = vec2f(0.0, h.y * 2.0);
    let c = (at(v.uv + h) + at(v.uv - h) + at(v.uv + k) + at(v.uv - k)) * 2.0 + at(v.uv + x) + at(v.uv - x) + at(v.uv + y) + at(v.uv - y);
    return vec4f(c / 12.0 + noise(v.pos.xy), 1.0);
}
