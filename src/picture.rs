//! Pictures behind the list, and looks made from their colours.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use image::imageops::FilterType;
use image::{DynamicImage, ImageReader};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use crate::look::{Edge, Hex, Look, Scene, hsl};

/// The longest side kept, in pixels.
const SIDE: u32 = 1600;
/// Endings of files that can be shown.
pub const ENDINGS: [&str; 5] = [".jpg", ".jpeg", ".png", ".webp", ".bmp"];

/// A picture ready to draw.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Its darkest and lightest areas, to keep text on it readable.
    pub extremes: Vec<Hex>,
}

/// Reads the picture at `path`, or the desktop's wallpaper.
pub fn load(path: Option<&Path>) -> Result<Picture> {
    let picture = open(path)?.thumbnail(SIDE, SIDE);
    let areas = picture.resize_exact(12, 8, FilterType::Triangle).to_rgb8();
    let brightness = |p: &&image::Rgb<u8>| p.0.iter().map(|c| u32::from(*c)).sum::<u32>();
    let extremes = [
        areas.pixels().min_by_key(brightness),
        areas.pixels().max_by_key(brightness),
    ];
    Ok(Picture {
        width: picture.width(),
        height: picture.height(),
        extremes: extremes.into_iter().flatten().map(|p| hex(p.0)).collect(),
        rgba: picture.into_rgba8().into_raw(),
    })
}

/// A look in the wallpaper's colours.
pub fn match_wallpaper() -> Result<Look> {
    let small = open(None)?.thumbnail(96, 96).to_rgb8();
    let pixels: Vec<[u8; 3]> = small.pixels().map(|p| p.0).collect();
    Ok(from_colors(&pixels))
}

/// A look in the strongest hues among `pixels`.
fn from_colors(pixels: &[[u8; 3]]) -> Look {
    // How much there is of each twelfth of the colour wheel; vivid pixels count for more.
    let mut hues = [0.0f32; 12];
    for (hue, vividness) in pixels.iter().map(|p| hue(*p)) {
        hues[(hue / 30.0) as usize % 12] += vividness * vividness;
    }
    let mut order: Vec<usize> = (0..12).collect();
    order.sort_by(|a, b| hues[*b].total_cmp(&hues[*a]));
    let share = hues.iter().sum::<f32>() / pixels.len().max(1) as f32;
    // A grey picture gives a grey look.
    let saturation = if share < 0.002 { 0.0 } else { 0.8 };
    let main = order[0] as f32 * 30.0 + 15.0;
    let mut colors = vec![hsl(main, saturation, 0.3), hsl(main, saturation, 0.55)];
    for i in &order[1..3] {
        if hues[*i] > hues[order[0]] * 0.05 {
            colors.push(hsl(*i as f32 * 30.0 + 15.0, saturation, 0.5));
        }
    }
    Look {
        name: "Wallpaper".into(),
        background: hsl(main, saturation * 0.5, 0.08),
        accent: Some(hsl(main, saturation, 0.68)),
        colors,
        scene: Scene::Mesh,
        edge: Edge::Glow,
        ..Look::default()
    }
}

/// A colour's hue in degrees, and how vivid it is from 0 to 1.
fn hue(rgb: [u8; 3]) -> (f32, f32) {
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let range = max - min;
    if range == 0.0 {
        return (0.0, 0.0);
    }
    let sector = if max == r {
        (g - b) / range
    } else if max == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    ((sector * 60.0).rem_euclid(360.0), range)
}

/// Decodes the picture at `path`, or the desktop's wallpaper.
fn open(path: Option<&Path>) -> Result<DynamicImage> {
    let path = path.map_or_else(wallpaper, |path| Ok(path.into()))?;
    // Windows keeps some wallpapers without an ending.
    let reader = ImageReader::open(&path)?.with_guessed_format()?;
    let picture = reader.decode();
    picture.with_context(|| format!("can't show {}", path.display()))
}

/// The desktop's wallpaper.
fn wallpaper() -> Result<PathBuf> {
    let mut path = [0u16; 1024];
    // SAFETY: the buffer is as long as said, and outlives the call.
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            path.len() as u32,
            Some(path.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )?;
    }
    let length = path.iter().position(|c| *c == 0).unwrap_or(path.len());
    ensure!(length > 0, "the desktop has no wallpaper");
    Ok(PathBuf::from(String::from_utf16_lossy(&path[..length])))
}

/// A colour from its bytes.
fn hex([r, g, b]: [u8; 3]) -> Hex {
    Hex(u32::from_be_bytes([0, r, g, b]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_take_a_pictures_colors() {
        let mut pixels = vec![[20, 40, 200]; 60];
        pixels.extend(vec![[220, 60, 30]; 30]);
        pixels.extend(vec![[128, 128, 128]; 200]);
        let look = from_colors(&pixels);
        assert_eq!(look.accent, Some(hsl(225.0, 0.8, 0.68)));
        assert_eq!(look.colors.len(), 3);
        let grey = from_colors(&[[90, 90, 90]; 9]);
        assert_eq!(grey.accent, Some(hsl(0.0, 0.0, 0.68)));
    }

    #[test]
    fn pictures_shrink_and_give_their_extremes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        let half = |x, _| image::Rgb(if x < 1000 { [0, 0, 0] } else { [255, 255, 255] });
        image::RgbImage::from_fn(2000, 500, half)
            .save(&file)
            .unwrap();
        let picture = load(Some(&file)).unwrap();
        assert_eq!((picture.width, picture.height), (1600, 400));
        assert_eq!(picture.extremes, [Hex(0), Hex(0xffffff)]);
        assert!(load(Some(&dir.path().join("gone.png"))).is_err());
    }
}
