//! The look turned into colours, type and shapes. The default is glaze-hud's: the same panel,
//! glass box and type. Its `workspace_style` module is private, so the values are repeated here.

use rune::color::{srgb_decode, srgb_encode};
use rune::tok::{Family, TextStyle};
use rune::{
    Color, El, Pixels, Spring, SurfaceFit, SystemMaterial, Transition, col, effect, el, text,
};
use windows::UI::ViewManagement::{UIColorType, UISettings};

use crate::effects;
use crate::look::{Edge, Font, Hex, Look, Motion, Scene, Selection, Size};

const ICON_FONT: Family = Family::Named("Segoe Fluent Icons");
const MONO_FONT: Family = Family::Named("Cascadia Code, Consolas");

/// Room around the panel for its shadow and border effect.
pub const SHADOW: f32 = 36.0;
/// The least contrast between text and what's behind it, as WCAG asks for.
const CONTRAST: f32 = 4.5;

/// Converts straight sRGB bytes to Rune's linear colour.
pub fn rgb(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes().map(|c| srgb_decode(f32::from(c) / 255.0));
    Color { r, g, b, a: 1.0 }
}

/// The accent Windows uses, or glaze-hud's fallback blue.
pub fn accent() -> u32 {
    let color = UISettings::new().and_then(|s| s.GetColorValue(UIColorType::Accent));
    color.map_or(0x60aaff, |c| u32::from_be_bytes([0, c.R, c.G, c.B]))
}

/// How bright a colour is, as WCAG counts it.
fn luminance(c: Color) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// The contrast between two colours, from 1 to 21.
fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// `from` moved towards `to` by `share`.
fn mix(from: Color, to: Color, share: f32) -> Color {
    let channel = |a: f32, b: f32| a + (b - a) * share;
    Color {
        r: channel(from.r, to.r),
        g: channel(from.g, to.g),
        b: channel(from.b, to.b),
        a: 1.0,
    }
}

/// `color` moved towards `to` until it stands out from `behind`.
fn lifted(color: Color, to: Color, behind: Color, least: f32) -> Color {
    let steps = (0..=20).map(|step| mix(color, to, step as f32 / 20.0));
    steps
        .into_iter()
        .find(|c| contrast(*c, behind) >= least)
        .unwrap_or(to)
}

/// Black or white, whichever reads better on `behind`. One of them always reads well, unlike the
/// softer inks.
fn readable_on(behind: Color) -> Color {
    let (dark, light) = (Color::BLACK, Color::WHITE);
    if contrast(light, behind) >= contrast(dark, behind) {
        light
    } else {
        dark
    }
}

/// A picture behind the list, with its darkest and lightest areas.
pub struct Backdrop {
    pub pixels: Pixels,
    pub extremes: Vec<Hex>,
}

/// Everything the view draws with.
pub struct Style {
    /// Main text.
    pub ink: Color,
    /// Secondary text.
    pub dim: Color,
    /// Text between the two.
    pub soft: Color,
    /// Icons drawn as glyphs.
    pub icon: Color,
    /// What went wrong.
    pub alarm: Color,
    pub accent: Color,
    /// The picked row's text, if its highlight needs another colour.
    pub picked_ink: Option<Color>,
    /// Corners of whatever sits in the panel.
    pub radius: f32,
    pub row_h: f32,
    /// The least and most luminance text stays readable on.
    pub limits: [f32; 2],
    /// White on dark panels and black on light ones, to tint with.
    shade: Color,
    panel: Color,
    corners: f32,
    /// The background effect's opacity.
    veil: f32,
    scene: Scene,
    edge: Edge,
    selection: Selection,
    motion: Option<Spring>,
    is_blurred: bool,
    family: Family,
    text_scale: f32,
    /// Pixels per point.
    scale: f32,
}

impl Style {
    /// Works out `look`. `system_accent` is Windows' own, and `extremes` the picture's, if it has one.
    pub fn new(
        look: &Look,
        system_accent: u32,
        extremes: &[Hex],
        scale: f32,
        is_opaque: bool,
    ) -> Self {
        let is_light = luminance(rgb(look.background.0)) > 0.25;
        // Middling panels leave no text colour that reads well.
        let (end, bound) = if is_light {
            (Color::WHITE, 0.6)
        } else {
            (Color::BLACK, 0.06)
        };
        let panel = (0..=20)
            .map(|step| mix(rgb(look.background.0), end, step as f32 / 20.0))
            .find(|c| (luminance(*c) > bound) == is_light)
            .unwrap_or(end);
        let (ink, dim, shade) = if is_light {
            (rgb(0x14171c), rgb(0x565d68), Color::BLACK)
        } else {
            (rgb(0xf3f6fa), rgb(0xa9b4c4), Color::WHITE)
        };
        // On a busy background, secondary text gives up some difference to stay readable.
        let is_busy = look.scene != Scene::None && look.strength > 0;
        let dim = mix(dim, ink, if is_busy { 0.45 } else { 0.0 });
        let dim = lifted(dim, ink, panel, CONTRAST);
        let limits = if is_light {
            [(luminance(dim) + 0.05) * CONTRAST - 0.05, 1.0]
        } else {
            [0.0, (luminance(dim) + 0.05) / CONTRAST - 0.05]
        };

        let accent = rgb(look.accent.map_or(system_accent, |c| c.0));
        let icon = match look.accent {
            None if !is_light => rgb(0x8fd3ff),
            _ => lifted(accent, ink, panel, CONTRAST),
        };
        let strength = f32::from(look.strength) / 100.0;
        let veil = match look.scene {
            Scene::None => 0.0,
            // Its highlights are far brighter than its colours.
            Scene::Metal => strength * readable_share(panel, &look.colors, dim),
            Scene::Picture => strength * readable_share(panel, extremes, dim),
            // The rest are drawn in tamed colours, or tame what they draw.
            _ => strength,
        };
        Self {
            ink,
            dim,
            soft: mix(dim, ink, 0.5),
            icon,
            alarm: rgb(if is_light { 0x9c1c13 } else { 0xffb4a8 }),
            accent,
            picked_ink: (look.selection == Selection::Solid).then(|| readable_on(accent)),
            radius: f32::from(look.corners) / 3.0,
            row_h: match look.size {
                Size::Compact => 34.0,
                Size::Normal => 40.0,
                Size::Large => 48.0,
            },
            limits,
            shade,
            panel: panel.alpha(if is_opaque {
                1.0
            } else {
                f32::from(look.opacity) / 100.0
            }),
            corners: f32::from(look.corners),
            veil,
            scene: look.scene,
            edge: look.edge,
            selection: look.selection,
            motion: match look.motion {
                Motion::None => None,
                // Quicker than glaze-hud's, which moves far less often.
                Motion::Snappy => Some(Spring::new(0.11, 0.0)),
                Motion::Smooth => Some(Spring::new(0.28, 0.0)),
                Motion::Bouncy => Some(Spring::new(0.32, 0.35)),
            },
            is_blurred: look.blur && !is_opaque,
            family: Family::Named(match look.font {
                Font::Segoe => "Segoe UI Variable, Segoe UI",
                Font::Bahnschrift => "Bahnschrift, Segoe UI",
                Font::Cascadia => "Cascadia Code, Consolas",
                Font::Georgia => "Georgia",
                Font::Comic => "Comic Sans MS",
                Font::Print => "Segoe Print",
            }),
            text_scale: match look.size {
                Size::Compact => 0.94,
                Size::Normal => 1.0,
                Size::Large => 1.14,
            },
            scale,
        }
    }

    /// The panel's text style, `size` points at normal size.
    pub fn font(&self, size: f32, weight: f32) -> TextStyle {
        TextStyle::new(size * self.text_scale, weight).family(self.family)
    }

    /// Text in the look's font.
    pub fn label(&self, content: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
        text(content).font(self.font(size, weight)).color(color)
    }

    /// Code and file contents.
    pub fn mono(&self, content: impl Into<String>) -> El {
        text(content)
            .font(TextStyle::new(12.0, 400.0).family(MONO_FONT).lh(18.0))
            .color(self.soft)
    }

    /// A fill or line that stands out from the panel a little.
    pub fn tint(&self, alpha: f32) -> Color {
        self.shade.alpha(alpha)
    }

    /// The fill of a sunken area.
    pub fn well(&self) -> Color {
        Color::BLACK.alpha(if self.shade == Color::WHITE {
            0.26
        } else {
            0.05
        })
    }

    /// A one-physical-pixel highlight along a surface's top edge.
    fn top_edge(&self, key: &str, inset: f32, alpha: f32) -> El {
        el().key(key.to_string())
            .pin(Some(inset), Some(0.0), Some(inset), None)
            .h(1.0 / self.scale.max(1.0))
            .fill(Color::WHITE.alpha(alpha))
    }

    /// The panel: its tint, background, soft shadow, light top edge and border effect.
    pub fn panel(&self, content: El, picture: Option<&Backdrop>) -> El {
        let whole = |place: El| {
            place
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(self.corners)
        };
        let mut panel = col()
            .key("panel")
            .w_full()
            .h_full()
            .radius(self.corners)
            .fill(self.panel)
            .shadow(4.0, 12.0, Color::BLACK.alpha(0.42));
        if self.is_blurred {
            panel = panel.system_material(SystemMaterial::Popover);
        }
        if self.veil > 0.0 {
            panel = match (self.scene, picture) {
                (Scene::Picture, Some(picture)) => panel.child(
                    whole(el().key("scene"))
                        .pixels_fit(&picture.pixels, SurfaceFit::Fill)
                        .opacity(self.veil),
                ),
                (Scene::Picture, None) => panel,
                _ => {
                    let [darkest, brightest] = self.limits;
                    let place = effect(effects::SCENE).key("scene");
                    panel.child(whole(
                        place.effect_data([self.veil, darkest, brightest, 0.0]),
                    ))
                }
            };
        }
        if self.edge != Edge::None {
            let place = effect(effects::EDGE).key("edge").effect_bleed(SHADOW);
            panel = panel.child(whole(place.effect_data([1.0, 0.0, 0.0, 0.0])));
        }
        panel
            .child(self.top_edge("panel-edge", self.corners, 0.18))
            .child(content)
    }

    /// The box behind the current item. It fills its parent.
    pub fn marker(&self, key: &str) -> El {
        let place = el()
            .key(key.to_string())
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(self.radius);
        match self.selection {
            Selection::Glass => place
                .fill(self.tint(0.12))
                .border(1.0, self.accent.alpha(0.35))
                .child(self.top_edge(&format!("{key}-edge"), self.radius, 0.32)),
            Selection::Solid => place.fill(self.accent),
            Selection::Outline => place.border(2.0, self.accent),
            Selection::Bar => place.fill(self.tint(0.08)).child(
                el().key(format!("{key}-bar"))
                    .pin(Some(0.0), Some(7.0), None, Some(7.0))
                    .w(3.0)
                    .radius(1.5)
                    .fill(self.accent),
            ),
            Selection::Neon => place.fill(self.accent.alpha(0.14)).child(
                effect(effects::PICKED)
                    .key(format!("{key}-glow"))
                    .pin(Some(1.0), Some(1.0), Some(1.0), Some(1.0))
                    .radius(self.radius)
                    .effect_bleed(12.0)
                    .effect_data([1.0, 0.0, 0.0, 0.0]),
            ),
        }
    }

    /// The box that slides between rows.
    pub fn sliding_marker(&self) -> El {
        let marker = self.marker("row-marker").transition(Transition::none());
        match self.motion {
            Some(motion) => marker
                .animated_changes()
                .matched("row-marker")
                .matched_in_place()
                .matched_motion(motion),
            None => marker,
        }
    }

    /// A key's name on a small plate.
    pub fn keycap(&self, name: &str) -> El {
        el().px(6.0)
            .py(2.0)
            .radius(self.radius)
            .fill(self.tint(0.1))
            .child(self.label(name, 12.0, 400.0, self.soft))
    }

    /// A hairline between parts of the panel.
    pub fn separator(&self) -> El {
        el().h(1.0).w_full().fill(self.tint(0.07))
    }
}

/// A glyph from Windows' icon font.
pub fn glyph(glyph: char, size: f32, color: Color) -> El {
    text(glyph.to_string())
        .font(TextStyle::new(size, 400.0).family(ICON_FONT))
        .color(color)
}

/// `color` as bright as text on it allows, in the same hue.
pub fn tamed(color: Hex, [darkest, brightest]: [f32; 2]) -> Hex {
    let linear = rgb(color.0);
    let light = luminance(linear);
    let tamed = if light > brightest {
        mix(Color::BLACK, linear, brightest / light)
    } else if light < darkest {
        mix(linear, Color::WHITE, (darkest - light) / (1.0 - light))
    } else {
        return color;
    };
    let byte = |c: f32| (srgb_encode(c) * 255.0).round() as u32;
    Hex(byte(tamed.r) << 16 | byte(tamed.g) << 8 | byte(tamed.b))
}

/// The most of `colors` that can show on `panel` with `words` on top still readable.
fn readable_share(panel: Color, colors: &[Hex], words: Color) -> f32 {
    let is_readable = |share: f32| {
        colors
            .iter()
            .all(|c| contrast(words, mix(panel, rgb(c.0), share)) >= CONTRAST)
    };
    let mut steps = (0..=50).rev().map(|step| step as f32 / 50.0);
    steps.find(|share| is_readable(*share)).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::{Library, Setting};

    #[test]
    fn text_is_readable_on_every_look() {
        let themes = Setting::Theme.choices(&Look::default(), &Library::default());
        let greys = (0..=255u32).map(|c| Look {
            background: Hex(c << 16 | c << 8 | c),
            scene: Scene::Mesh,
            accent: Some(Hex(c << 16 | c << 8 | c)),
            selection: Selection::Solid,
            ..Look::default()
        });
        let random = std::iter::repeat_with(Look::random).take(200);
        for look in themes.into_iter().map(|t| t.1).chain(greys).chain(random) {
            let style = Style::new(&look, 0x4c8dff, &[], 1.0, true);
            for color in &look.colors {
                let behind = mix(style.panel, rgb(tamed(*color, style.limits).0), 1.0);
                for text in [style.ink, style.soft, style.dim] {
                    let contrast = contrast(text, behind);
                    assert!(contrast >= CONTRAST - 0.05, "{contrast} in {look:?}");
                }
            }
            for limit in style.limits {
                let grey = Color {
                    r: limit,
                    g: limit,
                    b: limit,
                    a: 1.0,
                };
                let is_far_side = (limit == 1.0) != (luminance(style.panel) > 0.25);
                assert!(
                    is_far_side || contrast(style.dim, grey) >= CONTRAST - 0.01 || limit == 0.0
                );
            }
            let picked = style.picked_ink.unwrap_or(style.ink);
            assert!(contrast(picked, style.accent) >= CONTRAST || style.picked_ink.is_none());
        }
    }
}
