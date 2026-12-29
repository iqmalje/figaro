//! Copied text and images: watching for them, reading them, and pasting them into another window.
//!
//! `store` keeps the history on disk.

use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, RgbaImage, imageops};
use jiff::Zoned;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, GetClipboardData, IsClipboardFormatAvailable,
    OpenClipboard, RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, MOD_CONTROL, RegisterHotKey, SendInput, UnregisterHotKey, VIRTUAL_KEY,
    VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetForegroundWindow, GetMessageW, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLIPBOARDUPDATE, WM_HOTKEY,
};
use windows::core::{PCWSTR, w};

use crate::actions;

/// Copies remembered.
const MAX_CLIPS: usize = 200;

/// shortcut: longer texts aren't remembered, so history stays small in memory; read them from disk
/// when needed if that's ever missed.
const MAX_BYTES: usize = 256 * 1024;

/// Images remembered. A full screen takes a few megabytes each.
const MAX_IMAGES: usize = 20;

/// Longest side of an image's preview, in pixels.
const THUMB: u32 = 512;

/// How long after a copy it's read. Many apps, all .NET ones among them, open the clipboard twice
/// per copy, and reading between the two makes the app's copy fail.
const SETTLE: Duration = Duration::from_millis(100);

/// How long pasting waits for the copy to land and the other window to come back.
const PASTE_WAIT: Duration = Duration::from_millis(1000);

/// How long a window gets to take in a paste before the focus leaves it again.
const PASTE_SETTLE: Duration = Duration::from_millis(40);

/// Marks that password managers put on what they copy, asking not to be recorded.
const PRIVATE_MARKS: [PCWSTR; 2] = [
    w!("ExcludeClipboardContentFromMonitorProcessing"),
    w!("Clipboard Viewer Ignore"),
];

/// Like `PRIVATE_MARKS`, but only when it holds a zero.
const HISTORY_MARK: PCWSTR = w!("CanIncludeInClipboardHistory");

/// Something copied.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Text(Arc<str>),
    Image(Arc<Picture>),
}

impl Content {
    /// A hash of it, to name its file.
    pub fn id(&self) -> u64 {
        match self {
            Self::Text(text) => {
                let mut hasher = DefaultHasher::new();
                text.hash(&mut hasher);
                hasher.finish()
            }
            Self::Image(picture) => picture.id,
        }
    }
}

impl From<&str> for Content {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}

/// A copied image.
#[derive(Debug)]
pub struct Picture {
    /// Hash of the pixels, to recognise the same image.
    id: u64,
    pub width: u32,
    pub height: u32,
    /// The image, compressed to stay small in memory.
    png: Vec<u8>,
    /// A small copy as straight RGBA, with its width and height.
    pub thumb: (u32, u32, Vec<u8>),
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Picture {
    /// Keeps an image given as straight RGBA. This takes a moment for a large one.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self> {
        let pixels = RgbaImage::from_raw(width, height, rgba).context("image size")?;
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
            .write_image(pixels.as_raw(), width, height, ExtendedColorType::Rgba8)?;
        Ok(Self::from_pixels(&pixels, png))
    }

    /// Reads an image back from `png`.
    pub fn from_png(png: Vec<u8>) -> Result<Self> {
        let pixels = image::load_from_memory(&png)?.into_rgba8();
        Ok(Self::from_pixels(&pixels, png))
    }

    /// The compressed image.
    pub fn png(&self) -> &[u8] {
        &self.png
    }

    /// An image from its pixels and the same pixels compressed.
    fn from_pixels(pixels: &RgbaImage, png: Vec<u8>) -> Self {
        let (width, height) = pixels.dimensions();
        let mut hasher = DefaultHasher::new();
        (width, height, pixels.as_raw()).hash(&mut hasher);
        let scale = f64::from(THUMB) / f64::from(width.max(height).max(THUMB));
        let side = |length: u32| ((f64::from(length) * scale) as u32).max(1);
        let thumb = imageops::thumbnail(pixels, side(width), side(height));
        Self {
            id: hasher.finish(),
            width,
            height,
            png,
            thumb: (thumb.width(), thumb.height(), thumb.into_raw()),
        }
    }

    /// Puts the image back on the clipboard.
    fn copy(&self) -> Result<()> {
        let pixels = image::load_from_memory(&self.png)?.into_rgba8();
        arboard::Clipboard::new()?.set_image(arboard::ImageData {
            width: self.width as usize,
            height: self.height as usize,
            bytes: Cow::Owned(pixels.into_raw()),
        })?;
        Ok(())
    }
}

/// A remembered copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub content: Content,
    /// What to search, in lowercase.
    pub search: String,
    pub at: Zoned,
    /// Whether it's kept until the user says otherwise.
    pub is_pinned: bool,
}

impl Clip {
    /// Something copied at `at`.
    pub fn new(content: Content, at: Zoned, is_pinned: bool) -> Self {
        let search = match &content {
            Content::Text(text) => text.to_lowercase(),
            Content::Image(_) => "image screenshot picture".into(),
        };
        Self {
            content,
            search,
            at,
            is_pinned,
        }
    }
}

/// Pins `content`, or unpins it.
pub fn pin(clips: &mut [Clip], content: &Content, is_pinned: bool) {
    if let Some(clip) = clips.iter_mut().find(|clip| clip.content == *content) {
        clip.is_pinned = is_pinned;
    }
}

/// Puts `content` at the front of `clips`, moving it there if it was copied before. Pinned copies
/// don't count towards the limits.
pub fn remember(clips: &mut Vec<Clip>, content: Content, at: Zoned) {
    if let Content::Text(text) = &content
        && (text.trim().is_empty() || text.len() > MAX_BYTES)
    {
        return;
    }
    let before = clips.iter().position(|clip| clip.content == content);
    let is_pinned = before.is_some_and(|i| clips.remove(i).is_pinned);
    clips.insert(0, Clip::new(content, at, is_pinned));
    let (mut all, mut images) = (0, 0);
    clips.retain(|clip| {
        if clip.is_pinned {
            return true;
        }
        let is_image = matches!(clip.content, Content::Image(_));
        all += 1;
        images += usize::from(is_image);
        all <= MAX_CLIPS && (images <= MAX_IMAGES || !is_image)
    });
}

/// Calls `tell` with what's on the clipboard now, and with everything copied later. Blocks.
pub fn watch(tell: impl Fn(Content)) -> Result<()> {
    // SAFETY: a message-only window of a system class, owned by this thread, which pumps it.
    let window = unsafe {
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .context("clipboard window")?;
        AddClipboardFormatListener(window).context("clipboard listener")?;
        window
    };
    if let Some(content) = read() {
        tell(content);
    }
    let mut message = MSG::default();
    // SAFETY: `message` outlives each call. The result is -1 on errors and 0 on quit.
    while unsafe { GetMessageW(&mut message, Some(window), 0, 0) }.0 > 0 {
        if message.message == WM_CLIPBOARDUPDATE {
            thread::sleep(SETTLE);
            if let Some(content) = read() {
                tell(content);
            }
        }
    }
    Ok(())
}

/// Closes the clipboard when dropped.
struct Opened;

impl Opened {
    /// Opens the clipboard, waiting a moment if another app has it.
    fn new() -> Option<Self> {
        for _ in 0..20 {
            // SAFETY: closed on drop.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(Self);
            }
            thread::sleep(Duration::from_millis(5));
        }
        tracing::warn!("another app is holding the clipboard");
        None
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: this thread opened it.
        let _ = unsafe { CloseClipboard() };
    }
}

/// The text or image on the clipboard, unless its app marked it as private.
fn read() -> Option<Content> {
    {
        let clipboard = Opened::new()?;
        if is_private(&clipboard) {
            return None;
        }
        // Text first: apps such as Excel add a picture of the text they copy.
        if let Some(text) = text(&clipboard) {
            return Some(Content::Text(text.into()));
        }
    }
    let image = arboard::Clipboard::new().ok()?.get_image().ok()?;
    let (width, height) = (image.width as u32, image.height as u32);
    match Picture::new(width, height, image.bytes.into_owned()) {
        Ok(picture) => Some(Content::Image(Arc::new(picture))),
        Err(e) => {
            tracing::warn!("couldn't keep a copied image: {e:#}");
            None
        }
    }
}

/// Whether the app that copied asked for it not to be recorded.
fn is_private(clipboard: &Opened) -> bool {
    // SAFETY: the names are NUL-terminated.
    let format = |name| unsafe { RegisterClipboardFormatW(name) };
    let history = data(clipboard, format(HISTORY_MARK));
    history.is_some_and(|mark| mark.iter().all(|byte| *byte == 0))
        || PRIVATE_MARKS
            .into_iter()
            // SAFETY: no preconditions.
            .any(|name| unsafe { IsClipboardFormatAvailable(format(name)) }.is_ok())
}

/// The text on the clipboard.
fn text(clipboard: &Opened) -> Option<String> {
    let bytes = data(clipboard, CF_UNICODETEXT.0.into())?;
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair));
    let units: Vec<u16> = units.take_while(|unit| *unit != 0).collect();
    Some(String::from_utf16_lossy(&units))
}

/// Copies out what the clipboard holds in `format`.
fn data(_: &Opened, format: u32) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open, so its memory stays valid, and only its own size is read.
    unsafe {
        IsClipboardFormatAvailable(format).ok()?;
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let start = GlobalLock(memory).cast::<u8>();
        if start.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(start, GlobalSize(memory)).to_vec();
        let _ = GlobalUnlock(memory);
        Some(bytes)
    }
}

/// The window in front.
pub fn front() -> u64 {
    // SAFETY: no preconditions.
    unsafe { GetForegroundWindow() }.0 as u64
}

/// Puts an image on the clipboard, on its own thread since a large one takes a moment.
pub fn copy_image(picture: Arc<Picture>) {
    thread::spawn(move || {
        if let Err(e) = picture.copy() {
            tracing::warn!("couldn't copy the image: {e:#}");
        }
    });
}

/// Presses Ctrl+V in `window` once it's back in front and the clipboard holds `content`. Images
/// are copied here; text is copied by the caller. Does nothing if either doesn't happen, so
/// nothing is ever pasted into the wrong place.
pub fn paste(window: u64, content: Content) {
    thread::spawn(move || paste_now(window, &content));
}

/// Keys pressed while the focus was away for a paste.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Meanwhile {
    /// How often Enter was.
    pub enters: usize,
    /// Whether Escape was.
    pub is_closed: bool,
}

/// Like `paste`, but gives `window` the focus for it, and then `own` again. `done` gets the keys
/// pressed in between, which `window` doesn't: Enter would send the message being written there.
///
/// shortcut: a letter typed in that moment does go to `window`, hold those back too if that comes up.
pub fn paste_and_return(
    window: u64,
    own: u64,
    content: Content,
    done: impl FnOnce(Meanwhile) + Send + 'static,
) {
    thread::spawn(move || {
        // Also with Ctrl: a press can fall between the Ctrl and the V sent by `paste_now`.
        let plain = HOT_KEY_MODIFIERS(0);
        let keys = [
            (1, plain, VK_RETURN),
            (2, plain, VK_ESCAPE),
            (3, MOD_CONTROL, VK_RETURN),
            (4, MOD_CONTROL, VK_ESCAPE),
        ];
        for (id, modifiers, key) in keys {
            // SAFETY: without a window, the presses come to this thread, which reads them below.
            if let Err(e) = unsafe { RegisterHotKey(None, id, modifiers, key.0.into()) } {
                tracing::warn!(
                    "couldn't hold back key {:#x} with {modifiers:?}: {e}",
                    key.0
                );
            }
        }
        actions::focus(window);
        paste_now(window, &content);
        thread::sleep(PASTE_SETTLE);
        actions::focus(own);
        let start = Instant::now();
        while front() != own && start.elapsed() < PASTE_WAIT {
            thread::sleep(Duration::from_millis(1));
        }
        let mut meanwhile = Meanwhile::default();
        let mut message = MSG::default();
        for (id, ..) in keys {
            // SAFETY: it was registered on this thread, and fails if that didn't work.
            let _ = unsafe { UnregisterHotKey(None, id) };
        }
        // SAFETY: `message` outlives the call.
        while unsafe { PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }.as_bool()
        {
            // The key is in the upper half.
            if message.lParam.0 >> 16 == VK_RETURN.0 as isize {
                meanwhile.enters += 1;
            } else {
                meanwhile.is_closed = true;
            }
        }
        done(meanwhile);
    });
}

/// Does what `paste` says, on this thread.
fn paste_now(window: u64, content: &Content) {
    if let Content::Image(picture) = content
        && let Err(e) = picture.copy()
    {
        return tracing::warn!("not pasted, couldn't copy the image: {e:#}");
    }
    let start = Instant::now();
    // Writers may change line endings.
    let has_landed = || match content {
        Content::Text(wanted) => Opened::new()
            .and_then(|clipboard| text(&clipboard))
            .is_some_and(|t| t.replace('\r', "") == wanted.replace('\r', "")),
        Content::Image(_) => true,
    };
    while front() != window || !has_landed() {
        if start.elapsed() > PASTE_WAIT {
            return tracing::warn!("not pasted: the window or the clipboard changed");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let up = KEYEVENTF_KEYUP;
    let down = KEYBD_EVENT_FLAGS(0);
    let keys = [
        (VK_CONTROL, down),
        (VK_V, down),
        (VK_V, up),
        (VK_CONTROL, up),
    ];
    let inputs = keys.map(|(key, flags)| press(key, flags));
    // SAFETY: the size is that of the inputs.
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        tracing::warn!("not pasted: Windows blocked the key press");
    }
}

/// One key going down or up.
fn press(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let ki = KEYBDINPUT {
        wVk: key,
        dwFlags: flags,
        ..Default::default()
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_remembered_once_newest_first() {
        let mut clips = Vec::new();
        for text in ["one", "two", " \r\n", "one", &"x".repeat(MAX_BYTES + 1)] {
            remember(&mut clips, text.into(), Zoned::now());
        }
        let kept: Vec<_> = clips.iter().map(|clip| clip.content.clone()).collect();
        assert_eq!(kept, ["one".into(), "two".into()]);

        for i in 0..MAX_CLIPS + 5 {
            remember(&mut clips, i.to_string().as_str().into(), Zoned::now());
        }
        assert_eq!(clips.len(), MAX_CLIPS);

        pin(&mut clips, &"0".into(), true);
        pin(&mut clips, &"7".into(), true);
        for i in 0..MAX_CLIPS {
            remember(&mut clips, format!("new {i}").as_str().into(), Zoned::now());
        }
        assert_eq!(clips.len(), MAX_CLIPS + 1, "pinned copies stay");
        remember(&mut clips, "7".into(), Zoned::now());
        assert!(clips[0].is_pinned, "copying it again keeps the pin");
    }

    #[test]
    fn images_are_kept_small_and_limited() {
        let image = |shade: u8| {
            let picture = Picture::new(1024, 256, vec![shade; 1024 * 256 * 4]).unwrap();
            Content::Image(Arc::new(picture))
        };
        let Content::Image(picture) = image(9) else {
            unreachable!()
        };
        assert_eq!((picture.thumb.0, picture.thumb.1), (512, 128));
        let decoded = image::load_from_memory(&picture.png).unwrap().into_rgba8();
        assert_eq!(decoded.into_raw(), vec![9; 1024 * 256 * 4]);

        let mut clips = Vec::new();
        remember(&mut clips, "text".into(), Zoned::now());
        remember(&mut clips, image(0), Zoned::now());
        remember(&mut clips, image(0), Zoned::now());
        assert_eq!(clips.len(), 2, "the same image is kept once");
        for shade in 1..=MAX_IMAGES as u8 {
            remember(&mut clips, image(shade), Zoned::now());
        }
        assert_eq!(clips.len(), MAX_IMAGES + 1, "old images go, text stays");
        assert_eq!(clips.last().map(|clip| &clip.content), Some(&"text".into()));
    }
}
