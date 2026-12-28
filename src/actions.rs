//! What picking a row does.

use std::path::{Path, PathBuf};
use std::thread;

use crate::clipboard::Content;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindowAsync,
};
use windows::core::{HSTRING, PCWSTR};

/// What a row does when picked.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Starts the app with this id.
    Launch(String),
    /// Goes to a window, and its workspace.
    Focus(u64),
    /// Browses a folder in the launcher.
    Browse(PathBuf),
    /// Lists every window in the launcher.
    Windows,
    /// Lists what was copied in the launcher.
    Clipboard,
    /// Opens a file with its app.
    Open(PathBuf),
    /// Shows a file in File Explorer.
    Reveal(PathBuf),
    /// Opens a web page.
    Web(String),
    Copy(Content),
    /// Copies something and pastes it into the window behind the launcher.
    Paste(Content),
    /// Lets the user pick what to capture, onto the clipboard.
    Screenshot,
    Lock,
    Sleep,
    Quit,
}

impl Action {
    /// What the action is called beside its key.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Launch(_) | Self::Open(_) | Self::Web(_) | Self::Windows | Self::Clipboard => {
                "Open"
            }
            Self::Focus(_) => "Go to window",
            Self::Browse(_) => "Open folder",
            Self::Reveal(_) => "Show in Explorer",
            Self::Copy(_) => "Copy",
            Self::Paste(_) => "Paste",
            Self::Screenshot => "Capture",
            Self::Lock => "Lock",
            Self::Sleep => "Sleep",
            Self::Quit => "Quit",
        }
    }
}

/// Starts the app with this id.
pub fn launch(id: &str) {
    shell(format!(r"shell:AppsFolder\{id}"), String::new());
}

/// Opens a file or web page with its default app.
pub fn open(target: &str) {
    shell(target.to_string(), String::new());
}

/// Shows a file in File Explorer, selected.
pub fn reveal(path: &Path) {
    // File names can't hold quotes, so none need escaping.
    shell(
        "explorer.exe".into(),
        format!("/select,\"{}\"", path.display()),
    );
}

/// Runs `file` through the shell on its own thread, since that can take a while.
fn shell(file: String, args: String) {
    thread::spawn(move || {
        crate::apps::init_com();
        let (wide_file, args) = (HSTRING::from(&file), HSTRING::from(args));
        // SAFETY: both strings outlive the call.
        let result = unsafe {
            ShellExecuteW(
                None,
                PCWSTR::null(),
                &wide_file,
                &args,
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        // Values up to 32 are errors.
        if result.0 as usize <= 32 {
            tracing::warn!("couldn't open {file}: error {}", result.0 as usize);
        }
    });
}

/// Brings a window forward. GlazeWM follows another app's window to its workspace.
pub fn focus(handle: u64) {
    let window = HWND(handle as usize as *mut _);
    // SAFETY: these accept any handle and fail on a closed window's.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        // Windows lets the process behind the latest input take the focus, and an empty mouse
        // input counts. GlazeWM does the same.
        let input = INPUT {
            r#type: INPUT_MOUSE,
            ..Default::default()
        };
        SendInput(&[input], size_of::<INPUT>() as i32);
        if !SetForegroundWindow(window).as_bool() {
            tracing::warn!("couldn't focus window {handle:#x}");
        }
    }
}

/// Where a window's top left corner is, in pixels.
pub fn position(handle: u64) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    // SAFETY: this accepts any handle and fails on a closed window's.
    unsafe { GetWindowRect(HWND(handle as usize as *mut _), &mut rect) }.ok()?;
    Some((rect.left, rect.top))
}

/// Whether a point, in pixels, is on a connected monitor.
pub fn is_on_screen(x: i32, y: i32) -> bool {
    // SAFETY: no preconditions.
    !unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) }.is_invalid()
}

/// Locks the screen.
pub fn lock() {
    // SAFETY: no preconditions.
    if let Err(e) = unsafe { LockWorkStation() } {
        tracing::warn!("couldn't lock: {e}");
    }
}

/// Puts the PC to sleep.
pub fn sleep() {
    // Returns only once the PC wakes, so not on the UI thread.
    thread::spawn(|| {
        // SAFETY: no preconditions.
        if !unsafe { SetSuspendState(false, false, false) } {
            tracing::warn!("couldn't sleep");
        }
    });
}

/// Encodes text for a URL's query.
pub fn encode(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, b| {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_queries() {
        assert_eq!(encode("a b&c=é"), "a%20b%26c%3D%C3%A9");
    }
}
