//! The command line, run as a real process.
use std::path::PathBuf;
use std::process::{Command, Stdio};
#[cfg(target_os = "linux")]
use std::{
    path::Path,
    process::Child,
    time::{Duration, Instant},
};
use wilco_core::platform::process::HeldStart;

/// The binary with folders of its own, gone with the returned guard: a test
/// never reads or moves the real ones, and no window reaches the real desktop.
fn wilco() -> (tempfile::TempDir, Command) {
    let t = tempfile::tempdir().unwrap();
    for f in ["config", "data", "run", "home"] {
        std::fs::create_dir_all(t.path().join(f)).unwrap();
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_wilco"));
    c.env("XDG_CONFIG_HOME", t.path().join("config"))
        .env("XDG_DATA_HOME", t.path().join("data"))
        .env("XDG_RUNTIME_DIR", t.path().join("run"))
        .env("HOME", t.path().join("home"))
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS");
    (t, c)
}

fn env_of(c: &Command, key: &str) -> PathBuf {
    c.get_envs()
        .find(|(k, _)| *k == key)
        .and_then(|(_, v)| v)
        .map(PathBuf::from)
        .unwrap()
}

#[cfg(target_os = "linux")]
/// A stand-in for an old app still running: a process whose program is called `horse`.
fn old_app(run: &Path) -> Child {
    let bin = run.join("horse");
    std::fs::copy("/usr/bin/sleep", &bin).unwrap();
    // another test's fork may hold the new copy open for a moment ("text file busy")
    let child = (0..50)
        .find_map(|_| match Command::new(&bin).arg("30").spawn_held() {
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(Duration::from_millis(20));
                None
            }
            r => Some(r.unwrap()),
        })
        .unwrap();
    std::fs::write(run.join("super-power-horse.pid"), child.id().to_string()).unwrap();
    child
}

#[cfg(target_os = "linux")]
fn ended(child: &mut Child) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn a_reader_that_stops_early_is_not_a_crash() {
    // like `wilco machine | head -1`: the reader is gone before wilco prints
    let (_t, mut c) = wilco();
    let mut child = c
        .arg("machine")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_held()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("panicked"), "{err}");
}

#[test]
fn an_unknown_command_fails_and_lists_the_commands() {
    let (_t, mut c) = wilco();
    let out = c.arg("nonsense").output_held().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("\"nonsense\"") && err.contains("toggle"),
        "{err}"
    );
}

#[test]
fn quit_with_nothing_running_says_so() {
    let (_t, mut c) = wilco();
    // a stale pid file from an app that is gone must not matter
    std::fs::write(env_of(&c, "XDG_RUNTIME_DIR").join("wilco.pid"), "999999999").unwrap();
    let out = c.arg("quit").output_held().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "Wilco is not running."
    );
}

#[cfg(target_os = "linux")]
#[test]
fn quit_stops_an_old_app_found_by_its_old_pid_file() {
    let (_t, mut c) = wilco();
    let mut old = old_app(&env_of(&c, "XDG_RUNTIME_DIR"));
    let out = c.arg("quit").output_held().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "Stopping the older version of Wilco."
    );
    assert!(ended(&mut old), "the old app was not stopped");
}

#[cfg(target_os = "linux")]
#[test]
fn an_old_app_running_keeps_a_second_app_from_starting_and_its_folders_in_place() {
    let (_t, mut c) = wilco();
    let (config, data) = (env_of(&c, "XDG_CONFIG_HOME"), env_of(&c, "XDG_DATA_HOME"));
    std::fs::create_dir_all(config.join("super-power-horse")).unwrap();
    std::fs::write(
        config.join("super-power-horse/config.json"),
        r#"{"key": "horse-old"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(data.join("super-power-horse/sheets")).unwrap();
    let mut old = old_app(&env_of(&c, "XDG_RUNTIME_DIR"));
    let out = c.arg("toggle").output_held().unwrap();
    let _ = old.kill();
    let _ = old.wait();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("An older version of Wilco is running"),
        "{err}"
    );
    assert!(
        config.join("super-power-horse/config.json").exists() && !config.join("wilco").exists()
    );
    assert!(data.join("super-power-horse/sheets").exists() && !data.join("wilco").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn the_first_start_moves_the_old_folders_and_keeps_the_key() {
    let (_t, mut c) = wilco();
    let (config, data) = (env_of(&c, "XDG_CONFIG_HOME"), env_of(&c, "XDG_DATA_HOME"));
    let old_data = data.join("super-power-horse");
    std::fs::create_dir_all(config.join("super-power-horse")).unwrap();
    std::fs::create_dir_all(old_data.join("sheets/s1")).unwrap();
    std::fs::write(old_data.join("sheets/s1/sheet.json"), "{}").unwrap();
    std::fs::write(
        config.join("super-power-horse/config.json"),
        format!(
            r#"{{"key": "horse-old", "models_dir": "{}/models"}}"#,
            old_data.display()
        ),
    )
    .unwrap();
    let out = c.arg("key").output_held().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "horse-old");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Moved "));
    assert!(!config.join("super-power-horse").exists() && !old_data.exists());
    assert!(data.join("wilco/sheets/s1/sheet.json").exists());
    let cfg = std::fs::read_to_string(config.join("wilco/config.json")).unwrap();
    assert!(
        cfg.contains(&format!("{}/models", data.join("wilco").display())),
        "{cfg}"
    );
}

#[test]
fn version_prints_the_package_version() {
    let (_t, mut c) = wilco();
    let out = c.arg("--version").output_held().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("wilco {}", env!("CARGO_PKG_VERSION"))
    );
}
