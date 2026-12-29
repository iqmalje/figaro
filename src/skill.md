---
name: figaro-look
description: Customize the look of Figaro, the user's launcher on Windows - its theme, colors, font, border effect, or an animated background written as a shader. Use when the user asks to restyle, theme, reskin or animate Figaro or "my launcher".
---

# Customize Figaro

Figaro's look is data in `%USERPROFILE%\.glzr\figaro`. You may change exactly these:

- `look.toml`: the look in use.
- `backgrounds\*.wgsl`: animated backgrounds.

Leave everything else alone. The rest of that folder is the user's own data, and Figaro's program
and source aren't part of its look. If the user asks for something a look can't do, say so.

## Steps

1. Read `look.toml` if it's there, and keep what the user didn't ask to change.
2. Write a new background under a new name in `backgrounds`, rather than over an old one.
3. Write your look to a file outside that folder, such as a temporary one.
4. Check it. This prints what's wrong, or `ok`, and never changes the look in use:

   ```powershell
   & "$HOME\.glzr\figaro\figaro.exe" look check "C:\path\to\draft.toml" | Out-String
   ```

5. Look at it. This draws Figaro with it, a few seconds into the animation:

   ```powershell
   & "$HOME\.glzr\figaro\figaro.exe" look preview "C:\path\to\draft.toml" "C:\path\to\preview.png" | Out-String
   ```

   Open the picture. Check that text is easy to read and that it shows what was asked for.
6. When it's good, copy the draft to `look.toml`. Figaro wears it the next time it opens, and the
   user can go back with "Undo the last change" under "Customize Figaro".

