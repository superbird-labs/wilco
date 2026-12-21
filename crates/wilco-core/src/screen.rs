//! Use this computer on the person's own screen: which desktop that is, and Super+Esc to stop a
//! job there. The bind is added at runtime for the job only (`hyprctl keyword`, `swaymsg
//! bindsym`), never written to the person's config files, and a marker file lets the next start
//! remove one that a crash left behind.
use crate::platform::process::HeldStart;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How Wilco reaches the person's desktop: Hyprland by its instance, or sway by its socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ipc {
    Hypr(String),
    Sway(PathBuf),
}

/// The person's own session: its Wayland socket (absolute) and its desktop.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub display: PathBuf,
    pub ipc: Ipc,
}

const NO_SESSION: &str = "Your screen needs a Wayland desktop with Hyprland or sway.";

/// The session Wilco runs in, from its environment (`var` reads one variable).
pub fn session(var: impl Fn(&str) -> Option<String>) -> Result<Session, String> {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    let display = var("WAYLAND_DISPLAY").ok_or(NO_SESSION)?;
    // an absolute WAYLAND_DISPLAY stays as it is
    let display = PathBuf::from(var("XDG_RUNTIME_DIR").unwrap_or_default()).join(display);
    if !display.is_absolute() {
        return Err(NO_SESSION.into());
    }
    let ipc = match (var("HYPRLAND_INSTANCE_SIGNATURE"), var("SWAYSOCK")) {
        // it names a folder under the runtime folder: one plain name
        (Some(sig), _) if !sig.contains('/') && sig != "." && sig != ".." => Ipc::Hypr(sig),
        (None, Some(sock)) if Path::new(&sock).is_absolute() => Ipc::Sway(sock.into()),
        _ => return Err(NO_SESSION.into()),
    };
    Ok(Session { display, ipc })
}

impl Ipc {
    /// hyprctl or swaymsg, aimed at this desktop only.
    pub fn command(&self) -> Command {
        match self {
            Ipc::Hypr(sig) => {
                let mut c = Command::new("hyprctl");
                c.env("HYPRLAND_INSTANCE_SIGNATURE", sig);
                c
            }
            Ipc::Sway(sock) => {
                let mut c = Command::new("swaymsg");
                // "--": the command's own options (bindsym --no-warn) are not swaymsg's
                c.arg("-s").arg(sock).arg("--");
                c
            }
        }
    }

    /// Runs the desktop's own tool with `args` and returns what it printed.
    pub fn run(&self, args: &[String]) -> Result<Vec<u8>, String> {
        let out = self
            .command()
            .args(args)
            .stdin(std::process::Stdio::null())
            .output_held()
            .map_err(|e| e.to_string())?;
        let said = String::from_utf8_lossy(&out.stdout);
        // hyprctl says "ok", or why not, and ends well either way
        let refused = matches!(self, Ipc::Hypr(_))
            && args.first().map(String::as_str) == Some("keyword")
            && said.trim() != "ok";
        if !out.status.success() || refused {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("{} {}", said.trim(), err.trim()).trim().to_string());
        }
        Ok(out.stdout)
    }
}

/// Runs the desktop's tool: [`Ipc::run`], or a stand-in in tests.
pub type Run = Box<dyn Fn(&[String]) -> Result<Vec<u8>, String> + Send + Sync>;

/// The runner for `ipc`.
pub fn runner(ipc: Ipc) -> Run {
    Box::new(move |args| ipc.run(args))
}

/// The longest Wilco waits for its panel to leave the screen.
pub const MOST_FADE: std::time::Duration = std::time::Duration::from_millis(1500);

/// How long the desktop takes to take a closed layer (Wilco's panel) off the screen: on
/// Hyprland the longer of its enabled `layersOut` and `fadeLayersOut` animations (speed in
/// tenths of a second), none with animations off; sway does not animate.
pub fn fade_time(ipc: &Ipc) -> std::time::Duration {
    match ipc {
        Ipc::Sway(_) => std::time::Duration::ZERO,
        Ipc::Hypr(_) => {
            let anims = ipc.run(&args(&["-j", "animations"])).unwrap_or_default();
            let on = ipc
                .run(&args(&["-j", "getoption", "animations:enabled"]))
                .unwrap_or_default();
            fade_out(&anims, &on)
        }
    }
}

/// [`fade_time`] from `hyprctl -j animations` and `hyprctl -j getoption animations:enabled`.
fn fade_out(animations: &[u8], enabled: &[u8]) -> std::time::Duration {
    let on: Value = serde_json::from_slice(enabled).unwrap_or_default();
    if on["int"] == 0 {
        return std::time::Duration::ZERO;
    }
    let all: Value = serde_json::from_slice(animations).unwrap_or_default();
    let tree = all[0].as_array().into_iter().flatten();
    let ds: Vec<f64> = tree
        .filter(|a| matches!(a["name"].as_str(), Some("layersOut" | "fadeLayersOut")))
        .filter(|a| a["enabled"] == true)
        .filter_map(|a| a["speed"].as_f64())
        .collect();
    if ds.is_empty() && all[0].as_array().is_none() {
        return MOST_FADE; // unread: the longest
    }
    let ms = ds.iter().fold(0.0f64, |m, d| m.max(d * 100.0));
    std::time::Duration::from_millis(ms.round() as u64).min(MOST_FADE)
}

/// What the marker file holds: the desktop the bind was added to, and the person's own
/// Super+Esc binds that it replaced, to be put back.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Marker {
    ipc: Ipc,
    restore: Vec<String>,
}

/// Super+Esc, bound for one job; dropping it removes the bind (and puts the person's own back).
pub struct Bound {
    marker: PathBuf,
    ipc: Ipc,
    restore: Vec<String>,
    run: Run,
    /// What the bind runs: "/usr/bin/wilco stop".
    stop: String,
}

impl Bound {
    /// Adds Super+Esc again when the desktop lost it (a `hyprctl reload`, as an Omarchy theme
    /// change does): asked before each look and action. Best effort: what fails is tried again
    /// at the next one. Under sway, which lists no binds, it binds again (which replaces it).
    pub fn ensure(&self) {
        if let Ipc::Hypr(_) = self.ipc {
            let Ok(binds) = (self.run)(&args(&["-j", "binds"])) else {
                return;
            };
            let all: Value = serde_json::from_slice(&binds).unwrap_or_default();
            let ours = all
                .as_array()
                .into_iter()
                .flatten()
                .any(|b| super_esc(b) && b["arg"].as_str() == Some(&self.stop));
            if ours {
                return;
            }
        }
        for s in steps(&self.ipc, &self.stop) {
            if (self.run)(&s).is_err() {
                return;
            }
        }
    }
}

/// Super+Esc outside any submap, in `hyprctl -j binds`.
fn super_esc(b: &Value) -> bool {
    b["modmask"] == 64
        && b["submap"].as_str().unwrap_or("").is_empty()
        && b["key"]
            .as_str()
            .is_some_and(|k| k.eq_ignore_ascii_case("escape"))
}

/// The calls that bind Super+Esc to `stop` on `ipc`.
fn steps(ipc: &Ipc, stop: &str) -> Vec<Vec<String>> {
    match ipc {
        // the person's own Super+Esc would run too: it goes for the job, and comes back after
        Ipc::Hypr(_) => vec![
            args(&["keyword", "unbind", "SUPER,Escape"]),
            vec![
                "keyword".into(),
                "bind".into(),
                format!("SUPER,Escape,exec,{stop}"),
            ],
        ],
        Ipc::Sway(_) => {
            let mut a = args(&["bindsym", "--no-warn", "Mod4+Escape", "exec"]);
            a.extend(stop.split(' ').map(String::from));
            vec![a]
        }
    }
}

impl Drop for Bound {
    fn drop(&mut self) {
        if unbind(&self.ipc, &self.restore, &self.run).is_ok() {
            let _ = std::fs::remove_file(&self.marker);
        }
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// A path the bind can run as it is: sway and Hyprland would each read quotes their own way.
fn plain(path: &Path) -> Option<&str> {
    let s = path.to_str()?;
    let ok = s.starts_with('/')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._+-".contains(&b));
    ok.then_some(s)
}

/// Binds Super+Esc to `wilco stop` (with `wilco` this program's path) on `ipc` for one job.
/// The marker goes down first, so a crash at any point leaves it for [`clear_left`]. A marker
/// already there (a crash, or a start that has not cleared it yet) keeps the person's binds it
/// holds: the desktop may hold only Wilco's leftover bind by now.
pub fn bind(ipc: &Ipc, wilco: &Path, marker: &Path, run: Run) -> Result<Bound, String> {
    let cant = |e: String| format!("Wilco could not set Super+Esc to stop the job: {e}");
    let wilco =
        plain(wilco).ok_or_else(|| cant("its own path has characters a bind cannot run".into()))?;
    let stop = format!("{wilco} stop");
    let snapshot = match ipc {
        Ipc::Hypr(_) => theirs(&run(&args(&["-j", "binds"])).map_err(cant)?).ok_or_else(|| {
            cant("Hyprland listed its binds in a way Wilco could not read".into())
        })?,
        Ipc::Sway(_) => vec![],
    };
    let left: Option<Marker> = std::fs::read(marker)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|m: &Marker| &m.ipc == ipc);
    let mut restore = left.map_or(snapshot, |m| m.restore);
    // never Wilco's own stop: kept as theirs, Super+Esc would stop Wilco for good
    restore.retain(|l| !l.ends_with(&format!(",exec,{stop}")) && !l.ends_with("/wilco stop"));
    let m = Marker {
        ipc: ipc.clone(),
        restore,
    };
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir).map_err(|e| cant(e.to_string()))?;
    }
    let json = serde_json::to_vec(&m).expect("a marker as JSON");
    std::fs::write(marker, json).map_err(|e| cant(e.to_string()))?;
    let bound = Bound {
        marker: marker.into(),
        ipc: ipc.clone(),
        restore: m.restore,
        run,
        stop,
    };
    for s in steps(ipc, &bound.stop) {
        // a failed step leaves `bound` to take back what is there
        (bound.run)(&s).map_err(cant)?;
    }
    Ok(bound)
}

/// A restore line as `hyprctl keyword` takes it: only a bind of Super+Esc ("bindd
/// SUPER,ESCAPE,..."), whatever the marker file says.
fn replayable(line: &str) -> Option<(&str, &str)> {
    let (kw, value) = line.split_once(' ')?;
    let bind = kw.starts_with("bind") && kw[4..].bytes().all(|b| b.is_ascii_lowercase());
    let esc = value.to_ascii_uppercase().starts_with("SUPER,ESCAPE,");
    (bind && esc).then_some((kw, value))
}

/// Takes Super+Esc away from `ipc` and puts back the person's own binds `restore`.
/// shortcut: under sway a Super+Esc of the person's own is not put back (sway does not list
/// binds); it comes back with their next reload. Upgrade if sway ever is more than a stand-in.
fn unbind(ipc: &Ipc, restore: &[String], run: &Run) -> Result<(), String> {
    let off = match ipc {
        Ipc::Hypr(_) => args(&["keyword", "unbind", "SUPER,Escape"]),
        Ipc::Sway(_) => args(&["unbindsym", "Mod4+Escape"]),
    };
    let gone = run(&off);
    for (kw, value) in restore.iter().filter_map(|l| replayable(l)) {
        let _ = run(&args(&["keyword", kw, value]));
    }
    gone.map(|_| ())
}

/// The person's own Super+Esc binds (outside any submap) in `hyprctl -j binds`, each as the
/// `keyword` line that adds it again: "bindd SUPER,ESCAPE,Power menu,exec,omarchy-menu".
/// `None` when the list cannot be read.
/// shortcut: flags other than l r e o n m d, a description with a comma, and binds by keycode
/// (code:9) are not put back exactly; upgrade if someone's Super+Esc uses them.
fn theirs(binds: &[u8]) -> Option<Vec<String>> {
    let all: Value = serde_json::from_slice(binds).ok()?;
    let flag = |b: &Value, k: &str| b[k] == true;
    let list = all.as_array()?;
    let lines = list
        .iter()
        .filter(|b| super_esc(b))
        .map(|b| {
            let flags: String = [
                ("locked", 'l'),
                ("release", 'r'),
                ("repeat", 'e'),
                ("longPress", 'o'),
                ("non_consuming", 'n'),
                ("mouse", 'm'),
                ("has_description", 'd'),
            ]
            .iter()
            .filter(|(k, _)| flag(b, k))
            .map(|(_, f)| *f)
            .collect();
            let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
            let desc = if flag(b, "has_description") {
                format!("{},", s("description"))
            } else {
                String::new()
            };
            format!(
                "bind{flags} SUPER,{},{desc}{},{}",
                s("key"),
                s("dispatcher"),
                s("arg")
            )
        })
        .collect();
    Some(lines)
}

/// At start: a Super+Esc that a crashed Wilco left on this desktop (`now`) goes. A marker from
/// another session is only removed: that desktop took the bind with it.
pub fn clear_left(marker: &Path, now: Option<&Ipc>, run: impl FnOnce(&Ipc) -> Run) {
    let Ok(bytes) = std::fs::read(marker) else {
        return;
    };
    let m: Option<Marker> = serde_json::from_slice(&bytes).ok();
    if let Some(m) = m.filter(|m| Some(&m.ipc) == now) {
        let run = run(&m.ipc);
        if unbind(&m.ipc, &m.restore, &run).is_err() {
            return; // kept for the next start
        }
    }
    let _ = std::fs::remove_file(marker);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Log = Arc<Mutex<Vec<String>>>;

    /// A stand-in for hyprctl or swaymsg: logs each call's arguments, answers `binds` with
    /// `binds`, and fails the calls that start with `fail`.
    fn fake(log: &Log, binds: &'static str, fail: Option<&'static str>) -> Run {
        let log = log.clone();
        Box::new(move |a: &[String]| {
            let line = a.join(" ");
            log.lock().unwrap().push(line.clone());
            if fail.is_some_and(|f| line.starts_with(f)) {
                return Err("no".into());
            }
            Ok(if line == "-j binds" {
                binds.into()
            } else {
                b"ok".to_vec()
            })
        })
    }

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    const OMARCHY: &str = r#"[
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,
       "has_description":true,"modmask":64,"submap":"","key":"ESCAPE","keycode":0,"catch_all":false,
       "description":"Power menu","dispatcher":"exec","arg":"omarchy-menu system"},
      {"locked":true,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,
       "has_description":false,"modmask":64,"submap":"","key":"Escape","keycode":0,"catch_all":false,
       "description":"","dispatcher":"exec","arg":"loginctl lock-session"},
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,
       "has_description":false,"modmask":65,"submap":"","key":"ESCAPE","keycode":0,"catch_all":false,
       "description":"","dispatcher":"exec","arg":"shift-super-esc"},
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,
       "has_description":false,"modmask":64,"submap":"resize","key":"escape","keycode":0,"catch_all":false,
       "description":"","dispatcher":"submap","arg":"reset"},
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,
       "has_description":false,"modmask":64,"submap":"","key":"Return","keycode":0,"catch_all":false,
       "description":"","dispatcher":"exec","arg":"terminal"}
    ]"#;

    const WILCO_LEFT: &str = r#"[
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,
       "has_description":false,"modmask":64,"submap":"","key":"Escape","keycode":0,"catch_all":false,
       "description":"","dispatcher":"exec","arg":"/usr/bin/wilco stop"}
    ]"#;

    #[test]
    fn binds_that_cannot_be_read_bind_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stop-key");
        let log: Log = Default::default();
        let ipc = Ipc::Hypr("sig".into());
        let e = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &marker,
            fake(&log, "not json", None),
        )
        .err()
        .unwrap();
        assert!(e.starts_with("Wilco could not set Super+Esc"), "{e}");
        assert_eq!(
            *log.lock().unwrap(),
            ["-j binds"],
            "nothing unbound or bound"
        );
        assert!(!marker.exists());
    }

    #[test]
    fn wilcos_own_stop_is_never_kept_as_the_persons() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stop-key");
        let log: Log = Default::default();
        let ipc = Ipc::Hypr("sig".into());
        // a bind a crash left, with no marker: it is Wilco's, not theirs
        let b = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &marker,
            fake(&log, WILCO_LEFT, None),
        )
        .unwrap();
        log.lock().unwrap().clear();
        drop(b);
        assert_eq!(
            *log.lock().unwrap(),
            ["keyword unbind SUPER,Escape"],
            "nothing of Wilco's comes back"
        );
    }

    #[test]
    fn a_marker_already_there_keeps_the_persons_binds() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stop-key");
        let ipc = Ipc::Hypr("sig".into());
        let left = r#"{"ipc":{"hypr":"sig"},"restore":["bindd SUPER,ESCAPE,Power menu,exec,omarchy-menu system"]}"#;
        std::fs::write(&marker, left).unwrap();
        let log: Log = Default::default();
        // Hyprland now holds only Wilco's leftover bind
        let b = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &marker,
            fake(&log, WILCO_LEFT, None),
        )
        .unwrap();
        let kept: Value = serde_json::from_slice(&std::fs::read(&marker).unwrap()).unwrap();
        assert_eq!(
            kept["restore"],
            serde_json::json!(["bindd SUPER,ESCAPE,Power menu,exec,omarchy-menu system"])
        );
        log.lock().unwrap().clear();
        drop(b);
        let menu = "keyword bindd SUPER,ESCAPE,Power menu,exec,omarchy-menu system".to_string();
        assert!(log.lock().unwrap().contains(&menu));
        assert!(!marker.exists());
    }

    #[test]
    fn a_marker_puts_back_only_super_esc_binds() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stop-key");
        let ipc = Ipc::Hypr("sig".into());
        let odd = r#"{"ipc":{"hypr":"sig"},"restore":["exec rm -rf ~","bind SUPER,Return,exec,x","source /tmp/x","bindl SUPER,Escape,exec,lock"]}"#;
        std::fs::write(&marker, odd).unwrap();
        let log: Log = Default::default();
        clear_left(&marker, Some(&ipc), |_| fake(&log, "", None));
        assert_eq!(
            *log.lock().unwrap(),
            [
                "keyword unbind SUPER,Escape",
                "keyword bindl SUPER,Escape,exec,lock"
            ]
        );
    }

    #[test]
    fn a_bind_a_reload_took_is_added_again() {
        let dir = tempfile::tempdir().unwrap();
        let log: Log = Default::default();
        let ipc = Ipc::Hypr("sig".into());
        // binds lists Wilco's own: nothing to do
        let b = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &dir.path().join("m1"),
            fake(&log, WILCO_LEFT, None),
        )
        .unwrap();
        log.lock().unwrap().clear();
        b.ensure();
        assert_eq!(*log.lock().unwrap(), ["-j binds"]);
        std::mem::forget(b);
        // a reload took it: Omarchy's own is back, Wilco's is gone
        let gone = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &dir.path().join("m2"),
            fake(&log, OMARCHY, None),
        )
        .unwrap();
        log.lock().unwrap().clear();
        gone.ensure();
        assert_eq!(
            *log.lock().unwrap(),
            [
                "-j binds",
                "keyword unbind SUPER,Escape",
                "keyword bind SUPER,Escape,exec,/usr/bin/wilco stop"
            ]
        );
        std::mem::forget(gone);
        // sway lists no binds: bindsym again, which replaces it
        let sway = Ipc::Sway("/t/s.sock".into());
        let s = bind(
            &sway,
            Path::new("/usr/bin/wilco"),
            &dir.path().join("m3"),
            fake(&log, "", None),
        )
        .unwrap();
        log.lock().unwrap().clear();
        s.ensure();
        assert_eq!(
            *log.lock().unwrap(),
            ["bindsym --no-warn Mod4+Escape exec /usr/bin/wilco stop"]
        );
    }

    #[test]
    fn the_panel_waits_as_long_as_hyprland_fades_a_layer_out() {
        use std::time::Duration;
        let anims = |out: &str, fade: &str| {
            format!(
                r#"[[{{"name":"global","overridden":true,"bezier":"default","enabled":true,"speed":8.0,"style":""}},
                {out}, {fade}], [{{"name":"default"}}]]"#
            )
        };
        let on = br#"{"option":"animations:enabled","int":1,"set":true}"#;
        let off = br#"{"option":"animations:enabled","int":0,"set":true}"#;
        let layers = r#"{"name":"layersOut","overridden":true,"bezier":"linear","enabled":true,"speed":1.5,"style":"fade"}"#;
        let fade = r#"{"name":"fadeLayersOut","overridden":false,"bezier":"default","enabled":true,"speed":4.0,"style":""}"#;
        // the longer of the two, in deciseconds
        assert_eq!(
            fade_out(anims(layers, fade).as_bytes(), on),
            Duration::from_millis(400)
        );
        let fade_off = r#"{"name":"fadeLayersOut","overridden":true,"bezier":"default","enabled":false,"speed":9.0,"style":""}"#;
        assert_eq!(
            fade_out(anims(layers, fade_off).as_bytes(), on),
            Duration::from_millis(150)
        );
        assert_eq!(
            fade_out(anims(layers, fade).as_bytes(), off),
            Duration::ZERO,
            "no animations, no wait"
        );
        // what Wilco cannot read waits the longest, never longer
        assert_eq!(fade_out(b"ok", on), MOST_FADE);
        let slow = r#"{"name":"fadeLayersOut","overridden":true,"bezier":"default","enabled":true,"speed":60.0,"style":""}"#;
        assert_eq!(fade_out(anims(layers, slow).as_bytes(), on), MOST_FADE);
    }

    #[test]
    fn the_session_is_hyprland_or_sway_from_the_environment() {
        let hypr = session(env(&[
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("HYPRLAND_INSTANCE_SIGNATURE", "abc_123"),
            ("SWAYSOCK", "/run/user/1000/sway.sock"),
        ]));
        assert_eq!(
            hypr,
            Ok(Session {
                display: "/run/user/1000/wayland-1".into(),
                ipc: Ipc::Hypr("abc_123".into())
            })
        );
        let sway = session(env(&[
            ("WAYLAND_DISPLAY", "/t/wayland-1"),
            ("SWAYSOCK", "/t/sway-ipc.sock"),
        ]));
        assert_eq!(sway.unwrap().ipc, Ipc::Sway("/t/sway-ipc.sock".into()));
        for bad in [
            &[("WAYLAND_DISPLAY", "wayland-1"), ("XDG_RUNTIME_DIR", "/r")][..],
            &[("XDG_RUNTIME_DIR", "/r"), ("SWAYSOCK", "/r/s.sock")],
            &[("WAYLAND_DISPLAY", "wayland-1"), ("SWAYSOCK", "/r/s.sock")],
            &[
                ("WAYLAND_DISPLAY", "/r/w"),
                ("HYPRLAND_INSTANCE_SIGNATURE", "../x"),
            ],
            &[("WAYLAND_DISPLAY", "/r/w"), ("SWAYSOCK", "s.sock")],
            &[
                ("WAYLAND_DISPLAY", "/r/w"),
                ("SWAYSOCK", ""),
                ("HYPRLAND_INSTANCE_SIGNATURE", ""),
            ],
        ] {
            let bad: &'static [(&str, &str)] = Box::leak(bad.to_vec().into_boxed_slice());
            assert_eq!(session(env(bad)), Err(NO_SESSION.into()), "{bad:?}");
        }
    }

    #[test]
    fn hyprland_binds_for_the_job_then_puts_the_persons_own_back() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("wilco/stop-key");
        let log: Log = Default::default();
        let ipc = Ipc::Hypr("sig".into());
        let b = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &marker,
            fake(&log, OMARCHY, None),
        )
        .unwrap();
        assert!(marker.exists(), "the marker is down while the bind is");
        assert_eq!(
            *log.lock().unwrap(),
            [
                "-j binds",
                "keyword unbind SUPER,Escape",
                "keyword bind SUPER,Escape,exec,/usr/bin/wilco stop"
            ]
        );
        log.lock().unwrap().clear();
        drop(b);
        assert_eq!(
            *log.lock().unwrap(),
            [
                "keyword unbind SUPER,Escape",
                "keyword bindd SUPER,ESCAPE,Power menu,exec,omarchy-menu system",
                "keyword bindl SUPER,Escape,exec,loginctl lock-session",
            ]
        );
        assert!(!marker.exists(), "the marker goes with the bind");
    }

    #[test]
    fn sway_binds_with_bindsym_and_unbinds_with_unbindsym() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stop-key");
        let log: Log = Default::default();
        let ipc = Ipc::Sway("/t/sway.sock".into());
        let b = bind(
            &ipc,
            Path::new("/opt/wilco/bin/wilco"),
            &marker,
            fake(&log, "", None),
        )
        .unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            ["bindsym --no-warn Mod4+Escape exec /opt/wilco/bin/wilco stop"]
        );
        drop(b);
        assert_eq!(log.lock().unwrap().last().unwrap(), "unbindsym Mod4+Escape");
        assert!(!marker.exists());
    }

    #[test]
    fn a_path_a_bind_cannot_run_as_it_is_binds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stop-key");
        let log: Log = Default::default();
        let ipc = Ipc::Sway("/t/sway.sock".into());
        for odd in ["/home/a b/wilco", "/x/wilco;rm -rf ~", "wilco", "/x/'w'"] {
            let e = bind(&ipc, Path::new(odd), &marker, fake(&log, "", None))
                .err()
                .unwrap();
            assert!(e.starts_with("Wilco could not set Super+Esc"), "{e}");
        }
        assert!(log.lock().unwrap().is_empty());
        assert!(!marker.exists());
    }

    #[test]
    fn a_bind_that_fails_takes_back_what_it_did() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stop-key");
        let log: Log = Default::default();
        let ipc = Ipc::Hypr("sig".into());
        let r = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &marker,
            fake(&log, OMARCHY, Some("keyword bind ")),
        );
        assert!(r.is_err());
        let log = log.lock().unwrap();
        assert_eq!(log[3], "keyword unbind SUPER,Escape", "{log:?}");
        assert!(log
            .iter()
            .any(|l| l.starts_with("keyword bindd SUPER,ESCAPE")));
        assert!(!marker.exists());
    }

    #[test]
    fn a_crash_leaves_a_marker_that_the_next_start_clears() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stop-key");
        let log: Log = Default::default();
        let ipc = Ipc::Hypr("sig".into());
        let b = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &marker,
            fake(&log, OMARCHY, None),
        )
        .unwrap();
        std::mem::forget(b); // a crash: nothing ran after
        log.lock().unwrap().clear();
        // another desktop since: the bind went with the old one, only the marker goes
        clear_left(&marker, Some(&Ipc::Hypr("new".into())), |_| {
            fake(&log, "", None)
        });
        assert!(log.lock().unwrap().is_empty());
        assert!(!marker.exists());
        let b = bind(
            &ipc,
            Path::new("/usr/bin/wilco"),
            &marker,
            fake(&log, OMARCHY, None),
        )
        .unwrap();
        std::mem::forget(b);
        log.lock().unwrap().clear();
        // the same desktop, and the tool fails: the marker stays for the next start
        clear_left(&marker, Some(&ipc), |_| {
            fake(&log, "", Some("keyword unbind"))
        });
        assert!(marker.exists());
        log.lock().unwrap().clear();
        clear_left(&marker, Some(&ipc), |_| fake(&log, "", None));
        assert_eq!(log.lock().unwrap()[0], "keyword unbind SUPER,Escape");
        assert_eq!(
            log.lock().unwrap().len(),
            3,
            "the person's own two came back"
        );
        assert!(!marker.exists());
        // nothing left: nothing runs
        clear_left(&marker, Some(&ipc), |_| panic!("no marker, no call"));
    }
}
