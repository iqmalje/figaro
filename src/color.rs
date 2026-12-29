//! Picking a colour from the screen: a frozen picture of it, with a magnifier at the pointer.

use std::sync::Once;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, COLORONCOLOR, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateFontIndirectW, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect, GetDC, GetPixel, HBITMAP, HDC, HGDIOBJ,
    InvalidateRect, LOGFONTW, PAINTSTRUCT, ReleaseDC, SRCCOPY, SelectObject, SetBkMode,
    SetStretchBltMode, SetTextColor, StretchBlt, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IDC_CROSS, LoadCursorW, MSG, PostMessageW,
    RegisterClassW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_SHOW, SetWindowLongPtrW, ShowWindow, WM_APP, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// Screen pixels across the magnifier. Odd, so one is in the middle.
const ACROSS: i32 = 11;
/// Size of a magnified pixel.
const ZOOM: i32 = 12;
/// Height of the colour's code under the magnifier.
const CODE_H: i32 = 26;
/// Distance from the pointer to the magnifier.
const GAP: i32 = 24;
/// Tells the message loop that picking is over.
const DONE: u32 = WM_APP + 1;

/// An off-screen picture as large as the screen, freed when dropped.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    /// What the DC held before.
    before: HGDIOBJ,
}

impl Canvas {
    /// An empty canvas matching `screen`.
    fn new(screen: HDC, width: i32, height: i32) -> Self {
        // SAFETY: `screen` is a valid DC; everything is freed on drop.
        unsafe {
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let before = SelectObject(dc, bitmap.into());
            Self { dc, bitmap, before }
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: made by `new`; a bitmap has to leave its DC before it can be deleted.
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// What the window's procedure works with.
struct Picker {
    /// The screen as it was.
    shot: Canvas,
    /// Where each frame is put together, so nothing flickers.
    frame: Canvas,
    size: (i32, i32),
    /// The pointer, from the window's corner.
    at: (i32, i32),
    picked: Option<u32>,
}

impl Picker {
    /// The colour under the pointer as `0xRRGGBB`.
    fn color(&self) -> u32 {
        // SAFETY: the DC is valid. Outside the picture the result is all ones.
        let bgr = unsafe { GetPixel(self.shot.dc, self.at.0, self.at.1) }.0;
        let [r, g, b, _] = bgr.to_le_bytes();
        u32::from_be_bytes([0, r, g, b])
    }

    /// Where the magnifier goes: beside the pointer, on whichever side has room.
    fn magnifier(&self) -> RECT {
        let (width, height) = (ACROSS * ZOOM, ACROSS * ZOOM + CODE_H);
        let place = |at: i32, size: i32, limit: i32| {
            if at + GAP + size <= limit {
                at + GAP
            } else {
                at - GAP - size
            }
        };
        let left = place(self.at.0, width, self.size.0);
        let top = place(self.at.1, height, self.size.1);
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    /// Draws `area` of the window.
    fn paint(&self, window: HDC, area: RECT) {
        let (x, y) = (area.left, area.top);
        let (width, height) = (area.right - x, area.bottom - y);
        let frame = self.frame.dc;
        let spot = self.magnifier();
        let color = self.color();
        let [_, r, g, b] = color.to_be_bytes();
        // Black or white, whichever is easier to read on the colour.
        let is_light = 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) > 140_000;
        let ink = COLORREF(if is_light { 0 } else { 0xff_ffff });
        // SAFETY: the DCs are valid and as large as the window; brushes are deleted after use.
        unsafe {
            let _ = BitBlt(
                frame,
                x,
                y,
                width,
                height,
                Some(self.shot.dc),
                x,
                y,
                SRCCOPY,
            );
            SetStretchBltMode(frame, COLORONCOLOR);
            let (side, half) = (ACROSS * ZOOM, ACROSS / 2);
            let from = (self.at.0 - half, self.at.1 - half);
            let _ = StretchBlt(
                frame,
                spot.left,
                spot.top,
                side,
                side,
                Some(self.shot.dc),
                from.0,
                from.1,
                ACROSS,
                ACROSS,
                SRCCOPY,
            );
            let mut strip = RECT {
                top: spot.top + side,
                ..spot
            };
            let fill = CreateSolidBrush(COLORREF(u32::from_le_bytes([r, g, b, 0])));
            FillRect(frame, &strip, fill);
            let _ = DeleteObject(fill.into());
            SetBkMode(frame, TRANSPARENT);
            SetTextColor(frame, ink);
            let font = CreateFontIndirectW(&code_font());
            let before = SelectObject(frame, font.into());
            let mut code: Vec<u16> = hex(color).encode_utf16().collect();
            let centred = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
            DrawTextW(frame, &mut code, &mut strip, centred);
            SelectObject(frame, before);
            let _ = DeleteObject(font.into());
            let edge = CreateSolidBrush(ink);
            let middle = (spot.left + half * ZOOM, spot.top + half * ZOOM);
            let cell = RECT {
                left: middle.0,
                top: middle.1,
                right: middle.0 + ZOOM,
                bottom: middle.1 + ZOOM,
            };
            FrameRect(frame, &cell, edge);
            FrameRect(frame, &spot, edge);
            let _ = DeleteObject(edge.into());
            let _ = BitBlt(window, x, y, width, height, Some(frame), x, y, SRCCOPY);
        }
    }
}

/// The font of the colour's code.
fn code_font() -> LOGFONTW {
    let mut font = LOGFONTW {
        lfHeight: -14,
        lfWeight: 600,
        ..Default::default()
    };
    for (to, from) in font.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
        *to = from;
    }
    font
}

/// A colour as `#RRGGBB`.
pub fn hex(color: u32) -> String {
    format!("#{color:06X}")
}

/// A colour as `rgb(r, g, b)`.
pub fn rgb(color: u32) -> String {
    let [_, r, g, b] = color.to_be_bytes();
    format!("rgb({r}, {g}, {b})")
}

/// A colour as `hsl(h, s%, l%)`.
pub fn hsl(color: u32) -> String {
    let [_, r, g, b] = color.to_be_bytes().map(|c| f64::from(c) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (light, range) = ((max + min) / 2.0, max - min);
    if range == 0.0 {
        return format!("hsl(0, 0%, {:.0}%)", light * 100.0);
    }
    let hue = if max == r {
        ((g - b) / range).rem_euclid(6.0)
    } else if max == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    let full = range / (1.0 - (2.0 * light - 1.0).abs());
    let hue = (hue * 60.0).round() % 360.0;
    format!("hsl({hue}, {:.0}%, {:.0}%)", full * 100.0, light * 100.0)
}

/// Lets the user click a colour on the screen, as `0xRRGGBB`. Escape, a right click or going to
/// another window picks none. Blocks, so it needs its own thread.
pub fn pick() -> Result<Option<u32>> {
    static CLASS: Once = Once::new();
    const NAME: PCWSTR = w!("FigaroColorPicker");
    // SAFETY: `picker` outlives the window that points at it, which this thread owns and pumps.
    unsafe {
        CLASS.call_once(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(handle),
                lpszClassName: NAME,
                hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
                ..Default::default()
            });
        });
        let (x, y) = (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        );
        let size = (
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        );
        let screen = GetDC(None);
        let shot = Canvas::new(screen, size.0, size.1);
        let copied = BitBlt(shot.dc, 0, 0, size.0, size.1, Some(screen), x, y, SRCCOPY);
        let frame = Canvas::new(screen, size.0, size.1);
        ReleaseDC(None, screen);
        copied.context("couldn't read the screen")?;
        let mut pointer = POINT::default();
        let _ = GetCursorPos(&mut pointer);
        let mut picker = Picker {
            shot,
            frame,
            size,
            at: (pointer.x - x, pointer.y - y),
            picked: None,
        };
        let window = CreateWindowExW(
            // A tool window, which GlazeWM leaves alone.
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            NAME,
            w!("Pick a colour"),
            WS_POPUP,
            x,
            y,
            size.0,
            size.1,
            None,
            None,
            None,
            None,
        )?;
        let picker_at = &raw mut picker;
        SetWindowLongPtrW(window, GWLP_USERDATA, picker_at as isize);
        // Shown only now that it can draw itself.
        let _ = ShowWindow(window, SW_SHOW);
        crate::actions::focus(window.0 as u64);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 && message.message != DONE {
            DispatchMessageW(&message);
        }
        SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        let _ = DestroyWindow(window);
        Ok((*picker_at).picked)
    }
}

/// The window's procedure.
///
/// # Safety
///
/// Only for Windows to call. The window's user data is null or a live `Picker`.
unsafe extern "system" fn handle(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    // SAFETY: the window is live during its own messages, and `pick` keeps the `Picker` alive and
    // untouched while it pumps them.
    unsafe {
        let picker = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut Picker;
        let Some(picker) = picker.as_mut() else {
            return DefWindowProcW(window, message, wide, long);
        };
        let done = || {
            let _ = PostMessageW(Some(window), DONE, WPARAM(0), LPARAM(0));
        };
        match message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN => {
                let _ = InvalidateRect(Some(window), Some(&picker.magnifier()), false);
                let [x, y] = [long.0 as i16, (long.0 >> 16) as i16];
                picker.at = (x.into(), y.into());
                let _ = InvalidateRect(Some(window), Some(&picker.magnifier()), false);
                if message == WM_LBUTTONDOWN {
                    picker.picked = Some(picker.color());
                    done();
                }
            }
            WM_RBUTTONDOWN | WM_KILLFOCUS => done(),
            WM_KEYDOWN if wide.0 == usize::from(VK_ESCAPE.0) => done(),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                picker.paint(dc, paint.rcPaint);
                let _ = EndPaint(window, &paint);
            }
            // Painting covers everything.
            WM_ERASEBKGND => return LRESULT(1),
            _ => return DefWindowProcW(window, message, wide, long),
        }
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_colours() {
        assert_eq!(hex(0x0a_b0ff), "#0AB0FF");
        assert_eq!(rgb(0x0a_b0ff), "rgb(10, 176, 255)");
        for (color, expected) in [
            (0xff_0000, "hsl(0, 100%, 50%)"),
            (0x00_8000, "hsl(120, 100%, 25%)"),
            (0x33_66cc, "hsl(220, 60%, 50%)"),
            (0xff_0001, "hsl(0, 100%, 50%)"),
            (0x80_8080, "hsl(0, 0%, 50%)"),
        ] {
            assert_eq!(hsl(color), expected);
        }
    }
}
