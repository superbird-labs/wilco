//! Chrome for Testing, only for a computer with no Chromium-family browser, and only after the
//! person says yes: one pinned version from Google's own address, checked against a fingerprint
//! kept here, unpacked into Wilco's own folder and moved into place whole, never over a browser
//! already there. Nothing from the archive is run but `chrome-linux64/chrome`, by `launch`.
use super::launch;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The stable Chrome for Testing when this was built (2026-12-19).
pub const PIN: &str = "159.0.8154.112";
/// sha256 of that version's `chrome-linux64.zip`, from a download made by hand (its MD5 matched
/// the one Google's storage keeps for it).
pub const PIN_SHA256: &str = "6b10f4a9d82f26bff4c2ad4884f3ff955245de7cd8c9ec0745eee485fdd2f4eb";

const HOME: &str = "https://storage.googleapis.com/chrome-for-testing-public/";
/// The archive is about 200 MB and unpacks to about 430 MB; anything far past that is not it.
const MOST_DOWNLOAD: u64 = 600 << 20;
const MOST_UNPACKED: u64 = 2 << 30;
const MOST_ENTRIES: usize = 5_000;

/// What a job says when it needs a browser and the crew has none.
/// Where Chrome for Testing has no build, the line says to install Chromium.
pub const INSTALL_CHROMIUM: &str = "Install Chromium from your package manager.";
pub const NEEDS_BROWSER: &str = "Needs a browser";
const STOPPED: &str = "Stopped.";
const THERE: &str = "A browser is already there. Wilco does not replace it.";
const FINGERPRINT: &str =
    "The download did not match the fingerprint kept in Wilco, so Wilco deleted it.";
const OUTSIDE: &str =
    "The download held a file that would land outside its folder, so Wilco deleted it.";
const NO_BROWSER: &str =
    "The download did not hold the browser where Wilco expects it, so Wilco deleted it.";
const SLOW_LOOKUP: &str =
    "Could not reach Chrome for Testing: the name lookup took too long. Check the network and try again.";
const TOO_BIG: &str = "The download was far bigger than the browser is, so Wilco deleted it.";

/// Chrome for Testing has a Linux build for x86-64 only.
pub fn get_offered(arch: &str) -> bool {
    arch == "x86_64"
}

/// Why the crew has no browser and what to do: Get one where it is offered, else install Chromium.
pub fn no_browser_line(arch: &str, install: Option<String>) -> String {
    match (get_offered(arch), install) {
        (true, _) => NEEDS_BROWSER.into(),
        (false, Some(c)) => format!("Install Chromium from your package manager: {c}"),
        (false, None) => INSTALL_CHROMIUM.into(),
    }
}

pub fn url(version: &str) -> String {
    format!("{HOME}{version}/linux64/chrome-linux64.zip")
}

/// The pinned browser, only when no Chromium-family browser is installed. Called only after the
/// person said yes on the consent screen.
pub fn get(
    data_root: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    get_in(
        &std::env::var_os("PATH").unwrap_or_default(),
        data_root,
        stop,
        progress,
    )
}

fn get_in(
    path: &OsStr,
    data_root: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    // the one Wilco fetched before is not an installed one: fetch says it is there
    if launch::find_in(path, data_root).is_some_and(|b| !b.starts_with(data_root)) {
        return Err("A browser is installed already, and the crew uses it.".into());
    }
    fetch(data_root, &url(PIN), PIN_SHA256, stop, progress)
}

/// Chrome for Testing's own address for a linux64 zip, over HTTPS; nothing else.
fn allowed(from: &str) -> bool {
    let Ok(u) = url::Url::parse(from) else {
        return false;
    };
    // the tests' own server, on loopback
    #[cfg(test)]
    if u.scheme() == "http" && u.host_str() == Some("127.0.0.1") {
        return true;
    }
    u.as_str() == from
        && from.starts_with(HOME)
        && from.ends_with("/linux64/chrome-linux64.zip")
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && u.query().is_none()
        && u.fragment().is_none()
        && !from[HOME.len()..].contains("..")
}

/// Downloads `from` into `<data_root>/browser/.part`, checks it against `sha256`, unpacks it
/// beside it and moves `chrome-linux64` into place whole. Returns the `chrome` path.
pub fn fetch(
    data_root: &Path,
    from: &str,
    sha256: &str,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    if !allowed(from) {
        return Err("Wilco gets the browser only from Chrome for Testing's own address.".into());
    }
    let dir = data_root.join("browser");
    let home = dir.join("chrome-linux64");
    if home.symlink_metadata().is_ok() {
        return Err(THERE.into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    let part = dir.join(".part");
    let mut out = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&part)
        .map_err(|e| format!("Could not write {}: {e}", part.display()))?;
    // SAFETY: flock on a descriptor this owns
    if unsafe { libc::flock(out.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("Wilco is getting the browser already.".into());
    }
    sweep(&dir);
    let done = download(&mut out, from, sha256, stop, progress).and_then(|_| {
        let unpack = tempfile::Builder::new()
            .prefix(".unpack-")
            .tempdir_in(&dir)
            .map_err(|e| format!("Could not unpack the browser: {e}"))?;
        unzip(&mut out, unpack.path(), stop)?;
        let chrome = unpack.path().join("chrome-linux64/chrome");
        if !chrome.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(NO_BROWSER.to_string());
        }
        std::fs::set_permissions(&chrome, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Could not unpack the browser: {e}"))?;
        place(&unpack.path().join("chrome-linux64"), &home)
    });
    // the part goes whatever happened: a no, a stop, or the browser now in place
    let _ = std::fs::remove_file(&part);
    done.map(|_| home.join("chrome"))
}

fn download(
    out: &mut File,
    from: &str,
    sha256: &str,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), String> {
    out.set_len(0).map_err(|e| e.to_string())?;
    let u = url::Url::parse(from).map_err(|e| e.to_string())?;
    let netloc = format!(
        "{}:{}",
        u.host_str().unwrap_or(""),
        u.port_or_known_default().unwrap_or(443)
    );
    let addrs = look_up(&netloc, stop, Duration::from_secs(15), |n| {
        n.to_socket_addrs().map(|a| a.collect())
    })?;
    let agent = ureq::AgentBuilder::new()
        // the name was looked up above, where Stop reaches it
        .resolver(move |_: &str| Ok(addrs.clone()))
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .redirects(0)
        .user_agent("wilco")
        .build();
    let resp = agent
        .get(from)
        .call()
        .map_err(|e| format!("The download failed: {e}"))?;
    if resp.status() != 200 {
        return Err(format!("The download failed: {}", resp.status()));
    }
    let total = resp
        .header("Content-Length")
        .and_then(|n| n.parse::<u64>().ok());
    if total.is_some_and(|n| n > MOST_DOWNLOAD) {
        return Err(TOO_BIG.into());
    }
    let mut body = resp.into_reader().take(MOST_DOWNLOAD + 1);
    let (mut hash, mut buf, mut got) = (Sha256::new(), vec![0u8; 1 << 16], 0u64);
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(STOPPED.into());
        }
        let n = body
            .read(&mut buf)
            .map_err(|e| format!("The download broke off: {e}"))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > MOST_DOWNLOAD {
            return Err(TOO_BIG.into());
        }
        out.write_all(&buf[..n])
            .map_err(|e| format!("Could not write the browser: {e}"))?;
        hash.update(&buf[..n]);
        progress(got, total);
    }
    if stop.load(Ordering::SeqCst) {
        return Err(STOPPED.into());
    }
    if format!("{:x}", hash.finalize()) != sha256.to_ascii_lowercase() {
        return Err(FINGERPRINT.into());
    }
    out.sync_all().map_err(|e| e.to_string())
}

/// `netloc` looked up on its own thread, so a stuck resolver gives way to Stop and to `within`.
fn look_up(
    netloc: &str,
    stop: &AtomicBool,
    within: Duration,
    look: impl FnOnce(String) -> std::io::Result<Vec<SocketAddr>> + Send + 'static,
) -> Result<Vec<SocketAddr>, String> {
    let (tx, rx) = mpsc::channel();
    let n = netloc.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(look(n));
    });
    let deadline = Instant::now() + within;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(STOPPED.into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(SLOW_LOOKUP.into());
        }
        match rx.recv_timeout(left.min(Duration::from_millis(100))) {
            Ok(r) => return r.map_err(|e| format!("Could not reach Chrome for Testing: {e}")),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(SLOW_LOOKUP.into()),
        }
    }
}

/// Every `.unpack-*` left by a fetch that died; called with the part's lock held, so no other
/// fetch is unpacking. A link named like one goes, never what it points at.
fn sweep(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if !e.file_name().as_bytes().starts_with(b".unpack-") {
            continue;
        }
        let _ = match e.path().symlink_metadata() {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(e.path()),
            _ => std::fs::remove_file(e.path()),
        };
    }
}

/// Every entry a plain file or folder inside `chrome-linux64/`, or nothing is kept.
fn unzip(archive: &mut File, into: &Path, stop: &AtomicBool) -> Result<(), String> {
    let broken = |e: zip::result::ZipError| format!("The download is not a whole archive: {e}");
    let mut z = zip::ZipArchive::new(archive).map_err(broken)?;
    if z.len() > MOST_ENTRIES {
        return Err(TOO_BIG.into());
    }
    let mut written = 0u64;
    for i in 0..z.len() {
        if stop.load(Ordering::SeqCst) {
            return Err(STOPPED.into());
        }
        let mut f = z.by_index(i).map_err(broken)?;
        let rel = Path::new(OsStr::from_bytes(f.name_raw())).to_path_buf();
        let mut parts = rel.components();
        let inside = parts.next() == Some(Component::Normal(OsStr::new("chrome-linux64")))
            && rel.components().all(|c| matches!(c, Component::Normal(_)));
        let kind = f.unix_mode().unwrap_or(0) & libc::S_IFMT;
        let plain = f.is_dir() || (f.is_file() && (kind == 0 || kind == libc::S_IFREG));
        if !inside || !plain {
            return Err(OUTSIDE.into());
        }
        let out = into.join(&rel);
        let unpacked = |e: std::io::Error| format!("Could not unpack the browser: {e}");
        if f.is_dir() {
            std::fs::create_dir_all(&out).map_err(unpacked)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(unpacked)?;
        }
        // run permission as the archive gives it, nothing more (no setuid, nobody else writes)
        let mode = f.unix_mode().map_or(0o644, |m| m & 0o755);
        let mut w = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&out)
            .map_err(unpacked)?;
        let left = MOST_UNPACKED - written;
        let n = std::io::copy(&mut (&mut f).take(left + 1), &mut w).map_err(unpacked)?;
        written += n;
        if written > MOST_UNPACKED {
            return Err(TOO_BIG.into());
        }
    }
    Ok(())
}

/// Moves `from` to `to` in one step, never over anything already at `to`.
fn place(from: &Path, to: &Path) -> Result<(), String> {
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap_or_default();
    let (a, b) = (c(from), c(to));
    // SAFETY: two NUL-ended paths that live across the call
    let moved = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    match moved {
        0 => Ok(()),
        _ => match std::io::Error::last_os_error() {
            e if e.kind() == std::io::ErrorKind::AlreadyExists => Err(THERE.into()),
            e => Err(format!("Could not put the browser in place: {e}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;

    const FINGERPRINT: &str =
        "The download did not match the fingerprint kept in Wilco, so Wilco deleted it.";
    const OUTSIDE: &str =
        "The download held a file that would land outside its folder, so Wilco deleted it.";

    #[test]
    fn on_arm_linux_the_browser_line_says_how_to_install_chromium() {
        assert!(get_offered("x86_64") && !get_offered("aarch64"));
        assert_eq!(
            no_browser_line("aarch64", Some("sudo apt install chromium".into())),
            "Install Chromium from your package manager: sudo apt install chromium"
        );
        assert_eq!(
            no_browser_line("aarch64", None),
            "Install Chromium from your package manager."
        );
        assert_eq!(no_browser_line("x86_64", None), NEEDS_BROWSER);
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let plain = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
        for (name, body) in entries {
            z.start_file(*name, plain).unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    fn browser_zip() -> Vec<u8> {
        zip_of(&[
            ("chrome-linux64/chrome", b"#!/bin/false\n"),
            ("chrome-linux64/libEGL.so", &[7u8; 200_000]),
        ])
    }

    fn sha(b: &[u8]) -> String {
        format!("{:x}", Sha256::digest(b))
    }

    /// Serves `body` from 127.0.0.1 to every request; the address of the zip.
    fn serve(body: Vec<u8>) -> String {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        std::thread::spawn(move || {
            for rq in server.incoming_requests() {
                let _ = rq.respond(tiny_http::Response::from_data(body.clone()));
            }
        });
        format!("http://127.0.0.1:{port}/linux64/chrome-linux64.zip")
    }

    /// What is in `<root>/browser`, names only, sorted.
    fn left(root: &Path) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(root.join("browser"))
            .map(|d| {
                d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        all.sort();
        all
    }

    fn quiet(_: u64, _: Option<u64>) {}

    #[test]
    fn a_good_download_unpacks() {
        let root = tempfile::tempdir().unwrap();
        let body = browser_zip();
        let from = serve(body.clone());
        let mut seen = Vec::new();
        let chrome = fetch(
            root.path(),
            &from,
            &sha(&body),
            &AtomicBool::new(false),
            &mut |d, t| seen.push((d, t)),
        )
        .unwrap();
        assert_eq!(chrome, root.path().join("browser/chrome-linux64/chrome"));
        let mode = std::fs::metadata(&chrome).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "made runnable");
        assert_eq!(std::fs::read(&chrome).unwrap(), b"#!/bin/false\n");
        assert_eq!(
            left(root.path()),
            ["chrome-linux64"],
            "no part, no unpack folder"
        );
        let n = body.len() as u64;
        assert_eq!(seen.last(), Some(&(n, Some(n))));
    }

    #[test]
    fn a_wrong_fingerprint_is_refused_and_removed() {
        let root = tempfile::tempdir().unwrap();
        let from = serve(browser_zip());
        let other = sha(b"another archive");
        let said = fetch(
            root.path(),
            &from,
            &other,
            &AtomicBool::new(false),
            &mut quiet,
        );
        assert_eq!(said, Err(FINGERPRINT.into()));
        assert_eq!(left(root.path()), Vec::<String>::new());
    }

    #[test]
    fn an_existing_browser_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let there = root.path().join("browser/chrome-linux64");
        std::fs::create_dir_all(&there).unwrap();
        std::fs::write(there.join("chrome"), "the one already there").unwrap();
        let body = browser_zip();
        let from = serve(body.clone());
        let said = fetch(
            root.path(),
            &from,
            &sha(&body),
            &AtomicBool::new(false),
            &mut quiet,
        );
        assert_eq!(
            said,
            Err("A browser is already there. Wilco does not replace it.".into())
        );
        assert_eq!(
            std::fs::read_to_string(there.join("chrome")).unwrap(),
            "the one already there"
        );
        assert_eq!(left(root.path()), ["chrome-linux64"]);
    }

    #[test]
    fn a_browser_that_arrives_while_unpacking_is_kept() {
        // the move into place never lands over a folder, even an empty one made a moment before
        let root = tempfile::tempdir().unwrap();
        let unpacked = root.path().join("unpacked");
        std::fs::create_dir_all(unpacked.join("chrome-linux64")).unwrap();
        std::fs::write(unpacked.join("chrome-linux64/chrome"), "new").unwrap();
        let there = root.path().join("chrome-linux64");
        std::fs::create_dir(&there).unwrap();
        assert_eq!(
            place(&unpacked.join("chrome-linux64"), &there),
            Err("A browser is already there. Wilco does not replace it.".into())
        );
        assert_eq!(std::fs::read_dir(&there).unwrap().count(), 0);
    }

    #[test]
    fn stop_removes_the_part() {
        let root = tempfile::tempdir().unwrap();
        let body = browser_zip();
        let from = serve(body.clone());
        let stop = AtomicBool::new(false);
        let said = fetch(root.path(), &from, &sha(&body), &stop, &mut |_, _| {
            stop.store(true, Ordering::SeqCst)
        });
        assert_eq!(said, Err("Stopped.".into()));
        assert_eq!(left(root.path()), Vec::<String>::new());
    }

    #[test]
    fn zip_entries_cannot_leave_the_folder() {
        let chrome: (&str, &[u8]) = ("chrome-linux64/chrome", b"x");
        let bad: [Vec<u8>; 5] = [
            zip_of(&[chrome, ("../evil", b"x")]),
            zip_of(&[chrome, ("/tmp/evil", b"x")]),
            zip_of(&[chrome, ("chrome-linux64/../../evil", b"x")]),
            zip_of(&[chrome, ("beside/evil", b"x")]),
            {
                let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
                let o = zip::write::SimpleFileOptions::default();
                z.start_file("chrome-linux64/chrome", o).unwrap();
                z.write_all(b"x").unwrap();
                z.add_symlink("chrome-linux64/lib.so", "/etc/passwd", o)
                    .unwrap();
                z.finish().unwrap().into_inner()
            },
        ];
        for body in bad {
            let root = tempfile::tempdir().unwrap();
            let from = serve(body.clone());
            let said = fetch(
                root.path(),
                &from,
                &sha(&body),
                &AtomicBool::new(false),
                &mut quiet,
            );
            assert_eq!(said, Err(OUTSIDE.into()));
            assert_eq!(left(root.path()), Vec::<String>::new());
            assert!(!root.path().join("evil").exists());
        }
    }

    #[test]
    fn an_archive_without_the_browser_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let body = zip_of(&[("chrome-linux64/chrome-wrapper", b"x")]);
        let from = serve(body.clone());
        let said = fetch(
            root.path(),
            &from,
            &sha(&body),
            &AtomicBool::new(false),
            &mut quiet,
        );
        assert_eq!(
            said,
            Err("The download did not hold the browser where Wilco expects it, so Wilco deleted it.".into())
        );
        assert_eq!(left(root.path()), Vec::<String>::new());
    }

    #[test]
    fn only_chrome_for_testings_own_address() {
        let root = tempfile::tempdir().unwrap();
        for from in [
            "http://storage.googleapis.com/chrome-for-testing-public/1/linux64/chrome-linux64.zip",
            "https://storage.googleapis.com.evil.test/chrome-for-testing-public/1/linux64/chrome-linux64.zip",
            "https://evil.test/chrome-for-testing-public/1/linux64/chrome-linux64.zip",
            "https://user@storage.googleapis.com/chrome-for-testing-public/1/linux64/chrome-linux64.zip",
            "https://storage.googleapis.com:444/chrome-for-testing-public/1/linux64/chrome-linux64.zip",
            "https://storage.googleapis.com/other-bucket/1/linux64/chrome-linux64.zip",
            "http://127.0.0.2:80/linux64/chrome-linux64.zip",
        ] {
            let said = fetch(root.path(), from, PIN_SHA256, &AtomicBool::new(false), &mut quiet);
            assert_eq!(
                said,
                Err("Wilco gets the browser only from Chrome for Testing's own address.".into()),
                "{from}"
            );
        }
        assert!(allowed(&url(PIN)));
    }

    #[test]
    fn an_installed_browser_means_nothing_is_fetched() {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("brave"), "").unwrap();
        std::fs::set_permissions(bin.join("brave"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let said = get_in(
            bin.as_os_str(),
            &t.path().join("data"),
            &AtomicBool::new(false),
            &mut quiet,
        );
        assert_eq!(
            said,
            Err("A browser is installed already, and the crew uses it.".into())
        );
        assert!(!t.path().join("data").exists());
    }

    #[test]
    fn stale_unpack_folders_are_swept() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("browser");
        std::fs::create_dir_all(dir.join(".unpack-old/chrome-linux64")).unwrap();
        std::fs::write(dir.join(".unpack-old/chrome-linux64/chrome"), "x").unwrap();
        // a link named like one goes, never what it points at
        let elsewhere = root.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep"), "keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join(".unpack-link")).unwrap();
        let body = browser_zip();
        let from = serve(body.clone());
        fetch(
            root.path(),
            &from,
            &sha(&body),
            &AtomicBool::new(false),
            &mut quiet,
        )
        .unwrap();
        assert_eq!(left(root.path()), ["chrome-linux64"]);
        assert_eq!(
            std::fs::read_to_string(elsewhere.join("keep")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn a_stuck_lookup_gives_way_to_stop() {
        let stop = AtomicBool::new(false);
        let started = std::time::Instant::now();
        let said = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                stop.store(true, Ordering::SeqCst);
            });
            look_up("stuck.test:443", &stop, Duration::from_secs(30), |_| {
                std::thread::sleep(Duration::from_secs(60));
                Ok(vec![])
            })
        });
        assert_eq!(said, Err("Stopped.".into()));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_stuck_lookup_gives_up_at_its_deadline() {
        let started = std::time::Instant::now();
        let said = look_up(
            "stuck.test:443",
            &AtomicBool::new(false),
            Duration::from_millis(300),
            |_| {
                std::thread::sleep(Duration::from_secs(60));
                Ok(vec![])
            },
        );
        assert_eq!(
            said,
            Err("Could not reach Chrome for Testing: the name lookup took too long. Check the network and try again.".into())
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn the_pin_is_a_version_and_a_sha256() {
        let parts: Vec<&str> = PIN.split('.').collect();
        assert_eq!(parts.len(), 4, "{PIN}");
        assert!(parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
        assert_eq!(PIN_SHA256.len(), 64);
        assert!(PIN_SHA256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(
            url(PIN),
            format!("https://storage.googleapis.com/chrome-for-testing-public/{PIN}/linux64/chrome-linux64.zip")
        );
    }
}
