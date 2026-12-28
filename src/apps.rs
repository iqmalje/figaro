//! Installed apps: everything in Windows' Applications folder, desktop and Store alike.

use std::ffi::c_void;

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::{PROPERTYKEY, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2,
    IShellItemImageFactory, KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderItem,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, SIIGBF_ICONONLY,
};
use windows::core::{GUID, HSTRING, Interface, PWSTR};

/// `System.Link.TargetParsingPath`: what a shortcut points at.
const TARGET: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25),
    pid: 2,
};

/// Pixels along an app icon's side: sharp at 22 points on a 200% display.
const ICON: i32 = 48;

/// An installed app.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// Its id in the Applications folder, which launches it.
    pub id: String,
    /// Its name in the Start menu.
    pub name: String,
    /// `name` in lowercase, to search.
    pub search: String,
    /// Lowercase process names its windows may have.
    processes: Vec<String>,
}

impl App {
    /// An app from its id, name and, for a desktop app, the file it runs.
    pub fn new(id: String, name: String, target: Option<&str>) -> Self {
        let mut processes = vec![name.to_lowercase().replace(' ', "")];
        if let Some(file) = target.and_then(|t| t.rsplit('\\').next()) {
            processes.push(file.to_lowercase().trim_end_matches(".exe").to_string());
        } else if let Some((package, _)) = id.split_once('_') {
            // A Store id reads `Publisher.Package_hash!App`.
            processes.push(package.rsplit('.').next().unwrap_or(package).to_lowercase());
        }
        Self {
            search: name.to_lowercase(),
            id,
            name,
            processes,
        }
    }

    /// Whether a window of process `name` belongs to this app.
    pub fn owns(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.processes.contains(&name)
    }

    /// Whether this is worth listing: not an uninstaller, manual or website.
    fn is_app(&self, target: Option<&str>) -> bool {
        let target = target.unwrap_or_default().to_lowercase();
        let is_other = [".pdf", ".chm", ".txt", ".html", ".htm", ".url"]
            .iter()
            .any(|end| target.ends_with(end))
            || target.starts_with("http");
        !is_other && !self.search.starts_with("uninstall")
    }
}

/// Prepares the calling thread to use the shell.
pub fn init_com() {
    // SAFETY: no preconditions. The threads that call this keep COM until they exit.
    if let Err(e) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        tracing::warn!("COM init failed: {e}");
    }
}

/// Lists the installed apps. Needs `init_com` on this thread.
pub fn list() -> Result<Vec<App>> {
    let mut apps = Vec::new();
    // SAFETY: COM calls on interfaces that live through the loop; `next` outlives each call.
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
            .context("Applications folder")?;
        let items: IEnumShellItems = folder
            .BindToHandler(None, &BHID_EnumItems)
            .context("list apps")?;
        loop {
            let mut next = [None];
            let _ = items.Next(&mut next, None);
            let [Some(item)] = next else { break };
            let (Ok(name), Ok(id)) = (
                item.GetDisplayName(SIGDN_NORMALDISPLAY),
                item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING),
            ) else {
                continue;
            };
            let target = item
                .cast::<IShellItem2>()
                .and_then(|i| i.GetString(&TARGET))
                .ok()
                .map(|t| take(t));
            let app = App::new(take(id), take(name), target.as_deref());
            if app.is_app(target.as_deref()) {
                apps.push(app);
            }
        }
    }
    Ok(apps)
}

/// Copies a string the shell allocated, and frees it.
///
/// # Safety
///
/// `text` must be a NUL-terminated string from `CoTaskMemAlloc`, not used afterwards.
unsafe fn take(text: PWSTR) -> String {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let copy = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0 as *const c_void));
        copy
    }
}

/// The app's icon as straight RGBA with its width and height. Needs `init_com` on this thread.
pub fn icon(id: &str) -> Result<(u32, u32, Vec<u8>)> {
    let path = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
    // SAFETY: `path` outlives the call; the bitmap is ours and deleted after reading.
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&path, None)?;
        let bitmap = factory.GetImage(SIZE { cx: ICON, cy: ICON }, SIIGBF_ICONONLY)?;
        let pixels = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        pixels
    }
}

/// Reads a premultiplied bitmap into straight RGBA, top row first.
fn pixels(bitmap: HBITMAP) -> Result<(u32, u32, Vec<u8>)> {
    let mut info = BITMAP::default();
    // SAFETY: `info` is as large as the size passed.
    let read = unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        )
    };
    ensure!(
        read != 0 && info.bmWidth > 0 && info.bmHeight > 0,
        "no bitmap"
    );
    let (width, height) = (info.bmWidth as u32, info.bmHeight as u32);
    let mut data = vec![0u8; (width * height * 4) as usize];
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: info.bmWidth,
            biHeight: -info.bmHeight, // Negative: top-down rows.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: `data` holds the 32-bit pixels `header` declares; the DC is released right after.
    let lines = unsafe {
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height,
            Some(data.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        lines
    };
    ensure!(lines != 0, "no pixels");
    // Bitmaps without an alpha channel store 0 there; treat them as opaque.
    let is_opaque = data.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for p in data.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        match p[3] {
            _ if is_opaque => p[3] = 255,
            0 | 255 => {}
            a => p[..3]
                .iter_mut()
                .for_each(|c| *c = (*c as u32 * 255 / a as u32).min(255) as u8),
        }
    }
    Ok((width, height, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_own_their_windows() {
        let zen = App::new(
            "F0DC".into(),
            "Zen".into(),
            Some(r"C:\Program Files\Zen Browser\zen.exe"),
        );
        assert!(zen.owns("zen"));
        let terminal = App::new(
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
            "Terminal".into(),
            None,
        );
        assert!(terminal.owns("WindowsTerminal"));
        let code = App::new(
            "Microsoft.VisualStudioCode".into(),
            "Visual Studio Code".into(),
            Some(r"C:\Code.exe"),
        );
        assert!(code.owns("Code") && !code.owns("zen"));
    }

    /// Reads this machine's real apps and an icon.
    #[test]
    fn lists_installed_apps_with_icons() {
        init_com();
        let apps = list().unwrap();
        assert!(apps.len() > 5, "{apps:?}");
        assert!(apps.iter().all(|a| !a.search.starts_with("uninstall")));
        let (width, height, data) = apps.iter().find_map(|a| icon(&a.id).ok()).expect("an icon");
        assert_eq!(data.len(), (width * height * 4) as usize);
        assert!(data.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
    }
}
