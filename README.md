<p align="center">
  <img src="docs/banner.svg" alt="Swoop. Tell your desktop what to do." width="820">
</p>

<p align="center">
  A fast desktop agent for Linux, built for Arch.<br>
  You type or say what you want. Swoop looks at the screen, moves the mouse and presses the keys.<br>
  It runs on any <a href="https://openrouter.ai">OpenRouter</a> model that reads images, with your own key.
</p>

<p align="center">
  <a href="#install">Install</a> &nbsp;&nbsp;
  <a href="#use-it">Use it</a> &nbsp;&nbsp;
  <a href="#what-keeps-it-safe">Safety</a> &nbsp;&nbsp;
  <a href="#settings-and-themes">Settings</a> &nbsp;&nbsp;
  <a href="#how-it-works">How it works</a> &nbsp;&nbsp;
  <a href="https://swoop.inpriv.xyz">Website</a>
  &nbsp;&nbsp;
  <a href="https://cdn.jsdelivr.net/gh/Inpriv/swoop@main/docs/film.mp4">Watch the film</a>
</p>

![Swoop is asked for the cheapest train to Lisbon on Friday. It fills in the form, searches, sorts by price, marks the answer and says which train to take.](docs/demo.gif)

<p align="center"><sub>A real recording of Swoop driving a browser at normal speed, on a made-up train site. The model's replies were scripted for the camera.</sub></p>

## Why it feels quick

Most of the wait in a computer-use agent is the model. Swoop tries to waste none of the rest.

- **It starts before the model finishes.** Actions are short lines such as
  `click 512 340 Save`. Each one runs the moment its line is complete, while the
  next is still being written. Text appears letter by letter as it arrives.
- **It never sleeps for a fixed time.** After acting, it watches the screen and
  looks again as soon as things settle.
- **It talks to your compositor directly.** Screen capture, mouse and keyboard
  use native protocols inside one small Rust program.
- **It races when it has to.** If the fast model is slow to answer, a second one
  gets the same question and the first reply wins.

Swoop's own share is about **0.11 s per step**, or 0.16 s with the bar on screen.
That is from one click to the next, measured at 1080p on a two-core virtual
machine without a graphics card. On GNOME it was 0.35 s on that machine, because
GNOME passes the screen on more slowly without a graphics card. Your model's reply
time comes on top, and `swoop bench` measures that on your connection.

## Install

**From source:**

```sh
git clone https://github.com/Inpriv/swoop
cd swoop/packaging
makepkg -si
```

**From a ready-made package** (x86_64), when there is one under
[Releases](https://github.com/Inpriv/swoop/releases):

```sh
sudo pacman -U swoop-*-x86_64.pkg.tar.zst
```

Then set it up:

```sh
swoop key       # save your OpenRouter key, from openrouter.ai/keys
swoop doctor    # checks everything and says how to fix what's missing
swoop bench     # measures speed and click accuracy on your connection
```

Replug your mouse or reboot once. That lets Swoop notice when you take over.

### Update it

```sh
swoop update
```

It looks up the newest version, asks once, installs it and restarts Swoop. If there is
no ready-made package for that version, it builds one, which takes a few minutes the
first time. What it built stays in `~/.cache/swoop` (about 1 GB), so the next update is
quicker. You can delete that folder at any time. `swoop update --check` only looks.

### Bind it to a key

<details>
<summary><b>Hyprland</b></summary>

0.55 and later, in `~/.config/hypr/hyprland.lua`:

```lua
hl.bind("SUPER + SPACE", hl.dsp.exec_cmd("swoop"))
hl.bind("SUPER + SHIFT + SPACE", hl.dsp.exec_cmd("swoop voice"))
hl.bind("SUPER + Escape", hl.dsp.exec_cmd("swoop stop"))
```

0.54 and earlier, in `~/.config/hypr/hyprland.conf`:

```
bind = SUPER, SPACE, exec, swoop
bind = SUPER SHIFT, SPACE, exec, swoop voice
bind = SUPER, Escape, exec, swoop stop
```

</details>

<details>
<summary><b>Sway and i3</b></summary>

```
bindsym $mod+space exec swoop
bindsym $mod+Shift+space exec swoop voice
bindsym $mod+Escape exec swoop stop
```

</details>

<details>
<summary><b>niri</b></summary>

Inside `binds { }`:

```
Mod+Space { spawn "swoop"; }
Mod+Shift+Space { spawn "swoop" "voice"; }
Mod+Escape { spawn "swoop" "stop"; }
```

</details>

<details>
<summary><b>KDE Plasma</b></summary>

System Settings, Keyboard, Shortcuts, Add New, Command.

</details>

<details>
<summary><b>GNOME</b></summary>

Run `swoop settings`, open Shortcuts, click a button and press the keys. GNOME uses
Super+Space to switch keyboard layouts, so Super+Enter is a good choice.

</details>

Swoop starts itself on first use. To have it ready from login, run
`systemctl --user enable --now swoop` if your session starts
`graphical-session.target` (Plasma, or Hyprland and Sway through uwsm). Otherwise
start `swoopd` from your compositor's config.

### On GNOME

**GNOME asks before Swoop may see and use your screen.** The first time, it opens a
window called Remote Desktop. It says "An app", and that is Swoop. Turn on **Allow
Remote Interaction**, then press **Share**. With more than one monitor, click each
one that Swoop may use first. GNOME remembers your answer and asks again only when
you connect a different set of monitors.

While Swoop works, GNOME shows its orange screen sharing sign in the top bar. Click
it to stop Swoop on the spot.

**There is a small GNOME extension, and you should turn it on.** GNOME tells apps
nothing about your other windows. With the extension Swoop can switch to a window by
name, knows which monitor you are on, and asks before Enter sends a message in a chat
app. It also hides your own pointer while Swoop's is moving, so you see only one. Yours
is back as soon as you move the mouse, and when Swoop is done, asks you something or
quits. It answers only to Swoop. The package installs it. Log out and in once, then
run:

```sh
gnome-extensions enable swoop@inpriv.xyz
```

## Use it

| Command | What it does |
|---|---|
| `swoop` | opens or closes the bar |
| `swoop voice` | listens; a pause ends your sentence |
| `swoop stop` | stops right now |
| `swoop do open my downloads folder` | runs a task and follows it in the terminal |
| `swoop do --here …` | the same without the bar; it asks for your OK in the terminal |
| `swoop yes`, `swoop no` | answers when it asks for your OK |
| `swoop undo` | takes back what the last task changed |
| `swoop last` | shows what it did recently |
| `swoop settings` | opens the settings |
| `swoop update` | installs the newest version |

[The website](https://swoop.inpriv.xyz/#commands) shows every command and what it prints.

**In the bar,** just start typing. Enter starts the task, Esc or the × closes the bar.
Shift+Enter starts a new line, and the box grows with the text.

**Type `/` for a list of commands.** It narrows as you type. The arrows pick one, Enter
or Tab writes it into the box, and Enter again runs it. Esc closes the list.

| | |
| --- | --- |
| `/fix` | finds what's wrong on the screen and fixes it. Add a few words to say what |
| `/run COMMAND` | runs a shell command, after asking you, and says what came of it |
| `/undo` | takes back what the last task changed |
| `/last` | shows the latest tasks |
| `/clear` | starts fresh, without the earlier tasks in mind |
| `/voice` | listens instead |
| `/settings` | opens the settings |
| `/stop` | stops the running task |
| `/help` | shows all of this in the bar |

A command can also come last, on a line of its own below the text it is about.

**Change your mind halfway.** Press your `swoop` key or click the bar and type a
correction. It holds still while you type. With `swoop voice` it keeps working
while you talk.

**Take the mouse back.** Move it and Swoop lets go at once. It carries on when
you stop.

**Undo a task.** Press Undo when it's done, type "undo", or run `swoop undo`. Swoop
reads its own notes on the task, looks at the screen and goes backwards. Do it again
to go one task further back. It asks first when the task is more than half an hour
old. What was sent, paid or deleted for good stays that way, and Swoop tells you what
it couldn't put back.

### It shows you, too

Ask "where is…?" or "which one is…?" and it marks the answer on your screen.

![The cheapest train boxed, its details underlined, its price circled, and an arrow to the button that sorted the list](docs/marks.png)

The model picks the mark: a circle for a word or price, a box for a button, field
or whole area, a square for an icon, an underline for a sentence, an arrow for
something tiny. Swoop measures the thing itself, so the mark goes around all of it.

## What keeps it safe

![The bar turns yellow and asks before clicking Send, and before running a shell command](docs/asks.png)

- **It asks first.** The bar turns yellow and waits before anything that sends,
  deletes, pays or posts. The model is told to ask, and Swoop checks button names
  itself in case the model forgets.
- **Shell commands need your OK,** and you see the whole command. You can let
  specific ones through with `shell_allow` in the config.
- **It has limits.** A task stops at 80 steps or $0.50. Put a credit limit on
  your OpenRouter key as well.
- **Screenshots are never saved to disk.** Swoop keeps only a text log of your
  tasks, in `~/.local/state/swoop`.

Two things to know before you use it:

- **Screenshots of your screen go to OpenRouter and to the model's provider.** By
  default Swoop only uses providers that say they don't collect data.
- **No agent is immune to being tricked.** Swoop is told to treat text on the
  screen as content, not orders, and never to type passwords. A web page can still
  try to mislead it, so stay nearby when it is in your mail or your bank.

## Where it works

| Desktop | Status |
|---|---|
| Sway | Full test suite passes |
| GNOME on Wayland | Full test suite passes on GNOME 46. On GNOME 51 from Arch it works too, so far only tried in an emulator |
| X11 | Engine tests pass on Openbox, the bar and marks checked by eye |
| KDE Plasma 5.27 on Wayland | Tests pass, except that it can't type accented letters |
| KDE Plasma 6 on Wayland | Written for it, not tried yet |
| Hyprland, niri, river, Wayfire, labwc | Same protocols as Sway, not tried yet |

> [!NOTE]
> **Swoop is new.** All testing so far used a stand-in for OpenRouter that reads the
> real screenshots and answers from them. It has not been tested with live models
> yet. If you try it, [open an issue](https://github.com/Inpriv/swoop/issues)
> with your desktop, your model and the output of `swoop bench`. Good or bad, that
> helps the most.

## Settings and themes

![The settings window. On the left the models page, on the right the five themes](docs/settings.png)

`swoop settings` opens a window for models, themes, shortcuts, limits, voice and your
key. The sliders button in the bar opens it too. Every change is saved as you make it.

On GNOME it sets the shortcuts for you. Other desktops keep them in their own config,
so there it shows the lines to copy.

The window edits plain files in `~/.config/swoop/` and leaves your comments and your
own styles alone, so you can also change them by hand:

- `config.toml` has every setting. `swoop config` opens it.
- `instructions.md` holds your standing preferences, such as "Use Zen Browser.
  Reply to emails in Spanish."
- `style.css` changes the look.

![The bar in Catppuccin, Gruvbox, Nord and Rosé Pine colours](docs/themes.png)

Seven colours restyle everything, so matugen or pywal can write them for you:

```css
@define-color swoop_bar #1e1e2e;
@define-color swoop_mask #11111b;
@define-color swoop_text #cdd6f4;
@define-color swoop_quiet #a6adc8;
@define-color swoop_signal #f9e2af;
@define-color swoop_ink #11111b;
@define-color swoop_card #cdd6f4;
```

### Wallpapers

![Five wallpapers of the same hills at sunset, in Swoop, Catppuccin, Gruvbox, Nord and Rosé Pine colours](docs/wallpapers.png)

The backgrounds from the film are in [`wallpapers`](wallpapers), in 4K, one per theme:
[Swoop](wallpapers/swoop.jpg), [Catppuccin](wallpapers/catppuccin.jpg),
[Gruvbox](wallpapers/gruvbox.jpg), [Nord](wallpapers/nord.jpg) and
[Rosé Pine](wallpapers/rose-pine.jpg). A small script draws them, so you can make
your own size or add your own four colours:

```sh
cd wallpapers
python3 draw.py 2560 1440
```

### Pick your models

The settings window lists every model on OpenRouter that accepts images, with its
price. In the file it looks like this:

```toml
[models]
fast = "deepseek/deepseek-v4.1-flash-1214"   # does the work
smart = "google/gemini-3.6-flash"            # steps in when fast gets stuck or slow
```

Run `swoop bench` with a few names
to see which is quickest and most accurate from where you are.

Models write positions in different ways, and some are always off by the same amount.
The first time you use one, Swoop shows it eight pictures of buttons in the shape of
your screen. From the answers it works out how the model points, and corrects every
click after that. It takes a second or two, costs less than a cent, and happens again
when you move to a screen of another shape.

To go faster still, set `image_long_edge = 1024` for smaller screenshots, though
small text suffers. The number is for a 16:9 screen; an ultrawide gets a wider picture
of the same height. A lower `hedge_after_ms` brings in the second model sooner and
costs a little more.

## If something is off

Start with `swoop doctor`. After that:

- **Clicks land in the wrong place.** Run `swoop doctor`. "Pointer" says whether your
  desktop puts the pointer where Swoop wants it, and "Model" how many buttons your
  models hit in a quick test. If a model misses, compare others with `swoop bench`.
- **An app drops letters.** Raise `type_delay_us` in the config.
- **Hyprland refuses screenshots.** With `ecosystem.enforce_permissions` on, allow
  `/usr/bin/swoopd` to capture the screen.
- **You have more than one monitor.** Swoop works on the focused one. Set `output`
  to pin it. GNOME needs its extension for this, otherwise Swoop uses the main one.
- **GNOME should ask for permission again.** Delete
  `~/.local/state/swoop/gnome-permission`.

## How it works

![Look at the screen, the model starts writing, each finished line is a click, some typing or a scroll, watch until it settles, look again. Before a risky step it asks you first.](docs/loop.svg)

| Folder | What's inside |
|---|---|
| `crates/core` | the engine: capture, input, OpenRouter, the action language, safety checks |
| `crates/app` | `swoopd`: the bar, the on-screen pointer and the marks, in GTK 4 |
| `crates/cli` | the `swoop` command |
| `packaging` | PKGBUILD, desktop files, systemd unit, udev rule, GNOME extension |
| `tests` | end-to-end tests that drive the real programs |
| `wallpapers` | the five backgrounds and the script that draws them |

A few choices do most of the work. A click costs about 8 tokens as a text line,
against 50 or so as a JSON tool call. The prompt only ever grows at the end, so
providers can reuse what they have already read. Only the newest screenshot is
sent.

### Build and test

You need Rust, GTK 4 and gtk4-layer-shell. The end-to-end tests also use Sway,
wtype, and a system Python with PyGObject, NumPy and Pillow (set `SWOOP_PYTHON` if
that isn't `/usr/bin/python3`).

```sh
cargo build --release
cargo test

# End to end, on a headless Sway
sh tests/sway-session.sh /tmp/s1 &
. tests/env.sh /tmp/s1
python3 tests/scenarios.py
python3 tests/app_scenarios.py
python3 tests/settings.py

# Updating, against a stand-in for GitHub
python3 tests/update.py

# The desktop tests on a headless GNOME, with the package installed, because the extension
# answers only to the programs in /usr/bin. Also needs python-dbusmock
sh tests/gnome-session.sh /tmp/g1 &
. tests/env-gnome.sh /tmp/g1
export SWOOP_BIN=/usr/bin/swoop SWOOP_BINDIR=/usr/bin
sh tests/gnome_allow.sh
python3 tests/scenarios.py
python3 tests/app_scenarios.py
python3 tests/gnome_cursor.py
```

## Credits

The idea comes from OpenAI's Skydive, which does this on macOS and Windows. Swoop
is an independent project, not affiliated with OpenAI or OpenRouter.

The sounds in the film are public domain recordings by Ben Burnes, the Versilian
Community Sample Library and Meta Open Sound.

## Licence

[MIT](LICENSE). One protocol file from KDE is LGPL-2.1-or-later, see [NOTICE](NOTICE).
