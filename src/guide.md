# Designing a look for Figaro

Figaro is a small launcher window: a search field, a list of rows and a footer, 684 by 486 points.
A look is one TOML document, and may have its own animated background as a WGSL shader.

## The look

```toml
name = "Two or three words"
background = "#0b1026"  # The panel. Very dark or very light; Figaro picks the text color from it.
accent = "#5ef2c0"  # Highlights. Vivid.
colors = ["#16c79a", "#3b6cff", "#a23bff"]  # 2 to 5, for the background and border effects.
scene = "aurora"  # none, aurora, mesh, ink, waves, lava, glass, pixels, dots, grain, metal, stars, custom
shader = "my-background.wgsl"  # Only with scene = "custom".
edge = "glow"  # The border: none, glow, neon, rainbow, lightning, fire, chrome
selection = "glass"  # The picked row: glass, solid, outline, bar, neon
font = "segoe"  # segoe, bahnschrift, cascadia, georgia, comic, print
strength = 80  # How much of the background shows, 0 to 100.
speed = 40  # 0 to 100. 40 is an effect's natural speed.
opacity = 93  # The panel, 70 to 100.
blur = false  # Blurs the desktop behind the panel. Only shows below opacity 100.
corners = 9  # 0 to 24
size = "normal"  # compact, normal, large
motion = "snappy"  # How the highlight moves: none, snappy, smooth, bouncy
```

Prefer a built-in `scene` when one fits. Write a shader when the request wants something they
can't show, such as rain, a city, fish, a clock-like pattern or a game world.

## An animated background

The shader is WGSL with this one function, and any helpers it needs:

```wgsl
// `at` is the point in the panel, from the top left, and `size` the panel's size, both in points.
// `time` is in seconds. Returns an sRGB color, 0 to 1.
fn paint(at: vec2f, size: vec2f, time: f32) -> vec3f {
    let drift = vec2f(time * 0.05, 0.0);
    let clouds = fbm(at / 160.0 + drift);
    return ramp(clouds * 0.7);
}
```

These are there to use:

- `color(i: i32) -> vec3f`: the look's effect colors. `background()` and `accent()`: its others.
- `ramp(t: f32) -> vec3f`: from the panel's color at 0 through the effect colors to 1.
- `hash(p: vec2f) -> f32`, `noise(p: vec2f) -> f32`, `fbm(p: vec2f) -> f32`: random, smooth and
  cloudy noise, all 0 to 1.

Limits, which Figaro enforces:

- No attributes (`@`), bindings, `var<...>` globals, or names starting with `figaro_`.
- One point gets 2000 loop steps in all, and a frame must take under 4 ms. Aim for under 1 ms.
- Brightness is capped so that text on it stays readable. Dark panels get a dark background, so
  use saturated color rather than white for impact.

Make it good:

- Text sits on top. Keep detail soft and slow, and put the most interesting part near the edges.
- Use the look's colors through `color(i)`, so the user can change them later.
- Loop smoothly forever. Avoid flashing.
