//! A picture of GlazeWM, built from `query monitors`.

use serde_json::Value;

/// What GlazeWM manages now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// Monitors in GlazeWM's order.
    pub monitors: Vec<Monitor>,
}

/// A monitor and its workspaces in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// Workspaces in GlazeWM's order.
    pub workspaces: Vec<Workspace>,
}

/// A workspace and the windows under it.
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    /// The workspace's identifying name.
    pub name: String,
    /// The name to show instead of `name`, when set.
    pub display_name: Option<String>,
    /// Whether this is the focused workspace.
    pub has_focus: bool,
    /// Every window under the workspace, split containers flattened.
    pub windows: Vec<Window>,
}

/// A window GlazeWM manages.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// The native window handle.
    pub handle: u64,
    /// The owning process's name, e.g. `chrome`.
    pub process_name: String,
    /// The window title.
    pub title: String,
    /// Whether this window holds focus.
    pub has_focus: bool,
}

impl Snapshot {
    /// Builds a snapshot from the `monitors` array of `query monitors`. Missing fields fall back to
    /// empty values rather than failing the whole snapshot.
    pub fn from_monitors(monitors: &Value) -> Self {
        let monitors = children(monitors).iter().map(|m| Monitor {
            workspaces: children(&m["children"])
                .iter()
                .filter(|w| w["type"] == "workspace")
                .map(workspace)
                .collect(),
        });
        Self {
            monitors: monitors.collect(),
        }
    }
}

impl Workspace {
    /// The name to show: `display_name` when set, otherwise `name`.
    pub fn label(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }
}

/// Parses one workspace container.
fn workspace(w: &Value) -> Workspace {
    let mut windows = Vec::new();
    collect_windows(&w["children"], &mut windows);
    Workspace {
        name: string(&w["name"]),
        display_name: w["displayName"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        has_focus: w["hasFocus"].as_bool().unwrap_or(false),
        windows,
    }
}

/// Collects windows from a `children` array, descending into split containers.
fn collect_windows(nodes: &Value, out: &mut Vec<Window>) {
    for node in children(nodes) {
        match node["type"].as_str() {
            Some("window") => out.push(Window {
                handle: node["handle"].as_u64().unwrap_or(0),
                process_name: string(&node["processName"]),
                title: string(&node["title"]),
                has_focus: node["hasFocus"].as_bool().unwrap_or(false),
            }),
            Some("split") => collect_windows(&node["children"], out),
            _ => {}
        }
    }
}

/// The array in `v`, or an empty slice.
fn children(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// The string in `v`, or an empty string.
fn string(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::super::fake::{monitor, split, window, workspace};
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_monitors_workspaces_and_nested_windows() {
        let windows = vec![
            window(1, "chrome", "Tab", false),
            split("s", vec![window(2, "code", "Ed", true)]),
        ];
        let mut web = workspace("2", true, true, windows);
        web["displayName"] = json!("web");
        let monitors = json!([
            monitor(
                "m1",
                "D1",
                (0, 0, 1920, 1080),
                false,
                vec![workspace("1", false, true, vec![])]
            ),
            monitor("m2", "D2", (1920, 0, 2560, 1440), true, vec![web]),
        ]);
        let s = Snapshot::from_monitors(&monitors);
        assert_eq!(s.monitors[0].workspaces[0].label(), "1");
        let focused = &s.monitors[1].workspaces[0];
        assert_eq!(
            (focused.name.as_str(), focused.label(), focused.has_focus),
            ("2", "web", true)
        );
        let found: Vec<_> = focused
            .windows
            .iter()
            .map(|w| (w.handle, w.process_name.as_str(), w.has_focus))
            .collect();
        assert_eq!(found, [(1, "chrome", false), (2, "code", true)]);
    }
}
