//! Turns a query into the list the launcher shows.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};

use glaze_hud::snapshot::{Snapshot, Window, Workspace};

use crate::actions::{Action, encode};
use crate::apps::App;
use crate::calc::Answer;
use crate::clipboard::{Clip, Content};
use crate::files::Entry;
use crate::search::{best, score, tier};

/// Rows shown for one folder. Typing filters the whole folder, so nothing is out of reach.
const MAX_LISTED: usize = 200;
/// Search results per kind.
const MAX_HITS: usize = 5;
/// Apps shown before anything is typed.
const RECENT: usize = 4;

/// Glyphs in Segoe Fluent Icons, which ships with Windows 11.
pub mod glyph {
    pub const SEARCH: char = '\u{E721}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const FILE: char = '\u{E8A5}';
    pub const WINDOWS: char = '\u{E7C4}';
    pub const PICTURE: char = '\u{E91B}';
    pub const CAMERA: char = '\u{E722}';
    pub const COPY: char = '\u{E8C8}';
    pub const WEB: char = '\u{E774}';
    pub const CHAT: char = '\u{E8BD}';
    pub const LOCK: char = '\u{E72E}';
    pub const SLEEP: char = '\u{E708}';
    pub const QUIT: char = '\u{E711}';
}

/// What the launcher is showing.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Mode {
    /// Search over everything.
    #[default]
    Root,
    /// The contents of a folder.
    Files(PathBuf),
    /// Every window, by workspace.
    Windows,
    /// Copied text and images, newest first.
    Clipboard,
}

/// The picture beside a row.
#[derive(Debug, Clone, PartialEq)]
pub enum Icon {
    /// An installed app's, by id.
    App(String),
    /// A running app's, by process name.
    Process(String),
    Glyph(char),
}

/// One pickable line.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub title: String,
    /// Dimmer text after the title.
    pub sub: String,
    /// Text at the right end.
    pub tag: String,
    pub icon: Icon,
    /// What Enter does.
    pub action: Action,
    /// What Ctrl+Enter does.
    pub other: Option<Action>,
}

/// A titled group of rows. An empty title shows none.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

/// Everything the launcher searches.
#[derive(Default)]
pub struct Sources {
    pub apps: Vec<App>,
    /// The name index.
    pub files: Vec<Entry>,
    /// The contents of the folder being browsed.
    pub folder: Vec<Entry>,
    /// Ids of launched apps, latest first.
    pub recent: Vec<String>,
    /// Copied text and images, newest first.
    pub clips: Vec<Clip>,
    pub snapshot: Option<Snapshot>,
}

impl Sources {
    /// The sections for `query` in `mode`, without empty ones.
    pub fn sections(&self, mode: &Mode, query: &str, answer: Option<&Answer>) -> Vec<Section> {
        let query = query.trim();
        let lower = query.to_lowercase();
        let mut sections = match mode {
            Mode::Files(_) => vec![self.folder(&lower)],
            Mode::Windows => self.windows(&lower),
            Mode::Clipboard => vec![self.clipboard(&lower)],
            Mode::Root if query.is_empty() => vec![
                section(
                    "Recent",
                    self.recent_apps()
                        .into_iter()
                        .map(|a| self.app(a))
                        .collect(),
                ),
                section("Commands", commands().into_iter().take(4).collect()),
            ],
            Mode::Root => match answer {
                Some(answer) => vec![
                    section("Copy as", answer.copies.iter().map(copy).collect()),
                    section("Or", ask(query)),
                ],
                None => {
                    let title_score = |r: &Row| score(&lower, &r.title.to_lowercase());
                    let commands = best(&commands(), 3, title_score)
                        .into_iter()
                        .cloned()
                        .collect();
                    let mut found = vec![
                        section("Apps", self.app_hits(&lower)),
                        section("Commands", commands),
                    ];
                    // A command that starts with the query beats an app that merely contains it.
                    found.sort_by_key(|s| Reverse(s.rows.first().and_then(title_score).map(tier)));
                    found.push(section(
                        "Files and folders",
                        best(&self.files, MAX_HITS, |f| score(&lower, &f.search))
                            .into_iter()
                            .map(|f| file(f, true))
                            .collect(),
                    ));
                    found.push(section(&format!("Use “{query}” with"), ask(query)));
                    found
                }
            },
        };
        sections.retain(|s| !s.rows.is_empty());
        sections
    }

    /// The best apps for `query`, preferring open and recently used ones among similar names.
    fn app_hits(&self, query: &str) -> Vec<Row> {
        let hits = best(&self.apps, MAX_HITS, |app| {
            let recent = self
                .recent
                .iter()
                .position(|id| *id == app.id)
                .map_or(0, |i| 60 - i.min(50) as i32);
            let open = if self.open_windows().any(|(_, w)| app.owns(&w.process_name)) {
                30
            } else {
                0
            };
            Some(score(query, &app.search)? + recent + open)
        });
        hits.into_iter().map(|a| self.app(a)).collect()
    }

    /// Recently used apps, filled up with ones that have a window open.
    fn recent_apps(&self) -> Vec<&App> {
        let mut apps: Vec<&App> = self
            .recent
            .iter()
            .filter_map(|id| self.apps.iter().find(|a| a.id == *id))
            .collect();
        for (_, window) in self.open_windows() {
            if let Some(app) = self.apps.iter().find(|a| a.owns(&window.process_name))
                && !apps.contains(&app)
            {
                apps.push(app);
            }
        }
        apps.truncate(RECENT);
        apps
    }

    /// Every managed window with its workspace.
    fn open_windows(&self) -> impl Iterator<Item = (&Workspace, &Window)> {
        let monitors = self.snapshot.iter().flat_map(|s| &s.monitors);
        monitors
            .flat_map(|m| &m.workspaces)
            .flat_map(|w| w.windows.iter().map(move |window| (w, window)))
    }

    /// An app's row: goes to its window if it has one, else starts it.
    fn app(&self, app: &App) -> Row {
        let launch = Action::Launch(app.id.clone());
        let open = self
            .open_windows()
            .find(|(_, window)| app.owns(&window.process_name));
        let (tag, action, other) = match open {
            Some((workspace, window)) => (
                workspace.label().to_string(),
                Action::Focus(window.handle),
                Some(launch),
            ),
            None => (String::new(), launch, None),
        };
        Row {
            title: app.name.clone(),
            sub: String::new(),
            tag,
            icon: Icon::App(app.id.clone()),
            action,
            other,
        }
    }

    /// The browsed folder's entries that match `query`.
    fn folder(&self, query: &str) -> Section {
        let hits: Vec<_> = self
            .folder
            .iter()
            .filter(|e| e.search.contains(query))
            .collect();
        let title = if hits.len() > MAX_LISTED {
            format!("First {MAX_LISTED} of {}, type to filter", hits.len())
        } else {
            String::new()
        };
        section(
            &title,
            hits.into_iter()
                .take(MAX_LISTED)
                .map(|e| file(e, false))
                .collect(),
        )
    }

    /// Copies that have every word of `query`.
    fn clipboard(&self, query: &str) -> Section {
        let has = |clip: &&Clip| {
            query
                .split_whitespace()
                .all(|word| clip.search.contains(word))
        };
        section("", self.clips.iter().filter(has).map(clip).collect())
    }

    /// Windows that match `query`, grouped by workspace.
    fn windows(&self, query: &str) -> Vec<Section> {
        let monitors = self.snapshot.iter().flat_map(|s| &s.monitors);
        let row = |w: &Window| {
            // A helper process has no app of its own, so its window's title says more.
            let (title, sub) = match self.apps.iter().find(|a| a.owns(&w.process_name)) {
                Some(app) => (&app.name, &w.title),
                None if w.title.is_empty() => (&w.process_name, &w.title),
                None => (&w.title, &w.process_name),
            };
            Row {
                title: title.clone(),
                sub: sub.clone(),
                tag: String::new(),
                icon: Icon::Process(w.process_name.clone()),
                action: Action::Focus(w.handle),
                other: None,
            }
        };
        let matches = |r: &Row| {
            format!("{} {}", r.title, r.sub)
                .to_lowercase()
                .contains(query)
        };
        monitors
            .flat_map(|m| &m.workspaces)
            .map(|w| {
                section(
                    w.label(),
                    w.windows.iter().map(row).filter(matches).collect(),
                )
            })
            .collect()
    }
}

/// A titled group.
fn section(title: &str, rows: Vec<Row>) -> Section {
    Section {
        title: title.into(),
        rows,
    }
}

/// A row without a tag or second action.
fn plain(title: &str, sub: &str, icon: char, action: Action) -> Row {
    Row {
        title: title.into(),
        sub: sub.into(),
        tag: String::new(),
        icon: Icon::Glyph(icon),
        action,
        other: None,
    }
}

/// The built-in commands. The first four show before anything is typed.
fn commands() -> Vec<Row> {
    vec![
        plain(
            "Browse files",
            "Your folders, with previews",
            glyph::FOLDER,
            Action::Browse(crate::files::home()),
        ),
        plain(
            "Switch window",
            "Every window, by workspace",
            glyph::WINDOWS,
            Action::Windows,
        ),
        plain(
            "Clipboard history",
            "Text and images you copied",
            glyph::COPY,
            Action::Clipboard,
        ),
        plain(
            "Take screenshot",
            "Copies it and saves it in Pictures",
            glyph::CAMERA,
            Action::Screenshot,
        ),
        plain(
            "Ask Claude",
            "Opens claude.ai in your browser",
            glyph::CHAT,
            Action::Web("https://claude.ai/new".into()),
        ),
        plain("Lock screen", "", glyph::LOCK, Action::Lock),
        plain("Sleep", "Puts the PC to sleep", glyph::SLEEP, Action::Sleep),
        plain(
            "Quit Glint",
            "Closes the launcher until you start it again",
            glyph::QUIT,
            Action::Quit,
        ),
    ]
}

/// Ways to send `query` elsewhere.
fn ask(query: &str) -> Vec<Row> {
    let q = encode(query);
    vec![
        plain(
            "Ask Claude",
            "In your browser",
            glyph::CHAT,
            Action::Web(format!("https://claude.ai/new?q={q}")),
        ),
        plain(
            "Search the web",
            "Google",
            glyph::WEB,
            Action::Web(format!("https://www.google.com/search?q={q}")),
        ),
    ]
}

/// One way to copy an answer.
fn copy((text, sub): &(String, &str)) -> Row {
    plain(text, sub, glyph::COPY, Action::Copy(text.as_str().into()))
}

/// A copy's row: a text's first line or an image's size, and when it was copied.
fn clip(clip: &Clip) -> Row {
    let (title, icon) = match &clip.content {
        Content::Text(text) => {
            let line = text.lines().map(str::trim).find(|line| !line.is_empty());
            // Nothing past this fits a row.
            (
                line.unwrap_or_default().chars().take(200).collect(),
                glyph::COPY,
            )
        }
        Content::Image(image) => (
            format!("Image, {} × {}", image.width, image.height),
            glyph::PICTURE,
        ),
    };
    let format = if clip.at.date() == crate::calc::today() {
        "%H:%M"
    } else {
        "%-d %b, %H:%M"
    };
    Row {
        tag: clip.at.strftime(format).to_string(),
        other: Some(Action::Copy(clip.content.clone())),
        ..plain(&title, "", icon, Action::Paste(clip.content.clone()))
    }
}

/// A file or folder's row, with the folder it's in if `with_parent`.
fn file(entry: &Entry, with_parent: bool) -> Row {
    let (icon, action) = match entry.is_dir {
        true => (glyph::FOLDER, Action::Browse(entry.path.clone())),
        false => (glyph::FILE, Action::Open(entry.path.clone())),
    };
    let sub = entry
        .path
        .parent()
        .filter(|_| with_parent)
        .map(crumb)
        .unwrap_or_default();
    Row {
        other: Some(Action::Reveal(entry.path.clone())),
        ..plain(&entry.name, &sub, icon, action)
    }
}

/// The last three parts of a folder's path, relative to the user's profile when inside it.
pub fn crumb(folder: &Path) -> String {
    let home = crate::files::home();
    let inside = folder
        .strip_prefix(&home)
        .ok()
        .filter(|rest| rest.iter().next().is_some());
    let parts: Vec<_> = inside
        .unwrap_or(folder)
        .iter()
        .map(|part| part.to_string_lossy().into_owned())
        .filter(|part| part != "\\")
        .collect();
    let shown = parts[parts.len().saturating_sub(3)..].join(" › ");
    if parts.len() > 3 {
        format!("… › {shown}")
    } else {
        shown
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use glaze_hud::fake_glazewm::{monitor, window, workspace};

    /// Zen open on `Main`, Terminal open on `Dev-stuffs`, Claude and Clipchamp installed.
    pub fn sources() -> Sources {
        let app = |name: &str| {
            App::new(
                format!("id.{name}"),
                name.into(),
                Some(&format!(r"C:\{name}.exe")),
            )
        };
        let entry = |path: &str, is_dir| {
            let name = path.rsplit('\\').next().unwrap_or_default().to_string();
            Entry {
                path: crate::files::home().join(path),
                search: name.to_lowercase(),
                name,
                is_dir,
            }
        };
        let main = workspace("Main", true, true, vec![window(1, "Zen", "Rune", true)]);
        let dev = workspace(
            "Dev-stuffs",
            false,
            false,
            vec![window(2, "Terminal", "cargo test", false)],
        );
        let monitors = vec![monitor("m", "D", (0, 0, 1920, 1080), true, vec![main, dev])];
        Sources {
            apps: ["Zen", "Terminal", "Claude", "Clipchamp"].map(app).into(),
            files: vec![
                entry(r"Documents\glaze-hud\CLAUDE.md", false),
                entry(r"Documents\glaze-hud", true),
            ],
            snapshot: Some(Snapshot::from_monitors(&monitors.into(), false)),
            ..Default::default()
        }
    }

    /// Section titles with their row titles.
    fn titles(sections: &[Section]) -> Vec<(&str, Vec<&str>)> {
        sections
            .iter()
            .map(|s| {
                (
                    s.title.as_str(),
                    s.rows.iter().map(|r| r.title.as_str()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn a_search_covers_apps_and_files() {
        let sections = sources().sections(&Mode::Root, "cl", None);
        assert_eq!(
            titles(&sections),
            [
                ("Apps", vec!["Claude", "Clipchamp"]),
                ("Commands", vec!["Clipboard history", "Ask Claude"]),
                ("Files and folders", vec!["CLAUDE.md"]),
                ("Use “cl” with", vec!["Ask Claude", "Search the web"]),
            ]
        );
    }

    #[test]
    fn an_open_app_goes_to_its_window_and_a_closed_one_starts() {
        let sources = sources();
        let row = |name: &str| sources.sections(&Mode::Root, name, None)[0].rows[0].clone();
        let terminal = row("terminal");
        assert_eq!(
            (terminal.tag.as_str(), terminal.action),
            ("Dev-stuffs", Action::Focus(2))
        );
        assert_eq!(terminal.other, Some(Action::Launch("id.Terminal".into())));
        assert_eq!(row("claude").action, Action::Launch("id.Claude".into()));
    }

    #[test]
    fn recent_apps_lead_and_open_ones_fill_up() {
        let mut sources = sources();
        sources.recent = vec!["id.Clipchamp".into(), "id.gone".into()];
        assert_eq!(
            titles(&sources.sections(&Mode::Root, "", None))[0],
            ("Recent", vec!["Clipchamp", "Zen", "Terminal"])
        );
        assert_eq!(
            titles(&sources.sections(&Mode::Root, "cl", None))[0].1,
            ["Clipchamp", "Claude"]
        );
    }

    #[test]
    fn the_better_matching_kind_comes_first() {
        let mut sources = sources();
        sources
            .apps
            .push(App::new("id.Clock".into(), "Clock".into(), None));
        let first = |query: &str| {
            let sections = sources.sections(&Mode::Root, query, None);
            sections[0].rows[0].title.clone()
        };
        assert_eq!(first("lock"), "Lock screen");
        assert_eq!(first("clock"), "Clock");
        // Both start with it: apps go first, however long their name.
        assert_eq!(first("cl"), "Clock");
        assert_eq!(first("t"), "Terminal");
    }

    /// Prints what real searches find: `cargo test real_searches -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads this PC's files"]
    fn real_searches() {
        crate::apps::init_com();
        let start = std::time::Instant::now();
        let files = crate::files::index();
        println!("{} files in {:?}", files.len(), start.elapsed());
        let sources = Sources {
            apps: crate::apps::list().unwrap(),
            files,
            ..Default::default()
        };
        for query in [
            "lock", "cache", "data", "log", "sleep", "shot", "set", "clip", "read",
        ] {
            println!(
                "{query}: {:?}",
                titles(&sources.sections(&Mode::Root, query, None))
            );
        }
    }

    #[test]
    fn an_open_app_beats_a_shorter_name() {
        let mut sources = sources();
        sources
            .apps
            .push(App::new("id.Term".into(), "Termy".into(), None));
        assert_eq!(
            titles(&sources.sections(&Mode::Root, "ter", None))[0].1,
            ["Terminal", "Termy"]
        );
    }

    #[test]
    fn a_window_without_an_app_goes_by_its_title() {
        let mut sources = sources();
        sources.apps.clear();
        assert_eq!(
            titles(&sources.sections(&Mode::Windows, "cargo", None)),
            [("Dev-stuffs", vec!["cargo test"])]
        );
    }

    #[test]
    fn windows_group_by_workspace_and_filter_by_title() {
        let sources = sources();
        assert_eq!(
            titles(&sources.sections(&Mode::Windows, "", None)),
            [("Main", vec!["Zen"]), ("Dev-stuffs", vec!["Terminal"])]
        );
        assert_eq!(
            titles(&sources.sections(&Mode::Windows, "cargo", None)),
            [("Dev-stuffs", vec!["Terminal"])]
        );
    }

    #[test]
    fn copied_text_is_searched_whole_and_shown_by_its_first_line() {
        let mut sources = sources();
        for text in [
            "https://example.com",
            "\r\n  fn main() {\r\n    run();\r\n}",
        ] {
            crate::clipboard::remember(&mut sources.clips, text.into(), jiff::Zoned::now());
        }
        let titled = |query| {
            let sections = sources.sections(&Mode::Clipboard, query, None);
            sections
                .iter()
                .flat_map(|s| &s.rows)
                .map(|r| r.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(titled(""), ["fn main() {", "https://example.com"]);
        assert_eq!(titled("RUN main"), ["fn main() {"]);
        assert!(titled("nothing").is_empty());
    }

    #[test]
    fn a_huge_folder_says_it_is_cut() {
        let mut sources = sources();
        sources.folder = vec![sources.files[0].clone(); MAX_LISTED + 1];
        let sections = sources.sections(&Mode::Files(PathBuf::new()), "", None);
        assert_eq!(sections[0].rows.len(), MAX_LISTED);
        assert_eq!(sections[0].title, "First 200 of 201, type to filter");
    }

    #[test]
    fn crumbs_are_short() {
        let home = crate::files::home();
        assert_eq!(
            crumb(&home.join(r"Documents\glaze-hud")),
            "Documents › glaze-hud"
        );
        assert_eq!(crumb(&home.join(r"a\b\c\d")), "… › b › c › d");
        assert_eq!(crumb(Path::new(r"D:\Games")), "D: › Games");
    }
}
