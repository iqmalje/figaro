//! Glint: a fast launcher for Windows, companion to Glimmer.
//!
//! It starts hidden and stays loaded, so the hotkey only has to show a window.

// A GUI-subsystem executable: no console window opens.
#![windows_subsystem = "windows"]

mod actions;
mod agent;
mod apps;
mod calc;
mod chat;
mod clipboard;
mod color;
mod effects;
mod emoji;
mod files;
mod habits;
mod look;
mod picture;
mod place;
mod processes;
mod rows;
mod search;
mod settings;
mod shader;
mod shortcuts;
mod store;
mod style;
mod ui;
mod winget;
mod world;

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use clipboard::Clip;
use glimmer::rules::RulesFile;
use rune::raw_window_handle::RawWindowHandle;
use rune::{AppHandle, WindowOptions, WindowsWindowOptions};
use ui::Glint;

/// Opens and closes the launcher.
const HOTKEY: &str = "alt+space";
/// Opens and closes the emoji, from any app.
const EMOJI_HOTKEY: &str = "alt+semicolon";

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(("look", args)) = args
        .split_first()
        .map(|(first, rest)| (first.as_str(), rest))
    {
        return look_command(args);
    }
    // Debug builds draw their scenes while Glint runs.
    let is_snapshot = cfg!(debug_assertions) && args.iter().any(|arg| arg == "--snap");
    if !is_snapshot && !rune::single_instance("dev.glint") {
        tracing::info!("Glint is already running");
        return Ok(());
    }

    let app = rune::App::new(ui::app_spec())
        .window_options(WindowOptions {
            visible: false,
            // Otherwise it's at least 400 points high, and the emoji strip isn't.
            min_size: Some((0.0, 0.0)),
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
        .global_shortcut(EMOJI_HOTKEY, Glint::toggle_emoji)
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
    let app = app.compositor(effects::Effects::new(
        (!is_snapshot).then(|| handle.clone()),
    ));
    let (refresh, requests) = channel();
    let sources = handle.clone();
    thread::Builder::new()
        .name("glint-sources".into())
        .spawn(move || load_sources(&sources, &requests))?;

    let folder = data_folder();
    let copies = handle.clone();
    let clips_folder = folder.as_ref().map(|folder| folder.join("clips"));
    let (save_clips, to_save) = channel();
    thread::Builder::new()
        .name("glint-clipboard".into())
        .spawn(move || {
            // Before watching, so what's copied now lands on top of what was before.
            if let Some(folder) = clips_folder {
                keep_clips(folder, &copies, to_save);
            }
            let tell = move |content| copies.update(move |s, _| s.add_clip(content));
            if let Err(e) = clipboard::watch(tell) {
                tracing::warn!("copies won't be remembered: {e:#}");
            }
        })?;

    let news = handle.clone();
    let glazewm = glimmer::start(glimmer::bridge::url_from_env(), move |event| {
        news.update(move |s: &mut Glint, _| s.apply(event));
    })?;

    let glazewm = Rc::new(glazewm);
    let commands = glazewm.clone();
    // Its first look at the shortcuts makes the file.
    let is_new = !is_snapshot && !shortcuts_file().exists();
    app.init(move || {
        let mut glint = Glint::default();
        if is_new {
            handle.update(Glint::welcome);
        }
        glint.window = Some(handle);
        glint.refresh = Some(refresh);
        glint.native = native;
        glint.glazewm = Some(commands);
        glint.save_clips = Some(save_clips);
        // It starts hidden.
        glint.rest();
        if let Some(folder) = folder {
            glint.folder = Some(folder.clone());
            let learned = |file: &str| {
                habits::Habits::load(&folder.join(file)).unwrap_or_else(|e| {
                    tracing::warn!("couldn't read {file}: {e:#}");
                    Default::default()
                })
            };
            glint.sources.habits = learned(habits::FILE);
            glint.sources.emoji_habits = learned(habits::EMOJI_FILE);
            glint.load_look();
            // There's nothing to go back to yet.
            glint.sources.has_older_look = false;
            let read = |file: &PathBuf| std::fs::read_to_string(file).unwrap_or_default();
            let (recent, position) = (folder.join("recent.txt"), folder.join("position.txt"));
            glint.sources.recent = read(&recent).lines().map(String::from).collect();
            glint.dragged_to = ui::parse_position(&read(&position));
            glint.recent_file = Some(recent);
            glint.position_file = Some(position);
            glint.shortcuts_file = Some(shortcuts_file());
        }
        glint
    })
    .run();
    glazewm.shutdown();
    Ok(())
}

/// What agents use to check their work: `look check FILE` and `look preview FILE PICTURE`. Neither
/// changes the look in use, and both work while Glint runs.
fn look_command(args: &[String]) -> anyhow::Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["check", file] => check(file.as_ref()).map(drop),
        ["preview", file, picture] => check(file.as_ref()).map(|glint| {
            let args = ["--snap", picture, "--scale", "1.5", "--t", "6"];
            let args = rune::tooling::Args::parse_from(args.map(String::from).to_vec());
            let app = rune::App::new(ui::app_spec())
                .window_options(WindowOptions {
                    transparent: true,
                    ..Default::default()
                })
                .compositor(effects::Effects::new(None))
                .init(move || glint);
            rune::tooling::headless(app, args);
        }),
        _ => Err(anyhow::anyhow!(
            "use: look check FILE, or look preview FILE PICTURE.png"
        )),
    };
    match &result {
        Ok(()) => println!("ok"),
        Err(e) => println!("{e:#}"),
    }
    // Printed already, and an error here would say it twice.
    std::process::exit(i32::from(result.is_err()))
}

/// A launcher wearing the look in `file`, with sample rows, if everything about the look works.
fn check(file: &std::path::Path) -> anyhow::Result<Glint> {
    anyhow::ensure!(file.is_file(), "there's no {}", file.display());
    let mut glint = Glint::default();
    glint.sources.look = look::load(file)?;
    glint.load_asset_now(&folder())?;
    glint.show_sample();
    Ok(glint)
}

/// Glint's folder, beside GlazeWM's and Glimmer's.
fn folder() -> PathBuf {
    files::home().join(r".glzr\glint")
}

/// The user's quicklinks, aliases and snippets.
fn shortcuts_file() -> PathBuf {
    folder().join("glint.toml")
}

/// The last exchange rates.
fn rates_file() -> PathBuf {
    folder().join("rates.json")
}

/// Every workspace in GlazeWM's config, as name and label.
fn workspaces() -> Vec<(String, String)> {
    let listed = RulesFile::from_env().and_then(|file| file.workspaces());
    listed.unwrap_or_else(|e| {
        tracing::warn!("couldn't read GlazeWM's workspaces: {e:#}");
        Vec::new()
    })
}

/// Loads the clipboard history from `folder`, then saves every change to it on its own thread.
fn keep_clips(folder: PathBuf, app: &AppHandle<Glint>, changes: Receiver<Vec<Clip>>) {
    let (mut store, clips) = match store::Store::open(folder) {
        Ok(opened) => opened,
        Err(e) => return tracing::warn!("copies won't be saved: {e:#}"),
    };
    app.update(|s, _| s.set_clips(clips));
    thread::spawn(move || {
        while let Ok(mut clips) = changes.recv() {
            // Only the latest matters.
            while let Ok(newer) = changes.try_recv() {
                clips = newer;
            }
            store.save(&clips);
        }
    });
}

/// Makes the folder for everything Glint remembers.
fn data_folder() -> Option<PathBuf> {
    let folder = folder();
    match std::fs::create_dir_all(&folder) {
        Ok(()) => Some(folder),
        Err(e) => {
            tracing::warn!("nothing will be remembered: {e}");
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
        let workspaces = workspaces();
        app.update(|s, _| {
            s.sources.workspaces = workspaces;
            s.set_files(index);
        });
        for id in ids {
            // Each icon is read once, whether or not it works.
            if with_icons.insert(id.clone()) {
                match apps::icon(&id) {
                    Ok(icon) => app.update(|s, _| s.set_icon(id, icon)),
                    Err(e) => tracing::debug!("no icon for {id}: {e:#}"),
                }
            }
        }
        load_rates(app);
        // Changing several files asks several times.
        if requests.recv().is_err() {
            return;
        }
        while requests.try_recv().is_ok() {}
    }
}

/// Loads saved exchange rates, and new ones if those are old.
fn load_rates(app: &AppHandle<Glint>) {
    let file = rates_file();
    let (mut rates, is_old) = world::saved_rates(&file);
    if is_old {
        match world::fetch_rates(&file) {
            Ok(fresh) => rates = Some(fresh),
            Err(e) => tracing::warn!("couldn't fetch exchange rates: {e:#}"),
        }
    }
    if rates.is_some() {
        app.update(|s, _| s.rates = rates);
    }
}
