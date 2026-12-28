//! The user's own quicklinks, aliases and snippets, kept in a file they can edit.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

/// The file's first contents.
const STARTER: &str = r#"# Glint's shortcuts. Changes apply the next time Glint opens.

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

# Who designs looks under "Customize Glint". Claude does unless this is set. The command gets
# the request on its input and prints its answer.
# [agent]
# command = "codex exec --skip-git-repo-check -"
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
}

impl Shortcuts {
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
        let file = dir.path().join("glint.toml");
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
}
