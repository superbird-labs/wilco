//! The real binary on a fresh machine with no model and no terminal: it says what to do, plainly,
//! and fails. Private home, nothing downloaded, no network.
use std::process::{Command, Output, Stdio};
use wilco_core::platform::process::HeldStart;

fn wilco(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wilco"))
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        // its own runtime folder, so `wilco quit` here can never reach the Wilco the person is running
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdin(Stdio::null())
        .output_held()
        .unwrap()
}

fn said(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn listen_with_no_listening_model_says_so_with_its_size_and_fails() {
    let h = tempfile::tempdir().unwrap();
    let o = wilco(h.path(), &["listen", "talk.wav"]);
    let t = said(&o);
    assert!(!o.status.success(), "{t}");
    assert!(t.contains("The listening model is not here yet ("), "{t}");
    assert!(t.contains(" MB") && t.contains("wilco get listen"), "{t}");
    assert!(!t.contains("There is no model called"), "{t}");
}

#[test]
fn get_without_a_terminal_refuses_unless_told_yes_and_shows_size_and_licence_first() {
    let h = tempfile::tempdir().unwrap();
    let o = wilco(h.path(), &["get", "talk"]);
    let t = said(&o);
    assert!(!o.status.success(), "{t}");
    assert!(
        t.contains("GB") && (t.contains("licen") || t.contains("License")),
        "{t}"
    );
    assert!(t.contains("wilco get talk --yes"), "{t}");
    // nothing was fetched
    assert!(
        !h.path().join("data/wilco/models").exists()
            || std::fs::read_dir(h.path().join("data/wilco/models"))
                .unwrap()
                .next()
                .is_none()
    );
    assert!(!wilco(h.path(), &["get", "everything"]).status.success());
}

#[test]
fn serve_with_no_models_points_to_wilco_get_talk() {
    let h = tempfile::tempdir().unwrap();
    // a port of its own: the usual one may be a running Wilco's
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    std::fs::create_dir_all(h.path().join("config/wilco")).unwrap();
    std::fs::write(
        h.path().join("config/wilco/config.json"),
        format!(r#"{{"gateway_port": {port}, "key": "wilco-check"}}"#),
    )
    .unwrap();
    let o = wilco(h.path(), &["serve"]);
    let t = said(&o);
    assert!(!o.status.success(), "{t}");
    assert!(t.contains("wilco get talk"), "{t}");
}

#[test]
fn commands_that_open_no_window_never_start_gtk_without_a_display() {
    let h = tempfile::tempdir().unwrap();
    for args in [
        &["--version"][..],
        &["machine"],
        &["models"],
        &["key"],
        &["connect"],
        &["browse"],
        &["quit"],
        &["get", "talk"],
    ] {
        let t = said(&wilco(h.path(), args));
        assert!(
            !t.contains("panicked") && !t.contains("Failed to initialize"),
            "{args:?}: {t}"
        );
    }
}
