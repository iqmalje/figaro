// Goes after a background's own source, which has `paint`.

struct GlintFrame {
    rect: vec4f,
    // The target's size, the corners' radius and pixels per point.
    target_size: vec2f,
    radius: f32,
    scale: f32,
    time: f32,
    opacity: f32,
    darkest: f32,
    brightest: f32,
    // First, 1 if the target holds sRGB-encoded colours; then how many colours the look has.
    encoded: vec4f,
    background: vec4f,
    accent: vec4f,
    colors: array<vec4f, 5>,
}

@group(0) @binding(0) var<uniform> glint_frame: GlintFrame;
var<private> glint_steps: u32;

/// The look's effect colour `i`, starting over after the last.
fn color(i: i32) -> vec3f {
    return glint_frame.colors[u32(abs(i)) % 5u].rgb;
}

/// The panel's colour.
fn background() -> vec3f {
    return glint_frame.background.rgb;
}

/// The look's accent colour.
fn accent() -> vec3f {
    return glint_frame.accent.rgb;
}

/// The panel's colour at 0, then through the look's colours to the last at 1.
fn ramp(t: f32) -> vec3f {
    let count = glint_frame.encoded.y;
    let place = clamp(t, 0.0, 1.0) * count;
    let i = min(i32(floor(place)), i32(count) - 1);
    let from_color = select(color(i - 1), background(), i == 0);
    return mix(from_color, color(i), place - f32(i));
}

/// A random number from 0 to 1, always the same for `p`.
fn hash(p: vec2f) -> f32 {
    var q = fract(vec3f(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

/// Smooth noise from 0 to 1, one bump per unit.
fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let low = mix(hash(i), hash(i + vec2f(1.0, 0.0)), u.x);
    let high = mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), u.x);
    return mix(low, high, u.y);
}

/// Cloudy noise from 0 to 1.
fn fbm(p: vec2f) -> f32 {
    return noise(p) * 0.533 + noise(p * 2.03 + 17.0) * 0.267
        + noise(p * 4.01 + 41.0) * 0.133 + noise(p * 8.05 + 73.0) * 0.067;
}

@vertex
fn glint_corner(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    let at = (glint_frame.rect.xy + corner * glint_frame.rect.zw) / glint_frame.target_size;
    return vec4f(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
}

@fragment
fn glint_point(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = position.xy - glint_frame.rect.xy;
    let size = glint_frame.rect.zw;
    var srgb = paint(at / glint_frame.scale, size / glint_frame.scale, glint_frame.time);
    // Clamping also turns what isn't a number into 0.
    srgb = min(max(srgb, vec3f(0.0)), vec3f(1.0));
    var linear = select(
        pow((srgb + 0.055) / 1.055, vec3f(2.4)),
        srgb / 12.92,
        srgb <= vec3f(0.04045),
    );
    // Text on it stays readable whatever it paints.
    let light = dot(linear, vec3f(0.2126, 0.7152, 0.0722));
    if (light > glint_frame.brightest) {
        linear *= glint_frame.brightest / light;
    } else if (light < glint_frame.darkest) {
        linear = mix(linear, vec3f(1.0), (glint_frame.darkest - light) / (1.0 - light));
    }
    let encoded = select(
        1.055 * pow(max(linear, vec3f(0.0)), vec3f(1.0 / 2.4)) - 0.055,
        linear * 12.92,
        linear <= vec3f(0.0031308),
    );
    let out = select(linear, encoded, glint_frame.encoded.x > 0.5);
    let corner = abs(at - size * 0.5) - size * 0.5 + glint_frame.radius;
    let outside = length(max(corner, vec2f(0.0))) + min(max(corner.x, corner.y), 0.0)
        - glint_frame.radius;
    let alpha = clamp(0.5 - outside, 0.0, 1.0) * glint_frame.opacity;
    return vec4f(out * alpha, alpha);
}
