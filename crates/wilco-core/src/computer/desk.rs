//! Use this computer on Linux: the private desk, and the person's own screen under sway or
//! Hyprland. Everything here reaches only the desk's own compositor: a nested sway with its
//! own runtime folder, named by an absolute socket path.
use super::*;
use crate::driver::{Aside, FieldNow};
use crate::platform::process::HeldStart;
use crate::pointer::connect;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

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
            .env_remove("DISPLAY")
            .stdin(Stdio::null())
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
            .spawn_held()
            .map_err(|e| format!("Could not open {}: {e}", clean_name(bin)))?;
        // reaped when it ends; it goes with the desk's display
        std::thread::spawn(move || child.wait());
        Ok(())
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

impl Driver for Desk {
    fn real(&self) -> bool {
        self.real
    }
    fn size(&self, stop: &AtomicBool) -> Result<(u32, u32), String> {
        self.screen(stop)
    }
    fn shot(
        &self,
        area: Option<(u32, u32, u32, u32)>,
        stop: &AtomicBool,
    ) -> Result<RgbaImage, String> {
        shot(
            self,
            area.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}")),
            stop,
        )
    }
    fn windows(&self, stop: &AtomicBool) -> Result<Vec<Window>, String> {
        windows(self, stop)
    }
    fn focus(&self, id: i64, stop: &AtomicBool) -> Result<Window, String> {
        focus(self, id, stop)
    }
    fn focused_role(&self) -> Option<String> {
        focused_role(self)
    }
    fn click(
        &self,
        (x, y): (u32, u32),
        size: (u32, u32),
        button: Button,
        _: &AtomicBool,
    ) -> Result<(), String> {
        connect(&self.display)?.click(x, y, size, button)
    }
    fn scroll(
        &self,
        (x, y): (u32, u32),
        size: (u32, u32),
        down: bool,
        _: &AtomicBool,
    ) -> Result<(), String> {
        connect(&self.display)?.scroll(x, y, size, down)
    }
    /// Types `text` with the desk's own keyboard, one character at a time; `go(i)` is asked
    /// before character `i`, and once more after the last, and stops the typing with its error.
    fn type_text(
        &self,
        text: &str,
        go: &mut dyn FnMut(usize) -> Result<(), String>,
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
    fn keys(&self, k: &Combo, stop: &AtomicBool) -> Result<(), String> {
        let mut cmd = self.command("wtype");
        cmd.args(k.args());
        output(&mut cmd, stop)?;
        Ok(())
    }
    /// Wilco's panel steps aside until the returned guard goes (on Your screen only); an
    /// error when it is not known to be gone: keys or clicks could reach the panel then.
    fn aside(&self) -> Result<Aside<'_>, String> {
        let Some(f) = &self.aside else {
            return Ok(Aside(None));
        };
        let guard = Aside(Some(Box::new(move || {
            let _ = f(false);
        })));
        f(true)?; // the guard brings it back
        Ok(guard)
    }
    fn last(&self) -> &Mutex<Option<Seen>> {
        &self.last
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
    fn controls(&self, pid: i64, window: [i64; 4]) -> Vec<Element> {
        controls(self, pid, window)
    }
    fn field(&self, pid: i64) -> Option<Field> {
        field(self.bus.as_deref()?, pid)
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
}

/// The guard: sway goes, then each crew's browser profile in the desk's folder (`browse-*`, a
/// real folder, never a link) once nothing names it, so a crashed Wilco leaves no login's cookies
/// behind. One something still holds after 5 s is left to the sweep at the next start.
pub(super) const GUARD: &str = r#"read _ || true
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
pub(super) fn guard(sway: u32, runtime: &Path) -> Option<Child> {
    Command::new("sh")
        .args(["-c", GUARD, &sway.to_string()])
        .arg(runtime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn_held()
        .map_err(|e| eprintln!("desk: no guard for sway, it may outlive Wilco: {e}"))
        .ok()
}

/// Waits up to `limit` for `ok`; whether it came.
pub(super) fn until(limit: Duration, mut ok: impl FnMut() -> bool) -> bool {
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

pub(super) fn missing(
    wayland: bool,
    desktop: bool,
    has: impl Fn(&str) -> bool,
) -> Option<&'static str> {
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
pub(super) fn atspi_bin(name: &str) -> Option<PathBuf> {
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
pub(super) fn a11y_owned(bus: &str) -> bool {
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
pub(super) static WALK: Mutex<()> = Mutex::new(());

/// The focused, showing field under the active frame of the app with process `pid`, on the
/// session bus at `bus`; `None` when AT-SPI does not say within a second (or another look
/// still runs).
pub(super) fn field(bus: &str, pid: i64) -> Option<Field> {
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
    Some(Field {
        role,
        ask: Box::new(move || {
            ask.send(()).ok()?;
            said.recv_timeout(Duration::from_millis(500)).ok()
        }),
    })
}

/// How long one AT-SPI call may take: zbus sets no limit of its own, and a walk holds
/// `WALK` while it waits, so one app that never answers would hold every later look.
pub(super) const ATSPI_CALL: Duration = Duration::from_millis(500);

/// The accessibility bus of the session bus at `bus`, every call on it limited to
/// [`ATSPI_CALL`]. shortcut: connecting itself (the handshake) has no limit; both buses
/// are the desk's own, started with it. Upgrade if a walk is ever seen stuck there.
pub(super) async fn a11y_of(bus: &str) -> Option<atspi::zbus::Connection> {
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
pub(super) async fn active_frames(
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
pub(super) fn controls(desk: &Desk, pid: i64, window: [i64; 4]) -> Vec<Element> {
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
pub(super) fn walk(bus: &str, pid: i64, window: [i64; 4], until: Instant) -> Option<Vec<Raw>> {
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

pub(super) fn follow(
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

pub(super) const THEIRS: &str = "The private desk needs a folder of its own.";
pub(super) const NOT_YOURS: &str =
    "Wilco looks and acts only on its private desk, never on your own desktop.";

/// Makes `runtime` (0700) and returns it canonical. Old sockets are cleared from it,
/// so it must not be, hold, or sit right in the person's runtime folder, nor be a link.
pub(super) fn claim_folder(runtime: &Path, host: &Path) -> Result<PathBuf, String> {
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
pub(super) fn not_the_persons(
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
pub(super) fn clear_stale(dir: &Path) {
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
pub(super) fn sockets_in(dir: &Path) -> impl Iterator<Item = PathBuf> {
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

pub(super) struct Kb;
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

pub(super) const KEYMAP: &str = "xkb_keymap {
  xkb_keycodes { include \"evdev+aliases(qwerty)\" };
  xkb_types { include \"complete\" };
  xkb_compat { include \"complete\" };
  xkb_symbols { include \"pc+us+inet(evdev)\" };
};\n\0";

/// A virtual keyboard on the desk at `display`, alive while the connection is.
/// shortcut: nothing reads this connection's events afterwards; the desk sends it
/// almost none (only screens coming and going), upgrade if desks start dropping it.
pub(super) fn keyboard(display: &Path) -> Result<(Connection, ZwpVirtualKeyboardV1), String> {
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
pub(super) fn output(cmd: &mut Command, stop: &AtomicBool) -> Result<Vec<u8>, String> {
    output_in(cmd, None, stop, None)
}

/// [`output`], with `input` on its stdin.
pub(super) fn output_in(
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
        .spawn_held()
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

pub(super) fn shot(
    desk: &Desk,
    geometry: Option<String>,
    stop: &AtomicBool,
) -> Result<RgbaImage, String> {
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

/// The windows on the desk: apps and titles only.
pub fn windows(desk: &Desk, stop: &AtomicBool) -> Result<Vec<Window>, String> {
    Ok(parse_windows(&desk.sway_json("get_tree", stop)?))
}

/// Gives window `id` the focus; it must still be open.
pub(super) fn focus(desk: &Desk, id: i64, stop: &AtomicBool) -> Result<Window, String> {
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

pub(super) const NOT_IN_FRONT: &str =
    "The window you approved did not come to the front, so Wilco did nothing. Look again.";

/// hyprctl's dispatch says "ok", or why not, and ends well either way.
pub(super) fn hypr_dispatched(said: &[u8]) -> Result<(), String> {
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
pub(super) fn layout(outputs: &Value, real: bool) -> Result<(u32, u32), String> {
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
pub(super) fn hypr_tree(clients: &Value, active: &Value) -> Value {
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
pub(super) fn hypr_outputs(monitors: &Value) -> Value {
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
pub(super) fn hypr_address(id: i64) -> String {
    format!("address:0x{id:x}")
}

/// Wilco's panel away (true) or back; an error when it is not known to be away.
pub(super) type StepAside = dyn Fn(bool) -> Result<(), String> + Send + Sync;
