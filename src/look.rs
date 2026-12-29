//! How Figaro looks: a small file of choices, ready-made ones, and every way to change them.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::shader::ENDING;

/// The look in use, in Figaro's folder.
pub const FILE: &str = "look.toml";
/// The folder of custom backgrounds, in Figaro's.
pub const BACKGROUNDS: &str = "backgrounds";
/// The looks the user saved, in Figaro's folder.
const SAVED: &str = "looks.toml";
/// The most colours a background uses.
const MAX_COLORS: usize = 5;

/// A colour, `0xRRGGBB`, written as `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hex(pub u32);

impl FromStr for Hex {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let digits = text.trim().trim_start_matches('#');
        ensure!(
            digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()),
            "\"{text}\" isn't a color such as #ff8800"
        );
        Ok(Self(u32::from_str_radix(digits, 16)?))
    }
}

impl TryFrom<String> for Hex {
    type Error = anyhow::Error;

    fn try_from(text: String) -> Result<Self> {
        text.parse()
    }
}

impl From<Hex> for String {
    fn from(hex: Hex) -> Self {
        hex.to_string()
    }
}

impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:06x}", self.0)
    }
}

/// Declares an enum whose variants have a name to show; the first is the default.
macro_rules! named {
    ($(#[$doc:meta])* $name:ident { $first:ident = $first_name:literal, $($rest:ident = $rest_name:literal),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name { #[default] $first, $($rest),* }

        impl $name {
            /// Every variant, with its name.
            pub const ALL: &[(&str, Self)] = &[($first_name, Self::$first), $(($rest_name, Self::$rest)),*];
        }
    };
}

named!(
    /// What moves behind the list.
    Scene {
        None = "None", Aurora = "Aurora", Mesh = "Drifting colors", Ink = "Ink", Waves = "Waves",
        Lava = "Lava lamp", Glass = "Stained glass", Pixels = "Pixels", Dots = "Halftone dots",
        Grain = "Film grain", Metal = "Liquid metal", Stars = "Stars", Picture = "Picture", Custom = "Custom",
    }
);
named!(
    /// What runs around the panel.
    Edge {
        None = "None", Glow = "Soft glow", Neon = "Neon tube", Rainbow = "Flowing colors",
        Lightning = "Lightning", Fire = "Fire", Chrome = "Liquid chrome",
    }
);
named!(
    /// How the picked row stands out.
    Selection {
        Glass = "Glass", Solid = "Solid", Outline = "Outline", Bar = "Side bar", Neon = "Neon",
    }
);
named!(
    /// The typeface. All of them come with Windows.
    Font {
        Segoe = "Segoe UI", Bahnschrift = "Bahnschrift", Cascadia = "Cascadia Code",
        Georgia = "Georgia", Comic = "Comic Sans", Print = "Segoe Print",
    }
);
named!(
    /// How tall rows and large text are.
    Size { Normal = "Normal", Compact = "Compact", Large = "Large" }
);
named!(
    /// How the highlight moves.
    Motion { Snappy = "Snappy", Smooth = "Smooth", Bouncy = "Bouncy", None = "None" }
);

const STEPS: &[u8] = &[0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
const CORNERS: &[u8] = &[0, 4, 9, 14, 18, 24];
/// Any clearer, and a white window behind the panel makes text unreadable. 93 is Glimmer's.
const OPACITIES: &[u8] = &[70, 75, 80, 85, 90, 93, 100];

/// Every choice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub name: String,
    pub background: Hex,
    /// Windows' own accent if absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<Hex>,
    /// What the background and edge are made of.
    pub colors: Vec<Hex>,
    pub scene: Scene,
    pub edge: Edge,
    pub selection: Selection,
    pub font: Font,
    /// How much of the background shows, in percent of what stays readable.
    pub strength: u8,
    pub speed: u8,
    /// The panel's opacity, in percent.
    pub opacity: u8,
    /// Whether what's behind the panel is blurred. Only shows below full opacity.
    pub blur: bool,
    pub corners: u8,
    pub size: Size,
    pub motion: Motion,
    /// The picture for `Scene::Picture`, or the desktop's wallpaper if absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<PathBuf>,
    /// The file in the backgrounds folder for `Scene::Custom`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shader: Option<String>,
}

/// What the user has to choose from besides what Figaro comes with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Library {
    /// Saved looks, newest first.
    pub looks: Vec<Look>,
    /// Files in the backgrounds folder.
    pub shaders: Vec<String>,
}

impl Default for Look {
    /// Glimmer's look.
    fn default() -> Self {
        Self {
            name: "Figaro".into(),
            background: Hex(0x1b2029),
            accent: None,
            colors: hexes(&[0x16c79a, 0x3b6cff, 0xa23bff]),
            scene: Scene::None,
            edge: Edge::None,
            selection: Selection::Glass,
            font: Font::Segoe,
            strength: 80,
            speed: 40,
            opacity: 93,
            blur: false,
            corners: 9,
            size: Size::Normal,
            motion: Motion::Snappy,
            picture: None,
            shader: None,
        }
    }
}

impl Look {
    /// Reads a look, which may come from someone else or be written by hand.
    pub fn parse(text: &str) -> Result<Self> {
        let mut look: Self = toml::from_str(text)?;
        look.colors.truncate(MAX_COLORS);
        if look.colors.len() < 2 {
            look.colors = Self::default().colors;
        }
        look.strength = nearest(STEPS, look.strength);
        look.speed = nearest(STEPS, look.speed);
        look.corners = nearest(CORNERS, look.corners);
        look.opacity = nearest(OPACITIES, look.opacity);
        Ok(look)
    }

    /// Reads a look somebody else made. It can't point at this PC's files.
    pub fn parse_shared(text: &str) -> Result<Self> {
        let is_look = ["background", "scene"].iter().all(|key| text.contains(key));
        ensure!(is_look, "that isn't a look");
        let mut look = Self::parse(text)?;
        look.picture = None;
        Ok(look)
    }

    /// The text of its file.
    pub fn write(&self) -> Result<String> {
        Ok(toml::to_string(self)?)
    }

    /// Whether anything on it moves by itself.
    pub fn is_moving(&self) -> bool {
        let still = [Scene::None, Scene::Dots, Scene::Grain, Scene::Picture];
        let is_scene_moving = self.strength > 0 && !still.contains(&self.scene);
        self.speed > 0 && (is_scene_moving || !matches!(self.edge, Edge::None | Edge::Glow))
    }

    /// Something new every time.
    pub fn random() -> Self {
        // Every `RandomState` has its own random keys.
        let mut bits = RandomState::new().build_hasher().finish();
        let mut pick = |count: usize| {
            let n = bits % count as u64;
            bits /= count as u64;
            n as usize
        };
        let hue = pick(360) as f32;
        let spread = [25.0, 50.0, 120.0, 150.0][pick(4)];
        let is_light = pick(6) == 0;
        // Not `None`, and not the last two, which need a file.
        let scene = Scene::ALL[1 + pick(Scene::ALL.len() - 3)].1;
        Self {
            name: "Surprise".into(),
            background: hsl(hue, 0.35, if is_light { 0.94 } else { 0.08 }),
            accent: Some(hsl(hue + spread, 0.9, if is_light { 0.4 } else { 0.65 })),
            colors: (0..4)
                .map(|i| hsl(hue + spread * i as f32 / 2.0, 0.8, 0.35 + 0.1 * i as f32))
                .collect(),
            scene,
            edge: Edge::ALL[pick(Edge::ALL.len())].1,
            selection: Selection::ALL[pick(Selection::ALL.len())].1,
            corners: CORNERS[pick(CORNERS.len())],
            ..Self::default()
        }
    }
}

/// Something about the look to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Theme,
    Background,
    Accent,
    Colors,
    Scene,
    Picture,
    Strength,
    Speed,
    Edge,
    Selection,
    Font,
    Size,
    Corners,
    Opacity,
    Blur,
    Motion,
}

impl Setting {
    /// Every setting, in the order they're listed.
    pub const ALL: [Self; 16] = [
        Self::Theme,
        Self::Scene,
        Self::Picture,
        Self::Edge,
        Self::Selection,
        Self::Colors,
        Self::Background,
        Self::Accent,
        Self::Strength,
        Self::Speed,
        Self::Font,
        Self::Size,
        Self::Corners,
        Self::Opacity,
        Self::Blur,
        Self::Motion,
    ];

    /// What it's called.
    pub fn name(self) -> &'static str {
        match self {
            Self::Theme => "Theme",
            Self::Background => "Panel color",
            Self::Accent => "Accent color",
            Self::Colors => "Effect colors",
            Self::Scene => "Background effect",
            Self::Picture => "Background picture",
            Self::Strength => "Effect strength",
            Self::Speed => "Effect speed",
            Self::Edge => "Border effect",
            Self::Selection => "Highlight",
            Self::Font => "Font",
            Self::Size => "Size",
            Self::Corners => "Corners",
            Self::Opacity => "Opacity",
            Self::Blur => "Blur behind",
            Self::Motion => "Highlight motion",
        }
    }

    /// Everything it can be, as a name and `look` with it. Pictures aren't listed here, as they
    /// come from the user's files.
    pub fn choices(self, look: &Look, library: &Library) -> Vec<(String, Look)> {
        /// `look` with each of `all` put into it.
        fn each<T: Copy>(
            look: &Look,
            all: &[(&str, T)],
            set: impl Fn(&mut Look, T),
        ) -> Vec<(String, Look)> {
            all.iter()
                .map(|(name, value)| {
                    let mut look = look.clone();
                    set(&mut look, *value);
                    (name.to_string(), look)
                })
                .collect()
        }
        let numbers = |all: &[u8], unit: &str, set: fn(&mut Look, u8)| {
            all.iter()
                .map(|n| {
                    let mut look = look.clone();
                    set(&mut look, *n);
                    (format!("{n}{unit}"), look)
                })
                .collect()
        };
        match self {
            Self::Theme => library
                .looks
                .iter()
                .cloned()
                .chain(themes())
                .map(|l| (l.name.clone(), l))
                .collect(),
            Self::Background => each(look, PANELS, |l, c| l.background = Hex(c)),
            Self::Accent => {
                let mut all = each(look, &[("Windows' accent", ())], |l, ()| l.accent = None);
                all.extend(each(look, ACCENTS, |l, c| l.accent = Some(Hex(c))));
                all
            }
            Self::Colors => each(look, PALETTES, |l, c| l.colors = hexes(c)),
            Self::Scene => {
                // The last one is instead every background there is.
                let built_in = &Scene::ALL[..Scene::ALL.len() - 1];
                let mut all = each(look, built_in, |l, v| {
                    l.scene = v;
                    l.shader = None;
                });
                all.extend(library.shaders.iter().map(|file| {
                    let mut look = look.clone();
                    look.scene = Scene::Custom;
                    look.shader = Some(file.clone());
                    (file.trim_end_matches(ENDING).replace('-', " "), look)
                }));
                all
            }
            Self::Picture => Vec::new(),
            Self::Strength => numbers(STEPS, "%", |l, n| l.strength = n),
            Self::Speed => numbers(STEPS, "%", |l, n| l.speed = n),
            Self::Edge => each(look, Edge::ALL, |l, v| l.edge = v),
            Self::Selection => each(look, Selection::ALL, |l, v| l.selection = v),
            Self::Font => each(look, Font::ALL, |l, v| l.font = v),
            Self::Size => each(look, Size::ALL, |l, v| l.size = v),
            Self::Corners => numbers(CORNERS, "", |l, n| l.corners = n),
            Self::Opacity => numbers(OPACITIES, "%", |l, n| l.opacity = n),
            Self::Blur => each(look, &[("Off", false), ("On", true)], |l, on| l.blur = on),
            Self::Motion => each(look, Motion::ALL, |l, v| l.motion = v),
        }
    }

    /// `look` with typed colours, such as `#ff8800`.
    pub fn typed(self, look: &Look, text: &str) -> Option<Look> {
        let colors: Vec<Hex> = text
            .split([' ', ','])
            .filter(|word| !word.is_empty())
            .map(|word| word.parse().ok())
            .collect::<Option<_>>()?;
        let mut look = look.clone();
        match (self, colors.as_slice()) {
            (Self::Background, [color]) => look.background = *color,
            (Self::Accent, [color]) => look.accent = Some(*color),
            (Self::Colors, [_, _, ..]) if colors.len() <= MAX_COLORS => look.colors = colors,
            _ => return None,
        }
        Some(look)
    }

    /// What it is now.
    pub fn value(self, look: &Look, library: &Library) -> String {
        if self == Self::Picture {
            return match &look.picture {
                _ if look.scene != Scene::Picture => "None".into(),
                Some(path) => path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
                None => "Wallpaper".into(),
            };
        }
        let current = self
            .choices(look, library)
            .into_iter()
            .find(|c| c.1 == *look);
        current.map_or("Custom".into(), |(name, _)| name)
    }

    /// `look` with the choice `step` further, stopping at both ends.
    pub fn step(self, look: &Look, library: &Library, step: isize) -> Option<Look> {
        let mut all = self.choices(look, library);
        let now = all.iter().position(|(_, l)| l == look);
        let to = now.map_or(Some(0), |now| now.checked_add_signed(step))?;
        (to < all.len()).then(|| all.swap_remove(to).1)
    }
}

/// Panels: very dark or very light, so there's always a readable text colour.
const PANELS: &[(&str, u32)] = &[
    ("Slate", 0x1b2029),
    ("Black", 0x050506),
    ("Midnight", 0x0b1026),
    ("Plum", 0x1c0f24),
    ("Wine", 0x240d14),
    ("Forest", 0x0c1f17),
    ("Deep sea", 0x06202b),
    ("Coffee", 0x211813),
    ("White", 0xfafafa),
    ("Paper", 0xf5efe2),
    ("Blush", 0xfdeef2),
    ("Mist", 0xe9eff6),
];

const ACCENTS: &[(&str, u32)] = &[
    ("Blue", 0x4c8dff),
    ("Cyan", 0x22d3ee),
    ("Green", 0x34d399),
    ("Lime", 0xa3e635),
    ("Yellow", 0xfacc15),
    ("Orange", 0xff8a3d),
    ("Red", 0xff4d4d),
    ("Pink", 0xff5ca8),
    ("Purple", 0xa678ff),
    ("White", 0xffffff),
];

const PALETTES: &[(&str, &[u32])] = &[
    ("Northern lights", &[0x16c79a, 0x3b6cff, 0xa23bff]),
    ("Neon city", &[0xff2e97, 0x7a2cff, 0x00d9ff, 0x1a1466]),
    ("Sunset", &[0x2b1b5a, 0xff6f91, 0xffc46b, 0xff9a5a]),
    ("Embers", &[0x3a0d08, 0xc2321b, 0xff7a1a, 0xffc65a]),
    ("Lagoon", &[0x0b3d5c, 0x2ec4b6, 0xcbf3f0, 0x1b6ca8]),
    ("Forest", &[0x0f3d2e, 0x34d399, 0xd9f99d, 0x0f766e]),
    ("Candy", &[0xffd1e8, 0xff9ecb, 0xb9a5ff, 0xa5e3ff]),
    ("Gold", &[0x3b2a0a, 0xb8862b, 0xf3c56b, 0xfff4dc]),
    ("Handheld", &[0x0f380f, 0x306230, 0x8bac0f, 0x9bbc0f]),
    ("Silver", &[0x15171c, 0x3a3f4b, 0x8a93a3, 0xe9ecf0]),
];

/// The looks Figaro comes with.
fn themes() -> Vec<Look> {
    let theme = |name: &str, background, accent, colors: &[u32], scene, edge| Look {
        name: name.into(),
        background: Hex(background),
        accent: Some(Hex(accent)),
        colors: hexes(colors),
        scene,
        edge,
        ..Look::default()
    };
    vec![
        Look::default(),
        theme(
            "Northern Lights",
            0x070d1c,
            0x5ef2c0,
            &[0x16c79a, 0x3b6cff, 0xa23bff],
            Scene::Aurora,
            Edge::Rainbow,
        ),
        Look {
            selection: Selection::Neon,
            font: Font::Bahnschrift,
            ..theme(
                "Neon City",
                0x0d0620,
                0xff2e97,
                &[0xff2e97, 0x7a2cff, 0x00d9ff, 0x1a1466],
                Scene::Mesh,
                Edge::Neon,
            )
        },
        Look {
            selection: Selection::Solid,
            ..theme(
                "Dragon",
                0x160605,
                0xff7a1a,
                &[0x8a1405, 0xff5a14, 0xffc65a],
                Scene::Mesh,
                Edge::Fire,
            )
        },
        Look {
            selection: Selection::Outline,
            ..theme(
                "Thunder",
                0x080c16,
                0x7ab8ff,
                &[0x4f8dff, 0x1b2a5c, 0xb9dcff],
                Scene::Ink,
                Edge::Lightning,
            )
        },
        Look {
            motion: Motion::Bouncy,
            corners: 18,
            ..theme(
                "Lava Lamp",
                0x1a0f1f,
                0xff9a3c,
                &[0xff5e3a, 0xff9a3c, 0xff2d6f],
                Scene::Lava,
                Edge::Glow,
            )
        },
        theme(
            "Deep Sea",
            0x04141f,
            0x5fd3f3,
            &[0x0a2649, 0x154a85, 0x2a7bbf, 0x5fb3e8],
            Scene::Waves,
            Edge::Glow,
        ),
        Look {
            font: Font::Cascadia,
            corners: 0,
            selection: Selection::Solid,
            motion: Motion::None,
            ..theme(
                "Handheld",
                0x0a1f0a,
                0x9bbc0f,
                &[0x0f380f, 0x306230, 0x8bac0f, 0x9bbc0f],
                Scene::Pixels,
                Edge::None,
            )
        },
        Look {
            selection: Selection::Bar,
            ..theme(
                "Liquid Chrome",
                0x0e1013,
                0xe9ecf0,
                &[0x8d949e, 0xe8f0ff],
                Scene::Metal,
                Edge::Chrome,
            )
        },
        Look {
            font: Font::Georgia,
            ..theme(
                "Cathedral",
                0x100c18,
                0xf5c451,
                &[0xd7263d, 0xf46036, 0x2e294e, 0x1b998b, 0xc5d86d],
                Scene::Glass,
                Edge::Glow,
            )
        },
        theme(
            "Stargazer",
            0x05060f,
            0xffe6a8,
            &[0xffe6a8, 0x9db8ff],
            Scene::Stars,
            Edge::Glow,
        ),
        Look {
            opacity: 75,
            blur: true,
            corners: 18,
            motion: Motion::Smooth,
            ..theme(
                "Frosted",
                0x10151d,
                0xffffff,
                &[0x8a93a3, 0xe9ecf0],
                Scene::None,
                Edge::None,
            )
        },
        Look {
            font: Font::Georgia,
            selection: Selection::Bar,
            ..theme(
                "Newspaper",
                0xf5efe2,
                0xb3261e,
                &[0x1b1b1f, 0xcfc5ae],
                Scene::Dots,
                Edge::None,
            )
        },
        Look {
            corners: 18,
            motion: Motion::Bouncy,
            ..theme(
                "Sakura",
                0xfdeef2,
                0xd6336c,
                &[0xffc2d9, 0xffe3ec, 0xd9c8ff, 0xffd8c2],
                Scene::Mesh,
                Edge::Rainbow,
            )
        },
    ]
}

/// Reads the look in `file`, or the default if there's none yet.
pub fn load(file: &Path) -> Result<Look> {
    if !file.exists() {
        return Ok(Look::default());
    }
    Look::parse(&fs::read_to_string(file).context("couldn't read it")?)
}

/// The looks the user saved, newest first.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(rename = "look", default)]
    looks: Vec<Look>,
}

/// Reads the user's saved looks, and lists their backgrounds.
pub fn load_library(folder: &Path) -> Result<Library> {
    let file = folder.join(SAVED);
    let looks = if file.exists() {
        toml::from_str::<Saved>(&fs::read_to_string(file)?)?.looks
    } else {
        Vec::new()
    };
    // There's no folder until there's a background.
    let files = fs::read_dir(folder.join(BACKGROUNDS)).into_iter().flatten();
    let mut shaders: Vec<String> = files
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(ENDING))
        .collect();
    shaders.sort();
    Ok(Library { looks, shaders })
}

/// Writes the user's saved looks.
pub fn save_all(folder: &Path, looks: &[Look]) -> Result<()> {
    let looks = looks.to_vec();
    fs::write(folder.join(SAVED), toml::to_string(&Saved { looks })?).context("couldn't write it")
}

/// The allowed value closest to `value`.
fn nearest(allowed: &[u8], value: u8) -> u8 {
    let closest = allowed.iter().min_by_key(|a| a.abs_diff(value));
    closest.copied().unwrap_or(value)
}

/// Colours from `0xRRGGBB`.
fn hexes(colors: &[u32]) -> Vec<Hex> {
    colors.iter().copied().map(Hex).collect()
}

/// A colour from a hue in degrees, and saturation and lightness from 0 to 1.
pub fn hsl(hue: f32, saturation: f32, lightness: f32) -> Hex {
    let reach = saturation * lightness.min(1.0 - lightness);
    let channel = |offset: f32| {
        let k = (offset + hue / 30.0).rem_euclid(12.0);
        let value = lightness - reach * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (value * 255.0).round() as u32
    };
    Hex(channel(0.0) << 16 | channel(8.0) << 8 | channel(4.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_look_survives_its_file() {
        let looks = themes()
            .into_iter()
            .chain(std::iter::repeat_with(Look::random).take(50));
        for look in looks {
            assert_eq!(Look::parse(&look.write().unwrap()).unwrap(), look);
        }
        // For drawing every one with `look preview`.
        if let Some(folder) = std::env::var_os("FIGARO_THEMES") {
            for look in themes() {
                let file = Path::new(&folder).join(format!("{}.toml", look.name));
                fs::write(file, look.write().unwrap()).unwrap();
            }
        }
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_library(dir.path()).unwrap(), Library::default());
        save_all(dir.path(), &themes()).unwrap();
        assert_eq!(load_library(dir.path()).unwrap().looks, themes());
        assert_eq!(
            load(&dir.path().join("look.toml")).unwrap(),
            Look::default()
        );
    }

    #[test]
    fn a_look_from_elsewhere_is_tamed() {
        let text = "name = \"X\"\nbackground = \"#010203\"\nscene = \"picture\"\n\
            picture = '\\\\server\\share\\a.png'\nstrength = 255\nopacity = 1\ncolors = []\n";
        let look = Look::parse_shared(text).unwrap();
        assert_eq!(look.background, Hex(0x010203));
        assert_eq!((look.strength, look.opacity, look.picture), (100, 70, None));
        assert!(look.colors.len() > 1);
        assert!(Look::parse_shared("hello").is_err());
        assert!(Look::parse("background = \"red\"").is_err());
        assert!(Look::default().write().unwrap().contains("#1b2029"));
    }

    #[test]
    fn settings_step_and_name_their_value() {
        let (look, none) = (Look::default(), Library::default());
        for setting in Setting::ALL {
            assert_ne!(setting.value(&look, &none), "Custom", "{setting:?}");
        }
        let next = Setting::Scene.step(&look, &none, 1).unwrap();
        assert_eq!(next.scene, Scene::Aurora);
        assert_eq!(Setting::Theme.value(&next, &none), "Custom");
        assert_eq!(Setting::Scene.step(&next, &none, -1), Some(look.clone()));
        assert_eq!(Setting::Scene.step(&look, &none, -1), None);

        let typed = Setting::Accent.typed(&look, "#FF8800").unwrap();
        assert_eq!(typed.accent, Some(Hex(0xff8800)));
        assert_eq!(Setting::Accent.value(&typed, &none), "Custom");
        assert_eq!(Setting::Colors.typed(&look, "#ff8800"), None);
        assert!(Setting::Colors.typed(&look, "#ff8800, 001122").is_some());
    }

    #[test]
    fn agents_are_told_every_name() {
        let guide = include_str!("guide.md");
        /// Checks the names on `key`'s line of the guide.
        fn told<T: Serialize>(guide: &str, key: &str, all: &[(&str, T)]) {
            let start = format!("{key} = ");
            let line = guide.lines().find(|l| l.starts_with(&start)).unwrap();
            for (_, value) in all {
                let name = serde_json::to_string(value).unwrap();
                let name = name.trim_matches('"');
                // Only the user can choose a picture.
                assert!(name == "picture" || line.contains(name), "{key}: {name}");
            }
        }
        told(guide, "scene", Scene::ALL);
        told(guide, "edge", Edge::ALL);
        told(guide, "selection", Selection::ALL);
        told(guide, "font", Font::ALL);
        told(guide, "size", Size::ALL);
        told(guide, "motion", Motion::ALL);
        let example = crate::agent::block(guide, "toml").unwrap();
        assert_eq!(Look::parse_shared(example).unwrap().scene, Scene::Aurora);
        crate::shader::compile(crate::agent::block(guide, "wgsl").unwrap()).unwrap();
    }

    #[test]
    fn hues_become_colors() {
        assert_eq!(hsl(0.0, 1.0, 0.5), Hex(0xff0000));
        assert_eq!(hsl(480.0, 1.0, 0.5), Hex(0x00ff00));
        assert_eq!(hsl(240.0, 1.0, 0.25), Hex(0x000080));
    }
}
