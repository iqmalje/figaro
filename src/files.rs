//! Files and folders: a name index of the user's own folders, folder listings and previews.

use std::collections::VecDeque;
use std::fs::{self, DirEntry, Metadata};
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Folders under the user's profile to index.
const ROOTS: [&str; 8] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Pictures",
    "Videos",
    "Music",
    "Projects",
    "OneDrive",
];

/// Folders of generated files, which would drown real results.
/// "cache" alone isn't here, as source code uses that name too.
const SKIPPED: [&str; 4] = ["node_modules", "target", "__pycache__", "httpcache"];

/// A file at the top of every Chromium profile. Game launchers put theirs in Documents, with
/// hundreds of cache files in it.
const BROWSER_PROFILE: &str = "Local State";

/// shortcut: names past this many aren't indexed, switch to the NTFS journal if that's ever hit.
const MAX_ENTRIES: usize = 300_000;

/// Bytes read for a text preview.
const PREVIEW: u64 = 4096;

const HIDDEN: u32 = 0x2;
const REPARSE_POINT: u32 = 0x400;
/// `OFFLINE`, `RECALL_ON_OPEN` and `RECALL_ON_DATA_ACCESS`: reading these downloads them.
const IN_CLOUD: u32 = 0x1000 | 0x4_0000 | 0x40_0000;

/// A file or folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// `name` in lowercase, to search.
    pub search: String,
    pub is_dir: bool,
}

/// What the preview pane shows for a path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub text: String,
    pub meta: String,
}

/// The user's profile folder.
pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\"))
}

/// Indexes the names in `ROOTS`.
pub fn index() -> Vec<Entry> {
    walk(ROOTS.iter().map(|root| home().join(root)).collect())
}

/// Lists everything under `folders`, nearest first, leaving out hidden and generated folders.
fn walk(mut folders: VecDeque<PathBuf>) -> Vec<Entry> {
    let mut found = Vec::new();
    while let Some(folder) = folders.pop_front() {
        if folder.join(BROWSER_PROFILE).is_file() {
            continue;
        }
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if found.len() == MAX_ENTRIES {
                return found;
            }
            let Some((entry, meta)) = visible(&entry) else {
                continue;
            };
            // Links may lead back up; cloud folders are links too, but only their top is.
            let is_link =
                meta.file_attributes() & REPARSE_POINT != 0 && meta.file_type().is_symlink();
            if entry.is_dir
                && !is_link
                && !entry.name.starts_with('.')
                && !SKIPPED.contains(&entry.search.as_str())
            {
                folders.push_back(entry.path.clone());
            }
            found.push(entry);
        }
    }
    found
}

/// Lists a folder: folders first, then by name.
pub fn list(folder: &Path) -> std::io::Result<Vec<Entry>> {
    let mut entries: Vec<_> = fs::read_dir(folder)?
        .flatten()
        .filter_map(|e| Some(visible(&e)?.0))
        .collect();
    entries.sort_by(|a, b| (!a.is_dir, &a.search).cmp(&(!b.is_dir, &b.search)));
    Ok(entries)
}

/// The entry and its metadata, unless it's hidden.
fn visible(entry: &DirEntry) -> Option<(Entry, Metadata)> {
    let meta = entry.metadata().ok()?;
    if meta.file_attributes() & HIDDEN != 0 {
        return None;
    }
    let name = entry.file_name().to_string_lossy().into_owned();
    Some((
        Entry {
            path: entry.path(),
            search: name.to_lowercase(),
            name,
            is_dir: meta.is_dir(),
        },
        meta,
    ))
}

/// Previews a folder's contents or a text file's start.
pub fn preview(path: &Path) -> Preview {
    let Ok(meta) = fs::metadata(path) else {
        return Preview {
            text: "Can't read this".into(),
            meta: String::new(),
        };
    };
    if meta.is_dir() {
        let entries = list(path).unwrap_or_default();
        let text = entries.iter().take(14).map(|e| {
            if e.is_dir {
                format!("{}\\", e.name)
            } else {
                e.name.clone()
            }
        });
        let text = if entries.is_empty() {
            "Empty folder".into()
        } else {
            text.collect::<Vec<_>>().join("\n")
        };
        return Preview {
            text,
            meta: format!("{} items", entries.len()),
        };
    }
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| jiff::Zoned::try_from(time).ok());
    let modified = modified
        .map(|t| t.strftime("\nChanged %-d %b %Y, %H:%M").to_string())
        .unwrap_or_default();
    let text = if meta.file_attributes() & IN_CLOUD != 0 {
        None
    } else {
        text_start(path)
    };
    Preview {
        text: text.unwrap_or_else(|| "No preview".into()),
        meta: format!("{}{modified}", size(meta.len())),
    }
}

/// The start of a text file, or `None` for anything else.
fn text_start(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(PREVIEW)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.contains(&0) {
        return None;
    }
    // The cut may land inside a character, which then reads as a replacement mark.
    Some(excerpt(&String::from_utf8_lossy(&bytes)))
}

/// The first lines of `text`, ready to draw.
pub fn excerpt(text: &str) -> String {
    let start: String = text.chars().take(PREVIEW as usize).collect();
    let text = start.replace('\t', "    ").replace('\r', "");
    text.lines().take(24).collect::<Vec<_>>().join("\n")
}

/// A file size in the largest unit that keeps it at 1 or more.
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["bytes", "KB", "MB"] {
        if value < 1024.0 {
            return if unit == "bytes" {
                format!("{bytes} {unit}")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{value:.1} GB")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_lists_and_previews() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in ["src", "target", ".git"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        fs::write(root.join("Alpha.txt"), "one\r\n\ttwo").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("target/out.bin"), [0u8, 1, 2]).unwrap();

        fs::create_dir(root.join("Browser")).unwrap();
        fs::write(root.join("Browser").join(BROWSER_PROFILE), "{}").unwrap();
        fs::write(root.join("Browser/LOCK"), "").unwrap();

        let names: Vec<_> = walk([root.to_path_buf()].into())
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.contains(&"main.rs".to_string()));
        assert!(
            !names.contains(&"out.bin".to_string()),
            "generated folders are skipped"
        );
        assert!(
            !names.contains(&"LOCK".to_string()),
            "browser profiles are skipped"
        );
        assert!(
            names.contains(&"Browser".to_string()),
            "but can still be found and opened"
        );
        fs::remove_dir_all(root.join("Browser")).unwrap();

        let listed: Vec<_> = list(root).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(listed, [".git", "src", "target", "Alpha.txt"]);

        assert_eq!(preview(&root.join("Alpha.txt")).text, "one\n    two");
        assert_eq!(preview(&root.join("target/out.bin")).text, "No preview");
        assert_eq!(preview(&root.join("src")).text, "main.rs");
        assert_eq!(preview(&root.join("gone")).text, "Can't read this");
    }

    #[test]
    fn sizes() {
        assert_eq!(size(12), "12 bytes");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(5 << 30), "5.0 GB");
    }
}
