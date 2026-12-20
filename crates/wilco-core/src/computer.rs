//! Use this computer, first part: the private desk, the grid, looking and listing windows.
//! Everything here reaches only the private desk's own compositor: a nested sway
//! with its own runtime folder, named by an absolute socket path.
use crate::docs::clean_name;
use crate::glyphs;
use crate::pointer::Button;
use crate::work::{Answer, Approval, Asked, Tool};
use image::{imageops, Rgba, RgbaImage};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

pub const COLS: u32 = 16;
pub const ROWS: u32 = 9;
/// The time a screenshot may take.
pub const SHOT: Duration = Duration::from_secs(3);
/// The picture the model sees is at most this wide.
const WIDE: u32 = 1280;
/// A closer look is enlarged until its longer side is about this.
const CLOSE: u32 = 800;
const SCALE: u32 = 2;
const LABEL_PAD: u32 = 2;
const BOX: [u8; 4] = [20, 20, 20, 255];
const LINE: [u8; 4] = [255, 0, 255, 255];
const INK: [u8; 4] = [255, 255, 255, 255];
const FINE: [char; 4] = ['a', 'b', 'c', 'd'];
const RED: [u8; 4] = [230, 30, 30, 255];

const STOPPED: &str = "Stopped";
const NO_CELL: &str = "Name a cell from A1 to P9, like F4.";

pub struct Desk {
    /// The desk's Wayland socket, an absolute path.
    pub display: PathBuf,
    pub swaysock: PathBuf,
    pub size: (u32, u32),
    /// The session bus the desk's apps use, and AT-SPI with them: the desk's own when this
    /// desk started it, else the one in DBUS_SESSION_BUS_ADDRESS (the checks' own).
    pub bus: Option<String>,
    /// The nested sway, when this desk started it.
    sway: Option<Child>,
    /// The desk's bus and accessibility registry, when this desk started them.
    helpers: Vec<Child>,
    /// Ends sway when Wilco goes, however it goes (see `guard`).
    guard: Option<Child>,
    /// The last look, for the next click's approval: in memory only, never kept.
    last: Mutex<Option<Seen>>,
    /// One virtual keyboard for as long as the desk lives: a seat without any
    /// keyboard leaves every window unfocused, and then nothing can tell what has
    /// the focus between actions.
    /// It also types: see `type_text`.
    keyboard: Mutex<(Connection, ZwpVirtualKeyboardV1)>,
    /// Your screen: the person's own desktop, where every action asks (see `Tool::always_asks`).
    pub real: bool,
    /// The person's Hyprland instance, on Your screen under Hyprland: windows and screens
    /// come from hyprctl instead of swaymsg.
    hypr: Option<String>,
    /// On Your screen: hides Wilco's panel while a look or an action runs (true), shows it again.
    /// An error: the panel is not known to be gone, and nothing may act.
    aside: Option<Box<StepAside>>,
}

/// Wilco's panel out of the way while it lives (see `Desk::aside`).
struct Aside<'a>(&'a Desk);

impl Drop for Aside<'_> {
    fn drop(&mut self) {
        if let Some(f) = &self.0.aside {
            let _ = f(false);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: i64,
    pub app: String,
    pub title: String,
    pub focused: bool,
}

impl Desk {
    /// shortcut: neither starting nor the keyboard's roundtrip can be stopped, and the
    /// roundtrip has no time limit (start gives up after 10 s); the app waits for it on a
    /// thread of its own with a deadline. Upgrade if a desk is ever started inside a job.
    /// The desk gets a session bus of its own (see `private_bus`), never the person's.
    /// Starts the private desk: a nested sway shown as a window on the person's
    /// desktop, with `runtime` (made 0700) as its own runtime folder. It dies with
    /// Wilco; call this from a long-lived thread (see `router::spawn_tied`).
    pub fn start(runtime: &Path) -> Result<Desk, String> {
        let host = std::env::var_os("WAYLAND_DISPLAY").filter(|d| !d.is_empty());
        let host = host.ok_or("The private desk needs a Wayland desktop.")?;
        let host = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(host); // an absolute WAYLAND_DISPLAY stays as it is
        let runtime = &claim_folder(runtime, &host)?;
        let cant = |e: std::io::Error| format!("Could not make the private desk's folder: {e}");
        clear_stale(runtime);
        // a live desk's socket stays; this desk's is the one that was not there before
        let before: Vec<PathBuf> = sockets_in(runtime).collect();
        let conf = runtime.join("sway.conf");
        std::fs::write(&conf, "output * resolution 1280x800\n").map_err(cant)?;
        let log = std::fs::File::create(runtime.join("sway.log")).map_err(cant)?;
        let bus = format!("unix:path={}", runtime.join("bus").display());
        let mut cmd = Command::new("sway");
        cmd.arg("-c")
            .arg(&conf)
            .env("XDG_RUNTIME_DIR", runtime)
            .env("DBUS_SESSION_BUS_ADDRESS", &bus)
            // the desk's apps find AT-SPI through the desk's bus, never another one
            .env_remove("AT_SPI_BUS_ADDRESS")
            .env_remove("NO_AT_BRIDGE")
            .env("WAYLAND_DISPLAY", &host)
            .env("WLR_BACKENDS", "wayland")
            .env_remove("SWAYSOCK")
            .env_remove("I3SOCK")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .env_remove("DISPLAY");
        not_the_panels_backend(&mut cmd);
        cmd.stdin(Stdio::null())
            .stdout(log.try_clone().map_err(cant)?)
            .stderr(log);
        let mut sway = crate::router::spawn_tied(&mut cmd).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                "The private desk needs sway. Install sway and try again.".to_string()
            }
            _ => format!("Could not start the private desk: {e}"),
        })?;
        let mut guard = guard(sway.id(), runtime);
        // a desk that never came up: the guard goes before sway is reaped
        let end_guard = |g: &mut Option<Child>| {
            if let Some(mut g) = g.take() {
                let _ = g.kill();
                let _ = g.wait();
            }
        };
        let uid = unsafe { libc::getuid() };
        let swaysock = runtime.join(format!("sway-ipc.{uid}.{}.sock", sway.id()));
        let until = Instant::now() + Duration::from_secs(10);
        let mut last = String::new();
        while Instant::now() < until {
            if matches!(sway.try_wait(), Ok(Some(_))) {
                end_guard(&mut guard);
                return Err(format!(
                    "The private desk closed as it started. Its log: {}",
                    runtime.join("sway.log").display()
                ));
            }
            let display = sockets_in(runtime).find(|s| !before.contains(s));
            if let (Some(display), true) = (display, swaysock.exists()) {
                match Desk::attach(display, swaysock.clone()) {
                    Ok(mut desk) => {
                        desk.sway = Some(sway);
                        desk.guard = guard.take();
                        desk.bus = Some(bus);
                        desk.helpers = desk.private_bus(runtime);
                        return Ok(desk);
                    }
                    Err(e) => last = e,
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        end_guard(&mut guard);
        let _ = sway.kill();
        let _ = sway.wait();
        Err(format!(
            "The private desk did not come up in 10 seconds. {last}"
        ))
    }

    /// A desk that is already running (the checks use their headless sway).
    pub fn attach(display: PathBuf, swaysock: PathBuf) -> Result<Desk, String> {
        if !display.is_absolute() {
            return Err("The desk's socket must be an absolute path.".into());
        }
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        let host = env("WAYLAND_DISPLAY").map(|d| {
            real(
                &env("XDG_RUNTIME_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_default()
                    .join(d),
            )
        });
        let desktop = env("HYPRLAND_INSTANCE_SIGNATURE").is_some() || env("SWAYSOCK").is_some();
        let their_sock = env("SWAYSOCK").map(|s| real(Path::new(&s)));
        not_the_persons(
            &real(&display),
            &real(&swaysock),
            host.as_deref(),
            desktop,
            their_sock.as_deref(),
        )?;
        let mut desk = Desk {
            keyboard: Mutex::new(keyboard(&display)?),
            display,
            swaysock,
            size: (0, 0),
            bus: env("DBUS_SESSION_BUS_ADDRESS").map(|b| b.to_string_lossy().into_owned()),
            sway: None,
            helpers: vec![],
            guard: None,
            last: Mutex::new(None),
            real: false,
            hypr: None,
            aside: None,
        };
        desk.size = desk.screen(&AtomicBool::new(false))?;
        Ok(desk)
    }

    /// Your screen: the person's own session `s`. Every action on it asks, whatever the
    /// approval setting says; `aside` hides Wilco's panel while a look or an action runs, so
    /// the picture and the input reach the person's windows, not the panel over them.
    pub fn yours(
        s: &crate::screen::Session,
        aside: impl Fn(bool) -> Result<(), String> + Send + Sync + 'static,
    ) -> Result<Desk, String> {
        use crate::screen::Ipc;
        let (swaysock, hypr) = match &s.ipc {
            Ipc::Sway(sock) => (sock.clone(), None),
            Ipc::Hypr(sig) => (PathBuf::new(), Some(sig.clone())),
        };
        let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .ok()
            .filter(|b| !b.is_empty());
        let mut desk = Desk {
            keyboard: Mutex::new(keyboard(&s.display)?),
            display: s.display.clone(),
            swaysock,
            size: (0, 0),
            bus,
            sway: None,
            helpers: vec![],
            guard: None,
            last: Mutex::new(None),
            real: true,
            hypr,
            aside: Some(Box::new(aside)),
        };
        desk.size = desk.screen(&AtomicBool::new(false))?;
        Ok(desk)
    }

    /// Wilco's panel steps aside until the returned guard goes (on Your screen only); an
    /// error when it is not known to be gone: keys or clicks could reach the panel then.
    fn aside(&self) -> Result<Aside<'_>, String> {
        let guard = Aside(self);
        if let Some(f) = &self.aside {
            f(true)?; // the guard brings it back
        }
        Ok(guard)
    }

    pub fn stop(self) {}

    /// The screen's size now, in the desk's own (logical) units: the person's desktop may
    /// have resized the desk's window.
    pub fn screen(&self, stop: &AtomicBool) -> Result<(u32, u32), String> {
        layout(&self.sway_json("get_outputs", stop)?, self.real)
    }

    /// `bin`, aimed at this desk only.
    pub fn command(&self, bin: &str) -> Command {
        let mut cmd = Command::new(bin);
        cmd.env("WAYLAND_DISPLAY", &self.display)
            .env("SWAYSOCK", &self.swaysock)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("AT_SPI_BUS_ADDRESS")
            .env_remove("NO_AT_BRIDGE")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .env_remove("DISPLAY");
        not_the_panels_backend(&mut cmd);
        if let Some(dir) = self.display.parent() {
            cmd.env("XDG_RUNTIME_DIR", dir);
        }
        if self.swaysock.as_os_str().is_empty() {
            cmd.env_remove("SWAYSOCK");
        }
        if let Some(sig) = &self.hypr {
            cmd.env("HYPRLAND_INSTANCE_SIGNATURE", sig);
        }
        if let Some(bus) = &self.bus {
            cmd.env("DBUS_SESSION_BUS_ADDRESS", bus);
        }
        cmd
    }

    /// Opens an app on this desk for the person (never for the model): `argv` as an app's
    /// entry gives it (see `apps`), run straight, without a shell, from their home folder.
    pub fn open(&self, argv: &[String]) -> Result<(), String> {
        let (bin, args) = argv.split_first().ok_or("This app has nothing to run.")?;
        let mut cmd = self.command(bin);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(home) = std::env::var_os("HOME") {
            cmd.current_dir(home);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Could not open {}: {e}", clean_name(bin)))?;
        // reaped when it ends; it goes with the desk's display
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    /// Types `text` with the desk's own keyboard, one character at a time; `go(i)` is asked
    /// before character `i`, and once more after the last, and stops the typing with its error.
    fn type_text(
        &self,
        text: &str,
        mut go: impl FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        use std::os::fd::AsFd;
        let no = |e: String| format!("The desk would not take the typing: {e}");
        let mut chars: Vec<char> = text.chars().collect();
        chars.sort_unstable();
        chars.dedup();
        // a keymap with one key for each character the text needs
        let keys: String = (0..chars.len())
            .map(|i| format!("<K{i}> = {};", i + 9))
            .collect();
        let syms: String = chars
            .iter()
            .enumerate()
            .map(|(i, c)| format!("key <K{i}> {{ [ U{:04X} ] }};", *c as u32))
            .collect();
        let map = format!(
            "xkb_keymap {{ xkb_keycodes \"w\" {{ minimum = 8; maximum = 255; {keys} }}; \
             xkb_types \"w\" {{ include \"complete\" }}; xkb_compat \"w\" {{ include \"complete\" }}; \
             xkb_symbols \"w\" {{ {syms} }}; }};\n\0"
        );
        let kb = self.keyboard.lock().unwrap();
        let (conn, kb) = (&kb.0, &kb.1);
        let mut q = conn.new_event_queue::<Kb>();
        let mut file = tempfile::tempfile().map_err(|e| no(e.to_string()))?;
        file.write_all(map.as_bytes())
            .map_err(|e| no(e.to_string()))?;
        kb.keymap(1, file.as_fd(), map.len() as u32);
        q.roundtrip(&mut Kb).map_err(|e| no(e.to_string()))?;
        std::thread::sleep(Duration::from_millis(50));
        let born = Instant::now();
        for (i, c) in text.chars().enumerate() {
            go(i)?;
            let key = chars.binary_search(&c).unwrap_or(0) as u32 + 1;
            for state in [1, 0] {
                kb.key(born.elapsed().as_millis() as u32, key, state);
                q.roundtrip(&mut Kb).map_err(|e| no(e.to_string()))?;
            }
            // the app takes the key before the next check asks it about the focus
            std::thread::sleep(Duration::from_millis(15));
        }
        go(text.chars().count())
    }

    /// The desk's own session bus (at `runtime`/bus) and accessibility registry. Apps on the
    /// desk then never reach the person's session bus: a second copy of an app opens on the
    /// desk rather than as a window of the copy the person has open, services they start see
    /// only the desk, and AT-SPI lists only the desk's apps (so the password guard never reads
    /// the person's own focused field). Without dbus-daemon or AT-SPI the desk still works and
    /// every Type says Wilco cannot tell whether it is a password field.
    fn private_bus(&self, runtime: &Path) -> Vec<Child> {
        let mut up = vec![];
        let socket = runtime.join("bus");
        let _ = std::fs::remove_file(&socket);
        let mut start = |mut cmd: Command| {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            match crate::router::spawn_tied(&mut cmd) {
                Ok(c) => {
                    up.push(c);
                    true
                }
                Err(e) => {
                    eprintln!("desk: {:?} did not start: {e}", cmd.get_program());
                    false
                }
            }
        };
        let mut bus = self.command("dbus-daemon");
        bus.args(["--session", "--nofork", "--nopidfile"])
            .arg(format!("--address=unix:path={}", socket.display()));
        if !start(bus) || !until(Duration::from_secs(2), || socket.exists()) {
            return up;
        }
        // the registry is started here: the accessibility bus would start it through systemd
        for (bin, args) in [
            ("at-spi-bus-launcher", &["--launch-immediately"][..]),
            ("at-spi2-registryd", &[][..]),
        ] {
            let Some(path) = atspi_bin(bin) else {
                eprintln!("desk: no {bin}, so Wilco cannot tell password fields by their role");
                break;
            };
            let mut cmd = self.command(path.to_str().unwrap_or(bin));
            cmd.args(args);
            if !start(cmd) {
                break;
            }
            if bin == "at-spi-bus-launcher" {
                let bus = self.bus.clone().unwrap_or_default();
                until(Duration::from_secs(3), || a11y_owned(&bus));
            }
        }
        up
    }

    /// No place is planned any more: the tray's picture loses its outline.
    fn unplan(&self) {
        if let Some(s) = self.last.lock().unwrap().as_mut() {
            s.planned = None;
        }
    }

    /// Empties the desk's clipboard and primary selection.
    /// `doing` names what is not done if it cannot ("click").
    fn clear_clipboard(&self, doing: &str, stop: &AtomicBool) -> Result<(), String> {
        for which in [&["--clear"][..], &["--primary", "--clear"][..]] {
            let mut cmd = self.command("wl-copy");
            cmd.args(which);
            output_in(&mut cmd, None, stop, Some(Instant::now() + SHOT)).map_err(|e| {
                if e == STOPPED {
                    e
                } else {
                    format!(
                        "Wilco could not empty the desk's clipboard, so it did not {doing}: {e}"
                    )
                }
            })?;
        }
        Ok(())
    }

    fn sway_json(&self, what: &str, stop: &AtomicBool) -> Result<Value, String> {
        self.sway_json_until(what, stop, Instant::now() + SHOT)
    }

    fn sway_json_until(
        &self,
        what: &str,
        stop: &AtomicBool,
        until: Instant,
    ) -> Result<Value, String> {
        if self.hypr.is_some() {
            let get = |what: &str| -> Result<Value, String> {
                let mut cmd = self.command("hyprctl");
                cmd.args(["-j", what]);
                let out = output_in(&mut cmd, None, stop, Some(until))?;
                serde_json::from_slice(&out)
                    .map_err(|_| "Hyprland gave an answer Wilco could not read.".into())
            };
            return match what {
                "get_outputs" => Ok(hypr_outputs(&get("monitors")?)),
                _ => Ok(hypr_tree(&get("clients")?, &get("activewindow")?)),
            };
        }
        let mut cmd = self.command("swaymsg");
        cmd.arg("-s").arg(&self.swaysock).args(["-r", "-t", what]);
        let out = output_in(&mut cmd, None, stop, Some(until))?;
        serde_json::from_slice(&out)
            .map_err(|_| "The desk gave an answer Wilco could not read.".into())
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        // the guard first: its kill must never reach a pid sway no longer holds
        if let Some(g) = &mut self.guard {
            let _ = g.kill();
            let _ = g.wait();
        }
        // the apps go with sway, then the desk's bus
        for child in self.sway.iter_mut().chain(self.helpers.iter_mut().rev()) {
            // asked first, so it takes its sockets away; killed if it will not go
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            until(Duration::from_secs(2), || {
                !matches!(child.try_wait(), Ok(None))
            });
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The guard: sway goes, then each crew's browser profile in the desk's folder (`browse-*`, a
/// real folder, never a link) once nothing names it, so a crashed Wilco leaves no login's cookies
/// behind. One something still holds after 5 s is left to the sweep at the next start.
const GUARD: &str = r#"read _ || true
kill -TERM "$0" 2>/dev/null
for d in "$1"/browse-*; do
  [ -d "$d" ] && [ ! -L "$d" ] || continue
  i=0
  while grep -qsF -- "$d" /proc/[0-9]*/cmdline; do
    i=$((i + 1)); [ $i -gt 50 ] && continue 2
    sleep 0.1
  done
  rm -rf -- "$d"
done"#;

/// A watcher that sends sway SIGTERM once its stdin closes, which happens when Wilco
/// exits in any way. Sway is installed with a file capability (cap_sys_nice), so the
/// kernel drops the parent-death signal `spawn_tied` gives it, and it would outlive Wilco
/// as a window on the person's desktop. The watcher has no capability and needs none.
/// Sway stays Wilco's unreaped child until the desk ends, so its pid is never reused first.
fn guard(sway: u32, runtime: &Path) -> Option<Child> {
    Command::new("sh")
        .args(["-c", GUARD, &sway.to_string()])
        .arg(runtime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| eprintln!("desk: no guard for sway, it may outlive Wilco: {e}"))
        .ok()
}

/// Waits up to `limit` for `ok`; whether it came.
fn until(limit: Duration, mut ok: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    ok()
}

pub const NEEDS_DESKTOP: &str = "Needs a Wayland desktop with Hyprland or sway";
pub const NEEDS_BINS: &str = "Needs sway, grim and wtype";
pub const NEEDS_CLIP: &str = "Needs wl-clipboard";

/// What this computer lacks for the private desk, in one line; none when it has it all.
pub fn desk_missing() -> Option<&'static str> {
    let set = |v: &str| std::env::var_os(v).is_some_and(|x| !x.is_empty());
    let path = std::env::var_os("PATH").unwrap_or_default();
    let has = |bin: &str| std::env::split_paths(&path).any(|d| d.join(bin).is_file());
    missing(
        set("WAYLAND_DISPLAY"),
        set("HYPRLAND_INSTANCE_SIGNATURE") || set("SWAYSOCK"),
        has,
    )
}

fn missing(wayland: bool, desktop: bool, has: impl Fn(&str) -> bool) -> Option<&'static str> {
    if !wayland || !desktop {
        Some(NEEDS_DESKTOP)
    } else if !["sway", "grim", "wtype"].into_iter().all(&has) {
        Some(NEEDS_BINS)
    } else if !has("wl-copy") {
        // every click empties the desk's clipboard first
        Some(NEEDS_CLIP)
    } else {
        None
    }
}

/// An AT-SPI program: on PATH, else where distributions keep them.
fn atspi_bin(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::env::split_paths(&path).chain(
        [
            "/usr/lib",
            "/usr/libexec",
            "/usr/lib/at-spi2-core",
            "/usr/lib/at-spi2",
        ]
        .map(PathBuf::from),
    );
    dirs.map(|d| d.join(name)).find(|p| p.is_file())
}

/// Whether the accessibility bus has come up on the session bus at `bus`.
fn a11y_owned(bus: &str) -> bool {
    use atspi::zbus;
    zbus::block_on(async {
        let conn = zbus::connection::Builder::address(bus)
            .ok()?
            .build()
            .await
            .ok()?;
        let dbus = zbus::fdo::DBusProxy::new(&conn).await.ok()?;
        let name = zbus::names::BusName::try_from("org.a11y.Bus").ok()?;
        dbus.name_has_owner(name).await.ok()
    })
    .unwrap_or(false)
}

/// One look at AT-SPI at a time: a walk that hangs blocks no more than itself.
static WALK: Mutex<()> = Mutex::new(());

/// What a field shows now: whether it has the focus and shows, and its text's length and
/// caret, when it has text.
type FieldNow = (bool, Option<(i32, i32)>);

/// The focused field of the app with process `pid`, followed while this lives.
struct Field {
    role: String,
    ask: std::sync::mpsc::Sender<()>,
    said: std::sync::mpsc::Receiver<FieldNow>,
}

impl Field {
    /// The field now, or `None` when AT-SPI does not say.
    fn now(&self) -> Option<FieldNow> {
        self.ask.send(()).ok()?;
        self.said.recv_timeout(Duration::from_millis(500)).ok()
    }
}

/// The focused, showing field under the active frame of the app with process `pid`, on the
/// session bus at `bus`; `None` when AT-SPI does not say within a second (or another look
/// still runs).
fn field(bus: &str, pid: i64) -> Option<Field> {
    use std::sync::mpsc::channel;
    let (tell, role) = channel();
    let (ask, asked) = channel::<()>();
    let (say, said) = channel();
    let bus = bus.to_string();
    std::thread::spawn(move || {
        let Ok(_one) = WALK.try_lock() else { return };
        follow(&bus, pid, tell, asked, say);
    });
    let role = role.recv_timeout(Duration::from_secs(1)).ok()?;
    Some(Field { role, ask, said })
}

/// How long one AT-SPI call may take: zbus sets no limit of its own, and a walk holds
/// `WALK` while it waits, so one app that never answers would hold every later look.
const ATSPI_CALL: Duration = Duration::from_millis(500);

/// The accessibility bus of the session bus at `bus`, every call on it limited to
/// [`ATSPI_CALL`]. shortcut: connecting itself (the handshake) has no limit; both buses
/// are the desk's own, started with it. Upgrade if a walk is ever seen stuck there.
async fn a11y_of(bus: &str) -> Option<atspi::zbus::Connection> {
    use atspi::zbus;
    let connect = |addr: String| async move {
        zbus::connection::Builder::address(addr.as_str())
            .ok()?
            .method_timeout(ATSPI_CALL)
            .build()
            .await
            .ok()
    };
    let session: zbus::Connection = connect(bus.to_string()).await?;
    let proxy = atspi::proxy::bus::BusProxy::new(&session).await.ok()?;
    let a11y: String = proxy.get_address().await.ok()?;
    connect(a11y).await
}

/// The active frames of the app with process `pid`: only the app that owns the window in front.
async fn active_frames(
    conn: &atspi::zbus::Connection,
    pid: i64,
) -> Option<Vec<atspi::proxy::accessible::AccessibleProxy<'_>>> {
    use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt};
    use atspi::{zbus, State};
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    // the registry's root, as AccessibilityConnection::root_accessible_on_registry builds it
    let root = AccessibleProxy::builder(conn)
        .destination("org.a11y.atspi.Registry")
        .ok()?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .ok()?;
    let mut app = None;
    for child in root.get_children().await.ok()? {
        let Some(name) = child.name_as_str().map(String::from) else {
            continue;
        };
        let Ok(name) = zbus::names::BusName::try_from(name) else {
            continue;
        };
        if dbus.get_connection_unix_process_id(name).await.ok() == Some(pid as u32) {
            app = child.into_accessible_proxy(conn).await.ok();
            break;
        }
    }
    let mut frames = vec![];
    for frame in app?.get_children().await.ok()? {
        let Ok(f) = frame.into_accessible_proxy(conn).await else {
            continue;
        };
        if f.get_state()
            .await
            .unwrap_or_default()
            .contains(State::Active)
        {
            frames.push(f);
        }
    }
    Some(frames)
}

/// The numbered controls of the window in front, the app with process `pid` whose content is
/// at `window` on the desk; none when AT-SPI does not say within a second (or another look
/// still runs). Only the desk's own bus is asked.
fn controls(desk: &Desk, pid: i64, window: [i64; 4]) -> Vec<Element> {
    let Some(bus) = desk.bus.clone() else {
        return vec![];
    };
    let (tell, told) = std::sync::mpsc::channel();
    let until = Instant::now() + Duration::from_secs(1);
    std::thread::spawn(move || {
        let Ok(_one) = WALK.try_lock() else { return };
        let _ = tell.send(walk(&bus, pid, window, until));
    });
    let raw = told.recv_timeout(Duration::from_secs(1)).ok().flatten();
    raw.map_or(vec![], |raw| numbered(raw, window))
}

/// (role, name, rect on the desk, showing) of the controls under the app's active frame,
/// rects from window coordinates moved to `window`'s place; `None` past `until`.
/// Only a frame exactly the size of `window` counts: right after a focus change the app may
/// still call another of its windows active, and a frame with a margin (a shadow) would
/// put every control off by it.
fn walk(bus: &str, pid: i64, window: [i64; 4], until: Instant) -> Option<Vec<Raw>> {
    use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt};
    use atspi::proxy::proxy_ext::ProxyExt;
    use atspi::{zbus, CoordType, State};
    let [ox, oy, ww, wh] = window;
    async fn extents(node: &AccessibleProxy<'_>) -> Option<(i32, i32, i32, i32)> {
        let p = node.proxies().await.ok()?;
        p.component()
            .await
            .ok()?
            .get_extents(CoordType::Window)
            .await
            .ok()
    }
    zbus::block_on(async {
        let a11y = a11y_of(bus).await?;
        let conn = &a11y;
        let mut todo = vec![];
        for f in active_frames(conn, pid).await? {
            if let Some((0, 0, w, h)) = extents(&f).await {
                if (w as i64, h as i64) == (ww, wh) {
                    todo.push(f);
                }
            }
        }
        let mut out = vec![];
        for _ in 0..5000 {
            let Some(node) = todo.pop() else {
                return Some(out);
            };
            if Instant::now() > until {
                return None;
            }
            let state = node.get_state().await.unwrap_or_default();
            // what does not show hides its children too
            if !state.contains(State::Showing) {
                continue;
            }
            let role = node.get_role_name().await.unwrap_or_default();
            if CONTROLS.contains(&role.as_str()) {
                if let Some((x, y, w, h)) = extents(&node).await {
                    let name = node.name().await.unwrap_or_default();
                    let rect = [ox + x as i64, oy + y as i64, w as i64, h as i64];
                    out.push((role, name, rect, true));
                }
            }
            for child in node.get_children().await.unwrap_or_default() {
                if let Ok(p) = child.into_accessible_proxy(conn).await {
                    todo.push(p);
                }
            }
        }
        None
    })
}

fn follow(
    bus: &str,
    pid: i64,
    tell: std::sync::mpsc::Sender<String>,
    asked: std::sync::mpsc::Receiver<()>,
    say: std::sync::mpsc::Sender<FieldNow>,
) -> Option<()> {
    use atspi::proxy::accessible::ObjectRefExt;
    use atspi::proxy::proxy_ext::ProxyExt;
    use atspi::{zbus, State};
    let shows = |s: &atspi::StateSet| s.contains(State::Focused) && s.contains(State::Showing);
    zbus::block_on(async {
        let a11y = a11y_of(bus).await?;
        let conn = &a11y;
        let mut todo = active_frames(conn, pid).await?;
        let mut found = None;
        for _ in 0..5000 {
            let node = todo.pop()?;
            if shows(&node.get_state().await.unwrap_or_default()) {
                found = Some(node);
                break;
            }
            for child in node.get_children().await.unwrap_or_default() {
                if let Ok(p) = child.into_accessible_proxy(conn).await {
                    todo.push(p);
                }
            }
        }
        let node = found?;
        tell.send(node.get_role_name().await.ok()?).ok()?;
        let text = match node.proxies().await {
            Ok(p) => p.text().await.ok(),
            Err(_) => None,
        };
        while asked.recv().is_ok() {
            let focused = shows(&node.get_state().await.unwrap_or_default());
            let typed = match &text {
                Some(t) => match (t.character_count().await, t.caret_offset().await) {
                    (Ok(n), Ok(at)) => Some((n, at)),
                    _ => None,
                },
                None => None,
            };
            say.send((focused, typed)).ok()?;
        }
        Some(())
    })
}

/// The AT-SPI role of the focused field in the window in front ("password text", "text"...),
/// or `None` when AT-SPI does not say within a second. Only the desk's own bus is asked.
pub fn focused_role(desk: &Desk) -> Option<String> {
    let (_, pid, _) = front(desk)?;
    Some(field(desk.bus.as_deref()?, pid)?.role)
}

const THEIRS: &str = "The private desk needs a folder of its own.";
const NOT_YOURS: &str = "Wilco looks and acts only on its private desk, never on your own desktop.";

/// Makes `runtime` (0700) and returns it canonical. Old sockets are cleared from it,
/// so it must not be, hold, or sit right in the person's runtime folder, nor be a link.
fn claim_folder(runtime: &Path, host: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    let plain = runtime.is_absolute()
        && runtime
            .components()
            .all(|c| !matches!(c, Component::ParentDir | Component::CurDir));
    let link = std::fs::symlink_metadata(runtime).is_ok_and(|m| m.file_type().is_symlink());
    if !plain || link {
        return Err(THEIRS.into());
    }
    let person = host.parent().and_then(|p| p.canonicalize().ok());
    let person = person.ok_or("The private desk needs a Wayland desktop.")?;
    let cant = |e: std::io::Error| format!("Could not make the private desk's folder: {e}");
    std::fs::create_dir_all(runtime).map_err(cant)?;
    let own = runtime.canonicalize().map_err(cant)?;
    if person.starts_with(&own) || own.parent() == Some(person.as_path()) {
        return Err(THEIRS.into());
    }
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o700)).map_err(cant)?;
    Ok(own)
}

/// Refuses the person's own desktop: its socket while a desktop runs (`desktop`:
/// Hyprland or sway named in the environment), and its sway IPC socket. Paths canonical.
fn not_the_persons(
    display: &Path,
    swaysock: &Path,
    host: Option<&Path>,
    desktop: bool,
    their_sock: Option<&Path>,
) -> Result<(), String> {
    if (desktop && host == Some(display)) || their_sock == Some(swaysock) {
        return Err(NOT_YOURS.into());
    }
    Ok(())
}

/// Removes `wayland-N` sockets (and their locks) that no compositor holds any more.
fn clear_stale(dir: &Path) {
    use std::os::fd::AsRawFd;
    for socket in sockets_in(dir).collect::<Vec<_>>() {
        let lock = socket.with_file_name(format!(
            "{}.lock",
            socket.file_name().unwrap_or_default().to_string_lossy()
        ));
        let free = match std::fs::File::open(&lock) {
            Ok(f) => unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 },
            Err(_) => true,
        };
        if free {
            let _ = std::fs::remove_file(&socket);
            let _ = std::fs::remove_file(&lock);
        }
    }
}

/// The compositor sockets in a runtime folder: `wayland-N`, not their locks.
fn sockets_in(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            n.starts_with("wayland-") && !n.ends_with(".lock")
        })
}

struct Kb;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Kb {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Kb: ignore WlSeat);
delegate_noop!(Kb: ZwpVirtualKeyboardManagerV1);
delegate_noop!(Kb: ZwpVirtualKeyboardV1);

const KEYMAP: &str = "xkb_keymap {
  xkb_keycodes { include \"evdev+aliases(qwerty)\" };
  xkb_types { include \"complete\" };
  xkb_compat { include \"complete\" };
  xkb_symbols { include \"pc+us+inet(evdev)\" };
};\n\0";

/// A virtual keyboard on the desk at `display`, alive while the connection is.
/// shortcut: nothing reads this connection's events afterwards; the desk sends it
/// almost none (only screens coming and going), upgrade if desks start dropping it.
fn keyboard(display: &Path) -> Result<(Connection, ZwpVirtualKeyboardV1), String> {
    let no = |e: String| format!("The desk would not take a virtual keyboard: {e}");
    let stream = UnixStream::connect(display).map_err(|e| no(e.to_string()))?;
    let conn = Connection::from_socket(stream).map_err(|e| no(e.to_string()))?;
    let (globals, mut q) = registry_queue_init::<Kb>(&conn).map_err(|e| no(e.to_string()))?;
    let qh = q.handle();
    let seat: WlSeat = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| no(e.to_string()))?;
    let manager: ZwpVirtualKeyboardManagerV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| no(e.to_string()))?;
    let kb = manager.create_virtual_keyboard(&seat, &qh, ());
    let mut map = tempfile::tempfile().map_err(|e| no(e.to_string()))?;
    map.write_all(KEYMAP.as_bytes())
        .map_err(|e| no(e.to_string()))?;
    use std::os::fd::AsFd;
    const XKB_V1: u32 = 1;
    kb.keymap(XKB_V1, map.as_fd(), KEYMAP.len() as u32);
    q.roundtrip(&mut Kb).map_err(|e| no(e.to_string()))?;
    Ok((conn, kb))
}

/// Runs `cmd` and returns what it printed; kills it when `stop` is raised.
fn output(cmd: &mut Command, stop: &AtomicBool) -> Result<Vec<u8>, String> {
    output_in(cmd, None, stop, None)
}

/// [`output`], with `input` on its stdin.
fn output_in(
    cmd: &mut Command,
    input: Option<&[u8]>,
    stop: &AtomicBool,
    until: Option<Instant>,
) -> Result<Vec<u8>, String> {
    let bin = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("This needs {bin}. Install it and try again."),
            _ => format!("Could not run {bin}: {e}"),
        })?;
    if let (Some(input), Some(mut si)) = (input, child.stdin.take()) {
        let input = input.to_vec();
        // dropped at the end, so the child sees the input end
        std::thread::spawn(move || si.write_all(&input));
    }
    let mut so = child.stdout.take().expect("piped");
    let out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = so.read_to_end(&mut v);
        v
    });
    let mut se = child.stderr.take().expect("piped");
    let err = std::thread::spawn(move || {
        // only the end is kept: that is where tools say what failed
        let (mut tail, mut buf) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = se.read(&mut buf) {
            tail.extend_from_slice(&buf[..n]);
            let cut = tail.len().saturating_sub(400);
            tail.drain(..cut);
        }
        tail
    });
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if stop.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(STOPPED.into());
        }
        if until.is_some_and(|u| Instant::now() >= u) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{bin} did not answer in time on the desk."));
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let out = out.join().unwrap_or_default();
    if !status.success() {
        let err = String::from_utf8_lossy(&err.join().unwrap_or_default())
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>();
        return Err(format!(
            "{bin} stopped with an error on the desk: {}",
            err.trim()
        ));
    }
    Ok(out)
}

/// "F4" → (5, 3): column A–P and row 1–9, counted from 0. Case does not matter.
pub fn cell(name: &str) -> Option<(u32, u32)> {
    let mut ch = name.trim().chars();
    let (col, row) = (ch.next()?.to_ascii_uppercase(), ch.next()?);
    if ch.next().is_some() || !col.is_ascii_uppercase() {
        return None;
    }
    let c = col as u32 - 'A' as u32;
    let r = row.to_digit(10)?.checked_sub(1)?;
    (c < COLS && r < ROWS).then_some((c, r))
}

/// A cell's name again: (5, 3) → "F4".
fn cell_name((c, r): (u32, u32)) -> String {
    format!("{}{}", char::from(b'A' + c as u8), r + 1)
}

/// The middle of a cell on a desk of `size`.
pub fn centre((c, r): (u32, u32), (w, h): (u32, u32)) -> (u32, u32) {
    ((2 * c + 1) * w / (2 * COLS), (2 * r + 1) * h / (2 * ROWS))
}

/// (x, y, width, height) of the 3×3 cells around `cell`, moved inward at the edges.
fn block((c, r): (u32, u32), (w, h): (u32, u32)) -> (u32, u32, u32, u32) {
    let (bc, br) = (c.clamp(1, COLS - 2) - 1, r.clamp(1, ROWS - 2) - 1);
    let (x0, y0) = (bc * w / COLS, br * h / ROWS);
    (x0, y0, (bc + 3) * w / COLS - x0, (br + 3) * h / ROWS - y0)
}

/// The middle of a finer cell ("a1" to "d4") of the block around `cell`.
pub fn fine_centre(cell: (u32, u32), fine: &str, size: (u32, u32)) -> Option<(u32, u32)> {
    let (i, j) = fine_cell(fine)?;
    let (x0, y0, w, h) = block(cell, size);
    Some((x0 + (2 * i + 1) * w / 8, y0 + (2 * j + 1) * h / 8))
}

/// Draws `cols` × `rows` cells: 1 px lines and each cell's name on a dark box.
fn draw_grid(img: &mut RgbaImage, cols: u32, rows: u32, name: impl Fn(u32, u32) -> String) {
    let (w, h) = img.dimensions();
    for c in 1..cols {
        for y in 0..h {
            img.put_pixel(c * w / cols, y, Rgba(LINE));
        }
    }
    for r in 1..rows {
        for x in 0..w {
            img.put_pixel(x, r * h / rows, Rgba(LINE));
        }
    }
    for c in 0..cols {
        for r in 0..rows {
            let text = name(c, r);
            let n = text.chars().count() as u32;
            let (x0, y0) = (c * w / cols + 1, r * h / rows + 1);
            let bw = n * (glyphs::WIDTH + 1) * SCALE - SCALE + 2 * LABEL_PAD;
            let bh = glyphs::HEIGHT * SCALE + 2 * LABEL_PAD;
            for x in x0..(x0 + bw).min(w) {
                for y in y0..(y0 + bh).min(h) {
                    img.put_pixel(x, y, Rgba(BOX));
                }
            }
            for (k, ch) in text.chars().enumerate() {
                let Some(g) = glyphs::glyph(ch) else { continue };
                let gx = x0 + LABEL_PAD + k as u32 * (glyphs::WIDTH + 1) * SCALE;
                for (gy, bits) in g.iter().enumerate() {
                    for bit in 0..glyphs::WIDTH {
                        if bits >> (glyphs::WIDTH - 1 - bit) & 1 == 1 {
                            for (dx, dy) in (0..SCALE).flat_map(|a| (0..SCALE).map(move |b| (a, b)))
                            {
                                let (x, y) = (
                                    gx + bit * SCALE + dx,
                                    y0 + LABEL_PAD + gy as u32 * SCALE + dy,
                                );
                                if x < w && y < h {
                                    img.put_pixel(x, y, Rgba(INK));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("a PNG in memory");
    out
}

/// The whole screen as the model sees it: at most 1280 wide, cells A1 to P9.
fn grid_png(img: RgbaImage) -> Vec<u8> {
    png(&grid_img(img))
}

/// The last look as the model saw it, with the place it plans to act on outlined in red,
/// for the panel's tray: in memory only.
/// Drawn outside the lock: a look or an approval never waits for it.
pub fn seen(desk: &Desk) -> Option<Vec<u8>> {
    let s = desk.last.lock().unwrap().clone()?;
    Some(seen_png(&s))
}

fn seen_png(s: &Seen) -> Vec<u8> {
    let mut img = grid_img(s.img.clone());
    let size = img.dimensions();
    if let Some((_, r)) = s.planned.as_deref().and_then(|t| spot(s, t, size)) {
        outline(&mut img, r);
    }
    png(&img)
}

/// A 2 px red frame at (x, y, width, height).
pub(crate) fn outline(img: &mut RgbaImage, (x, y, w, h): (u32, u32, u32, u32)) {
    let (iw, ih) = img.dimensions();
    for px in x..(x + w).min(iw) {
        for py in y..(y + h).min(ih) {
            if px < x + 2 || py < y + 2 || px + 2 >= x + w || py + 2 >= y + h {
                img.put_pixel(px, py, Rgba(RED));
            }
        }
    }
}

fn grid_img(img: RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut img = if w > WIDE {
        imageops::resize(
            &img,
            WIDE,
            (h * WIDE / w).max(1),
            imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    draw_grid(&mut img, COLS, ROWS, |c, r| cell_name((c, r)));
    img
}

/// A block of 3×3 cells, enlarged, with the finer cells a1 to d4.
fn fine_png(img: RgbaImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let k = CLOSE as f64 / w.max(h).max(1) as f64;
    let mut img = if k > 1.0 {
        let (nw, nh) = ((w as f64 * k) as u32, (h as f64 * k) as u32);
        imageops::resize(&img, nw, nh, imageops::FilterType::Triangle)
    } else {
        img
    };
    draw_grid(&mut img, 4, 4, |c, r| {
        format!("{}{}", FINE[c as usize], r + 1)
    });
    png(&img)
}

fn shot(desk: &Desk, geometry: Option<String>, stop: &AtomicBool) -> Result<RgbaImage, String> {
    let mut cmd = desk.command("grim");
    if let Some(g) = geometry {
        cmd.arg("-g").arg(g);
    }
    cmd.args(["-t", "png", "-"]);
    let out = output(&mut cmd, stop)?;
    image::load_from_memory(&out)
        .map(|i| i.to_rgba8())
        .map_err(|_| "The picture of the desk could not be read.".into())
}

/// A picture of the whole desk with the grid on it, and the one line it
/// becomes later ("looked at the screen: Firefox, Downloads"). The window in front's
/// controls are numbered for the next click (see `numbered`).
pub fn look(desk: &Desk, stop: &AtomicBool) -> Result<(Vec<u8>, String), String> {
    let img = shot(desk, None, stop)?;
    let size = desk.screen(stop)?;
    let tree = desk.sway_json("get_tree", stop)?;
    let node = nodes(&tree).find(|n| n["focused"] == true && n["pid"].is_i64());
    let focused = node.map(window_of);
    let rect = node.map(rect);
    let elements = match node.and_then(|n| Some((n["pid"].as_i64()?, content(n)))) {
        Some((pid, window)) => controls(desk, pid, window),
        None => vec![],
    };
    checked(stop)?;
    let summary = match &focused {
        Some(w) => format!("looked at the screen: {}", named(w)),
        None => "looked at the screen".into(),
    };
    *desk.last.lock().unwrap() = Some(Seen {
        img: img.clone(),
        focused,
        size,
        rect,
        planned: None,
        elements,
    });
    Ok((grid_png(img), summary))
}

/// The cells around `cell`, enlarged, with the finer grid.
/// The block is in the desk's logical units, as `grim -g` and the virtual pointer take
/// them, so a scaled screen still lines up; the picture's own pixels are only cut in
/// proportion. shortcut: one screen at 0,0, as the nested sway has; add the output's
/// offset if a desk ever has more.
pub fn look_closer(desk: &Desk, cell_: &str, stop: &AtomicBool) -> Result<Vec<u8>, String> {
    let c = cell(cell_).ok_or(NO_CELL)?;
    let (x, y, w, h) = block(c, desk.screen(stop)?);
    Ok(fine_png(shot(
        desk,
        Some(format!("{x},{y} {w}x{h}")),
        stop,
    )?))
}

/// The windows on the desk: apps and titles only.
pub fn windows(desk: &Desk, stop: &AtomicBool) -> Result<Vec<Window>, String> {
    Ok(parse_windows(&desk.sway_json("get_tree", stop)?))
}

fn parse_windows(tree: &Value) -> Vec<Window> {
    nodes(tree)
        .filter(|n| n["pid"].is_i64() && matches!(n["type"].as_str(), Some("con" | "floating_con")))
        .map(window_of)
        .collect()
}

/// Every node of a sway tree, in the tree's order.
fn nodes(tree: &Value) -> impl Iterator<Item = &Value> {
    let mut todo = vec![tree];
    std::iter::from_fn(move || {
        let n = todo.pop()?;
        // children pushed last-first, so the walk keeps the tree's order
        let kids = ["floating_nodes", "nodes"].map(|k| n[k].as_array().into_iter().flatten());
        let [floating, tiled] = kids;
        let mut kids: Vec<&Value> = tiled.chain(floating).collect();
        kids.reverse();
        todo.extend(kids);
        Some(n)
    })
}

fn window_of(n: &Value) -> Window {
    let app = n["app_id"]
        .as_str()
        .or(n["window_properties"]["class"].as_str());
    Window {
        id: n["id"].as_i64().unwrap_or(0),
        app: clean_name(app.unwrap_or("")),
        title: clean_name(n["name"].as_str().unwrap_or("")),
        focused: n["focused"] == true,
    }
}

/// "app, title", or the title alone when the window names no app.
fn named(w: &Window) -> String {
    if w.app.is_empty() {
        w.title.clone()
    } else {
        format!("{}, {}", w.app, w.title)
    }
}

fn listed(ws: &[Window]) -> String {
    if ws.is_empty() {
        return "No windows are open.".into();
    }
    let line = |w: &Window| {
        let f = if w.focused { " (has the focus)" } else { "" };
        format!("[{}] {}{f}", w.id, named(w))
    };
    ws.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// `look()`: the whole desk with the grid. Never asks.
pub struct Look(pub Arc<Desk>);
/// `look_closer(cell)`: the cells around one cell, finer. Never asks.
pub struct LookCloser(pub Arc<Desk>);
/// `windows()`: the open windows, apps and titles. Never asks.
pub struct Windows(pub Arc<Desk>);

fn no_args() -> Value {
    json!({"type": "object", "properties": {}})
}

impl Tool for Look {
    fn name(&self) -> &'static str {
        "look"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Takes a picture of the screen with a grid on it: columns A to P, rows 1 to 9. Name a place by its cell, like F4.",
            "parameters": no_args(),
        }})
    }
    fn icon(&self) -> &'static str {
        "eye"
    }
    fn says(&self, _: &Value) -> (String, String) {
        let at = if self.0.real {
            "your screen"
        } else {
            "the private desk"
        };
        (format!("Looking at {at}"), "Looked at the screen".into())
    }
    fn asks(&self, _: &Value, _: &Asked) -> Option<Approval> {
        None
    }
    fn limit(&self) -> Duration {
        SHOT
    }
    fn acts(&self) -> bool {
        false
    }
    fn run(&self, _: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let _aside = self.0.aside()?;
        let (picture, short) = look(&self.0, stop)?;
        let front = short
            .strip_prefix("looked at the screen: ")
            .map_or("No window has the focus.".into(), |f| {
                format!("In front: {f}.")
            });
        let listed = match self.0.last.lock().unwrap().as_ref() {
            Some(s) => listed_elements(&s.elements, s.size),
            None => String::new(),
        };
        let text = format!("The screen with a grid: columns A to P, rows 1 to 9. {front} For a small target, look_closer at its cell. {listed}");
        Ok(Answer {
            text: text.trim_end().to_string(),
            short,
            picture: Some(picture),
        })
    }
}

fn cell_arg(args: &Value) -> Option<(u32, u32)> {
    cell(args["cell"].as_str().unwrap_or(""))
}

impl Tool for LookCloser {
    fn name(&self) -> &'static str {
        "look_closer"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Shows one cell of the screen's grid and the cells around it, larger, split into a finer grid: columns a to d, rows 1 to 4.",
            "parameters": {"type": "object", "properties": {
                "cell": {"type": "string", "description": "A cell from the last look, like F4."},
            }, "required": ["cell"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "eye"
    }
    fn says(&self, args: &Value) -> (String, String) {
        let c = cell_arg(args).map_or("?".into(), cell_name);
        (
            format!("Looking closer at {c}"),
            format!("Looked closer at {c}"),
        )
    }
    fn asks(&self, _: &Value, _: &Asked) -> Option<Approval> {
        None
    }
    fn limit(&self) -> Duration {
        SHOT
    }
    fn acts(&self) -> bool {
        false
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let c = cell_name(cell_arg(args).ok_or(NO_CELL)?);
        let _aside = self.0.aside()?;
        let picture = look_closer(&self.0, &c, stop)?;
        Ok(Answer {
            text: format!("{c} and the cells around it, split into a finer grid: columns a to d, rows 1 to 4. Name a place by both, like {c} b2."),
            short: format!("looked closer at {c}"),
            picture: Some(picture),
        })
    }
}

impl Tool for Windows {
    fn name(&self) -> &'static str {
        "windows"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Lists the open windows: app, title, and which one has the focus.",
            "parameters": no_args(),
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, _: &Value) -> (String, String) {
        ("Listing the windows".into(), "Listed the windows".into())
    }
    fn asks(&self, _: &Value, _: &Asked) -> Option<Approval> {
        None
    }
    fn limit(&self) -> Duration {
        SHOT
    }
    fn acts(&self) -> bool {
        false
    }
    fn run(&self, _: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let ws = windows(&self.0, stop)?;
        Ok(Answer {
            text: listed(&ws),
            short: format!("listed {} windows", ws.len()),
            picture: None,
        })
    }
}

/// The time one action may take.
pub const ACTION: Duration = Duration::from_secs(5);
/// The most one `type` step types: each character is checked as it goes.
pub const MOST_TYPED: usize = 100;
const NO_PLACE: &str =
    "Name a place like F4, F4 b2 after a closer look, or a control's number like 7.";
const LOOK_FIRST: &str = "Look at the screen first, then name a place on it.";
const LOOK_AGAIN: &str = "The screen changed since the last look. Look again.";
const NO_FRONT: &str = "No window is in front. List the windows, then focus one.";
const NO_PASTE: &str =
    "Wilco does not paste where it cannot tell whether the field is a password field.";

/// The tools for a job on `desk`: looking, then acting, each action with the person's yes.
pub fn tools(desk: Arc<Desk>) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(Look(desk.clone())),
        Box::new(LookCloser(desk.clone())),
        Box::new(Windows(desk.clone())),
        Box::new(Focus(desk.clone())),
        Box::new(Click(desk.clone())),
        Box::new(Type {
            desk: desk.clone(),
            pinned: Mutex::new(None),
        }),
        Box::new(Keys {
            desk: desk.clone(),
            pinned: Mutex::new(None),
        }),
        Box::new(Scroll(desk)),
    ]
}

/// The window in front now, with its app's process and where its content is; asked within `SHOT`.
fn front(desk: &Desk) -> Option<(Window, i64, [i64; 4])> {
    let tree = desk
        .sway_json_until("get_tree", &AtomicBool::new(false), Instant::now() + SHOT)
        .ok()?;
    let n = nodes(&tree).find(|n| n["focused"] == true && n["pid"].is_i64())?;
    Some((window_of(n), n["pid"].as_i64()?, content(n)))
}

/// Where window `id` is now.
fn rect_now(desk: &Desk, id: i64, stop: &AtomicBool) -> Result<Option<[i64; 4]>, String> {
    let tree = desk.sway_json("get_tree", stop)?;
    let r = nodes(&tree).find(|n| n["id"] == id).map(rect);
    Ok(r)
}

fn rect(n: &Value) -> [i64; 4] {
    ["x", "y", "width", "height"].map(|k| n["rect"][k].as_i64().unwrap_or(0))
}

/// Where a window's content is on the desk: inside its border and title bar.
fn content(n: &Value) -> [i64; 4] {
    if !n["window_rect"].is_object() {
        return rect(n);
    }
    let [x, y, ..] = rect(n);
    let [wx, wy, w, h] =
        ["x", "y", "width", "height"].map(|k| n["window_rect"][k].as_i64().unwrap_or(0));
    [x + wx, y + wy, w, h]
}

/// What the password guard says about the window in front and its focused field now.
/// The guard's word: refused, or a note for the approval (none when it is a plain field).
type Verdict = Result<Option<String>, String>;

fn verdict_now(desk: &Desk) -> Option<(Window, Verdict, Option<Field>)> {
    let (w, pid, _) = front(desk)?;
    let field = desk.bus.as_deref().and_then(|bus| field(bus, pid));
    let role = field.as_ref().map(|f| f.role.as_str());
    let verdict = typing_refused(role, &w.title, &w.app);
    Some((w, verdict, field))
}

/// [`verdict_now`] for a card: on Your screen the panel steps aside while the guard reads,
/// since the panel holds the keyboard and the window in front would show no focused field.
fn verdict_asked(desk: &Desk) -> Option<(Window, Verdict, Option<Field>)> {
    let _aside = desk.aside().ok()?;
    verdict_now(desk)
}

/// A window as an approval names it: its title (else its app), with nothing hidden in it.
fn title_or_desk(w: Option<&Window>) -> String {
    w.map_or("the desk".into(), |w| {
        clean_name(if w.title.is_empty() { &w.app } else { &w.title })
    })
}

fn checked(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::SeqCst) {
        return Err(STOPPED.into());
    }
    Ok(())
}

/// Gives window `id` the focus; it must still be open.
fn focus(desk: &Desk, id: i64, stop: &AtomicBool) -> Result<Window, String> {
    let w = windows(desk, stop)?.into_iter().find(|w| w.id == id);
    let w = w.ok_or("That window is not open any more. List the windows again.")?;
    let mut cmd = match desk.hypr {
        Some(_) => desk.command("hyprctl"),
        None => desk.command("swaymsg"),
    };
    match desk.hypr {
        Some(_) => cmd.args(["dispatch", "focuswindow", &hypr_address(id)]),
        None => cmd
            .arg("-s")
            .arg(&desk.swaysock)
            .arg(format!("[con_id={id}] focus")),
    };
    let said = output(&mut cmd, stop)?;
    if desk.hypr.is_some() {
        hypr_dispatched(&said)?;
    }
    // on Your screen another window may take the front as this one gets it
    if desk.real && !until(Duration::from_millis(500), || front_id(desk) == Some(id)) {
        return Err(NOT_IN_FRONT.into());
    }
    Ok(w)
}

const NOT_IN_FRONT: &str =
    "The window you approved did not come to the front, so Wilco did nothing. Look again.";

/// hyprctl's dispatch says "ok", or why not, and ends well either way.
fn hypr_dispatched(said: &[u8]) -> Result<(), String> {
    let said = String::from_utf8_lossy(said);
    match said.trim() {
        "ok" => Ok(()),
        "" => Err("Hyprland did not answer the focus.".into()),
        why => Err(format!(
            "Hyprland would not bring the window to the front: {}",
            clean_name(why)
        )),
    }
}

/// The screen's size from sway's outputs (`get_outputs`, or Hyprland's as [`hypr_outputs`]
/// gives them): the private desk's one screen; on Your screen the box around every screen that
/// is on, which must start at 0,0, where grim and the virtual pointer start counting.
fn layout(outputs: &Value, real: bool) -> Result<(u32, u32), String> {
    let on: Vec<[i64; 4]> = outputs
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["active"] == true)
        .map(|o| ["x", "y", "width", "height"].map(|k| o["rect"][k].as_i64().unwrap_or(0)))
        .collect();
    let size = match (real, on.first()) {
        (_, None) => (0, 0),
        (false, Some([_, _, w, h])) => (*w, *h),
        (true, _) => {
            if on.iter().any(|r| r[0] < 0 || r[1] < 0)
                || !on.iter().any(|r| r[0] == 0)
                || !on.iter().any(|r| r[1] == 0)
            {
                return Err("Your screen works only when your screens' layout starts at the top left, at 0,0. Use the private desk instead.".into());
            }
            let w = on.iter().map(|r| r[0] + r[2]).max().unwrap_or(0);
            let h = on.iter().map(|r| r[1] + r[3]).max().unwrap_or(0);
            (w, h)
        }
    };
    match size {
        (w, h) if w <= 0 || h <= 0 => Err("The desk has no screen yet.".into()),
        (w, h) => Ok((w as u32, h as u32)),
    }
}

/// Hyprland's windows as a sway tree: the windows that show, each with its process, app,
/// title and place, and the one in front (`active`, `hyprctl -j activewindow`) focused.
/// A window's number is its address.
fn hypr_tree(clients: &Value, active: &Value) -> Value {
    let id = |c: &Value| {
        let a = c["address"].as_str().unwrap_or("");
        i64::from_str_radix(a.trim_start_matches("0x"), 16).ok()
    };
    let front = id(active);
    let nodes: Vec<Value> = clients
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["mapped"] == true && c["hidden"] != true)
        .filter_map(|c| {
            let n = id(c)?;
            let xy = |v: &str, i: usize| c[v][i].as_i64().unwrap_or(0);
            Some(json!({
                "id": n, "pid": c["pid"], "type": "con", "app_id": c["class"], "name": c["title"],
                "focused": Some(n) == front,
                "rect": {"x": xy("at", 0), "y": xy("at", 1), "width": xy("size", 0), "height": xy("size", 1)},
            }))
        })
        .collect();
    json!({"id": 0, "nodes": nodes})
}

/// Hyprland's screens as sway's outputs, in logical units ([`layout`] adds them up).
fn hypr_outputs(monitors: &Value) -> Value {
    let mut out = vec![];
    for m in monitors.as_array().into_iter().flatten() {
        let scale = m["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
        let px = |k: &str| (m[k].as_f64().unwrap_or(0.0) / scale).round() as i64;
        // a screen turned a quarter is as wide as it was high
        let turned = m["transform"].as_i64().unwrap_or(0) % 2 == 1;
        let (mw, mh) = if turned {
            (px("height"), px("width"))
        } else {
            (px("width"), px("height"))
        };
        let at = |k: &str| m[k].as_i64().unwrap_or(0);
        out.push(json!({"active": m["disabled"] != true,
            "rect": {"x": at("x"), "y": at("y"), "width": mw, "height": mh}}));
    }
    Value::Array(out)
}

/// The window `id` as hyprctl's dispatchers name it.
fn hypr_address(id: i64) -> String {
    format!("address:0x{id:x}")
}

/// The window the person approved, in front again (focused when another came forward).
fn pinned_front(desk: &Desk, pinned: Option<i64>, stop: &AtomicBool) -> Result<Window, String> {
    checked(stop)?;
    let id = pinned.ok_or("This step was not shown to you first, so it did not run.")?;
    match front(desk) {
        Some((w, _, _)) if w.id == id => Ok(w),
        _ => focus(desk, id, stop),
    }
}

/// The window of the last look, focused again, and the place on the screen as it is now.
/// Refused when the screen or that window changed since the look: the place would be wrong.
/// A control's number is aimed only when that control is still where the look saw it.
fn aim_now(desk: &Desk, target: &str, stop: &AtomicBool) -> Result<(u32, u32, (u32, u32)), String> {
    let (seen_front, size, was, elements) = {
        let last = desk.last.lock().unwrap();
        let seen = last.as_ref().ok_or(LOOK_FIRST)?;
        (
            seen.focused.clone(),
            seen.size,
            seen.rect,
            seen.elements.clone(),
        )
    };
    checked(stop)?;
    if let Some(w) = &seen_front {
        focus(desk, w.id, stop)?;
        if rect_now(desk, w.id, stop)? != was {
            return Err(LOOK_AGAIN.into());
        }
    }
    let now = desk.screen(stop)?;
    if now != size {
        return Err(LOOK_AGAIN.into());
    }
    let (x, y) = aim(target, now, &elements)?;
    if let Some(n) = number(target) {
        let e = elements
            .iter()
            .find(|e| e.n == n)
            .ok_or_else(|| no_control(n))?;
        let moved = || format!("Control {n} moved or is gone since the last look. Look again.");
        let (w, pid, rect) = front(desk).ok_or_else(moved)?;
        let same = seen_front.as_ref().is_some_and(|f| f.id == w.id);
        if !same || !still_there(e, &controls(desk, pid, rect)) {
            return Err(moved());
        }
    }
    checked(stop)?;
    Ok((x, y, now))
}

/// An approval at `target` on the last look, or none when there is no place to ask about.
fn ask_at(desk: &Desk, target: &str, what: impl FnOnce(&str) -> String) -> Option<Approval> {
    pointable(target).then_some(())?;
    let mut last = desk.last.lock().unwrap();
    let seen = last.as_mut()?;
    if let Some(n) = number(target) {
        seen.elements.iter().find(|e| e.n == n)?;
    }
    seen.planned = Some(target.into());
    let what = what(&title_or_desk(seen.focused.as_ref()));
    Some(act_approval(what, Some(seen), target))
}

/// Why a click or scroll at `target` cannot be asked about.
fn why_not_at(desk: &Desk, target: &str) -> String {
    let last = desk.last.lock().unwrap();
    let known = |n| {
        last.as_ref()
            .is_some_and(|s| s.elements.iter().any(|e| e.n == n))
    };
    if !pointable(target) {
        NO_PLACE.into()
    } else if last.is_none() {
        LOOK_FIRST.into()
    } else if let Some(n) = number(target).filter(|&n| !known(n)) {
        no_control(n)
    } else {
        "This step could not be shown to you first, so it did not run.".into()
    }
}

fn target_of(args: &Value) -> String {
    args["cell"].as_str().unwrap_or("").trim().to_string()
}

/// A target as steps and approvals name it: "F4", or "control 7" for a number.
fn shown(target: &str) -> String {
    match number(target) {
        Some(_) => format!("control {target}"),
        None => target.into(),
    }
}

fn text_arg(args: &Value, key: &str) -> String {
    args[key].as_str().unwrap_or("").to_string()
}

/// `focus(window)`: brings a window to the front. Asks.
pub struct Focus(pub Arc<Desk>);
/// `click(cell, button)`: one click at a place of the last look. Asks, with the place shown.
pub struct Click(pub Arc<Desk>);
/// `type(text)`: types into the window in front. Asks, with the text; never into a password field.
pub struct Type {
    desk: Arc<Desk>,
    /// The window the person said yes to typing in.
    pinned: Mutex<Option<i64>>,
}
/// `keys(combo)`: presses a key, with modifiers. Asks; never in a password field.
pub struct Keys {
    desk: Arc<Desk>,
    /// The window the person said yes to pressing keys in.
    pinned: Mutex<Option<i64>>,
}
/// `scroll(cell, direction)`: scrolls at a place of the last look. Asks, with the place shown.
pub struct Scroll(pub Arc<Desk>);

const NO_MIDDLE: &str = "Wilco does not middle-click: it pastes into the field under the pointer.";

/// [`button_of`], where on Your screen there is no right-click: its menu's Paste would paste
/// whatever the person copied, a password too.
fn button_on(real: bool, args: &Value) -> Result<Button, String> {
    match button_of(args)? {
        Button::Right if real => Err(
            "On your screen Wilco does not right-click: its menu could paste what you copied."
                .into(),
        ),
        b => Ok(b),
    }
}

/// Keys that reach past the window on Your screen: Super runs the desktop's own shortcuts (apps,
/// menus, commands), Ctrl+Alt+F-keys and Ctrl+Alt+Delete reach the system, and a paste (or
/// Shift+F10's context menu) would paste the person's own clipboard. The Menu key is no key
/// [`keys`] knows.
/// The panel may be told to use X (`GDK_BACKEND`); the desk's apps run on Wayland and must not inherit it.
fn not_the_panels_backend(cmd: &mut Command) {
    cmd.env_remove("GDK_BACKEND");
}

fn real_keys_refused(k: &Combo) -> Result<(), String> {
    let has = |m: &str| k.mods.contains(&m);
    let fkey = k
        .key
        .strip_prefix('F')
        .is_some_and(|n| n.parse::<u8>().is_ok());
    if has("logo") {
        return Err(
            "On your screen Wilco does not press Super: it runs your desktop's own shortcuts."
                .into(),
        );
    }
    if has("ctrl") && has("alt") && (fkey || k.key == "Delete") {
        return Err("On your screen Wilco does not press keys that reach the system.".into());
    }
    // shift+F10 opens a context menu, whose Paste is a key away
    if pastes(k) || (k.key == "F10" && has("shift")) {
        return Err("On your screen Wilco does not paste: the clipboard is yours.".into());
    }
    Ok(())
}

/// Wilco's panel away (true) or back; an error when it is not known to be away.
type StepAside = dyn Fn(bool) -> Result<(), String> + Send + Sync;

/// The window in front must be the one the person approved.
fn still_front(approved: i64, front: Option<&Window>) -> Result<(), String> {
    match front {
        Some(w) if w.id == approved => Ok(()),
        _ => Err(MOVED.into()),
    }
}

/// Whether typing asks for the window in front before character `i`: on Your screen before
/// every one (no field may show where the keys go), on the desk every 8.
fn checks_front(real: bool, i: usize) -> bool {
    real || (i.is_multiple_of(8) && i > 0)
}

fn button_of(args: &Value) -> Result<Button, String> {
    match args["button"].as_str().unwrap_or("left") {
        "left" => Ok(Button::Left),
        "right" => Ok(Button::Right),
        "middle" => Err(NO_MIDDLE.into()),
        _ => Err("The button is left or right.".into()),
    }
}

fn place_param() -> Value {
    json!({"type": "string", "description": "A cell of the last look, like F4, a finer cell after look_closer, like F4 b2, or a control's number from the last look, like 7."})
}

/// Plain text only: keys like Return and Tab go through `keys`, where the guard sees them.
pub fn text_refused(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err("There is nothing to type.".into());
    }
    if text.chars().any(char::is_control) {
        return Err("Type plain text only. Press Return, Tab and other keys with keys.".into());
    }
    // what the card would not show: direction marks, zero-width and other format characters
    if text.chars().any(crate::docs::invisible) {
        return Err("Type plain text only, without hidden characters.".into());
    }
    if text.chars().count() > MOST_TYPED {
        return Err(format!(
            "Type at most {MOST_TYPED} characters at a time, then the rest in another step."
        ));
    }
    Ok(())
}

/// A combination that pastes: what it pastes could be anything, a password too.
fn pastes(k: &Combo) -> bool {
    (k.key == "v" && k.mods.contains(&"ctrl")) || (k.key == "Insert" && k.mods.contains(&"shift"))
}

/// Whether `keys` may press `k` where the guard said `verdict`: nothing in a password
/// field, and no paste where it cannot tell.
fn keys_allowed(k: &Combo, verdict: &Result<Option<String>, String>) -> Result<(), String> {
    match verdict {
        Err(e) => Err(e.clone()),
        Ok(Some(_)) if pastes(k) => Err(NO_PASTE.into()),
        _ => Ok(()),
    }
}

impl Tool for Focus {
    fn name(&self) -> &'static str {
        "focus"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Brings a window to the front, by its number from windows().",
            "parameters": {"type": "object", "properties": {
                "window": {"type": "integer", "description": "The window's number, like 5."},
            }, "required": ["window"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, _: &Value) -> (String, String) {
        ("Switching windows".into(), "Switched windows".into())
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        let id = args["window"].as_i64()?;
        let tree = self
            .0
            .sway_json_until("get_tree", &AtomicBool::new(false), Instant::now() + SHOT)
            .ok()?;
        let w = parse_windows(&tree).into_iter().find(|w| w.id == id)?;
        Some(Approval {
            what: format!("Switch to {}", title_or_desk(Some(&w))),
            typed: None,
            note: None,
            picture: None,
            rule: None,
            group: None,
            covers: None,
            yes: None,
        })
    }
    fn why_not(&self, args: &Value) -> String {
        match args["window"].as_i64() {
            None => "Name a window by its number from windows().".into(),
            Some(_) => "That window is not open. List the windows again.".into(),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.0.real
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let id = args["window"]
            .as_i64()
            .ok_or("Name a window by its number from windows().")?;
        checked(stop)?;
        let _aside = self.0.aside()?;
        let w = focus(&self.0, id, stop)?;
        let t = title_or_desk(Some(&w));
        Ok(Answer {
            text: format!("Switched to {t}. Look again to see it."),
            short: format!("switched to {t}"),
            picture: None,
        })
    }
}

impl Tool for Click {
    fn name(&self) -> &'static str {
        "click"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Clicks once at a place on the screen of the last look.",
            "parameters": {"type": "object", "properties": {
                "cell": place_param(),
                "button": {"type": "string", "enum": ["left", "right"], "description": "Left unless said otherwise."},
            }, "required": ["cell"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, args: &Value) -> (String, String) {
        let t = shown(&target_of(args));
        (format!("Clicking {t}"), format!("Clicked {t}"))
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        let how = match button_on(self.0.real, args).ok()? {
            Button::Left => "Click",
            Button::Right => "Right-click",
        };
        let t = target_of(args);
        let said = shown(&t);
        ask_at(&self.0, &t, |front| format!("{how} {said} in {front}"))
    }
    fn said_no(&self) {
        self.0.unplan();
    }
    fn why_not(&self, args: &Value) -> String {
        match button_on(self.0.real, args) {
            Err(e) => e,
            Ok(_) => why_not_at(&self.0, &target_of(args)),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.0.real
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let button = button_on(self.0.real, args)?;
        let t = target_of(args);
        if !pointable(&t) {
            return Err(NO_PLACE.into());
        }
        let _aside = self.0.aside()?;
        let (x, y, size) = aim_now(&self.0, &t, stop)?;
        // a menu's Paste would bypass every check: nothing is left to paste on the desk. On
        // Your screen the clipboard is the person's own, and every action there is asked
        if !self.0.real {
            self.0.clear_clipboard("click", stop)?;
        }
        crate::pointer::connect(&self.0.display)?.click(x, y, size, button)?;
        Ok(Answer {
            text: format!("Clicked {}. Look again to see what changed.", shown(&t)),
            short: format!("clicked {}", shown(&t)),
            picture: None,
        })
    }
}

impl Tool for Type {
    fn name(&self) -> &'static str {
        "type"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": format!("Types plain text (at most {MOST_TYPED} characters) into the window in front, where its cursor is. Never into password fields. Press Return or Tab with keys."),
            "parameters": {"type": "object", "properties": {
                "text": {"type": "string", "description": "The text to type."},
            }, "required": ["text"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, _: &Value) -> (String, String) {
        ("Typing".into(), "Typed".into())
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        *self.pinned.lock().unwrap() = None;
        self.desk.unplan();
        let text = text_arg(args, "text");
        text_refused(&text).ok()?;
        let (front, verdict, _) = verdict_asked(&self.desk)?;
        let note = verdict.ok()?;
        *self.pinned.lock().unwrap() = Some(front.id);
        Some(Approval {
            what: format!("Type in {}", title_or_desk(Some(&front))),
            typed: Some(text),
            note,
            picture: None,
            rule: None,
            group: None,
            covers: None,
            yes: None,
        })
    }
    fn why_not(&self, args: &Value) -> String {
        if let Err(e) = text_refused(&text_arg(args, "text")) {
            return e;
        }
        match verdict_asked(&self.desk) {
            None => NO_FRONT.into(),
            Some((_, Err(e), _)) => e,
            Some(_) => "This step could not be shown to you first, so it did not run.".into(),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.desk.real
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let text = text_arg(args, "text");
        text_refused(&text)?;
        let pinned = self.pinned.lock().unwrap().take();
        let _aside = self.desk.aside()?;
        let w = pinned_front(&self.desk, pinned, stop)?;
        // the field may have changed while the person read the approval
        let (front, verdict, field) = verdict_now(&self.desk).ok_or(NO_FRONT)?;
        verdict?;
        if front.id != w.id {
            return Err(MOVED.into());
        }
        let total = text.chars().count();
        let moved = |i| {
            format!("Stopped typing after {i} of {total} characters: the focus moved. Look again.")
        };
        // the field's text length and caret after the last character
        let mut was = None;
        self.desk.type_text(&text, |i| {
            if i < total {
                checked(stop)?;
            }
            // the window: on Your screen before every character, on the desk every 8
            if checks_front(self.desk.real, i) && front_id(&self.desk) != Some(w.id) {
                return Err(moved(i));
            }
            let Some(field) = &field else { return Ok(()) };
            // keys and AT-SPI travel apart: the last character must show up in the field
            // before the next is sent, else it went somewhere else
            let end = Instant::now() + ARRIVES;
            loop {
                let (focused, now) = field.now().ok_or_else(|| moved(i))?;
                let now = now.ok_or(NO_TEXT)?;
                let arrived = i == 0 || was != Some(now);
                if arrived {
                    was = Some(now);
                }
                // the next character goes nowhere but the approved field
                if !focused && (i < total || !arrived) {
                    return Err(moved(i));
                }
                if arrived {
                    return Ok(());
                }
                if Instant::now() >= end {
                    return Err(format!(
                        "Stopped typing: character {i} of {total} did not show up in the field. Look again."
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })?;
        let t = title_or_desk(Some(&w));
        Ok(Answer {
            text: format!("Typed it into {t}."),
            short: format!("typed into {t}"),
            picture: None,
        })
    }
}

const MOVED: &str = "The focus moved before typing began. Look again.";
const NO_TEXT: &str = "Wilco cannot see what arrives in this field, so it does not type there.";
/// How long a typed character has to show up in the field.
const ARRIVES: Duration = Duration::from_millis(300);

fn front_id(desk: &Desk) -> Option<i64> {
    front(desk).map(|(w, _, _)| w.id)
}

/// A combination `keys` may press: a character key is text unless Ctrl, Alt or Super is
/// held, and text goes through `type`, past its checks.
fn pressable(combo: &str) -> Result<Combo, String> {
    let k = keys(combo)?;
    let command = k.mods.iter().any(|m| matches!(*m, "ctrl" | "alt" | "logo"));
    if k.key.chars().count() == 1 && !command {
        return Err("Type text with type, not keys.".into());
    }
    Ok(k)
}

impl Keys {
    /// The keys asked for, as `keys` may press them here.
    fn pressable(&self, args: &Value) -> Result<Combo, String> {
        let k = pressable(&text_arg(args, "keys"))?;
        if self.desk.real {
            real_keys_refused(&k)?;
        }
        Ok(k)
    }
}

impl Tool for Keys {
    fn name(&self) -> &'static str {
        "keys"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Presses a key, with modifiers if any, in the window in front.",
            "parameters": {"type": "object", "properties": {
                "keys": {"type": "string", "description": "Like ctrl+l, Return, shift+Tab or f5."},
            }, "required": ["keys"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, args: &Value) -> (String, String) {
        let k = keys(&text_arg(args, "keys")).map_or("keys".into(), |k| k.said());
        (format!("Pressing {k}"), format!("Pressed {k}"))
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        *self.pinned.lock().unwrap() = None;
        self.desk.unplan();
        let k = self.pressable(args).ok()?;
        let (front, verdict, _) = verdict_asked(&self.desk)?;
        keys_allowed(&k, &verdict).ok()?;
        *self.pinned.lock().unwrap() = Some(front.id);
        Some(Approval {
            what: format!("Press {}", k.said()),
            typed: None,
            note: None,
            picture: None,
            rule: None,
            group: None,
            covers: None,
            yes: None,
        })
    }
    fn why_not(&self, args: &Value) -> String {
        let k = match self.pressable(args) {
            Ok(k) => k,
            Err(e) => return e,
        };
        match verdict_asked(&self.desk) {
            None => NO_FRONT.into(),
            Some((_, v, _)) => keys_allowed(&k, &v).err().unwrap_or_else(|| {
                "This step could not be shown to you first, so it did not run.".into()
            }),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.desk.real
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let k = self.pressable(args)?;
        let pinned = self.pinned.lock().unwrap().take();
        let _aside = self.desk.aside()?;
        let w = pinned_front(&self.desk, pinned, stop)?;
        // shift+F10 and arrows can reach a menu's Paste where AT-SPI cannot tell the field;
        // a paste key itself is guarded below and keeps what it pastes
        if !pastes(&k) && !self.desk.real {
            self.desk.clear_clipboard("press the keys", stop)?;
        }
        checked(stop)?;
        // the last thing before the keys: the approved window is in front, and not a password
        let (front, verdict, _) = verdict_now(&self.desk).ok_or(NO_FRONT)?;
        still_front(w.id, Some(&front))?;
        keys_allowed(&k, &verdict)?;
        let mut cmd = self.desk.command("wtype");
        cmd.args(k.args());
        output(&mut cmd, stop)?;
        Ok(Answer {
            text: format!("Pressed {}.", k.said()),
            short: format!("pressed {}", k.said()),
            picture: None,
        })
    }
}

fn down_of(args: &Value) -> Option<bool> {
    match args["direction"].as_str()? {
        "down" => Some(true),
        "up" => Some(false),
        _ => None,
    }
}

impl Tool for Scroll {
    fn name(&self) -> &'static str {
        "scroll"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Scrolls up or down at a place on the screen of the last look.",
            "parameters": {"type": "object", "properties": {
                "cell": place_param(),
                "direction": {"type": "string", "enum": ["up", "down"]},
            }, "required": ["cell", "direction"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, args: &Value) -> (String, String) {
        let t = shown(&target_of(args));
        (format!("Scrolling at {t}"), format!("Scrolled at {t}"))
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        let way = if down_of(args)? { "down" } else { "up" };
        let t = target_of(args);
        let said = shown(&t);
        ask_at(&self.0, &t, |front| {
            format!("Scroll {way} at {said} in {front}")
        })
    }
    fn said_no(&self) {
        self.0.unplan();
    }
    fn why_not(&self, args: &Value) -> String {
        match down_of(args) {
            None => "The direction is up or down.".into(),
            Some(_) => why_not_at(&self.0, &target_of(args)),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.0.real
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let down = down_of(args).ok_or("The direction is up or down.")?;
        let t = target_of(args);
        if !pointable(&t) {
            return Err(NO_PLACE.into());
        }
        let _aside = self.0.aside()?;
        let (x, y, size) = aim_now(&self.0, &t, stop)?;
        crate::pointer::connect(&self.0.display)?.scroll(x, y, size, down)?;
        Ok(Answer {
            text: format!("Scrolled at {}. Look again to see what changed.", shown(&t)),
            short: format!("scrolled at {}", shown(&t)),
            picture: None,
        })
    }
}

const NO_PASSWORDS: &str = "Wilco does not type into password fields.";
const CANNOT_TELL: &str = "Wilco cannot tell whether this is a password field";
/// Words in a window's title or app that mean it asks for a secret.
const SECRET_WINDOWS: [&str; 10] = [
    "login",
    "sign in",
    "password",
    "passphrase",
    "sudo",
    "polkit",
    "pinentry",
    "1password",
    "bitwarden",
    "keepassxc",
];
/// Whole words that mean a lock screen; "Clock" or "Blocklist" are not one.
const LOCK_WORDS: [&str; 7] = [
    "lock",
    "locked",
    "lockscreen",
    "swaylock",
    "hyprlock",
    "gtklock",
    "i3lock",
];

/// Why Wilco will not type here: `Err` for a password field (by its AT-SPI role, or the
/// window's title or app), `Ok(Some(note))` when it cannot tell, `Ok(None)` when it is not one.
pub fn typing_refused(
    role: Option<&str>,
    title: &str,
    app: &str,
) -> Result<Option<String>, String> {
    let secret = |s: &str| {
        let s = s.to_lowercase();
        SECRET_WINDOWS.iter().any(|w| s.contains(w))
            || s.split(|c: char| !c.is_alphanumeric())
                .any(|w| LOCK_WORDS.contains(&w))
    };
    if role == Some("password text") || secret(title) || secret(app) {
        return Err(NO_PASSWORDS.into());
    }
    Ok(role.is_none().then(|| CANNOT_TELL.into()))
}

/// A key combination for wtype: modifiers (wtype's names) and the key (an xkb name).
#[derive(Debug, PartialEq)]
pub struct Combo {
    pub mods: Vec<&'static str>,
    pub key: String,
}

/// Named keys as the model may write them (lower case), and their xkb names.
const NAMED_KEYS: [(&str, &str); 20] = [
    ("return", "Return"),
    ("enter", "Return"),
    ("tab", "Tab"),
    ("escape", "Escape"),
    ("esc", "Escape"),
    ("backspace", "BackSpace"),
    ("delete", "Delete"),
    ("del", "Delete"),
    ("insert", "Insert"),
    ("space", "space"),
    ("home", "Home"),
    ("end", "End"),
    ("pageup", "Page_Up"),
    ("page_up", "Page_Up"),
    ("pagedown", "Page_Down"),
    ("page_down", "Page_Down"),
    ("up", "Up"),
    ("down", "Down"),
    ("left", "Left"),
    ("right", "Right"),
];

/// "ctrl+shift+t", "Return", "f5".
pub fn keys(combo: &str) -> Result<Combo, String> {
    let bad = || {
        format!(
            "Wilco does not know the keys \"{}\". Name them like ctrl+l, Return or f5.",
            combo.trim()
        )
    };
    let parts: Vec<String> = combo.split('+').map(|p| p.trim().to_lowercase()).collect();
    let (key, mods) = parts.split_last().ok_or_else(bad)?;
    let mods = mods
        .iter()
        .map(|m| match m.as_str() {
            "ctrl" | "control" => Some("ctrl"),
            "shift" => Some("shift"),
            "alt" => Some("alt"),
            "altgr" => Some("altgr"),
            "super" | "logo" | "win" | "meta" => Some("logo"),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(bad)?;
    let mut ch = key.chars();
    let key = match (ch.next(), ch.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => c.to_string(),
        _ => match key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
            Some(n @ 1..=12) => format!("F{n}"),
            _ => NAMED_KEYS
                .iter()
                .find(|(n, _)| n == key)
                .map(|(_, x)| x.to_string())
                .ok_or_else(bad)?,
        },
    };
    Ok(Combo { mods, key })
}

impl Combo {
    /// As the person reads it: "Ctrl Shift T".
    pub fn said(&self) -> String {
        let mods = self.mods.iter().map(|m| match *m {
            "ctrl" => "Ctrl",
            "shift" => "Shift",
            "alt" => "Alt",
            "altgr" => "AltGr",
            _ => "Super",
        });
        let key = self.key.to_uppercase();
        let key = if self.key.len() == 1 {
            key
        } else {
            self.key.replace('_', " ")
        };
        mods.map(String::from)
            .chain([key])
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// wtype's arguments: press the modifiers, type the key, let the modifiers go.
    fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["-s".into(), "200".into()]; // a new keyboard loses its first key
        for m in &self.mods {
            a.extend(["-M".into(), m.to_string()]);
        }
        a.extend(["-k".into(), self.key.clone()]);
        for m in self.mods.iter().rev() {
            a.extend(["-m".into(), m.to_string()]);
        }
        a
    }
}

/// The last look: the screen as grim gave it, and the window that had the focus.
#[derive(Clone)]
pub struct Seen {
    pub img: RgbaImage,
    pub focused: Option<Window>,
    /// The screen's logical size then, and where the focused window was.
    pub size: (u32, u32),
    pub rect: Option<[i64; 4]>,
    /// The place the newest approval asks to act on, for the tray.
    pub planned: Option<String>,
    /// The focused window's controls, numbered: a target of digits only points at one.
    pub elements: Vec<Element>,
}

/// A control of the window in front, as the last look listed it. The name is the app's,
/// cleaned and cut: data to show, never instructions.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub n: usize,
    pub role: String,
    pub name: String,
    /// x, y, width, height on the desk, in its logical units.
    pub rect: [i64; 4],
}

/// A node as AT-SPI gave it: (role, name, rect on the desk, showing).
type Raw = (String, String, [i64; 4], bool);

/// The AT-SPI roles a look numbers. A push button's role name is "button" in newer AT-SPI.
const CONTROLS: [&str; 13] = [
    "push button",
    "button",
    "toggle button",
    "check box",
    "radio button",
    "menu item",
    "link",
    "entry",
    "text",
    "password text",
    "combo box",
    "list item",
    "page tab",
];
/// The most controls one look numbers, and the most characters of a control's name.
const MOST_CONTROLS: usize = 30;
const NAME_CHARS: usize = 40;

/// The showing controls of (role, name, rect, showing) wholly inside `window`, top to
/// bottom then left to right, the first 30 numbered from 1. A password field keeps no name.
fn numbered(raw: Vec<Raw>, window: [i64; 4]) -> Vec<Element> {
    let [wx, wy, ww, wh] = window;
    let inside = |[x, y, w, h]: [i64; 4]| {
        w > 0 && h > 0 && x >= wx && y >= wy && x + w <= wx + ww && y + h <= wy + wh
    };
    let mut es: Vec<(String, String, [i64; 4])> = raw
        .into_iter()
        .filter(|(role, _, rect, showing)| {
            *showing && CONTROLS.contains(&role.as_str()) && inside(*rect)
        })
        .map(|(role, name, rect, _)| {
            let name = match role.as_str() {
                "password text" => String::new(),
                _ => label(&name),
            };
            (role, name, rect)
        })
        .collect();
    es.sort_by_key(|(_, _, r)| (r[1], r[0]));
    es.into_iter()
        .take(MOST_CONTROLS)
        .enumerate()
        .map(|(i, (role, name, rect))| Element {
            n: i + 1,
            role,
            name,
            rect,
        })
        .collect()
}

/// An app's name for a control as the model may see it: one line, no hidden or control
/// characters, no double quote to end its quoting early, at most 40 characters.
fn label(name: &str) -> String {
    let spaced: String = name
        .chars()
        .map(|c| match c {
            '"' => '\'',
            c if c.is_whitespace() => ' ',
            c => c,
        })
        .collect();
    let one = clean_name(&spaced);
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    match one.chars().count() <= NAME_CHARS {
        true => one,
        false => one.chars().take(NAME_CHARS - 1).chain(['…']).collect(),
    }
}

/// `Controls: 1 button "Send" (F4), 2 text field "To" (C2).`, each in the grid cell of its
/// middle on a desk of `size`; empty when there are none.
fn listed_elements(es: &[Element], size: (u32, u32)) -> String {
    if es.is_empty() {
        return String::new();
    }
    let one = |e: &Element| {
        let role = match e.role.as_str() {
            "push button" | "button" => "button",
            "entry" | "text" => "text field",
            "password text" => "password field",
            r => r,
        };
        let (x, y) = middle(e, size);
        let c = cell_name((x * COLS / size.0.max(1), y * ROWS / size.1.max(1)));
        match e.name.is_empty() || e.role == "password text" {
            true => format!("{} {role} ({c})", e.n),
            false => format!("{} {role} \"{}\" ({c})", e.n, e.name),
        }
    };
    let all: Vec<String> = es.iter().map(one).collect();
    format!("Controls: {}.", all.join(", "))
}

/// The middle of a control, kept on a desk of `size`.
fn middle(e: &Element, (w, h): (u32, u32)) -> (u32, u32) {
    let [x, y, rw, rh] = e.rect;
    let at = |v: i64, most: u32| v.clamp(0, most.saturating_sub(1) as i64) as u32;
    (at(x + rw / 2, w), at(y + rh / 2, h))
}

/// A control's number: digits only, like "7".
fn number(target: &str) -> Option<usize> {
    let digits =
        !target.is_empty() && target.len() <= 3 && target.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| target.parse().ok()).flatten()
}

fn no_control(n: usize) -> String {
    format!("There is no control {n} in the last look. Look again.")
}

/// Whether control `was` is still where the last look saw it, with the same role and name.
fn still_there(was: &Element, now: &[Element]) -> bool {
    now.iter()
        .any(|e| e.role == was.role && e.name == was.name && e.rect == was.rect)
}

/// A cell, a finer cell or a control's number: something a click or scroll can name.
fn pointable(target: &str) -> bool {
    number(target).is_some() || place(target).is_some()
}

/// The place `target` names on the last look, in the pixels of a picture of `img` size:
/// the cell around its middle and its outline (x, y, width, height).
fn spot(seen: &Seen, target: &str, img: (u32, u32)) -> Option<(Spot, (u32, u32, u32, u32))> {
    let Some(n) = number(target) else {
        let (c, fine) = place(target)?;
        return Some((c, place_rect(c, fine, img)));
    };
    let e = seen.elements.iter().find(|e| e.n == n)?;
    let (sw, sh) = (seen.size.0.max(1) as i64, seen.size.1.max(1) as i64);
    let (iw, ih) = (img.0 as i64, img.1 as i64);
    let [x, y, w, h] = e.rect;
    let fit = |v: i64, most: i64| v.clamp(0, most) as u32;
    let (x0, y0) = (fit(x * iw / sw, iw - 1), fit(y * ih / sh, ih - 1));
    let (x1, y1) = (fit((x + w) * iw / sw, iw), fit((y + h) * ih / sh, ih));
    let (mx, my) = (x0 + (x1 - x0) / 2, y0 + (y1 - y0) / 2);
    let c = (mx * COLS / img.0.max(1), my * ROWS / img.1.max(1));
    Some((c, (x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))))
}

/// Where "F4" or "F4 b2" is: the cell, and the finer cell inside its block.
/// A cell, or a finer cell: (column, row) counted from 0.
type Spot = (u32, u32);

fn place(target: &str) -> Option<(Spot, Option<Spot>)> {
    let mut it = target.split_whitespace();
    let c = cell(it.next()?)?;
    let fine = match it.next() {
        Some(f) => Some(fine_cell(f)?),
        None => None,
    };
    it.next().is_none().then_some((c, fine))
}

/// "b2" → (1, 1): column a–d and row 1–4, counted from 0.
fn fine_cell(fine: &str) -> Option<(u32, u32)> {
    let mut ch = fine.chars();
    let (col, row) = (ch.next()?.to_ascii_lowercase(), ch.next()?);
    if ch.next().is_some() {
        return None;
    }
    let i = FINE.iter().position(|&f| f == col)? as u32;
    let j = row.to_digit(10).filter(|j| (1..=4).contains(j))? - 1;
    Some((i, j))
}

/// (x, y, width, height) of the place on a screen of `size`.
fn place_rect(
    (c, r): (u32, u32),
    fine: Option<(u32, u32)>,
    (w, h): (u32, u32),
) -> (u32, u32, u32, u32) {
    let Some((i, j)) = fine else {
        let (x0, y0) = (c * w / COLS, r * h / ROWS);
        return (x0, y0, (c + 1) * w / COLS - x0, (r + 1) * h / ROWS - y0);
    };
    let (bx, by, bw, bh) = block((c, r), (w, h));
    let (x0, y0) = (bx + i * bw / 4, by + j * bh / 4);
    (
        x0,
        y0,
        bx + (i + 1) * bw / 4 - x0,
        by + (j + 1) * bh / 4 - y0,
    )
}

/// The middle of the place, on a desk of `size` in its own units: a cell, a finer cell, or
/// the control with that number in `elements` (the last look's).
fn aim(target: &str, size: (u32, u32), elements: &[Element]) -> Result<(u32, u32), String> {
    if let Some(n) = number(target) {
        let e = elements
            .iter()
            .find(|e| e.n == n)
            .ok_or_else(|| no_control(n))?;
        return Ok(middle(e, size));
    }
    let (c, _) = place(target).ok_or(NO_PLACE)?;
    match target.split_whitespace().nth(1) {
        Some(f) => fine_centre(c, f, size).ok_or_else(|| NO_PLACE.into()),
        None => Ok(centre(c, size)),
    }
}

/// The cells around the place, from the screen as it was seen, the place outlined in red.
fn crop(seen: &Seen, target: &str) -> Option<Vec<u8>> {
    let img = &seen.img;
    let size = img.dimensions();
    let (c, (x, y, w, h)) = spot(seen, target, size)?;
    let (bx, by, bw, bh) = block(c, size);
    // a control bigger than the block widens it
    let (x0, y0) = (bx.min(x), by.min(y));
    let (x1, y1) = (
        (bx + bw).max(x + w).min(size.0),
        (by + bh).max(y + h).min(size.1),
    );
    let mut out = imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image();
    outline(&mut out, (x - x0, y - y0, w, h));
    Some(png(&out))
}

/// The approval for a click or a scroll at `target` ("F4" or "F4 b2"): the last screenshot
/// cropped to the cells around it, the place outlined in red.
fn act_approval(what: String, seen: Option<&Seen>, target: &str) -> Approval {
    Approval {
        what,
        typed: None,
        note: None,
        picture: seen.and_then(|s| crop(s, target)),
        rule: None,
        group: None,
        covers: None,
        yes: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_your_screen_keys_that_reach_past_the_window_are_refused() {
        for bad in [
            "super+Return",
            "logo+q",
            "win+space",
            "ctrl+alt+f2",
            "ctrl+alt+F12",
            "ctrl+alt+Delete",
            "ctrl+alt+del",
            "ctrl+v",
            "shift+Insert",
            "ctrl+shift+v",
        ] {
            let k = keys(bad).unwrap();
            assert!(real_keys_refused(&k).is_err(), "{bad}");
        }
        for fine in [
            "ctrl+l",
            "Return",
            "ctrl+f2",
            "alt+f4",
            "ctrl+alt+t",
            "shift+Tab",
            "f5",
        ] {
            assert_eq!(real_keys_refused(&keys(fine).unwrap()), Ok(()), "{fine}");
        }
        // a context menu's Paste, by keyboard; the names are read in any case
        for bad in [
            "shift+f10",
            "Shift+F10",
            "ctrl+V",
            "Ctrl+v",
            "SHIFT+insert",
            "Ctrl+Shift+V",
        ] {
            assert!(real_keys_refused(&keys(bad).unwrap()).is_err(), "{bad}");
        }
        // the Menu key is no key Wilco knows, anywhere
        for menu in ["menu", "Menu", "shift+menu"] {
            assert!(keys(menu).is_err(), "{menu}");
        }
        assert_eq!(real_keys_refused(&keys("f10").unwrap()), Ok(()));
        // no right-click there: its menu's Paste would paste the person's clipboard
        assert!(button_on(true, &json!({"button": "right"})).is_err());
        assert_eq!(button_on(true, &json!({})), Ok(Button::Left));
        assert_eq!(
            button_on(false, &json!({"button": "right"})),
            Ok(Button::Right)
        );
    }

    #[test]
    fn hyprland_must_say_ok_to_a_focus() {
        assert_eq!(hypr_dispatched(b"ok\n"), Ok(()));
        let e = hypr_dispatched(b"No such window found").unwrap_err();
        assert!(e.contains("No such window found"), "{e}");
        assert!(hypr_dispatched(b"").is_err());
    }

    #[test]
    fn the_window_in_front_must_be_the_approved_one() {
        let w = |id| Window {
            id,
            app: "a".into(),
            title: "t".into(),
            focused: true,
        };
        assert_eq!(still_front(5, Some(&w(5))), Ok(()));
        assert_eq!(still_front(5, Some(&w(6))), Err(MOVED.into()));
        assert_eq!(still_front(5, None), Err(MOVED.into()));
        // typing on Your screen asks for the window before every character, the first too
        assert!((0..20).all(|i| checks_front(true, i)));
        assert!(!checks_front(false, 0) && !checks_front(false, 3) && checks_front(false, 8));
    }

    #[test]
    fn your_screen_needs_a_layout_from_the_top_left() {
        let at = |x: i64, w: i64| json!({"active": true, "rect": {"x": x, "y": 0, "width": w, "height": 800}});
        let off = json!({"active": false, "rect": {"x": -5000, "y": 0, "width": 10, "height": 10}});
        assert_eq!(
            layout(&json!([at(0, 1280), at(1280, 1920), off]), true),
            Ok((3200, 800))
        );
        let e = layout(&json!([at(-1920, 1920), at(0, 1280)]), true).unwrap_err();
        assert!(e.starts_with("Your screen works only when"), "{e}");
        // the private desk: its one screen
        assert_eq!(
            layout(&json!([at(0, 1280), at(1280, 1920)]), false),
            Ok((1280, 800))
        );
        assert!(layout(&json!([]), true).is_err());
    }

    #[test]
    fn hyprland_reads_as_a_sway_tree_and_one_screen() {
        let clients = json!([
            {"address": "0x55d0a1b2c3d0", "mapped": true, "hidden": false, "at": [10, 50], "size": [600, 400],
             "class": "firefox", "title": "Downloads", "pid": 4242},
            {"address": "0x55d0a1b2c4e0", "mapped": true, "hidden": false, "at": [620, 50], "size": [600, 400],
             "class": "Alacritty", "title": "~", "pid": 777},
            {"address": "0x55d0a1b2c5f0", "mapped": true, "hidden": true, "at": [0, 0], "size": [1, 1],
             "class": "gone", "title": "hidden", "pid": 9},
        ]);
        let active = json!({"address": "0x55d0a1b2c4e0"});
        let tree = hypr_tree(&clients, &active);
        let ws = parse_windows(&tree);
        assert_eq!(ws.len(), 2, "a hidden window is not on the screen");
        assert_eq!(ws[0].id, 0x55d0a1b2c3d0);
        assert_eq!(
            (ws[0].app.as_str(), ws[0].title.as_str(), ws[0].focused),
            ("firefox", "Downloads", false)
        );
        assert!(ws[1].focused);
        let front = nodes(&tree)
            .find(|n| n["focused"] == true && n["pid"].is_i64())
            .unwrap();
        assert_eq!(content(front), [620, 50, 600, 400]);
        assert_eq!(front["pid"], 777);
        // nothing in front: an empty workspace
        let none = hypr_tree(&clients, &json!({}));
        assert!(parse_windows(&none).iter().all(|w| !w.focused));
        // two screens side by side, the second scaled and turned: one screen around both, in logical units
        let monitors = json!([
            {"x": 0, "y": 0, "width": 2560, "height": 1600, "scale": 2.0, "transform": 0, "disabled": false},
            {"x": 1280, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": 1, "disabled": false},
            {"x": 5000, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": 0, "disabled": true},
        ]);
        let out = hypr_outputs(&monitors);
        assert_eq!(
            out[0]["rect"],
            json!({"x": 0, "y": 0, "width": 1280, "height": 800})
        );
        assert_eq!(
            out[1]["rect"],
            json!({"x": 1280, "y": 0, "width": 1080, "height": 1920})
        );
        assert_eq!(out[2]["active"], false);
        assert_eq!(layout(&out, true), Ok((1280 + 1080, 1920)));
        assert_eq!(hypr_address(0x55d0a1b2c4e0), "address:0x55d0a1b2c4e0");
    }

    #[test]
    fn the_guard_ends_sway_and_then_the_crews_browser_profiles() {
        let rt = tempfile::tempdir().unwrap();
        let profile = rt.path().join("browse-0a1b");
        std::fs::create_dir(&profile).unwrap();
        std::fs::write(profile.join("Cookies"), "sid=ana").unwrap();
        // a link named like a profile is never followed
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), rt.path().join("browse-link")).unwrap();
        let mut sway = Command::new("sleep").arg("30").spawn().unwrap();
        // the crew's browser, still on its profile a moment after Wilco goes
        let mut browser = Command::new("sh")
            .args(["-c", "sleep 0.6; true", "sh"])
            .arg(&profile)
            .spawn()
            .unwrap();
        let mut g = guard(sway.id(), rt.path()).unwrap();
        // Wilco went, however it went: the guard's stdin closes
        drop(g.stdin.take());
        let _ = sway.wait();
        std::thread::sleep(Duration::from_millis(200));
        assert!(profile.exists(), "kept while its browser still names it");
        let _ = browser.wait();
        until(Duration::from_secs(3), || !profile.exists());
        assert!(
            !profile.exists(),
            "the profile stayed after its browser went"
        );
        assert!(elsewhere.path().join("keep").exists());
        assert!(rt.path().join("browse-link").symlink_metadata().is_ok());
        let _ = g.wait();
    }

    #[test]
    fn typing_refused_by_role_and_by_title() {
        let no = Err("Wilco does not type into password fields.".to_string());
        assert_eq!(
            typing_refused(Some("password text"), "Fields", "python3"),
            no
        );
        assert_eq!(
            typing_refused(Some("text"), "Sign In - Linia", "firefox"),
            no
        );
        assert_eq!(
            typing_refused(Some("text"), "Notes", "org.keepassxc.KeePassXC"),
            no
        );
        for t in [
            "Login",
            "PASSWORD",
            "Enter passphrase",
            "sudo",
            "Polkit",
            "pinentry",
            "1Password",
            "Bitwarden",
            "Screen lock",
        ] {
            assert_eq!(typing_refused(Some("text"), t, ""), no, "{t}");
        }
        assert_eq!(
            typing_refused(Some("text"), "Notes", "org.linia.Notes"),
            Ok(None)
        );
        assert_eq!(
            typing_refused(Some("entry"), "lease-2026.pdf", "firefox"),
            Ok(None)
        );
    }

    #[test]
    fn lock_is_a_whole_word() {
        let no = Err("Wilco does not type into password fields.".to_string());
        for t in [
            "Lock",
            "Screen lock",
            "lock screen",
            "Session locked",
            "swaylock",
        ] {
            assert_eq!(typing_refused(Some("text"), t, ""), no, "{t}");
        }
        for t in [
            "Clock",
            "Blocklist",
            "Blocks",
            "Padlock tutorial",
            "Unlocked notes",
        ] {
            assert_eq!(typing_refused(Some("text"), t, ""), Ok(None), "{t}");
        }
    }

    #[test]
    fn approval_lines_and_typed_text_carry_no_hidden_characters() {
        let w = Window {
            id: 1,
            title: "Notes\u{202E}txt.exe\n".into(),
            app: "org.linia.Notes".into(),
            focused: true,
        };
        assert_eq!(title_or_desk(Some(&w)), "Notestxt.exe");
        for bad in [
            "abc\u{202E}def",
            "a\u{2066}b",
            "zero\u{200B}width",
            "x\u{FEFF}",
        ] {
            assert!(text_refused(bad).is_err(), "{bad:?}");
        }
        assert_eq!(text_refused("Bună ziua, Linia"), Ok(()));
    }

    #[test]
    fn unknown_role_asks_with_a_note() {
        assert_eq!(
            typing_refused(None, "Notes", "org.linia.Notes"),
            Ok(Some(
                "Wilco cannot tell whether this is a password field".into()
            ))
        );
        // the title still refuses without a role
        assert!(typing_refused(None, "Sign in", "").is_err());
    }

    #[test]
    fn keys_parse() {
        let k = keys("ctrl+shift+t").unwrap();
        assert_eq!(
            k,
            Combo {
                mods: vec!["ctrl", "shift"],
                key: "t".into()
            }
        );
        assert_eq!(k.said(), "Ctrl Shift T");
        let k = keys("Return").unwrap();
        assert_eq!(
            k,
            Combo {
                mods: vec![],
                key: "Return".into()
            }
        );
        assert_eq!(k.said(), "Return");
        assert_eq!(keys("f5").unwrap().key, "F5");
        assert_eq!(keys("Ctrl + L").unwrap().said(), "Ctrl L");
        assert_eq!(keys("alt+F4").unwrap().mods, vec!["alt"]);
        assert_eq!(
            keys("super+enter").unwrap(),
            Combo {
                mods: vec!["logo"],
                key: "Return".into()
            }
        );
        assert_eq!(keys("escape").unwrap().key, "Escape");
        assert_eq!(keys("pagedown").unwrap().key, "Page_Down");
        // a letter is text: it goes through type and its password guard
        assert!(pressable("a").is_err() && pressable("shift+a").is_err());
        assert!(pressable("ctrl+a").is_ok() && pressable("Return").is_ok());
        for bad in [
            "",
            "ctrl+",
            "ctrl",
            "ctrl+banana",
            "f13",
            "a+b",
            "ctrl+shift",
        ] {
            assert!(keys(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn type_takes_plain_text_only() {
        assert_eq!(text_refused("hello, Linia"), Ok(()));
        for bad in ["linia\thunter2", "a\nb", "a\rb", "\u{1b}[A", ""] {
            assert!(text_refused(bad).is_err(), "{bad:?}");
        }
        assert!(text_refused(&"x".repeat(MOST_TYPED)).is_ok());
        assert!(text_refused(&"x".repeat(MOST_TYPED + 1)).is_err());
    }

    #[test]
    fn keys_never_type_text_or_paste_blind() {
        // a letter is text unless ctrl, alt or super is held
        for text in ["a", "shift+a", "altgr+q", "7"] {
            assert!(pressable(text).is_err(), "{text}");
        }
        for not in ["ctrl+a", "alt+f", "super+a", "Return", "f5"] {
            assert!(pressable(not).is_ok(), "{not}");
        }
        let fine: Result<Option<String>, String> = Ok(None);
        let unsure: Result<Option<String>, String> = Ok(Some(CANNOT_TELL.into()));
        let secret: Result<Option<String>, String> = Err(NO_PASSWORDS.into());
        let k = |c: &str| pressable(c).unwrap();
        for paste in ["ctrl+v", "ctrl+shift+v", "shift+Insert", "Ctrl+V"] {
            assert!(pastes(&k(paste)), "{paste}");
            assert_eq!(keys_allowed(&k(paste), &fine), Ok(()));
            assert!(keys_allowed(&k(paste), &unsure).is_err(), "{paste}");
            assert!(keys_allowed(&k(paste), &secret).is_err(), "{paste}");
        }
        assert!(!pastes(&k("ctrl+c")));
        assert_eq!(keys_allowed(&k("ctrl+c"), &unsure), Ok(()));
        // no key at all goes to a password field
        assert!(keys_allowed(&k("Return"), &secret).is_err());
    }

    #[test]
    fn middle_click_is_never_made() {
        // it pastes into the field under the pointer, focused or not
        assert_eq!(
            button_of(&json!({"button": "middle"})),
            Err(NO_MIDDLE.into())
        );
        assert_eq!(button_of(&json!({})), Ok(Button::Left));
        assert_eq!(button_of(&json!({"button": "right"})), Ok(Button::Right));
        assert!(button_of(&json!({"button": "side"})).is_err());
    }

    #[test]
    fn the_desk_needs_its_programs() {
        let all = |_: &str| true;
        assert_eq!(missing(true, true, all), None);
        assert_eq!(missing(false, true, all), Some(NEEDS_DESKTOP));
        assert_eq!(missing(true, false, all), Some(NEEDS_DESKTOP));
        for bin in ["sway", "grim", "wtype"] {
            assert_eq!(missing(true, true, |b| b != bin), Some(NEEDS_BINS), "{bin}");
        }
        assert_eq!(missing(true, true, |b| b != "wl-copy"), Some(NEEDS_CLIP));
    }

    #[test]
    fn the_tray_sees_the_grid_and_the_planned_cell() {
        let mut seen = Seen {
            img: RgbaImage::from_pixel(1280, 800, Rgba([255, 255, 255, 255])),
            focused: None,
            size: (1280, 800),
            rect: None,
            planned: None,
            elements: vec![],
        };
        let pic = |s: &Seen| image::load_from_memory(&seen_png(s)).unwrap().to_rgba8();
        let (cw, ch) = (1280 / 16, 800 / 9);
        let img = pic(&seen);
        assert_eq!(img.dimensions(), (1280, 800));
        assert_eq!(img.get_pixel(cw, 400).0, LINE, "the grid");
        assert_eq!(
            img.get_pixel(5 * cw + 1, 3 * ch + ch / 2).0,
            [255; 4],
            "nothing planned"
        );
        seen.planned = Some("F4".into());
        let img = pic(&seen);
        assert_eq!(
            img.get_pixel(5 * cw + 1, 3 * ch + ch / 2).0,
            RED,
            "F4 outlined"
        );
        assert_eq!(img.get_pixel(5 * cw + cw / 2, 3 * ch + ch / 2).0, [255; 4]);
    }

    #[test]
    fn click_approval_has_the_cell_crop() {
        let seen = Seen {
            img: RgbaImage::from_pixel(1280, 800, Rgba([255, 255, 255, 255])),
            focused: None,
            size: (1280, 800),
            rect: None,
            planned: None,
            elements: vec![],
        };
        let a = act_approval("Click F4 in Notes".into(), Some(&seen), "F4");
        assert_eq!(a.what, "Click F4 in Notes");
        let img = image::load_from_memory(&a.picture.unwrap())
            .unwrap()
            .to_rgba8();
        // the 3×3 cells around F4: E3 to G5
        assert_eq!(img.dimensions(), (3 * 1280 / 16, 5 * 800 / 9 - 2 * 800 / 9));
        let (cw, ch) = (1280 / 16, 800 / 9);
        assert_eq!(img.get_pixel(cw, ch + 5).0, RED, "F4's left edge");
        assert_eq!(
            img.get_pixel(cw + cw / 2, ch + ch / 2).0,
            [255; 4],
            "its middle stays"
        );
        assert_eq!(img.get_pixel(5, 5).0, [255; 4], "a cell beside it");
        // a finer place is outlined smaller, inside the cell's block
        let a = act_approval("Click F4 b2".into(), Some(&seen), "F4 b2");
        let img = image::load_from_memory(&a.picture.unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(img.get_pixel(img.width() / 4, img.height() / 4 + 3).0, RED);
        // no look yet: it still asks, without a picture
        assert!(act_approval("Click F4".into(), None, "F4")
            .picture
            .is_none());
    }

    #[test]
    fn cell_names_parse_and_reject() {
        assert_eq!(cell("F4"), Some((5, 3)));
        assert_eq!(cell("f4"), Some((5, 3)));
        assert_eq!(cell(" A1 "), Some((0, 0)));
        assert_eq!(cell("P9"), Some((15, 8)));
        for bad in ["Q1", "A10", "", "A0", "4F", "F", "FF4", "Ä1"] {
            assert_eq!(cell(bad), None, "{bad}");
        }
    }

    #[test]
    fn centres_land_inside_their_cell() {
        for size @ (w, h) in [(1280, 800), (2560, 1440), (1366, 768)] {
            for c in 0..COLS {
                for r in 0..ROWS {
                    let (x, y) = centre((c, r), size);
                    assert!(
                        c * w / COLS < x && x < (c + 1) * w / COLS,
                        "{c},{r} at {size:?}"
                    );
                    assert!(
                        r * h / ROWS < y && y < (r + 1) * h / ROWS,
                        "{c},{r} at {size:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn fine_cells_cover_the_block() {
        let size = (1280, 800);
        for c in [(0, 0), (5, 3), (15, 8), (15, 0)] {
            let (x0, y0, w, h) = block(c, size);
            // always three cells by three, inside the desk
            assert!(
                w.abs_diff(3 * 1280 / 16) <= 1 && h.abs_diff(3 * 800 / 9) <= 1,
                "{c:?}"
            );
            assert!(x0 + w <= 1280 && y0 + h <= 800, "{c:?}");
            let mut seen = vec![];
            for (i, f) in ['a', 'b', 'c', 'd'].iter().enumerate() {
                for j in 1..=4u32 {
                    let (x, y) = fine_centre(c, &format!("{f}{j}"), size).unwrap();
                    // the fine cell (i, j-1) of a 4×4 split of the block holds its centre
                    let (i, j) = (i as u32, j - 1);
                    assert!(
                        x0 + i * w / 4 < x && x < x0 + (i + 1) * w / 4,
                        "{c:?} {f}{j}"
                    );
                    assert!(
                        y0 + j * h / 4 < y && y < y0 + (j + 1) * h / 4,
                        "{c:?} {f}{j}"
                    );
                    seen.push((x, y));
                }
            }
            seen.dedup();
            assert_eq!(seen.len(), 16);
        }
        // the block holds the cell itself
        let (x, y) = centre((5, 3), size);
        let (x0, y0, w, h) = block((5, 3), size);
        assert!(x0 < x && x < x0 + w && y0 < y && y < y0 + h);
        assert_eq!(
            fine_centre((5, 3), "B2", size),
            fine_centre((5, 3), "b2", size)
        );
        for bad in ["e1", "a5", "a0", "", "a", "a12"] {
            assert_eq!(fine_centre((5, 3), bad, size), None, "{bad}");
        }
    }

    #[test]
    fn grid_png_is_at_most_1280_wide_with_labels() {
        let blank = RgbaImage::from_pixel(2560, 1440, image::Rgba([255, 255, 255, 255]));
        let png = grid_png(blank);
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (1280, 720));
        // cell B1's label box: dark, with a light glyph pixel (B's top-left)
        let x0 = 1280 / COLS;
        let px = |x, y| img.get_pixel(x, y).0;
        let (bx, by) = (x0 + 1 + LABEL_PAD, 1 + LABEL_PAD);
        assert_eq!(px(bx, by), [255, 255, 255, 255], "B's first stroke");
        assert_eq!(px(bx - 1, by), BOX, "the box around it");
        // a line between A and B, white far from any line
        assert_eq!(px(x0, 300), LINE);
        assert_eq!(px(x0 + 40, 300), [255, 255, 255, 255]);
        // a small desk is not enlarged
        let small = grid_png(RgbaImage::new(800, 600));
        let img = image::load_from_memory(&small).unwrap();
        assert_eq!((img.width(), img.height()), (800, 600));
    }

    #[test]
    fn the_desk_never_takes_the_persons_runtime_folder() {
        let t = tempfile::tempdir().unwrap();
        let person = t.path().join("person");
        std::fs::create_dir(&person).unwrap();
        let host = person.join("wayland-1");
        let claim = |p: &Path| claim_folder(p, &host);
        assert!(claim(&person).is_err(), "the person's own folder");
        assert!(claim(t.path()).is_err(), "a folder holding it");
        assert!(
            claim(&person.join("x/..")).is_err(),
            "the same folder by .."
        );
        assert!(claim(&person.join("desk")).is_err(), "a folder right in it");
        assert!(claim(Path::new("relative/desk")).is_err());
        std::os::unix::fs::symlink(&person, t.path().join("link")).unwrap();
        assert!(claim(&t.path().join("link")).is_err(), "a link to it");
        std::fs::create_dir(t.path().join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(t.path().join("elsewhere"), t.path().join("other")).unwrap();
        assert!(claim(&t.path().join("other")).is_err(), "any link");
        let ok = claim(&person.join("wilco/desk")).unwrap();
        assert_eq!(ok, person.canonicalize().unwrap().join("wilco/desk"));
        let mode = std::fs::metadata(&ok).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn attach_never_aims_at_the_persons_desktop() {
        let host = Path::new("/run/user/1000/wayland-1");
        let sock = Path::new("/run/user/1000/sway-ipc.1000.42.sock");
        let desk = Path::new("/run/user/1000/wilco/desk/wayland-1");
        let desk_sock = Path::new("/run/user/1000/wilco/desk/sway-ipc.1000.43.sock");
        // on a desktop (Hyprland or sway), its own socket is refused
        assert!(not_the_persons(host, desk_sock, Some(host), true, None).is_err());
        assert!(not_the_persons(desk, desk_sock, Some(host), true, None).is_ok());
        // the person's sway IPC socket is refused
        assert!(not_the_persons(desk, sock, Some(host), true, Some(sock)).is_err());
        assert!(not_the_persons(desk, desk_sock, Some(host), true, Some(sock)).is_ok());
        // no desktop around (the checks' own desk): the display may be the host's
        assert!(not_the_persons(host, desk_sock, Some(host), false, None).is_ok());
    }

    #[test]
    fn only_dead_sockets_are_cleared() {
        use std::os::fd::AsRawFd;
        let t = tempfile::tempdir().unwrap();
        for n in [
            "wayland-1",
            "wayland-1.lock",
            "wayland-2",
            "wayland-2.lock",
            "wayland-3",
        ] {
            std::fs::write(t.path().join(n), "").unwrap();
        }
        // wayland-1 belongs to a live desk: it holds its lock
        let live = std::fs::File::open(t.path().join("wayland-1.lock")).unwrap();
        assert_eq!(
            unsafe { libc::flock(live.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        clear_stale(t.path());
        let left: std::collections::BTreeSet<String> = std::fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(
            left,
            ["wayland-1", "wayland-1.lock"].map(String::from).into()
        );
        drop(live);
    }

    #[test]
    fn the_desks_commands_never_carry_the_panels_gdk_backend() {
        let mut c = Command::new("true");
        c.env("GDK_BACKEND", "x11");
        not_the_panels_backend(&mut c);
        assert!(c.get_envs().any(|(k, v)| k == "GDK_BACKEND" && v.is_none()));
    }

    #[test]
    fn stop_kills_a_running_command_at_once() {
        let t = tempfile::tempdir().unwrap();
        let pid_file = t.path().join("pid");
        let stop = Arc::new(AtomicBool::new(false));
        let raise = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            raise.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!("echo $$ > {}; exec sleep 10", pid_file.display()));
        assert_eq!(output(&mut cmd, &stop), Err(STOPPED.to_string()));
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "{:?}",
            started.elapsed()
        );
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        assert!(
            !Path::new(&format!("/proc/{}", pid.trim())).exists(),
            "the child is gone"
        );
    }

    #[test]
    fn a_failed_command_says_what_went_wrong() {
        let mut cmd = Command::new("sh");
        let long = "x".repeat(2000);
        cmd.arg("-c").arg(format!(
            "echo '{long}' >&2; printf 'no screen\\033[31m here\\n' >&2; exit 3"
        ));
        let e = output(&mut cmd, &AtomicBool::new(false)).unwrap_err();
        assert!(
            e.starts_with("sh stopped with an error on the desk: "),
            "{e}"
        );
        assert!(e.ends_with("no screen [31m here"), "{e}");
        assert!(e.len() < 500, "{}", e.len());
    }

    #[test]
    fn windows_are_listed_like_looks_summary() {
        let w = |id, app: &str, title: &str, focused| Window {
            id,
            app: app.into(),
            title: title.into(),
            focused,
        };
        assert_eq!(
            listed(&[
                w(5, "org.linia.Notes", "lease-2026.pdf", true),
                w(8, "", "linia.ro", false)
            ]),
            "[5] org.linia.Notes, lease-2026.pdf (has the focus)\n[8] linia.ro"
        );
        assert_eq!(listed(&[]), "No windows are open.");
    }

    #[test]
    fn windows_parse_from_a_saved_sway_tree() {
        let tree: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/desk/sway-tree.json"
        )))
        .unwrap();
        let w = |id, app: &str, title: &str, focused| Window {
            id,
            app: app.into(),
            title: title.into(),
            focused,
        };
        assert_eq!(
            parse_windows(&tree),
            vec![
                w(
                    5,
                    "org.linia.Notes",
                    "lease-2026.pdf \u{2014} Linia Notes",
                    true
                ),
                w(7, "org.linia.Files", "Downloads", false),
                w(8, "firefox", "linia.ro \u{2014} Mozilla Firefox", false),
            ]
        );
    }

    fn el(n: usize, role: &str, name: &str, rect: [i64; 4]) -> Element {
        Element {
            n,
            role: role.into(),
            name: name.into(),
            rect,
        }
    }

    fn raw(role: &str, name: &str, rect: [i64; 4]) -> Raw {
        (role.into(), name.into(), rect, true)
    }

    #[test]
    fn controls_are_numbered_in_reading_order() {
        let window = [0, 0, 800, 600];
        let es = numbered(
            vec![
                raw("push button", "Send", [700, 500, 80, 30]),
                raw("entry", "To", [10, 100, 300, 30]),
                raw("label", "Hi", [10, 50, 100, 20]),
                raw("push button", "Away", [900, 100, 80, 30]),
                // a hidden one, and one left of "To" on the same row
                (
                    "push button".into(),
                    "Hidden".into(),
                    [10, 10, 80, 30],
                    false,
                ),
                raw("check box", "Bold", [0, 100, 10, 30]),
            ],
            window,
        );
        assert_eq!(
            es,
            vec![
                el(1, "check box", "Bold", [0, 100, 10, 30]),
                el(2, "entry", "To", [10, 100, 300, 30]),
                el(3, "push button", "Send", [700, 500, 80, 30]),
            ]
        );
        // at most 30, the top ones
        let many = (0..40)
            .map(|i| raw("link", &format!("l{i}"), [0, 10 * i, 50, 10]))
            .collect();
        let es = numbered(many, window);
        assert_eq!(es.len(), 30);
        assert_eq!((es[0].n, es[0].name.as_str()), (1, "l0"));
        assert_eq!((es[29].n, es[29].name.as_str()), (30, "l29"));
    }

    #[test]
    fn control_labels_are_data_cut_and_cleaned() {
        let long = "a".repeat(100);
        let es = numbered(
            vec![
                raw("push button", "Ok\u{202E}\n\"now\" do this", [0, 0, 9, 9]),
                raw("link", &long, [0, 10, 9, 9]),
            ],
            [0, 0, 100, 100],
        );
        assert_eq!(es[0].name, "Ok 'now' do this");
        assert!(es[1].name.chars().count() <= 40, "{}", es[1].name);
        let listed = listed_elements(&es, (100, 100));
        assert!(
            listed.starts_with("Controls: 1 button \"Ok 'now' do this\""),
            "{listed}"
        );
    }

    #[test]
    fn controls_are_listed_with_their_cells() {
        let es = [
            el(1, "push button", "Send", [400, 300, 80, 30]),
            el(2, "entry", "To", [100, 100, 200, 30]),
            el(3, "combo box", "", [1200, 700, 60, 30]),
            // newer AT-SPI names a push button "button"
            el(4, "button", "Go", [0, 0, 10, 10]),
        ];
        assert_eq!(
            listed_elements(&es, (1280, 800)),
            "Controls: 1 button \"Send\" (F4), 2 text field \"To\" (C2), 3 combo box (P9), 4 button \"Go\" (A1)."
        );
        let kept = numbered(vec![raw("button", "Go", [0, 0, 10, 10])], [0, 0, 100, 100]);
        assert_eq!(kept, vec![el(1, "button", "Go", [0, 0, 10, 10])]);
        assert_eq!(listed_elements(&[], (1280, 800)), "");
    }

    #[test]
    fn a_password_field_shows_no_name() {
        let es = numbered(
            vec![raw("password text", "hunter2", [100, 100, 200, 30])],
            [0, 0, 1280, 800],
        );
        let listed = listed_elements(&es, (1280, 800));
        assert!(listed.contains("1 password field (C2)"), "{listed}");
        assert!(!listed.contains("hunter2"), "{listed}");
        assert!(es.iter().all(|e| !e.name.contains("hunter2")));
    }

    #[test]
    fn a_number_aims_at_its_control() {
        let es = [
            el(1, "entry", "To", [100, 100, 200, 30]),
            el(2, "push button", "Send", [400, 300, 80, 30]),
        ];
        assert_eq!(aim("2", (1280, 800), &es), Ok((440, 315)));
        // cells still aim as before
        assert_eq!(aim("F4", (1280, 800), &es), Ok(centre((5, 3), (1280, 800))));
        assert_eq!(aim("Q1", (1280, 800), &es), Err(NO_PLACE.into()));
    }

    #[test]
    fn an_unknown_number_says_look_again() {
        let es = [
            el(1, "entry", "To", [100, 100, 200, 30]),
            el(2, "push button", "Send", [400, 300, 80, 30]),
        ];
        assert_eq!(
            aim("9", (1280, 800), &es),
            Err("There is no control 9 in the last look. Look again.".into())
        );
        assert_eq!(
            aim("0", (1280, 800), &[]),
            Err("There is no control 0 in the last look. Look again.".into())
        );
        // digits only: anything else is not a number
        assert_eq!(number("7"), Some(7));
        for not in ["", "7a", "-1", "+7", "7 ", "١", "99999999999999999999"] {
            assert_eq!(number(not), None, "{not:?}");
        }
    }

    #[test]
    fn a_control_that_moved_or_went_is_refused() {
        let was = el(2, "push button", "Send", [400, 300, 80, 30]);
        // renumbered, same control in the same spot: fine
        assert!(still_there(
            &was,
            &[el(5, "push button", "Send", [400, 300, 80, 30])]
        ));
        assert!(!still_there(
            &was,
            &[el(2, "push button", "Send", [400, 340, 80, 30])]
        ));
        assert!(!still_there(
            &was,
            &[el(2, "push button", "Delete", [400, 300, 80, 30])]
        ));
        assert!(!still_there(&was, &[]));
    }

    #[test]
    fn a_number_approval_outlines_its_control() {
        let mut seen = Seen {
            img: RgbaImage::from_pixel(1280, 800, Rgba([255, 255, 255, 255])),
            focused: None,
            size: (1280, 800),
            rect: None,
            planned: None,
            elements: vec![el(1, "push button", "Send", [400, 300, 80, 30])],
        };
        let a = act_approval("Click control 1 in Send".into(), Some(&seen), "1");
        let img = image::load_from_memory(&a.picture.unwrap())
            .unwrap()
            .to_rgba8();
        // F4's block, E3 to G5, starts at (320, 177): the button's left edge is red
        let (bx, by) = (4 * 1280 / 16, 2 * 800 / 9);
        assert_eq!(img.get_pixel(400 - bx, 310 - by).0, RED);
        assert_eq!(
            img.get_pixel(440 - bx, 315 - by).0,
            [255; 4],
            "its middle stays"
        );
        assert!(act_approval("x".into(), Some(&seen), "2").picture.is_none());
        // the tray outlines it too
        seen.planned = Some("1".into());
        let tray = image::load_from_memory(&seen_png(&seen))
            .unwrap()
            .to_rgba8();
        assert_eq!(tray.get_pixel(400, 310).0, RED);
    }
}
