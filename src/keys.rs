//! The shortcuts that work from any app: what they do, and which keys they can be.

use rune::{Shortcut, ShortcutError};

use crate::shortcuts::Keys;

/// Keys apps or Figaro itself can't do without.
const NEEDED: [&str; 9] = [
    "ctrl+a",
    "ctrl+c",
    "ctrl+v",
    "ctrl+x",
    "ctrl+z",
    "ctrl+enter",
    "alt+tab",
    "alt+escape",
    "alt+f4",
];

/// What a shortcut does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hotkey {
    /// Opens and closes the launcher.
    Open,
    /// Opens and closes the emoji.
    Emoji,
}

impl Hotkey {
    /// Every one, in the order of `Sources::hotkeys`.
    pub const ALL: [Self; 2] = [Self::Open, Self::Emoji];

    /// What it's for, such as "Alt Space is for `name`".
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "Figaro",
            Self::Emoji => "emoji",
        }
    }

    /// The keys without a choice, then the ones for when another app has those.
    pub fn defaults(self) -> [Shortcut; 2] {
        let keys = match self {
            Self::Open => ["alt+space", "alt+shift+space"],
            Self::Emoji => ["alt+semicolon", "alt+shift+semicolon"],
        };
        keys.map(|keys| keys.parse().expect("a test reads them all"))
    }

    /// The keys the user wants for it.
    pub fn wanted(self, keys: &Keys) -> Shortcut {
        let chosen = match self {
            Self::Open => &keys.open,
            Self::Emoji => &keys.emoji,
        };
        let [default, _] = self.defaults();
        chosen.clone().unwrap_or(default)
    }
}

/// How the keys read, such as "Alt Space".
pub fn label(keys: &Shortcut) -> String {
    keys.keycaps().join(" ")
}

/// Fails, saying why, if the keys would get in the way of typing or of other apps.
pub fn check(keys: &Shortcut) -> Result<(), String> {
    if keys.require_modifier().is_err() {
        return Err(format!("Add Ctrl, Alt or Win to {}", label(keys)));
    }
    if NEEDED.contains(&keys.to_string().as_str()) {
        return Err(format!("Apps need {} themselves", label(keys)));
    }
    Ok(())
}

/// Tries `candidates` in order until one works, and returns it with what `register` made of it.
pub fn first_free<T>(
    candidates: impl IntoIterator<Item = Shortcut>,
    mut register: impl FnMut(&Shortcut) -> Result<T, ShortcutError>,
) -> Option<(Shortcut, T)> {
    candidates.into_iter().find_map(|keys| {
        let result = register(&keys);
        if let Err(e) = &result {
            tracing::warn!("couldn't have {keys}: {e}");
        }
        result.ok().map(|registered| (keys, registered))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_shortcut_gives_way_to_the_next() {
        for hotkey in Hotkey::ALL {
            let [default, backup] = hotkey.defaults();
            assert!(check(&default).is_ok() && check(&backup).is_ok());
            let found = first_free(hotkey.defaults(), |keys| match *keys == default {
                true => Err(ShortcutError::Conflict),
                false => Ok(7),
            });
            assert_eq!(found, Some((backup, 7)));
            let none = first_free(hotkey.defaults(), |_| Err::<(), _>(ShortcutError::Conflict));
            assert_eq!(none, None);
        }
    }

    #[test]
    fn keys_that_would_get_in_the_way_are_refused() {
        let is_fine = |keys: &str| check(&keys.parse().unwrap()).is_ok();
        for name in NEEDED.into_iter().chain(["k", "shift+k"]) {
            assert!(!is_fine(name), "{name}");
        }
        assert!(is_fine("ctrl+k") && is_fine("super+shift+c") && is_fine("f9"));
        assert_eq!(
            label(&"shift+alt+space".parse().unwrap()),
            "Alt Shift Space"
        );
    }
}
