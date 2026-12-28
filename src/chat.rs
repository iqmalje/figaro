//! Questions to the user's agent: Claude Code, with their own plan, or any command they chose.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::winget::NO_WINDOW;

/// Quick enough for a launcher.
const MODEL: &str = "sonnet";

/// How to answer. The panel shows plain text.
pub const STYLE: &str = "You answer quick questions inside a small launcher window. Be brief and \
    direct. Write plain text only: no Markdown, no headings, no asterisks, no tables.";

/// One question and its answer so far.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Turn {
    pub question: String,
    pub answer: String,
    /// Why there's no answer.
    pub error: Option<String>,
    pub is_done: bool,
}

/// What Claude sent.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// More of the answer.
    Text(String),
    Done,
    Failed(String),
}

/// A conversation. Nothing of it is saved, and dropping it ends it.
pub struct Chat {
    agent: Agent,
    pub turns: Vec<Turn>,
}

/// Who answers.
enum Agent {
    /// Claude Code, which keeps running and remembers the conversation.
    Claude { child: Child, input: ChildStdin },
    /// A command, run anew with the whole conversation for each question.
    Command {
        command: String,
        style: String,
        folder: PathBuf,
        tell: Arc<dyn Fn(News) + Send + Sync>,
    },
}

impl Chat {
    /// Starts a conversation in `folder`, with `command` or else Claude. `style` is how to answer,
    /// and `tell` gets the answers.
    pub fn start(
        folder: &Path,
        style: &str,
        command: Option<&str>,
        tell: impl Fn(News) + Send + Sync + 'static,
    ) -> Result<Self> {
        let agent = match command {
            Some(command) => Agent::Command {
                command: command.into(),
                style: style.into(),
                folder: folder.into(),
                tell: Arc::new(tell),
            },
            None => Self::claude(folder, style, tell)?,
        };
        Ok(Self {
            agent,
            turns: Vec::new(),
        })
    }

    /// Starts Claude, without tools or the user's settings.
    fn claude(folder: &Path, style: &str, tell: impl Fn(News) + Send + 'static) -> Result<Agent> {
        let mut child = Command::new(program())
            .args(["-p", "--safe-mode", "--no-session-persistence", "--verbose"])
            .args(["--tools", "", "--model", MODEL, "--system-prompt", style])
            .args(["--input-format", "stream-json"])
            .args([
                "--output-format",
                "stream-json",
                "--include-partial-messages",
            ])
            // With a key set, Claude Code would bill that instead of using the plan.
            .env_remove("ANTHROPIC_API_KEY")
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(NO_WINDOW)
            .spawn()
            .context("Claude Code isn't installed")?;
        let input = child.stdin.take().context("no input")?;
        let output = child.stdout.take().context("no output")?;
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Some(news) = parse(&line) {
                    tell(news);
                }
            }
            tell(News::Failed("Claude Code stopped".into()));
        });
        Ok(Agent::Claude { child, input })
    }

    /// Asks the next question.
    pub fn ask(&mut self, question: &str) {
        self.turns.push(Turn {
            question: question.into(),
            ..Default::default()
        });
        match &mut self.agent {
            Agent::Claude { input, .. } => {
                let message = json!({
                    "type": "user",
                    "message": { "role": "user", "content": question },
                });
                if writeln!(input, "{message}")
                    .and_then(|()| input.flush())
                    .is_err()
                {
                    self.hear(News::Failed("Claude Code stopped".into()));
                }
            }
            Agent::Command {
                command,
                style,
                folder,
                tell,
            } => {
                let text = transcript(style, &self.turns);
                let (command, folder, tell) = (command.clone(), folder.clone(), tell.clone());
                thread::spawn(move || match crate::agent::run(&command, &text, &folder) {
                    Ok(answer) => {
                        tell(News::Text(answer.trim().into()));
                        tell(News::Done);
                    }
                    Err(e) => tell(News::Failed(format!("{e:#}"))),
                });
            }
        }
    }

    /// Adds news to the last answer. Anything after its end is ignored.
    pub fn hear(&mut self, news: News) {
        let Some(turn) = self.turns.last_mut().filter(|t| !t.is_done) else {
            return;
        };
        match news {
            News::Text(text) => return turn.answer.push_str(&text),
            News::Done => {}
            News::Failed(why) => turn.error = Some(why),
        }
        turn.is_done = true;
    }

    /// Whether signing in to Claude would get past `error`.
    pub fn needs_sign_in(&self, error: &str) -> bool {
        matches!(self.agent, Agent::Claude { .. }) && is_signed_out(error)
    }

    /// Whether an answer is still coming.
    pub fn is_busy(&self) -> bool {
        self.turns.last().is_some_and(|t| !t.is_done)
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        if let Agent::Claude { child, .. } = &mut self.agent {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The conversation so far, for an agent that hasn't seen it.
fn transcript(style: &str, turns: &[Turn]) -> String {
    let mut text = format!("{style} Answer the last question. Change no files.\n");
    for turn in turns {
        text += &format!("\n## Question\n\n{}\n", turn.question);
        if turn.is_done && turn.error.is_none() {
            text += &format!("\n## Your answer\n\n{}\n", turn.answer);
        }
    }
    text
}

/// Where Claude Code is: its own installer's place, or else anywhere on the path.
fn program() -> PathBuf {
    let own = own_claude();
    if own.is_file() { own } else { "claude".into() }
}

/// Where Claude Code's installer puts it.
fn own_claude() -> PathBuf {
    crate::files::home().join(r".local\bin\claude.exe")
}

/// Whether Claude Code is on this PC.
pub fn is_installed() -> bool {
    own_claude().is_file() || crate::agent::is_on_path("claude")
}

/// Claude Code signing in: it opens the user's browser and waits for them to approve. Dropping
/// it gives up.
pub struct SignIn {
    child: Child,
    /// Kept open: Claude Code stops when its input ends.
    _input: ChildStdin,
    /// The page to approve on, once known, in case the browser didn't open.
    pub page: Option<String>,
}

impl SignIn {
    /// Starts signing in with the user's Claude plan. `tell` gets the page's address, then `None`
    /// at the end.
    pub fn start(tell: impl Fn(Option<String>) + Send + 'static) -> Result<Self> {
        let mut child = Command::new(program())
            .args(["auth", "login", "--claudeai"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(NO_WINDOW)
            .spawn()
            .context("Claude Code isn't installed")?;
        let input = child.stdin.take().context("no input")?;
        let output = child.stdout.take().context("no output")?;
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Some(page) = page(&line) {
                    tell(Some(page.into()));
                }
            }
            tell(None);
        });
        Ok(Self {
            child,
            _input: input,
            page: None,
        })
    }

    /// Whether it worked, once it has ended.
    pub fn has_worked(&mut self) -> bool {
        self.child.wait().is_ok_and(|status| status.success())
    }
}

impl Drop for SignIn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The web address in a line of text.
fn page(line: &str) -> Option<&str> {
    line[line.find("https://")?..].split_whitespace().next()
}

/// Whether an error means that nobody is signed in.
pub fn is_signed_out(error: &str) -> bool {
    let error = error.to_lowercase();
    ["authenticat", "/login", "oauth", "log in"]
        .iter()
        .any(|sign| error.contains(sign))
}

/// Reads one line of Claude Code's output.
fn parse(line: &str) -> Option<News> {
    let line: Value = serde_json::from_str(line).ok()?;
    match line["type"].as_str()? {
        "stream_event" => {
            let text = line["event"]["delta"]["text"].as_str()?;
            Some(News::Text(text.into()))
        }
        "result" if line["is_error"] == true || line["subtype"] != "success" => {
            let why = line["result"].as_str().unwrap_or("Claude couldn't answer");
            Some(News::Failed(why.into()))
        }
        "result" => Some(News::Done),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_answers_and_errors() {
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hel"}}}"#;
        assert_eq!(parse(delta), Some(News::Text("hel".into())));
        let thinking = r#"{"type":"stream_event","event":{"delta":{"type":"thinking_delta","thinking":"hm"}}}"#;
        assert_eq!(parse(thinking), None);
        let done = r#"{"type":"result","subtype":"success","is_error":false,"result":"hello"}"#;
        assert_eq!(parse(done), Some(News::Done));
        let error = r#"{"type":"result","subtype":"success","is_error":true,"result":"Failed to authenticate: OAuth session expired"}"#;
        let Some(News::Failed(why)) = parse(error) else {
            unreachable!()
        };
        assert!(is_signed_out(&why) && !is_signed_out("Overloaded"));
        assert_eq!(parse("not json"), None);
    }

    #[test]
    fn finds_the_sign_in_page() {
        let line = "If the browser didn't open, visit: https://claude.com/a?b=c&d=e";
        assert_eq!(page(line), Some("https://claude.com/a?b=c&d=e"));
        assert_eq!(page("Opening browser to sign in…"), None);
    }
    #[test]
    fn any_command_answers_with_the_conversation_so_far() {
        let (send, news) = std::sync::mpsc::channel();
        let send = std::sync::Mutex::new(send);
        let tell = move |news| send.lock().unwrap().send(news).unwrap();
        let dir = tempfile::tempdir().unwrap();
        // Prints what it's asked.
        let mut chat = Chat::start(dir.path(), "Be brief.", Some("findstr ."), tell).unwrap();
        for question in ["first?", "second?"] {
            chat.ask(question);
            while chat.is_busy() {
                chat.hear(news.recv().unwrap());
            }
        }
        let answer = &chat.turns[1].answer;
        assert!(answer.starts_with("Be brief.") && answer.ends_with("second?"));
        assert!(answer.contains("first?"), "{answer}");
        assert!(!chat.needs_sign_in("please log in"), "that's Claude's");
    }
    /// Asks the signed-in Codex for real.
    #[test]
    #[ignore = "uses the user's Codex account"]
    fn codex_answers_and_follows_up() {
        let (send, news) = std::sync::mpsc::channel();
        let send = std::sync::Mutex::new(send);
        let tell = move |news| send.lock().unwrap().send(news).unwrap();
        let folder = crate::files::home();
        let mut chat = Chat::start(&folder, STYLE, Some(crate::agent::CODEX), tell).unwrap();
        for question in ["Capital of Malaysia?", "And of its southern neighbour?"] {
            let started = std::time::Instant::now();
            chat.ask(question);
            while chat.is_busy() {
                chat.hear(news.recv().unwrap());
            }
            println!("{:?}: {:?}", started.elapsed(), chat.turns.last());
        }
        assert!(chat.turns[0].answer.contains("Kuala Lumpur"));
        assert!(chat.turns[1].answer.contains("Singapore"));
    }
}
