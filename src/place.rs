//! Where to open the window: at the top of the screen, or beside what the user is typing.

use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use anyhow::{Result, ensure};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetCursorPos, GetGUIThreadInfo, GetWindowRect, OBJID_CARET,
};
use windows::core::Interface;

/// How long the app being typed in gets to answer. Browsers take under 2 ms, and one that hangs
/// mustn't hold up the launcher.
const PATIENCE: Duration = Duration::from_millis(60);
/// Points between the text and what opens beside it: clear of the box around the text.
const GAP: f32 = 14.0;
/// Points from the left of what opens to the text cursor.
const LEAD: f32 = 28.0;
/// Points kept free at the edges of the screen.
const MARGIN: f32 = 8.0;
/// Points kept free under what opens in a window that doesn't say where the text cursor is.
const FOOT: f32 = 72.0;

/// Where to put the top left corner of something `width` points wide, in pixels: in the middle,
/// `top` points down the monitor with the pointer.
pub fn at_top(width: f32, top: f32) -> (i32, i32) {
    let mut pointer = POINT::default();
    // SAFETY: `pointer` outlives the call. If it fails, that's the main monitor's corner.
    let _ = unsafe { GetCursorPos(&mut pointer) };
    let (area, scale) = screen(pointer.x, pointer.y);
    let px = |points: f32| (points * scale).round() as i32;
    ((area.left + area.right - px(width)) / 2, area.top + px(top))
}

/// Where to put the top left corner of something `size` points big, in pixels: above the text
/// cursor in `window`, which is in front, or else at the window's bottom. Also returns the pixels
/// per point there.
pub fn by_text(window: u64, size: (f32, f32)) -> ((i32, i32), f32) {
    let mut frame = RECT::default();
    // SAFETY: this accepts any handle and fails on a closed window's, which leaves `frame` empty.
    let _ = unsafe { GetWindowRect(HWND(window as usize as *mut _), &mut frame) };
    let caret = find().filter(|caret| is_inside(caret, &frame));
    let spot = caret.unwrap_or(frame);
    let (area, scale) = screen((spot.left + spot.right) / 2, (spot.top + spot.bottom) / 2);
    let at = match caret {
        Some(caret) => beside(&caret, &area, size, scale),
        None => at_foot(&frame, &area, size, scale),
    };
    (at, scale)
}

/// The text cursor of the window in front, in pixels, if its app shares it in time.
fn find() -> Option<RECT> {
    let (tell, told) = channel();
    thread::spawn(move || {
        let _ = tell.send(ask());
    });
    match told.recv_timeout(PATIENCE) {
        Ok(Ok(caret)) => Some(caret),
        Ok(Err(e)) => {
            tracing::debug!("no text cursor: {e:#}");
            None
        }
        Err(_) => {
            tracing::warn!("the app in front took too long to say where the text cursor is");
            None
        }
    }
}

/// Asks the window with the focus for its text cursor. This is what screen magnifiers use, and
/// unlike UI Automation it doesn't turn on a browser's slow accessibility features.
fn ask() -> Result<RECT> {
    // SAFETY: undone below, on the same thread, once nothing uses COM anymore.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    let caret = ask_with_com();
    // SAFETY: matches the call above.
    unsafe { CoUninitialize() };
    caret
}

/// Does what `ask` says, on a thread with COM.
fn ask_with_com() -> Result<RECT> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the size is set. Thread 0 is the one in front.
    unsafe { GetGUIThreadInfo(0, &mut info) }?;
    let mut object = std::ptr::null_mut();
    // SAFETY: `object` gets an `IAccessible`, which `from_raw` takes over, unless the call fails.
    let caret = unsafe {
        let id = OBJID_CARET.0 as u32;
        AccessibleObjectFromWindow(info.hwndFocus, id, &IAccessible::IID, &mut object)?;
        ensure!(!object.is_null(), "it has none");
        IAccessible::from_raw(object)
    };
    let (mut x, mut y, mut width, mut height) = (0, 0, 0, 0);
    // SAFETY: the numbers outlive the call, and 0 stands for the object itself.
    unsafe { caret.accLocation(&mut x, &mut y, &mut width, &mut height, &VARIANT::from(0)) }?;
    ensure!(height > 0, "it's hidden");
    Ok(RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    })
}

/// Whether `caret` is in `frame`. Some apps leave it at the corner of the screen.
fn is_inside(caret: &RECT, frame: &RECT) -> bool {
    (frame.left..=frame.right).contains(&caret.left)
        && (frame.top..=frame.bottom).contains(&caret.top)
}

/// The part of the monitor nearest to a point that the taskbar leaves free, and its pixels per
/// point.
fn screen(x: i32, y: i32) -> (RECT, f32) {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: there's always a nearest monitor, the size is set, and the rest outlives the calls.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(monitor, &mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    }
    (info.rcWork, dpi as f32 / 96.0)
}

/// Above `caret`, or below it where there's no room, inside `area`.
fn beside(caret: &RECT, area: &RECT, size: (f32, f32), scale: f32) -> (i32, i32) {
    let px = |points: f32| (points * scale).round() as i32;
    let above = caret.top - px(GAP + size.1);
    let y = if above >= area.top + px(MARGIN) {
        above
    } else {
        caret.bottom + px(GAP)
    };
    keep_inside((caret.left - px(LEAD), y), area, size, scale)
}

/// At the bottom of `frame`, in the middle, inside `area`.
fn at_foot(frame: &RECT, area: &RECT, size: (f32, f32), scale: f32) -> (i32, i32) {
    let px = |points: f32| (points * scale).round() as i32;
    let x = (frame.left + frame.right - px(size.0)) / 2;
    let y = frame.bottom.min(area.bottom) - px(FOOT + size.1);
    keep_inside((x, y), area, size, scale)
}

/// Moves something `size` points big that starts at `(x, y)` inside `area`.
fn keep_inside((x, y): (i32, i32), area: &RECT, size: (f32, f32), scale: f32) -> (i32, i32) {
    let px = |points: f32| (points * scale).round() as i32;
    // The top left corner matters most, so it's kept last.
    let fit = |at: i32, start: i32, end: i32, length: f32| {
        at.min(end - px(MARGIN + length)).max(start + px(MARGIN))
    };
    (
        fit(x, area.left, area.right, size.0),
        fit(y, area.top, area.bottom, size.1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    const SIZE: (f32, f32) = (400.0, 140.0);

    /// A text cursor 18 pixels high.
    fn caret(left: i32, top: i32) -> RECT {
        RECT {
            left,
            top,
            right: left + 1,
            bottom: top + 18,
        }
    }

    #[test]
    fn it_opens_above_the_text_or_below_where_there_is_no_room() {
        let at = |left, top, scale| beside(&caret(left, top), &AREA, SIZE, scale);
        assert_eq!(at(600, 1000, 1.0), (572, 846));
        assert_eq!(at(600, 100, 1.0), (572, 132), "below");
        assert_eq!(at(600, 1000, 1.5), (558, 769), "bigger pixels per point");
    }

    #[test]
    fn it_stays_on_the_screen() {
        assert_eq!(beside(&caret(2, 1000), &AREA, SIZE, 1.0).0, 8);
        assert_eq!(beside(&caret(1910, 1000), &AREA, SIZE, 1.0).0, 1512);
        let left_monitor = RECT {
            left: -1920,
            right: 0,
            ..AREA
        };
        let at = beside(&caret(-1900, 1000), &left_monitor, SIZE, 1.0);
        assert_eq!(at, (-1912, 846));
    }

    #[test]
    fn without_a_text_cursor_it_opens_at_the_bottom_of_the_window() {
        let frame = RECT {
            left: 100,
            top: 100,
            right: 1100,
            bottom: 900,
        };
        assert_eq!(at_foot(&frame, &AREA, SIZE, 1.0), (400, 688));
        // Reaching under the taskbar.
        assert_eq!(
            at_foot(
                &RECT {
                    bottom: 1080,
                    ..frame
                },
                &AREA,
                SIZE,
                1.0
            )
            .1,
            828
        );
        assert!(is_inside(&caret(600, 500), &frame));
        assert!(!is_inside(&caret(0, 0), &frame));
    }
}
