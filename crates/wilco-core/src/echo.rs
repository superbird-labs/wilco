//! Echo cancelling while talking: PipeWire's webrtc echo canceller sits
//! between the microphone and the speakers for as long as a spoken
//! conversation lasts, so the app's own voice is taken out of what the
//! microphone hears and only the person can cut in.
//!
//! It runs in a PipeWire process of its own, not as a module of the sound
//! server: there, under load, it got the whole server killed for using too
//! much realtime time. Here it can only take itself down, and it dies with us.
// used on some OSes, or only by tests on some
#[allow(unused_imports)]
use crate::platform::process::HeldStart;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::process::Command;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
pub struct Echo {
    _process: Running,
    /// Its config, private to us and gone with it.
    _conf: tempfile::NamedTempFile,
    /// The microphone with the app's voice taken out, to record from.
    pub source: String,
    /// The speakers, through the canceller, to play the voice into.
    pub sink: String,
}

#[cfg(target_os = "linux")]
fn pactl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("pactl")
        .args(args)
        .output_held()
        .map_err(|e| format!("pactl could not run: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The canceller's PipeWire config: it records from `mic` and plays into
/// `speaker` only, never falling back to another device if they go.
#[cfg(target_os = "linux")]
fn conf(name: &str, mic: &str, speaker: &str) -> String {
    let q = |s: &str| serde_json::to_string(s).unwrap();
    format!(
        r#"context.spa-libs = {{ audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }}
context.modules = [
  {{ name = libpipewire-module-protocol-native }}
  {{ name = libpipewire-module-client-node }}
  {{ name = libpipewire-module-adapter }}
  {{ name = libpipewire-module-echo-cancel
    args = {{
      library.name = aec/libspa-aec-webrtc
      capture.props = {{ node.name = {cap} target.object = {mic} node.dont-fallback = true node.passive = true }}
      source.props = {{ node.name = {src} node.description = "Wilco microphone" }}
      sink.props = {{ node.name = {sink} node.description = "Wilco voice" }}
      playback.props = {{ node.name = {play} target.object = {speaker} node.dont-fallback = true node.passive = true }}
    }}
  }}
]
"#,
        cap = q(&format!("{name}_capture")),
        src = q(&format!("{name}_mic")),
        sink = q(&format!("{name}_speaker")),
        play = q(&format!("{name}_playback")),
        mic = q(mic),
        speaker = q(speaker),
    )
}

/// The microphone and speakers a canceller joins: `mic` and `speaker`, or the
/// default ones when None. A named microphone with no named speakers is refused:
/// a check's virtual microphone must never be paired with the real speakers.
#[cfg(target_os = "linux")]
pub fn devices(mic: Option<&str>, speaker: Option<&str>) -> Result<(String, String), String> {
    if mic.is_some() && speaker.is_none() {
        return Err("A microphone was named, but no speakers.".into());
    }
    let mic = match mic {
        Some(m) => m.to_string(),
        None => pactl(&["get-default-source"])?,
    };
    let speaker = match speaker {
        Some(s) => s.to_string(),
        None => pactl(&["get-default-sink"])?,
    };
    Ok((mic, speaker))
}

/// `text` in a new file of its own in `dir`, readable by us alone and removed
/// when dropped: a PipeWire config can run programs, so none can be slipped in.
#[cfg(target_os = "linux")]
fn conf_file(dir: &std::path::Path, text: &str) -> Result<tempfile::NamedTempFile, String> {
    use std::io::Write;
    let mut f = tempfile::Builder::new()
        .prefix("wilco-echo-")
        .suffix(".conf")
        .tempfile_in(dir)
        .map_err(|e| format!("The echo canceller's settings could not be written: {e}"))?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(f)
}

/// A program that runs until this is dropped, then is killed and reaped: never
/// signalled by a number that may by then be another process's.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Running {
    stop: Option<std::sync::mpsc::Sender<()>>,
    waiter: Option<std::thread::JoinHandle<()>>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Running {
    fn start(mut cmd: Command) -> Result<Running, String> {
        let (ready, started) = std::sync::mpsc::channel();
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        // PDEATHSIG follows the thread that spawns it: this one lives as long as the program
        let waiter = std::thread::spawn(move || {
            let mut child = match crate::router::spawn_tied(&mut cmd) {
                Ok(c) => c,
                Err(e) => return drop(ready.send(Err(e.to_string()))),
            };
            let _ = ready.send(Ok(()));
            loop {
                match stopped.recv_timeout(Duration::from_millis(100)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if !matches!(child.try_wait(), Ok(None)) {
                            return;
                        }
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return;
                    }
                }
            }
        });
        started.recv().map_err(|e| e.to_string())??;
        Ok(Running {
            stop: Some(stop),
            waiter: Some(waiter),
        })
    }
}

#[cfg(target_os = "macos")]
impl Running {
    /// The program has not ended.
    fn running(&self) -> bool {
        self.waiter.as_ref().is_some_and(|w| !w.is_finished())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for Running {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(w) = self.waiter.take() {
            let _ = w.join();
        }
    }
}

#[cfg(target_os = "linux")]
impl Echo {
    /// Starts the canceller between `mic` and `speaker`.
    pub fn load(mic: &str, speaker: &str) -> Result<Echo, String> {
        let name = format!("wilco_echo_{}", std::process::id());
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let conf = conf_file(&dir, &conf(&name, mic, speaker))?;
        let mut cmd = Command::new("pipewire");
        cmd.arg("-c")
            .arg(conf.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let echo = Echo {
            _process: Running::start(cmd)?,
            _conf: conf,
            source: format!("{name}_mic"),
            sink: format!("{name}_speaker"),
        };
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(3) {
            if pactl(&["list", "short", "sources"])?
                .lines()
                .any(|l| l.split('\t').nth(1) == Some(echo.source.as_str()))
            {
                return Ok(echo);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("The echo canceller did not start.".into())
    }
}

/// On macOS: Apple's voice processing in `wilco voice-room`, a process of its own, joined
/// through a private room folder: `room:<dir>` is both the microphone and the speakers.
#[cfg(target_os = "macos")]
pub struct Echo {
    _process: Running,
    dir: std::path::PathBuf,
    /// The microphone with the app's voice taken out, to record from.
    pub source: String,
    /// The speakers, through the canceller, to play the voice into.
    pub sink: String,
}

/// The devices a canceller joins on macOS: voice processing uses the system's own, so a
/// microphone or speakers named for a check are refused, never quietly swapped for them.
#[cfg(target_os = "macos")]
pub fn devices(mic: Option<&str>, speaker: Option<&str>) -> Result<(String, String), String> {
    if mic.is_some() || speaker.is_some() {
        return Err("Echo cancelling on macOS uses the system's microphone and speakers.".into());
    }
    Ok(("default".into(), "default".into()))
}

#[cfg(target_os = "macos")]
impl Echo {
    /// Starts the voice room; `mic` and `speaker` are the system's, as [`devices`] says.
    pub fn load(_mic: &str, _speaker: &str) -> Result<Echo, String> {
        let base = crate::platform::fs::runtime_dir()
            .ok_or("There is no private folder for echo cancelling.")?;
        Echo::load_in(&base, crate::platform::helper("voice-room"))
    }

    /// The room in a new folder under `base`, run by `cmd` (Wilco's own `voice-room`).
    fn load_in(base: &std::path::Path, cmd: Option<Command>) -> Result<Echo, String> {
        let mut cmd = cmd.ok_or("Wilco cannot find its own program to cancel echo with.")?;
        tidy(base);
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = base.join(format!("wilco-room-{}-{n}", std::process::id()));
        cmd.arg(&dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        let room = format!("{}{}", crate::room::ROOM, dir.display());
        let echo = Echo {
            _process: Running::start(cmd)?,
            dir,
            source: room.clone(),
            sink: room,
        };
        // ready once its sound unit runs, not when its FIFOs are made; a room that ended is
        // said at once
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(3) && echo._process.running() {
            if echo.dir.join(crate::room::READY).exists() {
                return Ok(echo);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("The echo canceller did not start.".into())
    }
}

/// Rooms a Wilco that is gone left behind.
#[cfg(target_os = "macos")]
fn tidy(base: &std::path::Path) {
    for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let gone = name
            .strip_prefix("wilco-room-")
            .and_then(|rest| rest.split('-').next()?.parse::<u32>().ok())
            .is_some_and(|pid| !crate::platform::process::alive(pid));
        if gone {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Echo {
    fn drop(&mut self) {
        // a killed room cannot tidy up after itself
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
type Canceller = Echo;
/// No echo canceller here yet: a spoken conversation needs headphones.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
type Canceller = ();

/// The echo canceller of the spoken conversation going on, if one is.
pub struct Conversation<E = Canceller> {
    echo: Option<(String, String, E)>,
}

impl<E> Default for Conversation<E> {
    fn default() -> Self {
        Conversation { echo: None }
    }
}

impl<E> Conversation<E> {
    /// The canceller between `mic` and `speaker`, started by `start` unless the one
    /// running joins just those: the defaults may have changed since (headphones in or out).
    pub fn on(
        &mut self,
        mic: &str,
        speaker: &str,
        start: impl FnOnce() -> Result<E, String>,
    ) -> Result<&E, String> {
        if !self
            .echo
            .as_ref()
            .is_some_and(|(m, s, _)| m == mic && s == speaker)
        {
            // the old one goes first: the new one takes its names
            self.echo = None;
            self.echo = Some((mic.to_string(), speaker.to_string(), start()?));
        }
        Ok(&self.echo.as_ref().unwrap().2)
    }

    /// The canceller, if one runs.
    pub fn get(&self) -> Option<&E> {
        self.echo.as_ref().map(|(_, _, e)| e)
    }

    /// The conversation is over unless a talk turn listens or its answer is being said.
    pub fn settle(&mut self, listening: bool, answer_said: bool) {
        if !listening && !answer_said {
            self.echo = None;
        }
    }
}

/// The default speakers are headphones: the microphone cannot hear the voice.
#[cfg(target_os = "linux")]
pub fn headphones() -> bool {
    let Ok(sink) = pactl(&["get-default-sink"]) else {
        return false;
    };
    let Ok(json) = pactl(&["-f", "json", "list", "sinks"]) else {
        return false;
    };
    on_headphones(&json, &sink)
}

/// The output device's name, asked of the app (which holds the sound devices) off Linux.
#[cfg(not(target_os = "linux"))]
static OUTPUT_NAME: std::sync::OnceLock<fn() -> Option<String>> = std::sync::OnceLock::new();

#[cfg(not(target_os = "linux"))]
pub fn set_output_name(f: fn() -> Option<String>) {
    let _ = OUTPUT_NAME.set(f);
}

/// The sound goes to headphones, by the output device's name; never assumed when unknown.
#[cfg(not(target_os = "linux"))]
pub fn headphones() -> bool {
    OUTPUT_NAME
        .get()
        .and_then(|f| f())
        .is_some_and(|n| crate::sound::sounds_like_headphones(&n))
}

#[cfg(target_os = "linux")]
fn on_headphones(json: &str, sink: &str) -> bool {
    let Ok(serde_json::Value::Array(sinks)) = serde_json::from_str(json) else {
        return false;
    };
    sinks.iter().filter(|s| s["name"] == sink).any(|s| {
        let port = s["active_port"].as_str().unwrap_or("").to_lowercase();
        let form = s["properties"]["device.form_factor"].as_str().unwrap_or("");
        port.contains("headphone")
            || port.contains("headset")
            || matches!(form, "headphone" | "headset")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_room_is_ready_once_its_unit_runs_and_goes_with_the_echo() {
        let d = tempfile::tempdir().unwrap();
        // a stand-in for `wilco voice-room <dir>`
        let stand_in = |script: &str| {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", script]);
            c
        };
        // FIFOs made, then the sound unit failed: never ready, and said at once
        let began = std::time::Instant::now();
        let failed = Echo::load_in(
            d.path(),
            Some(stand_in(
                r#"mkdir "$0" && mkfifo "$0/mic" "$0/speaker" && exit 1"#,
            )),
        );
        assert!(failed.is_err());
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        // a room left by a Wilco that is gone goes; this Wilco's own stays
        let dead = d.path().join("wilco-room-999999999-0");
        let ours = d
            .path()
            .join(format!("wilco-room-{}-77", std::process::id()));
        std::fs::create_dir_all(&dead).unwrap();
        std::fs::create_dir_all(&ours).unwrap();
        let room = stand_in(
            r#"mkdir "$0" && mkfifo "$0/mic" "$0/speaker" && touch "$0/ready" && sleep 30"#,
        );
        let e = Echo::load_in(d.path(), Some(room)).unwrap();
        assert!(!dead.exists() && ours.exists());
        assert!(e.source.starts_with(crate::room::ROOM), "{}", e.source);
        assert_eq!(e.source, e.sink);
        let dir = e.dir.clone();
        assert!(dir.join("speaker").exists());
        drop(e);
        assert!(!dir.exists());
        assert!(
            Echo::load_in(d.path(), None).is_err(),
            "no program, no room"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headphones_are_known_by_their_port_or_their_form() {
        let json = r#"[
          {"name": "usb", "active_port": "analog-output-headphones", "properties": {}},
          {"name": "laptop", "active_port": "analog-output-speaker", "properties": {"device.form_factor": "internal"}},
          {"name": "bt", "active_port": null, "properties": {"device.form_factor": "headset"}}
        ]"#;
        assert!(on_headphones(json, "usb"));
        assert!(!on_headphones(json, "laptop"));
        assert!(on_headphones(json, "bt"));
        assert!(!on_headphones(json, "gone"));
        assert!(!on_headphones("not json", "usb"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_canceller_hears_and_plays_only_the_devices_it_is_given() {
        let c = conf(
            "wilco_echo_7",
            "wilco_check_1_mic",
            "wilco_check_1_\"speaker",
        );
        assert!(c.contains(r#"capture.props = { node.name = "wilco_echo_7_capture" target.object = "wilco_check_1_mic" node.dont-fallback = true"#));
        assert!(c.contains(r#"playback.props = { node.name = "wilco_echo_7_playback" target.object = "wilco_check_1_\"speaker" node.dont-fallback = true"#));
        assert!(c.contains(r#"node.name = "wilco_echo_7_mic""#));
        assert!(c.contains(r#"node.name = "wilco_echo_7_speaker""#));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_named_microphone_never_meets_the_real_speakers() {
        assert!(devices(Some("wilco_check_1_mic"), None).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn its_settings_are_ours_alone_and_go_with_it() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let a = conf_file(d.path(), "x").unwrap();
        let b = conf_file(d.path(), "y").unwrap();
        assert_ne!(a.path(), b.path());
        assert_eq!(a.path().parent(), Some(d.path()));
        assert_eq!(
            std::fs::metadata(a.path()).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_to_string(a.path()).unwrap(), "x");
        let gone = a.path().to_path_buf();
        drop(a);
        assert!(!gone.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stopping_it_kills_its_own_process_and_no_other() {
        let r = Running::start({
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        })
        .unwrap();
        let pid = std::process::Command::new("pgrep")
            .args(["-P", &std::process::id().to_string(), "-x", "sleep"])
            .output_held()
            .unwrap();
        let pid = String::from_utf8_lossy(&pid.stdout).trim().to_string();
        assert!(!pid.is_empty());
        let t = Instant::now();
        drop(r);
        assert!(t.elapsed() < Duration::from_secs(1));
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "killed and reaped"
        );
    }

    /// A stand-in canceller that counts how many run.
    struct Fake(std::rc::Rc<std::cell::Cell<i32>>);
    impl Drop for Fake {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }

    #[test]
    fn a_conversation_follows_the_default_devices_and_ends_when_nothing_needs_it() {
        let running = std::rc::Rc::new(std::cell::Cell::new(0));
        let start = |n: &std::rc::Rc<std::cell::Cell<i32>>| {
            let n = n.clone();
            move || {
                n.set(n.get() + 1);
                Ok(Fake(n))
            }
        };
        let mut c = Conversation::default();
        c.on("mic", "speakers", start(&running)).unwrap();
        c.on("mic", "speakers", || panic!("the same devices: kept"))
            .unwrap();
        assert_eq!(running.get(), 1);
        // headphones plugged in: a new canceller on them, the old one gone
        let before = running.get();
        c.on("mic", "headphones", start(&running)).unwrap();
        assert_eq!((before, running.get()), (1, 1));
        c.on("mic", "headphones", || {
            panic!("the headphones' one is kept")
        })
        .unwrap();
        assert!(
            c.echo.as_ref().is_some_and(|(_, s, _)| s == "headphones"),
            "on the headphones now"
        );
        c.settle(true, false);
        c.settle(false, true);
        assert!(
            c.get().is_some(),
            "kept while a turn listens or the answer is said"
        );
        c.settle(false, false);
        assert!(c.get().is_none());
        assert_eq!(running.get(), 0);
    }
}
