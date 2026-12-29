//! Looks designed by an agent from the user's words, and the skill that teaches agents how.
//!
//! What an agent answers is only read as a look and a background. Nothing it says is run.

use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::thread;

use anyhow::{Context, Result, anyhow, bail, ensure};

use crate::chat::{self, Chat};
use crate::look::{Look, Scene};
use crate::shader;
use crate::winget::NO_WINDOW;

const GUIDE: &str = include_str!("guide.md");
const SKILL: &str = include_str!("skill.md");

/// What to answer with, after the guide.
const REPLY: &str = "\
## Your answer

Use no tools and no files. Answer with only the whole look in one ```toml block, and if its scene \
is \"custom\", the shader in one ```wgsl block. No other words.";

/// How often an agent may fix what's wrong with its answer.
const TRIES: usize = 3;

/// Folders agents keep their skills under, in the user's profile.
const AGENTS: [(&str, &str); 4] = [
    ("Claude", ".claude"),
    ("Codex", ".codex"),
    ("Gemini", ".gemini"),
    ("others", ".agents"),
];

/// Has an agent change `look` as `request` says. `command` runs the user's own agent, which gets
/// the question on its input; without one it's Claude. A new background goes into `folder`.
pub fn design(request: &str, look: &Look, command: Option<&str>, folder: &Path) -> Result<Look> {
    let now = look.write()?;
    let mut question = format!(
        "{GUIDE}\n{REPLY}\n\n## The look now\n\n```toml\n{now}```\n\n## What the user wants\n\n{request}\n"
    );
    let mut tried = 0;
    loop {
        let answer = match command {
            Some(command) => run(command, &question, folder)?,
            None => ask_claude(&question)?,
        };
        tried += 1;
        match accept(&answer, folder) {
            Ok(look) => return Ok(look),
            Err(e) if tried == TRIES => return Err(e.context("it didn't make a working look")),
            Err(e) => {
                tracing::info!("an answer didn't work: {e:#}");
                question += &format!(
                    "\n## Your last answer\n\n{answer}\n\n## What's wrong with it\n\n{e:#}\n\nAnswer again, whole.\n"
                );
            }
        }
    }
}

/// Reads an answer, keeping its background if that works.
fn accept(answer: &str, folder: &Path) -> Result<Look> {
    let mut look = Look::parse_shared(block(answer, "toml").context("there's no ```toml block")?)?;
    if look.scene != Scene::Custom {
        look.shader = None;
        return Ok(look);
    }
    let source = block(answer, "wgsl");
    let Some(source) = source else {
        // It may have kept the background there was.
        let name = look.shader.as_deref().context("there's no ```wgsl block")?;
        shader::load(folder, name)?;
        return Ok(look);
    };
    fs::create_dir_all(folder)?;
    let name = free_name(folder, &look.name);
    let file = folder.join(&name);
    fs::write(&file, source)?;
    if let Err(e) = shader::load(folder, &name) {
        // It was only just made here.
        let _ = fs::remove_file(&file);
        return Err(e);
    }
    look.shader = Some(name);
    Ok(look)
}

/// A file name for a background, from its look's name, that isn't taken.
fn free_name(folder: &Path, name: &str) -> String {
    let words: Vec<String> = name
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(4)
        .map(String::from)
        .collect();
    let stem = if words.is_empty() {
        "background".into()
    } else {
        words.join("-")
    };
    let mut free = format!("{stem}{}", shader::ENDING);
    let mut count = 1;
    while folder.join(&free).exists() {
        count += 1;
        free = format!("{stem}-{count}{}", shader::ENDING);
    }
    free
}

/// What's in the first fenced block of this language.
pub fn block<'a>(text: &'a str, language: &str) -> Option<&'a str> {
    let start = format!("```{language}");
    let body = &text[text.find(&start)? + start.len()..];
    let body = &body[body.find('\n')? + 1..];
    Some(&body[..body.find("```")?])
}

/// Asks Claude, without tools.
fn ask_claude(question: &str) -> Result<String> {
    let (send, news) = channel();
    let send = Mutex::new(send);
    let tell = move |news| {
        if let Ok(send) = send.lock() {
            let _ = send.send(news);
        }
    };
    let mut chat = Chat::start(&crate::files::home(), "You design themes.", None, tell)?;
    chat.ask(question);
    while chat.is_busy() {
        chat.hear(news.recv().context("Claude Code stopped")?);
    }
    let turn = chat.turns.pop().context("no answer")?;
    match turn.error {
        Some(error) if chat::is_signed_out(&error) => {
            bail!("You're signed out of Claude. Sign in under \"Ask Claude\"")
        }
        Some(error) => Err(anyhow!(error)),
        None => Ok(turn.answer),
    }
}

/// How Codex takes a question and only answers it.
pub const CODEX: &str = "codex exec --skip-git-repo-check --sandbox read-only -";

/// Whether a program with this name can be run from anywhere.
pub fn is_on_path(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|folder| {
        ["exe", "cmd"]
            .iter()
            .any(|ending| folder.join(format!("{name}.{ending}")).is_file())
    })
}

/// Runs the user's own agent, giving it `question`.
pub fn run(command: &str, question: &str, folder: &Path) -> Result<String> {
    fs::create_dir_all(folder)?;
    // shortcut: an agent that never answers is waited for until Figaro quits, add a time limit if that comes up.
    let mut child = Command::new("cmd")
        // As it's written, so that its quotes are kept.
        .raw_arg(format!("/D /S /C \"{command}\""))
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(NO_WINDOW)
        .spawn()?;
    // On its own thread, as an agent may print before it has read everything. Dropping it ends the
    // input. An agent that doesn't read it all still gets to answer.
    if let Some(mut input) = child.stdin.take() {
        let question = question.to_string();
        thread::spawn(move || input.write_all(question.as_bytes()));
    }
    let output = child.wait_with_output()?;
    let answer = String::from_utf8_lossy(&output.stdout).into_owned();
    if answer.trim().is_empty() {
        let errors = String::from_utf8_lossy(&output.stderr);
        let last = errors.lines().rfind(|line| !line.trim().is_empty());
        let why = last.map_or_else(|| output.status.to_string(), |line| line.trim().into());
        bail!("\"{command}\" gave no answer: {why}");
    }
    Ok(answer)
}

/// Teaches every agent this user has to customize Figaro. Returns their names.
pub fn install_skill(home: &Path) -> Result<Vec<&'static str>> {
    let mut taught = Vec::new();
    for (name, folder) in AGENTS {
        let folder = home.join(folder);
        if folder.is_dir() {
            let folder = folder.join(r"skills\figaro-look");
            fs::create_dir_all(&folder)?;
            fs::write(folder.join("SKILL.md"), format!("{SKILL}{GUIDE}"))?;
            taught.push(name);
        }
    }
    ensure!(!taught.is_empty(), "no agents found on this PC");
    Ok(taught)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOML: &str =
        "```toml\nname = \"Rainy Night!\"\nbackground = \"#010203\"\nscene = \"custom\"\n```";
    const WGSL: &str =
        "```wgsl\nfn paint(at: vec2f, size: vec2f, time: f32) -> vec3f { return color(0); }\n```";

    #[test]
    fn answers_become_looks() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("backgrounds");
        let look = accept(&format!("Here you go:\n{TOML}\n\n{WGSL}\nEnjoy"), &folder).unwrap();
        assert_eq!(look.shader.as_deref(), Some("rainy-night.wgsl"));
        assert_eq!(free_name(&folder, "Rainy night"), "rainy-night-2.wgsl");
        assert_eq!(free_name(&folder, "夜"), "background.wgsl");

        assert!(accept(TOML, &folder).is_err());
        let broken = WGSL.replace("color", "colour");
        assert!(accept(&format!("{TOML}\n{broken}"), &folder).is_err());
        let files = |f: &Path| fs::read_dir(f).unwrap().count();
        assert_eq!(files(&folder), 2, "the broken one is gone");
        let sneaky = TOML.replace("scene", "shader = '../../a.wgsl'\nscene");
        assert!(accept(&sneaky, &folder).is_err());
    }

    #[test]
    fn any_command_can_be_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("answer.txt"),
            "```toml\nname = \"Mine\"\nbackground = \"#000000\"\nscene = \"ink\"\n```",
        )
        .unwrap();
        let look = design(
            "dark",
            &Look::default(),
            Some("type \"answer.txt\""),
            dir.path(),
        );
        assert_eq!(look.unwrap().scene, Scene::Ink);
        let error = design("dark", &Look::default(), Some("exit 3"), dir.path()).unwrap_err();
        assert!(error.to_string().contains("no answer"), "{error}");
    }

    /// Asks the signed-in Claude, or `FIGARO_AGENT`, for real. Keeps what it made in `FIGARO_DESIGN`, a
    /// folder.
    #[test]
    #[ignore = "uses the user's own agent"]
    fn a_real_agent_designs_an_animated_background() {
        let folder = std::path::PathBuf::from(std::env::var_os("FIGARO_DESIGN").unwrap());
        let request = "slow koi pond at night with glowing lily pads, fully animated";
        let agent = std::env::var("FIGARO_AGENT").ok();
        let started = std::time::Instant::now();
        let look = design(request, &Look::default(), agent.as_deref(), &folder).unwrap();
        println!("{:?}: {look:?}", started.elapsed());
        assert_eq!(look.scene, Scene::Custom);
        fs::write(folder.join("made.toml"), look.write().unwrap()).unwrap();
    }

    #[test]
    fn agents_get_the_skill() {
        let home = tempfile::tempdir().unwrap();
        assert!(install_skill(home.path()).is_err());
        fs::create_dir(home.path().join(".codex")).unwrap();
        assert_eq!(install_skill(home.path()).unwrap(), ["Codex"]);
        let file = home.path().join(r".codex\skills\figaro-look\SKILL.md");
        let skill = fs::read_to_string(file).unwrap();
        assert!(skill.starts_with("---\nname: figaro-look\n") && skill.contains("fn paint("));
    }
}
