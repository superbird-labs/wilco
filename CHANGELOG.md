# Changelog

All notable changes to Wilco are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

<<<<<<< ours
## Unreleased

### Added

- Browse: `/browse` and a task, and the crew drives its own Chromium-family browser with a fresh profile, behind a network fence. It reads pages as text, asks before sending anything or going to a new site, and hands you the browser with Take over. Saved logins are sealed with your desktop keyring; you sign in yourself and Wilco never sees what you type. Downloads ask first and land in Downloads/Wilco; uploads take only files you pick. With no browser installed, it offers to get one, and asks first.
- Other apps can drive Browse with `wilco browse <verb> --as <app>` or `wilco browse mcp`; every action they ask for gets its own card.
- The Library: a portrait card per model with its own name, face and line ("Make it yours"), 119 faces to pick from, and Add a model from Hugging Face, ModelScope, a link or a file on this computer, with a fit check before anything is fetched.

### Removed

- `/web`: Browse reads the web now.

## [0.10.0] - Unreleased

Super Power Horse is now Wilco, with a new look.

### Added

- The night look: Archivo, the wing, the red Echo on one headline per view, a star field and grain, red only on what is live, and Lucide icons. The wing lifts and flies in the bar and the panel while Wilco works.
- The crew: every known model has a portrait, a name and a line (MiniCPM5 the marshal, Qwen3.6 the old sheriff, LFM3 the courier, Kokoro the singer, and more). The face of the model that answers heads each answer, and small faces appear wherever a model is named.
- The panel at rest: "Standing by.", three jobs (Talk it through, Draw, Write it down) and today's sessions.
- The trail: each step of an answer as a tile with its own icon (read the question, load the model, think, write), the live one in red, the model's thoughts as they come, folding into one line when done. A failed step says why; when the graphics card is full it offers to unload the biggest other model and go on.
- Answer actions (Read aloud, Copy, Again) and a log line with the model and the time taken.
- Load and unload: the model picker in the panel lists who is aboard and who is asleep, with Load, Unload and Stop on every row and Unload all. The model that is answering cannot be unloaded from under it.
- The machine popover: graphics card and memory, heat and power, and the models in them.
- The full app: Today (today's sessions, recent pictures, and who is aboard with Stop, Unload and Load one), Sessions grouped by day, Pictures, the Models crew board with the bay (the graphics card and memory drawn as two holds, with the loaded models in them by size), a dossier per model with a test flight, Add a model, Roles with the crew, This computer and Settings.
- The measured speed of each answer.
- The live call: Ctrl+Space or the round button calls the model. Its face fills the panel; your words land on the tape as you say them, and the answer fills in word by word as it is spoken, the word in the air in red. Talk over it to cut in: the tape marks where, and only what was said is remembered. Mute, Hang up and Words. After hang up the call stays in the panel as a card (face, length, who talked when, the last three lines, Open and Copy), and the model remembers it for the next question.
- Sessions per kind: every row has the crew face, a tile for its kind, the model and the length, and each kind opens as its own page. A call is its tape (a strip of who talked when, each line with its time, a cut answer faint after the cut), a picture is the drawing with what the painter was given, a recording is the clerk's page with its strip and the words with their times. Search finds what was said in a call and what a drawing was given.
- The memory view: the cargo hold in the panel and This computer show the graphics card and the memory, a row per model with its face beside its own bar, the one loading in red with the room still to come outlined, the desktop and other programs, and the free room. This computer heads it with a gauge per memory, each model's arc as long as its share.
- Model facts: each dossier says what the model can do (talk, think, see pictures, use tools), its languages, context, size, quantisation, licence and maker, read from its file and its model card, and its speed here once a test flight has measured it.
- Settings: General (start with the computer, the shortcuts to ask and to talk, how long models stay awake, how many at once, Quit), Voice, Memory, Pictures (the folder, and moving the old pictures), Privacy (what is kept, Clear sessions) and About.
- Documents: `/doc` reads up to 10 `.txt`, `.md`, `.pdf` and `.docx` files on this computer, and each answer says which file and page it used. Big files send only the passages that match the question.
- Read a web page: `/web` fetches one page only after you press Get this page, with no cookies or scripts; links the model suggests ask again. Redirects stay on the same site, and addresses on your own network are refused.
- Use this computer: `/pc` works on a private desk, a desktop of its own in a window. You open the apps; every click and key asks first, and screenshots are never kept.
- A tool check: the first time a tool needs a model, the panel checks the model can call tools, and offers Add a model when none can.
- `wilco talk`, `wilco unload-all`, `wilco autostart on|off` and `wilco open settings`.
- `tools/check-no-horse.sh`, which fails if the old name is left anywhere a person can see it.

### Changed
=======
Installers for macOS and Windows.

- macOS (Apple silicon, macOS 14 or later): a `.dmg` with Wilco in the menu bar and no Dock icon. It asks for the microphone, and for Screen Recording and Accessibility only for Your screen.
- Windows 10 and 11 (x64): an `.msi` and a setup `.exe`.
- CI builds both on every push. They are signed (and notarized on the Mac) once the signing keys are added; until then they are built unsigned, and the job says so.

Super Power Horse is now Wilco.
>>>>>>> theirs

- The command is `wilco`, with every subcommand as before. `horse` still works for this release, as a link to `wilco`.
- Settings and data move on the first start: `~/.config/super-power-horse` becomes `~/.config/wilco` and `~/.local/share/super-power-horse` becomes `~/.local/share/wilco`, renamed in place, never copied. If both exist, the new one is used and nothing is deleted; if the old one is on another disk it stays where it is, is used there, and the log says so. Settings that pointed into the old data folder are pointed into the new one. The key is kept, so apps already set up keep working.
- New pictures go to `~/Pictures/Wilco`; the old ones stay in `~/Pictures/Super Power Horse` and still open.
- An older version still running is found by its own pid file: `wilco quit` stops it, and Wilco does not start beside it.
- The package is `wilco` (it replaces `super-power-horse`), with `wilco.desktop`, the `wilco` icon and the AppImage `Wilco`. The Omarchy bar widget is `superbirdlabs.wilco`, installed in `/usr/share/wilco/omarchy`; `tools/migrate-desktop.sh` swaps the old widget and the autostart line, with backups.
- `wilco connect` prints setups that name the provider `wilco`.
- The field holds every tool: "+" and "/" open what can be added or done, Draw is a toggle (Tab), and the buttons are icons with a label on hover.
- Jobs with tools survive the slips small models make: calls written as text, broken JSON, cut-off or empty replies, loops; a limit ends with a summary.
- Long jobs stay lean and Go on picks up where a job stopped.
- Each model is checked for how it uses tools best: native, constrained or simple dollar lines.

The Workshop: the work model on a project folder of yours.

- Open Workshop in the full app, pick a folder or make one, and give it a task. The model reads, searches, edits, runs commands and tests and uses git there, while the file tree, the code view and the terminal follow it. How much it asks is one choice per project: everything, only risky things (the default), or nothing inside the sandbox.
- Every command runs in a bubblewrap sandbox in a systemd scope, with no internet unless you turn it on for the project. With it on, this computer's own addresses and local network stay refused.
- Each job starts from a snapshot of the project, your unsaved and staged work included. At the end: Keep, Undo this job (your own edits kept or put back too), Commit with a drafted message, or Go on. An undone job can be redone from Sessions; Wilco keeps what it needs for the last 20 jobs.
- `/code <task>` in the panel starts a job on the project used last, with its own mode and internet setting.
- The model edits a file only after reading it in the same job, and only if it has not changed since; otherwise it is told to read it again.
- A terminal of your own under the code view, in the same sandbox, and a pinned file you can edit and save.
- Needs `bubblewrap` and `iproute2` (both in the package's dependencies) and systemd's user session; `passt` is optional and gives the sandbox the internet.

## 0.9.0 (unreleased)

Packages, so it installs like any other program.

- An Arch package: `packaging/arch/PKGBUILD` builds `horse` from a tagged release and installs it with its launcher entry, icon, licence and the Omarchy bar widget (linked in by hand, see the install message).
- An AppImage for other Linux, built by `tools/check-package.sh`.
- `horse --version` (also `-V`) says which version this is.
- Models is a board you read at a glance: what fills the graphics card now, with Unload, then one line per job with its model, whether it is in memory, asleep or loading, its size, and the job in use lit; a line opens only the models that can do that job, with where each runs and whether it fits now. Missing jobs say so on their own line. Getting more, and every model on disk (with Remove from list, files kept), moved to This computer in the full app.
- Everything from slices 1 to 8 so far: the local address, the dropdown, Draw, recordings into words, Read aloud, Talk, your models, first run and the full app with every sheet.
