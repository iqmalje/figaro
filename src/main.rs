//! Glint: a fast launcher for Windows, companion to glaze-hud.
//!
//! It starts hidden and stays loaded, so the hotkey only has to show a window.

// A GUI-subsystem executable: no console window opens.
#![windows_subsystem = "windows"]

mod actions;
mod apps;
mod calc;
mod clipboard;
mod files;
mod rows;
mod search;
mod style;
mod ui;

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use rune::raw_window_handle::RawWindowHandle;
use rune::{AppHandle, WindowOptions, WindowsWindowOptions};
use ui::Glint;

/// Opens and closes the launcher.
const HOTKEY: &str = "alt+shift+space";

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    if !rune::single_instance("dev.glint") {
        tracing::info!("Glint is already running");
        return Ok(());
    }

    let app = rune::App::new(ui::app_spec())
        .window_options(WindowOptions {
            visible: false,
            borderless: true,
            transparent: true,
            always_on_top: true,
            resizable: false,
            ..Default::default()
        })
        // A tool window: no taskbar button, and GlazeWM leaves it alone instead of tiling it.
        .windows_window(WindowsWindowOptions::default().tool_window(true))
        .keep_running()
        .global_shortcut(HOTKEY, Glint::toggle)
        .on_focus(Glint::on_focus);
    let native = Rc::new(Cell::new(0));
    let created = native.clone();
    let app = app.on_window(move |window| {
        let handle = window.with_raw_handle(|handle| match handle.as_raw() {
            RawWindowHandle::Win32(handle) => handle.hwnd.get() as u64,
            _ => 0,
        });
        created.set(handle.unwrap_or_default());
    });

    let handle = app.handle();
    let (refresh, requests) = channel();
    let sources = handle.clone();
    thread::Builder::new()
        .name("glint-sources".into())
        .spawn(move || load_sources(&sources, &requests))?;

    let copies = handle.clone();
    thread::Builder::new()
        .name("glint-clipboard".into())
        .spawn(move || {
            let tell = move |content| copies.update(move |s, _| s.add_clip(content));
            if let Err(e) = clipboard::watch(tell) {
                tracing::warn!("copies won't be remembered: {e:#}");
            }
        })?;

    let news = handle.clone();
    let glazewm = glaze_hud::start(glaze_hud::bridge::url_from_env(), move |event| {
        news.update(move |s: &mut Glint, _| s.apply(event));
    })?;

    let folder = data_folder();
    app.init(move || {
        let mut glint = Glint::default();
        glint.window = Some(handle);
        glint.refresh = Some(refresh);
        glint.native = native;
        if let Some(folder) = folder {
            let read = |file: &PathBuf| std::fs::read_to_string(file).unwrap_or_default();
            let (recent, position) = (folder.join("recent.txt"), folder.join("position.txt"));
            glint.sources.recent = read(&recent).lines().map(String::from).collect();
            glint.dragged_to = ui::parse_position(&read(&position));
            glint.recent_file = Some(recent);
            glint.position_file = Some(position);
        }
        glint
    })
    .run();
    glazewm.shutdown();
    Ok(())
}

/// Where recent apps and the window's position are remembered, beside GlazeWM's and glaze-hud's files.
fn data_folder() -> Option<PathBuf> {
    let folder = files::home().join(r".glzr\glint");
    match std::fs::create_dir_all(&folder) {
        Ok(()) => Some(folder),
        Err(e) => {
            tracing::warn!("recent apps and the position won't be saved: {e}");
            None
        }
    }
}

/// Loads apps, files and icons now and again on every request, until the app is gone.
fn load_sources(app: &AppHandle<Glint>, requests: &Receiver<()>) {
    apps::init_com();
    let mut with_icons = HashSet::new();
    loop {
        let ids: Vec<String> = match apps::list() {
            Ok(list) => {
                let ids = list.iter().map(|a| a.id.clone()).collect();
                app.update(|s, _| s.set_apps(list));
                ids
            }
            Err(e) => {
                tracing::warn!("couldn't list apps: {e:#}");
                Vec::new()
            }
        };
        let index = files::index();
        tracing::info!("{} apps, {} files", ids.len(), index.len());
        app.update(|s, _| s.set_files(index));
        for id in ids {
            // Each icon is read once, whether or not it works.
            if with_icons.insert(id.clone()) {
                match apps::icon(&id) {
                    Ok(icon) => app.update(|s, _| s.set_icon(id, icon)),
                    Err(e) => tracing::debug!("no icon for {id}: {e:#}"),
                }
            }
        }
        if requests.recv().is_err() {
            return;
        }
    }
}
