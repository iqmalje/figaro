//! Copied text and images on disk, so they survive a restart.
//!
//! Copies are often private, so each is encrypted by Windows for this user account. One file per
//! copy, named by when it was copied, whether it's pinned, and a hash of it.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

use crate::clipboard::{Clip, Content, Picture};

/// The folder copies are saved in.
pub struct Store {
    folder: PathBuf,
    /// Files read or written here. Only these are ever deleted.
    saved: HashSet<String>,
}

impl Store {
    /// Opens the folder, making it if needed, and reads the copies in it, newest first.
    pub fn open(folder: PathBuf) -> Result<(Self, Vec<Clip>)> {
        fs::create_dir_all(&folder)?;
        let mut names: Vec<String> = fs::read_dir(&folder)?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".clip"))
            .collect();
        names.sort_unstable_by(|a, b| b.cmp(a));
        let mut store = Self {
            folder,
            saved: HashSet::new(),
        };
        let mut clips = Vec::new();
        for name in names {
            match store.read(&name) {
                Ok(clip) => {
                    clips.push(clip);
                    store.saved.insert(name);
                }
                Err(e) => tracing::warn!("couldn't read the saved copy {name}: {e:#}"),
            }
        }
        Ok((store, clips))
    }

    /// Reads one copy.
    fn read(&self, name: &str) -> Result<Clip> {
        let mut parts = name.split('-');
        let (at, pinned) = (parts.next().context("time")?, parts.next());
        let at = Timestamp::from_millisecond(at.parse()?)?.to_zoned(TimeZone::system());
        let bytes = decrypt(&fs::read(self.folder.join(name))?)?;
        let (kind, bytes) = bytes.split_first().context("empty")?;
        let content = match kind {
            b't' => Content::Text(String::from_utf8(bytes.to_vec())?.into()),
            _ => Content::Image(Arc::new(Picture::from_png(bytes.to_vec())?)),
        };
        Ok(Clip::new(content, at, pinned == Some("pinned")))
    }

    /// Makes the folder hold exactly `clips`.
    pub fn save(&mut self, clips: &[Clip]) {
        let mut wanted = HashSet::new();
        for clip in clips {
            let name = name(clip);
            if !self.saved.contains(&name) {
                if let Err(e) = self.write(&name, clip) {
                    tracing::warn!("couldn't save a copy: {e:#}");
                    continue;
                }
                self.saved.insert(name.clone());
            }
            wanted.insert(name);
        }
        let folder = &self.folder;
        // One that can't be deleted now is tried again next time.
        self.saved.retain(|name| {
            wanted.contains(name)
                || fs::remove_file(folder.join(name))
                    .inspect_err(|e| tracing::warn!("couldn't delete a saved copy: {e}"))
                    .is_err()
        });
    }

    /// Writes one copy, under another name until it's complete.
    fn write(&self, name: &str, clip: &Clip) -> Result<()> {
        let (kind, bytes) = match &clip.content {
            Content::Text(text) => (b't', text.as_bytes()),
            Content::Image(picture) => (b'i', picture.png()),
        };
        let mut plain = vec![kind];
        plain.extend_from_slice(bytes);
        let part = self.folder.join("part");
        fs::write(&part, encrypt(&plain)?)?;
        fs::rename(part, self.folder.join(name))?;
        Ok(())
    }
}

/// The file name for a copy. Sorting names sorts by time: it has 13 digits until the year 2286.
fn name(clip: &Clip) -> String {
    let at = clip.at.timestamp().as_millisecond();
    let pinned = if clip.is_pinned { "pinned" } else { "recent" };
    format!("{at}-{pinned}-{:016x}.clip", clip.content.id())
}

/// Encrypts bytes so that only this Windows user can read them.
pub fn encrypt(bytes: &[u8]) -> Result<Vec<u8>> {
    let input = blob(bytes)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `bytes`, which outlives the call; Windows allocates the output.
    unsafe {
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        CryptProtectData(&input, None, None, None, None, flags, &mut output)?;
        Ok(take(output))
    }
}

/// Reverses `encrypt`.
pub fn decrypt(bytes: &[u8]) -> Result<Vec<u8>> {
    let input = blob(bytes)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `encrypt`.
    unsafe {
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        CryptUnprotectData(&input, None, None, None, None, flags, &mut output)?;
        Ok(take(output))
    }
}

/// Points Windows at `bytes`, which it only reads.
fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// Copies out what Windows allocated, and frees it.
///
/// # Safety
///
/// `blob` must come from a successful call that allocated it with `LocalAlloc`.
unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let bytes = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(blob.pbData.cast())));
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{pin, remember};
    use jiff::{ToSpan, Zoned};

    #[test]
    fn copies_survive_a_restart_unreadable_to_others() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Store::open(dir.path().join("clips")).unwrap();
        let (mut store, mut clips) = open();
        let start = Zoned::now();
        let image = Picture::new(3, 2, vec![7; 24]).unwrap();
        let copies = ["secret".into(), Content::Image(image.into()), "last".into()];
        for (i, content) in copies.into_iter().enumerate() {
            remember(&mut clips, content, &start + (i as i64).seconds());
        }
        pin(&mut clips, &"secret".into(), true);
        store.save(&clips);

        let (mut store, read) = open();
        let shape = |clips: &[Clip]| -> Vec<_> {
            let one = |c: &Clip| (c.content.clone(), c.is_pinned);
            clips.iter().map(one).collect()
        };
        assert_eq!(shape(&read), shape(&clips));
        let files = || fs::read_dir(dir.path().join("clips")).unwrap().flatten();
        assert_eq!(files().count(), 3);
        for file in files() {
            let bytes = fs::read(file.path()).unwrap();
            assert!(!bytes.windows(6).any(|part| part == b"secret"));
        }

        fs::write(dir.path().join("clips/1-recent-0.clip"), "broken").unwrap();
        store.save(&read[..1]);
        assert_eq!(shape(&open().1), shape(&read[..1]));
        assert_eq!(files().count(), 2, "a file it couldn't read is left alone");
    }
}
