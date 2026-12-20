//! Starting the crew's browser: find it, a fresh profile, the pipe on fds 3/4, and the check
//! that it really used that profile. Closing ends its whole process group.
use super::cdp::Cdp;
use serde_json::json;
use std::ffi::OsStr;
use std::fs::File;
use std::net::SocketAddr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Chromium-family browsers looked for on `PATH`, in this order.
pub const NAMES: [&str; 5] = [
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "brave",
    "vivaldi",
];

/// What the browser gets of the caller's environment (the desk, its bus, the language), each as
/// the caller's command would pass it. Everything else is cleared, so no env-only flag input
/// (CHROMIUM_FLAGS, CHROME_USER_FLAGS, CHROMIUM_USER_FLAGS, ...) ever reaches it.
const PASSES: [&str; 5] = [
    "WAYLAND_DISPLAY",
    "SWAYSOCK",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "LANG",
];

/// The profile's preferences, written before the browser starts: no network prediction, and a
/// search engine that is nowhere, since with Google as its engine Chromium asks
/// www.google.com/async/folae (AI mode) as it starts, and `enabled: false` alone does not stop it.
const PREFERENCES: &str = r#"{"net":{"network_prediction_options":2},"default_search_provider":{"enabled":false},"default_search_provider_data":{"template_url_data":{"short_name":"Nothing","keyword":"nothing.invalid","url":"http://nothing.invalid/?q={searchTerms}","prepopulate_id":0,"safe_for_autoreplace":false}}}"#;

/// How long a new browser has to answer and to write into its profile.
const START: Duration = Duration::from_secs(10);

/// The first of `NAMES` on `PATH`, else the browser Wilco fetched into `data_root`.
pub fn find(data_root: &Path) -> Option<PathBuf> {
    find_in(&std::env::var_os("PATH").unwrap_or_default(), data_root)
}

fn runs(p: &Path) -> bool {
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `snap` when `program` is a shim that only execs `via` (Ubuntu's chromium-browser) and the
/// snap runs.
fn snap_shim(program: &Path, via: &Path, snap: &Path) -> Option<PathBuf> {
    let mut head = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(File::open(program).ok()?, 4096),
        &mut head,
    )
    .ok()?;
    let text = String::from_utf8_lossy(&head);
    let tiny = head.len() < 4096 && text.starts_with("#!");
    (tiny && text.contains(&*via.to_string_lossy()) && runs(snap)).then(|| snap.to_path_buf())
}

pub(crate) fn find_in(path: &OsStr, data_root: &Path) -> Option<PathBuf> {
    for name in NAMES {
        for dir in std::env::split_paths(path) {
            if !runs(&dir.join(name)) {
                continue;
            }
            // Arch's /usr/bin/chromium is a script that adds ~/.config/chromium-flags.conf (the
            // person's keyring, extensions): the real program beside it in lib/ gets only ours.
            // shortcut: only the <prefix>/lib/<name>/<name> layout, add others when a browser needs it
            let real = dir.parent().map(|p| p.join("lib").join(name).join(name));
            let found = real.filter(|r| runs(r)).unwrap_or(dir.join(name));
            // Ubuntu's /usr/bin/chromium-browser only execs the snap: use the snap itself, so
            // its profile goes where a snap can reach
            let snap = Path::new("/snap/bin/chromium");
            return Some(snap_shim(&found, snap, snap).unwrap_or(found));
        }
    }
    Some(data_root.join("browser/chrome-linux64/chrome")).filter(|p| runs(p))
}

pub fn flags(profile: &Path, proxy: SocketAddr) -> Vec<String> {
    vec![
        format!("--user-data-dir={}", profile.display()),
        "--remote-debugging-pipe".into(),
        "--ozone-platform=wayland".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-sync".into(),
        "--password-store=basic".into(),
        format!("--proxy-server={proxy}"),
        "--proxy-bypass-list=<-loopback>".into(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into(),
        "--deny-permission-prompts".into(),
        // crashpad double-forks out of the group; the crew's browser sends no crash reports anyway
        "--disable-breakpad".into(),
        // the browser's own calls home (updates, safe browsing lists, pings, reports, metrics);
        // the fence refuses those it still makes
        "--disable-background-networking".into(),
        "--disable-component-update".into(),
        "--no-pings".into(),
        "--disable-domain-reliability".into(),
        "--metrics-recording-only".into(),
        "--disable-default-apps".into(),
        "--disable-component-extensions-with-background-pages".into(),
        // preconnects to the search engine, network time, cast discovery on the home network
        // (UDP, past the fence), and the Google services behind hints, translate and autofill
        "--disable-features=SearchEnginePreconnector,SearchEnginePreconnect2,PreconnectToSearch,NetworkTimeServiceQuerying,MediaRouter,OptimizationHints,Translate,AutofillServerCommunication".into(),
        // QUIC is UDP, which the fence cannot see
        "--disable-quic".into(),
        // the owner's Google check (2026-12-20): Google's sign-in refuses a browser whose
        // navigator.webdriver is on ("This browser or app may not be secure")
        "--disable-blink-features=AutomationControlled".into(),
        // the first window opens blank, not the new tab page, which fetches from Google
        "about:blank".into(),
    ]
}

pub struct Launched {
    pub cdp: Arc<Cdp>,
    pub profile: PathBuf,
    pub version: String,
    /// None once closed. Its pid is the process group's id.
    child: Option<Child>,
}

/// A pipe whose two ends sit at fd 10 or above, close-on-exec: never on 3 or 4, so the
/// `dup2` into the child's 3 and 4 cannot clobber one end with the other.
fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills two new descriptors, owned here from now on
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let high = |fd: i32| {
        // SAFETY: fd is the pipe end just made; the copy is a new descriptor owned here
        let (low, new) = unsafe {
            (
                OwnedFd::from_raw_fd(fd),
                libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10),
            )
        };
        drop(low);
        if new < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: as above
        Ok(unsafe { OwnedFd::from_raw_fd(new) })
    };
    Ok((high(fds[0])?, high(fds[1])?))
}

pub(super) fn random_name() -> String {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).expect("the system random source failed");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The browsers' shared log, appended to; past 1 MB it starts over, so it never grows for good in
/// the runtime folder (memory).
fn log_file(path: &Path) -> std::io::Result<File> {
    let big = std::fs::metadata(path).is_ok_and(|m| m.len() > 1 << 20);
    File::options()
        .create(true)
        .append(true)
        .truncate(false)
        .open(path)
        .and_then(|f| {
            if big {
                f.set_len(0)?;
            }
            Ok(f)
        })
}

/// Where a browser's profiles go. A snap-confined one cannot reach a hidden folder under
/// $HOME or the desk's runtime folder, but it can use `~/snap/<name>/common`.
pub(crate) fn profile_parent(program: &Path, runtime: &Path, home: Option<&Path>) -> PathBuf {
    let mut parts = program.components().filter_map(|c| c.as_os_str().to_str());
    let name = (parts.nth(1) == Some("snap")).then(|| {
        // /snap/bin/<name>, or /snap/<name>/<revision>/...
        let next = parts.next();
        let n = if next == Some("bin") {
            parts.next()
        } else {
            next
        };
        n.map(String::from)
    });
    match (name.flatten(), home) {
        (Some(n), Some(h)) => h.join("snap").join(n).join("common/wilco-browse"),
        _ => runtime.to_path_buf(),
    }
}

/// Starts `cmd` (the browser, already pointed at the desk) with a fresh profile in `runtime`,
/// the pipe on fds 3/4 and only our flags after its own, and checks it used that profile.
pub fn launch(mut cmd: Command, runtime: &Path, proxy: SocketAddr) -> Result<Launched, String> {
    let log_path = runtime.join("browse.log");
    let did_not_start = format!(
        "The browser did not start. Its log is in {}.",
        log_path.display()
    );
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let parent = profile_parent(cmd.get_program().as_ref(), runtime, home.as_deref());
    let profile = parent.join(format!("browse-{}", random_name()));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&profile)
        .map_err(|e| format!("Could not make the crew's browser profile: {e}"))?;
    let started = Instant::now();
    let spawned = (|| {
        // no guessing the next page, no search engine: the browser opens no connection unasked
        let default = profile.join("Default");
        std::fs::DirBuilder::new().mode(0o700).create(&default)?;
        std::fs::write(default.join("Preferences"), PREFERENCES)?;
        let kept: Vec<_> = PASSES
            .iter()
            .filter_map(|&k| {
                let set = cmd.get_envs().find(|(n, _)| *n == k).map(|(_, v)| v);
                let v = set.map_or_else(|| std::env::var_os(k), |v| v.map(OsStr::to_os_string));
                Some((k, v?))
            })
            .collect();
        cmd.env_clear().envs(kept).env("PATH", "/usr/bin:/bin");
        // its own HOME and XDG folders: no wrapper reads the person's *-flags.conf, NSS never
        // opens the real ~/.pki
        for (var, dir) in [
            ("HOME", "home"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_DATA_HOME", "data"),
        ] {
            let dir = profile.join(dir);
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
            cmd.env(var, dir);
        }
        let log = log_file(&log_path)?;
        let (to_browser_r, to_browser_w) = pipe()?;
        let (from_browser_r, from_browser_w) = pipe()?;
        let (fd3, fd4) = (to_browser_r.as_raw_fd(), from_browser_w.as_raw_fd());
        // SAFETY: only dup2 between fork and exec, which is async-signal-safe
        unsafe {
            cmd.pre_exec(move || {
                // dup2 leaves 3 and 4 open across exec; every other fd stays close-on-exec
                if libc::dup2(fd3, 3) < 0 || libc::dup2(fd4, 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd.args(flags(&profile, proxy))
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        let child = cmd.spawn()?;
        // the browser's ends now live in the browser only, so its exit closes the pipe
        drop((to_browser_r, from_browser_w));
        Ok::<_, std::io::Error>((child, File::from(from_browser_r), File::from(to_browser_w)))
    })();
    let (child, from_browser, to_browser) = match spawned {
        Ok(s) => s,
        Err(_) => {
            let _ = std::fs::remove_dir_all(&profile);
            return Err(did_not_start);
        }
    };
    let mut b = Launched {
        cdp: Cdp::over(from_browser, to_browser),
        profile,
        version: String::new(),
        child: Some(child),
    };
    match b.cdp.send("Browser.getVersion", json!({}), None, START) {
        Ok(v) => b.version = v["product"].as_str().unwrap_or_default().to_string(),
        Err(_) => return Err(did_not_start), // dropping b closes it
    }
    // Chromium writes it about 0.25 s after it starts (the spike's finding); Default/ is ours
    let wrote = || b.profile.join("Local State").exists();
    while !wrote() && started.elapsed() < START {
        std::thread::sleep(Duration::from_millis(50));
    }
    if !wrote() {
        return Err("The browser did not use the crew's own profile, so Wilco closed it.".into());
    }
    Ok(b)
}

/// Whether anything is left in process group `pgid`.
fn group_alive(pgid: i32) -> bool {
    // SAFETY: signal 0 only asks
    unsafe { libc::killpg(pgid, 0) == 0 }
}

/// Whether a command line (NUL- or space-separated) names `path` itself or a file in it.
fn names(cmdline: &[u8], path: &[u8]) -> bool {
    let sep = |b: Option<&u8>| matches!(b, None | Some(0 | b' ' | b'='));
    cmdline.windows(path.len()).enumerate().any(|(i, w)| {
        w == path
            && sep(i.checked_sub(1).map(|j| &cmdline[j]))
            && matches!(cmdline.get(i + path.len()), None | Some(0 | b' ' | b'/'))
    })
}

/// This user's processes whose command line names `profile`: what left the group (crashpad
/// calls setsid) still belongs to this browser.
fn naming(profile: &Path) -> Vec<i32> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid cannot fail
    let me = unsafe { libc::getuid() };
    let path = profile.as_os_str().as_encoded_bytes();
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.filter_map(|e| {
        let e = e.ok()?;
        let pid: i32 = e.file_name().to_str()?.parse().ok()?;
        (e.metadata().ok()?.uid() == me
            && pid != std::process::id() as i32
            && names(&std::fs::read(e.path().join("cmdline")).ok()?, path))
        .then_some(pid)
    })
    .collect()
}

/// Sends `sig` to `pid` if it still names `profile`: the pidfd pins the process, so a pid
/// reused between the scan and the signal is never hit.
fn signal_naming(pid: i32, profile: &Path, sig: i32) -> bool {
    // SAFETY: pidfd_open takes a pid and no flags; a new descriptor, owned from here on
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return false;
    }
    // SAFETY: as above
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    let path = profile.as_os_str().as_encoded_bytes();
    std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| names(&c, path))
        // SAFETY: a pidfd of a process that names this browser's own profile; no siginfo
        && unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                sig,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        } == 0
}

/// Ends every process `naming` finds: TERM, up to 2 s, then KILL. Not our children, so their
/// new parent reaps them.
fn end_naming(profile: &Path) {
    let signal = |sig| {
        let left = naming(profile);
        for &pid in &left {
            signal_naming(pid, profile, sig);
        }
        !left.is_empty()
    };
    if !signal(libc::SIGTERM) {
        return;
    }
    let end = Instant::now() + Duration::from_secs(2);
    while !naming(profile).is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    signal(libc::SIGKILL);
}

/// Browser profiles a Wilco that ended without closing them left in the desk's folder, the
/// crew's and sign-in ones alike: whatever still names one is ended, then the folder goes. Called
/// at start, before any browser of this Wilco is open.
pub fn sweep(runtime: &Path) {
    sweep_in(runtime);
    if let Some(home) = std::env::var_os("HOME") {
        sweep_snap(Path::new(&home));
    }
}

/// The same for a snap browser's profiles, in `<home>/snap/<name>/common/wilco-browse`.
fn sweep_snap(home: &Path) {
    for e in std::fs::read_dir(home.join("snap"))
        .into_iter()
        .flatten()
        .flatten()
    {
        sweep_in(&e.path().join("common/wilco-browse"));
    }
}

fn sweep_in(runtime: &Path) {
    // browsers were given the folder's real path
    let Ok(runtime) = runtime.canonicalize() else {
        return;
    };
    for e in std::fs::read_dir(&runtime).into_iter().flatten().flatten() {
        let ours = e.file_name().to_string_lossy().starts_with("browse-");
        // the entry's own type: a link is never followed
        if ours && e.file_type().is_ok_and(|t| t.is_dir()) {
            end_naming(&e.path());
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

impl Launched {
    pub fn pid(&self) -> u32 {
        self.child.as_ref().map_or(0, Child::id)
    }

    /// Asks the browser to close, then ends its whole process group and removes the profile.
    pub fn close(self) {
        drop(self);
    }

    fn shut(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let pgid = child.id() as i32;
        let _ = self
            .cdp
            .send("Browser.close", json!({}), None, Duration::from_secs(3));
        // the main process reaped as soon as it exits, so a zombie never counts as the group
        let gone_within = |child: &mut Child, limit: Duration, whole: bool| {
            let end = Instant::now() + limit;
            loop {
                let main_gone = child.try_wait().is_ok_and(|s| s.is_some());
                if main_gone && (!whole || !group_alive(pgid)) {
                    return true;
                }
                if Instant::now() >= end {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        gone_within(&mut child, Duration::from_secs(3), false);
        // renderers, zygotes and crashpad stay behind a closed browser: the group goes too
        if group_alive(pgid) {
            // SAFETY: pgid is the group the browser was started in
            unsafe { libc::killpg(pgid, libc::SIGTERM) };
        }
        if !gone_within(&mut child, Duration::from_secs(2), true) {
            // SAFETY: as above
            unsafe { libc::killpg(pgid, libc::SIGKILL) };
        }
        let _ = child.wait();
        end_naming(&self.profile);
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

impl Drop for Launched {
    fn drop(&mut self) {
        self.shut();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browsers_log_starts_over_past_a_megabyte() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("browse.log");
        std::fs::write(&p, "first browser\n").unwrap();
        drop(log_file(&p).unwrap());
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "first browser\n",
            "kept under 1 MB"
        );
        std::fs::write(&p, vec![b'x'; (1 << 20) + 1]).unwrap();
        use std::io::Write;
        writeln!(log_file(&p).unwrap(), "next").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "next\n");
    }
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn flags_are_exact() {
        let f = flags(
            Path::new("/run/desk/browse-ab12"),
            "127.0.0.1:4321".parse().unwrap(),
        );
        assert_eq!(
            f,
            [
                "--user-data-dir=/run/desk/browse-ab12",
                "--remote-debugging-pipe",
                "--ozone-platform=wayland",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--password-store=basic",
                "--proxy-server=127.0.0.1:4321",
                "--proxy-bypass-list=<-loopback>",
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
                "--deny-permission-prompts",
                "--disable-breakpad",
                "--disable-background-networking",
                "--disable-component-update",
                "--no-pings",
                "--disable-domain-reliability",
                "--metrics-recording-only",
                "--disable-default-apps",
                "--disable-component-extensions-with-background-pages",
                "--disable-features=SearchEnginePreconnector,SearchEnginePreconnect2,PreconnectToSearch,NetworkTimeServiceQuerying,MediaRouter,OptimizationHints,Translate,AutofillServerCommunication",
                "--disable-quic",
                "--disable-blink-features=AutomationControlled",
                "about:blank",
            ]
        );
        // the owner's Google check (2026-12-20): sign-in refuses a browser that says it is driven
        assert!(f
            .iter()
            .any(|a| a == "--disable-blink-features=AutomationControlled"));
        assert!(!f
            .iter()
            .any(|a| a.starts_with("--enable-automation")
                || a.starts_with("--remote-debugging-port")));
    }

    fn program(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn find_prefers_installed_then_fetched() {
        let t = tempfile::tempdir().unwrap();
        let (bin, data) = (t.path().join("bin"), t.path().join("data"));
        let fetched = data.join("browser/chrome-linux64/chrome");
        program(&bin.join("brave"));
        program(&fetched);
        std::fs::write(bin.join("chromium"), "not a program").unwrap();
        assert_eq!(
            find_in(bin.as_os_str(), &data),
            Some(bin.join("brave")),
            "installed first; a file that does not run is not a browser"
        );
        assert_eq!(find_in(OsStr::new(""), &data), Some(fetched));
        assert_eq!(find_in(OsStr::new(""), t.path()), None);
    }

    #[test]
    fn names_matches_the_exact_path_only() {
        let p = b"/run/d/browse-ab";
        for (line, hit) in [
            (&b"chrome\0--user-data-dir=/run/d/browse-ab"[..], true),
            (b"crashpad --database=/run/d/browse-ab/Crash Reports", true),
            (b"x\0/run/d/browse-ab\0", true),
            (b"chrome --user-data-dir=/run/d/browse-abc", false),
            (b"chrome --user-data-dir=/x/run/d/browse-ab", false),
            (b"chrome", false),
        ] {
            assert_eq!(names(line, p), hit, "{}", String::from_utf8_lossy(line));
        }
    }

    #[test]
    fn a_pid_is_signalled_only_while_it_still_names_the_profile() {
        let t = tempfile::tempdir().unwrap();
        let profile = t.path().join("browse-ab");
        let mut child = Command::new("python3")
            .args(["-I", "-c", "import time; time.sleep(60)"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        // spawn can return before /proc shows the new command line
        let end = Instant::now() + Duration::from_secs(5);
        while naming(&profile).is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        // a reused pid: the process there now names another profile
        assert!(!signal_naming(
            pid,
            &t.path().join("browse-cd"),
            libc::SIGKILL
        ));
        assert!(child.try_wait().unwrap().is_none(), "not signalled");
        assert!(signal_naming(pid, &profile, libc::SIGKILL));
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(!signal_naming(pid, &profile, libc::SIGKILL), "gone");
    }

    #[test]
    fn stale_profiles_and_what_still_names_them_go_at_start() {
        let t = tempfile::tempdir().unwrap();
        let (crew, sign) = (t.path().join("browse-ab12"), t.path().join("browse-cd34"));
        for p in [&crew, &sign] {
            std::fs::create_dir(p).unwrap();
            std::fs::write(p.join("Local State"), "{}").unwrap();
        }
        // what the desk keeps there: never a browser's
        std::fs::create_dir(t.path().join("other")).unwrap();
        std::fs::write(t.path().join("browse-file"), "").unwrap();
        let mut left = Command::new("python3")
            .args(["-I", "-c", "import time; time.sleep(60)"])
            .arg(format!("--user-data-dir={}", crew.display()))
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while naming(&crew).is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        sweep(t.path());
        assert!(!crew.exists() && !sign.exists());
        assert!(t.path().join("other").exists() && t.path().join("browse-file").exists());
        assert!(
            left.wait().unwrap().code().is_none(),
            "the leftover was ended"
        );
        // no folder at all is nothing to do
        sweep(&t.path().join("none"));
    }

    #[test]
    fn a_snap_browser_gets_its_profile_inside_its_snap() {
        let (run, home) = (
            Path::new("/run/user/1000/wilco/desk"),
            Path::new("/home/ana"),
        );
        assert_eq!(
            profile_parent(Path::new("/snap/bin/chromium"), run, Some(home)),
            Path::new("/home/ana/snap/chromium/common/wilco-browse")
        );
        assert_eq!(
            profile_parent(
                Path::new("/snap/chromium/3000/usr/lib/chromium-browser/chrome"),
                run,
                Some(home)
            ),
            Path::new("/home/ana/snap/chromium/common/wilco-browse")
        );
        // not a snap, or nowhere to put it: the desk's folder as before
        assert_eq!(
            profile_parent(Path::new("/usr/bin/chromium"), run, Some(home)),
            run
        );
        assert_eq!(
            profile_parent(Path::new("/snap/bin/chromium"), run, None),
            run
        );
    }

    #[test]
    fn ubuntus_chromium_browser_shim_is_the_snap() {
        let t = tempfile::tempdir().unwrap();
        let (shim, snap, other) = (
            t.path().join("chromium-browser"),
            t.path().join("snap-chromium"),
            t.path().join("real-chromium-browser"),
        );
        program(&shim);
        program(&snap);
        program(&other);
        // (program() makes empty scripts: put the contents in after)
        std::fs::write(&shim, "#!/bin/sh\nexec /snap/bin/chromium \"$@\"\n").unwrap();
        std::fs::write(&other, "#!/bin/sh\necho a browser\n").unwrap();
        assert_eq!(
            snap_shim(&shim, Path::new("/snap/bin/chromium"), &snap),
            Some(snap.clone())
        );
        // not a shim to it, or the snap is not there: left as found
        assert_eq!(
            snap_shim(&other, Path::new("/snap/bin/chromium"), &snap),
            None
        );
        assert_eq!(
            snap_shim(
                &shim,
                Path::new("/snap/bin/chromium"),
                &t.path().join("nope")
            ),
            None
        );
    }

    #[test]
    fn stale_snap_profiles_are_swept_too() {
        let t = tempfile::tempdir().unwrap();
        let mine = t
            .path()
            .join("snap/chromium/common/wilco-browse/browse-abc");
        let theirs = t.path().join("snap/chromium/common/other");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        sweep_snap(t.path());
        assert!(!mine.exists() && theirs.exists());
        sweep_snap(&t.path().join("none"));
    }

    #[test]
    fn find_knows_chromium_under_its_older_name() {
        // older Pi OS and Ubuntu call it chromium-browser
        let t = tempfile::tempdir().unwrap();
        program(&t.path().join("bin/chromium-browser"));
        assert_eq!(
            find_in(t.path().join("bin").as_os_str(), t.path()),
            Some(t.path().join("bin/chromium-browser"))
        );
    }

    #[test]
    fn find_skips_the_wrapper_that_reads_the_persons_flags() {
        // /usr/bin/chromium reads ~/.config/chromium-flags.conf; the real one sits in /usr/lib
        let t = tempfile::tempdir().unwrap();
        program(&t.path().join("bin/chromium"));
        program(&t.path().join("lib/chromium/chromium"));
        assert_eq!(
            find_in(t.path().join("bin").as_os_str(), t.path()),
            Some(t.path().join("lib/chromium/chromium"))
        );
    }
}
