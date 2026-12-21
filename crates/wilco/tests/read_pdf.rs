//! The real binary as the PDF reader, under the address-space cap `docs` gives it.
#![cfg(unix)]
use std::io::Write;
#[cfg(not(target_os = "macos"))]
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use wilco_core::platform::process::HeldStart;

#[test]
fn the_wilco_binary_reads_a_pdf_under_the_cap() {
    let pdf = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../wilco-core/tests/fixtures/docs/three-pages.pdf"
    ))
    .unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_wilco"));
    c.arg("read-pdf")
        .env("WILCO_READ_PDF", "100,1000000")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: setrlimit is async-signal-safe. Not on a Mac: it refuses the limit at spawn, and
    // docs::run sets none there
    #[cfg(not(target_os = "macos"))]
    unsafe {
        c.pre_exec(|| {
            let l = libc::rlimit {
                rlim_cur: 3 << 30,
                rlim_max: 3 << 30,
            };
            if libc::setrlimit(libc::RLIMIT_AS, &l) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = c.spawn_held().unwrap();
    child.stdin.take().unwrap().write_all(&pdf).unwrap();
    let o = child.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.success(),
        "{:?} {}",
        o.status,
        String::from_utf8_lossy(&o.stderr)
    );
    let line = out
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("WILCO-PDF "))
        .unwrap_or_else(|| panic!("no result line in {out:?}"));
    assert!(line.contains("two months notice"), "{line}");
    assert!(line.contains("Signed by both sides"), "{line}");
}
