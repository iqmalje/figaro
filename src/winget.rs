//! Finding, installing and removing apps with winget, which ships with Windows.

use std::os::windows::process::CommandExt;
use std::process::Command;

use anyhow::{Context, Result, ensure};

/// Runs without opening a console window.
pub const NO_WINDOW: u32 = 0x0800_0000;

/// winget's exit code when nothing was found.
const NOTHING_FOUND: i32 = 0x8A15_0014_u32 as i32;

/// An app winget knows.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub name: String,
    pub id: String,
    pub version: String,
    /// `winget`, `msstore`, or empty for an app installed another way.
    pub source: String,
}

impl Package {
    /// The command that installs it. winget itself asks about licences.
    pub fn install(&self) -> String {
        let (id, source) = (quoted(&self.id), quoted(&self.source));
        format!("winget install --exact --id {id} --source {source}")
    }

    /// The command that removes it.
    pub fn uninstall(&self) -> String {
        format!("winget uninstall --exact --id {}", quoted(&self.id))
    }
}

/// `text` as one PowerShell argument. PowerShell also ends strings at curly quotes.
pub fn quoted(text: &str) -> String {
    let doubled = text.chars().fold(String::new(), |mut out, c| {
        if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') {
            out.push(c);
        }
        out.push(c);
        out
    });
    format!("'{doubled}'")
}

/// Apps to install for `query`. Takes a few seconds.
pub fn search(query: &str) -> Result<Vec<Package>> {
    run(&["search", "--query", query])
}

/// Every installed app. Takes a few seconds.
pub fn installed() -> Result<Vec<Package>> {
    run(&["list"])
}

/// Runs winget and reads the table it prints.
fn run(args: &[&str]) -> Result<Vec<Package>> {
    let output = Command::new("winget")
        .args(args)
        .arg("--disable-interactivity")
        .creation_flags(NO_WINDOW)
        .output()
        .context("winget isn't available")?;
    let text = String::from_utf8_lossy(&output.stdout);
    let code = output.status.code().unwrap_or_default();
    if code == NOTHING_FOUND {
        return Ok(Vec::new());
    }
    let last = text.lines().rfind(|l| !l.trim().is_empty());
    ensure!(code == 0, "winget: {}", last.unwrap_or("it stopped").trim());
    Ok(parse(&text))
}

/// Reads winget's table: a header, a line of dashes, then columns under the header's words.
fn parse(text: &str) -> Vec<Package> {
    // Progress is drawn over itself with carriage returns before the table.
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.rsplit('\r').next().unwrap_or(l))
        .collect();
    let is_rule = |l: &&str| l.len() > 10 && l.chars().all(|c| c == '-');
    let Some(rule) = lines.iter().position(is_rule).filter(|at| *at > 0) else {
        return Vec::new();
    };
    let header: Vec<char> = lines[rule - 1].chars().collect();
    // shortcut: a language whose column names have spaces would be read wrong, use winget's COM
    // API if that comes up.
    let starts: Vec<usize> = (0..header.len())
        .filter(|&i| header[i] != ' ' && (i == 0 || header[i - 1] == ' '))
        .collect();
    let read = |line: &&str| {
        let chars: Vec<char> = line.chars().collect();
        let cell = |n: usize| {
            let from = (*starts.get(n)?).min(chars.len());
            let to = starts.get(n + 1).map_or(chars.len(), |i| *i);
            let text: String = chars[from..to.clamp(from, chars.len())].iter().collect();
            Some(text.trim().to_string())
        };
        let package = Package {
            name: cell(0)?,
            id: cell(1)?,
            version: cell(2)?,
            source: cell(starts.len() - 1)?,
        };
        // A shortened id can't be used.
        let is_usable = !package.id.is_empty() && !package.id.ends_with('…');
        is_usable.then_some(package)
    };
    lines[rule + 1..].iter().filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_table() {
        let table = "   - \r   \\ \rName   Id           Version  Match    Source\r\n\
            --------------------------------------------\r\n\
            Zed    Zed.Zed      1.33.0            winget\r\n\
            Café … A.B          2        Tag: zed msstore\r\n\
            Long   Shortened.I… 2                 winget\r\n\
            Old    ARP\\X\r\n";
        let found = parse(table);
        let names: Vec<_> = found.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Zed", "Café …", "Old"]);
        assert_eq!((&*found[0].id, &*found[0].source), ("Zed.Zed", "winget"));
        assert_eq!((&*found[1].version, &*found[1].source), ("2", "msstore"));
        assert_eq!((&*found[2].id, &*found[2].source), ("ARP\\X", ""));
        assert_eq!(parse("No package found"), []);
        assert_eq!(quoted("it's"), "'it''s'");
    }
}
