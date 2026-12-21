//! Its own test binary: kill_leftover_scopes kills every workshop scope of
//! this user, so it must not run beside the other sandbox tests.
#![cfg(unix)]
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wilco_core::platform::process::HeldStart;

use wilco_core::workshop::sandbox;

#[cfg(target_os = "linux")]
fn active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", &format!("{unit}.scope")])
        .status_held()
        .unwrap()
        .success()
}

#[cfg(target_os = "linux")]
#[test]
fn leftover_scopes_are_killed_at_start() {
    let unit = sandbox::unit(&format!("test-{}", std::process::id()), 99);
    let mut planted = Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg(format!("--unit={unit}"))
        .args(["--", "sleep", "64.2"])
        .stdout(Stdio::null())
        .spawn_held()
        .unwrap();
    let up = Instant::now() + Duration::from_secs(5);
    while !active(&unit) && Instant::now() < up {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(active(&unit));
    assert!(sandbox::kill_leftover_scopes());
    assert!(!active(&unit));
    planted.wait().unwrap();
}

const ROLE: &str = "WILCO_LEFTOVER_PIDS";

/// The Wilco of the test below: starts a hardened command, says its pid, and waits to be killed.
#[test]
#[ignore = "run by a_command_ends_with_the_wilco_that_started_it"]
fn a_wilco_with_a_command_running() {
    let Some(file) = std::env::var_os(ROLE) else {
        return;
    };
    let mut c = Command::new("sleep");
    c.arg("64.3").stdout(Stdio::null());
    sandbox::harden(&mut c);
    let mut child = c.spawn_held().unwrap();
    std::fs::write(file, child.id().to_string()).unwrap();
    // killed long before this ends
    child.wait().unwrap();
}

/// What a Wilco killed outright leaves: nothing. On macOS this is the whole of what
/// kill_leftover_scopes relies on.
#[test]
fn a_command_ends_with_the_wilco_that_started_it() {
    let t = tempfile::tempdir().unwrap();
    let file = t.path().join("pid");
    let mut wilco = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_wilco_with_a_command_running", "--ignored"])
        .env(ROLE, &file)
        .stdout(Stdio::null())
        .spawn_held()
        .unwrap();
    let up = Instant::now() + Duration::from_secs(10);
    while !file.exists() && Instant::now() < up {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(100));
    let pid: i32 = std::fs::read_to_string(&file).unwrap().parse().unwrap();
    // SAFETY: signal 0 only asks
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive(), "the command runs");
    wilco.kill().unwrap();
    wilco.wait().unwrap();
    let gone = Instant::now() + Duration::from_secs(5);
    while alive() && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(), "the command ended with its Wilco");
    #[cfg(not(target_os = "linux"))]
    assert!(sandbox::kill_leftover_scopes());
}
