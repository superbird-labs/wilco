//! Its own test binary: kill_leftover_scopes kills every workshop scope of
//! this user, so it must not run beside the other sandbox tests.
#![cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use wilco_core::workshop::sandbox;

fn active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", &format!("{unit}.scope")])
        .status()
        .unwrap()
        .success()
}

#[test]
fn leftover_scopes_are_killed_at_start() {
    let unit = sandbox::unit(&format!("test-{}", std::process::id()), 99);
    let mut planted = Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg(format!("--unit={unit}"))
        .args(["--", "sleep", "64.2"])
        .stdout(Stdio::null())
        .spawn()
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
