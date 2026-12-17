# Contributing to Wilco

Thank you for helping. Wilco is a local AI app for the Omarchy and Hyprland bar; everything it does runs on the person's own computer. Changes keep it that way.

## Set up

On Arch or Omarchy:

```sh
sudo pacman -S --needed base-devel rustup nodejs npm webkit2gtk-4.1 gtk3 gtk-layer-shell libayatana-appindicator
rustup default stable
git clone https://github.com/superbird-labs/wilco
cd wilco
cargo build
(cd ui/test && npm ci && npx playwright-core install chromium)
```

Run the build with `target/debug/wilco`. Quit it with `target/debug/wilco quit`.

## Tests

Every change comes with a test, and every fix with a test that failed before it.

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
(cd ui/test && npm test)
tools/check-no-horse.sh
```

CI runs all of these on every pull request. The UI tests open the real pages in headless Chromium with the app's commands stubbed (`ui/test/*.spec.mjs`). The `tools/check-*.sh` scripts run the real app in an invisible sway with private folders and a private sound server; use them for anything that touches the desktop, sound or models. Tests never touch your real desktop, microphone, speakers, pictures or models.

## Commits and pull requests

- One change per commit, described in plain words: `panel: the trail folds into one line when done`. Start with the area (`panel`, `full app`, `engine`, `packaging`, ...) when it helps.
- No generated-by lines or tool attributions in commits or files.
- Keep pull requests small and say how you tested them. Add a line to `CHANGELOG.md` under the unreleased version for anything a person will notice.

## The rules of the product

- Everything runs on this computer. Anything that reaches the network (downloading a model or an engine) is the person's choice, each time, and visible.
- Servers listen on `127.0.0.1` only. Downloads are checked, never run, and never replace a file that is already there.
- No button, tool or screen that does not work yet.
- Errors say what went wrong and what to do.

## The look, in short

- Plain words, sentence case. No emoji, italics, all-caps labels or eyebrows.
- Archivo 14px/1.5 everywhere. Archivo Expanded 800 with the red Echo for one headline per view only.
- Night ground `rgb(20 17 15)`, ink `rgb(247 246 242)` at .75, .6, .5 and .35, stone `#211c19`, hairline `#2e2825`. Red `#e0483d` (deep `#9e2a21`) only on what is live now or needs the person.
- No glow, decorative gradients or status dots: status is a word.
- Lucide icons. Buttons are icons with a label on hover, not sentences.
- Motion only while something is live, and none when reduced motion is asked for.
- The model that answers is a crew member: a face, a name and a line (`ui/dropdown/look/crew.js`).
- Strict CSP: no inline style or script; set values with `style.setProperty`. Text from a model or a file goes in through `textContent` only.

New screens or a change to the look are discussed in an issue with a picture first.
