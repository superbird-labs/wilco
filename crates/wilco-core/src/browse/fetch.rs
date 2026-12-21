//! Chrome for Testing, only for a computer with no Chromium-family browser, and only after the
//! person says yes: one pinned version from Google's own address, checked against a fingerprint
//! kept here, unpacked into Wilco's own folder and moved into place whole, never over a browser
//! already there. Nothing from the archive is run but its browser, by `launch`.
use super::launch;
use crate::platform::{Arch, Os, Target};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The stable Chrome for Testing when this was built (2026-12-19).
pub const PIN: &str = "159.0.8154.112";
/// sha256 of that version's `chrome-linux64.zip`, from a download made by hand (its MD5 matched
/// the one Google's storage keeps for it).
pub const PIN_SHA256: &str = "6b10f4a9d82f26bff4c2ad4884f3ff955245de7cd8c9ec0745eee485fdd2f4eb";
/// The same for `chrome-mac-arm64.zip` (2026-12-20).
const PIN_SHA256_MAC: &str = "5e17989f49537c43cc79c976d395f59fdae24d3e5c819922fd7ead662d9ad743";
/// The same for `chrome-win64.zip` (2026-12-20).
const PIN_SHA256_WIN: &str = "15213afbf51b58d415731ad42d53fac7e2151b534c4325c2b14c5899e9ca9f31";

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

/// Whether Chrome for Testing has a build for `t` (none for Linux on ARM).
pub fn get_offered(t: Target) -> bool {
    cft(t).is_some()
}

/// Why the crew has no browser and what to do: Get one where it is offered, else install Chromium.
pub fn no_browser_line(t: Target, install: Option<String>) -> String {
    match (get_offered(t), install) {
        (true, _) => NEEDS_BROWSER.into(),
        (false, Some(c)) => format!("{}: {c}", INSTALL_CHROMIUM.trim_end_matches('.')),
        (false, None) => INSTALL_CHROMIUM.into(),
    }
}

/// Chrome for Testing for `t`: its platform name, the zip's top folder and the pinned zip's
/// sha256. None where Google makes none (Linux on ARM).
pub fn cft(t: Target) -> Option<(&'static str, &'static str, &'static str)> {
    match (t.os, t.arch) {
        (Os::Linux, Arch::X86_64) => Some(("linux64", "chrome-linux64", PIN_SHA256)),
        (Os::Macos, Arch::Aarch64) => Some(("mac-arm64", "chrome-mac-arm64", PIN_SHA256_MAC)),
        (Os::Windows, Arch::X86_64) => Some(("win64", "chrome-win64", PIN_SHA256_WIN)),
        _ => None,
    }
}

/// The zip of `version` for `t`, at Chrome for Testing's own address.
pub fn url_on(t: Target, version: &str) -> Option<String> {
    let (platform, folder, _) = cft(t)?;
    Some(format!("{HOME}{version}/{platform}/{folder}.zip"))
}

/// The pinned browser, only when no Chromium-family browser is installed. Called only after the
/// person said yes on the consent screen.
pub fn get(
    data_root: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    get_in(launch::find(data_root), data_root, stop, progress)
}

/// `found`: the browser `launch` finds now.
fn get_in(
    found: Option<PathBuf>,
    data_root: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    // the one Wilco fetched before is not an installed one: fetch says it is there
    if found.is_some_and(|b| !b.starts_with(data_root)) {
        return Err("A browser is installed already, and the crew uses it.".into());
    }
    let t = Target::HERE;
    let (from, (_, _, sha256)) = url_on(t, PIN)
        .zip(cft(t))
        .ok_or("There is no Chrome for Testing for this computer.")?;
    fetch(t, data_root, &from, sha256, stop, progress)
}

/// Chrome for Testing's own address for `t`'s zip, over HTTPS; nothing else.
fn allowed(t: Target, from: &str) -> bool {
    let Some((platform, folder, _)) = cft(t) else {
        return false;
    };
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
        && from.ends_with(&format!("/{platform}/{folder}.zip"))
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && u.query().is_none()
        && u.fragment().is_none()
        && !from[HOME.len()..].contains("..")
}

/// Downloads `from` into `<data_root>/browser/.part`, checks it against `sha256`, unpacks it
/// beside it and moves `t`'s folder (`chrome-linux64`, ...) into place whole. Returns the
/// browser's own program in it.
pub fn fetch(
    t: Target,
    data_root: &Path,
    from: &str,
    sha256: &str,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    if !allowed(t, from) {
        return Err("Wilco gets the browser only from Chrome for Testing's own address.".into());
    }
    let (Some((_, folder, _)), Some(exe)) = (cft(t), launch::fetched_browser(t, Path::new("")))
    else {
        return Err("There is no Chrome for Testing for this computer.".into());
    };
    let dir = data_root.join("browser");
    let home = dir.join(folder);
    if home.symlink_metadata().is_ok() {
        return Err(THERE.into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    let part = dir.join(".part");
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    let mut out = o
        .open(&part)
        .map_err(|e| format!("Could not write {}: {e}", part.display()))?;
    if out.try_lock().is_err() {
        return Err("Wilco is getting the browser already.".into());
    }
    sweep(&dir);
    let done = download(&mut out, from, sha256, stop, progress).and_then(|_| {
        let unpack = tempfile::Builder::new()
            .prefix(".unpack-")
            .tempdir_in(&dir)
            .map_err(|e| format!("Could not unpack the browser: {e}"))?;
        unzip(&mut out, folder, unpack.path(), stop)?;
        // `exe` is `browser/<folder>/...`: the same inside the unpack folder
        let chrome = unpack
            .path()
            .join(exe.strip_prefix("browser").unwrap_or(&exe));
        if !chrome.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(NO_BROWSER.to_string());
        }
        crate::platform::fs::set_runnable(&chrome, Some(0o755))
            .map_err(|e| format!("Could not unpack the browser: {e}"))?;
        place(&unpack.path().join(folder), &home)
    });
    // the part goes whatever happened: a no, a stop, or the browser now in place
    let _ = std::fs::remove_file(&part);
    done.map(|_| data_root.join(&exe))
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
        if !e.file_name().to_string_lossy().starts_with(".unpack-") {
            continue;
        }
        let _ = match e.path().symlink_metadata() {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(e.path()),
            _ => std::fs::remove_file(e.path()),
        };
    }
}

/// Every entry a plain file or folder inside `folder/`, or a link that stays inside it (a Mac
/// app's frameworks hold them), or nothing is kept.
fn unzip(archive: &mut File, folder: &str, into: &Path, stop: &AtomicBool) -> Result<(), String> {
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
        let rel = path_of(f.name_raw());
        let mut parts = rel.components();
        let inside = parts.next() == Some(Component::Normal(OsStr::new(folder)))
            && rel.components().all(|c| matches!(c, Component::Normal(_)));
        // the archive's unix file kind: S_IFMT, S_IFLNK, S_IFREG
        let kind = f.unix_mode().unwrap_or(0) & 0o170000;
        let link = kind == 0o120000;
        let plain = f.is_dir() || (f.is_file() && (kind == 0 || kind == 0o100000));
        if !inside || !(plain || link) {
            return Err(OUTSIDE.into());
        }
        let out = into.join(&rel);
        // nothing is written through a link: where it leads is not where the zip says
        if through_a_link(into, &rel) {
            return Err(OUTSIDE.into());
        }
        let unpacked = |e: std::io::Error| format!("Could not unpack the browser: {e}");
        if link {
            let mut to = Vec::new();
            (&mut f).take(4096).read_to_end(&mut to).map_err(unpacked)?;
            let to = path_of(&to);
            if !link_stays_inside(&rel, &to) {
                return Err(OUTSIDE.into());
            }
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(unpacked)?;
            }
            #[cfg(unix)]
            std::os::unix::fs::symlink(&to, &out).map_err(unpacked)?;
            // Windows' zip holds none, and a link there needs rights the person may lack
            #[cfg(windows)]
            return Err(OUTSIDE.into());
            #[cfg(unix)]
            continue;
        }
        if f.is_dir() {
            std::fs::create_dir_all(&out).map_err(unpacked)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(unpacked)?;
        }
        // run permission as the archive gives it, nothing more (no setuid, nobody else writes)
        let mut w = OpenOptions::new();
        w.write(true).create_new(true);
        #[cfg(unix)]
        w.mode(f.unix_mode().map_or(0o644, |m| m & 0o755));
        let mut w = w.open(&out).map_err(unpacked)?;
        let left = MOST_UNPACKED - written;
        let n = std::io::copy(&mut (&mut f).take(left + 1), &mut w).map_err(unpacked)?;
        written += n;
        if written > MOST_UNPACKED {
            return Err(TOO_BIG.into());
        }
    }
    Ok(())
}

/// A zip entry's name as a path: its bytes on unix, as Linux always read them; UTF-8 elsewhere.
fn path_of(name: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(name))
    }
    #[cfg(windows)]
    {
        PathBuf::from(String::from_utf8_lossy(name).into_owned())
    }
}

/// A link at `rel` (inside the zip's top folder) to `to`: relative, its `..` only at the start
/// and no more of them than the folders between the link and the top folder. A `..` after a
/// name could pass through a link, whose words say nothing of where it leads.
fn link_stays_inside(rel: &Path, to: &Path) -> bool {
    let room = rel.components().count() as i64 - 2; // folders between the link and the top
    let mut ups = 0;
    let mut named = false;
    for c in to.components() {
        match c {
            Component::ParentDir if !named => ups += 1,
            Component::Normal(_) => named = true,
            Component::CurDir => {}
            _ => return false,
        }
    }
    ups <= room
}

/// Some folder on the way to `rel` under `into` is a link.
fn through_a_link(into: &Path, rel: &Path) -> bool {
    let mut at = into.to_path_buf();
    let parents = rel.parent().unwrap_or(Path::new(""));
    parents.components().any(|c| {
        at.push(c);
        at.symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
    })
}

/// Moves `from` to `to` in one step, never over anything already at `to`.
fn place(from: &Path, to: &Path) -> Result<(), String> {
    crate::platform::fs::rename_no_replace(from, to).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => THERE.into(),
        _ => format!("Could not put the browser in place: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;

    const LINUX: Target = Target {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    const MAC: Target = Target {
        os: Os::Macos,
        arch: Arch::Aarch64,
    };
    const WIN: Target = Target {
        os: Os::Windows,
        arch: Arch::X86_64,
    };
    const ARM: Target = Target {
        os: Os::Linux,
        arch: Arch::Aarch64,
    };

    const FINGERPRINT: &str =
        "The download did not match the fingerprint kept in Wilco, so Wilco deleted it.";
    const OUTSIDE: &str =
        "The download held a file that would land outside its folder, so Wilco deleted it.";

    #[test]
    fn on_arm_linux_the_browser_line_says_how_to_install_chromium() {
        assert!(get_offered(LINUX) && get_offered(MAC) && get_offered(WIN) && !get_offered(ARM));
        assert_eq!(
            no_browser_line(ARM, Some("sudo apt install chromium".into())),
            "Install Chromium from your package manager: sudo apt install chromium"
        );
        assert_eq!(
            no_browser_line(ARM, None),
            "Install Chromium from your package manager."
        );
        assert_eq!(no_browser_line(LINUX, None), NEEDS_BROWSER);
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
            LINUX,
            root.path(),
            &from,
            &sha(&body),
            &AtomicBool::new(false),
            &mut |d, t| seen.push((d, t)),
        )
        .unwrap();
        assert_eq!(chrome, root.path().join("browser/chrome-linux64/chrome"));
        #[cfg(unix)]
        {
            let mode = std::fs::metadata(&chrome).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "made runnable");
        }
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
            LINUX,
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
            LINUX,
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
        let said = fetch(
            LINUX,
            root.path(),
            &from,
            &sha(&body),
            &stop,
            &mut |_, _| stop.store(true, Ordering::SeqCst),
        );
        assert_eq!(said, Err("Stopped.".into()));
        assert_eq!(left(root.path()), Vec::<String>::new());
    }

    #[test]
    fn chrome_for_testing_per_platform() {
        assert_eq!(
            url_on(MAC, "159.0.8154.112").unwrap(),
            "https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.112/mac-arm64/chrome-mac-arm64.zip"
        );
        assert_eq!(
            url_on(WIN, "159.0.8154.112").unwrap(),
            "https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.112/win64/chrome-win64.zip"
        );
        assert_eq!(
            url_on(LINUX, "159.0.8154.112").unwrap(),
            "https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.112/linux64/chrome-linux64.zip"
        );
        assert_eq!(url_on(ARM, "159.0.8154.112"), None);
        for t in [LINUX, MAC, WIN] {
            let sha = cft(t).unwrap().2;
            assert_eq!(sha.len(), 64);
            assert!(sha.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert_eq!(cft(LINUX).unwrap().2, PIN_SHA256);
    }

    #[cfg(unix)]
    /// A zip of a Mac app: its frameworks hold links such as Versions/Current -> A.
    fn app_zip(link_to: &str) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        let app = "chrome-mac-arm64/Google Chrome for Testing.app/Contents";
        z.start_file(format!("{app}/MacOS/Google Chrome for Testing"), o)
            .unwrap();
        z.write_all(b"#!/bin/false\n").unwrap();
        z.start_file(format!("{app}/Frameworks/F.framework/Versions/A/F"), o)
            .unwrap();
        z.write_all(b"lib").unwrap();
        z.add_symlink(
            format!("{app}/Frameworks/F.framework/Versions/Current"),
            link_to,
            o,
        )
        .unwrap();
        z.finish().unwrap().into_inner()
    }

    #[cfg(unix)]
    fn serve_as(body: Vec<u8>, tail: &str) -> String {
        serve(body).replace("/linux64/chrome-linux64.zip", tail)
    }

    #[cfg(unix)]
    #[test]
    fn a_zip_symlink_inside_the_app_is_kept_and_one_pointing_out_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let body = app_zip("A");
        let from = serve_as(body.clone(), "/mac-arm64/chrome-mac-arm64.zip");
        let got = fetch(
            MAC,
            root.path(),
            &from,
            &sha(&body),
            &AtomicBool::new(false),
            &mut quiet,
        )
        .unwrap();
        assert_eq!(Some(got), launch::fetched_browser(MAC, root.path()));
        let current = root.path().join(
            "browser/chrome-mac-arm64/Google Chrome for Testing.app/Contents/Frameworks/F.framework/Versions/Current",
        );
        assert_eq!(std::fs::read_link(&current).unwrap(), Path::new("A"));
        assert_eq!(std::fs::read(current.join("F")).unwrap(), b"lib");
        // words that seem to come back inside: b -> ../../c, then a -> b/../../.. leaves the folder
        for links in [
            &[("q/b", "../../c"), ("q/a", "b/../../..")][..],
            &[("x", "y/../../..")][..],
        ] {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let o = zip::write::SimpleFileOptions::default();
            for (at, to) in links {
                z.add_symlink(format!("chrome-mac-arm64/p/{at}"), *to, o)
                    .unwrap();
            }
            let body = z.finish().unwrap().into_inner();
            let root2 = tempfile::tempdir().unwrap();
            let from = serve_as(body.clone(), "/mac-arm64/chrome-mac-arm64.zip");
            let said = fetch(
                MAC,
                root2.path(),
                &from,
                &sha(&body),
                &AtomicBool::new(false),
                &mut quiet,
            );
            assert_eq!(said, Err(OUTSIDE.into()), "{links:?}");
        }
        // a link that stays inside, then an entry written through it
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        z.add_directory("chrome-mac-arm64/sub", o).unwrap();
        z.add_symlink("chrome-mac-arm64/l", "sub", o).unwrap();
        z.start_file("chrome-mac-arm64/l/evil", o).unwrap();
        z.write_all(b"x").unwrap();
        let body = z.finish().unwrap().into_inner();
        let root2 = tempfile::tempdir().unwrap();
        let from = serve_as(body.clone(), "/mac-arm64/chrome-mac-arm64.zip");
        let said = fetch(
            MAC,
            root2.path(),
            &from,
            &sha(&body),
            &AtomicBool::new(false),
            &mut quiet,
        );
        assert_eq!(said, Err(OUTSIDE.into()), "written through an inside link");
        assert!(!root2
            .path()
            .join("browser/chrome-mac-arm64/sub/evil")
            .exists());
        // a link that leaves, and then an entry written through it
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        z.add_symlink("chrome-mac-arm64/up", "..", o).unwrap();
        z.add_symlink("chrome-mac-arm64/x/l", "../up", o).unwrap();
        z.start_file("chrome-mac-arm64/up/evil", o).unwrap();
        z.write_all(b"x").unwrap();
        let body = z.finish().unwrap().into_inner();
        let root2 = tempfile::tempdir().unwrap();
        let from = serve_as(body.clone(), "/mac-arm64/chrome-mac-arm64.zip");
        let said = fetch(
            MAC,
            root2.path(),
            &from,
            &sha(&body),
            &AtomicBool::new(false),
            &mut quiet,
        );
        assert_eq!(said, Err(OUTSIDE.into()), "a link to the folder above");
        for out in [
            "../../../../../../../../etc",
            "/etc",
            "../../../../../../../../..",
        ] {
            let root = tempfile::tempdir().unwrap();
            let body = app_zip(out);
            let from = serve_as(body.clone(), "/mac-arm64/chrome-mac-arm64.zip");
            let said = fetch(
                MAC,
                root.path(),
                &from,
                &sha(&body),
                &AtomicBool::new(false),
                &mut quiet,
            );
            assert_eq!(said, Err(OUTSIDE.into()), "{out}");
            assert_eq!(left(root.path()), Vec::<String>::new());
        }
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
                LINUX,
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
            LINUX,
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
            let said = fetch(LINUX, root.path(), from, PIN_SHA256, &AtomicBool::new(false), &mut quiet);
            assert_eq!(
                said,
                Err("Wilco gets the browser only from Chrome for Testing's own address.".into()),
                "{from}"
            );
        }
        for t in [LINUX, MAC, WIN] {
            assert!(allowed(t, &url_on(t, PIN).unwrap()));
        }
        // each machine takes only its own zip
        assert!(!allowed(LINUX, &url_on(MAC, PIN).unwrap()));
        assert!(!allowed(MAC, &url_on(WIN, PIN).unwrap()));
        assert!(!allowed(ARM, &url_on(LINUX, PIN).unwrap()));
    }

    #[test]
    fn an_installed_browser_means_nothing_is_fetched() {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("brave"), "").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(bin.join("brave"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let said = get_in(
            launch::find_in(bin.as_os_str(), &t.path().join("data")),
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

    #[cfg(unix)]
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
            LINUX,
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
            url_on(LINUX, PIN).unwrap(),
            format!("https://storage.googleapis.com/chrome-for-testing-public/{PIN}/linux64/chrome-linux64.zip")
        );
    }
}
