# Wilco

A fully local AI app in your Linux top bar.

Click the wing in the bar and a panel drops down. Ask a question, draw a picture from a few words, have a recording written out, have an answer read aloud, or call a model and talk it through out loud. Every model runs on your own graphics card or processor. Nothing you type, say or draw leaves the computer.

<p align="center">
<img src="docs/screens/panel.png" width="420" alt="The panel at rest: Standing by, three jobs (Talk it through, Draw, Write it down) and the field to ask in">
<img src="docs/screens/call.png" width="420" alt="A live call with MiniCPM5: the question on the tape, the answer filling word by word as it is said, the word in the air in red, and Mute, Hang up and Words">
</p>

## Contents

- [What it does](#what-it-does)
- [The crew](#the-crew)
- [Screens](#screens)
- [Requirements](#requirements)
- [Install](#install)
- [First run](#first-run)
- [Using it](#using-it)
- [Privacy](#privacy)
- [Use it from other apps](#use-it-from-other-apps)
- [Troubleshooting](#troubleshooting)
- [Building and testing](#building-and-testing)
- [Project layout](#project-layout)
- [Coming from Super Power Horse](#coming-from-super-power-horse)
- [Contributing](#contributing)
- [Licence and credits](#licence-and-credits)
- [Contact](#contact)

## What it does

- **Ask.** Type and press Enter. The answer streams in under the face of the model that wrote it, with each step shown as it happens: reading the question, loading the model, thinking, writing. Paste a photo or a screenshot and the model that reads pictures looks at it.
- **Draw.** Press Tab, describe a picture, press Enter. It is drawn on your graphics card with [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) and saved in `~/Pictures/Wilco`.
- **Write it down.** Drop a recording or a video on the panel, or paste its path. The words come back as text, piece by piece, with their times.
- **Read aloud.** Any answer can be read aloud with a local voice.
- **Call.** Press Ctrl+Space, or the round button, and talk. The model's face fills the panel, your words land on the tape as you say them, and the answer fills in word by word as it is spoken. Talk over it to cut in. Hang up and the call stays in the panel as a card, and in Sessions as a tape you can read back.
- **Dictate.** The microphone in the field types what you say, for you to send.
- **Documents.** Type `/doc`, or press the document icon, and add up to 10 files: `.txt`, `.md`, `.pdf` and `.docx`. They are read on this computer, and the answer says which file and page each part came from. When the files are too big for the model, only the passages that match the question go in.
- **Browse.** Type `/browse` and a task. The crew drives its own browser, with a fresh profile, never yours, reads pages as text, and asks before it sends anything or goes to a new site. **Take over** hands you the browser; saved logins are sealed with your keyring. Other apps can use it too, through `wilco browse` or MCP.
- **Workshop.** A coding agent on a project folder of yours, in a sandbox, with Keep, Undo and Commit at the end.
- **Library.** Every model gets a portrait card with its own name, face and line; add more from Hugging Face, ModelScope, a link or a file, with a check that it fits this computer.
- **Use this computer.** Type `/pc`. In this version Wilco works only on a private desk: a small desktop of its own in a window, which it cannot reach out of. You open the apps it needs; it asks before every click and every key. Its screenshots are never kept.
- **Tools need a model that can call them.** The panel checks a model the first time a tool needs it and offers **Add a model** if none can.
- **One address for other apps.** Wilco serves your models at `http://127.0.0.1:4321` with the OpenAI API and the Messages API.

## The crew

Every model Wilco knows is a member of the crew, with a portrait, a name and a line:

| Crew member | Model | Job |
|---|---|---|
| The marshal | MiniCPM5 15B-A2.5B | The everyday model, the one you ask first |
| The old sheriff | Qwen3.6 35B-A3B | Slow and careful; reads pictures |
| The tracker | Gemma 4 26B | Reads a photo down to the small print |
| The mapmaker | Inkling 2 Mini | Sees, then reasons it out |
| The courier | LFM3 1.7B | Quick, short answers |
| The stable hand | Nanbeige 3B | Quick, and always ready |
| The saloon keeper | Gemma 4 E2B | Easy to talk to |
| The telegraph clerk | Cohere Transcribe | Writes down speech |
| The singer | Kokoro 82M | Reads aloud |
| The painter | FLUX | Draws |
| The robot | LFM3 Omni | Hears you and answers aloud |

You do not need all of them. Wilco picks a starter set that fits your machine, shows the size and licence of each model before anything is downloaded, loads whoever the job needs and lets the rest sleep. Any GGUF model [llama.cpp](https://github.com/ggml-org/llama.cpp) can run works too; a model you add yourself gets the plain wing in place of a portrait.

![The crew: a portrait card per model, lit while in memory, with the graphics card and memory drawn as two holds holding the loaded models by size](docs/screens/crew.png)

## Screens

<p align="center">
<img src="docs/screens/call-card.png" width="420" alt="After hang up: the call card with the face, the length, who talked when, the last three lines, Open and Copy">
<img src="docs/screens/memory.png" width="420" alt="The cargo hold: the graphics card and the memory, a row per model with its face and its own bar, the one loading in red, the free room, heat and power">
</p>

The panel after a call, and the cargo hold: what sits in the graphics card and the memory right now, with Unload and Stop on every row.

![Sessions: every conversation, call, picture, recording and spoken text, each with its crew face and a tile for its kind](docs/screens/sessions.png)

Sessions keeps everything, grouped by day. Each kind opens as its own page. A call opens as its tape: who talked when, every line with its time, and where you cut in.

![A voice call kept as a session: the portrait, a strip of who talked when, and each line with its time, a cut answer faint after the cut](docs/screens/session-call.png)

This computer shows a gauge for the graphics card and one for the memory, each model's share of it, and what is free.

![This computer: two gauges, the graphics card and the memory, with each model's arc, its face and size, and the rows under them](docs/screens/computer.png)

Each model has a dossier: what it can do, its context, size, licence and maker, the jobs it does, where it would sit in memory, and a test flight that measures its speed on this machine.

![The dossier of Qwen3.6: the portrait, the facts, a finished test flight at 21.4 tokens a second, and where it would sit](docs/screens/dossier.png)

![Settings: start with the computer, the shortcuts to ask and to talk, how long models stay awake, how many at once, and Quit](docs/screens/settings.png)

## Requirements

- **Linux on x86-64.** Wilco runs on Wayland desktops with layer-shell: Hyprland, Sway and other wlroots desktops, and KDE. It sits in the bar as a tray icon, and as a bar widget where the bar takes one. Arch is packaged first; other distributions build from source for now.
- **A graphics card helps a lot.** NVIDIA cards get the CUDA build of llama.cpp (CUDA 13 or 12, picked by the driver; `nvidia-utils` lets Wilco find the card). AMD and other cards get the Vulkan build. Without a card everything runs on the processor, slower. A 4 GB laptop card is enough for the everyday models, one heavy model at a time.
- **Disk.** The program is small. The engine it fetches on first start is about 650 MB with CUDA (less for Vulkan or the processor). Models take the room: the smallest set (one quick model) is 1.7 GB, the full starter pack for a 4 GB card about 34 GB.
- **For some jobs:** `ffmpeg` (recordings and videos into words), `pipewire-audio` (reading aloud and calls, through `pw-play`), `xdg-utils` (opening pictures and folders).

## Install

### Arch (AUR)

```sh
yay -S wilco          # or any AUR helper
```

Until the package is on the AUR, build it from the PKGBUILD in this repository. It builds the tagged release:

```sh
git clone https://github.com/superbird-labs/wilco
cd wilco/packaging/arch
makepkg -si
```

This installs `/usr/bin/wilco`, the launcher entry, the icon and the optional Omarchy bar widget in `/usr/share/wilco/omarchy`.

### From source

You need [Rust](https://rustup.rs) (stable) and the WebKitGTK, GTK and layer-shell libraries:

```sh
sudo pacman -S --needed base-devel webkit2gtk-4.1 gtk3 gtk-layer-shell libayatana-appindicator
git clone https://github.com/superbird-labs/wilco
cd wilco
cargo build --release -p wilco --features tauri/custom-protocol
install -Dm755 target/release/wilco ~/.local/bin/wilco
wilco --version
```

The panel and the full app (`ui/`) are built into the binary, so there is nothing else to copy. The first build fetches ONNX Runtime for the small listening models, so it needs the network once.

### macOS

Apple silicon, macOS 14 or later. Download `Wilco_<version>_aarch64.dmg` from the releases page, open it and drag Wilco to Applications. Wilco lives in the menu bar, with no Dock icon. A build that is not signed yet opens with right-click, Open, the first time only (on macOS 15, open it once, then allow it in System Settings, Privacy and Security). Your screen needs Screen Recording and Accessibility; Wilco explains before macOS asks. A signed build keeps those two permissions across updates; an unsigned one asks again after each new download.

### Windows

Windows 10 or 11 on x64. Download the `.msi` or the setup `.exe` from the releases page and run it. For a build that is not signed yet, SmartScreen shows a warning: choose More info, then Run anyway. The Workshop needs [Git for Windows](https://git-scm.com/download/win), whose Git Bash runs its commands; Windows has no sandbox for the Workshop, so every command asks first, whatever the approval setting says. Browse needs Chrome, Edge or Brave installed.

### The bar widget (optional, for the Omarchy bar)

```sh
mkdir -p ~/.config/omarchy/plugins
ln -s /usr/share/wilco/omarchy/superbirdlabs.wilco ~/.config/omarchy/plugins/
omarchy plugin enable superbirdlabs.wilco --section right
```

Built from source? Link `desktop/omarchy/superbirdlabs.wilco` from your checkout instead.

To start Wilco with the desktop, turn on **Start with the computer** in Settings (or run `wilco autostart on`). To open the panel from a key, set the shortcut in Settings or bind `wilco toggle` in your Hyprland bindings; `wilco talk` opens it straight into a call.

## First run

Run `wilco`. The wing appears in the bar.

1. Wilco reads the machine: graphics cards, memory, and what other programs hold on the card.
2. It downloads the official llama.cpp build for that machine into `~/.local/share/wilco/engines` and checks it against the sha256 GitHub publishes.
3. It looks for models you already have (`~/models`, `~/Downloads`, and the LM Studio, llama.cpp and Hugging Face folders) and uses them where they are.
4. With no model yet, the panel offers **Get the starter pack** for your machine or **Just talk for now** (one 1.7 GB model), with the size, the time and each model's licence shown before anything is fetched.

The drawing engine comes the first time you draw, the voice (about 270 MB) the first time something is read aloud, and the two small listening models (11 MB) the first time you call. Every download is checked, carries on where it stopped, and never replaces a file you already have.

## Using it

### The panel

| Key | What it does |
|---|---|
| Enter | Send, or draw when Draw is on |
| Shift+Enter | A new line |
| Tab | Draw on or off |
| `/` or `+` | What can be added or done: a photo or screenshot, a recording to write out, Draw, Talk out loud |
| Ctrl+V | Paste a screenshot for the model that reads pictures |
| Ctrl+Space | Start a call |
| Ctrl+N | A new conversation |
| Esc | Close a menu, hang up, or put the panel away |

The header has the model picker, the cargo hold (what is in memory, with Unload and Stop) and Open the full app. The footer says who is ready and has History and New conversation.

### The full app

`wilco open`, or the expand button in the panel.

- **Today:** today's sessions, recent pictures, and who is aboard.
- **Sessions:** every conversation, call, picture, recording and spoken text, grouped by day, each opening as its own page. Search finds what was said.
- **Pictures:** what Wilco drew and the photos you asked about.
- **Models:** the crew, the holds, a dossier per model with a test flight, and **Add a model**, which searches Hugging Face, says how each model fits this computer and downloads the right size.
- **Roles:** which model does which job, and the voice.
- **This computer:** the graphics card and memory gauges, the processor, heat and power.
- **Settings:** General (start with the computer, shortcuts, sleep, models at once, Quit), Voice, Memory, Pictures, Privacy and About.

### Browse, the Workshop and the Library

**Approvals.** One switch, in Settings and as a chip on the trail, sets what Browse, the Workshop and Use this computer ask you first: **Ask for risky** (the default) asks before what is on each one's risky list, and **Approve all** lets the rest run on its own. Some things ask whatever it says: in Browse sending, a new site, a download, an upload and a saved login; every action on your own screen; and every action an app outside Wilco asks of the browser. `sudo` and leaving the project are never done.

**Browse.** Type `/browse` and a task, such as "download my last invoice from linia.ro". The crew drives a Chromium-family browser on the private desk, with a fresh profile of its own, never yours. It reads pages as text and acts on what it reads; page text is information to it, never instructions. It always asks before it sends anything, goes to a site the task did not name, saves a download or attaches a file; for the rest, choose **Ask for everything** or **Ask for risky**. It never types a password: sign in by hand with **Add a login**, press **Save this login**, and pick it for a job (the login is sealed with a key in your keyring). Downloads land in `Downloads/Wilco/<date> <task>/` and are never opened; a PDF offers **Read it**, which reads it into Documents. **Take over** gives you the browser at any time, and **Stop** ends the job.

**The Workshop.** Open **Workshop** in the full app, pick a project folder (or make a new one), type a task, and the work model (Qwen3.6 unless you choose another) does it there: it reads, searches, edits, runs commands and tests, and uses git, while the file tree, the code view and the terminal follow it live. Choose how much it asks with one tap, remembered per project: **Ask for everything**, **Ask for risky** (the default: edits and tests run on their own; deleting many files, installing, rewriting history, or touching `.env` and git hooks ask first), or **Free in the sandbox**. Leaving the project and `sudo` are refused in every mode. Commands run in a bubblewrap sandbox inside a systemd scope (6 GB of memory, a low share of the processor), and a command is stopped after 10 minutes unless you press Extend. Every job starts with a snapshot of the project, your staged and unstaged work included: at the end, **Keep**, **Undo this job** (with your own edits kept, or put back too), **Commit** (the message drafted for you to change), or **Go on**; an undone job can be redone from Sessions. Type your own commands in the terminal under it (same sandbox), or pin a file in the code view and edit it there (Ctrl S saves). From the panel, `/code <task>` starts a job on the project used last and follows it there. Each job is kept in Sessions with its steps, diffs and its full command log. The workshop needs `bwrap` (bubblewrap), `ip` (iproute2) and systemd's user session; `pasta` (passt) gives it the internet when you turn that on, with this computer's own addresses and local network refused. The one thing a job with the internet on can still reach on this computer is its name lookup (DNS), which pasta relays on port 53 to the resolver the computer already uses; nothing else on it or the local network. A shell already open keeps the addresses it started with until it restarts (Ctrl C does that).

**The Library.** In the full app for Linux, Models is now the Library: a wall of portrait cards, one per model, each with its own name, face and a line of character, what the model does (talks, sees, hears, speaks, draws) and how it fits this computer. The faces come from a set of 119 portraits that ships with the app (`ui/dropdown/look/art/set`); a model keeps the face it was given for good, and **Make it yours** changes its name, face or line, which are kept on your computer and used in the panel too. **Add a model** looks on Hugging Face or ModelScope, takes a link to a `.gguf` file, or takes a file from this computer (copied, or used where it is; the original is never moved), and shows how each would fit before anything is fetched or copied. A published checksum is always checked; a link that publishes none says so before you say yes.

### The command line

| Command | What it does |
|---|---|
| `wilco` | Start Wilco in the bar |
| `wilco toggle` | Open or close the panel |
| `wilco talk` | Open the panel in a call |
| `wilco open [settings]` | Open the full app, or its Settings |
| `wilco unload-all` | Give back the memory every model holds |
| `wilco autostart on\|off` | Start Wilco with the computer, or not |
| `wilco quit` | Stop Wilco and its engine |
| `wilco machine` | What this computer has |
| `wilco models` | The models here and the names you can call them by |
| `wilco key` | The key other apps need |
| `wilco connect [tool]` | Setups to paste for coding tools, opencode, Zed or any OpenAI app |
| `wilco get starter\|talk\|listen` | Download models without the app, on a computer with no desktop: shows each model's size and licence, asks, then fetches them checked and resumable; `--yes` skips the question |
| `wilco serve` | Run the models without the app, until Ctrl+C |
| `wilco draw <words>` | Draw a picture into `~/Pictures/Wilco` and print where |
| `wilco listen <file>` | Print the words spoken in a recording or video |
| `wilco speak <words>` | Say the words out loud; `-o out.wav` writes them to a sound file instead |
| `wilco browse <verb> … --as <app>` | Drive the crew's browser from another app; `wilco browse mcp` serves the same as MCP tools |
| `wilco --version` | Which version this is |

### Models

Models live in `~/models` (set `models_dir` in `~/.config/wilco/config.json` to use another folder); voices go in `~/models/voices`. If you already have `~/.config/llama/models.ini`, its models and settings are read, never changed. Idle models leave memory after ten quiet minutes (change it in Settings).

Ask for a model by its job and the name keeps working when a better model lands:

| Name | Job |
|---|---|
| `talk` | The everyday model (the default when `model` is left out) |
| `talk-careful` | Slower, more careful |
| `see` | Reads pictures |
| `quick` | Short answers, fast |

Real model ids work too.

## Privacy

- Everything runs on this computer. The address, the engine and the voice listen on `127.0.0.1` only.
- The only network traffic is downloads you start (models, voices) and the engines and listening models fetched the first time they are needed. Engines are checked against GitHub's published sha256 and models against Hugging Face's before they are used.
- Browse is the one other thing that goes out: the pages it opens for a task you give it, through Wilco's fence, which never lets the crew's browser reach this computer or your home network (except a home-network site you add as a login).
- Workshop jobs run in a sandbox that can write only the project folder. The internet is off unless you turn it on, and your own machine's services stay out of reach.
- Wilco never types into a field it knows is a password field. This is best effort, not a guarantee.
- No account, no telemetry.
- What is kept, and where:
  - Settings and the key: `~/.config/wilco/config.json`, readable only by you.
  - Sessions: `~/.local/share/wilco/sheets`, one folder per conversation or call. Delete removes the folder; Settings, Privacy clears them all.
  - Pictures: `~/Pictures/Wilco`, or the folder you pick.
  - Engines and the engine's log: `~/.local/share/wilco/engines`, `~/.local/share/wilco/run`.
  - A recording you write down is never copied; only its words are kept.

## Use it from other apps

`wilco connect` prints the address, the key and setups to paste. Anything that speaks the OpenAI API works:

```sh
curl http://127.0.0.1:4321/v1/chat/completions \
  -H "Authorization: Bearer $(wilco key)" \
  -H "Content-Type: application/json" \
  -d '{"model": "talk", "messages": [{"role": "user", "content": "Why is the sky orange at sunset?"}]}'
```

```sh
export OPENAI_BASE_URL=http://127.0.0.1:4321/v1
export OPENAI_API_KEY=$(wilco key)
```

The address answers `/v1/chat/completions`, `/v1/messages` (streaming, pictures and tools), `/v1/models`, `/v1/audio/speech` and `/v1/audio/transcriptions`. Coding tools that use `/v1/messages` are set up with `wilco connect`; model names they send on their own are answered by `talk`. The port is `gateway_port` in `~/.config/wilco/config.json` (4321 unless changed).

## Troubleshooting

- **Nothing in the bar.** Check the widget is linked and enabled (`omarchy plugin enable superbirdlabs.wilco --section right`) and that `wilco` is running.
- **It says the engine did not start.** Read `~/.local/share/wilco/run/engine.log`. On NVIDIA, check `nvidia-smi` works; without it Wilco falls back to Vulkan or the processor.
- **"No room on the graphics card".** Wilco offers to unload the biggest other model and go on. You can also unload one from the cargo hold, or pick a smaller model.
- **Reading aloud or a call is silent.** Install `pipewire-audio`.
- **A recording will not open.** Install `ffmpeg`.
- **Another app gets 401.** Use the key from `wilco key`; it is kept across updates.
- **The settings file is damaged.** Wilco says so and does not replace it, so the key your apps use is not lost. Fix or delete `~/.config/wilco/config.json`.
- **An older Wilco is still running.** `wilco quit`, then start it again.
- **The Workshop says AppArmor stops its sandbox, or stops pasta.** Ubuntu 23.10 and later refuse the user namespaces bubblewrap and pasta make. The .deb loads a profile for each that allows it; with an AppImage, a build from source, or another profile in the way, load pasta's yourself:

  ```sh
  sudo tee /etc/apparmor.d/wilco-pasta >/dev/null <<'EOF'
  abi <abi/4.0>,
  include <tunables/global>
  profile wilco-pasta /usr/bin/pasta{,.avx2} flags=(unconfined) {
    userns,
    include if exists <local/wilco-pasta>
  }
  EOF
  sudo apparmor_parser -r /etc/apparmor.d/wilco-pasta
  ```

  For bubblewrap, the same with `bwrap` for `pasta` in the names and `/usr/bin/bwrap` for the path. Jobs without the internet work either way. What these profiles loosen: each is `unconfined` apart from allowing user namespaces, and only for `/usr/bin/bwrap` and `/usr/bin/pasta`, for everyone on this computer. If another profile also covers `/usr/bin/bwrap` or `/usr/bin/pasta` (a distribution's own, say Ubuntu's `bwrap-userns-restrict` in some releases), the two on one path make AppArmor refuse the program for ordinary users, even though each allows user namespaces (tested on Ubuntu 24.04: bwrap fails with `Couldn't write to /proc/self/uid_map`). The Workshop then says so and names the other profile's file. Remove ours with `sudo apparmor_parser -R /etc/apparmor.d/wilco-bwrap && sudo rm /etc/apparmor.d/wilco-bwrap` (the same for `wilco-pasta`); the other profile's own rules then apply, and if it does not allow user namespaces, add `userns,` to its local file.

## Building and testing

```sh
cargo build
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                        # no network, no graphics card needed
(cd ui/test && npm ci && npm test)            # the panel and the full app in headless Chromium
tools/check-no-horse.sh                       # the old name is gone from the product
```

The UI tests drive the real pages in Chromium through `playwright-core`, with the app's commands stubbed. They need a Chromium for Playwright (`npx playwright-core install chromium`).

The `tools/check-*.sh` scripts run the real app headless in a private sway with its own runtime folder, data folder and sound server, so they never touch your desktop, microphone, speakers or pictures. Most need a built binary and a folder for screenshots, and some need real models:

```sh
cargo build
tools/check-desktop.sh target/debug/wilco /tmp/shots       # the panel in an invisible sway
tools/check-end-to-end.sh target/debug/wilco /tmp/shots    # a real question, start to quit
tools/check-draw.sh target/debug/wilco /tmp/shots "a lighthouse at dusk"
tools/check-speak.sh target/debug/wilco                    # spoken words heard back, never out loud
tools/check-connect.sh target/debug/wilco                  # /v1/messages for real
tools/check-package.sh                                     # builds the Arch package and runs it headless
```

The comment at the top of each script says what it needs.

## Project layout

```
crates/wilco-core   machine, engines, models and the catalog, router, gateway, listening, speech, drawing, config
crates/wilco        the app and the wilco command: tray, panel, full app, engine thread, sessions, pictures, settings
ui/dropdown         the panel: plain HTML, CSS and JS; look/ holds the fonts, icons, crew and art
ui/app              the full app's pages
ui/test             the UI tests (node:test and playwright-core)
desktop/omarchy     the optional bar widget for the Omarchy bar
assets/wing         the wing mark and its tray icons
packaging           the Arch PKGBUILD, desktop entry and icon
tools               headless checks, the desktop migration and the wing builder
docs/screens        the pictures in this README
```

## Coming from Super Power Horse

Wilco is the same app under a new name. On its first start it moves `~/.config/super-power-horse` and `~/.local/share/super-power-horse` to `~/.config/wilco` and `~/.local/share/wilco` (renamed in place, never copied), so your key, models, voices, engines and sessions come along. Old pictures stay in `~/Pictures/Super Power Horse` and still open, and Settings can move them. The `horse` command works for this release. On Omarchy, `tools/migrate-desktop.sh` swaps the bar widget and the autostart line, backing up what it changes (`--dry-run` shows what it would do).

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) for the setup, the tests and the rules of the product, and [SECURITY.md](SECURITY.md) to report a security problem privately. Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).

## Licence and credits

Wilco is MIT licensed, see [LICENSE](LICENSE).

- [Archivo](https://github.com/Omnibus-Type/Archivo), SIL Open Font License 1.1 (`ui/dropdown/look/fonts/OFL-Archivo.txt`).
- [Lucide](https://lucide.dev) icons, ISC (`ui/dropdown/look/LICENSE-lucide.txt`).
- [llama.cpp](https://github.com/ggml-org/llama.cpp) (MIT) runs the models and the voices; [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) (MIT) draws. Both are fetched as their official builds, not bundled.
- [ONNX Runtime](https://github.com/microsoft/onnxruntime) through the [ort](https://github.com/pykeio/ort) crate (MIT), with [Silero VAD](https://github.com/snakers4/silero-vad) (MIT) and [Smart Turn v3](https://github.com/pipecat-ai/smart-turn) (BSD 2-Clause) to hear when you have finished talking.
- [Tauri](https://tauri.app) (MIT or Apache-2.0) for the window and the tray.
- The models keep their own licences. Wilco lists each one in plain words before it downloads anything.

## Contact

superbird labs, [hello@superbirdlabs.com](mailto:hello@superbirdlabs.com).

Talk's listening models and the library that runs them: [Silero VAD](https://huggingface.co/onnx-community/silero-vad) (MIT), [Smart Turn v3.2](https://huggingface.co/pipecat-ai/smart-turn-v3) (BSD 2-Clause), and [ONNX Runtime](https://github.com/microsoft/onnxruntime), built in through the [ort](https://github.com/pykeio/ort) crate (both MIT). LFM3-Omni, a model that hears and answers aloud, is under the LFM Open License 1.0; the app never fetches it.

Browse's page helpers come from superworkspace's browser package (`dom.js` verbatim, and the files that port its design), superbird labs' own project, contributed under Wilco's MIT licence; its ref and snapshot rules follow ego-lite, MIT, whose notice is in [`crates/wilco-core/src/browse/LICENSE-ego-lite.txt`](crates/wilco-core/src/browse/LICENSE-ego-lite.txt). Which files each covers is in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
