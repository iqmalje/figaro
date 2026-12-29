//! What picking a row does.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::thread;

use anyhow::{Context, Result, ensure};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FOLDERID_Startup,
    FileOperation, IFileOperation, IShellItem, KF_FLAG_DEFAULT, SHCreateItemFromParsingName,
    SHEmptyRecycleBinW, SHGetKnownFolderPath, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, PostMessageW, SHOW_WINDOW_CMD, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindowAsync,
    WM_CLOSE,
};
use windows::core::{HSTRING, PCWSTR};

use rune::Shortcut;

use crate::clipboard::Content;
use crate::keys::Hotkey;
use crate::look::Look;
use crate::rows::Mode;
use crate::winget::NO_WINDOW;

/// What a row does when picked.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Starts the app with this id.
    Launch(String),
    /// Goes to a window, and its workspace.
    Focus(u64),
    /// Closes a window, as its close button does.
    Close(u64),
    /// Browses a folder in the launcher.
    Browse(PathBuf),
    /// Shows something else in the launcher.
    Show(Mode),
    /// Puts text in the search field.
    Type(String),
    /// Leaves a question without doing what it asks about.
    Cancel,
    /// Opens a file with its app.
    Open(PathBuf),
    /// Shows a file in File Explorer.
    Reveal(PathBuf),
    /// Opens a web page, or whatever a quicklink leads to.
    Web(String),
    Copy(Content),
    /// Copies something and pastes it into the window behind the launcher.
    Paste(Content),
    /// Keeps a copy, or stops keeping it.
    Pin(Content, bool),
    /// Drops a copy from the history.
    Forget(Content),
    /// Drops every copy that isn't pinned.
    ForgetAll,
    /// Gives an app or command a short name: its name, then the short one.
    SaveAlias(String, String),
    /// Keeps text as a snippet: its name, then the text.
    SaveSnippet(String, String),
    /// Gives a file or folder a new name.
    Rename(PathBuf, String),
    /// Moves a file or folder into a folder.
    Move(PathBuf, PathBuf),
    /// Moves a file or folder to the Recycle Bin.
    Recycle(PathBuf),
    /// Runs a command in a terminal, in a folder.
    Terminal(String, PathBuf),
    /// Tells GlazeWM something about a window, or about the focused one.
    Wm(String, Option<u64>),
    /// Stops a program: its file name and process ids.
    Stop(String, Vec<u32>),
    /// Looks for apps to install.
    FindPackages(String),
    /// Lists installed apps with this in their name, to uninstall one.
    FindInstalled(String),
    /// Puts a look on.
    Wear(Box<Look>),
    /// Keeps the look in use under a name.
    SaveLook(String),
    /// Drops a saved look.
    ForgetLook(String),
    /// Has the user's agent change the look as described.
    Design(String),
    /// Makes a look from the wallpaper's colours.
    MatchWallpaper,
    /// Makes a random look.
    Surprise,
    /// Goes back to the look before this one.
    UndoLook,
    /// Stops putting this first, by `Row::id`.
    Unlearn(String),
    /// Has this command answer and design from now on, or else Claude.
    UseAgent(Option<String>),
    /// Has these keys do this from any app.
    UseKeys(Hotkey, Shortcut),
    /// Starts the launcher at sign-in, or stops that.
    Autostart(bool),
    /// Teaches the user's agents to customize the launcher.
    TeachAgents,
    /// Asks Claude, in the launcher.
    Ask(String),
    /// Signs in to Claude, in the browser.
    SignIn,
    /// Lets the user pick what to capture, onto the clipboard.
    Screenshot,
    /// Lets the user pick a colour from the screen.
    PickColor,
    Lock,
    Sleep,
    /// Restarts, shuts down or signs out, by the arguments of Windows' `shutdown`.
    Power(&'static str),
    EmptyBin,
    Quit,
}

impl Action {
    /// What the action is called beside its key.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Show(Mode::Confirm(_, action)) => action.label(),
            Self::Show(Mode::Choose(_) | Mode::Keys(_)) => "Choose",
            Self::Wm(command, _) if command.starts_with("move") => "Move here",
            Self::Wm(command, _) if command.starts_with("focus") => "Go there",
            Self::Launch(_) | Self::Open(_) | Self::Web(_) | Self::Show(_) => "Open",
            Self::Focus(_) => "Go to window",
            Self::Close(_) => "Close window",
            Self::Browse(_) => "Open folder",
            Self::Type(_) => "Search",
            Self::Cancel => "Cancel",
            Self::Reveal(_) => "Show in Explorer",
            Self::Copy(_) => "Copy",
            Self::Paste(_) => "Paste",
            Self::Pin(_, true) => "Pin",
            Self::Pin(_, false) => "Unpin",
            Self::Forget(_) | Self::ForgetAll => "Forget",
            Self::SaveAlias(..) | Self::SaveSnippet(..) => "Save",
            Self::Rename(..) => "Rename",
            Self::Move(..) => "Move here",
            Self::Recycle(_) => "Move to Recycle Bin",
            Self::Terminal(..) => "Run",
            Self::Wm(..) => "Do it",
            Self::Stop(..) => "Stop",
            Self::FindPackages(_) | Self::FindInstalled(_) => "Find",
            Self::Wear(_) => "Use this",
            Self::SaveLook(_) => "Save",
            Self::ForgetLook(_) => "Forget",
            Self::Design(_) => "Design it",
            Self::MatchWallpaper => "Match",
            Self::Surprise => "Go",
            Self::UndoLook => "Undo",
            Self::TeachAgents => "Teach",
            Self::UseKeys(..) => "Use this",
            Self::UseAgent(_) => "Use this",
            Self::Autostart(true) => "Turn on",
            Self::Autostart(false) => "Turn off",
            Self::Unlearn(_) => "Stop putting this first",
            Self::Ask(_) => "Ask",
            Self::SignIn => "Open browser",
            Self::Screenshot => "Capture",
            Self::PickColor => "Pick",
            Self::Lock => "Lock",
            Self::Sleep => "Sleep",
            Self::Power(_) => "Continue",
            Self::EmptyBin => "Empty",
            Self::Quit => "Quit",
        }
    }
}

/// Starts the app with this id.
pub fn launch(id: &str) {
    open(&format!(r"shell:AppsFolder\{id}"));
}

/// Opens a file or web page with its default app.
pub fn open(target: &str) {
    shell(target.to_string(), String::new(), None, SW_SHOWNORMAL);
}

/// Shows a file in File Explorer, selected.
pub fn reveal(path: &Path) {
    // File names can't hold quotes, so none need escaping.
    let args = format!("/select,\"{}\"", path.display());
    shell("explorer.exe".into(), args, None, SW_SHOWNORMAL);
}

/// Runs a PowerShell command in a terminal, which stays open. An empty one only opens it.
pub fn terminal(command: &str, folder: &Path) {
    let args = if command.is_empty() {
        "-NoLogo".to_string()
    } else {
        // Encoded, so nothing between here and there reads its quotes.
        let units: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let command = BASE64_STANDARD.encode(units);
        format!("-NoLogo -NoExit -EncodedCommand {command}")
    };
    let folder = Some(folder.to_path_buf());
    shell("powershell.exe".into(), args, folder, SW_SHOWNORMAL);
}

/// The shortcut that starts the launcher at sign-in.
fn startup_link() -> Result<PathBuf> {
    // SAFETY: no preconditions. Windows allocates the path, freed below.
    let folder = unsafe { SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: a path from Windows ends in a zero, and this is its last use.
    let path = unsafe {
        let path = folder.to_string();
        CoTaskMemFree(Some(folder.as_ptr().cast()));
        path?
    };
    Ok(Path::new(&path).join("Figaro.lnk"))
}

/// Whether the launcher starts at sign-in.
pub fn has_autostart() -> bool {
    startup_link().is_ok_and(|link| link.is_file())
}

/// Starts the launcher at sign-in from where it is now, or stops that.
pub fn set_autostart(is_on: bool) -> Result<()> {
    let link = startup_link()?;
    if !is_on {
        return std::fs::remove_file(link).context("couldn't remove its shortcut");
    }
    let exe = std::env::current_exe()?;
    let script = "$link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:FIGARO_LINK); \
        $link.TargetPath = $env:FIGARO_EXE; \
        $link.WorkingDirectory = Split-Path $env:FIGARO_EXE; \
        $link.Save()";
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("FIGARO_LINK", &link)
        .env("FIGARO_EXE", exe)
        .creation_flags(NO_WINDOW)
        .status()?;
    ensure!(
        status.success() && link.is_file(),
        "couldn't add its shortcut"
    );
    Ok(())
}

/// Restarts, shuts down or signs out.
pub fn power(args: &str) {
    shell("shutdown.exe".into(), args.into(), None, SW_HIDE);
}

/// Empties the Recycle Bin. Windows asks first.
pub fn empty_bin() {
    thread::spawn(|| {
        crate::apps::init_com();
        // SAFETY: no preconditions. It fails when the bin is empty already, or on a no.
        if let Err(e) = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), 0) } {
            tracing::info!("the Recycle Bin wasn't emptied: {e}");
        }
    });
}

/// Hands the memory Figaro isn't using back to Windows, which gives it back as it's touched.
pub fn trim_memory() {
    // SAFETY: a process may always trim itself, and its own handle needs no closing.
    if let Err(e) = unsafe { K32EmptyWorkingSet(GetCurrentProcess()) }.ok() {
        tracing::debug!("memory wasn't trimmed: {e}");
    }
}

/// Asks a window to close.
pub fn close(handle: u64) {
    let window = HWND(handle as usize as *mut _);
    // SAFETY: this accepts any handle and fails on a closed window's.
    if let Err(e) = unsafe {
        PostMessageW(
            Some(window),
            WM_CLOSE,
            Default::default(),
            Default::default(),
        )
    } {
        tracing::warn!("couldn't close window {handle:#x}: {e}");
    }
}

/// Renames, moves or recycles as File Explorer does: it asks before replacing anything, and
/// Ctrl+Z there undoes it. Blocks, and needs `init_com` on this thread.
pub fn change_file(action: &Action) -> Result<()> {
    // SAFETY: COM calls on interfaces that live through them, with strings that outlive them.
    unsafe {
        let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        work.SetOperationFlags(
            FOF_ALLOWUNDO | FOF_WANTNUKEWARNING | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE,
        )?;
        let item = |path: &Path| -> Result<IShellItem> {
            let found = SHCreateItemFromParsingName(&HSTRING::from(path), None);
            found.with_context(|| format!("couldn't find {}", path.display()))
        };
        match action {
            Action::Rename(path, name) => {
                ensure!(
                    !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']),
                    r#"a name can't have \ / : * ? " < > |"#
                );
                work.RenameItem(&item(path)?, &HSTRING::from(name), None)?;
            }
            Action::Move(path, folder) => {
                work.MoveItem(&item(path)?, &item(folder)?, PCWSTR::null(), None)?;
            }
            Action::Recycle(path) => work.DeleteItem(&item(path)?, None)?,
            _ => return Ok(()),
        }
        work.PerformOperations()?;
    }
    Ok(())
}

/// Runs `file` through the shell on its own thread, since that can take a while.
fn shell(file: String, args: String, folder: Option<PathBuf>, show: SHOW_WINDOW_CMD) {
    thread::spawn(move || {
        crate::apps::init_com();
        let (wide_file, args) = (HSTRING::from(&file), HSTRING::from(args));
        let folder = folder.map(|f| HSTRING::from(f.as_path()));
        let folder = folder
            .as_ref()
            .map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr()));
        // SAFETY: the strings outlive the call.
        let result =
            unsafe { ShellExecuteW(None, PCWSTR::null(), &wide_file, &args, folder, show) };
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

/// Makes a window without a title bar `width` by `height` points big.
///
/// Rune's own resize leaves room for the title bar.
pub fn resize(handle: u64, (width, height): (f32, f32)) {
    let window = HWND(handle as usize as *mut _);
    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: these accept any handle and fail on a closed window's.
    let resized = unsafe {
        let scale = GetDpiForWindow(window) as f32 / 96.0;
        let px = |points: f32| (points * scale).round() as i32;
        SetWindowPos(window, None, 0, 0, px(width), px(height), flags)
    };
    if let Err(e) = resized {
        tracing::warn!("couldn't resize the window: {e}");
    }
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
    fn files_are_renamed_moved_and_never_replaced_by_a_bad_name() {
        crate::apps::init_com();
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old.txt"), dir.path().join("new.txt"));
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&old, "text").unwrap();

        assert!(change_file(&Action::Rename(old.clone(), r"folder\x.txt".into())).is_err());
        change_file(&Action::Rename(old.clone(), "new.txt".into())).unwrap();
        assert!(new.is_file() && !old.exists());
        change_file(&Action::Move(new.clone(), folder.clone())).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("new.txt")).unwrap(),
            "text"
        );
        assert!(!new.exists());
        assert!(change_file(&Action::Recycle(new)).is_err(), "it's gone");
    }

    #[test]
    fn encodes_queries() {
        assert_eq!(encode("a b&c=é"), "a%20b%26c%3D%C3%A9");
    }
    /// Run it with `USERPROFILE` set to a folder that isn't in use.
    #[test]
    #[ignore = "changes what starts at sign-in"]
    fn starting_at_sign_in_turns_on_and_off() {
        assert!(!has_autostart(), "{:?}", startup_link());
        set_autostart(true).unwrap();
        assert!(has_autostart());
        set_autostart(false).unwrap();
        assert!(!has_autostart());
    }
}
