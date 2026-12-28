//! The launcher's state, keys and view.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use glaze_hud::BridgeEvent;
use glaze_hud::icons::{self, Icons};
use rune::tok::TextStyle;
use rune::{
    Align, AppHandle, AppSpec, Color, Cx, DisplayTarget, El, Key, KeyEvent, OverlayPlacement,
    Pixels, ScreenEdge, ScrollSpec, SurfaceFit, TextEdit, Tx, col, el, row, spacer, text_input,
};

use crate::actions::{self, Action};
use crate::apps::App;
use crate::calc::{self, Answer};
use crate::clipboard::{self, Content};
use crate::files::{self, Entry, Preview};
use crate::rows::{Icon, Mode, Row, Section, Sources, crumb, glyph};
use crate::style::{
    self, RADIUS, UI_FONT, dim, glass, glyph as icon_text, ink, keycap, label, rgb, separator,
};

/// Room around the panel for its shadow.
const SHADOW: f32 = 18.0;
const SEARCH_H: f32 = 56.0;
const LIST_H: f32 = 384.0;
const FOOTER_H: f32 = 44.0;
const ROW_H: f32 = 40.0;
const HEAD_H: f32 = 26.0;
/// The window's size in points.
pub const SIZE: (f32, f32) = (
    720.0 + 2.0 * SHADOW,
    SEARCH_H + LIST_H + FOOTER_H + 2.0 + 2.0 * SHADOW,
);
/// Points from the top of the screen to the window.
const TOP: f32 = 200.0;
/// How old apps and files may get before opening the launcher refreshes them.
const STALE: Duration = Duration::from_secs(30);
/// Launched apps remembered.
const MAX_RECENT: usize = 50;

/// An icon ready to draw, with the letter to put on it if it's a fallback tile.
type Picture = (Pixels, Option<char>);

/// The launcher.
pub struct Glint {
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
    /// Why the browsed folder can't be shown.
    problem: Option<String>,
    app_icons: HashMap<String, Picture>,
    window_icons: HashMap<String, Picture>,
    icons: Icons,
    accent: Color,
    /// The window, absent in headless tests.
    pub window: Option<AppHandle<Glint>>,
    /// The window's native handle, 0 until it exists.
    pub native: Rc<Cell<u64>>,
    /// Asks the background thread to refresh apps and files.
    pub refresh: Option<Sender<()>>,
    refreshed: Instant,
    /// Where launched apps are remembered, if anywhere.
    pub recent_file: Option<PathBuf>,
    shown_at: Option<Instant>,
    /// Where the window opened, to tell whether it was dragged since.
    opened_at: Option<(i32, i32)>,
    /// Where it was last dragged to, in pixels.
    pub dragged_to: Option<(i32, i32)>,
    /// Where `dragged_to` is remembered, if anywhere.
    pub position_file: Option<PathBuf>,
    /// The window that was in front before the launcher, to paste into.
    behind: u64,
}

impl Default for Glint {
    /// An empty launcher with no window or background work.
    fn default() -> Self {
        let mut glint = Self {
            query: TextEdit::new(""),
            mode: Mode::Root,
            picked: 0,
            sources: Sources::default(),
            answer: None,
            sections: Vec::new(),
            preview: Preview::default(),
            picture: None,
            problem: None,
            app_icons: HashMap::new(),
            window_icons: HashMap::new(),
            icons: Icons::new(32),
            accent: style::accent(),
            window: None,
            native: Rc::default(),
            refresh: None,
            refreshed: Instant::now(),
            recent_file: None,
            shown_at: None,
            opened_at: None,
            dragged_to: None,
            position_file: None,
            behind: 0,
        };
        glint.query.focused = true;
        glint.search();
        glint
    }
}

impl Glint {
    /// Shows a fresh launcher on the monitor with the pointer, or hides it if it's open.
    pub fn toggle(&mut self, tx: &mut Tx) {
        tracing::debug!("hotkey, shown: {}", self.shown_at.is_some());
        if self.shown_at.is_some() {
            return self.hide();
        }
        self.shown_at = Some(Instant::now());
        self.behind = clipboard::front();
        self.accent = style::accent();
        self.go(Mode::Root, tx);
        if self.refreshed.elapsed() > STALE
            && let Some(refresh) = &self.refresh
        {
            self.refreshed = Instant::now();
            let _ = refresh.send(());
        }
        if let Some(window) = &self.window {
            // Dragged mostly off the screen, or onto a monitor that's gone, it opens at the top again.
            match self.dragged_to.filter(|at| is_reachable(*at)) {
                Some(at) => window.set_position(at),
                None => {
                    let edge = OverlayPlacement::Edge {
                        edge: ScreenEdge::Top,
                        margin: TOP,
                        align: Align::Center,
                        inset: 0.0,
                    };
                    window.place(DisplayTarget::UnderPointer, edge);
                }
            }
            // Not `open()`: it takes the focus with a fake Alt press, which AutoHotkey's Alt hotkeys
            // swallow. The update runs right after the window shows.
            window.show();
            let native = self.native.get();
            let again = window.clone();
            window.update(move |_, _| {
                again.update(move |s, _| {
                    actions::focus(native);
                    s.opened_at = actions::position(native);
                });
            });
        }
    }

    /// Hides the window, keeping it ready.
    fn hide(&mut self) {
        self.shown_at = None;
        self.keep_position(actions::position(self.native.get()));
        if let Some(window) = &self.window {
            window.hide();
        }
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
        match self.shown_at {
            Some(at) if focused => tracing::info!("open after {:?}", at.elapsed()),
            Some(_) => self.hide(),
            None => {}
        }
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
        if self.mode == Mode::Clipboard {
            self.search();
        }
    }

    /// Takes an app's icon as straight RGBA.
    pub fn set_icon(&mut self, id: String, (width, height, rgba): (u32, u32, Vec<u8>)) {
        self.app_icons
            .insert(id, (picture(width, height, rgba), None));
    }

    /// Takes news from GlazeWM.
    pub fn apply(&mut self, event: BridgeEvent) {
        match event {
            BridgeEvent::Snapshot(snapshot) => {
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
            }
            BridgeEvent::Exiting => self.sources.snapshot = None,
            _ => return,
        }
        self.search();
    }

    /// Switches what's shown and clears the query.
    fn go(&mut self, mode: Mode, tx: &mut Tx) {
        self.problem = None;
        self.sources.folder.clear();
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
        self.search();
        self.reveal_picked(tx);
    }

    /// Goes up a folder, back to the search, or out.
    fn back(&mut self, tx: &mut Tx) {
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
        self.picked = 0;
        self.search();
        self.reveal_picked(tx);
    }

    /// Rebuilds the list for the current query.
    fn search(&mut self) {
        self.answer = (self.mode == Mode::Root)
            .then(|| calc::answer(&self.query.text, calc::today()))
            .flatten();
        self.sections = self
            .sources
            .sections(&self.mode, &self.query.text, self.answer.as_ref());
        self.picked = self.picked.min(self.count().saturating_sub(1));
        self.update_preview();
    }

    /// Reads the preview for the picked file or copy.
    fn update_preview(&mut self) {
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
            Some(Action::Paste(Content::Text(text))) => {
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

    /// Scrolls the picked row into view.
    fn reveal_picked(&self, tx: &mut Tx) {
        if self.count() > 0 {
            tx.scroll_into_view(format!("row-{}", self.picked));
        }
    }

    /// Handles keys before the search field does. Returns whether the key was used.
    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        match ev.key {
            Key::Down => self.step(1, tx),
            Key::Up => self.step(-1, tx),
            Key::Escape => self.back(tx),
            Key::Backspace if self.query.text.is_empty() && self.mode != Mode::Root => {
                self.back(tx)
            }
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
        self.remember(&action);
        match action {
            Action::Browse(folder) => return self.go(Mode::Files(folder), tx),
            Action::Windows => return self.go(Mode::Windows, tx),
            Action::Clipboard => return self.go(Mode::Clipboard, tx),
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
            Action::Lock => actions::lock(),
            Action::Sleep => actions::sleep(),
            Action::Quit => tx.quit(),
        }
        self.hide();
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
pub fn app_spec() -> AppSpec<Glint> {
    AppSpec {
        #[cfg(debug_assertions)]
        scenes: &[
            ("home", |s| scene(s, Mode::Root, "")),
            ("search", |s| scene(s, Mode::Root, "cl")),
            ("date", |s| scene(s, Mode::Root, "10 days ago")),
            ("files", |s| {
                scene(
                    s,
                    Mode::Files(files::home().join(r"Documents\glaze-hud")),
                    "",
                )
            }),
            ("windows", |s| scene(s, Mode::Windows, "")),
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
        ..AppSpec::new("Glint", SIZE, Glint::default, view)
    }
}

/// Fills the launcher with this PC's real apps, files and windows, to render it headless:
/// `cargo run -- --snap out.png --scene files`.
#[cfg(debug_assertions)]
fn scene(s: &mut Glint, mode: Mode, query: &str) {
    crate::apps::init_com();
    let (send, events) = std::sync::mpsc::channel();
    let bridge = glaze_hud::start(glaze_hud::bridge::url_from_env(), move |event| {
        drop(send.send(event))
    });
    if let Ok(event) = events.recv_timeout(Duration::from_secs(2)) {
        s.apply(event);
    }
    drop(bridge);
    s.set_apps(crate::apps::list().unwrap_or_default());
    s.set_files(files::index());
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
fn view(s: &Glint, cx: &mut Cx<Glint>) -> El {
    let scale = cx.env().scale;
    let mut body = row().h(LIST_H).w_full().child(list(s, scale));
    if matches!(s.mode, Mode::Files(_) | Mode::Clipboard) && s.row().is_some() {
        body = body.child(preview(s));
    }
    let content = col()
        .w_full()
        // Everything lands at once, and only the glass box moves. Rune otherwise fades every change.
        .instant_changes()
        // Everything that isn't a row, button or the search text moves the window.
        .window_drag()
        .child(search_bar(s))
        .child(separator())
        .child(body)
        .child(separator())
        .child(footer(s, scale));
    let panel = style::panel(
        el().key("panel").w_full().h_full(),
        scale,
        cx.system_reduced_transparency(),
    );
    col()
        .w_full()
        .h_full()
        .padding(SHADOW)
        .child(panel.child(content))
}

/// The search field, after the current folder or list's name.
fn search_bar(s: &Glint) -> El {
    let (name, hint) = match &s.mode {
        Mode::Root => (None, "Search apps, files, or type a sum"),
        Mode::Files(folder) => (Some(crumb(folder)), "Filter this folder"),
        Mode::Windows => (Some("Windows".into()), "Find a window"),
        Mode::Clipboard => (Some("Clipboard".into()), "Search what you copied"),
    };
    let field = text_input(
        &s.query,
        TextStyle::new(18.0, 400.0).family(UI_FONT).lh(26.0),
    )
    .key("query")
    .label("Search")
    .single_line()
    .grow(1.0)
    .color(ink())
    .placeholder(hint, dim())
    .on_edit(|s: &mut Glint| &mut s.query)
    .on_input_key(Glint::key)
    .on_input_change(Glint::typed);
    let mut bar = row()
        .h(SEARCH_H)
        .w_full()
        .px(16.0)
        .gap(10.0)
        .items_center()
        .child(icon_text(glyph::SEARCH, 16.0, dim()));
    if let Some(name) = name {
        bar = bar.child(
            row()
                .key("crumb")
                .role("button")
                .label("Back")
                .px(9.0)
                .py(5.0)
                .radius(RADIUS)
                .fill(Color::WHITE.alpha(0.12))
                .on_press_tx(|s: &mut Glint, tx| s.back(tx))
                .child(label(name, 12.0, 600.0, ink())),
        );
    }
    bar.child(field)
}

/// The answer, if any, and every section.
fn list(s: &Glint, scale: f32) -> El {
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
                .child(label(s.query.text.trim(), 13.0, 400.0, dim()).truncate())
                .child(label(&answer.main, 34.0, 600.0, ink()).truncate())
                .child(label(&answer.note, 13.0, 400.0, rgb(0xc3cddc))),
        );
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
                    .child(label(&section.title, 12.0, 400.0, dim()).truncate()),
            );
        }
        for item in &section.rows {
            list = list.child(line(s, item, index, scale));
            index += 1;
        }
    }
    if index == 0 {
        let text = match (&s.problem, &s.mode) {
            (Some(problem), _) => problem.as_str(),
            (_, Mode::Clipboard) if s.sources.clips.is_empty() => {
                "Nothing copied since Glint started"
            }
            (_, Mode::Windows) if s.sources.snapshot.is_none() => "GlazeWM isn't running",
            _ => "Nothing matches",
        };
        list = list.child(row().key("empty").px(10.0).py(16.0).child(label(
            text,
            13.0,
            400.0,
            rgb(0xc3cddc),
        )));
    }
    list
}

/// One row.
fn line(s: &Glint, item: &Row, index: usize, scale: f32) -> El {
    let mut line = row()
        .key(format!("row-{index}"))
        .role("button")
        .label(item.title.clone())
        .h(ROW_H)
        .w_full()
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(RADIUS)
        .hover_fill(Color::WHITE.alpha(0.06))
        .on_press_tx(move |s: &mut Glint, tx| {
            s.picked = index;
            if let Some(action) = s.row().map(|r| r.action.clone()) {
                s.run(action, tx);
            }
        });
    if index == s.picked {
        line = line.child(style::sliding_glass(s.accent, scale));
    }
    let mut line = line
        .child(row_icon(s, &item.icon, index))
        .child(label(&item.title, 13.0, 600.0, ink()).truncate());
    if !item.sub.is_empty() {
        line = line.child(label(&item.sub, 12.0, 400.0, dim()).truncate().min_w(0.0));
    }
    line = line.child(spacer());
    if !item.tag.is_empty() {
        line = line.child(label(&item.tag, 12.0, 400.0, rgb(0xc3cddc)));
    }
    line
}

/// The picture beside a row.
fn row_icon(s: &Glint, icon: &Icon, index: usize) -> El {
    const SIDE: f32 = 22.0;
    let picture = match icon {
        Icon::Glyph(g) => {
            return el()
                .size(SIDE, SIDE)
                .center()
                .child(icon_text(*g, 16.0, rgb(0x8fd3ff)));
        }
        Icon::App(id) => s.app_icons.get(id),
        Icon::Process(name) => s.window_icons.get(name),
    };
    match picture {
        Some((pixels, letter)) => icons::tile(format!("icon-{index}"), pixels, *letter, SIDE),
        // Icons load in the background; keep their place.
        None => el()
            .size(SIDE, SIDE)
            .radius(5.0)
            .fill(Color::WHITE.alpha(0.08)),
    }
}

/// The picked file or copy's contents and details.
fn preview(s: &Glint) -> El {
    let content = match &s.picture {
        Some(pixels) => el().w_full().h_full().pixels_fit(pixels, SurfaceFit::Fit),
        None => mono_text(&s.preview.text),
    };
    let title = s.row().map(|r| r.title.as_str()).unwrap_or_default();
    row()
        .h_full()
        .child(el().w(1.0).h_full().fill(Color::WHITE.alpha(0.07)))
        .child(
            col()
                .key("preview")
                .w(289.0)
                .h_full()
                .padding(16.0)
                .gap(12.0)
                .child(label(title, 14.0, 600.0, ink()).truncate())
                .child(
                    col()
                        .grow(1.0)
                        .min_h(0.0)
                        .w_full()
                        .padding(12.0)
                        .clip_rounded(RADIUS)
                        .fill(Color::BLACK.alpha(0.26))
                        .child(content),
                )
                .child(label(&s.preview.meta, 12.0, 400.0, dim())),
        )
}

/// File contents, wrapped to the pane.
fn mono_text(text: &str) -> El {
    style::mono(text).w_full()
}

/// The workspaces, and what the keys do.
fn footer(s: &Glint, scale: f32) -> El {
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
            cell = cell.child(glass("workspace-marker", s.accent, scale));
        }
        cell = cell.child(label(
            workspace.label(),
            12.0,
            600.0,
            if is_marked { ink() } else { dim() },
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
    bar = bar.child(strip);
    if let Some(item) = s.row() {
        bar = bar
            .child(label(item.action.label(), 12.0, 400.0, rgb(0xdbe2ec)))
            .child(keycap("Enter"));
        if let Some(other) = &item.other {
            let name = if matches!(other, Action::Launch(_)) {
                "New window"
            } else {
                other.label()
            };
            bar = bar
                .child(el().w(4.0))
                .child(label(name, 12.0, 400.0, dim()))
                .child(keycap("Ctrl Enter"));
        }
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    /// A headless launcher over the sample sources.
    fn launcher() -> Runtime<Glint> {
        let mut state = Glint {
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
    fn press(rt: &mut Runtime<Glint>, key: Key, ctrl: bool) {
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
    fn type_text(rt: &mut Runtime<Glint>, text: &str) {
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
    fn only_a_short_slide_follows_an_arrow_key() {
        let mut rt = launcher();
        type_text(&mut rt, "cl");
        while rt.frame(1.0 / 120.0) {}
        let box_y = |rt: &Runtime<Glint>| rt.find("row-marker").unwrap().1;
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
        rt.update(|s, tx| s.run(Action::Clipboard, tx));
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
        rt.update(|s, tx| s.run(Action::Clipboard, tx));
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
    fn a_dragged_window_is_remembered_and_an_untouched_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("position.txt");
        let mut glint = Glint {
            position_file: Some(file.clone()),
            ..Default::default()
        };
        glint.opened_at = Some((100, 200));
        glint.keep_position(Some((100, 200)));
        assert!(glint.dragged_to.is_none() && !file.exists());
        glint.opened_at = Some((100, 200));
        glint.keep_position(Some((-40, 300)));
        assert_eq!(glint.dragged_to, Some((-40, 300)));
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
}
