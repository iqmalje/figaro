//! The launcher's state, keys and view.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use crate::glazewm::{self, GlazeWm};
use crate::icons::{self, Icons};
use anyhow::Result;
use rune::{
    AppHandle, AppSpec, Color, Cx, El, Key, KeyEvent, PhysicalInput, PhysicalKeyCode, Pixels,
    ScrollSpec, Shortcut, ShortcutError, ShortcutId, SurfaceFit, TextEdit, Tx, col, el, row,
    spacer, text_input,
};

use crate::actions::{self, Action};
use crate::apps::App;
use crate::calc::{self, Answer};
use crate::chat::{self, Chat, News, SignIn, Turn};
use crate::clipboard::{self, Clip, Content};
use crate::files::{self, Entry, Preview};
use crate::habits;
use crate::keys::{self, Hotkey};
use crate::look::{self, Look, Scene};
use crate::rows::{Icon, Mode, Prompt, Row, Section, Sources, glyph, plain, section};
use crate::shortcuts;
use crate::style::{self, Backdrop, SHADOW, Style, glyph as icon_text, rgb};
use crate::world::Rates;
use crate::{agent, color, picture, place, processes, shader, winget};

const SEARCH_H: f32 = 56.0;
const LIST_H: f32 = 384.0;
const FOOTER_H: f32 = 44.0;
const HEAD_H: f32 = 26.0;
/// The window's size in points.
pub const SIZE: (f32, f32) = (
    720.0 + 2.0 * SHADOW,
    SEARCH_H + LIST_H + FOOTER_H + 2.0 + 2.0 * SHADOW,
);
/// Emoji in a row of the strip.
const STRIP_COLS: usize = 9;
const STRIP_CELL: f32 = 40.0;
const STRIP_PAD: f32 = 6.0;
const STRIP_SEARCH_H: f32 = 42.0;
/// Two rows of emoji.
const STRIP_LIST_H: f32 = 2.0 * STRIP_CELL + 2.0 * STRIP_PAD;
/// The emoji under a search field, in points.
const STRIP_PANEL: (f32, f32) = (
    STRIP_COLS as f32 * STRIP_CELL + 2.0 * STRIP_PAD,
    STRIP_SEARCH_H + 1.0 + STRIP_LIST_H,
);
/// The window's size in points as the strip.
const STRIP_SIZE: (f32, f32) = (STRIP_PANEL.0 + 2.0 * SHADOW, STRIP_PANEL.1 + 2.0 * SHADOW);
/// Points from the top of the screen to the window.
const TOP: f32 = 182.0;
/// How old apps and files may get before opening the launcher refreshes them.
const STALE: Duration = Duration::from_secs(30);
/// How long GlazeWM gets to notice a window it's about to be told something about.
const FOLLOW: Duration = Duration::from_secs(1);
/// How long the launcher takes to leave the screen before a colour is picked from it.
const VANISH: Duration = Duration::from_millis(150);
/// How long Figaro stays hidden before it gives memory back. The next opening takes about a frame
/// longer, so not while it's in use.
const REST: Duration = Duration::from_secs(60);
/// Launched apps remembered.
const MAX_RECENT: usize = 50;

/// An icon ready to draw, with the letter to put on it if it's a fallback tile.
type Picture = (Pixels, Option<char>);

/// A file a look's background needs.
#[derive(Debug, Clone, PartialEq)]
enum Source {
    /// This picture, or the wallpaper.
    Picture(Option<PathBuf>),
    /// The background with this file name.
    Shader(String),
}

impl Source {
    /// What `look` needs, if anything.
    fn of(look: &Look) -> Option<Self> {
        match look.scene {
            Scene::Picture => Some(Self::Picture(look.picture.clone())),
            Scene::Custom => Some(Self::Shader(look.shader.clone().unwrap_or_default())),
            _ => None,
        }
    }

    /// Reads it. This can take a moment.
    fn load(&self, folder: &Path) -> Result<Asset> {
        Ok(match self {
            Self::Picture(path) => {
                let loaded = picture::load(path.as_deref())?;
                Asset::Picture(Backdrop {
                    pixels: picture(loaded.width, loaded.height, loaded.rgba),
                    extremes: loaded.extremes,
                })
            }
            Self::Shader(name) => {
                Asset::Shader(shader::load(&folder.join(look::BACKGROUNDS), name)?)
            }
        })
    }
}

/// A background's file, loaded.
enum Asset {
    Picture(Backdrop),
    Shader(Arc<str>),
}

/// Somewhere to come back to.
struct Place {
    mode: Mode,
    query: TextEdit,
    picked: usize,
}

/// The launcher.
pub struct Figaro {
    query: TextEdit,
    mode: Mode,
    /// The picked row, counted across sections.
    picked: usize,
    pub sources: Sources,
    answer: Option<Answer>,
    sections: Vec<Section>,
    preview: Preview,
    /// The picked image, shown in place of the preview's text.
    picture: Option<Pixels>,
    /// Why what's shown can't be.
    problem: Option<String>,
    /// What's being waited for.
    busy: Option<&'static str>,
    /// Counts what was waited for, so late results of earlier work are dropped.
    job: u64,
    /// News shown at the bottom until the next key.
    notice: Option<String>,
    /// What's under a menu, prompt or question, outermost first.
    under: Vec<Place>,
    chat: Option<Chat>,
    /// Signing in to Claude, while the user is asked to in their browser.
    sign_in: Option<SignIn>,
    /// Exchange rates, once there are any.
    pub rates: Option<Rates>,
    app_icons: HashMap<String, Picture>,
    window_icons: HashMap<String, Picture>,
    icons: Icons,
    /// Windows' accent colour, `0xRRGGBB`.
    accent: u32,
    /// The picked look, worn until something else is picked.
    trying: Option<Look>,
    /// The look before the last change.
    older_look: Option<Look>,
    /// What the background needs, once it's loaded.
    asset: Option<(Source, Asset)>,
    /// What's being loaded.
    loading: Option<Source>,
    /// What couldn't be, so it isn't tried over and over.
    unusable: Option<Source>,
    /// Where the look, saved looks and backgrounds are kept, if anywhere.
    pub folder: Option<PathBuf>,
    /// The window, absent in headless tests.
    pub window: Option<AppHandle<Figaro>>,
    /// The window's native handle, 0 until it exists.
    pub native: Rc<Cell<u64>>,
    /// Sends GlazeWM commands.
    pub glazewm: Option<GlazeWm>,
    /// A command for a window, sent once GlazeWM has it focused.
    waiting: Option<(u64, String, Instant)>,
    /// Where the clipboard history goes to be saved.
    pub save_clips: Option<Sender<Vec<Clip>>>,
    /// The keys held down to become a shortcut.
    held: Option<Shortcut>,
    /// The user's quicklinks, aliases and snippets, if they're kept.
    pub shortcuts_file: Option<PathBuf>,
    /// Asks the background thread to refresh apps and files.
    pub refresh: Option<Sender<()>>,
    refreshed: Instant,
    /// Where launched apps are remembered, if anywhere.
    pub recent_file: Option<PathBuf>,
    shown_at: Option<Instant>,
    /// Whether it opened on the emoji, so that going back from them closes it.
    is_emoji_only: bool,
    /// Whether it's the small strip of emoji beside the text cursor, instead of the whole panel.
    is_strip: bool,
    /// The query and row of the last picked emoji. The list stays as it is while picking goes on.
    last_emoji: Option<(String, Row)>,
    /// Whether the focus is away to paste emoji.
    is_pasting: bool,
    /// Emoji picked while it is.
    to_paste: String,
    /// When it was last hidden.
    hidden_at: Instant,
    /// Where the window opened, to tell whether it was dragged since.
    opened_at: Option<(i32, i32)>,
    /// Where it was last dragged to, in pixels.
    pub dragged_to: Option<(i32, i32)>,
    /// Where `dragged_to` is remembered, if anywhere.
    pub position_file: Option<PathBuf>,
    /// The window that was in front before the launcher, to paste into.
    behind: u64,
}

impl Default for Figaro {
    /// An empty launcher with no window or background work.
    fn default() -> Self {
        let mut figaro = Self {
            query: TextEdit::new(""),
            mode: Mode::Root,
            picked: 0,
            sources: Sources::default(),
            answer: None,
            sections: Vec::new(),
            preview: Preview::default(),
            picture: None,
            problem: None,
            busy: None,
            job: 0,
            notice: None,
            under: Vec::new(),
            chat: None,
            sign_in: None,
            rates: None,
            app_icons: HashMap::new(),
            window_icons: HashMap::new(),
            icons: Icons::new(32),
            accent: style::accent(),
            trying: None,
            older_look: None,
            asset: None,
            loading: None,
            unusable: None,
            folder: None,
            window: None,
            native: Rc::default(),
            glazewm: None,
            waiting: None,
            save_clips: None,
            held: None,
            shortcuts_file: None,
            refresh: None,
            refreshed: Instant::now(),
            recent_file: None,
            shown_at: None,
            is_emoji_only: false,
            is_strip: false,
            last_emoji: None,
            is_pasting: false,
            to_paste: String::new(),
            hidden_at: Instant::now(),
            opened_at: None,
            dragged_to: None,
            position_file: None,
            behind: 0,
        };
        figaro.query.focused = true;
        figaro.search();
        figaro
    }
}

impl Figaro {
    /// Shows a fresh launcher on the monitor with the pointer, or hides it if it's open.
    pub fn toggle(&mut self, tx: &mut Tx) {
        tracing::debug!("hotkey, shown: {}", self.shown_at.is_some());
        if self.is_shown() {
            if self.is_out_of_focus() {
                return actions::focus(self.native.get());
            }
            return match self.mode {
                Mode::Keys(hotkey) => self.reuse_keys(hotkey, Hotkey::Open, tx),
                _ => self.hide(),
            };
        }
        self.is_emoji_only = false;
        // A conversation is still there when the launcher comes back.
        if self.chat.is_some() {
            self.surface(true, tx);
        }
        if self.chat.is_none() || self.mode != Mode::Chat {
            self.go(Mode::Root, tx);
        }
        self.open(false);
    }

    /// Shows the emoji beside the text cursor, or in the launcher if it's open, or hides them.
    pub fn toggle_emoji(&mut self, tx: &mut Tx) {
        let is_shown = self.is_shown();
        if is_shown && self.is_out_of_focus() {
            actions::focus(self.native.get());
            if self.mode == Mode::Emoji {
                return;
            }
        }
        if is_shown && let Mode::Keys(hotkey) = self.mode {
            return self.reuse_keys(hotkey, Hotkey::Emoji, tx);
        }
        if is_shown && self.mode == Mode::Emoji {
            return self.hide();
        }
        if self.chat.is_some() {
            self.surface(true, tx);
            self.dig(Mode::Emoji, tx);
        } else {
            self.go(Mode::Emoji, tx);
        }
        self.is_emoji_only = !is_shown;
        if !is_shown {
            self.open(true);
        }
    }

    /// Whether it's open but another window gets the typing, as when Windows didn't let it take the
    /// focus at sign-in.
    fn is_out_of_focus(&self) -> bool {
        let native = self.native.get();
        native != 0 && !self.is_pasting && clipboard::front() != native
    }

    /// Shows the launcher as it is, as the strip if `is_strip`.
    fn open(&mut self, is_strip: bool) {
        if self.is_strip != is_strip {
            self.is_strip = is_strip;
            actions::resize(self.native.get(), if is_strip { STRIP_SIZE } else { SIZE });
        }
        self.sources.has_claude = chat::is_installed();
        self.shown_at = Some(Instant::now());
        self.behind = clipboard::front();
        self.accent = style::accent();
        self.load_shortcuts();
        self.load_look();
        self.search();
        if self.refreshed.elapsed() > STALE
            && let Some(refresh) = &self.refresh
        {
            self.refreshed = Instant::now();
            let _ = refresh.send(());
        }
        if let Some(window) = &self.window {
            // Dragged mostly off the screen, or onto a monitor that's gone, it opens at the top again.
            match self.dragged_to.filter(|at| is_reachable(*at)) {
                _ if is_strip => {
                    let ((x, y), scale) = place::by_text(self.behind, STRIP_PANEL);
                    let shadow = (SHADOW * scale).round() as i32;
                    window.set_position((x - shadow, y - shadow));
                }
                Some(at) => window.set_position(at),
                None => window.set_position(place::at_top(SIZE.0, TOP)),
            }
            // Not `open()`: it takes the focus with a fake Alt press, which AutoHotkey's Alt hotkeys
            // swallow. The update runs right after the window shows.
            window.show();
            let again = window.clone();
            window.update(move |_, _| {
                again.update(move |s, _| {
                    // The first time, the window only exists by now.
                    let native = s.native.get();
                    actions::focus(native);
                    // The strip has its own place each time, so dragging it isn't remembered.
                    s.opened_at = actions::position(native).filter(|_| !s.is_strip);
                });
            });
        }
    }

    /// Gives memory back once Figaro has been hidden for `REST`.
    pub fn rest(&mut self) {
        self.hidden_at = Instant::now();
        let (Some(window), hidden_at) = (self.window.clone(), self.hidden_at) else {
            return;
        };
        thread::spawn(move || {
            thread::sleep(REST);
            window.update(move |s, _| {
                if s.is_hidden_since(hidden_at) {
                    actions::trim_memory();
                }
            });
        });
    }

    /// Whether it's hidden, and hasn't been open since `at`.
    fn is_hidden_since(&self, at: Instant) -> bool {
        !self.is_shown() && self.hidden_at == at
    }

    /// Hides the window, keeping it ready.
    fn hide(&mut self) {
        self.shown_at = None;
        self.last_emoji = None;
        self.keep_position(actions::position(self.native.get()));
        if let Some(window) = &self.window {
            window.hide();
        }
        self.rest();
    }

    /// Remembers where the window is as it hides, if it was dragged there.
    fn keep_position(&mut self, now: Option<(i32, i32)>) {
        let (Some(opened), Some(now)) = (self.opened_at.take(), now) else {
            return;
        };
        if now == opened {
            return;
        }
        self.dragged_to = Some(now);
        if let Some(file) = &self.position_file
            && let Err(e) = std::fs::write(file, format!("{} {}", now.0, now.1))
        {
            tracing::warn!("couldn't save the position to {}: {e}", file.display());
        }
    }

    /// Follows the window's focus: a click elsewhere hides the launcher.
    pub fn on_focus(&mut self, focused: bool, _: &mut Tx) {
        tracing::debug!("focused: {focused}");
        if self.is_pasting {
            return;
        }
        match self.shown_at {
            Some(at) if focused => tracing::info!("open after {:?}", at.elapsed()),
            Some(_) => self.hide(),
            None => {}
        }
    }

    /// Shows a few ordinary rows, for a picture of the look.
    pub fn show_sample(&mut self) {
        self.sources.apps = ["Browser", "Mail", "Music", "Photos"]
            .map(|name| App::new(name.into(), name.into(), None))
            .into();
        self.search();
    }

    /// Takes a fresh list of apps.
    pub fn set_apps(&mut self, apps: Vec<App>) {
        self.sources.apps = apps;
        self.search();
    }

    /// Takes a fresh file index.
    pub fn set_files(&mut self, files: Vec<Entry>) {
        self.sources.files = files;
        self.search();
    }

    /// Remembers something copied.
    pub fn add_clip(&mut self, content: Content) {
        clipboard::remember(&mut self.sources.clips, content, jiff::Zoned::now());
        self.clips_changed();
    }

    /// Takes the clipboard history of earlier runs.
    pub fn set_clips(&mut self, clips: Vec<Clip>) {
        self.sources.clips = clips;
    }

    /// Shows and saves the clipboard history.
    fn clips_changed(&mut self) {
        if self.mode == Mode::Clipboard {
            self.search();
        }
        if let Some(save) = &self.save_clips {
            let _ = save.send(self.sources.clips.clone());
        }
    }

    /// Reads the user's shortcuts. A mistake in the file keeps the ones from before it.
    fn load_shortcuts(&mut self) {
        let Some(file) = &self.shortcuts_file else {
            return;
        };
        self.sources.mistake = None;
        let before = self.sources.shortcuts.keys.clone();
        match shortcuts::load(file) {
            Ok(shortcuts) => self.sources.shortcuts = shortcuts,
            Err(e) => {
                let mistake = format!("Mistake in figaro.toml, {e}");
                self.notice = Some(mistake.clone());
                self.sources.mistake = Some(mistake);
            }
        }
        self.register_keys();
        // Otherwise it's been said already.
        if before != self.sources.shortcuts.keys && self.notice.is_none() {
            self.notice = self.sources.taken();
        }
    }

    /// Asks Windows for the shortcuts the user wants, or for others where another app has those.
    fn register_keys(&mut self) {
        let wanted = |s: &Self, hotkey: Hotkey| hotkey.wanted(&s.sources.shortcuts.keys);
        let is_wrong =
            |s: &Self, hotkey: &Hotkey| s.sources.keys(*hotkey) != Some(&wanted(s, *hotkey));
        let wrong: Vec<_> = Hotkey::ALL
            .into_iter()
            .filter(|h| is_wrong(self, h))
            .collect();
        // All of them first, so two can swap.
        let old: Vec<_> = wrong.iter().map(|h| self.release_keys(*h)).collect();
        for (hotkey, old) in wrong.into_iter().zip(old) {
            let first = [wanted(self, hotkey)].into_iter().chain(old);
            let candidates = first.chain(hotkey.defaults());
            let found = keys::first_free(candidates, |keys| self.register(hotkey, keys));
            self.sources.hotkeys[hotkey as usize] = found;
        }
    }

    /// Has `keys` do what `hotkey` says from any app.
    fn register(
        &self,
        hotkey: Hotkey,
        keys: &Shortcut,
    ) -> Result<Option<ShortcutId>, ShortcutError> {
        let press = match hotkey {
            Hotkey::Open => Self::toggle,
            Hotkey::Emoji => Self::toggle_emoji,
        };
        let window = self.window.as_ref();
        window
            .map(|window| window.register_shortcut(keys.clone(), press))
            .transpose()
    }

    /// Lets other apps have the keys of `hotkey`, and returns them.
    fn release_keys(&mut self, hotkey: Hotkey) -> Option<Shortcut> {
        let (keys, id) = self.sources.hotkeys[hotkey as usize].take()?;
        self.unregister(id);
        Some(keys)
    }

    /// Lets go of one registration.
    fn unregister(&self, id: Option<ShortcutId>) {
        if let (Some(window), Some(id)) = (&self.window, id)
            && let Err(e) = window.unregister_shortcut(id)
        {
            tracing::warn!("couldn't let go of a shortcut: {e}");
        }
    }

    /// Takes the keys of `pressed`, which only arrive as a shortcut, for `hotkey`.
    fn reuse_keys(&mut self, hotkey: Hotkey, pressed: Hotkey, tx: &mut Tx) {
        if let Some(keys) = self.sources.keys(pressed).cloned() {
            self.use_keys(hotkey, keys, tx);
        }
    }

    /// Has `keys` be the shortcut for `hotkey` from now on, or says why they can't.
    fn use_keys(&mut self, hotkey: Hotkey, keys: Shortcut, tx: &mut Tx) {
        let label = keys::label(&keys);
        match self.try_keys(hotkey, keys) {
            Ok(()) => {
                self.surface(true, tx);
                self.notice = Some(format!("{label} opens {} from now on", hotkey.name()));
            }
            Err(why) => self.notice = Some(why),
        }
    }

    /// Registers and saves `keys` for `hotkey`. If that fails, nothing changes.
    fn try_keys(&mut self, hotkey: Hotkey, keys: Shortcut) -> Result<(), String> {
        keys::check(&keys)?;
        let label = keys::label(&keys);
        let mut others = Hotkey::ALL.into_iter().filter(|h| *h != hotkey);
        if let Some(other) = others.find(|h| self.sources.keys(*h) == Some(&keys)) {
            return Err(format!("{label} is for {} already", other.name()));
        }
        let is_new = self.sources.keys(hotkey) != Some(&keys);
        let id = match is_new {
            true => self.register(hotkey, &keys).map_err(|e| match e {
                ShortcutError::Conflict => format!("Another app has {label}. Press something else"),
                e => format!("Can't use {label}: {e}"),
            })?,
            false => None,
        };
        let mut all = self.sources.shortcuts.keys.clone();
        let [default, _] = hotkey.defaults();
        let chosen = (keys != default).then(|| keys.clone());
        match hotkey {
            Hotkey::Open => all.open = chosen,
            Hotkey::Emoji => all.emoji = chosen,
        }
        if let Some(file) = &self.shortcuts_file
            && let Err(e) = shortcuts::set_keys(file, &all)
        {
            self.unregister(id);
            return Err(format!("Not saved: {e:#}"));
        }
        self.sources.shortcuts.keys = all;
        if is_new {
            self.release_keys(hotkey);
            self.sources.hotkeys[hotkey as usize] = Some((keys, id));
        }
        Ok(())
    }

    /// Takes the keys pressed for a new shortcut. Returns whether they were used.
    fn physical_key(&mut self, input: &PhysicalInput, tx: &mut Tx) -> bool {
        let Mode::Keys(hotkey) = self.mode else {
            self.held = None;
            return false;
        };
        let PhysicalInput::Key {
            key, mods, pressed, ..
        } = *input
        else {
            return false;
        };
        let is_plain = !(mods.ctrl || mods.alt || mods.logo);
        if !pressed {
            // Not before: a key still held would press the shortcut it just became. Of another app's
            // shortcut, only the release gets here.
            let keys = match self.held.take_if(|keys| keys.physical_key() == key) {
                None if self.held.is_none() && !is_plain => {
                    Shortcut::from_physical_key(key, mods).ok()
                }
                keys => keys,
            };
            return match keys {
                Some(keys) => {
                    self.use_keys(hotkey, keys, tx);
                    true
                }
                None => false,
            };
        }
        // Escape, Enter and the arrows still work by themselves.
        let moves = [
            PhysicalKeyCode::Escape,
            PhysicalKeyCode::Enter,
            PhysicalKeyCode::ArrowUp,
            PhysicalKeyCode::ArrowDown,
        ];
        if is_plain && moves.contains(&key) {
            return false;
        }
        match Shortcut::from_physical_key(key, mods) {
            Ok(keys) => self.held = Some(keys),
            // A modifier, so far.
            Err(_) => return false,
        }
        true
    }

    /// Saves an entry in the user's shortcuts.
    fn add_shortcut(&mut self, table: &str, fields: [(&str, &str); 2]) {
        let Some(file) = &self.shortcuts_file else {
            return;
        };
        let saved = shortcuts::add(file, table, fields);
        self.notice = Some(match &saved {
            Ok(()) => "Saved".into(),
            Err(e) => format!("Not saved: {e}"),
        });
        self.load_shortcuts();
    }

    /// Has `command` answer from now on, or Claude without one.
    fn use_agent(&mut self, command: Option<&str>) {
        let Some(file) = &self.shortcuts_file else {
            return;
        };
        let saved = shortcuts::set_agent(file, command);
        self.load_shortcuts();
        self.notice = Some(match saved {
            Ok(()) => match command {
                Some("") => "AI is off. Set up Figaro turns it on again".into(),
                Some(_) => "Saved. Your agent answers from now on".into(),
                None => "Claude answers from now on".into(),
            },
            Err(e) => format!("Not saved: {e:#}"),
        });
        self.search();
    }

    /// Gets the shortcuts ready. Shows how to get started the first time the launcher runs, and
    /// whenever another app has one of its shortcuts.
    pub fn start(&mut self, is_new: bool, tx: &mut Tx) {
        self.load_shortcuts();
        let taken = self.sources.taken();
        if is_new || taken.is_some() {
            self.go(Mode::Setup, tx);
            self.open(false);
            self.notice = taken.or(self.notice.take());
        }
    }

    /// The look to draw.
    pub fn look(&self) -> &Look {
        self.trying.as_ref().unwrap_or(&self.sources.look)
    }

    /// The custom background to draw, if the look has one and it's ready.
    pub fn shader(&self) -> Option<Arc<str>> {
        match &self.asset {
            Some((source, Asset::Shader(shader)))
                if Source::of(self.look()).as_ref() == Some(source) =>
            {
                Some(shader.clone())
            }
            _ => None,
        }
    }

    /// Whether the window is open.
    pub fn is_shown(&self) -> bool {
        self.shown_at.is_some()
    }

    /// Reads the look, which the user or an agent may have changed. A mistake keeps the last one.
    pub fn load_look(&mut self) {
        let Some(folder) = &self.folder else { return };
        match look::load(&folder.join(look::FILE)) {
            Ok(look) if look != self.sources.look => {
                self.older_look = Some(std::mem::replace(&mut self.sources.look, look));
                self.sources.has_older_look = true;
            }
            Ok(_) => {}
            Err(e) => self.notice = Some(format!("Mistake in look.toml: {e:#}")),
        }
        // Its file may have changed too. The loaded one is worn until then.
        self.unusable = None;
        self.loading = None;
        self.load_asset(true);
    }

    /// Loads what the look's background needs, unless that's done and `again` isn't set.
    fn load_asset(&mut self, again: bool) {
        let wanted = Source::of(self.look());
        let is_there = self.asset.as_ref().map(|(source, _)| source) == wanted.as_ref();
        if self.loading.is_some() || self.unusable == wanted || (is_there && !again) {
            return;
        }
        let (Some(source), Some(app), Some(folder)) =
            (wanted, self.window.clone(), self.folder.clone())
        else {
            return;
        };
        self.loading = Some(source.clone());
        thread::spawn(move || {
            let result = source.load(&folder);
            app.update(move |s, _| {
                // Superseded by a reload.
                if s.loading.as_ref() != Some(&source) {
                    return;
                }
                s.loading = None;
                match result {
                    Ok(asset) => s.asset = Some((source, asset)),
                    Err(e) => {
                        s.notice = Some(format!("{e:#}"));
                        s.unusable = Some(source);
                    }
                }
                // Something else may have been picked meanwhile.
                s.load_asset(false);
            });
        });
    }

    /// Loads what the look needs before returning, for a picture of it.
    pub fn load_asset_now(&mut self, folder: &Path) -> Result<()> {
        if let Some(source) = Source::of(&self.sources.look) {
            let asset = source.load(folder)?;
            self.asset = Some((source, asset));
        }
        Ok(())
    }

    /// Puts `look` on and keeps it.
    fn wear(&mut self, look: Look) {
        self.trying = None;
        if let Some(folder) = &self.folder {
            let saved = look
                .write()
                .and_then(|text| Ok(std::fs::write(folder.join(look::FILE), text)?));
            if let Err(e) = saved {
                self.notice = Some(format!("Not saved: {e:#}"));
            }
        }
        self.sources.look = look;
        self.search();
    }

    /// Puts a whole new look on, to go back from with "Undo".
    fn change_look(&mut self, look: Look) {
        if look != self.sources.look {
            self.older_look = Some(self.sources.look.clone());
            self.sources.has_older_look = true;
        }
        self.wear(look);
    }

    /// Reads the saved looks and backgrounds.
    fn load_library(&mut self) {
        let Some(folder) = &self.folder else { return };
        match look::load_library(folder) {
            Ok(library) => self.sources.library = library,
            Err(e) => self.notice = Some(format!("Mistake in looks.toml: {e:#}")),
        }
    }

    /// Changes the saved looks with `change`.
    fn change_library(&mut self, change: impl FnOnce(&mut Vec<Look>)) {
        self.load_library();
        let Some(folder) = &self.folder else { return };
        // Writing over a file with a mistake in it would lose what it has.
        if self.notice.is_none() {
            change(&mut self.sources.library.looks);
            let saved = look::save_all(folder, &self.sources.library.looks);
            self.notice =
                Some(saved.map_or_else(|e| format!("Not saved: {e:#}"), |()| "Done".into()));
        }
        self.search();
    }

    /// Puts on the look that `work` makes, which takes a while. `busy` is shown until then.
    fn make_look(
        &mut self,
        busy: &'static str,
        work: impl FnOnce() -> Result<Look> + Send + 'static,
    ) {
        // A failure is news beside the list, not something in place of it.
        self.wait_for(
            busy,
            move || Ok(work()),
            |s, look| match look {
                Ok(look) => {
                    s.notice = Some(format!("Made “{}”", look.name));
                    s.load_library();
                    s.change_look(look);
                }
                Err(e) => s.notice = Some(format!("{e:#}")),
            },
        );
        self.notice = Some(busy.into());
    }

    /// Changes the picked setting by one step. Returns whether one was picked.
    fn step_setting(&mut self, step: isize) -> bool {
        let Some(Action::Show(Mode::Choose(setting))) = self.row().map(|r| &r.action) else {
            return false;
        };
        let look = setting.step(&self.sources.look, &self.sources.library, step);
        if let Some(look) = look {
            self.wear(look);
        }
        true
    }

    /// Does `work` on its own thread, then hands its result to `then`, unless something else was
    /// opened meanwhile. `busy` is shown until then.
    fn wait_for<T: Send + 'static>(
        &mut self,
        busy: &'static str,
        work: impl FnOnce() -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        self.job += 1;
        self.busy = Some(busy);
        self.problem = None;
        let (job, Some(app)) = (self.job, self.window.clone()) else {
            return;
        };
        thread::spawn(move || {
            let result = work();
            app.update(move |s, _| {
                if s.job != job {
                    return;
                }
                s.busy = None;
                match result {
                    Ok(result) => then(s, result),
                    Err(e) => s.problem = Some(format!("{e:#}")),
                }
                s.search();
            });
        });
    }

    /// Renames, moves or recycles a file, then shows how the folder looks now.
    fn change_file(&mut self, action: Action) {
        let Some(app) = self.window.clone() else {
            return;
        };
        thread::spawn(move || {
            crate::apps::init_com();
            let result = actions::change_file(&action);
            app.update(move |s, _| {
                if let Err(e) = result {
                    s.notice = Some(format!("{e:#}"));
                }
                if let Mode::Files(folder) = &s.mode {
                    s.sources.folder = files::list(folder).unwrap_or_default();
                    s.search();
                }
                if let Some(refresh) = &s.refresh {
                    let _ = refresh.send(());
                }
            });
        });
    }

    /// Tells GlazeWM `command`, about `window` if given.
    fn tell_glazewm(&mut self, command: String, window: Option<u64>) {
        tracing::debug!("GlazeWM: {command:?} for {window:x?}");
        match window.filter(|window| !self.has_focus(*window)) {
            // GlazeWM takes commands for the focused window, and notices a new one a bit later.
            Some(window) => {
                actions::focus(window);
                self.waiting = Some((window, command, Instant::now()));
            }
            None => match &self.glazewm {
                Some(glazewm) => glazewm.send_command(&command),
                None => tracing::warn!("no GlazeWM to tell {command:?}"),
            },
        }
    }

    /// Whether GlazeWM has this window focused.
    fn has_focus(&self, handle: u64) -> bool {
        let monitors = self.sources.snapshot.iter().flat_map(|s| &s.monitors);
        monitors
            .flat_map(|m| &m.workspaces)
            .flat_map(|w| &w.windows)
            .any(|w| w.handle == handle && w.has_focus)
    }

    /// Asks the user's agent, in the conversation that's open or a new one.
    fn ask(&mut self, question: &str, tx: &mut Tx) {
        let goes_on = self.mode == Mode::Chat
            && self
                .chat
                .as_ref()
                .is_some_and(|chat| chat.turns.last().is_none_or(|t| t.error.is_none()));
        if !goes_on {
            self.go(Mode::Chat, tx);
            let agent = self.sources.shortcuts.agent.as_ref();
            let command = agent.map(|a| a.command.clone());
            let (job, Some(app)) = (self.job, self.window.clone()) else {
                return;
            };
            let tell = move |news| {
                app.update(move |s: &mut Self, tx| {
                    if s.job == job {
                        s.hear(news, tx);
                    }
                });
            };
            match Chat::start(&files::home(), chat::STYLE, command.as_deref(), tell) {
                Ok(chat) => self.chat = Some(chat),
                Err(e) => return self.problem = Some(format!("{e:#}")),
            }
        }
        if let Some(chat) = &mut self.chat {
            chat.ask(question);
        }
        self.query.clear();
        self.search();
        self.reveal_end(tx);
    }

    /// Takes news from the agent.
    fn hear(&mut self, news: News, tx: &mut Tx) {
        let Some(chat) = &mut self.chat else { return };
        let was_busy = chat.is_busy();
        chat.hear(news);
        if self.mode == Mode::Chat && was_busy {
            self.search();
            self.reveal_end(tx);
        }
    }

    /// Lets the user sign in to Claude in their browser, then asks their question again.
    fn sign_in(&mut self) {
        let (job, Some(app)) = (self.job, self.window.clone()) else {
            return;
        };
        let tell = move |page| {
            app.update(move |s: &mut Self, tx| {
                // Leaving the conversation gave up on it.
                if s.job == job {
                    s.sign_in_news(page, tx);
                }
            });
        };
        match SignIn::start(tell) {
            Ok(sign_in) => self.sign_in = Some(sign_in),
            Err(e) => self.notice = Some(format!("{e:#}")),
        }
        self.picked = 0;
        self.search();
    }

    /// Takes the sign-in page's address, or `None` when signing in has ended.
    fn sign_in_news(&mut self, page: Option<String>, tx: &mut Tx) {
        if let Some(page) = page {
            if let Some(sign_in) = &mut self.sign_in {
                sign_in.page = Some(page);
            }
            return self.search();
        }
        let has_worked = self.sign_in.take().is_some_and(|mut s| s.has_worked());
        let last = self.chat.as_ref().and_then(|chat| chat.turns.last());
        if has_worked && let Some(question) = last.map(|t| t.question.clone()) {
            self.ask(&question, tx);
        } else {
            self.notice = Some("Signing in wasn't finished".into());
            self.search();
        }
        // The browser took the focus, which hid the launcher.
        if self.shown_at.is_none() {
            self.open(false);
        }
    }

    /// Scrolls to the end of the conversation.
    fn reveal_end(&self, tx: &mut Tx) {
        tx.scroll_into_view("chat-end");
    }

    /// What can be done in the conversation.
    fn chat_rows(&self) -> Vec<Row> {
        let query = self.query.text.trim();
        let last = self.chat.as_ref().and_then(|chat| chat.turns.last());
        let is_busy = last.is_some_and(|t| !t.is_done);
        let mut rows = Vec::new();
        if !query.is_empty() && !is_busy {
            let title = format!("Ask “{query}”");
            rows.push(plain(&title, "", glyph::CHAT, Action::Ask(query.into())));
        }
        let Some(turn) = last.filter(|t| t.is_done) else {
            return rows;
        };
        match &turn.error {
            Some(error) => {
                if let Some(sign_in) = &self.sign_in {
                    if let Some(page) = &sign_in.page {
                        let open = Action::Web(page.clone());
                        rows.push(plain("Open the page again", "", glyph::WEB, open));
                        let copy = Action::Copy(page.as_str().into());
                        rows.push(plain("Copy its link", "", glyph::COPY, copy));
                    }
                    return rows;
                }
                if self.chat.as_ref().is_some_and(|c| c.needs_sign_in(error)) {
                    let sub = "In your browser, then this is asked again";
                    let sign_in = plain("Sign in to Claude", sub, glyph::LOCK, Action::SignIn);
                    rows.push(sign_in);
                }
                let again = Action::Ask(turn.question.clone());
                rows.push(plain("Try again", "", glyph::CHAT, again));
            }
            None => {
                let answer = Action::Copy(turn.answer.trim().into());
                rows.push(plain("Copy answer", "", glyph::COPY, answer));
            }
        }
        let page = format!(
            "https://claude.ai/new?q={}",
            actions::encode(&turn.question)
        );
        if self.sources.shortcuts.agent.is_none() {
            let ask = Action::Web(page);
            rows.push(plain("Ask in your browser", "", glyph::WEB, ask));
        }
        rows
    }

    /// Takes an app's icon as straight RGBA.
    pub fn set_icon(&mut self, id: String, (width, height, rgba): (u32, u32, Vec<u8>)) {
        self.app_icons
            .insert(id, (picture(width, height, rgba), None));
    }

    /// Takes news from GlazeWM.
    pub fn apply(&mut self, event: glazewm::Event) {
        match event {
            glazewm::Event::Snapshot(snapshot) => {
                for window in snapshot
                    .monitors
                    .iter()
                    .flat_map(|m| &m.workspaces)
                    .flat_map(|w| &w.windows)
                {
                    if !self.window_icons.contains_key(&window.process_name) {
                        let icon = self.icons.get(window.handle as isize, &window.process_name);
                        let picture = (
                            picture(icon.width, icon.height, icon.rgba.clone()),
                            icon.letter,
                        );
                        self.window_icons
                            .insert(window.process_name.clone(), picture);
                    }
                }
                self.sources.snapshot = Some(snapshot);
                if let Some((window, command, since)) = self.waiting.take() {
                    tracing::debug!("waited {:?} for {window:#x}", since.elapsed());
                    if self.has_focus(window) {
                        self.tell_glazewm(command, None);
                    } else if since.elapsed() < FOLLOW {
                        self.waiting = Some((window, command, since));
                    }
                }
            }
            glazewm::Event::Exiting => self.sources.snapshot = None,
        }
        self.search();
    }

    /// Switches what's shown and clears the query.
    fn go(&mut self, mode: Mode, tx: &mut Tx) {
        self.job += 1;
        self.busy = None;
        self.under.clear();
        self.sources.folder.clear();
        self.sources.programs.clear();
        self.sources.packages.clear();
        self.sources.searched.clear();
        self.chat = None;
        self.sign_in = None;
        self.show(mode, tx);
    }

    /// Shows a menu, prompt or question over what's there, to come back to it.
    fn dig(&mut self, mode: Mode, tx: &mut Tx) {
        let query = match &mode {
            Mode::Prompt(Prompt::Rename(path)) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let mut query = TextEdit::new(&*name);
                // Typing replaces the name but not its extension.
                let stem = path.file_stem().map_or(0, |s| s.to_string_lossy().len());
                query.set_selection(0, stem);
                query
            }
            _ => TextEdit::new(""),
        };
        self.under.push(Place {
            mode: std::mem::take(&mut self.mode),
            query: std::mem::replace(&mut self.query, TextEdit::new("")),
            picked: self.picked,
        });
        self.show(mode, tx);
        self.query = query;
        self.query.focused = true;
        self.search();
        // Opens on what's in use, so nothing changes until something else is picked.
        if let Mode::Choose(_) = self.mode {
            let rows = self.sections.iter().flat_map(|s| &s.rows);
            let is_worn =
                |r: &Row| matches!(&r.action, Action::Wear(look) if **look == self.sources.look);
            self.picked = rows.into_iter().position(is_worn).unwrap_or(0);
            self.update_preview();
            self.reveal_picked(tx);
        }
    }

    /// Comes back from the last menu, prompt or question, or from all of them. Returns whether
    /// there was one.
    fn surface(&mut self, all: bool, tx: &mut Tx) -> bool {
        self.under.truncate(if all { 1 } else { usize::MAX });
        let Some(place) = self.under.pop() else {
            return false;
        };
        self.mode = place.mode;
        self.query = place.query;
        self.query.focused = true;
        self.picked = place.picked;
        self.search();
        self.reveal_picked(tx);
        true
    }

    /// Shows `mode` with an empty query.
    fn show(&mut self, mode: Mode, tx: &mut Tx) {
        self.problem = None;
        self.notice = None;
        if let Mode::Files(folder) = &mode {
            // shortcut: a slow network drive freezes the launcher while it lists, use a thread if that comes up.
            match files::list(folder) {
                Ok(entries) => self.sources.folder = entries,
                Err(e) => self.problem = Some(format!("Can't open this folder: {e}")),
            }
        }
        self.mode = mode;
        self.query.clear();
        self.query.focused = true;
        self.picked = 0;
        match self.mode {
            Mode::Customize => self.load_library(),
            Mode::Setup => {
                self.sources.has_claude = chat::is_installed();
                self.sources.has_codex = agent::is_on_path("codex");
                self.sources.has_autostart = actions::has_autostart();
            }
            Mode::Programs => self.sources.programs = processes::list(),
            Mode::Uninstall => self.wait_for("Listing apps…", winget::installed, |s, found| {
                s.sources.packages = found;
            }),
            _ => {}
        }
        self.search();
        self.reveal_picked(tx);
    }

    /// Goes back from a menu, up a folder, back to the search, or out.
    fn back(&mut self, tx: &mut Tx) {
        if self.is_emoji_only && self.mode == Mode::Emoji {
            return self.hide();
        }
        if self.surface(false, tx) {
            return;
        }
        match &self.mode {
            Mode::Root => self.hide(),
            // The profile is where browsing starts, so going up from it returns to the search.
            Mode::Files(folder) if *folder != files::home() && folder.parent().is_some() => {
                let parent = folder.parent().map(PathBuf::from).unwrap_or_default();
                self.go(Mode::Files(parent), tx);
            }
            _ => self.go(Mode::Root, tx),
        }
    }

    /// Reacts to typing.
    fn typed(&mut self, tx: &mut Tx) {
        // A typed drive path such as `D:\Games\` opens that folder.
        let text = &self.query.text;
        let is_drive = text.as_bytes().get(1) == Some(&b':') && text.ends_with(['\\', '/']);
        if is_drive && PathBuf::from(text).is_dir() {
            return self.go(Mode::Files(PathBuf::from(text)), tx);
        }
        self.notice = None;
        self.picked = 0;
        self.search();
        self.reveal_picked(tx);
    }

    /// Rebuilds the list for the current query.
    fn search(&mut self) {
        let is_same = |(query, _): &(String, Row)| *query == self.query.text;
        if self.mode == Mode::Emoji && self.last_emoji.as_ref().is_some_and(is_same) {
            return;
        }
        self.last_emoji = None;
        self.answer = (self.mode == Mode::Root)
            .then(|| calc::answer(&self.query.text, &jiff::Zoned::now(), self.rates.as_ref()))
            .flatten();
        self.sections = self
            .sources
            .sections(&self.mode, &self.query.text, self.answer.as_ref());
        if self.mode == Mode::Chat {
            self.sections = vec![section("", self.chat_rows())];
        }
        self.picked = self.picked.min(self.count().saturating_sub(1));
        self.update_preview();
    }

    /// Reads the preview for the picked file or copy, and tries on a picked look.
    fn update_preview(&mut self) {
        self.trying = match self.row().map(|r| &r.action) {
            Some(Action::Wear(look)) => Some((**look).clone()),
            _ => None,
        };
        self.load_asset(false);
        self.picture = None;
        let path = match self.row().map(|r| &r.action) {
            Some(Action::Browse(path) | Action::Open(path))
                if matches!(self.mode, Mode::Files(_)) =>
            {
                path.clone()
            }
            Some(Action::Paste(Content::Image(image))) => {
                let (width, height, rgba) = image.thumb.clone();
                self.picture = Some(picture(width, height, rgba));
                return self.preview = Preview::default();
            }
            Some(Action::Paste(Content::Text(text))) if self.mode.has_preview() => {
                let (count, lines) = (text.chars().count(), text.lines().count());
                let meta = format!("Characters: {count}\nLines: {lines}");
                return self.preview = Preview {
                    text: files::excerpt(text),
                    meta,
                };
            }
            _ => return self.preview = Preview::default(),
        };
        self.preview = files::preview(&path);
    }

    /// How many rows there are.
    fn count(&self) -> usize {
        self.sections.iter().map(|s| s.rows.len()).sum()
    }

    /// The picked row.
    fn row(&self) -> Option<&Row> {
        self.sections.iter().flat_map(|s| &s.rows).nth(self.picked)
    }

    /// Picks the row `step` away, wrapping around.
    fn step(&mut self, step: isize, tx: &mut Tx) {
        let count = self.count() as isize;
        if count > 0 {
            self.picked = (self.picked as isize + step).rem_euclid(count) as usize;
            self.update_preview();
            self.reveal_picked(tx);
        }
    }

    /// Picks the emoji below or above in the strip, stopping at the ends.
    fn step_line(&mut self, is_down: bool, tx: &mut Tx) {
        if is_down {
            let last = self.count().saturating_sub(1);
            self.picked = (self.picked + STRIP_COLS).min(last);
        } else if self.picked >= STRIP_COLS {
            self.picked -= STRIP_COLS;
        }
        self.reveal_picked(tx);
    }

    /// Whether emoji are laid out in the strip, and not a list such as a menu.
    fn is_grid(&self) -> bool {
        self.is_strip && self.mode == Mode::Emoji
    }

    /// Scrolls the picked row into view.
    fn reveal_picked(&self, tx: &mut Tx) {
        if self.count() > 0 {
            tx.scroll_into_view(format!("row-{}", self.picked));
        }
    }

    /// Handles keys before the search field does. Returns whether the key was used.
    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.is_grid() && !ev.mods.shift {
            match ev.key {
                Key::Left => self.step(-1, tx),
                Key::Right => self.step(1, tx),
                Key::Up => self.step_line(false, tx),
                Key::Down => self.step_line(true, tx),
                // The strip is too small for it.
                Key::Command(',') => {}
                _ => return self.list_key(ev, tx),
            }
            return true;
        }
        self.list_key(ev, tx)
    }

    /// Does what `key` says, for a list.
    fn list_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        match ev.key {
            Key::Down => self.step(1, tx),
            Key::Up => self.step(-1, tx),
            Key::Escape => self.back(tx),
            Key::Backspace if self.query.text.is_empty() && self.mode != Mode::Root => {
                self.back(tx)
            }
            Key::Command('k') => {
                if !matches!(
                    self.mode,
                    Mode::Menu(_) | Mode::Prompt(_) | Mode::Confirm(..)
                ) && let Some(row) = self.row()
                {
                    let menu = self.sources.menu(row, &self.mode);
                    self.dig(Mode::Menu(menu), tx);
                }
            }
            Key::Left if self.query.text.is_empty() => return self.step_setting(-1),
            Key::Right if self.query.text.is_empty() => return self.step_setting(1),
            Key::Command(',') => self.go(Mode::Customize, tx),
            Key::Enter => {
                let action = self.row().and_then(|r| {
                    if ev.mods.cmd {
                        r.other.clone()
                    } else {
                        Some(r.action.clone())
                    }
                });
                if let Some(action) = action {
                    self.run(action, tx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Carries out a row's action.
    fn run(&mut self, action: Action, tx: &mut Tx) {
        if self.mode == Mode::Emoji
            && let Action::Paste(Content::Text(text)) = &action
        {
            return self.pick_emoji(text, tx);
        }
        self.remember(&action);
        self.learn();
        match action {
            Action::Browse(folder) => return self.go(Mode::Files(folder), tx),
            Action::Show(
                mode @ (Mode::Prompt(_)
                | Mode::Confirm(..)
                | Mode::MoveFile(_)
                | Mode::MoveWindow(_)
                | Mode::Choose(_)
                | Mode::Keys(_)),
            ) => return self.dig(mode, tx),
            Action::Show(mode) => return self.go(mode, tx),
            Action::Type(text) => {
                self.go(Mode::Root, tx);
                return self.fill(&text);
            }
            Action::Cancel => {
                self.surface(true, tx);
                return;
            }
            Action::Pin(content, is_pinned) => {
                clipboard::pin(&mut self.sources.clips, &content, is_pinned);
                self.surface(true, tx);
                return self.clips_changed();
            }
            Action::Forget(content) => {
                self.sources.clips.retain(|clip| clip.content != content);
                self.surface(true, tx);
                return self.clips_changed();
            }
            Action::ForgetAll => {
                self.sources.clips.retain(|clip| clip.is_pinned);
                self.surface(true, tx);
                return self.clips_changed();
            }
            Action::SaveAlias(name, key) => {
                self.surface(true, tx);
                self.add_shortcut("alias", [("key", &key), ("name", &name)]);
                return self.search();
            }
            Action::SaveSnippet(name, text) => {
                self.surface(true, tx);
                return self.add_shortcut("snippet", [("name", &name), ("text", &text)]);
            }
            Action::Wear(look) => {
                self.surface(true, tx);
                return self.change_look(*look);
            }
            Action::SaveLook(name) => {
                self.surface(true, tx);
                self.sources.look.name = name;
                let look = self.sources.look.clone();
                self.wear(look.clone());
                return self.change_library(|looks| {
                    looks.retain(|l| l.name != look.name);
                    looks.insert(0, look);
                });
            }
            Action::ForgetLook(name) => {
                self.surface(true, tx);
                return self.change_library(|looks| looks.retain(|l| l.name != name));
            }
            Action::Design(request) => {
                self.surface(true, tx);
                let Some(folder) = &self.folder else { return };
                let folder = folder.join(look::BACKGROUNDS);
                let look = self.sources.look.clone();
                let agent = self.sources.shortcuts.agent.as_ref();
                let command = agent.map(|a| a.command.clone());
                return self.make_look(
                    "Designing it. This can take a minute or two…",
                    move || agent::design(&request, &look, command.as_deref(), &folder),
                );
            }
            Action::MatchWallpaper => {
                return self.make_look("Looking at your wallpaper…", picture::match_wallpaper);
            }
            Action::Surprise => return self.change_look(Look::random()),
            Action::UndoLook => {
                if let Some(look) = self.older_look.take() {
                    self.change_look(look);
                }
                return;
            }
            Action::Unlearn(id) => {
                self.surface(true, tx);
                self.sources.habits.forget(&id);
                self.sources.emoji_habits.forget(&id);
                self.save_habits();
                return self.search();
            }
            Action::UseAgent(command) => {
                self.surface(true, tx);
                return self.use_agent(command.as_deref());
            }
            Action::UseKeys(hotkey, keys) => return self.use_keys(hotkey, keys, tx),
            Action::Autostart(is_on) => {
                let work = move || Ok(actions::set_autostart(is_on));
                self.wait_for("One moment…", work, |s, result| {
                    s.sources.has_autostart = actions::has_autostart();
                    s.notice = result.err().map(|e| format!("{e:#}"));
                });
                return;
            }
            Action::TeachAgents => {
                self.notice = Some(match agent::install_skill(&files::home()) {
                    Ok(names) => format!("Done for {}", names.join(", ")),
                    Err(e) => format!("{e:#}"),
                });
                return;
            }
            Action::Rename(..) | Action::Move(..) | Action::Recycle(_) => {
                self.surface(true, tx);
                return self.change_file(action);
            }
            Action::Stop(name, ids) => {
                processes::stop(&name, &ids);
                self.sources.programs.retain(|p| p.name != name);
                self.surface(true, tx);
                return;
            }
            Action::FindPackages(query) => {
                self.sources.packages.clear();
                self.sources.searched = query.clone();
                let search = move || winget::search(&query);
                self.wait_for("Searching…", search, |s, found| {
                    s.sources.packages = found
                });
                return self.search();
            }
            Action::FindInstalled(name) => {
                self.go(Mode::Uninstall, tx);
                return self.fill(&name);
            }
            Action::Ask(question) => return self.ask(&question, tx),
            // Stays until the browser takes over.
            Action::SignIn => return self.sign_in(),
            // Before hiding: only the window in front may pass the focus on.
            Action::Focus(handle) => actions::focus(handle),
            Action::Launch(id) => actions::launch(&id),
            Action::Open(path) => actions::open(&path.to_string_lossy()),
            Action::Reveal(path) => actions::reveal(&path),
            Action::Web(url) => actions::open(&url),
            Action::Copy(Content::Text(text)) => tx.copy(&*text),
            Action::Copy(Content::Image(image)) => clipboard::copy_image(image),
            Action::Paste(content) => {
                if let Content::Text(text) = &content {
                    tx.copy(&**text);
                }
                clipboard::paste(self.behind, content);
            }
            // Windows' own snipping overlay. It freezes the screen well after the launcher hides.
            Action::Screenshot => actions::open("ms-screenclip:"),
            Action::PickColor => self.pick_color(),
            Action::Close(window) => actions::close(window),
            Action::Terminal(command, folder) => actions::terminal(&command, &folder),
            Action::Wm(command, window) => self.tell_glazewm(command, window),
            Action::Power(args) => actions::power(args),
            Action::EmptyBin => actions::empty_bin(),
            Action::Lock => actions::lock(),
            Action::Sleep => actions::sleep(),
            Action::Quit => tx.quit(),
        }
        self.hide();
    }

    /// Pastes an emoji and stays open for more.
    fn pick_emoji(&mut self, emoji: &str, tx: &mut Tx) {
        let pick = self.row().map(|row| (self.query.text.clone(), row.clone()));
        // Many of one in a row are one habit.
        if self.last_emoji != pick {
            self.learn();
            self.last_emoji = pick;
        }
        // Going back leads to where they're pasted.
        self.is_emoji_only = true;
        self.to_paste.push_str(emoji);
        if !self.is_pasting {
            self.paste_emoji(tx);
        }
    }

    /// Pastes the emoji waiting for it, and then those picked meanwhile.
    fn paste_emoji(&mut self, tx: &mut Tx) {
        let Some(app) = self.window.clone() else {
            return;
        };
        let text = std::mem::take(&mut self.to_paste);
        self.is_pasting = true;
        tx.copy(&*text);
        let done = move |meanwhile: clipboard::Meanwhile| {
            app.update(move |s, tx| s.pasted_emoji(meanwhile, tx));
        };
        let content = Content::from(text.as_str());
        clipboard::paste_and_return(self.behind, self.native.get(), content, done);
    }

    /// Goes on once emoji were pasted and the focus is back. Each Enter was a pick too.
    fn pasted_emoji(&mut self, meanwhile: clipboard::Meanwhile, tx: &mut Tx) {
        self.is_pasting = false;
        if let Some(Action::Paste(Content::Text(emoji))) = self.row().map(|row| &row.action) {
            let again = emoji.repeat(meanwhile.enters);
            self.to_paste.push_str(&again);
        }
        let is_in_front = clipboard::front() == self.native.get();
        if self.is_shown() && is_in_front && !meanwhile.is_closed {
            if !self.to_paste.is_empty() {
                self.paste_emoji(tx);
            }
            return;
        }
        if self.is_shown() {
            self.hide();
        }
        if is_in_front {
            actions::focus(self.behind);
        }
        let rest = std::mem::take(&mut self.to_paste);
        if !rest.is_empty() {
            tx.copy(&*rest);
            clipboard::paste(self.behind, rest.as_str().into());
        }
    }

    /// Types `text` into the search field.
    fn fill(&mut self, text: &str) {
        self.query = TextEdit::new(text);
        self.query.set_caret(text.len());
        self.query.focused = true;
        self.search();
    }

    /// Lets the user pick a colour once the launcher is out of the way, then shows it.
    fn pick_color(&self) {
        let Some(app) = self.window.clone() else {
            return;
        };
        thread::spawn(move || {
            thread::sleep(VANISH);
            match color::pick() {
                Ok(Some(color)) => app.update(move |s, tx| {
                    s.go(Mode::Color(color), tx);
                    s.open(false);
                }),
                Ok(None) => {}
                Err(e) => tracing::warn!("couldn't pick a colour: {e:#}"),
            }
        });
    }

    /// Learns that the picked row was wanted for what's typed.
    fn learn(&mut self) {
        let query = self.query.text.trim().to_lowercase();
        let now = jiff::Timestamp::now().as_second();
        if self.mode == Mode::Emoji {
            if let Some(id) = self.row().and_then(Row::id) {
                let habits = &mut self.sources.emoji_habits;
                habits.learn("", &id, now);
                if !query.is_empty() {
                    habits.learn(&query, &id, now);
                }
                self.save_habits();
            }
            return;
        }
        // A command to run or a sum says nothing about what else to find.
        if self.mode != Mode::Root
            || query.is_empty()
            || query.starts_with('>')
            || self.answer.is_some()
        {
            return;
        }
        if let Some(id) = self.row().and_then(Row::id) {
            self.sources.habits.learn(&query, &id, now);
            self.save_habits();
        }
    }

    /// Writes what was learned, if it's kept.
    fn save_habits(&self) {
        let Some(folder) = &self.folder else { return };
        for (habits, file) in [
            (&self.sources.habits, habits::FILE),
            (&self.sources.emoji_habits, habits::EMOJI_FILE),
        ] {
            if let Err(e) = habits.save(&folder.join(file)) {
                tracing::warn!("couldn't save {file}: {e:#}");
            }
        }
    }

    /// Moves the app behind `action` to the front of the recent ones.
    fn remember(&mut self, action: &Action) {
        let Some(Row {
            icon: Icon::App(id),
            ..
        }) = self.row()
        else {
            return;
        };
        if !matches!(action, Action::Launch(_) | Action::Focus(_)) {
            return;
        }
        let id = id.clone();
        self.sources.recent.retain(|r| *r != id);
        self.sources.recent.insert(0, id);
        self.sources.recent.truncate(MAX_RECENT);
        if let Some(file) = &self.recent_file
            && let Err(e) = std::fs::write(file, self.sources.recent.join("\n"))
        {
            tracing::warn!("couldn't save recent apps to {}: {e}", file.display());
        }
    }
}

/// Whether the middle of the search field would be on a monitor with the window at `at`.
fn is_reachable((x, y): (i32, i32)) -> bool {
    actions::is_on_screen(
        x + (SIZE.0 / 2.0) as i32,
        y + (SHADOW + SEARCH_H / 2.0) as i32,
    )
}

/// Reads a position saved as `x y`.
pub fn parse_position(text: &str) -> Option<(i32, i32)> {
    let (x, y) = text.trim().split_once(' ')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// Pixels to draw from straight RGBA.
fn picture(width: u32, height: u32, rgba: Vec<u8>) -> Pixels {
    let pixels = Pixels::new();
    pixels.set(width, height, rgba);
    pixels
}

/// The app's window spec.
pub fn app_spec() -> AppSpec<Figaro> {
    AppSpec {
        #[cfg(debug_assertions)]
        scenes: &[
            ("home", |s| scene(s, Mode::Root, "")),
            ("search", |s| scene(s, Mode::Root, "cl")),
            ("date", |s| scene(s, Mode::Root, "10 days ago")),
            ("files", |s| {
                scene(s, Mode::Files(files::home().join(r"Documents\glimmer")), "")
            }),
            ("windows", |s| scene(s, Mode::Windows, "")),
            ("emoji", |s| {
                for emoji in ["👍", "😂", "🔥"] {
                    let id = format!("emoji:{emoji}");
                    s.sources.emoji_habits.learn("", &id, 0);
                }
                scene(s, Mode::Emoji, "")
            }),
            ("emoji-search", |s| scene(s, Mode::Emoji, "happy")),
            // With `--size 444x207`.
            ("strip", |s| {
                scene(s, Mode::Emoji, "happy");
                s.is_strip = true;
            }),
            ("strip-menu", |s| {
                scene(s, Mode::Emoji, "happy");
                let menu = s.sources.menu(&s.sections[0].rows[0].clone(), &s.mode);
                (s.mode, s.is_strip) = (Mode::Menu(menu), true);
                s.fill("");
            }),
            ("color", |s| scene(s, Mode::Color(0xff8800), "")),
            ("programs", |s| {
                scene(s, Mode::Programs, "");
                s.sources.programs = processes::list();
                s.search();
            }),
            ("workspaces", |s| scene(s, Mode::MoveWindow(None), "")),
            ("money", |s| scene(s, Mode::Root, "100 usd in myr")),
            ("menu", |s| {
                scene(s, Mode::Root, "zen");
                let menu = s.sources.menu(&s.sections[0].rows[0].clone(), &s.mode);
                s.mode = Mode::Menu(menu);
                s.fill("");
            }),
            ("customize", |s| scene(s, Mode::Customize, "")),
            ("setup", |s| {
                s.sources.has_claude = chat::is_installed();
                s.sources.has_codex = agent::is_on_path("codex");
                s.sources.has_autostart = actions::has_autostart();
                scene(s, Mode::Setup, "");
            }),
            ("keys", |s| scene(s, Mode::Keys(Hotkey::Open), "")),
            ("clipboard", |s| {
                for text in [
                    "Meeting moved to 3 pm",
                    "https://example.com/docs",
                    "fn main() {\n    println!(\"hi\");\n}",
                ] {
                    s.add_clip(text.into());
                }
                scene(s, Mode::Clipboard, "");
            }),
        ],
        ..AppSpec::new("Figaro", SIZE, Figaro::default, view)
    }
}

/// Fills the launcher with this PC's real apps, files and windows, to render it headless:
/// `cargo run -- --snap out.png --scene files`.
#[cfg(debug_assertions)]
fn scene(s: &mut Figaro, mode: Mode, query: &str) {
    crate::apps::init_com();
    let (send, events) = std::sync::mpsc::channel();
    let bridge = glazewm::start(glazewm::URL.into(), move |event| drop(send.send(event)));
    if let Ok(event) = events.recv_timeout(Duration::from_secs(2)) {
        s.apply(event);
    }
    drop(bridge);
    s.set_apps(crate::apps::list().unwrap_or_default());
    s.set_files(files::index());
    s.shortcuts_file = Some(crate::shortcuts_file());
    s.load_shortcuts();
    s.sources.workspaces = crate::workspaces();
    // A picture doesn't take the keys.
    s.sources.hotkeys = Hotkey::ALL.map(|hotkey| {
        let [keys, _] = hotkey.defaults();
        Some((keys, None))
    });
    s.rates = crate::world::saved_rates(&crate::rates_file()).0;
    if let Mode::Files(folder) = &mode {
        s.sources.folder = files::list(folder).unwrap_or_default();
    }
    s.mode = mode;
    s.query = TextEdit::new(query);
    s.query.focused = true;
    s.search();
    let ids: Vec<_> = s
        .sections
        .iter()
        .flat_map(|x| &x.rows)
        .filter_map(|r| match &r.icon {
            Icon::App(id) => Some(id.clone()),
            _ => None,
        })
        .collect();
    for id in ids {
        if let Ok(icon) = crate::apps::icon(&id) {
            s.set_icon(id, icon);
        }
    }
}

/// The whole window: the panel with room for its shadow.
fn view(s: &Figaro, cx: &mut Cx<Figaro>) -> El {
    let picture = match &s.asset {
        Some((source, Asset::Picture(picture)))
            if Source::of(s.look()).as_ref() == Some(source) =>
        {
            Some(picture)
        }
        _ => None,
    };
    let st = &Style::new(
        s.look(),
        s.accent,
        picture.map_or(&[], |p| &p.extremes),
        cx.env().scale,
        cx.system_reduced_transparency(),
    );
    let content = col()
        .w_full()
        // Everything lands at once, and only the marker moves. Rune otherwise fades every change.
        .instant_changes()
        // Everything that isn't a row, button or the search text moves the window.
        .window_drag()
        .child(search_bar(s, st))
        .child(st.separator());
    let content = if s.is_strip {
        let is_grid = s.is_grid() && s.count() > 0;
        let body = if is_grid { grid(s, st) } else { list(s, st) };
        content.child(row().h(STRIP_LIST_H).w_full().child(body))
    } else {
        let mut body = row().h(LIST_H).w_full().child(list(s, st));
        if s.mode.has_preview() && s.row().is_some() {
            body = body.child(preview(s, st));
        }
        content
            .child(body)
            .child(st.separator())
            .child(footer(s, st))
    };
    col()
        .w_full()
        .h_full()
        .padding(SHADOW)
        .child(st.panel(content, picture))
}

/// Every emoji found, in rows.
fn grid(s: &Figaro, st: &Style) -> El {
    let mut grid = col()
        .key("grid")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .padding(STRIP_PAD)
        .scroll(ScrollSpec::default());
    let all: Vec<_> = s
        .sections
        .iter()
        .flat_map(|x| &x.rows)
        .enumerate()
        .collect();
    for cells in all.chunks(STRIP_COLS) {
        let cells = cells.iter().map(|(index, item)| {
            let mut cell = pickable(item, *index, st)
                .size(STRIP_CELL, STRIP_CELL)
                .center();
            if *index == s.picked {
                cell = cell.child(st.sliding_marker());
            }
            match &item.icon {
                Icon::Emoji(emoji) => cell.child(st.label(*emoji, 22.0, 400.0, st.ink)),
                _ => cell,
            }
        });
        grid = grid.child(row().children(cells));
    }
    grid
}

/// The search field, after the current folder or list's name.
fn search_bar(s: &Figaro, st: &Style) -> El {
    let (name, hint) = (s.mode.name(), s.mode.hint());
    let (font, line, glass) = if s.is_strip {
        (15.0, 22.0, 14.0)
    } else {
        (18.0, 26.0, 16.0)
    };
    let field = text_input(&s.query, st.font(font, 400.0).lh(line))
        .key("query")
        .label("Search")
        .single_line()
        .grow(1.0)
        // Long text scrolls inside the field instead of widening it.
        .min_w(0.0)
        .color(st.ink)
        .placeholder(hint, st.dim)
        .on_edit(|s: &mut Figaro| &mut s.query)
        .on_physical_input(Figaro::physical_key)
        .on_input_key(Figaro::key)
        .on_input_change(Figaro::typed);
    let mut bar = row()
        .h(if s.is_strip { STRIP_SEARCH_H } else { SEARCH_H })
        .w_full()
        .px(if s.is_strip { 14.0 } else { 16.0 })
        .gap(10.0)
        .items_center()
        .child(icon_text(glyph::SEARCH, glass, st.dim));
    if let Some(name) = name.filter(|_| !s.is_grid()) {
        bar = bar.child(
            row()
                .key("crumb")
                .role("button")
                .label("Back")
                .px(9.0)
                .py(5.0)
                .radius(st.radius)
                .fill(st.tint(0.12))
                .on_press_tx(|s: &mut Figaro, tx| s.back(tx))
                .child(st.label(name, 12.0, 600.0, st.ink)),
        );
    }
    bar = bar.child(field);
    // There's no other place in the strip for the picked emoji's name, or news.
    let title = || s.row().map(|row| &row.title);
    if s.is_grid()
        && let Some(text) = s.notice.as_ref().or_else(title)
    {
        bar = bar.child(st.label(text, 12.0, 400.0, st.dim).truncate().max_w(150.0));
    }
    bar
}

/// The answer, if any, and every section.
fn list(s: &Figaro, st: &Style) -> El {
    let mut list = col()
        .key("list")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .px(8.0)
        .py(6.0)
        .scroll(ScrollSpec::default());
    if let Some(answer) = &s.answer {
        list = list.child(
            col()
                .key("answer")
                .h(112.0)
                .px(12.0)
                .pt(12.0)
                .gap(4.0)
                .child(
                    st.label(s.query.text.trim(), 13.0, 400.0, st.dim)
                        .truncate(),
                )
                .child(st.label(&answer.main, 34.0, 600.0, st.ink).truncate())
                .child(st.label(&answer.note, 13.0, 400.0, st.soft)),
        );
    }
    if let Some(chat) = &s.chat {
        list = list.child(conversation(
            &chat.turns,
            s.sign_in.is_some(),
            |error| chat.needs_sign_in(error),
            st,
        ));
    }
    let mut index = 0;
    for section in &s.sections {
        if !section.title.is_empty() {
            list = list.child(
                row()
                    .key(format!("head-{index}"))
                    .h(HEAD_H)
                    .px(10.0)
                    .items_center()
                    .child(st.label(&section.title, 12.0, 400.0, st.dim).truncate()),
            );
        }
        for item in &section.rows {
            list = list.child(line(s, item, index, st));
            index += 1;
        }
    }
    if index == 0 && !s.chat.as_ref().is_some_and(Chat::is_busy) {
        let text = match (&s.problem, &s.mode) {
            (Some(problem), _) => problem.as_str(),
            _ if s.busy.is_some() => s.busy.unwrap_or_default(),
            (_, Mode::Clipboard) if s.sources.clips.is_empty() => "Nothing copied yet",
            (_, Mode::Snippets) if s.sources.shortcuts.snippets.is_empty() => {
                "No snippets yet. Save one from the clipboard history with Ctrl K"
            }
            (_, Mode::Install) if s.query.text.is_empty() => "Type an app's name, then Enter",
            (_, Mode::Chat) => "Type a question, then Enter",
            (_, Mode::Prompt(_)) => "Type it above, then Enter",
            (_, Mode::Windows | Mode::Workspaces | Mode::MoveWindow(_))
                if s.sources.snapshot.is_none() =>
            {
                "GlazeWM isn't running"
            }
            _ => "Nothing matches",
        };
        list = list.child(
            row()
                .key("empty")
                .px(10.0)
                .py(16.0)
                .child(st.label(text, 13.0, 400.0, st.soft).w_full().wrap()),
        );
    }
    list
}

/// Questions to the agent and the answers so far. `needs_sign_in` is whether an error can be
/// solved by signing in to Claude.
fn conversation(
    turns: &[Turn],
    is_signing_in: bool,
    needs_sign_in: impl Fn(&str) -> bool,
    st: &Style,
) -> El {
    let mut all = col().key("chat").w_full().px(12.0).py(8.0).gap(10.0);
    for turn in turns {
        all = all.child(
            st.label(&turn.question, 13.0, 600.0, st.dim)
                .w_full()
                .wrap(),
        );
        if !turn.answer.is_empty() {
            all = all.child(
                st.label(turn.answer.trim(), 14.0, 400.0, st.ink)
                    .w_full()
                    .wrap(),
            );
        }
        if is_signing_in && turn.error.is_some() {
            let text = "Waiting for you to sign in, in your browser…";
            all = all.child(st.label(text, 13.0, 400.0, st.dim));
        } else if turn.error.as_deref().is_some_and(&needs_sign_in) {
            let text = "You're signed out of Claude. Press Enter to sign in.";
            all = all.child(st.label(text, 13.0, 400.0, st.ink));
        } else if let Some(error) = &turn.error {
            all = all.child(st.label(error, 13.0, 400.0, st.alarm).w_full().wrap());
        } else if !turn.is_done && turn.answer.is_empty() {
            all = all.child(st.label("Thinking…", 13.0, 400.0, st.dim));
        }
    }
    all.child(el().key("chat-end").h(1.0).w_full())
}

/// The empty place of a row, which carries out its action when clicked.
fn pickable(item: &Row, index: usize, st: &Style) -> El {
    row()
        .key(format!("row-{index}"))
        .role("button")
        .label(item.title.clone())
        .radius(st.radius)
        .hover_fill(st.tint(0.06))
        .on_press_tx(move |s: &mut Figaro, tx| {
            s.picked = index;
            if let Some(action) = s.row().map(|r| r.action.clone()) {
                s.run(action, tx);
            }
        })
}

/// One row.
fn line(s: &Figaro, item: &Row, index: usize, st: &Style) -> El {
    let picked_ink = st.picked_ink.filter(|_| index == s.picked);
    let mut line = pickable(item, index, st)
        .h(st.row_h)
        .w_full()
        .px(10.0)
        .gap(10.0)
        .items_center();
    if index == s.picked {
        line = line.child(st.sliding_marker());
    }
    let icon = row_icon(s, &item.icon, index, st, picked_ink.unwrap_or(st.icon));
    let ink = |usual| picked_ink.unwrap_or(usual);
    let mut line = line
        .child(icon)
        .child(st.label(&item.title, 13.0, 600.0, ink(st.ink)).truncate());
    if !item.sub.is_empty() {
        let sub = st.label(&item.sub, 12.0, 400.0, ink(st.dim));
        line = line.child(sub.truncate().min_w(0.0));
    }
    line = line.child(spacer());
    if !item.tag.is_empty() {
        line = line.child(st.label(&item.tag, 12.0, 400.0, ink(st.soft)));
    }
    line
}

/// The picture beside a row.
fn row_icon(s: &Figaro, icon: &Icon, index: usize, st: &Style, ink: Color) -> El {
    const SIDE: f32 = 22.0;
    let picture = match icon {
        Icon::Glyph(g) => {
            return el()
                .size(SIDE, SIDE)
                .center()
                .child(icon_text(*g, 16.0, ink));
        }
        Icon::Emoji(text) => {
            return el()
                .size(SIDE, SIDE)
                .center()
                .child(st.label(*text, 17.0, 400.0, st.ink));
        }
        Icon::Swatches(colors) => {
            let last = colors.len().saturating_sub(1).max(1) as f32;
            let stops = colors.iter().enumerate();
            let stops: Vec<_> = stops.map(|(i, c)| (i as f32 / last, rgb(c.0))).collect();
            return el()
                .size(SIDE, SIDE)
                .radius(5.0)
                .border(1.0, st.tint(0.2))
                .linear_gradient(std::f32::consts::FRAC_PI_4, stops);
        }
        Icon::Swatch(color) => {
            return el()
                .size(SIDE, SIDE)
                .radius(5.0)
                .border(1.0, st.tint(0.2))
                .fill(rgb(*color));
        }
        Icon::App(id) => s.app_icons.get(id),
        Icon::Process(name) => s.window_icons.get(name),
    };
    match picture {
        Some((pixels, letter)) => icons::tile(format!("icon-{index}"), pixels, *letter, SIDE),
        // Only programs with a window have one.
        None if matches!(icon, Icon::Process(_)) => el()
            .size(SIDE, SIDE)
            .center()
            .child(icon_text(glyph::APPS, 16.0, ink)),
        // Icons load in the background; keep their place.
        None => el().size(SIDE, SIDE).radius(5.0).fill(st.tint(0.08)),
    }
}

/// The picked file or copy's contents and details.
fn preview(s: &Figaro, st: &Style) -> El {
    let content = match &s.picture {
        Some(pixels) => el().w_full().h_full().pixels_fit(pixels, SurfaceFit::Fit),
        None => mono_text(&s.preview.text, st),
    };
    let title = s.row().map(|r| r.title.as_str()).unwrap_or_default();
    row()
        .h_full()
        .child(el().w(1.0).h_full().fill(st.tint(0.07)))
        .child(
            col()
                .key("preview")
                .w(289.0)
                .h_full()
                .padding(16.0)
                .gap(12.0)
                .child(st.label(title, 14.0, 600.0, st.ink).truncate())
                .child(
                    col()
                        .grow(1.0)
                        .min_h(0.0)
                        .w_full()
                        .padding(12.0)
                        .clip_rounded(st.radius)
                        .fill(st.well())
                        .child(content),
                )
                .child(st.label(&s.preview.meta, 12.0, 400.0, st.dim)),
        )
}

/// File contents, wrapped to the pane.
fn mono_text(text: &str, st: &Style) -> El {
    st.mono(text).w_full().wrap()
}

/// The workspaces, and what the keys do.
fn footer(s: &Figaro, st: &Style) -> El {
    let mut bar = row().h(FOOTER_H).w_full().px(10.0).gap(6.0).items_center();
    let target = s.row().and_then(|r| match r.action {
        Action::Focus(handle) => Some(handle),
        _ => None,
    });
    let workspaces = || {
        s.sources
            .snapshot
            .iter()
            .flat_map(|s| &s.monitors)
            .flat_map(|m| &m.workspaces)
    };
    // The glass box marks where the picked window is, or where you are.
    let marked = workspaces()
        .find(|w| target.is_some_and(|t| w.windows.iter().any(|x| x.handle == t)))
        .or_else(|| workspaces().find(|w| w.has_focus));
    let mut strip = row()
        .key("workspaces")
        .gap(6.0)
        .grow(1.0)
        .min_w(0.0)
        .clip_rounded(0.0);
    for workspace in workspaces().filter(|w| !w.windows.is_empty() || w.has_focus) {
        let is_marked = marked.is_some_and(|m| m.name == workspace.name);
        let mut cell = row()
            .key(format!("workspace-{}", workspace.name))
            .h(28.0)
            .px(7.0)
            .gap(6.0)
            .items_center();
        if is_marked {
            cell = cell.child(st.marker("workspace-marker"));
        }
        cell = cell.child(st.label(
            workspace.label(),
            12.0,
            600.0,
            if is_marked {
                st.picked_ink.unwrap_or(st.ink)
            } else {
                st.dim
            },
        ));
        let mut seen: Vec<&str> = Vec::new();
        for window in &workspace.windows {
            if seen.len() < 4
                && !seen.contains(&window.process_name.as_str())
                && let Some((pixels, letter)) = s.window_icons.get(&window.process_name)
            {
                seen.push(&window.process_name);
                cell = cell.child(icons::tile(
                    format!("tile-{}-{}", workspace.name, window.process_name),
                    pixels,
                    *letter,
                    13.0,
                ));
            }
        }
        strip = strip.child(cell);
    }
    bar = bar.child(match &s.notice {
        Some(notice) => st
            .label(notice, 12.0, 400.0, st.ink)
            .key("notice")
            .truncate()
            .grow(1.0)
            .min_w(0.0),
        None => strip,
    });
    if let Some(item) = s.row() {
        // In a search, the arrow keys move through its text.
        if s.query.text.is_empty() && matches!(item.action, Action::Show(Mode::Choose(_))) {
            bar = bar
                .child(st.label("Change", 12.0, 400.0, st.dim))
                .child(st.keycap("← →"))
                .child(el().w(4.0));
        }
        bar = bar
            .child(st.label(item.action.label(), 12.0, 400.0, st.soft))
            .child(st.keycap("Enter"));
        if let Some(other) = &item.other {
            let name = if matches!(other, Action::Launch(_)) {
                "New window"
            } else {
                other.label()
            };
            bar = bar
                .child(el().w(4.0))
                .child(st.label(name, 12.0, 400.0, st.dim))
                .child(st.keycap("Ctrl Enter"));
        }
        if !matches!(s.mode, Mode::Menu(_) | Mode::Prompt(_) | Mode::Confirm(..)) {
            bar = bar
                .child(el().w(4.0))
                .child(st.label("More", 12.0, 400.0, st.dim))
                .child(st.keycap("Ctrl K"));
        }
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    /// A headless launcher over the sample sources.
    fn launcher() -> Runtime<Figaro> {
        let mut state = Figaro {
            sources: crate::rows::tests::sources(),
            ..Default::default()
        };
        state.search();
        let mut rt = Runtime::new(
            state,
            view,
            SIZE,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        rt
    }

    /// Presses a key, with Ctrl if `ctrl`.
    fn press(rt: &mut Runtime<Figaro>, key: Key, ctrl: bool) {
        rt.key(KeyEvent {
            key,
            mods: Mods {
                cmd: ctrl,
                ctrl,
                ..Default::default()
            },
        });
        rt.frame(0.1);
    }

    /// Types text into the search field.
    fn type_text(rt: &mut Runtime<Figaro>, text: &str) {
        for c in text.chars() {
            press(rt, Key::Text(c.to_string()), false);
        }
    }

    #[test]
    fn typing_searches_and_arrows_wrap() {
        let mut rt = launcher();
        assert_eq!(rt.state.row().unwrap().title, "Zen");
        type_text(&mut rt, "cl");
        assert_eq!(rt.state.row().unwrap().title, "Claude");
        press(&mut rt, Key::Down, false);
        assert_eq!(rt.state.row().unwrap().title, "Clipchamp");
        press(&mut rt, Key::Up, false);
        press(&mut rt, Key::Up, false);
        assert_eq!(rt.state.row().unwrap().title, "Search the web");
    }

    #[test]
    fn memory_is_only_given_back_while_it_stays_hidden() {
        let mut rt = launcher();
        rt.state.hide();
        let first = rt.state.hidden_at;
        assert!(rt.state.is_hidden_since(first));
        rt.state.open(false);
        let figaro = &mut rt.state;
        assert!(!figaro.is_hidden_since(first), "it's open");
        thread::sleep(Duration::from_millis(1));
        figaro.hide();
        assert!(!figaro.is_hidden_since(first), "it was open in between");
        assert!(figaro.is_hidden_since(figaro.hidden_at));
    }

    #[test]
    fn only_a_short_slide_follows_an_arrow_key() {
        let mut rt = launcher();
        type_text(&mut rt, "cl");
        while rt.frame(1.0 / 120.0) {}
        let box_y = |rt: &Runtime<Figaro>| rt.find("row-marker").unwrap().1;
        let from = box_y(&rt);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        let mut path = Vec::new();
        while rt.frame(1.0 / 120.0) {
            path.push(box_y(&rt));
        }
        let to = box_y(&rt);
        assert!(
            path.iter().any(|y| *y > from + 1.0 && *y < to - 1.0),
            "it slides: {path:?}"
        );
        let near = path.iter().position(|y| to - y < 1.0).unwrap_or(path.len()) as f32 / 0.12;
        assert!(near < 150.0, "it looks still after {near} ms");
    }

    #[test]
    fn a_sum_is_answered_as_it_is_typed() {
        let mut rt = launcher();
        type_text(&mut rt, "10+5");
        assert_eq!(rt.state.answer.as_ref().unwrap().main, "15");
        assert!(rt.find("answer").is_some());
        assert_eq!(rt.state.row().unwrap().action, Action::Copy("15".into()));
    }

    #[test]
    fn folders_open_filter_and_go_back() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("inner")).unwrap();
        std::fs::write(dir.path().join("inner/note.txt"), "hello").unwrap();
        let mut rt = launcher();
        let folder = dir.path().to_path_buf();
        rt.update(|s, tx| s.go(Mode::Files(folder), tx));
        rt.frame(0.1);
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.mode, Mode::Files(dir.path().join("inner")));
        assert_eq!(rt.state.preview.text, "hello");
        assert!(rt.find("preview").is_some());
        type_text(&mut rt, "zzz");
        assert!(rt.find("empty").is_some());
        for _ in 0..3 {
            press(&mut rt, Key::Backspace, false);
        }
        assert_eq!(
            rt.state.mode,
            Mode::Files(dir.path().join("inner")),
            "deleting text stays in the folder"
        );
        press(&mut rt, Key::Backspace, false);
        assert_eq!(rt.state.mode, Mode::Files(dir.path().to_path_buf()));
    }

    #[test]
    fn copied_text_lists_with_its_whole_text_beside_it() {
        let mut rt = launcher();
        rt.update(|s, tx| s.run(Action::Show(Mode::Clipboard), tx));
        rt.frame(0.1);
        assert!(rt.find("empty").is_some());
        rt.update(|s, _| s.add_clip("one\r\ntwo".into()));
        rt.frame(0.1);
        let row = rt.state.row().unwrap().clone();
        assert_eq!(row.action, Action::Paste("one\r\ntwo".into()));
        assert_eq!(row.other, Some(Action::Copy("one\r\ntwo".into())));
        assert_eq!(rt.state.preview.text, "one\ntwo");
        assert!(rt.find("preview").is_some());
        press(&mut rt, Key::Backspace, false);
        assert_eq!(rt.state.mode, Mode::Root);
    }

    #[test]
    fn a_copied_image_shows_as_a_picture() {
        let mut rt = launcher();
        rt.update(|s, tx| s.run(Action::Show(Mode::Clipboard), tx));
        let image = clipboard::Picture::new(30, 20, vec![200; 30 * 20 * 4]).unwrap();
        rt.update(|s, _| s.add_clip(Content::Image(image.into())));
        type_text(&mut rt, "screenshot");
        assert_eq!(rt.state.row().unwrap().title, "Image, 30 × 20");
        assert!(rt.state.picture.is_some());
        rt.update(|s, _| s.add_clip("text about a screenshot".into()));
        rt.frame(0.1);
        assert!(rt.state.picture.is_none(), "the picture goes with its row");
    }

    #[test]
    fn a_menu_leads_to_a_prompt_and_back() {
        let mut rt = launcher();
        type_text(&mut rt, "claude.md");
        let ctrl_k = |rt: &mut Runtime<Figaro>| press(rt, Key::Command('k'), true);
        ctrl_k(&mut rt);
        type_text(&mut rt, "rename");
        press(&mut rt, Key::Enter, false);
        assert!(matches!(rt.state.mode, Mode::Prompt(Prompt::Rename(_))));
        assert_eq!(rt.state.query.text, "CLAUDE.md");
        type_text(&mut rt, "notes");
        assert_eq!(rt.state.query.text, "notes.md", "the extension stays");
        let Some(Action::Rename(_, name)) = rt.state.row().map(|r| r.action.clone()) else {
            panic!("no rename");
        };
        assert_eq!(name, "notes.md");
        press(&mut rt, Key::Escape, false);
        assert!(matches!(rt.state.mode, Mode::Menu(_)));
        press(&mut rt, Key::Escape, false);
        assert_eq!(rt.state.mode, Mode::Root);
        assert_eq!(rt.state.query.text, "claude.md");
        assert_eq!(rt.state.row().unwrap().title, "CLAUDE.md");
    }

    #[test]
    fn copies_are_pinned_saved_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let mut rt = launcher();
        rt.state.shortcuts_file = Some(dir.path().join("figaro.toml"));
        let (save, saved) = std::sync::mpsc::channel();
        rt.state.save_clips = Some(save);
        rt.update(|s, tx| s.run(Action::Show(Mode::Clipboard), tx));
        rt.update(|s, _| s.add_clip("one".into()));
        rt.update(|s, _| s.add_clip("two".into()));
        let pick = |rt: &mut Runtime<Figaro>, action: &str| {
            press(rt, Key::Command('k'), true);
            type_text(rt, action);
            press(rt, Key::Enter, false);
        };
        press(&mut rt, Key::Down, false);
        pick(&mut rt, "pin");
        assert_eq!(rt.state.mode, Mode::Clipboard);
        assert_eq!(rt.state.sections[0].title, "Pinned");
        assert_eq!(rt.state.sections[0].rows[0].title, "one");

        rt.state.picked = 1;
        pick(&mut rt, "snippet");
        type_text(&mut rt, "Second");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.sources.shortcuts.snippets[0].text, "two");

        rt.update(|s, tx| s.go(Mode::Root, tx));
        type_text(&mut rt, "forget");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.sources.clips.len(), 2, "it asks first");
        press(&mut rt, Key::Enter, false);
        let last = saved.try_iter().last().unwrap();
        assert_eq!(last.len(), 1);
        assert!(last[0].is_pinned);
    }

    #[test]
    fn long_answers_wrap_inside_the_panel() {
        let height = |answer: String| {
            let turn = Turn {
                question: "why".into(),
                answer,
                is_done: true,
                ..Default::default()
            };
            let env = Env {
                system_dark: true,
                scale: 1.0,
            };
            let mut rt = Runtime::new(
                vec![turn],
                |turns, _| {
                    col().w_full().child(conversation(
                        turns,
                        false,
                        |_| false,
                        &Style::new(&Look::default(), 0, &[], 1.0, true),
                    ))
                },
                SIZE,
                env,
            );
            rt.frame(0.0);
            rt.find("chat-end").unwrap().1
        };
        let line = height("word".into());
        assert!(height("word ".repeat(200)) > line + 100.0);
    }

    #[test]
    fn a_dragged_window_is_remembered_and_an_untouched_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("position.txt");
        let mut figaro = Figaro {
            position_file: Some(file.clone()),
            ..Default::default()
        };
        figaro.opened_at = Some((100, 200));
        figaro.keep_position(Some((100, 200)));
        assert!(figaro.dragged_to.is_none() && !file.exists());
        figaro.opened_at = Some((100, 200));
        figaro.keep_position(Some((-40, 300)));
        assert_eq!(figaro.dragged_to, Some((-40, 300)));
        assert_eq!(
            parse_position(&std::fs::read_to_string(file).unwrap()),
            Some((-40, 300))
        );
        assert_eq!(parse_position("junk"), None);
        assert!(is_reachable((0, 0)) && !is_reachable((-90_000, 0)));
    }

    #[test]
    fn a_missing_folder_says_so() {
        let mut rt = launcher();
        rt.update(|s, tx| s.go(Mode::Files(PathBuf::from(r"C:\no\such\folder")), tx));
        rt.frame(0.1);
        assert!(rt.state.problem.is_some());
        assert!(rt.find("empty").is_some());
    }

    #[test]
    fn picking_an_app_makes_it_recent_and_saves_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut rt = launcher();
        rt.state.recent_file = Some(dir.path().join("recent.txt"));
        type_text(&mut rt, "terminal");
        rt.update(|s, _| s.remember(&Action::Focus(2)));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("recent.txt")).unwrap(),
            "id.Terminal"
        );
        rt.update(|s, tx| s.go(Mode::Root, tx));
        assert_eq!(rt.state.row().unwrap().title, "Terminal");
    }

    #[test]
    fn a_pick_from_further_down_is_first_the_next_time_until_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let mut rt = launcher();
        rt.state.folder = Some(dir.path().to_path_buf());
        type_text(&mut rt, "window");
        let usual = rt.state.row().unwrap().clone();
        let at = |s: &Figaro, title: &str| {
            let mut rows = s.sections.iter().flat_map(|x| &x.rows);
            rows.position(|r| r.title == title)
        };
        // Opening a mode is a pick without side effects.
        let wanted = "Switch window";
        assert_ne!(usual.title, wanted);
        for _ in 0..at(&rt.state, wanted).unwrap() {
            press(&mut rt, Key::Down, false);
        }
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.mode, Mode::Windows);

        // After a restart, too.
        let mut rt = launcher();
        rt.state.sources.habits = habits::Habits::load(&dir.path().join(habits::FILE)).unwrap();
        type_text(&mut rt, "window");
        assert_eq!(rt.state.sections[0].title, "Your pick");
        assert_eq!(rt.state.row().unwrap().title, wanted);
        press(&mut rt, Key::Command('k'), true);
        type_text(&mut rt, "stop putting");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.mode, Mode::Root);
        assert_eq!(rt.state.row(), Some(&usual));
    }

    #[test]
    fn the_emoji_hotkey_goes_straight_there_and_back() {
        let mut rt = launcher();
        rt.update(Figaro::toggle_emoji);
        assert!(rt.state.is_shown() && rt.state.mode == Mode::Emoji);
        press(&mut rt, Key::Command('k'), true);
        press(&mut rt, Key::Escape, false);
        assert!(rt.state.is_shown() && rt.state.mode == Mode::Emoji);
        press(&mut rt, Key::Escape, false);
        assert!(!rt.state.is_shown());
        rt.update(Figaro::toggle_emoji);
        rt.update(Figaro::toggle_emoji);
        assert!(!rt.state.is_shown());

        // From the launcher, going back leads to the launcher.
        rt.update(Figaro::toggle);
        assert_eq!(rt.state.mode, Mode::Root);
        rt.update(Figaro::toggle_emoji);
        press(&mut rt, Key::Escape, false);
        assert!(rt.state.is_shown() && rt.state.mode == Mode::Root);
    }

    #[test]
    fn the_strip_moves_by_emoji_and_by_line() {
        let mut rt = launcher();
        rt.update(Figaro::toggle_emoji);
        assert!(rt.state.is_grid());
        let mut at = |key| {
            press(&mut rt, key, false);
            rt.state.picked
        };
        assert_eq!(at(Key::Right), 1);
        assert_eq!(at(Key::Down), 1 + STRIP_COLS);
        assert_eq!(at(Key::Left), STRIP_COLS);
        assert_eq!(at(Key::Up), 0);
        assert_eq!(at(Key::Up), 0, "it stops at the top");
        let last = at(Key::Left);
        assert_eq!(at(Key::Down), last, "and at the end");
        assert_eq!(last + 1, rt.state.count());

        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        let (_, y) = rt.find(&format!("row-{last}")).unwrap();
        let bottom = SHADOW + STRIP_PANEL.1;
        assert!(y > bottom - STRIP_LIST_H && y < bottom, "in view, at {y}");

        // A menu is still a list, in the same window.
        press(&mut rt, Key::Command('k'), true);
        assert!(rt.state.is_strip && !rt.state.is_grid());
        press(&mut rt, Key::Down, false);
        assert_eq!(rt.state.picked, 1);
        press(&mut rt, Key::Escape, false);
        assert!(rt.state.is_grid());
        press(&mut rt, Key::Escape, false);

        // The launcher is whole again, and has room for its own emoji list.
        rt.update(Figaro::toggle);
        rt.update(Figaro::toggle_emoji);
        assert!(!rt.state.is_strip && rt.state.mode == Mode::Emoji);
    }

    #[test]
    fn a_conversation_outlives_the_emoji_hotkey() {
        let mut rt = launcher();
        rt.update(Figaro::toggle);
        rt.update(|s, tx| s.go(Mode::Chat, tx));
        let chat = chat::Chat::start(&files::home(), "", Some("never asked"), |_| {});
        rt.state.chat = Some(chat.unwrap());
        rt.update(Figaro::toggle);
        for _ in 0..2 {
            rt.update(Figaro::toggle_emoji);
            assert_eq!(rt.state.mode, Mode::Emoji);
            press(&mut rt, Key::Escape, false);
            assert!(!rt.state.is_shown());
        }
        rt.update(Figaro::toggle);
        assert!(rt.state.mode == Mode::Chat && rt.state.chat.is_some());
        rt.update(Figaro::toggle_emoji);
        press(&mut rt, Key::Escape, false);
        assert!(rt.state.is_shown() && rt.state.mode == Mode::Chat);
    }

    #[test]
    fn picking_emoji_goes_on_with_the_same_list() {
        let mut rt = launcher();
        rt.update(Figaro::toggle_emoji);
        type_text(&mut rt, "happy");
        for _ in 0..3 {
            press(&mut rt, Key::Right, false);
        }
        let row = rt.state.row().unwrap().clone();
        for _ in 0..3 {
            press(&mut rt, Key::Enter, false);
            // As when the focus moves or a window opens.
            rt.state.search();
        }
        assert!(rt.state.is_shown());
        assert_eq!(rt.state.row(), Some(&row), "the list doesn't move");
        let Icon::Emoji(emoji) = row.icon else {
            panic!("{row:?}")
        };
        assert_eq!(rt.state.to_paste, emoji.repeat(3));
        press(&mut rt, Key::Right, false);
        press(&mut rt, Key::Enter, false);
        let habits = &rt.state.sources.emoji_habits;
        assert_eq!(habits.favorites(i64::MAX / 2).len(), 2);

        // Another search has the latest picks first.
        type_text(&mut rt, " ");
        assert_eq!(rt.state.sections[0].title, "Your picks");
        press(&mut rt, Key::Escape, false);
        assert!(!rt.state.is_shown());
    }

    #[test]
    fn keys_pressed_during_a_paste_are_not_lost() {
        let mut rt = launcher();
        rt.update(Figaro::toggle_emoji);
        type_text(&mut rt, "fire");
        let meanwhile = clipboard::Meanwhile {
            enters: 2,
            is_closed: false,
        };
        rt.state.is_pasting = true;
        rt.update(|s, tx| s.on_focus(false, tx));
        assert!(rt.state.is_shown(), "the focus comes back");
        // The test's window is never in front.
        rt.state.native.set(clipboard::front());
        rt.update(|s, tx| s.pasted_emoji(meanwhile, tx));
        assert!(rt.state.is_shown() && !rt.state.is_pasting);
        assert_eq!(rt.state.to_paste, "🔥🔥");
    }

    #[test]
    fn a_picked_emoji_leads_the_list_until_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let mut rt = launcher();
        rt.state.folder = Some(dir.path().to_path_buf());
        rt.state.sources.habits.learn("happy", "app:a", 0);
        let main = rt.state.sources.habits.clone();
        rt.update(|s, tx| s.go(Mode::Emoji, tx));
        type_text(&mut rt, "happy");
        press(&mut rt, Key::Down, false);
        let wanted = rt.state.row().unwrap().icon.clone();
        // Pasting would type into whatever is in front.
        rt.state.learn();
        assert_eq!(rt.state.sources.habits, main, "the main search is apart");

        // After a restart, too, with nothing typed.
        let mut rt = launcher();
        rt.state.folder = Some(dir.path().to_path_buf());
        rt.state.sources.emoji_habits =
            habits::Habits::load(&dir.path().join(habits::EMOJI_FILE)).unwrap();
        rt.update(|s, tx| s.go(Mode::Emoji, tx));
        assert_eq!(rt.state.sections[0].title, "Your picks");
        assert_eq!(rt.state.row().unwrap().icon, wanted);
        press(&mut rt, Key::Command('k'), true);
        type_text(&mut rt, "stop putting");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.mode, Mode::Emoji);
        assert_ne!(rt.state.sections[0].title, "Your picks");
    }

    #[test]
    fn setup_links_any_agent_and_goes_back_to_claude() {
        let dir = tempfile::tempdir().unwrap();
        let mut rt = launcher();
        rt.state.shortcuts_file = Some(dir.path().join("figaro.toml"));
        rt.state.load_shortcuts();
        rt.update(|s, tx| s.go(Mode::Setup, tx));
        // Whatever this PC has.
        rt.state.sources.has_claude = true;
        rt.state.sources.has_codex = false;
        rt.state.search();
        let tag = |s: &Figaro, title: &str| {
            let mut rows = s.sections.iter().flat_map(|x| &x.rows);
            rows.find(|r| r.title == title).unwrap().tag.clone()
        };
        assert_eq!(tag(&rt.state, "Claude Code"), "In use");
        assert_eq!(tag(&rt.state, "Codex"), "Not installed");

        type_text(&mut rt, "another");
        press(&mut rt, Key::Enter, false);
        type_text(&mut rt, "pi --print");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.mode, Mode::Setup);
        rt.update(|s, tx| s.go(Mode::Root, tx));
        type_text(&mut rt, "why");
        assert_eq!(rt.state.row().unwrap().title, "Ask Pi");

        rt.update(|s, tx| s.run(Action::UseAgent(None), tx));
        assert_eq!(rt.state.row().unwrap().title, "Ask Claude");
        rt.update(|s, tx| s.run(Action::UseAgent(Some(String::new())), tx));
        assert_eq!(rt.state.row().unwrap().title, "Search the web");
        rt.update(|s, tx| s.go(Mode::Setup, tx));
        assert_eq!(tag(&rt.state, "No AI"), "In use");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.mode, Mode::Root, "Enter alone gets through setup");
    }

    #[test]
    fn themes_are_tried_on_and_kept_only_when_picked() {
        let dir = tempfile::tempdir().unwrap();
        let saved = || look::load(&dir.path().join(look::FILE)).unwrap();
        let mut rt = launcher();
        rt.state.folder = Some(dir.path().to_path_buf());
        press(&mut rt, Key::Command(','), true);
        assert_eq!(rt.state.mode, Mode::Customize);
        type_text(&mut rt, "theme");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.look(), &Look::default(), "the worn one is picked");

        press(&mut rt, Key::Down, false);
        let tried = rt.state.look().clone();
        assert_ne!(tried, Look::default(), "it's worn while picked");
        press(&mut rt, Key::Escape, false);
        assert_eq!(rt.state.look(), &Look::default());
        assert_eq!(saved(), Look::default());

        rt.update(|s, tx| s.go(Mode::Customize, tx));
        type_text(&mut rt, "theme");
        press(&mut rt, Key::Enter, false);
        press(&mut rt, Key::Down, false);
        press(&mut rt, Key::Enter, false);
        assert_eq!((rt.state.look(), saved()), (&tried, tried.clone()));

        rt.update(|s, tx| s.go(Mode::Customize, tx));
        while rt.state.row().unwrap().title != "Corners" {
            press(&mut rt, Key::Down, false);
        }
        press(&mut rt, Key::Right, false);
        assert_ne!(saved().corners, tried.corners);
        rt.update(|s, tx| s.run(Action::UndoLook, tx));
        assert_eq!(saved(), Look::default());
    }

    #[test]
    fn the_look_resets_and_that_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let saved = || look::load(&dir.path().join(look::FILE)).unwrap();
        let mut rt = launcher();
        rt.state.folder = Some(dir.path().to_path_buf());
        let changed = Look {
            corners: 0,
            ..Look::default()
        };
        rt.update(|s, _| s.change_look(changed.clone()));
        press(&mut rt, Key::Command(','), true);
        type_text(&mut rt, "reset");
        assert_eq!(rt.state.row().unwrap().title, "Reset the look");
        press(&mut rt, Key::Enter, false);
        assert_eq!(saved(), Look::default());
        let mut rows = rt.state.sections.iter().flat_map(|s| &s.rows);
        assert!(
            rows.all(|r| r.title != "Reset the look"),
            "nothing to reset"
        );
        rt.update(|s, tx| s.run(Action::UndoLook, tx));
        assert_eq!(saved(), changed);
    }

    #[test]
    fn long_text_stays_inside_the_search_field() {
        let mut rt = launcher();
        let place = rt.presented("query").unwrap().0;
        type_text(&mut rt, &"wide ".repeat(60));
        assert_eq!(rt.presented("query").unwrap().0, place);
        assert!(place[0] + place[2] <= SIZE.0 - SHADOW, "{place:?}");
    }

    #[test]
    fn every_row_can_be_scrolled_to() {
        let mut rt = launcher();
        rt.state.sources.folder = (0..60)
            .map(|i| {
                let name = format!("file{i:02}");
                Entry {
                    path: name.clone().into(),
                    search: name.clone(),
                    name,
                    is_dir: false,
                }
            })
            .collect();
        rt.state.mode = Mode::Files(PathBuf::from("x"));
        rt.update(|s, _| s.search());
        press(&mut rt, Key::Up, false);
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        let (_, y) = rt.find("row-59").unwrap();
        assert!(
            y > SEARCH_H && y < SHADOW + SEARCH_H + LIST_H,
            "the last row is in view, at {y}"
        );
    }

    /// Presses and lets go of one key with `mods`, as the keyboard does.
    fn strike(rt: &mut Runtime<Figaro>, key: PhysicalKeyCode, mods: Mods) {
        turn(rt, key, mods, true);
        turn(rt, key, mods, false);
    }

    /// Presses a physical key, or lets go of it.
    fn turn(rt: &mut Runtime<Figaro>, key: PhysicalKeyCode, mods: Mods, pressed: bool) {
        rt.physical_input(PhysicalInput::Key {
            key,
            mods,
            pressed,
            repeat: false,
            text: None,
            consumed_mods: Mods::default(),
        });
        rt.frame(0.1);
    }

    #[test]
    fn a_shortcut_is_changed_by_pressing_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut rt = launcher();
        rt.state.shortcuts_file = Some(dir.path().join("figaro.toml"));
        rt.state.load_shortcuts();
        let keys = |s: &Figaro, hotkey| s.sources.keys(hotkey).map(Shortcut::to_string);
        assert_eq!(keys(&rt.state, Hotkey::Open).unwrap(), "alt+space");
        assert_eq!(rt.state.sources.taken(), None);

        rt.update(|s, tx| s.go(Mode::Setup, tx));
        type_text(&mut rt, "shortcut for figaro");
        assert_eq!(rt.state.row().unwrap().tag, "Alt Space");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.mode, Mode::Keys(Hotkey::Open));

        let ctrl = Mods {
            cmd: true,
            ctrl: true,
            ..Default::default()
        };
        // Neither is taken: one is typing, the other copies.
        strike(&mut rt, PhysicalKeyCode::KeyK, Mods::default());
        strike(&mut rt, PhysicalKeyCode::KeyC, ctrl);
        assert_eq!(rt.state.mode, Mode::Keys(Hotkey::Open));
        assert_eq!(
            rt.state.notice.as_deref(),
            Some("Apps need Ctrl C themselves")
        );
        // The emoji's own arrives as a shortcut.
        rt.state.shown_at = Some(Instant::now());
        rt.update(Figaro::toggle_emoji);
        let notice = rt.state.notice.clone().unwrap();
        assert!(notice.ends_with("is for emoji already"), "{notice}");

        // Of another app's shortcut, only the release arrives.
        rt.state.notice = None;
        let alt = Mods {
            alt: true,
            ..Default::default()
        };
        turn(&mut rt, PhysicalKeyCode::Semicolon, alt, false);
        assert_eq!(rt.state.notice.as_deref(), Some(&*notice));

        // Ctrl may go up first.
        turn(&mut rt, PhysicalKeyCode::KeyK, ctrl, true);
        turn(
            &mut rt,
            PhysicalKeyCode::ControlLeft,
            Mods::default(),
            false,
        );
        assert_eq!(rt.state.mode, Mode::Keys(Hotkey::Open));
        turn(&mut rt, PhysicalKeyCode::KeyK, Mods::default(), false);
        assert_eq!(rt.state.mode, Mode::Setup);
        assert_eq!(keys(&rt.state, Hotkey::Open).unwrap(), "ctrl+k");
        rt.state.load_shortcuts();
        assert_eq!(
            keys(&rt.state, Hotkey::Open).unwrap(),
            "ctrl+k",
            "it's saved"
        );

        rt.update(|s, tx| s.dig(Mode::Keys(Hotkey::Open), tx));
        press(&mut rt, Key::Down, false);
        press(&mut rt, Key::Enter, false);
        assert_eq!(keys(&rt.state, Hotkey::Open).unwrap(), "alt+space");
        assert_eq!(rt.state.sources.shortcuts.keys, shortcuts::Keys::default());

        // Another app has it at the next start.
        let backup = "alt+shift+space".parse().unwrap();
        rt.state.sources.hotkeys[0] = Some((backup, None));
        assert_eq!(
            rt.state.sources.taken().unwrap(),
            "Another app has Alt Space. Alt Shift Space opens Figaro"
        );
    }
}
