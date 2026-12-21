//! Starting the crew's browser: find it, a fresh profile, the pipe on fds 3/4, and the check
//! that it really used that profile. Closing ends its whole process group.
use super::cdp::Cdp;
// used on some OSes, or only by tests on some
#[allow(unused_imports)]
use crate::platform::process::HeldStart;
use crate::platform::{Arch, Os, Target};
use serde_json::json;
use std::ffi::OsStr;
use std::fs::File;
use std::net::SocketAddr;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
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

/// On a Mac: the programs inside the apps, in this order, in /Applications and then ~/Applications.
const MAC_APPS: [&str; 4] = [
    "Google Chrome.app/Contents/MacOS/Google Chrome",
    "Chromium.app/Contents/MacOS/Chromium",
    "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "Brave Browser.app/Contents/MacOS/Brave Browser",
];

/// On Windows: under Program Files, Program Files (x86) and the person's own apps, in this order.
const WIN_APPS: [&str; 4] = [
    "Google\\Chrome\\Application\\chrome.exe",
    "Microsoft\\Edge\\Application\\msedge.exe",
    "BraveSoftware\\Brave-Browser\\Application\\brave.exe",
    "Chromium\\Application\\chrome.exe",
];

/// Where browsers are looked for on `t`, in order; `env` gives the environment.
pub fn candidates(t: Target, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    match t.os {
        Os::Linux => {
            let path = env("PATH").unwrap_or_default();
            NAMES
                .iter()
                .flat_map(|n| std::env::split_paths(&path).map(move |d| d.join(n)))
                .collect()
        }
        Os::Macos => {
            let roots: Vec<PathBuf> = std::iter::once(PathBuf::from("/Applications"))
                .chain(env("HOME").map(|h| Path::new(&h).join("Applications")))
                .collect();
            MAC_APPS
                .iter()
                .flat_map(|a| roots.iter().map(move |r| r.join(a)))
                .collect()
        }
        Os::Windows => {
            let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"]
                .iter()
                .filter_map(|k| env(k).map(PathBuf::from))
                .collect();
            WIN_APPS
                .iter()
                .flat_map(|a| roots.iter().map(move |r| r.join(a)))
                .collect()
        }
    }
}

/// Where the browser Wilco fetched (Chrome for Testing) is under `data_root`, on `t`.
pub fn fetched_browser(t: Target, data_root: &Path) -> Option<PathBuf> {
    let exe = match (t.os, t.arch) {
        (Os::Linux, Arch::X86_64) => "chrome-linux64/chrome",
        (Os::Macos, Arch::Aarch64) => {
            "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
        }
        (Os::Windows, Arch::X86_64) => "chrome-win64/chrome.exe",
        _ => return None,
    };
    Some(data_root.join("browser").join(exe))
}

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

/// The first installed browser of [`candidates`], else the browser Wilco fetched into
/// `data_root`.
pub fn find(data_root: &Path) -> Option<PathBuf> {
    find_on(Target::HERE, &|k| std::env::var(k).ok(), data_root)
}

fn find_on(t: Target, env: &dyn Fn(&str) -> Option<String>, data_root: &Path) -> Option<PathBuf> {
    for p in candidates(t, env) {
        if !runs(&p) {
            continue;
        }
        if t.os != Os::Linux {
            return Some(p);
        }
        // Arch's /usr/bin/chromium is a script that adds ~/.config/chromium-flags.conf (the
        // person's keyring, extensions): the real program beside it in lib/ gets only ours.
        // shortcut: only the <prefix>/lib/<name>/<name> layout, add others when a browser needs it
        let name = p.file_name()?;
        let real = p
            .parent()?
            .parent()
            .map(|d| d.join("lib").join(name).join(name));
        let found = real.filter(|r| runs(r)).unwrap_or(p);
        // Ubuntu's /usr/bin/chromium-browser only execs the snap: use the snap itself, so
        // its profile goes where a snap can reach
        let snap = Path::new("/snap/bin/chromium");
        return Some(snap_shim(&found, snap, snap).unwrap_or(found));
    }
    fetched_browser(t, data_root).filter(|p| runs(p))
}

fn runs(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    // no run bit on Windows: a file is enough
    #[cfg(windows)]
    {
        p.is_file()
    }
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

/// [`find`] on Linux with `path` as `PATH`.
#[cfg(test)]
pub(crate) fn find_in(path: &OsStr, data_root: &Path) -> Option<PathBuf> {
    // linux64's layout, for the tests on any machine
    let linux = Target {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    let path = path.to_string_lossy().into_owned();
    find_on(linux, &|k| (k == "PATH").then(|| path.clone()), data_root)
}

/// The browser's flags. `shown`: a window the person sees (a sign-in); off Linux every other
/// browser is headless, the private desk's counterpart there.
pub fn flags(profile: &Path, proxy: SocketAddr, shown: bool) -> Vec<String> {
    let mut f = vec![
        format!("--user-data-dir={}", profile.display()),
        "--remote-debugging-pipe".into(),
        #[cfg(target_os = "linux")]
        "--ozone-platform=wayland".into(),
        // a Mac's Chrome would ask for the Keychain's "Chrome Safe Storage" the first time
        #[cfg(target_os = "macos")]
        "--use-mock-keychain".into(),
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
    ];
    if cfg!(not(target_os = "linux")) && !shown {
        f.push("--headless=new".into());
    }
    #[cfg(target_os = "linux")]
    let _ = shown;
    // the first window opens blank, not the new tab page, which fetches from Google
    f.push("about:blank".into());
    f
}

/// Chrome's flag for a DevTools pipe on two inherited Windows handles: it reads `read` and
/// writes `write`.
/// For tests that start the stand-in browser: the Python interpreter itself, by its full path.
/// Launch gives a browser no PATH to find it by, and a Mac's /usr/bin/python3 is a stand-in
/// that adds Xcode's own environment to what it runs.
#[doc(hidden)]
pub fn real_python() -> PathBuf {
    static FOUND: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let name = if cfg!(windows) { "python" } else { "python3" };
            let o =
                crate::platform::process::output(crate::platform::process::command(name).args([
                    "-I",
                    "-c",
                    "import sys; print(sys.executable)",
                ]))
                .expect("python is there for the tests");
            PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())
        })
        .clone()
}

pub fn io_pipes_flag(read: usize, write: usize) -> String {
    format!("--remote-debugging-io-pipes={read},{write}")
}

pub struct Launched {
    pub cdp: Arc<Cdp>,
    pub profile: PathBuf,
    pub version: String,
    /// None once closed. Its pid is the process group's id.
    child: Option<Child>,
    /// The browser and everything it starts, ended together on close (Windows has no groups).
    #[cfg(windows)]
    job: Option<crate::platform::job::Job>,
    /// The profile outlives this browser: another opens it next (a hand-off).
    keep: bool,
}

#[cfg(unix)]
/// A pipe whose two ends sit at fd 10 or above, close-on-exec: never on 3 or 4, so the
/// `dup2` into the child's 3 and 4 cannot clobber one end with the other.
fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills two new descriptors, owned here from now on
    #[cfg(target_os = "linux")]
    let made = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    // shortcut: no pipe2 on a Mac, so the ends lack close-on-exec until the copies below
    // replace them, and a process another thread spawns in that moment inherits them; take a
    // lock shared with every spawn if a stray end ever keeps a browser's pipe open
    // SAFETY: pipe fills two new descriptors, owned here from now on
    #[cfg(not(target_os = "linux"))]
    let made = unsafe { libc::pipe(fds.as_mut_ptr()) };
    if made != 0 {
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
    // emptied through a handle of its own: Windows refuses set_len on an append-only one
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 1 << 20) {
        File::create(path)?;
    }
    File::options()
        .create(true)
        .append(true)
        .truncate(false)
        .open(path)
}

/// Each variable of `folders` pointed at its folder in `profile`, each folder made once by
/// `make` (two variables may share one: Windows' USERPROFILE is HOME's).
fn own_folders(
    profile: &Path,
    folders: &[(&'static str, &str)],
    make: impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<Vec<(&'static str, PathBuf)>> {
    let mut made: Vec<PathBuf> = vec![];
    let mut out = vec![];
    for &(var, dir) in folders {
        let dir = profile.join(dir);
        if !made.contains(&dir) {
            make(&dir)?;
            made.push(dir.clone());
        }
        out.push((var, dir));
    }
    Ok(out)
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
pub fn launch(cmd: Command, runtime: &Path, proxy: SocketAddr) -> Result<Launched, String> {
    launch_as(cmd, runtime, None, proxy, false)
}

/// [`launch`] in a window the person sees: off Linux, only for signing in.
pub fn launch_shown(cmd: Command, runtime: &Path, proxy: SocketAddr) -> Result<Launched, String> {
    launch_as(cmd, runtime, None, proxy, true)
}

/// A browser on `profile`, which a browser [`Launched::hand_off`] left: shown for the person, or
/// headless again. A failure deletes the profile, as closing would.
pub fn relaunch(
    cmd: Command,
    profile: PathBuf,
    proxy: SocketAddr,
    shown: bool,
) -> Result<Launched, String> {
    let runtime = profile.parent().unwrap_or(Path::new("")).to_path_buf();
    let opened = launch_as(cmd, &runtime, Some(profile.clone()), proxy, shown);
    if opened.is_err() {
        let _ = std::fs::remove_dir_all(&profile);
    }
    opened
}

fn launch_as(
    mut cmd: Command,
    runtime: &Path,
    reuse: Option<PathBuf>,
    proxy: SocketAddr,
    shown: bool,
) -> Result<Launched, String> {
    let log_path = runtime.join("browse.log");
    // read when it fails: what the browser said on its way out
    // `why`: the error that kept it from starting at all
    let did_not_start = |why: Option<std::io::Error>| {
        let why = why.map(|e| format!(": {e}")).unwrap_or_default();
        let said = format!(
            "The browser did not start{why}. Its log is in {}.",
            log_path.display()
        );
        // a browser's log need not be UTF-8 (a Windows code page)
        let text = std::fs::read(&log_path).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        match &lines[lines.len().saturating_sub(10)..] {
            [] => said,
            last => format!("{said} Its last lines:\n{}", last.join("\n")),
        }
    };
    // the folder's real path: `sweep` finds leftovers by it (a Mac's /var is /private/var,
    // Windows' temp folder may be named in 8.3 short form, C:\Users\RUNNER~1)
    let runtime =
        &crate::platform::fs::canonical(runtime).unwrap_or_else(|_| runtime.to_path_buf());
    let fresh = reuse.is_none();
    let profile = match reuse {
        Some(p) => p,
        None => {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let parent = profile_parent(cmd.get_program().as_ref(), runtime, home.as_deref());
            // a snap's folder under ~/snap may not be there yet
            #[cfg(unix)]
            if parent != *runtime {
                use std::os::unix::fs::DirBuilderExt;
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&parent)
                    .map_err(|e| format!("Could not make the crew's browser profile: {e}"))?;
            }
            parent.join(format!("browse-{}", random_name()))
        }
    };
    // a reused profile's folders are there already
    let private = |d: &Path| match fresh {
        true => crate::platform::fs::private_dir(d),
        false => Ok(()),
    };
    private(&profile).map_err(|e| format!("Could not make the crew's browser profile: {e}"))?;
    let started = Instant::now();
    let spawned = (|| {
        // no guessing the next page, no search engine: the browser opens no connection unasked
        let default = profile.join("Default");
        private(&default)?;
        if fresh {
            std::fs::write(default.join("Preferences"), PREFERENCES)?;
        }
        let kept: Vec<_> = PASSES
            .iter()
            .filter_map(|&k| {
                let set = cmd.get_envs().find(|(n, _)| *n == k).map(|(_, v)| v);
                let v = set.map_or_else(|| std::env::var_os(k), |v| v.map(OsStr::to_os_string));
                Some((k, v?))
            })
            .collect();
        cmd.env_clear().envs(kept);
        #[cfg(unix)]
        cmd.env("PATH", "/usr/bin:/bin");
        // what Windows itself needs to start a program (Winsock reads SystemRoot), and its own
        // folders on PATH
        #[cfg(windows)]
        {
            let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
            let mut path = std::path::PathBuf::from(&root)
                .join("System32")
                .into_os_string();
            path.push(";");
            path.push(&root);
            cmd.env("SystemRoot", &root)
                .env("windir", &root)
                .env("PATH", path);
            if let Some(d) = std::env::var_os("SystemDrive") {
                cmd.env("SystemDrive", d);
            }
            cmd.env("TEMP", profile.join("cache"))
                .env("TMP", profile.join("cache"));
        }
        // its own HOME and XDG folders: no wrapper reads the person's *-flags.conf, NSS never
        // opens the real ~/.pki; on Windows its own user folders, for Edge and Brave
        let folders = [
            ("HOME", "home"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_DATA_HOME", "data"),
            #[cfg(windows)]
            ("USERPROFILE", "home"),
            #[cfg(windows)]
            ("LOCALAPPDATA", "data"),
        ];
        cmd.envs(own_folders(&profile, &folders, private)?);
        let log = log_file(&log_path)?;
        spawn(cmd, flags(&profile, proxy, shown), log)
    })();
    #[cfg(unix)]
    let spawned = spawned.map(|(child, from, to)| (child, from, to, ()));
    let (child, from_browser, to_browser, _job) = match spawned {
        Ok(s) => s,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&profile);
            return Err(did_not_start(Some(e)));
        }
    };
    let mut b = Launched {
        cdp: Cdp::over(from_browser, to_browser),
        profile,
        version: String::new(),
        child: Some(child),
        #[cfg(windows)]
        job: Some(_job),
        keep: false,
    };
    match b.cdp.send("Browser.getVersion", json!({}), None, START) {
        Ok(v) => b.version = v["product"].as_str().unwrap_or_default().to_string(),
        Err(_) => return Err(did_not_start(None)), // dropping b closes it
    }
    // Chromium writes Local State about 0.25 s after it starts (the spike's finding); Default/ is
    // ours. A reused profile has it already, so there the lock Chromium takes as it starts counts
    // (`hand_off` removed the last one's)
    #[cfg(unix)]
    let lock = "SingletonLock";
    #[cfg(windows)]
    let lock = "lockfile";
    let mark = b.profile.join(if fresh { "Local State" } else { lock });
    let wrote = || mark.symlink_metadata().is_ok();
    while !wrote() && started.elapsed() < START {
        std::thread::sleep(Duration::from_millis(50));
    }
    if !wrote() {
        return Err("The browser did not use the crew's own profile, so Wilco closed it.".into());
    }
    Ok(b)
}

/// Starts the browser with the DevTools pipe on its fds 3 and 4, in a process group of its own.
#[cfg(unix)]
fn spawn(mut cmd: Command, flags: Vec<String>, log: File) -> std::io::Result<(Child, File, File)> {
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
    // no PDEATHSIG on a Mac: a watcher in its group ends it if Wilco is killed outright
    #[cfg(target_os = "macos")]
    crate::platform::process::watch_us(&mut cmd);
    cmd.args(flags)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    let child = cmd.spawn_held()?;
    // the browser's ends now live in the browser only, so its exit closes the pipe
    drop((to_browser_r, from_browser_w));
    Ok((child, File::from(from_browser_r), File::from(to_browser_w)))
}

/// Starts the browser with the DevTools pipe on two inherited handles, in a job of its own that
/// ends it and all it starts when closed.
#[cfg(windows)]
fn spawn(
    mut cmd: Command,
    flags: Vec<String>,
    log: File,
) -> std::io::Result<(Child, File, File, crate::platform::job::Job)> {
    use std::os::windows::io::{AsRawHandle, OwnedHandle};
    use windows::Win32::Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};
    let (to_browser_r, to_browser_w) = std::io::pipe()?;
    let (from_browser_r, from_browser_w) = std::io::pipe()?;
    // only the browser's ends are inherited; ours stay as std made them, not inheritable. Held
    // until they are closed here, so no other start of Wilco's inherits them meanwhile.
    let starting = crate::platform::process::starting();
    for h in [to_browser_r.as_raw_handle(), from_browser_w.as_raw_handle()] {
        // SAFETY: a handle this function owns
        unsafe { SetHandleInformation(HANDLE(h), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
            .map_err(std::io::Error::other)?;
    }
    let (r, w) = (
        to_browser_r.as_raw_handle() as usize,
        from_browser_w.as_raw_handle() as usize,
    );
    let job = crate::platform::job::Job::new(true, None, None)?;
    cmd.args(flags)
        .arg(io_pipes_flag(r, w))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    // `starting` is held already, and taking it again would wait for ever
    #[allow(clippy::disallowed_methods)]
    let child = cmd.spawn()?;
    // shortcut: what the browser starts before it is in the job is only in Wilco's own job (it
    // ends with Wilco, not on close); start it suspended if one is ever seen left behind
    if let Err(e) = job.add(&child) {
        let mut child = child;
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    drop((to_browser_r, from_browser_w));
    drop(starting);
    Ok((
        child,
        File::from(OwnedHandle::from(from_browser_r)),
        File::from(OwnedHandle::from(to_browser_w)),
        job,
    ))
}

/// Whether anything is left in process group `pgid`.
#[cfg(unix)]
fn group_alive(pgid: i32) -> bool {
    // SAFETY: signal 0 only asks
    unsafe { libc::killpg(pgid, 0) == 0 }
}

/// Whether a command line (NUL- or space-separated) names `path` itself or a file in it.
#[cfg(unix)]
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
#[cfg(target_os = "macos")]
fn naming(profile: &Path) -> Vec<i32> {
    let path = profile.as_os_str().as_encoded_bytes();
    // SAFETY: getuid cannot fail
    let me = unsafe { libc::getuid() };
    processes(None)
        .into_iter()
        .filter(|(pid, uid, line)| {
            *uid == me && *pid != std::process::id() as i32 && names(line, path)
        })
        .map(|(pid, _, _)| pid)
        .collect()
}

/// No /proc on a Mac: `ps` lists each process's pid, owner and command line (one, or all).
#[cfg(target_os = "macos")]
fn processes(pid: Option<i32>) -> Vec<(i32, u32, Vec<u8>)> {
    let mut ps = Command::new("/bin/ps");
    ps.args(["-ww", "-o", "pid=,uid=,command="]);
    match pid {
        Some(p) => ps.args(["-p", &p.to_string()]),
        None => ps.arg("-ax"),
    };
    let Ok(out) = ps.stderr(Stdio::null()).output_held() else {
        return Vec::new();
    };
    out.stdout
        .split(|&b| b == b'\n')
        .filter_map(|l| {
            let l = l.trim_ascii_start();
            let (pid, rest) = l.split_at(l.iter().position(|&b| b == b' ')?);
            let rest = rest.trim_ascii_start();
            let (uid, cmd) = rest.split_at(rest.iter().position(|&b| b == b' ')?);
            fn num<T: std::str::FromStr>(b: &[u8]) -> Option<T> {
                std::str::from_utf8(b).ok()?.parse().ok()
            }
            Some((num(pid)?, num(uid)?, cmd.trim_ascii_start().to_vec()))
        })
        .collect()
}

/// Sends `sig` to `pid` if it still names `profile`.
#[cfg(target_os = "macos")]
fn signal_naming(pid: i32, profile: &Path, sig: i32) -> bool {
    let path = profile.as_os_str().as_encoded_bytes();
    // shortcut: no pidfd on a Mac, so a pid reused between this look and the signal could be
    // hit; pids are not reused that fast there, use proc_pidinfo's start time if it matters
    processes(Some(pid))
        .first()
        .is_some_and(|(_, _, line)| names(line, path))
        // SAFETY: a pid that names this browser's own profile
        && unsafe { libc::kill(pid, sig) } == 0
}

/// This user's processes whose command line names `profile`: what left the group (crashpad
/// calls setsid) still belongs to this browser.
#[cfg(target_os = "linux")]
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
#[cfg(target_os = "linux")]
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

#[cfg(unix)]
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
    let Ok(runtime) = crate::platform::fs::canonical(runtime) else {
        return;
    };
    for e in std::fs::read_dir(&runtime).into_iter().flatten().flatten() {
        let ours = e.file_name().to_string_lossy().starts_with("browse-");
        // the entry's own type: a link is never followed
        if ours && e.file_type().is_ok_and(|t| t.is_dir()) {
            // on Windows the browser died with the Wilco whose job held it
            #[cfg(unix)]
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

    /// Closes the browser as `close` does but keeps its profile, for [`relaunch`].
    pub fn hand_off(mut self) -> PathBuf {
        self.keep = true;
        self.profile.clone()
    }

    fn shut(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let _ = self
            .cdp
            .send("Browser.close", json!({}), None, Duration::from_secs(3));
        #[cfg(unix)]
        self.end_group(&mut child);
        // Windows lets go of the profile's files a moment after the processes end
        #[cfg(windows)]
        {
            let end = Instant::now() + self.grace();
            while child.try_wait().is_ok_and(|s| s.is_none()) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            // renderers and helpers left behind a closed browser go with its job
            if let Some(job) = self.job.take() {
                job.kill();
            }
            let _ = child.wait();
            // the files of processes just ended are let go a moment later
            let end = Instant::now() + Duration::from_secs(2);
            while !self.keep
                && std::fs::remove_dir_all(&self.profile).is_err()
                && self.profile.exists()
                && Instant::now() < end
            {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.profile);
            return;
        }
        // the browser that held the profile is gone: its lock is left for no one, and the next
        // browser must not take the profile for one still in use
        for lock in [
            "SingletonLock",
            "SingletonSocket",
            "SingletonCookie",
            "lockfile",
        ] {
            let lock = self.profile.join(lock);
            let end = Instant::now() + Duration::from_secs(2);
            while std::fs::remove_file(&lock).is_err()
                && lock.symlink_metadata().is_ok()
                && Instant::now() < end
            {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// How long a closing browser is given to end by itself: longer when its profile is kept,
    /// so it finishes writing cookies and sessions for the next browser.
    fn grace(&self) -> Duration {
        Duration::from_secs(if self.keep { 10 } else { 3 })
    }

    /// The main process and its whole group, then what left the group naming the profile.
    #[cfg(unix)]
    fn end_group(&self, child: &mut Child) {
        let pgid = child.id() as i32;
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
        gone_within(child, self.grace(), false);
        // renderers, zygotes and crashpad stay behind a closed browser: the group goes too
        if group_alive(pgid) {
            // SAFETY: pgid is the group the browser was started in
            unsafe { libc::killpg(pgid, libc::SIGTERM) };
        }
        if !gone_within(child, Duration::from_secs(2), true) {
            // SAFETY: as above
            unsafe { libc::killpg(pgid, libc::SIGKILL) };
        }
        let _ = child.wait();
        end_naming(&self.profile);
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

    /// The stand-in browser of tests/fixtures, with its profile and `opts`.
    fn stand_in(opts: &[String]) -> Command {
        let mut c = Command::new(real_python());
        c.args([
            "-I",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/browse/fake-browser.py"
            ),
            "--fake-profile",
        ])
        .args(opts);
        c
    }

    /// The real data folder has spaces and, for many, letters past ASCII (a Mac's is always
    /// ~/Library/Application Support/wilco): the browser starts from one like it.
    #[test]
    fn the_browser_starts_from_a_data_folder_with_spaces_and_accents() {
        let t = tempfile::tempdir().unwrap();
        let runtime = t.path().join("Application Support").join("wilco é");
        std::fs::create_dir_all(&runtime).unwrap();
        let b = launch(stand_in(&[]), &runtime, "127.0.0.1:9".parse().unwrap()).unwrap();
        assert_eq!(b.version, "Fake/1");
        assert!(
            b.profile
                .starts_with(crate::platform::fs::canonical(&runtime).unwrap()),
            "{:?}",
            b.profile
        );
        b.close();
    }

    /// Stands in for Wilco in the next test: starts the crew's browser, says where its pids
    /// are, and waits to be killed.
    #[cfg(target_os = "macos")]
    #[test]
    fn crew_browser_child() {
        use std::io::Write;
        let Some(runtime) = std::env::var_os("WILCO_CREW_CHILD") else {
            return;
        };
        let pids = Path::new(&runtime).join("pids");
        let opts = [format!("--fake-pids={}", pids.display())];
        let b = launch(
            stand_in(&opts),
            Path::new(&runtime),
            "127.0.0.1:9".parse().unwrap(),
        );
        println!("READY={}", b.is_ok());
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(60));
        drop(b);
    }

    /// macOS has no PDEATHSIG: the crew's browser and all its group end when Wilco is killed
    /// outright, as every other helper does.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_crew_browser_dies_when_wilco_is_killed_outright() {
        use crate::platform::process::alive;
        use std::io::BufRead;
        let t = tempfile::tempdir().unwrap();
        let mut me = Command::new(std::env::current_exe().unwrap())
            .args([
                "browse::launch::tests::crew_browser_child",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("WILCO_CREW_CHILD", t.path())
            .stdout(Stdio::piped())
            .spawn_held()
            .unwrap();
        let out = std::io::BufReader::new(me.stdout.take().unwrap());
        let ready = out
            .lines()
            .map_while(Result::ok)
            .find_map(|l| Some(l.split_once("READY=")?.1.trim().to_string()));
        assert_eq!(ready.as_deref(), Some("true"));
        let pids: Vec<u32> = std::fs::read_to_string(t.path().join("pids"))
            .unwrap()
            .split_whitespace()
            .map(|p| p.parse().unwrap())
            .collect();
        // SIGKILL: no handler, no Drop, nothing of ours runs
        me.kill().unwrap();
        me.wait().unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let (browser, its_child) = (pids[0], pids[1]);
        while alive(browser) || alive(its_child) {
            if Instant::now() > until {
                for p in &pids {
                    unsafe { libc::kill(*p as i32, libc::SIGKILL) };
                }
                panic!("the crew's browser outlived the Wilco that started it");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // the one that left the group, as crashpad does, goes with the profile's sweep
        unsafe { libc::kill(pids[2] as i32, libc::SIGKILL) };
    }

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
    #[test]
    fn a_browser_that_ends_at_once_says_its_last_lines() {
        let t = tempfile::tempdir().unwrap();
        let mut c = Command::new(real_python());
        c.args(["-I", "-c", "import sys; print('no display'); sys.exit(1)"]);
        let e = launch(c, t.path(), "127.0.0.1:9".parse().unwrap()).err();
        // what the log holds now, for when it was read too soon or not at all
        let now = std::fs::read(t.path().join("browse.log"));
        assert_eq!(
            e,
            Some(format!(
                "The browser did not start. Its log is in {}. Its last lines:\nno display",
                t.path().join("browse.log").display()
            )),
            "the log now: {now:?}"
        );
    }

    #[test]
    fn two_variables_on_one_folder_make_it_once_and_privately() {
        let t = tempfile::tempdir().unwrap();
        let folders = [
            ("HOME", "home"),
            ("USERPROFILE", "home"),
            ("XDG_DATA_HOME", "data"),
        ];
        let got = own_folders(t.path(), &folders, crate::platform::fs::private_dir).unwrap();
        let home = t.path().join("home");
        assert_eq!(
            got,
            vec![
                ("HOME", home.clone()),
                ("USERPROFILE", home.clone()),
                ("XDG_DATA_HOME", t.path().join("data")),
            ]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&home).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn a_browser_that_cannot_be_started_says_why() {
        let t = tempfile::tempdir().unwrap();
        let c = Command::new(t.path().join("no-such-browser"));
        let e = launch(c, t.path(), "127.0.0.1:9".parse().unwrap())
            .err()
            .unwrap();
        let start = "The browser did not start: ";
        assert!(e.starts_with(start) && e.contains("os error"), "{e}");
        assert!(
            e.ends_with(&format!(
                "Its log is in {}.",
                t.path().join("browse.log").display()
            )),
            "{e}"
        );
    }

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(target_os = "linux")]
    #[test]
    fn flags_are_exact() {
        let f = flags(
            Path::new("/run/desk/browse-ab12"),
            "127.0.0.1:4321".parse().unwrap(),
            false,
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
        #[cfg(unix)]
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn find_prefers_installed_then_fetched() {
        let t = tempfile::tempdir().unwrap();
        let (bin, data) = (t.path().join("bin"), t.path().join("data"));
        let fetched = data.join("browser/chrome-linux64/chrome");
        program(&bin.join("brave"));
        program(&fetched);
        // no run bit on Windows: there any file is one
        #[cfg(unix)]
        std::fs::write(bin.join("chromium"), "not a program").unwrap();
        assert_eq!(
            find_in(bin.as_os_str(), &data),
            Some(bin.join("brave")),
            "installed first; a file that does not run is not a browser"
        );
        assert_eq!(find_in(OsStr::new(""), &data), Some(fetched));
        assert_eq!(find_in(OsStr::new(""), t.path()), None);
    }

    #[cfg(unix)]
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

    #[cfg(unix)]
    #[test]
    fn a_pid_is_signalled_only_while_it_still_names_the_profile() {
        let t = tempfile::tempdir().unwrap();
        let profile = t.path().join("browse-ab");
        let mut child = Command::new("python3")
            .args(["-I", "-c", "import time; time.sleep(60)"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .spawn_held()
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

    #[cfg(unix)]
    #[test]
    fn stale_profiles_and_what_still_names_them_go_at_start() {
        let t = tempfile::tempdir().unwrap();
        // launch gives a browser its folder's real path
        let real = t.path().canonicalize().unwrap();
        let (crew, sign) = (real.join("browse-ab12"), real.join("browse-cd34"));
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
            .spawn_held()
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

    use crate::platform::{Arch, Os, Target};
    const LINUX: Target = Target {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    const ARM: Target = Target {
        os: Os::Linux,
        arch: Arch::Aarch64,
    };
    const MAC: Target = Target {
        os: Os::Macos,
        arch: Arch::Aarch64,
    };
    const WIN: Target = Target {
        os: Os::Windows,
        arch: Arch::X86_64,
    };

    #[test]
    fn mac_looks_in_applications_for_four_browsers() {
        let c = candidates(MAC, &|k| (k == "HOME").then(|| "/Users/ana".into()));
        assert_eq!(
            c[0],
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
        );
        assert!(c.contains(&PathBuf::from(
            "/Users/ana/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"
        )));
        for app in ["Chromium", "Microsoft Edge"] {
            assert!(c.contains(&PathBuf::from(format!(
                "/Applications/{app}.app/Contents/MacOS/{app}"
            ))));
        }
        assert_eq!(c.len(), 8);
        // no home: only the shared Applications folder
        assert_eq!(candidates(MAC, &|_| None).len(), 4);
    }

    #[test]
    fn windows_looks_in_program_files_and_the_persons_own_apps() {
        let env = |k: &str| match k {
            "ProgramFiles" => Some(r"C:\Program Files".to_string()),
            "ProgramFiles(x86)" => Some(r"C:\Program Files (x86)".to_string()),
            "LocalAppData" => Some(r"C:\Users\Ana Maria\AppData\Local".to_string()),
            _ => None,
        };
        let c = candidates(WIN, &env);
        assert_eq!(
            c[0],
            Path::new(r"C:\Program Files").join(r"Google\Chrome\Application\chrome.exe")
        );
        assert!(c.contains(
            &Path::new(r"C:\Program Files (x86)").join(r"Microsoft\Edge\Application\msedge.exe")
        ));
        assert!(c.contains(
            &Path::new(r"C:\Users\Ana Maria\AppData\Local")
                .join(r"BraveSoftware\Brave-Browser\Application\brave.exe")
        ));
        assert_eq!(c.len(), 12);
    }

    #[test]
    fn linux_finding_is_unchanged() {
        // PATH as this OS joins it: the table is read where it runs
        let path = std::env::join_paths(["/usr/bin", "/opt/bin"]).unwrap();
        let path = path.to_string_lossy().into_owned();
        let c = candidates(LINUX, &|k| (k == "PATH").then(|| path.clone()));
        assert_eq!(
            c,
            NAMES
                .iter()
                .flat_map(|n| ["/usr/bin", "/opt/bin"].map(|d| Path::new(d).join(n)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_fetched_browser_is_where_each_zip_puts_it() {
        let root = Path::new("/data");
        assert_eq!(
            fetched_browser(LINUX, root),
            Some(root.join("browser/chrome-linux64/chrome"))
        );
        assert_eq!(
            fetched_browser(MAC, root),
            Some(root.join("browser/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"))
        );
        assert_eq!(
            fetched_browser(WIN, root),
            Some(root.join("browser/chrome-win64/chrome.exe"))
        );
        assert_eq!(fetched_browser(ARM, root), None);
    }

    #[test]
    fn the_pipe_flag_names_both_handles() {
        assert_eq!(
            io_pipes_flag(0x1a4, 0x1b0),
            "--remote-debugging-io-pipes=420,432"
        );
    }

    #[test]
    fn off_linux_the_crew_browses_headless_and_only_a_sign_in_shows() {
        let f = |shown| flags(Path::new("/p"), "127.0.0.1:1".parse().unwrap(), shown);
        let headless = |v: Vec<String>| v.iter().any(|a| a == "--headless=new");
        // the private desk's counterpart: never a window on the person's screen
        assert_eq!(headless(f(false)), cfg!(not(target_os = "linux")));
        assert!(
            !headless(f(true)),
            "the person signs in on a window they see"
        );
    }

    #[test]
    fn no_wayland_flag_off_linux() {
        let f = flags(Path::new("/p"), "127.0.0.1:1".parse().unwrap(), false);
        let wayland = f.iter().any(|a| a == "--ozone-platform=wayland");
        assert_eq!(wayland, cfg!(target_os = "linux"));
        // a Mac's Chrome would ask for the Keychain's "Chrome Safe Storage" the first time
        let mock = f.iter().any(|a| a == "--use-mock-keychain");
        assert_eq!(mock, cfg!(target_os = "macos"));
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
