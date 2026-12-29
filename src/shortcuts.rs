//! The user's own quicklinks, aliases and snippets, kept in a file they can edit.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use rune::Shortcut;
use serde::de::Error;
use serde::{Deserialize, Deserializer};

use crate::keys;

/// The file's first contents.
const STARTER: &str = r#"# Figaro's shortcuts. Changes apply the next time Figaro opens.

# Quicklinks: type the key, a space and what to look for, such as "gh rune".
# Without {query} it opens a page, file or folder.
[[link]]
key = "gh"
name = "GitHub"
open = "https://github.com/search?q={query}"

[[link]]
key = "yt"
name = "YouTube"
open = "https://www.youtube.com/results?search_query={query}"

[[link]]
key = "maps"
name = "Google Maps"
open = "https://www.google.com/maps/search/{query}"

# Aliases: typing the key puts the app or command with this name first.
# [[alias]]
# key = "z"
# name = "Zen"

# Snippets: text to paste. Use ''' around several lines.
# [[snippet]]
# name = "Email sign-off"
# text = "Best regards"

# Who answers questions and designs looks. Claude does unless this is set. The command gets the
# question on its input and prints its answer. An empty one turns off everything that needs AI.
# "Set up Figaro" fills this in.
# [agent]
# command = "codex exec --skip-git-repo-check --sandbox read-only -"

# The keys that work from any app. "Set up Figaro" fills these in.
# [keys]
# open = "alt+space"
# emoji = "alt+semicolon"
"#;

/// A place to open, or to search.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Link {
    pub key: String,
    pub name: String,
    pub open: String,
}

impl Link {
    /// Whether it searches for something, rather than only opening.
    pub fn is_search(&self) -> bool {
        self.open.contains("{query}")
    }

    /// Where it leads for `query`.
    pub fn target(&self, query: &str) -> String {
        let is_web = self.open.starts_with("http");
        let query = if is_web {
            crate::actions::encode(query)
        } else {
            query.to_string()
        };
        self.open.replace("{query}", &query)
    }
}

/// A short name for an app or command.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Alias {
    pub key: String,
    pub name: String,
}

/// Text to paste.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Snippet {
    pub name: String,
    pub text: String,
}

/// The user's own agent.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Agent {
    pub command: String,
}

/// The shortcuts that work from any app, where they aren't the default.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keys {
    #[serde(deserialize_with = "read_keys")]
    pub open: Option<Shortcut>,
    #[serde(deserialize_with = "read_keys")]
    pub emoji: Option<Shortcut>,
}

/// Reads one shortcut, such as "alt+space".
fn read_keys<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Shortcut>, D::Error> {
    let text = String::deserialize(from)?;
    let shortcut: Shortcut = text.parse().map_err(D::Error::custom)?;
    keys::check(&shortcut).map_err(D::Error::custom)?;
    Ok(Some(shortcut))
}

/// Everything in the file.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shortcuts {
    #[serde(rename = "link")]
    pub links: Vec<Link>,
    #[serde(rename = "alias")]
    pub aliases: Vec<Alias>,
    #[serde(rename = "snippet")]
    pub snippets: Vec<Snippet>,
    pub agent: Option<Agent>,
    pub keys: Keys,
}

impl Shortcuts {
    /// What the user's own agent is called, or `None` for one that's turned off.
    fn own_agent_name(agent: &Agent) -> Option<String> {
        // The program's name, without its folder and ending.
        let command = agent.command.trim();
        let program = match command.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next(),
            None => command.split_whitespace().next(),
        };
        let stem = Path::new(program.unwrap_or_default()).file_stem();
        let name = stem.unwrap_or_default().to_string_lossy();
        let mut letters = name.chars();
        let first = letters.next()?;
        Some(first.to_uppercase().chain(letters).collect())
    }

    /// What the agent in use is called, if there is one. Without a choice it's Claude, if this PC
    /// `has_claude`.
    pub fn agent_name(&self, has_claude: bool) -> Option<String> {
        match &self.agent {
            Some(agent) => Self::own_agent_name(agent),
            None => has_claude.then(|| "Claude".into()),
        }
    }

    /// Whether `query`, in lowercase, is an alias for `name`. The latest one for a key counts.
    pub fn is_alias(&self, query: &str, name: &str) -> bool {
        let alias = self
            .aliases
            .iter()
            .rev()
            .find(|a| a.key.to_lowercase() == query);
        alias.is_some_and(|a| a.name.eq_ignore_ascii_case(name))
    }
}

/// Reads the file, starting one if there is none.
pub fn load(file: &Path) -> Result<Shortcuts> {
    if !file.exists() {
        fs::write(file, STARTER).context("couldn't write it")?;
    }
    parse(&fs::read_to_string(file).context("couldn't read it")?)
}

/// Reads the file's text.
fn parse(text: &str) -> Result<Shortcuts> {
    toml::from_str(text).map_err(|e| {
        let line = e
            .span()
            .map(|at| text[..at.start].matches('\n').count() + 1);
        anyhow::anyhow!("line {}: {}", line.unwrap_or(1), e.message())
    })
}

/// Adds one `[[table]]` to the end of the file, leaving the rest as the user wrote it.
pub fn add(file: &Path, table: &str, fields: [(&str, &str); 2]) -> Result<()> {
    let entry = entry(table, fields);
    let mut file = OpenOptions::new().append(true).create(true).open(file)?;
    file.write_all(entry.as_bytes())?;
    Ok(())
}

/// Makes `command` the agent, nobody if it's empty, or Claude without one.
pub fn set_agent(file: &Path, command: Option<&str>) -> Result<()> {
    let agent = command.map(|command| Agent {
        command: command.into(),
    });
    let fields = [("command", command.map(String::from))];
    rewrite(file, "agent", &fields, |all| all.agent = agent)
}

/// Keeps the shortcuts that work from any app.
pub fn set_keys(file: &Path, keys: &Keys) -> Result<()> {
    let text = |keys: &Option<Shortcut>| keys.as_ref().map(Shortcut::to_string);
    let fields = [("open", text(&keys.open)), ("emoji", text(&keys.emoji))];
    rewrite(file, "keys", &fields, |all| all.keys = keys.clone())
}

/// Gives `[table]` these fields and leaves the rest of the file as it is. `change` does the same to
/// what the file means.
fn rewrite(
    file: &Path,
    table: &str,
    fields: &[(&str, Option<String>)],
    change: impl FnOnce(&mut Shortcuts),
) -> Result<()> {
    let old = fs::read_to_string(file).context("couldn't read it")?;
    let mut wanted = parse(&old)?;
    change(&mut wanted);
    let header = format!("[{table}]");
    let mut is_inside = false;
    let mut text = String::new();
    for line in old.split_inclusive('\n') {
        let start = line.trim_start();
        if start.starts_with('[') {
            is_inside = start.trim_end() == header;
        }
        let is_field = || {
            let name = start.split('=').next().unwrap_or_default().trim_end();
            fields.iter().any(|(field, _)| *field == name)
        };
        if !(is_inside && (start.starts_with('[') || is_field())) {
            text.push_str(line);
        }
    }
    let lines: String = fields
        .iter()
        .filter_map(|(name, value)| Some((name, value.clone()?)))
        .map(|(name, value)| format!("{name} = {}\n", toml::Value::String(value)))
        .collect();
    if !lines.is_empty() {
        text = format!("{}\n\n{header}\n{lines}", text.trim_end());
    }
    // It may be written in a way this doesn't know. Better to say so than to break it.
    let is_right = parse(&text).is_ok_and(|now| now == wanted);
    ensure!(is_right, "change {header} in figaro.toml yourself");
    fs::write(file, text).context("couldn't write it")
}

/// The text of one `[[table]]`.
fn entry(table: &str, fields: [(&str, &str); 2]) -> String {
    let lines = fields.map(|(key, value)| {
        // As a value, so quotes and line breaks are escaped.
        format!("{key} = {}\n", toml::Value::String(value.into()))
    });
    format!("\n[[{table}]]\n{}", lines.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_starter_works_and_grows() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("figaro.toml");
        let start = load(&file).unwrap();
        assert_eq!(start.links.len(), 3);
        assert_eq!(
            start.links[0].target("a b"),
            "https://github.com/search?q=a%20b"
        );

        let text = "say \"hi\"\r\n\tC:\\new '''\n";
        add(&file, "snippet", [("name", "Quote"), ("text", text)]).unwrap();
        for name in ["Zen", "Zed"] {
            add(&file, "alias", [("key", "Z"), ("name", name)]).unwrap();
        }
        let grown = load(&file).unwrap();
        assert_eq!(grown.links, start.links);
        assert_eq!(grown.snippets[0].text, text);
        assert!(grown.is_alias("z", "zed") && !grown.is_alias("z", "Zen"));
    }

    #[test]
    fn a_mistake_names_its_line() {
        let error = parse("[[alias]]\nkey = \"z\"\nname = Zen\n").unwrap_err();
        assert!(error.to_string().starts_with("line 3"), "{error}");
        assert!(parse("[[snipet]]\nname = \"a\"").is_err());
    }
    #[test]
    fn an_agent_is_linked_and_unlinked_without_touching_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("figaro.toml");
        let before = load(&file).unwrap();
        assert_eq!(before.agent_name(true).as_deref(), Some("Claude"));
        assert_eq!(before.agent_name(false), None);
        set_agent(&file, Some("")).unwrap();
        assert_eq!(load(&file).unwrap().agent_name(true), None, "turned off");
        for command in ["codex exec -", r#""C:\my tools\pi.cmd" --ask 'it'"#] {
            set_agent(&file, Some(command)).unwrap();
            assert_eq!(load(&file).unwrap().agent.unwrap().command, command);
        }
        add(&file, "alias", [("key", "z"), ("name", "Zen")]).unwrap();
        assert_eq!(load(&file).unwrap().agent_name(false).unwrap(), "Pi");
        set_agent(&file, None).unwrap();
        let after = load(&file).unwrap();
        assert_eq!((after.agent, after.aliases.len()), (None, 1));
        assert_eq!(after.links, before.links);
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with(STARTER.trim_end()), "{text}");

        // Written another way: left alone.
        let odd = "agent = { command = 'x' }\n";
        fs::write(&file, odd).unwrap();
        assert!(set_agent(&file, None).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), odd);
    }

    #[test]
    fn keys_are_kept_beside_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("figaro.toml");
        assert_eq!(load(&file).unwrap().keys, Keys::default());
        set_agent(&file, Some("pi")).unwrap();
        let mut keys = Keys::default();
        for (open, emoji) in [("ctrl+k", None), ("super+f1", Some("ctrl+alt+semicolon"))] {
            keys.open = Some(open.parse().unwrap());
            keys.emoji = emoji.map(|keys| keys.parse().unwrap());
            set_keys(&file, &keys).unwrap();
            assert_eq!(load(&file).unwrap().keys, keys);
        }
        set_agent(&file, None).unwrap();
        assert_eq!(load(&file).unwrap().keys, keys);
        set_keys(&file, &Keys::default()).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(text.trim_end(), STARTER.trim_end());

        for wrong in ["alt+nothing", "k", "ctrl+c", ""] {
            let error = parse(&format!("\n[keys]\nopen = '{wrong}'\n")).unwrap_err();
            assert!(error.to_string().starts_with("line 3"), "{error}");
        }
    }
}
