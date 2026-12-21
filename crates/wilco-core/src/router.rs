//! The llama.cpp engine as a child process: its preset, its arguments, knowing
//! when it is ready, and stopping it when we are done.
use crate::models::LocalModel;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

/// A llama.cpp router preset, the same format as `~/.config/llama/models.ini`.
pub fn render_preset(models: &[LocalModel]) -> String {
    let mut s = String::from("version = 1\n");
    for m in models {
        let _ = write!(s, "\n[{}]\nmodel = {}\n", m.id, m.path.display());
        if let Some(mm) = &m.mmproj {
            let _ = writeln!(s, "mmproj = {}", mm.display());
        }
        if let Some(c) = m.ctx {
            let _ = writeln!(s, "c = {c}");
        }
        for (k, v) in &m.extra {
            let _ = writeln!(s, "{k} = {v}");
        }
        // LFM3-Omni is not made to think first: a spoken answer must start at once
        if m.id.to_lowercase().contains("omni") && !m.extra.iter().any(|(k, _)| k == "reasoning") {
            let _ = writeln!(s, "reasoning = off");
        }
        // speech is written down on the processor (0.3 s for a spoken question), so
        // it stays loaded beside the talk model instead of swapping it off the card each turn
        if crate::models::is_transcriber(m) {
            for (k, v) in [
                ("device", "none"),
                ("ngl", "0"),
                ("no-mmproj-offload", "true"),
            ] {
                if !m.extra.iter().any(|(have, _)| have == k) {
                    let _ = writeln!(s, "{k} = {v}");
                }
            }
        }
    }
    s
}

/// How soon a quiet model sleeps (0 never) and how many are awake at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub sleep_minutes: u32,
    pub models_at_once: u8,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            sleep_minutes: 10,
            models_at_once: 2,
        }
    }
}

/// Router flags: loopback only, two models at a time by default (the speech model, on the
/// processor, beside one talk model; a second talk model on the card pushes the
/// first off through the memory margin), the memory-saving
/// defaults, and models unloaded after 10 idle minutes unless set otherwise.
/// `key` locks the engine so only the gateway can use it.
pub fn router_args(preset: &Path, port: u16, key: &str, limits: Limits) -> Vec<String> {
    let sleep = match limits.sleep_minutes {
        0 => "-1".to_string(), // the engine's "never"
        m => (u64::from(m) * 60).to_string(),
    };
    [
        "--models-preset",
        &preset.to_string_lossy(),
        "--models-max",
        &limits.models_at_once.to_string(),
        "--models-memory-margin",
        "512",
        "--jinja",
        "--fit",
        "on",
        "--flash-attn",
        "on",
        "--cache-type-k",
        "q8_0",
        "--cache-type-v",
        "q8_0",
        "--sleep-idle-seconds",
        &sleep,
        "--host",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--api-key",
        key,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// A port nobody is using right now on 127.0.0.1.
pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(0)
}

pub use crate::platform::process::spawn_tied;

pub struct Engine {
    #[cfg(windows)]
    job: crate::platform::job::Job,
    child: Child,
    pub port: u16,
    /// Secret the gateway sends; nothing else on the machine knows it.
    pub key: String,
    log: PathBuf,
}

impl Engine {
    /// Writes `dir/models.ini` and starts the engine with its output in `dir/engine.log`.
    pub fn start(
        bin: &Path,
        models: &[LocalModel],
        dir: &Path,
        limits: Limits,
    ) -> Result<Engine, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let preset = dir.join("models.ini");
        std::fs::write(&preset, render_preset(models)).map_err(|e| e.to_string())?;
        let log = dir.join("engine.log");
        let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let port = free_port();
        let mut cmd = crate::platform::process::command(bin);
        let key = crate::gateway::new_key();
        cmd.args(router_args(&preset, port, &key, limits))
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        // its own group, so stopping it reaches the instances it starts for each model
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = spawn_tied(&mut cmd).map_err(|e| format!("Could not start the engine: {e}"))?;
        // on Windows a job of its own does what the group does
        #[cfg(windows)]
        let job = match crate::platform::job::Job::new(true, None, None)
            .and_then(|j| j.add(&child).map(|_| j))
        {
            Ok(j) => j,
            Err(e) => {
                let mut child = child;
                crate::platform::process::kill_group(&mut child);
                return Err(format!("Could not start the engine: {e}"));
            }
        };
        Ok(Engine {
            #[cfg(windows)]
            job,
            child,
            port,
            key,
            log,
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    fn last_log_lines(&self) -> String {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(10)..].join("\n")
    }

    /// Ok while the engine runs; once it has stopped, says so with its log.
    pub fn check(&mut self) -> Result<(), String> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            _ => Err(format!(
                "The engine stopped. Last lines of its log:\n{}",
                self.last_log_lines()
            )),
        }
    }

    /// Waits for `/health` to answer 200, or says plainly why not.
    pub fn wait_healthy(&mut self, timeout: Duration) -> Result<(), String> {
        let url = format!("http://127.0.0.1:{}/health", self.port);
        let start = Instant::now();
        loop {
            if self.check().is_err() {
                return Err(format!(
                    "The engine stopped before it was ready. Last lines of its log:\n{}",
                    self.last_log_lines()
                ));
            }
            if ureq::get(&url)
                .timeout(Duration::from_secs(1))
                .call()
                .is_ok_and(|r| r.status() == 200)
            {
                return Ok(());
            }
            if start.elapsed() >= timeout {
                return Err(format!(
                    "The engine did not start in time. Last lines of its log:\n{}",
                    self.last_log_lines()
                ));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        #[cfg(windows)]
        self.job.kill();
        crate::platform::process::kill_group(&mut self.child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(unix)]
    fn fake_bin(dir: &Path, script: &str) -> PathBuf {
        let p = dir.join("fake-server");
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn preset_round_trips_through_parse() {
        let m = models::parse_preset(include_str!("../tests/fixtures/models.ini"));
        let once = render_preset(&m);
        assert_eq!(render_preset(&models::parse_preset(&once)), once);
        let back = models::parse_preset(&once);
        let talkers = |v: &[LocalModel]| {
            v.iter()
                .filter(|m| !models::is_transcriber(m))
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(talkers(&back), talkers(&m));
    }

    #[test]
    fn a_model_that_answers_aloud_does_not_think_first() {
        let m = models::parse_preset(
            "[LFM3-Omni-2B-Q4_K_M]\nmodel = /m/LFM3-Omni-2B-Q4_K_M.gguf\nmmproj = /m/mmproj-LFM3-Omni-2B-Q8_0.gguf\n\n[talk]\nmodel = /m/talk.gguf\n",
        );
        let p = render_preset(&m);
        let omni = p.split("[talk]").next().unwrap();
        assert!(omni.contains("reasoning = off"), "{p}");
        assert!(!p.split("[talk]").nth(1).unwrap().contains("reasoning"));
        assert_eq!(
            render_preset(&models::parse_preset(&p))
                .matches("reasoning")
                .count(),
            1
        );
    }

    #[test]
    fn the_speech_model_runs_on_the_processor_beside_a_talk_model() {
        let m = models::parse_preset(include_str!("../tests/fixtures/models.ini"));
        let p = render_preset(&m);
        let cohere = p
            .split("[cohere-transcribe-nano]")
            .nth(1)
            .unwrap()
            .split("\n[")
            .next()
            .unwrap();
        for want in ["device = none", "ngl = 0", "no-mmproj-offload = true"] {
            assert!(cohere.contains(want), "{want} in {cohere}");
        }
        let talk = p
            .split("[lfm3-1.7b]")
            .nth(1)
            .unwrap()
            .split("\n[")
            .next()
            .unwrap();
        assert!(!talk.contains("device"), "{talk}");
    }

    #[test]
    fn args_bind_loopback_and_carry_defaults() {
        let a = router_args(Path::new("/p.ini"), 5000, "wilco-k", Limits::default()).join(" ");
        for want in [
            "--models-preset /p.ini",
            "--host 127.0.0.1",
            "--port 5000",
            "--models-max 2",
            "--models-memory-margin 512",
            "--flash-attn on",
            "--cache-type-k q8_0",
            "--cache-type-v q8_0",
            "--jinja",
            "--fit on",
            "--sleep-idle-seconds 600",
            "--api-key wilco-k",
        ] {
            assert!(a.contains(want), "{want}");
        }
        assert!(!a.contains("0.0.0.0"));
    }

    #[test]
    fn sleep_and_models_at_once_follow_the_settings() {
        let args = |sleep_minutes, models_at_once| {
            router_args(
                Path::new("/p.ini"),
                5000,
                "k",
                Limits {
                    sleep_minutes,
                    models_at_once,
                },
            )
            .join(" ")
        };
        let a = args(30, 3);
        assert!(
            a.contains("--sleep-idle-seconds 1800") && a.contains("--models-max 3"),
            "{a}"
        );
        assert!(
            args(0, 1).contains("--sleep-idle-seconds -1"),
            "never sleeps"
        );
    }

    #[test]
    fn free_port_is_bindable() {
        // tests beside this one open ports too, so one can take it in between
        let bound = (0..5).any(|_| {
            let p = free_port();
            p > 0 && std::net::TcpListener::bind(("127.0.0.1", p)).is_ok()
        });
        assert!(bound);
    }

    #[cfg(unix)]
    #[test]
    fn engine_that_exits_early_reports_its_log() {
        let d = tempfile::tempdir().unwrap();
        let mut e = Engine::start(
            &fake_bin(d.path(), "echo boom; exit 1"),
            &[],
            d.path(),
            Limits::default(),
        )
        .unwrap();
        let err = e.wait_healthy(Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("stopped") && err.contains("boom"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn engine_that_never_answers_times_out() {
        let d = tempfile::tempdir().unwrap();
        let mut e = Engine::start(
            &fake_bin(d.path(), "echo waiting; sleep 30"),
            &[],
            d.path(),
            Limits::default(),
        )
        .unwrap();
        let err = e.wait_healthy(Duration::from_secs(1)).unwrap_err();
        assert!(
            err.contains("did not start in time") && err.contains("waiting"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn check_reports_an_engine_that_died() {
        let d = tempfile::tempdir().unwrap();
        let mut e = Engine::start(
            &fake_bin(d.path(), "echo crashed; exit 3"),
            &[],
            d.path(),
            Limits::default(),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let err = e.check().unwrap_err();
        assert!(
            err.contains("The engine stopped") && err.contains("crashed"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn check_is_quiet_while_running() {
        let d = tempfile::tempdir().unwrap();
        let mut e = Engine::start(
            &fake_bin(d.path(), "exec sleep 5"),
            &[],
            d.path(),
            Limits::default(),
        )
        .unwrap();
        assert!(e.check().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn each_engine_gets_a_fresh_secret() {
        let d = tempfile::tempdir().unwrap();
        let a = Engine::start(
            &fake_bin(d.path(), "exec sleep 5"),
            &[],
            &d.path().join("a"),
            Limits::default(),
        )
        .unwrap();
        let b = Engine::start(
            &fake_bin(d.path(), "exec sleep 5"),
            &[],
            &d.path().join("b"),
            Limits::default(),
        )
        .unwrap();
        assert!(a.key.starts_with("wilco-") && a.key != b.key);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dropping_the_engine_stops_the_process() {
        let d = tempfile::tempdir().unwrap();
        let e = Engine::start(
            &fake_bin(d.path(), "exec sleep 60"),
            &[],
            d.path(),
            Limits::default(),
        )
        .unwrap();
        let pid = e.pid();
        assert!(Path::new(&format!("/proc/{pid}")).exists());
        drop(e);
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dropping_the_engine_stops_the_instances_it_started_too() {
        // the router starts an instance of its own per model, also to measure its memory
        let d = tempfile::tempdir().unwrap();
        let pidfile = d.path().join("instance");
        let e = Engine::start(
            &fake_bin(
                d.path(),
                &format!("sleep 60 & echo $! > '{}'; wait", pidfile.display()),
            ),
            &[],
            d.path(),
            Limits::default(),
        )
        .unwrap();
        let t = Instant::now();
        while !pidfile.exists() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(50));
        let pid = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .to_string();
        assert!(Path::new(&format!("/proc/{pid}")).exists());
        drop(e);
        let t = Instant::now();
        // gone, or a zombie waiting for init to collect it
        let alive = || {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|s| !s.split(") ").nth(1).unwrap_or("").starts_with('Z'))
        };
        while alive() && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(), "the instance outlived the engine");
    }

    #[cfg(unix)]
    #[test]
    fn preset_is_written_next_to_the_log() {
        let d = tempfile::tempdir().unwrap();
        let m = models::parse_preset(include_str!("../tests/fixtures/models.ini"));
        let _e = Engine::start(
            &fake_bin(d.path(), "exec sleep 5"),
            &m,
            d.path(),
            Limits::default(),
        )
        .unwrap();
        let written = std::fs::read_to_string(d.path().join("models.ini")).unwrap();
        assert_eq!(written, render_preset(&m));
    }
}
