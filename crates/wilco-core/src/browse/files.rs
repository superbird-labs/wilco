//! Downloads and uploads: where a download goes, what it may be called, its caps, and what an
//! upload may be. Wilco never opens or runs a downloaded file, and the model never sees a path.
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::cdp::{Cdp, Listen};
use super::snapshot;
use crate::docs;
use serde_json::json;
use std::sync::{Arc, Mutex};

/// Most bytes one download may have.
pub const MOST_FILE: u64 = 200 << 20;
/// Most bytes one job may download.
pub const MOST_JOB: u64 = 1 << 30;
/// Most downloads one job may start; also bounds what `Budget` keeps.
pub const MOST_DOWNLOADS: usize = 50;
/// Most files one upload may take.
pub const MOST_UPLOADS: usize = 10;
/// Most bytes one uploaded file may have.
pub const MOST_UPLOAD: u64 = 50 << 20;

/// `<downloads>/Wilco/<date> <job>`: the job's words cleaned, one folder level, at most 40
/// characters.
pub fn folder(downloads: &Path, date: &str, job: &str) -> PathBuf {
    let job = snapshot::clean(job).replace(['/', '\\'], " ");
    let job: String = job
        .trim_start_matches(['.', '-', ' '])
        .chars()
        .take(40)
        .collect();
    let job = job.trim();
    let name = if job.is_empty() {
        date.to_string()
    } else {
        format!("{date} {job}")
    };
    downloads.join("Wilco").join(name)
}

/// Today, local time, as `2026-12-19`: the date in a job's downloads folder.
pub fn today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let t = crate::platform::fs::local_time(now);
    format!("{}-{:02}-{:02}", t.year, t.month, t.day)
}

/// The person's Downloads folder, where saved downloads go (under `Wilco/`).
pub fn downloads_dir() -> PathBuf {
    dirs::download_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Downloads"))
}

/// The extension worth keeping when a name is cut or numbered, with its dot.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 16 => name.split_at(i),
        _ => (name, ""),
    }
}

/// A file name from the page made safe: cleaned like page words, only its last part, no
/// leading dots or dashes, at most 120 bytes keeping the extension; nothing left is `download`.
pub fn clean(name: &str) -> String {
    const MOST: usize = 120;
    // cleaned first: NFKC turns a fullwidth slash into a real one
    let s = snapshot::clean(name);
    let last = s.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut s = last
        .trim_start_matches(|c: char| c == '.' || c == '-' || c.is_whitespace())
        .trim_end()
        .to_string();
    if s.len() > MOST {
        let (stem, ext) = split(&s);
        let mut end = MOST - ext.len();
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        s = format!("{}{ext}", stem[..end].trim_end());
    }
    if s.is_empty() {
        "download".into()
    } else {
        s
    }
}

fn too_big() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, FILE)
}

/// Moves a finished download into `dir` under its cleaned name, numbered `name (2).ext` …
/// when taken. Never overwrites or writes through a link, never makes it executable.
///
/// `create_dir_all` follows links in the folders on the way to `dir`: those are in the person's
/// own ~/Downloads, theirs to make, and lead where they chose. The file itself is never written
/// through a link.
pub fn place(from: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    use std::io::Read;
    let src = crate::platform::fs::open_no_follow(from)?;
    if src.metadata()?.len() > MOST_FILE {
        return Err(too_big());
    }
    fs::create_dir_all(dir)?;
    let name = clean(name);
    let (stem, ext) = split(&name);
    for n in 1..=1000 {
        let path = match n {
            1 => dir.join(&name),
            n => dir.join(format!("{stem} ({n}){ext}")),
        };
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o644);
        let mut out = match o.open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let copied = io::copy(&mut (&src).take(MOST_FILE + 1), &mut out)
            .and_then(|n| {
                if n > MOST_FILE {
                    Err(too_big())
                } else {
                    Ok(())
                }
            })
            .and_then(|_| out.sync_all());
        if let Err(e) = copied {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        if let Ok(d) = fs::File::open(dir) {
            let _ = d.sync_all();
        }
        mark_from_web(&path);
        // the part sits in the job's private folder, which goes when the job ends
        let _ = fs::remove_file(from);
        return Ok(path);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "That folder already has 1,000 files of this name.",
    ))
}

/// Marks `path` as come from the web, as a browser marks its downloads: Gatekeeper (macOS) or
/// SmartScreen (Windows) then checks an app or program before it first opens. Best effort: a
/// disk that keeps no such mark (FAT, exFAT) still gets the file.
fn mark_from_web(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        // flags;time;agent;event: 0083 is "downloaded, check before opening", as Safari writes
        let mark = format!("0083;{secs:08x};Wilco;");
        let Ok(p) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return;
        };
        // SAFETY: both strings are NUL-terminated and mark outlives the call
        unsafe {
            mac_xattr::setxattr(
                p.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                mark.as_ptr().cast(),
                mark.len(),
                0,
                mac_xattr::XATTR_NOFOLLOW,
            );
        }
    }
    #[cfg(windows)]
    {
        let mut zone = path.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        let _ = fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(target_os = "linux")]
    let _ = path;
}

/// macOS's xattr calls, declared as Apple's headers give them (they take a position and
/// options Linux's do not).
#[cfg(target_os = "macos")]
mod mac_xattr {
    use std::ffi::{c_char, c_int, c_void};
    pub const XATTR_NOFOLLOW: c_int = 0x0001;
    extern "C" {
        pub fn setxattr(
            path: *const c_char,
            name: *const c_char,
            value: *const c_void,
            size: usize,
            position: u32,
            options: c_int,
        ) -> c_int;
        #[cfg(test)]
        pub fn getxattr(
            path: *const c_char,
            name: *const c_char,
            value: *mut c_void,
            size: usize,
            position: u32,
            options: c_int,
        ) -> isize;
    }
}

const FILE: &str = "Over 200 MB, so Wilco cancelled it.";

/// What a job has downloaded, by download guid, from `Browser.downloadProgress`.
#[derive(Default)]
pub struct Budget {
    received: HashMap<String, u64>,
}

impl Budget {
    /// `received` is that download's bytes so far. Refused bytes still count: they came in.
    pub fn check(&mut self, guid: &str, received: u64) -> Result<(), &'static str> {
        if !self.received.contains_key(guid) && self.received.len() >= MOST_DOWNLOADS {
            return Err("This job has downloaded 50 files, so Wilco cancelled it.");
        }
        let r = self.received.entry(guid.to_string()).or_default();
        *r = (*r).max(received);
        if received > MOST_FILE {
            return Err(FILE);
        }
        if self.received.values().sum::<u64>() > MOST_JOB {
            return Err("This job has downloaded 1 GB, so Wilco cancelled it.");
        }
        Ok(())
    }
}

/// Under /proc, /sys or /dev, links followed: the kernel's files, never the person's.
fn system(p: &Path) -> bool {
    let real = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    ["/proc", "/sys", "/dev"]
        .iter()
        .any(|d| real.starts_with(d))
}

/// The files the person picked for an upload: at most 10, each a plain file (never a link) of
/// at most 50 MB.
pub fn uploads_ok(paths: &[PathBuf]) -> Result<(), String> {
    if paths.len() > MOST_UPLOADS {
        return Err("Pick at most 10 files.".into());
    }
    for p in paths {
        let name = docs::clean_name(&p.file_name().unwrap_or_default().to_string_lossy());
        match fs::symlink_metadata(p) {
            // what the kernel shows as files is not the person's to send
            Ok(m) if m.is_file() && p.is_absolute() && !system(p) => {
                if m.len() > MOST_UPLOAD {
                    return Err(format!("{name} is over 50 MB."));
                }
            }
            _ => return Err(format!("{name} is not a file.")),
        }
    }
    Ok(())
}

/// The person's cache folder, on disk: where a download waits until the person says. Never the
/// runtime folder, which is memory.
pub fn cache_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".cache"))
}

/// Part folders a crashed Wilco left: untouched for a day. A live browser's folder is younger:
/// the crew's browser closes after ten minutes without a job.
fn sweep(base: &Path) {
    const DAY: std::time::Duration = std::time::Duration::from_secs(86_400);
    for e in fs::read_dir(base).into_iter().flatten().flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > DAY));
        if old && e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// Every part folder, at start before any browser of this Wilco opens (one Wilco runs at a time):
/// what a killed Wilco left goes now, not a day later.
pub fn sweep_parts(cache: &Path) {
    for e in fs::read_dir(cache.join("wilco").join("browse-downloads"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// A fresh private folder (0700) for one browser's unfinished downloads,
/// `<cache>/wilco/browse-downloads/<random>`.
pub fn parts(cache: &Path) -> io::Result<PathBuf> {
    let base = cache.join("wilco").join("browse-downloads");
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(&base)?;
    sweep(&base);
    let dir = base.join(super::launch::random_name());
    crate::platform::fs::private_dir(&dir)?;
    Ok(dir)
}

/// Checks every `Browser.downloadProgress` against `budget`; a refusal cancels that download at
/// once and `refused` hears the guid and why. Runs on the reader thread, so it never waits: a
/// budget in use elsewhere is checked at the next progress.
pub fn watch(
    cdp: &Arc<Cdp>,
    budget: Arc<Mutex<Budget>>,
    refused: impl Fn(&str, &'static str) + Send + Sync + 'static,
) -> Listen {
    let c = Arc::downgrade(cdp);
    cdp.when("Browser.downloadProgress", None, move |p| {
        if p["state"] != "inProgress" {
            return;
        }
        let (Some(guid), Some(c)) = (p["guid"].as_str(), c.upgrade()) else {
            return;
        };
        let received = p["receivedBytes"].as_f64().unwrap_or(0.0) as u64;
        let total = p["totalBytes"].as_f64().unwrap_or(0.0) as u64;
        let Ok(mut b) = budget.try_lock() else { return };
        let why = match b.check(guid, received) {
            Ok(()) if total > MOST_FILE => Err(FILE),
            other => other,
        };
        drop(b);
        if let Err(why) = why {
            c.later("Browser.cancelDownload", json!({ "guid": guid }), None);
            refused(guid, why);
        }
    })
}

/// Not this: the download is cancelled at once and its part deleted.
pub fn cancel(cdp: &Cdp, parts: &Path, guid: &str) {
    cdp.later("Browser.cancelDownload", json!({ "guid": guid }), None);
    // the browser names a part by its guid; anything else is not one of ours
    if !guid.is_empty() && guid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        let _ = fs::remove_file(parts.join(guid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_folder_goes_at_start() {
        let cache = tempfile::tempdir().unwrap();
        let base = cache.path().join("wilco").join("browse-downloads");
        fs::create_dir_all(base.join("young")).unwrap();
        fs::write(base.join("young").join("guid-1"), "half").unwrap();
        // a link in there is never followed
        let elsewhere = tempfile::tempdir().unwrap();
        fs::write(elsewhere.path().join("keep"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(elsewhere.path(), base.join("link")).unwrap();
        sweep_parts(cache.path());
        assert!(!base.join("young").exists());
        assert!(elsewhere.path().join("keep").exists());
        // nothing there yet: nothing to do
        sweep_parts(&cache.path().join("none"));
    }
    use crate::browse::cdp::fake_browser;
    use serde_json::Value;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn today_is_a_date_on_the_persons_clock() {
        let d = today();
        let b = d.as_bytes();
        assert_eq!(b.len(), 10, "{d}");
        assert!(b[4] == b'-' && b[7] == b'-', "{d}");
        assert!(d.starts_with("20"), "{d}");
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean("../../.bashrc"), "bashrc");
        assert_eq!(clean("..\\..\\x.pdf"), "x.pdf");
        assert_eq!(clean("a\u{202e}fdp.exe"), "afdp.exe");
        assert_eq!(clean("--rf.txt"), "rf.txt");
        assert_eq!(clean("a\nb\u{0}c\u{200b}.pdf"), "abc.pdf");
        assert_eq!(clean("..."), "download");
        assert_eq!(clean(""), "download");
        assert_eq!(clean("/"), "download");
        let long = format!("{}.pdf", "a".repeat(296));
        let c = clean(&long);
        assert!(c.len() <= 120, "{}", c.len());
        assert!(c.ends_with(".pdf"), "{c}");
        // cut on a character boundary
        let wide = format!("{}.pdf", "ă".repeat(150));
        let c = clean(&wide);
        assert!(c.len() <= 120 && c.ends_with(".pdf"), "{c}");
        // no extension worth keeping: cut as a whole
        let c = clean(&"b".repeat(300));
        assert_eq!(c.len(), 120);
        // cleaning twice changes nothing
        for n in [
            "../../.bashrc",
            "a\u{202e}fdp.exe",
            &long,
            "Factură «mai».pdf",
        ] {
            assert_eq!(clean(&clean(n)), clean(n));
        }
    }

    /// macOS: what Wilco places carries the mark a browser's download does, so Gatekeeper
    /// checks an app or a program from the web before it first opens.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_placed_download_is_quarantined() {
        let t = tempfile::tempdir().unwrap();
        let part = t.path().join("part");
        fs::write(&part, "x").unwrap();
        let placed = place(&part, &t.path().join("out"), "setup.dmg").unwrap();
        let path = std::ffi::CString::new(placed.as_os_str().as_encoded_bytes()).unwrap();
        let mut buf = [0u8; 256];
        // SAFETY: reads at most buf's length into buf
        let n = unsafe {
            mac_xattr::getxattr(
                path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                0,
            )
        };
        assert!(n > 0, "no quarantine mark: {}", io::Error::last_os_error());
        let mark = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
        assert!(
            mark.starts_with("0083;") && mark.contains(";Wilco;"),
            "{mark}"
        );
    }

    /// Windows: what Wilco places carries the Internet zone a browser's download does, so
    /// SmartScreen checks a program from the web before it first runs.
    #[cfg(windows)]
    #[test]
    fn a_placed_download_is_marked_from_the_internet() {
        let t = tempfile::tempdir().unwrap();
        let part = t.path().join("part");
        fs::write(&part, "x").unwrap();
        let placed = place(&part, &t.path().join("out"), "setup.exe").unwrap();
        let mut zone = placed.into_os_string();
        zone.push(":Zone.Identifier");
        assert_eq!(
            fs::read_to_string(&zone).unwrap(),
            "[ZoneTransfer]\r\nZoneId=3\r\n"
        );
    }

    #[test]
    fn place_never_overwrites() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("Wilco").join("2026-12-19 invoices");
        let part = |body: &str| {
            let p = t.path().join(format!("part-{body}"));
            fs::write(&p, body).unwrap();
            p
        };
        let a = part("first");
        let placed = place(&a, &dir, "invoice.pdf").unwrap();
        assert_eq!(placed, dir.join("invoice.pdf"));
        assert!(!a.exists());
        let placed = place(&part("second"), &dir, "invoice.pdf").unwrap();
        assert_eq!(placed, dir.join("invoice (2).pdf"));
        let placed = place(&part("third"), &dir, "invoice.pdf").unwrap();
        assert_eq!(placed, dir.join("invoice (3).pdf"));
        assert_eq!(
            fs::read_to_string(dir.join("invoice.pdf")).unwrap(),
            "first"
        );
        assert_eq!(
            fs::read_to_string(dir.join("invoice (2).pdf")).unwrap(),
            "second"
        );
        // a name with no extension, and a name from the page that tries to leave the folder
        place(&part("n1"), &dir, "notes").unwrap();
        assert_eq!(
            place(&part("n2"), &dir, "notes").unwrap(),
            dir.join("notes (2)")
        );
        let placed = place(&part("evil"), &dir, "../../.bashrc").unwrap();
        assert_eq!(placed, dir.join("bashrc"));
        assert!(!t.path().join(".bashrc").exists());
        // a link already standing at the name is never written through
        #[cfg(unix)]
        {
            let target = t.path().join("target");
            fs::write(&target, "mine").unwrap();
            std::os::unix::fs::symlink(&target, dir.join("x.txt")).unwrap();
            assert_eq!(
                place(&part("x"), &dir, "x.txt").unwrap(),
                dir.join("x (2).txt")
            );
            assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
        }
        // a part over the file cap is refused and nothing is left in the folder
        let big = t.path().join("big");
        fs::File::create(&big)
            .unwrap()
            .set_len(MOST_FILE + 1)
            .unwrap();
        assert!(place(&big, &dir, "big.iso").is_err());
        assert!(!dir.join("big.iso").exists());
    }

    #[cfg(unix)]
    #[test]
    fn placed_files_are_not_executable() {
        let t = tempfile::tempdir().unwrap();
        let from = t.path().join("part");
        fs::write(&from, "#!/bin/sh\necho hi\n").unwrap();
        fs::set_permissions(&from, fs::Permissions::from_mode(0o755)).unwrap();
        let placed = place(&from, &t.path().join("out"), "run.sh").unwrap();
        let mode = fs::metadata(&placed).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0, "{mode:o}");
    }

    #[test]
    fn the_folder_has_the_date_and_job() {
        let d = Path::new("/home/ana/Downloads");
        assert_eq!(
            folder(d, "2026-12-19", "download my last three invoices"),
            d.join("Wilco/2026-12-19 download my last three invoices")
        );
        let f = folder(d, "2026-12-19", &"x".repeat(100));
        assert_eq!(f, d.join(format!("Wilco/2026-12-19 {}", "x".repeat(40))));
        // a job's words never make a second folder level or leave Wilco's folder
        let f = folder(d, "2026-12-19", "../../etc/passwd\u{202e}");
        assert_eq!(f.parent().unwrap(), d.join("Wilco"));
        assert!(!f.to_string_lossy().contains(".."), "{f:?}");
        assert_eq!(folder(d, "2026-12-19", "  "), d.join("Wilco/2026-12-19"));
    }

    #[test]
    fn budget_stops_a_big_file_and_a_big_job() {
        let mut b = Budget::default();
        assert_eq!(b.check("a", 10), Ok(()));
        assert_eq!(b.check("a", MOST_FILE), Ok(()));
        assert_eq!(
            b.check("a", MOST_FILE + 1),
            Err("Over 200 MB, so Wilco cancelled it.")
        );
        // progress is the total so far, not added twice
        let mut b = Budget::default();
        for g in ["1", "2", "3", "4", "5"] {
            assert_eq!(b.check(g, 200 << 20), Ok(()));
            assert_eq!(b.check(g, 200 << 20), Ok(()));
        }
        assert_eq!(b.check("6", 24 << 20), Ok(()), "1 GB exactly");
        assert_eq!(
            b.check("6", (24 << 20) + 1),
            Err("This job has downloaded 1 GB, so Wilco cancelled it.")
        );
        // and the count of downloads is capped
        let mut b = Budget::default();
        for i in 0..MOST_DOWNLOADS {
            assert_eq!(b.check(&i.to_string(), 0), Ok(()));
        }
        assert_eq!(
            b.check("one more", 0),
            Err("This job has downloaded 50 files, so Wilco cancelled it.")
        );
        assert_eq!(
            b.check("0", 5),
            Ok(()),
            "a download already counted goes on"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn uploads_never_take_the_systems_own_files() {
        for p in [
            "/proc/self/status",
            "/sys/kernel/mm/transparent_hugepage/enabled",
            "/dev/null",
        ] {
            let name = Path::new(p)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            assert_eq!(
                uploads_ok(&[PathBuf::from(p)]),
                Err(format!("{name} is not a file.")),
                "{p}"
            );
        }
        // nor through a folder link pointing there
        let t = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/proc/self", t.path().join("me")).unwrap();
        assert_eq!(
            uploads_ok(&[t.path().join("me/status")]),
            Err("status is not a file.".into())
        );
    }

    #[test]
    fn part_folders_left_by_a_crash_are_swept() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("wilco/browse-downloads");
        fs::create_dir_all(base.join("old/inner")).unwrap();
        fs::create_dir_all(base.join("live")).unwrap();
        let day_and_more = std::time::SystemTime::now() - std::time::Duration::from_secs(90_000);
        crate::platform::fs::set_modified(&base.join("old"), day_and_more).unwrap();
        let mine = parts(t.path()).unwrap();
        assert!(!base.join("old").exists(), "a day old: swept");
        assert!(base.join("live").exists(), "another run's: kept");
        assert!(mine.exists());
    }

    #[test]
    fn the_part_folder_is_private_and_on_disk() {
        let t = tempfile::tempdir().unwrap();
        let cache = t.path().join("cache");
        let a = parts(&cache).unwrap();
        let b = parts(&cache).unwrap();
        assert_ne!(a, b, "each browser its own");
        assert_eq!(a.parent().unwrap(), cache.join("wilco/browse-downloads"));
        #[cfg(unix)]
        {
            let mode = fs::metadata(&a).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{mode:o}");
        }
        // where Wilco puts it: the person's cache on disk, never the runtime folder (tmpfs)
        assert_eq!(Some(cache_dir()), dirs::cache_dir());
        if let Some(run) = dirs::runtime_dir() {
            assert!(!cache_dir().starts_with(run));
        }
    }

    fn progress(guid: &str, received: u64) -> Value {
        json!({"method": "Browser.downloadProgress", "params": {"guid": guid,
            "totalBytes": 0, "receivedBytes": received, "state": "inProgress"}})
    }

    fn cancelled(sent: &crate::browse::cdp::Sent) -> Vec<String> {
        std::thread::sleep(std::time::Duration::from_millis(300));
        sent.try_iter()
            .filter(|(m, _)| m["method"] == "Browser.cancelDownload")
            .map(|(m, _)| m["params"]["guid"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn every_progress_is_checked_and_a_refusal_cancels_at_once() {
        let (cdp, sent, tell) = fake_browser(|_| Some(json!({})));
        let budget = Arc::new(Mutex::new(Budget::default()));
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let _w = watch(&cdp, budget.clone(), move |g, why| {
            tx.lock().unwrap().send((g.to_string(), why)).unwrap();
        });
        tell(progress("a", 10));
        tell(progress("a", MOST_FILE));
        assert_eq!(cancelled(&sent), Vec::<String>::new());
        tell(progress("a", MOST_FILE + 1));
        assert_eq!(cancelled(&sent), ["a"]);
        assert_eq!(
            rx.try_recv().unwrap(),
            ("a".to_string(), "Over 200 MB, so Wilco cancelled it.")
        );
        // a size the browser knows ahead is refused before the bytes come
        tell(
            json!({"method": "Browser.downloadProgress", "params": {"guid": "b",
            "totalBytes": MOST_FILE + 1, "receivedBytes": 1, "state": "inProgress"}}),
        );
        assert_eq!(cancelled(&sent), ["b"]);
        // a finished or cancelled download is not cancelled again
        tell(
            json!({"method": "Browser.downloadProgress", "params": {"guid": "a",
            "totalBytes": 0, "receivedBytes": MOST_FILE + 5, "state": "canceled"}}),
        );
        assert_eq!(cancelled(&sent), Vec::<String>::new());
    }

    #[test]
    fn not_this_cancels_at_once_and_deletes_the_part() {
        let (cdp, sent, _tell) = fake_browser(|_| Some(json!({})));
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("g1"), "half").unwrap();
        cancel(&cdp, t.path(), "g1");
        assert_eq!(cancelled(&sent), ["g1"]);
        assert!(!t.path().join("g1").exists());
        // a guid is never a path
        fs::write(t.path().join("keep"), "x").unwrap();
        cancel(&cdp, &t.path().join("sub"), "../keep");
        assert!(t.path().join("keep").exists());
    }

    #[test]
    fn uploads_are_checked() {
        let t = tempfile::tempdir().unwrap();
        let small = t.path().join("cv.pdf");
        fs::write(&small, "pdf").unwrap();
        assert_eq!(uploads_ok(std::slice::from_ref(&small)), Ok(()));
        let eleven = vec![small.clone(); 11];
        assert_eq!(uploads_ok(&eleven), Err("Pick at most 10 files.".into()));
        assert_eq!(uploads_ok(&eleven[..10]), Ok(()));
        let big = t.path().join("film.mkv");
        fs::File::create(&big)
            .unwrap()
            .set_len(MOST_UPLOAD + 1)
            .unwrap();
        assert_eq!(
            uploads_ok(&[small.clone(), big]),
            Err("film.mkv is over 50 MB.".into())
        );
        assert_eq!(
            uploads_ok(&[t.path().to_path_buf()]),
            Err(format!(
                "{} is not a file.",
                t.path().file_name().unwrap().to_string_lossy()
            ))
        );
        assert_eq!(
            uploads_ok(&[t.path().join("gone.pdf")]),
            Err("gone.pdf is not a file.".into())
        );
        // never through a link, even to a file
        #[cfg(unix)]
        {
            let link = t.path().join("link.pdf");
            std::os::unix::fs::symlink(&small, &link).unwrap();
            assert_eq!(uploads_ok(&[link]), Err("link.pdf is not a file.".into()));
        }
        // a name with direction marks is shown cleaned
        let odd = t.path().join("a\u{202e}fdp.exe");
        assert_eq!(uploads_ok(&[odd]), Err("afdp.exe is not a file.".into()));
    }
}
