//! The connection to GlazeWM's IPC, on its own thread.
//!
//! It subscribes to GlazeWM's events, asks for the monitors again after each one, and hands every
//! new `Snapshot` to its sink in order. It sends commands on the same connection. When GlazeWM
//! exits or isn't running, it tries again with backoff.

#[cfg(test)]
pub mod fake;
mod snapshot;

pub use snapshot::{Snapshot, Window, Workspace};

use std::collections::VecDeque;
use std::convert::Infallible;
use std::io::ErrorKind;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use serde_yaml_ng::Value as Yaml;
use tracing::{debug, info, warn};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// GlazeWM's default IPC address.
pub const URL: &str = "ws://127.0.0.1:6123";

/// The events Figaro subscribes to (the spec's list).
const EVENTS: &str = "workspace_activated workspace_deactivated workspace_updated focus_changed \
    focused_container_moved window_managed window_unmanaged monitor_added monitor_removed \
    monitor_updated user_config_changed application_exiting";

/// The first retry delay, doubled after each failed attempt up to `MAX_BACKOFF`.
const MIN_BACKOFF: Duration = Duration::from_millis(100);

/// The longest wait between connection attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(2);

/// How long a read waits before Figaro checks its command channel again.
const POLL: Duration = Duration::from_millis(20);

/// How long a query or subscription waits for its reply before Figaro reconnects.
const DEADLINE: Duration = Duration::from_secs(3);

/// What the connection reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A fresh picture of GlazeWM, after connecting or after something changed.
    Snapshot(Snapshot),
    /// GlazeWM is exiting.
    Exiting,
}

/// Sends GlazeWM commands. Dropping it ends the connection.
pub struct GlazeWm(Sender<String>);

impl GlazeWm {
    /// Sends a command (without the `command ` prefix, e.g. `focus --workspace 3`).
    pub fn send_command(&self, command: &str) {
        if self.0.send(command.to_string()).is_err() {
            warn!("no connection to send {command:?} to");
        }
    }
}

/// Connects to GlazeWM at `url`. `sink` gets every event in order, on the connection's thread.
pub fn start(url: String, mut sink: impl FnMut(Event) + Send + 'static) -> Result<GlazeWm> {
    let (commands, queued) = channel::<String>();
    thread::Builder::new()
        .name("figaro-glazewm".into())
        .spawn(move || {
            let mut backoff = MIN_BACKOFF;
            loop {
                let Err(e) = session(&url, &queued, &mut sink, &mut backoff);
                match e.downcast_ref::<End>() {
                    Some(End::Exiting) => {
                        info!("GlazeWM is exiting");
                        sink(Event::Exiting);
                    }
                    Some(End::Stopped) => return,
                    None => debug!("GlazeWM IPC unavailable, retrying in {backoff:?}: {e:#}"),
                }
                // Waits out the backoff, dropping commands sent meanwhile.
                let until = Instant::now() + backoff;
                loop {
                    match queued.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        Ok(command) => warn!("GlazeWM isn't running to take {command:?}"),
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        })
        .context("spawn the GlazeWM thread")?;
    Ok(GlazeWm(commands))
}

/// Every workspace in GlazeWM's config, in its order, as name and label. GlazeWM keeps an inactive
/// one out of its queries.
pub fn workspaces() -> Result<Vec<(String, String)>> {
    let path = std::env::var_os("GLAZEWM_CONFIG_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::files::home().join(r".glzr\glazewm\config.yaml"));
    let text = std::fs::read_to_string(&path);
    listed(&text.with_context(|| format!("reading {}", path.display()))?)
}

/// The workspaces in the text of a config.
fn listed(config: &str) -> Result<Vec<(String, String)>> {
    let config: Yaml = serde_yaml_ng::from_str(config).context("parsing GlazeWM's config")?;
    // A name may be written unquoted, as a number.
    let text = |v: &Yaml| match v {
        Yaml::String(s) => Some(s.clone()),
        Yaml::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let workspaces = config["workspaces"].as_sequence().into_iter().flatten();
    Ok(workspaces
        .filter_map(|w| {
            let name = text(&w["name"])?;
            Some((name.clone(), text(&w["display_name"]).unwrap_or(name)))
        })
        .collect())
}

/// Why a session ended other than by a failure.
#[derive(Debug)]
enum End {
    /// GlazeWM announced `application_exiting`.
    Exiting,
    /// Nothing can send commands any more, so Figaro is quitting.
    Stopped,
}

impl std::fmt::Display for End {
    /// Describes the end.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            End::Exiting => "GlazeWM is exiting",
            End::Stopped => "the command channel closed",
        })
    }
}

impl std::error::Error for End {}

/// Runs one connection until it fails or ends (an `End` error).
fn session(
    url: &str,
    queued: &Receiver<String>,
    sink: &mut dyn FnMut(Event),
    backoff: &mut Duration,
) -> Result<Infallible> {
    let (ws, _) = tungstenite::connect(url).with_context(|| format!("connect to {url}"))?;
    if let MaybeTlsStream::Plain(stream) = ws.get_ref() {
        stream
            .set_read_timeout(Some(POLL))
            .context("set read timeout")?;
    }
    info!("connected to GlazeWM at {url}");
    let mut conn = Conn {
        ws,
        events: VecDeque::new(),
    };
    // Subscribe before querying so nothing that happens in between is missed.
    conn.ask(&format!("sub -e {EVENTS}"))?;
    let first = Snapshot::from_monitors(&conn.ask("query monitors")?["monitors"]);
    // Only a working session resets the backoff, so a GlazeWM that accepts but then fails keeps it.
    *backoff = MIN_BACKOFF;
    sink(Event::Snapshot(first));
    loop {
        conn.next_event(queued)?;
        let monitors = conn.ask("query monitors")?;
        sink(Event::Snapshot(Snapshot::from_monitors(
            &monitors["monitors"],
        )));
    }
}

/// An open IPC socket, and events read while waiting for a reply.
struct Conn {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    events: VecDeque<Value>,
}

impl Conn {
    /// Sends `request` and returns its reply's `data`, queueing events that arrive first. Gives
    /// up after `DEADLINE`, so a GlazeWM that stops answering gets a fresh connection.
    fn ask(&mut self, request: &str) -> Result<Value> {
        self.ws
            .send(Message::text(request))
            .with_context(|| format!("send {request:?}"))?;
        let deadline = Instant::now() + DEADLINE;
        loop {
            if let Some(mut reply) = self.read()?
                && reply["clientMessage"] == request
            {
                if reply["success"] != true {
                    bail!("GlazeWM rejected {request:?}: {}", reply["error"]);
                }
                return Ok(reply["data"].take());
            }
            ensure!(
                Instant::now() < deadline,
                "GlazeWM didn't answer {request:?} within {DEADLINE:?}"
            );
        }
    }

    /// The next event, queued or read from the socket, sending queued commands while waiting.
    /// Ends the session with `End::Stopped` once every sender of `queued` is gone.
    fn next_event(&mut self, queued: &Receiver<String>) -> Result<Value> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Ok(event);
            }
            loop {
                let command = match queued.try_recv() {
                    Ok(command) => command,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => bail!(End::Stopped),
                };
                let frame = format!("command {command}");
                self.ws
                    .send(Message::text(&frame))
                    .with_context(|| format!("send {frame:?}"))?;
            }
            self.read()?;
        }
    }

    /// Reads one message, or `None` when the read times out. Queues events, ends the session on
    /// `application_exiting`, logs rejected commands, and returns any other reply.
    fn read(&mut self) -> Result<Option<Value>> {
        let text = match self.ws.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) => bail!("GlazeWM closed the connection"),
            Ok(_) => return Ok(None),
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e).context("read from GlazeWM"),
        };
        let mut msg: Value = serde_json::from_str(&text).context("parse GlazeWM message")?;
        if msg["messageType"] == "event_subscription" {
            let event = msg["data"].take();
            // Handled as soon as it's read, so a socket closing mid-query can't swallow it.
            if event["eventType"] == "application_exiting" {
                bail!(End::Exiting);
            }
            self.events.push_back(event);
            return Ok(None);
        }
        if let Some(command) = msg["clientMessage"]
            .as_str()
            .and_then(|m| m.strip_prefix("command "))
        {
            if msg["success"] != true {
                warn!("GlazeWM rejected {command:?}: {}", msg["error"]);
            }
            return Ok(None);
        }
        Ok(Some(msg))
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeGlazeWm, monitor, workspace};
    use super::*;
    use serde_json::json;

    /// One monitor with workspaces 1 and 2, `focused` holding focus.
    fn monitors(focused: &str) -> Vec<Value> {
        let ws = ["1", "2"]
            .iter()
            .map(|&n| workspace(n, n == focused, n == focused, vec![]))
            .collect();
        vec![monitor("m", "D", (0, 0, 1920, 1080), true, ws)]
    }

    /// Connects to `fake`, the events on a channel.
    fn connect(fake: &FakeGlazeWm) -> (GlazeWm, Receiver<Event>) {
        let (tx, rx) = channel();
        let glazewm = start(fake.url(), move |e| drop(tx.send(e))).unwrap();
        (glazewm, rx)
    }

    /// Waits for an event like `last`.
    fn until(rx: &Receiver<Event>, last: impl Fn(&Event) -> bool) {
        while !last(&rx.recv_timeout(Duration::from_secs(5)).expect("an event")) {}
    }

    /// Whether the connection ends, dropping its sink.
    fn has_ended(rx: &Receiver<Event>) -> bool {
        rx.recv_timeout(Duration::from_secs(5)) == Err(RecvTimeoutError::Disconnected)
    }

    /// Whether `e` is a snapshot with workspace `name` focused.
    fn is_on(e: &Event, name: &str) -> bool {
        let Event::Snapshot(s) = e else { return false };
        let mut all = s.monitors.iter().flat_map(|m| &m.workspaces);
        all.any(|w| w.has_focus && w.name == name)
    }

    #[test]
    fn commands_go_out_and_what_they_change_comes_back() {
        let fake = FakeGlazeWm::start();
        fake.set_monitors(monitors("1"));
        fake.reject("nonsense");
        let (glazewm, rx) = connect(&fake);
        until(&rx, |e| is_on(e, "1"));
        fake.set_monitors(monitors("2"));
        let activated = json!({"eventType": "workspace_activated"});
        fake.script_request("command focus --workspace 2", vec![activated], false);
        glazewm.send_command("nonsense");
        glazewm.send_command("focus --workspace 2");
        until(&rx, |e| is_on(e, "2"));
        drop(glazewm);
        assert!(has_ended(&rx));
    }

    #[test]
    fn it_stops_while_glazewm_is_away() {
        let (glazewm, rx) = connect(&FakeGlazeWm::reserve());
        drop(glazewm);
        assert!(has_ended(&rx));
    }

    #[test]
    fn a_query_without_a_reply_gives_up_and_reconnects() {
        let fake = FakeGlazeWm::start();
        fake.script_silence("query monitors");
        let _connection = connect(&fake);
        let began = Instant::now();
        while fake.sessions() < 2 {
            assert!(
                began.elapsed() < DEADLINE + Duration::from_secs(2),
                "still waiting"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn it_comes_back_after_glazewm_restarts() {
        let fake = FakeGlazeWm::start();
        fake.set_monitors(monitors("1"));
        let (_glazewm, rx) = connect(&fake);
        until(&rx, |e| is_on(e, "1"));
        // GlazeWM announces its exit and closes while a query is outstanding.
        fake.script_request(
            "query monitors",
            vec![json!({"eventType": "application_exiting"})],
            true,
        );
        fake.push_event(json!({"eventType": "workspace_activated"}));
        until(&rx, |e| *e == Event::Exiting);
        fake.stop();
        fake.clear_scripts();
        fake.set_monitors(monitors("2"));
        fake.listen();
        until(&rx, |e| is_on(e, "2"));
    }

    #[test]
    fn failing_initialization_keeps_backing_off() {
        let fake = FakeGlazeWm::start();
        // Every handshake succeeds, but GlazeWM hangs up on the first query.
        fake.script_request("query monitors", vec![], true);
        let _connection = connect(&fake);
        thread::sleep(Duration::from_secs(1));
        // Backoff of 100, 200, 400 ms allows about 4 attempts in a second; none allows about 10.
        assert!(fake.sessions() <= 5, "{} attempts", fake.sessions());
    }

    #[test]
    fn workspaces_come_from_the_config() {
        let config = "workspaces:\n  - name: 1\n  - name: 'b'\n    display_name: 'Web'\n  - {}\n";
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(listed(config).unwrap(), [pair("1", "1"), pair("b", "Web")]);
        assert_eq!(listed("general: {}").unwrap(), []);
        assert!(listed("workspaces: [").is_err());
    }
}
