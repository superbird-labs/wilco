//! Windows' workshop for real: Git for Windows' bash (on every windows-latest runner), each
//! command in a job of its own, in temp projects only.
#![cfg(windows)]
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};
use wilco_core::workshop::sandbox::{self, Deadline, Ran, Sandbox};

fn project() -> (tempfile::TempDir, Sandbox) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("linia-invoices");
    fs::create_dir_all(&root).unwrap();
    let sb = Sandbox {
        root: wilco_core::platform::fs::canonical(&root).unwrap(),
        real_home: dir.path().join("home"),
        data: dir.path().join("data/workshop/linia"),
        net: false,
    };
    (dir, sb)
}

fn run(sb: &Sandbox, command: &str, stop: &AtomicBool) -> (Ran, String) {
    static N: AtomicU32 = AtomicU32::new(0);
    let unit = sandbox::unit("test-win", N.fetch_add(1, Ordering::SeqCst));
    let mut shown = String::new();
    let ran = sandbox::run(
        sb,
        &unit,
        &sb.root,
        command,
        &Deadline::in_(Duration::from_secs(120)),
        stop,
        &mut vec![],
        &mut |s| shown.push_str(s),
    )
    .unwrap();
    (ran, shown)
}

#[test]
fn a_command_runs_in_git_bash_in_the_project() {
    assert_eq!(sandbox::missing(), None);
    let (_t, sb) = project();
    let (ran, shown) = run(&sb, "echo hi; pwd -W", &AtomicBool::new(false));
    assert_eq!(ran.exit, Some(0), "{shown}");
    assert!(shown.starts_with("hi"), "{shown}");
    let at = shown.lines().nth(1).unwrap_or_default().replace('/', "\\");
    assert!(
        sb.root.to_string_lossy().eq_ignore_ascii_case(at.trim()),
        "{at} is not {}",
        sb.root.display()
    );
}

#[test]
fn nothing_of_wilcos_environment_reaches_a_command() {
    // a variable only this test process has: a token in the person's environment stands in
    std::env::set_var("WILCO_TEST_MARKER", "secret");
    let (_t, sb) = project();
    let (ran, shown) = run(
        &sb,
        "echo \"[$WILCO_TEST_MARKER]\"; echo \"$HOME\"",
        &AtomicBool::new(false),
    );
    assert_eq!(ran.exit, Some(0), "{shown}");
    assert!(shown.starts_with("[]"), "{shown}");
    assert!(!shown.contains("secret"), "{shown}");
}

#[test]
fn a_command_gets_no_more_than_its_memory() {
    let (_t, sb) = project();
    let (ran, shown) = run(
        &sb,
        "python -c 'bytearray(7 << 30)'",
        &AtomicBool::new(false),
    );
    assert_ne!(ran.exit, Some(0), "7 GiB was allowed: {shown}");
    assert!(shown.contains("MemoryError"), "{shown}");
}

#[test]
fn stop_ends_a_long_command() {
    let (_t, sb) = project();
    let stop = AtomicBool::new(false);
    let began = Instant::now();
    let (ran, _) = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_secs(2));
            stop.store(true, Ordering::SeqCst);
        });
        run(&sb, "(sleep 301 &); sleep 300", &stop)
    });
    assert_eq!(ran.why.as_deref(), Some("Stopped"));
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "{:?}",
        began.elapsed()
    );
}

/// The real data folder has spaces and, for many, letters past ASCII: a command runs from one
/// like it, in a project named the same way.
#[test]
fn a_command_runs_with_wilcos_data_in_a_folder_with_spaces_and_accents() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("My Projects").join("linia é");
    fs::create_dir_all(&root).unwrap();
    let sb = Sandbox {
        root: wilco_core::platform::fs::canonical(&root).unwrap(),
        real_home: dir.path().join("home"),
        data: dir
            .path()
            .join("Application Support")
            .join("wilco é")
            .join("workshop")
            .join("linia"),
        net: false,
    };
    let (ran, shown) = run(
        &sb,
        "echo hi > made.txt; cat made.txt",
        &AtomicBool::new(false),
    );
    assert_eq!(ran.exit, Some(0), "{shown}");
    assert_eq!(shown.trim(), "hi");
    assert_eq!(
        fs::read_to_string(sb.root.join("made.txt")).unwrap().trim(),
        "hi"
    );
}
