//! glaze-hud's look: the same panel, glass box and type.
//!
//! Its `workspace_style` module is private, so the values are repeated here; keep them equal.

use rune::color::srgb_decode;
use rune::tok::{Family, TextStyle};
use rune::{Color, El, Spring, Transition, el, text};
use windows::UI::ViewManagement::{UIColorType, UISettings};

pub const UI_FONT: Family = Family::Named("Segoe UI Variable, Segoe UI");
const ICON_FONT: Family = Family::Named("Segoe Fluent Icons");
const MONO_FONT: Family = Family::Named("Cascadia Code, Consolas");

/// Moves the glass box between rows. Quicker than glaze-hud's, which moves far less often.
const MARKER: Spring = Spring::new(0.11, 0.0);
/// The glass box's corners, and those of everything that sits like it.
pub const RADIUS: f32 = 3.0;

/// Converts straight sRGB bytes to Rune's linear colour.
pub fn rgb(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes().map(|c| srgb_decode(f32::from(c) / 255.0));
    Color { r, g, b, a: 1.0 }
}

/// Main text.
pub fn ink() -> Color {
    rgb(0xf3f6fa)
}

/// Secondary text.
pub fn dim() -> Color {
    rgb(0xa9b4c4)
}

/// The accent Windows uses, or glaze-hud's fallback blue.
pub fn accent() -> Color {
    let color = UISettings::new().and_then(|s| s.GetColorValue(UIColorType::Accent));
    color.map_or(rgb(0x60aaff), |c| {
        rgb(u32::from_be_bytes([0, c.R, c.G, c.B]))
    })
}

/// Text in the UI font.
pub fn label(content: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(content)
        .font(TextStyle::new(size, weight).family(UI_FONT))
        .color(color)
}

/// Code and file contents.
pub fn mono(content: impl Into<String>) -> El {
    text(content)
        .font(TextStyle::new(12.0, 400.0).family(MONO_FONT).lh(18.0))
        .color(rgb(0xdbe2ec))
}

/// A glyph from Windows' icon font.
pub fn glyph(glyph: char, size: f32, color: Color) -> El {
    text(glyph.to_string())
        .font(TextStyle::new(size, 400.0).family(ICON_FONT))
        .color(color)
}

/// A one-physical-pixel highlight along a surface's top edge.
fn top_edge(key: &str, inset: f32, alpha: f32, scale: f32) -> El {
    el().key(key.to_string())
        .pin(Some(inset), Some(0.0), Some(inset), None)
        .h(1.0 / scale.max(1.0))
        .fill(Color::WHITE.alpha(alpha))
}

/// The panel: dark tint, soft shadow and a light top edge.
pub fn panel(surface: El, scale: f32, opaque: bool) -> El {
    surface
        .radius(9.0)
        .fill(rgb(0x1b2029).alpha(if opaque { 1.0 } else { 0.93 }))
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.42))
        .child(top_edge("panel-edge", 9.0, 0.18, scale))
}

/// The glass box behind the current item. It fills its parent.
pub fn glass(key: &str, accent: Color, scale: f32) -> El {
    el().key(key.to_string())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(RADIUS)
        .fill(Color::WHITE.alpha(0.12))
        .border(1.0, accent.alpha(0.35))
        .child(top_edge(&format!("{key}-edge"), RADIUS, 0.32, scale))
}

/// The glass box that slides between rows.
pub fn sliding_glass(accent: Color, scale: f32) -> El {
    glass("row-marker", accent, scale)
        .animated_changes()
        .matched("row-marker")
        .matched_in_place()
        .matched_motion(MARKER)
        .transition(Transition::none())
}

/// A key's name on a small plate.
pub fn keycap(name: &str) -> El {
    el().px(6.0)
        .py(2.0)
        .radius(RADIUS)
        .fill(Color::WHITE.alpha(0.1))
        .child(label(name, 12.0, 400.0, rgb(0xdbe2ec)))
}

/// A hairline between parts of the panel.
pub fn separator() -> El {
    el().h(1.0).w_full().fill(Color::WHITE.alpha(0.07))
}
