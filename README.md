<div align="center">

# ✨ Glint

**A launcher for Windows that opens instantly, learns what you mean, and wears whatever you dream up.**

One hotkey for your apps, files, windows, clipboard, sums and AI agent.<br>
Written in Rust, drawn on the GPU.

![Rust](https://img.shields.io/badge/Rust-2024-f74c00?logo=rust&logoColor=white)
![Windows 11](https://img.shields.io/badge/Windows-11-0078d4)
![Themes](https://img.shields.io/badge/themes-14_and_counting-a23bff)

<img src="assets/themes.webp" width="760" alt="Searching for Customize in Glint, then trying on themes live">

</div>

## Type anything

| You type | You get |
| --- | --- |
| `clau` or even `calude` | Claude, typo and all |
| `10 days ago` | The date |
| `100 usd in myr` | Today's rate |
| `gh rune` | A GitHub search, from your own quicklinks |
| `> npm run dev` | It runs in a terminal |
| anything else | Ask your AI agent right there, or search the web |

**Also in the box:** encrypted clipboard history with images · folder browsing with previews ·
window and workspace switching · snippets · emoji · screen color picker · screenshots · `winget`
install and uninstall · Windows settings pages · a stop button for programs that hang

Press <kbd>Ctrl</kbd> <kbd>K</kbd> on any result for more: rename, move, pin, copy the path, set an alias.

## 🔌 Bring your own agent

The first time it runs, Glint opens its setup. **Set up Glint** brings that back any time.

<div align="center">
<img src="assets/setup.webp" width="640" alt="Glint's setup, with Claude Code, Codex or another agent to pick">
</div>

- **Claude Code** or **Codex:** pick one that's installed. It uses your own plan, with no API key.
  Signed out of Claude? Glint opens your browser to sign in, then asks your question again.
- **Another agent:** any command that reads a question and prints its answer.

Your agent answers questions in the launcher and designs its looks. The choice is kept in
`~/.glzr/glint/glint.toml`, beside your quicklinks and snippets.

## 🧠 It learns you

Searched `roblox` and scrolled down to the one you wanted? Next time it's first. For `rob` and
`robolx`, too.

The idea is borrowed from [zoxide](https://github.com/ajeetdsouza/zoxide): what you pick often and
lately wins. Passing over an old favorite weakens it, so Glint keeps up when your habits change.
It all stays on your PC, encrypted for your Windows account.

## 🎨 Make it yours

<kbd>Ctrl</kbd> <kbd>,</kbd> opens **Customize**. Arrow through the themes to try each one on live.
<kbd>Esc</kbd> puts the old one back.

<div align="center">
<img src="assets/gallery.webp" width="860" alt="Twelve of Glint's themes, from Northern Lights to Sakura">
</div>

Backgrounds, borders of fire or lightning, fonts, corners, motion, blur: everything can be changed.
Or press **Surprise me**, or have it match your wallpaper.

### Or just describe it

> *slow koi pond at night with glowing lily pads, fully animated*

<div align="center">
<img src="assets/koi-pond.webp" width="420" alt="An animated koi pond behind Glint's list">
<img src="assets/neon-rain.webp" width="420" alt="Animated rain over a neon city behind Glint's list">
</div>

That sentence became the pond on the left in about a minute. Claude wrote the shader. The rainy
city on the right was made by an agent, too.

**Teach my agents to customize Glint** installs a skill, so you can ask from your coding agent
instead.

<details>
<summary><b>What stops an agent from breaking it?</b></summary>
<br>

A look is only data: one TOML file, and at most one drawing function.

```wgsl
fn paint(at: vec2f, size: vec2f, time: f32) -> vec3f
```

Glint checks it before wearing it:

- It can't reach files, the network or anything else in Glint.
- Endless loops are cut short, and anything over 4 ms a frame is refused.
- Brightness is capped, so text stays readable.
- A background that crashes Glint stays off until it's changed.

Agents check their own work with the same rules:

```powershell
glint.exe look check my-look.toml
glint.exe look preview my-look.toml picture.png
```

</details>

## Keys

| Key | Does |
| --- | --- |
| <kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>Space</kbd> | Open or close Glint |
| <kbd>↑</kbd> <kbd>↓</kbd> <kbd>Enter</kbd> | Pick |
| <kbd>Ctrl</kbd> <kbd>Enter</kbd> | The other action, such as a new window |
| <kbd>Ctrl</kbd> <kbd>K</kbd> | Everything else you can do with it |
| <kbd>Ctrl</kbd> <kbd>,</kbd> | Customize |
| <kbd>Esc</kbd> | Back |

## Better with GlazeWM, and Glimmer

Neither is needed. Glint is a whole launcher without them.

- **[GlazeWM](https://github.com/glzr-io/glazewm)** adds your workspaces: switch between them, move
  windows, and see which app is where.
- **Glimmer** is Glint's sibling, a workspace display and tray icon for GlazeWM. Same look, separate
  app.

## Build it

> [!NOTE]
> Glint is built with some of Glimmer's code, which isn't published yet. `Cargo.toml` points at a
> local copy, so for now Glint only builds on a PC that has one.

```powershell
cargo build --release
```

Put `target\release\glint.exe` in `~\.glzr\glint\`, where everything Glint remembers lives, and run
it. Setup takes it from there, including starting at sign-in.

<div align="center">
<br>
<sub>Built with <a href="https://github.com/anomalyco/rune">Rune</a>. Inspired by Raycast and zoxide.</sub>
</div>
