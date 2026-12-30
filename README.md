<div align="center">

# ✨ Figaro

**A launcher for Windows that opens instantly, learns what you mean, and wears whatever you dream up.**

One hotkey for your apps, files, windows, clipboard, and sums. AI if you want it.<br>
Written in Rust, drawn on the GPU.

![Rust](https://img.shields.io/badge/Rust-2024-f74c00?logo=rust&logoColor=white)
![Windows 11](https://img.shields.io/badge/Windows-11-0078d4)
![Themes](https://img.shields.io/badge/themes-14_and_counting-a23bff)

<img src="assets/themes.webp" width="760" alt="Searching for Customize in Figaro, then trying on themes live">

</div>

## Type anything

| You type | You get |
| --- | --- |
| `clau` or even `calude` | Claude, typo and all |
| `10 days ago` | The date |
| `100 usd in myr` | Today's rate |
| `gh rune` | A GitHub search, from your own quicklinks |
| `> npm run dev` | It runs in a terminal |
| anything else | Search the web, or ask your AI agent if you linked one |

**Also in the box:** encrypted clipboard history with images · folder browsing with previews ·
window and workspace switching · snippets · emoji · screen color picker · screenshots · `winget`
install and uninstall · Windows settings pages · a stop button for programs that hang

Press <kbd>Ctrl</kbd> <kbd>K</kbd> on any result for more: rename, move, pin, copy the path, set an alias.

## 🧠 It learns you

Searched `roblox` and scrolled down to the one you wanted? Next time it's first. For `rob` and
`robolx`, too.

The idea is borrowed from [zoxide](https://github.com/ajeetdsouza/zoxide): what you pick often and
lately wins. Passing over an old favorite weakens it, so Figaro keeps up when your habits change.
Emoji learn the same way, and `happy` finds 😀 without knowing it's called *grinning face*.
It all stays on your PC, encrypted for your Windows account.

## 🎨 Make it yours

<kbd>Ctrl</kbd> <kbd>,</kbd> opens **Customize**. Arrow through the themes to try each one on live.
<kbd>Esc</kbd> puts the old one back.

<div align="center">
<img src="assets/gallery.webp" width="860" alt="Twelve of Figaro's themes, from Northern Lights to Sakura">
</div>

Backgrounds, borders of fire or lightning, fonts, corners, motion, blur: everything can be changed.
Or press **Surprise me**, or have it match your wallpaper.

### Or just describe it, with an agent

> *slow koi pond at night with glowing lily pads, fully animated*

<div align="center">
<img src="assets/koi-pond.webp" width="420" alt="An animated koi pond behind Figaro's list">
<img src="assets/neon-rain.webp" width="420" alt="Animated rain over a neon city behind Figaro's list">
</div>

That sentence became the pond on the left in about a minute. Claude wrote the shader. The rainy
city on the right was made by an agent, too.

**Teach my agents to customize Figaro** installs a skill, so you can ask from your coding agent
instead.

<details>
<summary><b>What stops an agent from breaking it?</b></summary>
<br>

A look is only data: one TOML file, and at most one drawing function.

```wgsl
fn paint(at: vec2f, size: vec2f, time: f32) -> vec3f
```

Figaro checks it before wearing it:

- It can't reach files, the network or anything else in Figaro.
- Endless loops are cut short, and anything over 4 ms a frame is refused.
- Brightness is capped, so text stays readable.
- A background that crashes Figaro stays off until it's changed.

Agents check their own work with the same rules:

```powershell
figaro.exe look check my-look.toml
figaro.exe look preview my-look.toml picture.png
```

</details>

## 🔌 AI, only if you want it

No AI? No problem. Without an agent, Figaro shows nothing that needs one, and everything else works
the same: search, learning, themes, the lot.

Have one? The first time Figaro runs, its setup lets you link it. **Set up Figaro** brings that back any
time.

<div align="center">
<img src="assets/setup.webp" width="640" alt="Figaro's setup: shortcuts, a look, then an optional AI agent">
</div>

- **Claude Code** or **Codex:** it uses your own plan, with no API key. Signed out of Claude? Figaro
  opens your browser to sign in, then asks your question again.
- **Another agent:** any command that reads a question and prints its answer.
- **No AI:** hides all of it, even if you have an agent installed.

A linked agent answers questions in the launcher and designs its looks. The choice is kept in
`~/.glzr/figaro/figaro.toml`, beside your quicklinks and snippets.

## Keys

| Key | Does |
| --- | --- |
| <kbd>Alt</kbd> <kbd>Space</kbd> | Open or close Figaro |
| <kbd>Alt</kbd> <kbd>;</kbd> | Emoji, right above where you're typing |
| <kbd>↑</kbd> <kbd>↓</kbd> <kbd>Enter</kbd> | Pick |
| <kbd>Ctrl</kbd> <kbd>Enter</kbd> | The other action, such as a new window |
| <kbd>Ctrl</kbd> <kbd>K</kbd> | Everything else you can do with it |
| <kbd>Ctrl</kbd> <kbd>,</kbd> | Customize |
| <kbd>Esc</kbd> | Back |

The first two are yours to change: search for **Change shortcuts**, pick one, and press the keys you
want. If another app already has them, Figaro says so and keeps what you had.

Is <kbd>Alt</kbd> <kbd>Space</kbd> taken from the start, by PowerToys for example? Then Figaro opens with
<kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>Space</kbd> until it's free again, and tells you. Emoji have
<kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>;</kbd> the same way.

## Better with GlazeWM, and Glimmer

Neither is needed. Figaro is a whole launcher without them.

- **[GlazeWM](https://github.com/glzr-io/glazewm)** adds your workspaces: switch between them, move
  windows, and see which app is where.
- **[Glimmer](https://github.com/iqmalje/glimmer)** is Figaro's sibling, a workspace display and tray icon for GlazeWM. Same look, separate
  app.

## Get it

> [!WARNING]
> This is an **alpha**. It works, but expect rough edges, and updates are manual for now.

Download `figaro-…-setup.exe` from [Releases](https://github.com/iqmalje/figaro/releases) and run it.
It installs just for you, without administrator rights, and needs 64-bit Windows 11.

Windows may say it doesn't recognize the app, because the installer isn't signed yet. The release page
has its checksum, if you want to be sure of your download.

Uninstall it like any other app. Your looks, snippets and history stay in `~\.glzr\figaro` until you
delete that folder.

<details>
<summary>Build it yourself</summary>

With [Rust](https://rustup.rs) installed, this repo is all you need:

```powershell
cargo build --release
```

`installer\build.ps1` builds the installer too. It needs [Inno Setup 6](https://jrsoftware.org/isinfo.php).

</details>

## Where it's going

**macOS and Linux** are a goal for later. Rune, the toolkit Figaro is drawn with, already runs on both, so
the launcher's window, search, calculator, learning and looks should mostly carry over. These have to be
written again for each system:

- finding and starting apps, and their icons
- clipboard history, which Windows encrypts for you today
- switching windows, stopping programs, picking colors and starting at sign-in
- installing apps, which goes through `winget`
- the hotkey on Linux, where some desktops don't let apps listen for one

There's no date for it yet.

## Taking part

Found a bug or have an idea? [Open an issue](https://github.com/iqmalje/figaro/issues); everyone's welcome.
Pull requests are only open to the maintainer for now. [CONTRIBUTING.md](CONTRIBUTING.md) has the details.

<div align="center">
<br>
<sub>Built with <a href="https://github.com/anomalyco/rune">Rune</a>. Inspired by Raycast and zoxide.</sub>
</div>
