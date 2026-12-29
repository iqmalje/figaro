//! Turns a query into the list the launcher shows.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};

use crate::glazewm::{Snapshot, Window, Workspace};
use rune::{Shortcut, ShortcutId};

use crate::actions::{Action, encode};
use crate::apps::App;
use crate::calc::Answer;
use crate::clipboard::{Clip, Content};
use crate::color;
use crate::emoji;
use crate::files::Entry;
use crate::habits::{Fit, Habits};
use crate::keys::{self, Hotkey};
use crate::look::{Hex, Library, Look, Scene, Setting};
use crate::picture::ENDINGS;
use crate::processes::Program;
use crate::search::{best, loose, score, tier};
use crate::settings;
use crate::shortcuts::{Link, Shortcuts};
use crate::winget::Package;

/// Rows shown for one folder. Typing filters the whole folder, so nothing is out of reach.
const MAX_LISTED: usize = 200;
/// Search results per kind.
const MAX_HITS: usize = 5;
/// Searches the web for what follows it.
const SEARCH: &str = "https://www.google.com/search?q=";
/// Apps shown before anything is typed.
const RECENT: usize = 4;
/// The most picked emoji shown before the rest.
const EMOJI_PICKS: usize = 8;

/// Scores a lowercase query against a lowercase name.
type Matcher = fn(&str, &str) -> Option<i32>;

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
    pub const POWER: char = '\u{E7E8}';
    pub const SETTINGS: char = '\u{E713}';
    pub const TERMINAL: char = '\u{E756}';
    pub const LINK: char = '\u{E71B}';
    pub const NOTE: char = '\u{E70B}';
    pub const PIN: char = '\u{E718}';
    pub const DELETE: char = '\u{E74D}';
    pub const RENAME: char = '\u{E8AC}';
    pub const MOVE: char = '\u{E8DE}';
    pub const EMOJI: char = '\u{E76E}';
    pub const COLOR: char = '\u{E790}';
    pub const APPS: char = '\u{E71D}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const LAYOUT: char = '\u{E8A9}';
    pub const WARNING: char = '\u{E7BA}';
    pub const QUIT: char = '\u{E711}';
    pub const KEYBOARD: char = '\u{E765}';
    pub const UNDO: char = '\u{E7A7}';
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
    Snippets,
    Emoji,
    /// A picked colour, `0xRRGGBB`, to copy.
    Color(u32),
    /// Running programs, to stop one.
    Programs,
    /// Apps to install.
    Install,
    /// Installed apps, to remove one.
    Uninstall,
    /// Workspaces to go to.
    Workspaces,
    /// Workspaces to move a window to, or the focused one.
    MoveWindow(Option<u64>),
    /// Folders to move this file or folder to.
    MoveFile(PathBuf),
    /// What else can be done with a row.
    Menu(Vec<Row>),
    /// Text to type for something.
    Prompt(Prompt),
    /// Whether to go ahead: the question, and the action.
    Confirm(String, Box<Action>),
    /// A conversation with Claude.
    Chat,
    /// Everything about the launcher's look.
    Customize,
    /// What one thing about the look can be.
    Choose(Setting),
    /// Getting started, shown by itself the first time.
    Setup,
    /// Waiting for the new keys of a shortcut.
    Keys(Hotkey),
}

/// What typed text is for.
#[derive(Debug, Clone, PartialEq)]
pub enum Prompt {
    /// A new name for a file or folder.
    Rename(PathBuf),
    /// A short name for the app or command with this name.
    Alias(String),
    /// A name for this text as a snippet.
    Snippet(String),
    /// A name for the look in use.
    Look,
    /// What a new look should be like.
    Design,
    /// The command that runs the user's agent.
    Agent,
}

impl Mode {
    /// What it's called beside the search field.
    pub fn name(&self) -> Option<String> {
        let name = match self {
            Self::Root => return None,
            Self::Files(folder) => return Some(crumb(folder)),
            Self::Windows => "Windows",
            Self::Clipboard => "Clipboard",
            Self::Snippets => "Snippets",
            Self::Emoji => "Emoji",
            Self::Color(_) => "Color",
            Self::Programs => "Stop a program",
            Self::Install => "Install",
            Self::Uninstall => "Uninstall",
            Self::Workspaces => "Go to workspace",
            Self::MoveWindow(_) => "Move window to",
            Self::MoveFile(_) => "Move to",
            Self::Menu(_) => "Actions",
            Self::Prompt(Prompt::Rename(_)) => "Rename",
            Self::Prompt(Prompt::Alias(_)) => "Alias",
            Self::Prompt(Prompt::Snippet(_)) => "New snippet",
            Self::Confirm(..) => "Are you sure?",
            Self::Prompt(Prompt::Look) => "Save this look",
            Self::Prompt(Prompt::Design) => "Describe a look",
            Self::Prompt(Prompt::Agent) => "Another agent",
            Self::Chat => "Ask",
            Self::Setup => "Set up",
            Self::Customize => "Customize",
            Self::Keys(hotkey) => return Some(format!("Shortcut for {}", hotkey.name())),
            Self::Choose(setting) => setting.name(),
        };
        Some(name.into())
    }

    /// Whether the picked row's contents show beside the list.
    pub fn has_preview(&self) -> bool {
        matches!(self, Self::Files(_) | Self::Clipboard | Self::Snippets)
    }

    /// What to type, shown while nothing is.
    pub fn hint(&self) -> &'static str {
        match self {
            Self::Root => "Search apps, files, or type a sum",
            Self::Files(_) => "Filter this folder",
            Self::Windows => "Find a window",
            Self::Clipboard => "Search what you copied",
            Self::Snippets => "Find a snippet",
            Self::Emoji => "Search emoji",
            Self::Install => "Name of an app",
            Self::MoveFile(_) => "Find a folder",
            Self::Prompt(Prompt::Rename(_)) => "New name",
            Self::Prompt(Prompt::Alias(_)) => "Short name, such as z",
            Self::Prompt(Prompt::Snippet(_)) => "Name to find it by",
            Self::Prompt(Prompt::Look) => "Name to find it by",
            Self::Prompt(Prompt::Design) => "Such as rain on a neon city at night",
            Self::Prompt(Prompt::Agent) => "Command that reads a question and prints its answer",
            Self::Chat => "Ask anything",
            Self::Keys(_) => "Press the new shortcut",
            Self::Choose(Setting::Background | Setting::Accent) => {
                "Type to filter, or a color such as #ff8800"
            }
            Self::Choose(Setting::Colors) => "Type to filter, or colors such as #ff8800 #0044ff",
            _ => "Type to filter",
        }
    }
}

/// The picture beside a row.
#[derive(Debug, Clone, PartialEq)]
pub enum Icon {
    /// An installed app's, by id.
    App(String),
    /// A running app's, by process name.
    Process(String),
    Glyph(char),
    Emoji(&'static str),
    /// A colour, `0xRRGGBB`.
    Swatch(u32),
    /// Colours side by side.
    Swatches(Vec<Hex>),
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

impl Row {
    /// What tells it from other search results and stays the same between runs, if anything.
    pub fn id(&self) -> Option<String> {
        let (kind, name) = match (&self.icon, &self.action) {
            (Icon::App(id), _) => ("app", id.as_str()),
            (Icon::Emoji(emoji), _) => ("emoji", *emoji),
            (_, Action::Browse(path) | Action::Open(path)) if self.title != "Browse files" => {
                ("file", path.to_str()?)
            }
            (_, Action::Paste(_)) => ("snippet", self.title.as_str()),
            (_, Action::Ask(_)) => ("ask", self.title.as_str()),
            (_, Action::Web(url)) if url.starts_with(SEARCH) => ("ask", self.title.as_str()),
            _ => ("command", self.title.as_str()),
        };
        Some(format!("{kind}:{name}"))
    }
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
    /// Every workspace in GlazeWM's config, as name and label.
    pub workspaces: Vec<(String, String)>,
    pub shortcuts: Shortcuts,
    /// What's wrong with the shortcuts file.
    pub mistake: Option<String>,
    /// Running programs, while they're listed.
    pub programs: Vec<Program>,
    /// Apps to install or uninstall, while they're listed.
    pub packages: Vec<Package>,
    /// What `packages` was searched for.
    pub searched: String,
    /// What the user picks for what they type.
    pub habits: Habits,
    /// The same for emoji. What's picked with nothing typed is every pick.
    pub emoji_habits: Habits,
    /// The look in use.
    pub look: Look,
    /// Whether there's a look to go back to.
    pub has_older_look: bool,
    /// Saved looks and custom backgrounds, while the look is customized.
    pub library: Library,
    /// Whether Claude Code is on this PC.
    pub has_claude: bool,
    /// Whether Codex is, during setup.
    pub has_codex: bool,
    /// Whether the launcher starts at sign-in, during setup.
    pub has_autostart: bool,
    /// The keys in use for each `Hotkey`, if there are any, and what lets go of them.
    pub hotkeys: [Option<(Shortcut, Option<ShortcutId>)>; 2],
}

impl Sources {
    /// The sections for `query` in `mode`, without empty ones.
    pub fn sections(&self, mode: &Mode, query: &str, answer: Option<&Answer>) -> Vec<Section> {
        let query = query.trim();
        let lower = query.to_lowercase();
        let mut sections = match mode {
            Mode::Files(_) => vec![self.folder(&lower)],
            Mode::Windows => self.windows(&lower),
            Mode::Clipboard => self.clipboard(&lower),
            Mode::Snippets => vec![section("", self.snippets(&lower, usize::MAX))],
            Mode::Emoji => self.emoji(&lower),
            Mode::Color(color) => vec![section("Copy as", colors(*color))],
            Mode::Programs => vec![section("Largest first", self.programs(&lower))],
            Mode::Install => self.install(query),
            Mode::Uninstall => vec![section("", self.uninstall(&lower))],
            Mode::Workspaces => vec![section("", self.workspaces(&lower, None))],
            Mode::MoveWindow(window) => vec![section("", self.workspaces(&lower, Some(*window)))],
            Mode::MoveFile(path) => vec![section("", self.folders(&lower, path))],
            Mode::Menu(rows) => {
                let rows = rows
                    .iter()
                    .filter(|r| r.title.to_lowercase().contains(&lower));
                vec![section("", rows.cloned().collect())]
            }
            Mode::Prompt(prompt) => vec![section("", prompted(prompt, query))],
            Mode::Confirm(question, action) => vec![section(
                question,
                vec![
                    plain("Yes, go ahead", "", glyph::WARNING, (**action).clone()),
                    plain("Cancel", "", glyph::QUIT, Action::Cancel),
                ],
            )],
            Mode::Customize => self.customize(&lower),
            Mode::Setup => self.setup(&lower),
            Mode::Keys(hotkey) => vec![section("", self.key_choices(*hotkey))],
            Mode::Choose(setting) => vec![section("", self.choices(*setting, query))],
            // Its rows depend on the conversation, which the UI has.
            Mode::Chat => Vec::new(),
            Mode::Root if query.is_empty() => vec![
                section(
                    "Recent",
                    self.recent_apps()
                        .into_iter()
                        .map(|a| self.app(a))
                        .collect(),
                ),
                section("Commands", self.commands().into_iter().take(4).collect()),
            ],
            Mode::Root if query.starts_with('>') => {
                let command = query[1..].trim();
                let run = Action::Terminal(command.into(), crate::files::home());
                let (title, sub) = match command {
                    "" => ("Open a terminal", "Or type a command after >"),
                    _ => (command, "Runs in a terminal"),
                };
                vec![section(
                    "Run",
                    vec![plain(title, sub, glyph::TERMINAL, run)],
                )]
            }
            Mode::Root => match answer {
                Some(answer) => vec![
                    section("Copy as", answer.copies.iter().map(copy).collect()),
                    section("Or", self.ask(query)),
                ],
                None => self.everything(query, &lower),
            },
        };
        sections.retain(|s| !s.rows.is_empty());
        sections
    }

    /// What matches `query` everywhere, with `lower` its lowercase.
    fn everything(&self, query: &str, lower: &str) -> Vec<Section> {
        let hits = |matcher| {
            [
                section("Apps", self.app_hits(lower, matcher)),
                section("Commands", self.command_hits(lower, matcher)),
            ]
        };
        let mut found = Vec::from(hits(score));
        // Guess at typing mistakes only when nothing is really called that.
        if found.iter().all(|s| s.rows.is_empty()) {
            found = hits(loose).into();
        }
        // A command that starts with the query beats an app that merely contains it.
        let first = |s: &Section| self.rate(lower, &s.rows.first()?.title, loose);
        found.sort_by_key(|s| Reverse(first(s).map(tier)));
        found.push(section("Snippets", self.snippets(lower, 2)));
        found.push(section(
            "Files and folders",
            best(&self.files, MAX_HITS, |f| score(lower, &f.search))
                .into_iter()
                .map(|f| file(f, true))
                .collect(),
        ));
        found.push(section(&format!("Use “{query}” with"), self.ask(query)));
        if let Some(row) = self.learned(query, lower) {
            let id = row.id();
            for section in &mut found {
                section.rows.retain(|r| r.id() != id);
            }
            found.insert(0, section("Your pick", vec![row]));
        }
        found.insert(0, section("Quicklink", self.link_search(query)));
        found
    }

    /// What the user picks for queries like this one, if it's still there.
    fn learned(&self, query: &str, lower: &str) -> Option<Row> {
        // An alias was chosen on purpose.
        if self
            .shortcuts
            .aliases
            .iter()
            .any(|a| a.key.to_lowercase() == lower)
        {
            return None;
        }
        let now = jiff::Timestamp::now().as_second();
        self.habits
            .picks(lower, now)
            .into_iter()
            .find_map(|(id, fit)| {
                let (kind, name) = id.split_once(':')?;
                let row = match kind {
                    "app" => self.app(self.apps.iter().find(|a| a.id == name)?),
                    "file" => {
                        let path = Path::new(name);
                        file(self.files.iter().find(|f| f.path == path)?, true)
                    }
                    "command" => self.commands().into_iter().find(|r| r.title == name)?,
                    "snippet" => {
                        let lower = name.to_lowercase();
                        let mut same = self.snippets(&lower, usize::MAX).into_iter();
                        same.find(|r| r.title == name)?
                    }
                    // These take the query itself, so only for the very same one.
                    "ask" if fit == Fit::Same => {
                        self.ask(query).into_iter().find(|r| r.title == name)?
                    }
                    _ => return None,
                };
                let is_meant =
                    fit != Fit::Beyond || loose(lower, &row.title.to_lowercase()).is_some();
                is_meant.then_some(row)
            })
    }

    /// Emoji for `query`, after the user's own picks.
    fn emoji(&self, query: &str) -> Vec<Section> {
        let now = jiff::Timestamp::now().as_second();
        let get = |id: &str| emojis::get(id.strip_prefix("emoji:")?);
        let favorites: Vec<_> = self
            .emoji_habits
            .favorites(now)
            .into_iter()
            .filter_map(get)
            .collect();
        let names: Vec<_> = favorites.iter().map(|e| e.as_str()).collect();
        let mut others = emoji::find(query, MAX_LISTED, &names);
        let mut picks = if query.is_empty() {
            favorites
        } else {
            self.emoji_habits
                .picks(query, now)
                .into_iter()
                .filter_map(|(id, fit)| Some((get(id)?, fit)))
                // A longer query may be about something else.
                .filter(|(emoji, fit)| *fit != Fit::Beyond || emoji::is_match(query, emoji))
                .map(|(emoji, _)| emoji)
                .collect()
        };
        picks.truncate(EMOJI_PICKS);
        others.retain(|emoji| !picks.contains(emoji));
        let rows = |emoji: Vec<_>| emoji.into_iter().map(emoji_row).collect();
        let title = if picks.is_empty() { "" } else { "All emoji" };
        vec![
            section("Your picks", rows(picks)),
            section(title, rows(others)),
        ]
    }

    /// The keys in use for `hotkey`, if there are any.
    pub fn keys(&self, hotkey: Hotkey) -> Option<&Shortcut> {
        self.hotkeys[hotkey as usize].as_ref().map(|(keys, _)| keys)
    }

    /// What's wrong with the shortcuts, if another app has the ones the user wants.
    pub fn taken(&self) -> Option<String> {
        Hotkey::ALL.into_iter().find_map(|hotkey| {
            let wanted = hotkey.wanted(&self.shortcuts.keys);
            let instead = match self.keys(hotkey) {
                Some(keys) if *keys == wanted => return None,
                Some(keys) => format!("{} opens {}", keys::label(keys), hotkey.name()),
                None => format!("Pick another for {}", hotkey.name()),
            };
            let wanted = keys::label(&wanted);
            Some(format!("Another app has {wanted}. {instead}"))
        })
    }

    /// What to do instead of pressing new keys for `hotkey`.
    fn key_choices(&self, hotkey: Hotkey) -> Vec<Row> {
        let [default, _] = hotkey.defaults();
        let use_keys = |title: String, keys: &Shortcut| {
            let action = Action::UseKeys(hotkey, keys.clone());
            plain(&title, "", glyph::KEYBOARD, action)
        };
        let now = self.keys(hotkey);
        let keep = now.map(|keys| use_keys(format!("Keep {}", keys::label(keys)), keys));
        let reset = (now != Some(&default))
            .then(|| use_keys(format!("Go back to {}", keys::label(&default)), &default));
        keep.into_iter().chain(reset).collect()
    }

    /// Getting started: how the launcher behaves, and an agent for who has one.
    fn setup(&self, query: &str) -> Vec<Section> {
        let command = self.shortcuts.agent.as_ref().map(|a| a.command.as_str());
        let state = |is_used, is_there| match (is_used, is_there) {
            (true, _) => "In use",
            (_, true) => "",
            _ => "Not installed",
        };
        // One that's missing leads to where it's from.
        let agent = |name, sub, is_there, page: &str, wanted: Option<&str>| Row {
            tag: state(command == wanted && is_there, is_there).into(),
            ..plain(
                name,
                sub,
                glyph::CHAT,
                match is_there {
                    true => Action::UseAgent(wanted.map(String::from)),
                    false => Action::Web(page.into()),
                },
            )
        };
        let name = self.agent_name();
        let is_other = name.is_some() && command.is_some_and(|c| c != crate::agent::CODEX);
        let mut agents = vec![
            Row {
                tag: if name.is_none() { "In use" } else { "" }.into(),
                ..plain(
                    "No AI",
                    "Everything else works the same",
                    glyph::QUIT,
                    Action::UseAgent(Some(String::new())),
                )
            },
            agent(
                "Claude Code",
                "With your own Claude plan",
                self.has_claude,
                "https://claude.com/claude-code",
                None,
            ),
            agent(
                "Codex",
                "With your own ChatGPT plan",
                self.has_codex,
                "https://developers.openai.com/codex/cli",
                Some(crate::agent::CODEX),
            ),
            Row {
                tag: match is_other {
                    true => format!("{}, in use", name.as_deref().unwrap_or_default()),
                    false => String::new(),
                },
                ..plain(
                    "Another agent…",
                    "Any command that answers questions",
                    glyph::TERMINAL,
                    Action::Show(Mode::Prompt(Prompt::Agent)),
                )
            },
        ];
        if name.is_some() {
            agents.push(teach());
        }
        let keys = |hotkey| self.keys(hotkey).map(keys::label);
        let shortcut = |hotkey: Hotkey| Row {
            tag: keys(hotkey).unwrap_or_else(|| "None".into()),
            ..plain(
                &format!("Shortcut for {}", hotkey.name()),
                "",
                glyph::KEYBOARD,
                Action::Show(Mode::Keys(hotkey)),
            )
        };
        let opens = keys(Hotkey::Open).map(|keys| format!("{keys} opens it from anywhere"));
        let launcher = vec![
            plain(
                "Start using Figaro",
                opens.as_deref().unwrap_or("Pick a shortcut for it first"),
                glyph::SEARCH,
                Action::Show(Mode::Root),
            ),
            Row {
                tag: if self.has_autostart { "On" } else { "Off" }.into(),
                ..plain(
                    "Start at sign-in",
                    "",
                    glyph::POWER,
                    Action::Autostart(!self.has_autostart),
                )
            },
            shortcut(Hotkey::Open),
            shortcut(Hotkey::Emoji),
            plain(
                "Choose a look",
                "Themes, colors, animated backgrounds",
                glyph::COLOR,
                Action::Show(Mode::Customize),
            ),
        ];
        let matching = |rows: Vec<Row>| {
            let is_hit = |r: &Row| r.title.to_lowercase().contains(query);
            rows.into_iter().filter(is_hit).collect()
        };
        vec![
            section("Get started", matching(launcher)),
            section("AI agent, if you have one", matching(agents)),
        ]
    }

    /// How well `query` matches an app or command's `name`, by `matcher`. An alias beats
    /// everything.
    fn rate(&self, query: &str, name: &str, matcher: Matcher) -> Option<i32> {
        if self.shortcuts.is_alias(query, name) {
            return Some(2000);
        }
        matcher(query, &name.to_lowercase())
    }

    /// Every command, quicklink and settings page.
    fn commands(&self) -> Vec<Row> {
        let mut all = commands(self.agent_name().as_deref());
        all.extend(self.shortcuts.links.iter().map(link));
        all.extend(settings::PAGES.iter().map(|(name, page)| {
            let page = Action::Web(format!("ms-settings:{page}"));
            plain(name, "Windows settings", glyph::SETTINGS, page)
        }));
        if self.mistake.is_some() {
            all.push(edit_shortcuts());
        }
        all
    }

    /// The best commands, quicklinks and settings pages for `query`.
    fn command_hits(&self, query: &str, matcher: Matcher) -> Vec<Row> {
        let all = self.commands();
        let hits = best(&all, MAX_HITS, |r| self.rate(query, &r.title, matcher));
        hits.into_iter().cloned().collect()
    }

    /// Ways to send `query` elsewhere.
    fn ask(&self, query: &str) -> Vec<Row> {
        ask(query, self.agent_name().as_deref())
    }

    /// What the agent in use is called. Without one, nothing that needs AI is shown.
    fn agent_name(&self) -> Option<String> {
        self.shortcuts.agent_name(self.has_claude)
    }

    /// The quicklink that `query` starts with the key of, searching for the rest.
    fn link_search(&self, query: &str) -> Vec<Row> {
        let found = query.split_once(' ').and_then(|(key, rest)| {
            let mut links = self.shortcuts.links.iter().filter(|l| l.is_search());
            let link = links.find(|l| l.key.eq_ignore_ascii_case(key))?;
            let target = Action::Web(link.target(rest.trim()));
            Some(plain(&link.name, rest.trim(), glyph::LINK, target))
        });
        found.into_iter().collect()
    }

    /// The best `limit` snippets for `query`, or all of them for an empty one.
    fn snippets(&self, query: &str, limit: usize) -> Vec<Row> {
        let hits = best(&self.shortcuts.snippets, limit, |s| {
            if query.is_empty() {
                return Some(0);
            }
            score(query, &s.name.to_lowercase())
        });
        hits.into_iter()
            .map(|s| {
                let text = Content::from(s.text.as_str());
                let line = s.text.lines().next().unwrap_or_default();
                Row {
                    other: Some(Action::Copy(text.clone())),
                    ..plain(&s.name, line, glyph::NOTE, Action::Paste(text))
                }
            })
            .collect()
    }

    /// Running programs that match `query`.
    fn programs(&self, query: &str) -> Vec<Row> {
        let hits = self.programs.iter();
        hits.filter(|p| p.name.to_lowercase().contains(query))
            .map(|p| {
                let name = p.name.strip_suffix(".exe").unwrap_or(&p.name);
                let count = match p.ids.len() {
                    1 => String::new(),
                    n => format!("{n} processes"),
                };
                let question = format!("Stop {name}? Anything unsaved in it is lost");
                Row {
                    tag: crate::files::size(p.memory),
                    icon: Icon::Process(name.into()),
                    ..plain(
                        name,
                        &count,
                        glyph::APPS,
                        confirm(question, Action::Stop(p.name.clone(), p.ids.clone())),
                    )
                }
            })
            .collect()
    }

    /// Apps found to install, after a row that looks for `query`.
    fn install(&self, query: &str) -> Vec<Section> {
        let mut search = Vec::new();
        if !query.is_empty() && query != self.searched {
            let title = format!("Search for “{query}”");
            let find = Action::FindPackages(query.into());
            search.push(plain(&title, "winget", glyph::SEARCH, find));
        }
        let found = self.packages.iter().map(|p| Row {
            tag: p.version.clone(),
            ..plain(
                &p.name,
                &p.id,
                glyph::DOWNLOAD,
                Action::Terminal(p.install(), crate::files::home()),
            )
        });
        vec![
            section("", search),
            section("Enter installs it in a terminal", found.collect()),
        ]
    }

    /// Installed apps that match `query`.
    fn uninstall(&self, query: &str) -> Vec<Row> {
        let hits = self.packages.iter();
        hits.filter(|p| p.name.to_lowercase().contains(query))
            .map(|p| {
                let remove = Action::Terminal(p.uninstall(), crate::files::home());
                let ask = confirm(format!("Uninstall {}?", p.name), remove);
                Row {
                    tag: p.version.clone(),
                    ..plain(&p.name, "", glyph::DELETE, ask)
                }
            })
            .collect()
    }

    /// Workspaces that match `query`: to go to, or to move a window to.
    fn workspaces(&self, query: &str, moved: Option<Option<u64>>) -> Vec<Row> {
        let active = || {
            let monitors = self.snapshot.iter().flat_map(|s| &s.monitors);
            monitors.flat_map(|m| &m.workspaces)
        };
        let row = |(name, label): &(String, String)| {
            let count = active()
                .find(|w| w.name == *name)
                .map_or(0, |w| w.windows.len());
            let sub = match count {
                0 => String::new(),
                1 => "1 window".into(),
                n => format!("{n} windows"),
            };
            let action = match moved {
                Some(window) => Action::Wm(format!("move --workspace {name}"), window),
                None => Action::Wm(format!("focus --workspace {name}"), None),
            };
            plain(label, &sub, glyph::LAYOUT, action)
        };
        let mut all = self.workspaces.clone();
        // Without a readable config there are still the ones in use.
        for workspace in active() {
            if !all.iter().any(|(name, _)| *name == workspace.name) {
                all.push((workspace.name.clone(), workspace.label().into()));
            }
        }
        // GlazeWM splits commands at spaces, so it can't be told such a name.
        all.retain(|(name, _)| !name.contains(' '));
        if query.is_empty() {
            return all.iter().map(row).collect();
        }
        let hits = best(&all, MAX_LISTED, |(_, label)| {
            score(query, &label.to_lowercase())
        });
        hits.into_iter().map(row).collect()
    }

    /// Folders that match `query`, to move `path` into.
    fn folders(&self, query: &str, path: &Path) -> Vec<Row> {
        let is_target = |f: &&Entry| {
            f.is_dir && !f.path.starts_with(path) && Some(f.path.as_path()) != path.parent()
        };
        let folders: Vec<&Entry> = self.files.iter().filter(is_target).collect();
        let hits = best(&folders, 50, |f| {
            if query.is_empty() {
                return Some(0);
            }
            score(query, &f.search)
        });
        hits.into_iter()
            .map(|f| {
                let into = Action::Move(path.into(), f.path.clone());
                Row {
                    action: into,
                    other: None,
                    ..file(f, true)
                }
            })
            .collect()
    }

    /// Everything that can be done with `row`, which `mode` shows.
    pub fn menu(&self, row: &Row, mode: &Mode) -> Vec<Row> {
        let item = |icon, action: Action| plain(action.label(), "", icon, action);
        let mut menu = vec![item(glyph::APPS, row.action.clone())];
        if let Some(other) = &row.other {
            menu.push(match other {
                Action::Launch(_) => plain("New window", "", glyph::APPS, other.clone()),
                _ => item(glyph::APPS, other.clone()),
            });
        }
        match &row.action {
            Action::Browse(path) | Action::Open(path) => {
                let folder = match &row.action {
                    Action::Browse(_) => path.clone(),
                    _ => path.parent().map(PathBuf::from).unwrap_or_default(),
                };
                let text = path.to_string_lossy();
                let copy = Action::Copy((&*text).into());
                let rename = Action::Show(Mode::Prompt(Prompt::Rename(path.clone())));
                let into = Action::Show(Mode::MoveFile(path.clone()));
                menu.extend([
                    plain("Copy path", "", glyph::COPY, copy),
                    plain("Rename…", "", glyph::RENAME, rename),
                    plain("Move to…", "", glyph::MOVE, into),
                    plain(
                        "Open in terminal",
                        "",
                        glyph::TERMINAL,
                        Action::Terminal(String::new(), folder),
                    ),
                    item(glyph::DELETE, Action::Recycle(path.clone())),
                ]);
            }
            Action::Focus(window) => {
                let to = Action::Show(Mode::MoveWindow(Some(*window)));
                menu.extend([
                    plain("Move to workspace…", "", glyph::LAYOUT, to),
                    item(glyph::QUIT, Action::Close(*window)),
                ]);
            }
            Action::Paste(content) if *mode == Mode::Clipboard => {
                let is_pinned = self
                    .clips
                    .iter()
                    .any(|c| c.content == *content && c.is_pinned);
                menu.push(item(glyph::PIN, Action::Pin(content.clone(), !is_pinned)));
                if let Content::Text(text) = content {
                    let name = Action::Show(Mode::Prompt(Prompt::Snippet(text.to_string())));
                    menu.push(plain("Save as snippet…", "", glyph::NOTE, name));
                }
                menu.push(item(glyph::DELETE, Action::Forget(content.clone())));
            }
            Action::Wear(look)
                if *mode == Mode::Choose(Setting::Theme)
                    && self.library.looks.iter().any(|l| l.name == look.name) =>
            {
                menu.push(item(glyph::DELETE, Action::ForgetLook(look.name.clone())));
            }
            _ => {}
        }
        let is_app = matches!(row.icon, Icon::App(_));
        if is_app || self.commands().iter().any(|c| c.title == row.title) {
            let alias = Action::Show(Mode::Prompt(Prompt::Alias(row.title.clone())));
            menu.push(plain("Set alias…", "", glyph::RENAME, alias));
        }
        if is_app {
            let find = Action::FindInstalled(row.title.clone());
            menu.push(plain("Uninstall…", "", glyph::DELETE, find));
        }
        if let Some(id) = row
            .id()
            .filter(|id| self.habits.knows(id) || self.emoji_habits.knows(id))
        {
            menu.push(item(glyph::QUIT, Action::Unlearn(id)));
        }
        menu
    }

    /// Everything about the look, and ways to get another.
    fn customize(&self, query: &str) -> Vec<Section> {
        let agent = self.agent_name();
        let mut looks = vec![
            plain("Surprise me", "", glyph::EMOJI, Action::Surprise),
            plain(
                "Match my wallpaper",
                "Takes its colors",
                glyph::PICTURE,
                Action::MatchWallpaper,
            ),
        ];
        if let Some(agent) = &agent {
            let sub = format!("{agent} designs it, with its own animated background if need be");
            let design = Action::Show(Mode::Prompt(Prompt::Design));
            looks.insert(0, plain("Describe a look…", &sub, glyph::CHAT, design));
        }
        // Copied by a friend, or from another PC.
        if let Some(Content::Text(text)) = self.clips.first().map(|clip| &clip.content)
            && let Ok(look) = Look::parse_shared(text)
            && look != self.look
        {
            let title = format!("Use the copied look “{}”", look.name);
            looks.push(plain(&title, "", glyph::COPY, Action::Wear(look.into())));
        }
        if self.has_older_look {
            looks.push(plain(
                "Undo the last change",
                "",
                glyph::UNDO,
                Action::UndoLook,
            ));
        }
        if self.look != Look::default() {
            looks.push(plain(
                "Reset the look",
                "Back to the original. Saved looks stay",
                glyph::UNDO,
                Action::Wear(Look::default().into()),
            ));
        }
        let settings = Setting::ALL.into_iter().map(|setting| Row {
            tag: setting.value(&self.look, &self.library),
            icon: match setting {
                Setting::Theme | Setting::Colors => Icon::Swatches(self.look.colors.clone()),
                Setting::Background => Icon::Swatch(self.look.background.0),
                Setting::Accent if let Some(accent) = self.look.accent => Icon::Swatch(accent.0),
                _ => Icon::Glyph(glyph::SETTINGS),
            },
            ..plain(
                setting.name(),
                "",
                glyph::SETTINGS,
                Action::Show(Mode::Choose(setting)),
            )
        });
        let mut keep = vec![plain(
            "Save this look…",
            "",
            glyph::PIN,
            Action::Show(Mode::Prompt(Prompt::Look)),
        )];
        if let Ok(text) = self.look.write() {
            let copy = Action::Copy(text.as_str().into());
            keep.push(plain(
                "Copy this look",
                "As text, to share",
                glyph::COPY,
                copy,
            ));
        }
        if agent.is_some() {
            keep.push(teach());
        }
        let sections = [
            ("New look", looks),
            ("This look", settings.collect()),
            ("Keep", keep),
        ];
        let is_hit = |row: &Row| row.title.to_lowercase().contains(query);
        sections
            .into_iter()
            .map(|(title, rows)| section(title, rows.into_iter().filter(is_hit).collect()))
            .filter(|section| !section.rows.is_empty())
            .collect()
    }

    /// What `setting` can be, matching `query`.
    fn choices(&self, setting: Setting, query: &str) -> Vec<Row> {
        let row = |title: &str, look: Look| Row {
            icon: match setting {
                Setting::Theme | Setting::Colors => Icon::Swatches(look.colors.clone()),
                Setting::Background => Icon::Swatch(look.background.0),
                Setting::Accent if let Some(accent) = look.accent => Icon::Swatch(accent.0),
                Setting::Picture => Icon::Glyph(glyph::PICTURE),
                _ => Icon::Glyph(glyph::SETTINGS),
            },
            tag: if look == self.look {
                "In use".into()
            } else {
                String::new()
            },
            ..plain(title, "", glyph::SETTINGS, Action::Wear(look.into()))
        };
        let lower = query.to_lowercase();
        let mut rows: Vec<Row> = setting
            .choices(&self.look, &self.library)
            .into_iter()
            .filter(|(name, _)| name.to_lowercase().contains(&lower))
            .map(|(name, look)| row(&name, look))
            .collect();
        if let Some(look) = setting.typed(&self.look, query) {
            rows.insert(0, row(&format!("Use {query}"), look));
        }
        if setting == Setting::Picture {
            let with = |picture: Option<PathBuf>| Look {
                scene: Scene::Picture,
                picture,
                ..self.look.clone()
            };
            if "desktop wallpaper".contains(&lower) {
                rows.push(row("Desktop wallpaper", with(None)));
            }
            let pictures: Vec<&Entry> = self
                .files
                .iter()
                .filter(|f| !f.is_dir && ENDINGS.iter().any(|end| f.search.ends_with(end)))
                .collect();
            let hits = best(&pictures, MAX_LISTED, |f| {
                if lower.is_empty() {
                    Some(0)
                } else {
                    score(&lower, &f.search)
                }
            });
            rows.extend(hits.into_iter().map(|f| Row {
                sub: f.path.parent().map(crumb).unwrap_or_default(),
                ..row(&f.name, with(Some(f.path.clone())))
            }));
        }
        rows
    }

    /// The best apps for `query`, preferring open and recently used ones among similar names.
    fn app_hits(&self, query: &str, matcher: Matcher) -> Vec<Row> {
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
            Some(self.rate(query, &app.name, matcher)? + recent + open)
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

    /// Copies that have every word of `query`, pinned ones first.
    fn clipboard(&self, query: &str) -> Vec<Section> {
        let has = |clip: &&Clip| {
            query
                .split_whitespace()
                .all(|word| clip.search.contains(word))
        };
        let (pinned, recent): (Vec<_>, Vec<_>) = self
            .clips
            .iter()
            .filter(has)
            .partition(|clip| clip.is_pinned);
        let title = if pinned.is_empty() { "" } else { "Recent" };
        vec![
            section("Pinned", pinned.into_iter().map(clip).collect()),
            section(title, recent.into_iter().map(clip).collect()),
        ]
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
pub fn section(title: &str, rows: Vec<Row>) -> Section {
    Section {
        title: title.into(),
        rows,
    }
}

/// A row without a tag or second action.
pub fn plain(title: &str, sub: &str, icon: char, action: Action) -> Row {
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
fn commands(agent: Option<&str>) -> Vec<Row> {
    let mut commands = vec![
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
            Action::Show(Mode::Windows),
        ),
        plain(
            "Clipboard history",
            "Text and images you copied",
            glyph::COPY,
            Action::Show(Mode::Clipboard),
        ),
        plain(
            "Take screenshot",
            "Copies it and saves it in Pictures",
            glyph::CAMERA,
            Action::Screenshot,
        ),
        plain(
            "Customize Figaro",
            "Themes, animated backgrounds, colors, fonts",
            glyph::COLOR,
            Action::Show(Mode::Customize),
        ),
        plain(
            "Set up Figaro",
            "Shortcuts, start at sign-in, your look, an AI agent if you want one",
            glyph::SETTINGS,
            Action::Show(Mode::Setup),
        ),
        plain(
            "Change shortcuts",
            "The keys that open Figaro and emoji",
            glyph::KEYBOARD,
            Action::Show(Mode::Setup),
        ),
        plain(
            "Snippets",
            "Text you saved to paste",
            glyph::NOTE,
            Action::Show(Mode::Snippets),
        ),
        plain(
            "Emoji",
            "Find one to paste",
            glyph::EMOJI,
            Action::Show(Mode::Emoji),
        ),
        plain(
            "Pick a color",
            "From anywhere on the screen",
            glyph::COLOR,
            Action::PickColor,
        ),
        plain(
            "Install an app",
            "With winget",
            glyph::DOWNLOAD,
            Action::Show(Mode::Install),
        ),
        plain(
            "Uninstall an app",
            "",
            glyph::DELETE,
            Action::Show(Mode::Uninstall),
        ),
        plain(
            "Stop a program",
            "Kills it, for when it hangs",
            glyph::QUIT,
            Action::Show(Mode::Programs),
        ),
        edit_shortcuts(),
        plain(
            "Forget copied items",
            "Clears the clipboard history, except pinned",
            glyph::DELETE,
            confirm(
                "Forget every copy that isn't pinned?".into(),
                Action::ForgetAll,
            ),
        ),
        window(
            "Move window to workspace",
            Action::Show(Mode::MoveWindow(None)),
        ),
        window("Go to workspace", Action::Show(Mode::Workspaces)),
        wm("Float or tile window", "toggle-floating --centered"),
        wm("Fullscreen window", "toggle-fullscreen"),
        wm("Minimize window", "toggle-minimized"),
        wm("Close window", "close"),
        wm("Tiles layout", "set-tiling-layout tiles"),
        wm("Accordion layout", "set-tiling-layout accordion"),
        wm("Switch tiling direction", "toggle-tiling-direction"),
        wm("Reload GlazeWM config", "wm-reload-config"),
        wm("Redraw windows", "wm-redraw"),
        wm("Pause or resume GlazeWM", "wm-toggle-pause"),
        plain("Lock screen", "", glyph::LOCK, Action::Lock),
        plain("Sleep", "Puts the PC to sleep", glyph::SLEEP, Action::Sleep),
        power("Restart", "Restart now? Open apps are closed", "/r /t 0"),
        power(
            "Shut down",
            "Shut down now? Open apps are closed",
            "/s /t 0",
        ),
        power("Sign out", "Sign out now? Open apps are closed", "/l"),
        plain(
            "Empty Recycle Bin",
            "Windows asks first",
            glyph::DELETE,
            Action::EmptyBin,
        ),
        plain(
            "Quit Figaro",
            "Closes the launcher until you start it again",
            glyph::QUIT,
            Action::Quit,
        ),
    ];
    if let Some(agent) = agent {
        let chat = Action::Show(Mode::Chat);
        let ask = plain(&format!("Ask {agent}"), "Answers here", glyph::CHAT, chat);
        commands.insert(4, ask);
    }
    commands
}

/// A command about windows.
fn window(title: &str, action: Action) -> Row {
    plain(title, "GlazeWM", glyph::LAYOUT, action)
}

/// A GlazeWM command for the focused window or workspace.
fn wm(title: &str, command: &str) -> Row {
    window(title, Action::Wm(command.into(), None))
}

/// A way to end the session, which asks first.
fn power(title: &str, question: &str, args: &'static str) -> Row {
    let action = confirm(question.into(), Action::Power(args));
    plain(title, "", glyph::POWER, action)
}

/// Opens the user's shortcuts file.
fn edit_shortcuts() -> Row {
    plain(
        "Edit shortcuts",
        "Quicklinks, aliases and snippets",
        glyph::LINK,
        Action::Open(crate::shortcuts_file()),
    )
}

/// Asks `question` before doing `action`.
fn confirm(question: String, action: Action) -> Action {
    Action::Show(Mode::Confirm(question, action.into()))
}

/// A quicklink's row. One that searches first asks what for.
fn link(link: &Link) -> Row {
    let (sub, action) = if link.is_search() {
        let start = format!("{} ", link.key);
        (format!("Type {start}and what to find"), Action::Type(start))
    } else {
        ("Quicklink".into(), Action::Web(link.open.clone()))
    };
    plain(&link.name, &sub, glyph::LINK, action)
}

/// A row that pastes `emoji`.
fn emoji_row(emoji: &'static emojis::Emoji) -> Row {
    let text = Content::from(emoji.as_str());
    Row {
        icon: Icon::Emoji(emoji.as_str()),
        other: Some(Action::Copy(text.clone())),
        ..plain(emoji.name(), "", glyph::EMOJI, Action::Paste(text))
    }
}

/// Ways to write a colour.
fn colors(color: u32) -> Vec<Row> {
    [color::hex(color), color::rgb(color), color::hsl(color)]
        .iter()
        .map(|text| Row {
            icon: Icon::Swatch(color),
            ..plain(text, "", glyph::COLOR, Action::Copy(text.as_str().into()))
        })
        .collect()
}

/// What `text` does once it's typed for `prompt`.
fn prompted(prompt: &Prompt, text: &str) -> Vec<Row> {
    if text.is_empty() {
        return Vec::new();
    }
    let row = match prompt {
        Prompt::Rename(path) => {
            let title = format!("Rename to “{text}”");
            let action = Action::Rename(path.clone(), text.into());
            plain(&title, &crumb(path), glyph::RENAME, action)
        }
        Prompt::Alias(name) => {
            let title = format!("“{text}” finds {name}");
            let action = Action::SaveAlias(name.clone(), text.into());
            plain(&title, "", glyph::RENAME, action)
        }
        Prompt::Snippet(snippet) => {
            let title = format!("Save as “{text}”");
            let line = snippet.lines().next().unwrap_or_default();
            let action = Action::SaveSnippet(text.into(), snippet.clone());
            plain(&title, line, glyph::NOTE, action)
        }
        Prompt::Look => {
            let title = format!("Save as “{text}”");
            plain(&title, "", glyph::PIN, Action::SaveLook(text.into()))
        }
        Prompt::Agent => {
            let title = format!("Use “{text}”");
            let sub = "It runs with your permissions";
            plain(
                &title,
                sub,
                glyph::TERMINAL,
                Action::UseAgent(Some(text.into())),
            )
        }
        Prompt::Design => {
            let title = format!("Design “{text}”");
            plain(
                &title,
                "Takes a minute or so",
                glyph::CHAT,
                Action::Design(text.into()),
            )
        }
    };
    vec![row]
}

/// Teaches agents to customize the launcher.
fn teach() -> Row {
    plain(
        "Teach my agents to customize Figaro",
        "Adds a skill to Claude Code, Codex and others on this PC",
        glyph::DOWNLOAD,
        Action::TeachAgents,
    )
}

/// Ways to send `query` elsewhere.
fn ask(query: &str, agent: Option<&str>) -> Vec<Row> {
    let ask = agent.map(|agent| {
        let title = format!("Ask {agent}");
        plain(
            &title,
            "Answers here",
            glyph::CHAT,
            Action::Ask(query.into()),
        )
    });
    let search = Action::Web(format!("{SEARCH}{}", encode(query)));
    let search = plain("Search the web", "Google", glyph::WEB, search);
    ask.into_iter().chain([search]).collect()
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
    use crate::glazewm::fake::{monitor, window, workspace};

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
                entry(r"Documents\glimmer\CLAUDE.md", false),
                entry(r"Documents\glimmer", true),
            ],
            snapshot: Some(Snapshot::from_monitors(&monitors.into())),
            has_claude: true,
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
                (
                    "Commands",
                    vec![
                        "Close window",
                        "Clipboard history",
                        "Ask Claude",
                        "Empty Recycle Bin"
                    ]
                ),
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
            "lock",
            "data",
            "sleep",
            "set",
            "clip",
            "calude",
            "blue",
            "wifi",
            "resolution",
            "restart",
            "float",
            "uninstall",
            "chrme",
            "dark",
            "volume",
            "update",
        ] {
            let start = std::time::Instant::now();
            let sections = sources.sections(&Mode::Root, query, None);
            println!("{query} ({:?}): {:?}", start.elapsed(), titles(&sections));
        }
    }

    /// The first row for `query` in `mode`.
    fn first(sources: &Sources, mode: &Mode, query: &str) -> Row {
        sources.sections(mode, query, None)[0].rows[0].clone()
    }

    #[test]
    fn shortcuts_and_mistyped_names_are_found() {
        let mut sources = sources();
        let text = |s: &str| s.to_string();
        sources.shortcuts = Shortcuts {
            links: vec![Link {
                key: text("gh"),
                name: text("GitHub"),
                open: text("https://github.com/search?q={query}"),
            }],
            aliases: vec![crate::shortcuts::Alias {
                key: text("c"),
                name: text("Sleep"),
            }],
            snippets: vec![crate::shortcuts::Snippet {
                name: text("Sign-off"),
                text: text("Best"),
            }],
            agent: None,
            ..Default::default()
        };
        let root = |query| first(&sources, &Mode::Root, query);
        assert_eq!(
            root("gh rune ui").action,
            Action::Web("https://github.com/search?q=rune%20ui".into())
        );
        assert_eq!(root("github").action, Action::Type("gh ".into()));
        assert_eq!(root("c").title, "Sleep", "an alias beats apps");
        assert_eq!(root("calude").title, "Claude");
        assert_eq!(root("bluetooth").title, "Bluetooth and devices");
        assert_eq!(root("sign-off").action, Action::Paste("Best".into()));
        assert_eq!(
            root("> npm run dev").action,
            Action::Terminal("npm run dev".into(), crate::files::home())
        );
    }

    #[test]
    fn a_pick_comes_first_the_next_time() {
        let mut sources = sources();
        let sections = sources.sections(&Mode::Root, "cl", None);
        let rows: Vec<Row> = sections.into_iter().flat_map(|s| s.rows).collect();
        let now = jiff::Timestamp::now().as_second();
        // From the very bottom, too.
        for wanted in rows.iter().rev() {
            let id = wanted.id().unwrap();
            for _ in 0..3 {
                sources.habits.learn("cl", &id, now);
            }
            let sections = sources.sections(&Mode::Root, "cl", None);
            assert_eq!(sections[0].rows[0], *wanted);
            let all = sections.iter().flat_map(|s| &s.rows);
            let same: Vec<_> = all.filter(|r| r.id() == wanted.id()).collect();
            assert_eq!(same.len(), 1, "{same:?}");
            sources.habits.forget(&id);
        }
        let first = |sources: &Sources, query| first(sources, &Mode::Root, query).title;
        sources.habits.learn("cl", "app:gone", now);
        assert_eq!(first(&sources, "cl"), "Claude", "what's gone is skipped");
        sources.habits.learn("clipchamp", "command:Sleep", now);
        assert_eq!(first(&sources, "clipc"), "Sleep");
        assert_eq!(
            first(&sources, "clipchamp video"),
            "Ask Claude",
            "that's something else"
        );
    }

    #[test]
    fn nothing_mentions_ai_without_an_agent() {
        let mut sources = sources();
        let count = |sources: &Sources| {
            let all = [
                (Mode::Root, "cl"),
                (Mode::Root, "ask"),
                (Mode::Root, "2+2"),
                (Mode::Customize, ""),
            ];
            let rows = all
                .iter()
                .flat_map(|(mode, query)| sources.sections(mode, query, None))
                .flat_map(|s| s.rows);
            let words = ["Ask ", "Claude Code", "Describe", "agents"];
            rows.filter(|r| {
                words
                    .iter()
                    .any(|w| r.title.contains(w) || r.sub.contains(w))
            })
            .count()
        };
        assert!(count(&sources) >= 5);
        sources.has_claude = false;
        assert_eq!(count(&sources), 0, "none installed");
        sources.has_claude = true;
        sources.shortcuts.agent = Some(crate::shortcuts::Agent {
            command: String::new(),
        });
        assert_eq!(count(&sources), 0, "turned off");
    }

    #[test]
    fn windows_move_to_any_workspace() {
        let mut sources = sources();
        sources.workspaces = vec![
            ("Main".into(), "Home".into()),
            ("7".into(), "7".into()),
            ("My games".into(), "Games".into()),
        ];
        let rows = sources.sections(&Mode::MoveWindow(Some(2)), "", None);
        assert_eq!(titles(&rows)[0].1, ["Home", "7", "Dev-stuffs"]);
        assert_eq!(rows[0].rows[0].sub, "1 window");
        assert_eq!(
            rows[0].rows[1].action,
            Action::Wm("move --workspace 7".into(), Some(2))
        );
        assert_eq!(
            first(&sources, &Mode::Workspaces, "dev").action,
            Action::Wm("focus --workspace Dev-stuffs".into(), None)
        );
    }

    #[test]
    fn anything_that_loses_work_asks_first() {
        let mut sources = sources();
        let file = Program {
            name: "a.exe".into(),
            ids: vec![7],
            memory: 1,
        };
        sources.programs = vec![file];
        let asks = |row: Row| matches!(row.action, Action::Show(Mode::Confirm(..)));
        for query in ["restart", "shut down", "sign out", "forget"] {
            assert!(asks(first(&sources, &Mode::Root, query)), "{query}");
        }
        assert!(asks(first(&sources, &Mode::Programs, "a")));
    }

    #[test]
    fn a_folder_never_moves_into_itself() {
        let sources = sources();
        let folder = sources.files[1].path.clone();
        assert!(
            sources
                .sections(&Mode::MoveFile(folder), "", None)
                .is_empty()
        );
    }

    #[test]
    fn emoji_are_found_by_name_and_code() {
        let sources = Sources::default();
        let found = |query| first(&sources, &Mode::Emoji, query).icon;
        assert_eq!(found("fire"), Icon::Emoji("🔥"));
        assert_eq!(found("thumbs up"), Icon::Emoji("👍"));
        assert_eq!(found("tada"), Icon::Emoji("🎉"));
    }

    #[test]
    fn picked_emoji_come_first_the_next_time() {
        let mut sources = Sources::default();
        let now = jiff::Timestamp::now().as_second();
        for (query, emoji) in [("happy", "😂"), ("", "😂"), ("", "👍")] {
            let id = format!("emoji:{emoji}");
            sources.emoji_habits.learn(query, &id, now);
        }
        let shown = |query| -> Vec<(String, Vec<Icon>)> {
            let sections = sources.sections(&Mode::Emoji, query, None);
            let icons = |s: Section| (s.title, s.rows.into_iter().map(|r| r.icon).collect());
            sections.into_iter().map(icons).collect()
        };
        for query in ["happy", "hap", "hapyp", "happy face"] {
            let found = shown(query);
            assert_eq!(found[0], ("Your picks".into(), vec![Icon::Emoji("😂")]));
            assert!(!found[1].1.contains(&Icon::Emoji("😂")), "{query}");
        }
        let birthday = shown("happy birthday");
        assert_eq!(birthday[0].0, "", "that's something else");
        assert_eq!(shown("")[0].1.len(), 2);
        // Used for something else, but it means this too.
        assert_eq!(shown("lol")[0].1[0], Icon::Emoji("😂"));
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
            crumb(&home.join(r"Documents\glimmer")),
            "Documents › glimmer"
        );
        assert_eq!(crumb(&home.join(r"a\b\c\d")), "… › b › c › d");
        assert_eq!(crumb(Path::new(r"D:\Games")), "D: › Games");
    }
}
