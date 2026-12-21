//! The sandbox every command runs in: on Linux bwrap inside its own systemd scope, on macOS
//! sandbox-exec with the profile in [`super::seatbelt`], in a process group of its own. Windows
//! has none: each command runs in Git for Windows' bash in a job object, and every one asks.
//!
//! The project is writable; its `.git` and `.wilco` are read-only (only `.wilco/home` is
//! writable), so a command can neither write nor remove nor replace them. Everything else is
//! read-only or absent.
use crate::platform::process::HeldStart;
use std::fs;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

pub const NO_GIT_BASH: &str = "The workshop on Windows needs Git for Windows, which brings bash. Install it with: winget install Git.Git";

/// Git for Windows' bash, which every Windows command runs in: where its installer puts it for
/// everyone, then for one person, then beside a `git.exe` on PATH. Never System32's (WSL's).
pub fn git_bash(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    git_bash_on(env, &|p: &Path| p.is_file())
}

fn git_bash_on(
    env: &dyn Fn(&str) -> Option<String>,
    is: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let bash = |p: PathBuf| p.join("Git").join("bin").join("bash.exe");
    let installed = [
        env("ProgramFiles").map(|d| bash(d.into())),
        env("LocalAppData").map(|d| bash(PathBuf::from(d).join("Programs"))),
    ];
    let beside_git = env("PATH")
        .unwrap_or_default()
        .split(';')
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .filter(|d| is(&d.join("git.exe")))
        .flat_map(|d| {
            [
                d.join("bash.exe"),
                d.join("..").join("bin").join("bash.exe"),
            ]
        })
        .collect::<Vec<_>>();
    installed
        .into_iter()
        .flatten()
        .chain(beside_git)
        .find(|p| is(p))
}

pub struct Sandbox {
    pub root: PathBuf,
    pub real_home: PathBuf,
    /// The project's data dir, outside the project.
    pub data: PathBuf,
    pub net: bool,
}

/// No swap: a runaway build would otherwise push the person's apps out to swap.
#[cfg(target_os = "linux")]
pub const SCOPE: [&str; 4] = [
    "MemoryMax=6G",
    "MemorySwapMax=0",
    "CPUWeight=20",
    "TasksMax=512",
];
pub const COMMAND_LIMIT: Duration = Duration::from_secs(600);
/// Bytes kept at each end of a command's output.
const KEEP: usize = 100 * 1024;
const LOG_MAX: usize = 64 * 1024 * 1024;
const LOG_FULL: &str = "\nWilco stopped logging here: over 64 MB.\n";
#[cfg(target_os = "linux")]
const MASK_FILES: [&str; 4] = [
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/sudoers",
    "/etc/security/opasswd",
];
#[cfg(target_os = "linux")]
const MASK_DIRS: [&str; 7] = [
    "/etc/sudoers.d",
    "/etc/ssh",
    "/etc/NetworkManager/system-connections",
    "/etc/wireguard",
    "/etc/ssl/private",
    "/etc/credstore",
    "/etc/credstore.encrypted",
];
#[cfg(target_os = "linux")]
const NO_BWRAP: &str = "The workshop needs bubblewrap (bwrap). Install the bubblewrap package.";
#[cfg(target_os = "linux")]
const NO_USERNS_APPARMOR: &str = "Ubuntu's AppArmor stops the workshop's sandbox. To allow it, follow Troubleshooting in the Wilco README (github.com/superbird-labs/wilco); it works for every kind of install.";
#[cfg(target_os = "linux")]
const NO_USERNS: &str = "This computer's kernel does not allow the workshop's sandbox. Ask an administrator to allow unprivileged user namespaces (user.max_user_namespaces above 0, kernel.unprivileged_userns_clone=1).";
#[cfg(target_os = "linux")]
const NO_RESOLVER: &str = "The internet cannot go on: /etc/resolv.conf points to a file that is not there. Check this computer's network settings, then turn the internet on again.";
#[cfg(target_os = "macos")]
const NO_SANDBOX_EXEC: &str = "The workshop needs macOS's sandbox (/usr/bin/sandbox-exec), which this Mac does not let Wilco use.";
#[cfg(target_os = "macos")]
const NOT_UTF8: &str = "Wilco can only run commands in a folder whose path is plain text (UTF-8). Rename the folder and try again.";
#[cfg(target_os = "linux")]
const NO_SYSTEMD: &str = "The workshop needs systemd's user session (systemd-run --user).";

pub struct Deadline {
    /// (start, how long from the start)
    at: Mutex<(Instant, Duration)>,
}

impl Deadline {
    pub fn in_(d: Duration) -> Deadline {
        Deadline {
            at: Mutex::new((Instant::now(), d)),
        }
    }
    /// Starts again: `d` from now (each command gets its own limit).
    pub fn restart(&self, d: Duration) {
        *self.at.lock().unwrap() = (Instant::now(), d);
    }
    pub fn extend(&self, by: Duration) {
        self.at.lock().unwrap().1 += by;
    }
    /// How long until it passes.
    pub fn left(&self) -> Duration {
        let (start, total) = *self.at.lock().unwrap();
        total.saturating_sub(start.elapsed())
    }
    pub fn passed(&self) -> bool {
        let (start, total) = *self.at.lock().unwrap();
        start.elapsed() >= total
    }
    fn said(&self) -> String {
        let s = self.at.lock().unwrap().1.as_secs();
        if s > 0 && s.is_multiple_of(60) {
            format!("Stopped after {} min", s / 60)
        } else {
            format!("Stopped after {s} s")
        }
    }
}

#[derive(Debug)]
pub struct Ran {
    pub exit: Option<i32>,
    /// The signal that ended it, when one did (Unix).
    pub signal: Option<i32>,
    pub ms: u64,
    pub why: Option<String>,
    pub head: String,
    pub tail: String,
    pub left_out: u64,
    pub bytes: u64,
}

/// Makes the protected folders before bwrap mounts over them. A missing
/// `.git` becomes an empty, read-only one: otherwise `git init` in the
/// sandbox would make a repo, hooks included, that the host's git then trusts.
///
/// Every step fills folders in place and never removes or replaces `.git` or
/// `.wilco`: a running scope's read-only mount stays on the old folder, so a
/// replaced one would be writable inside. Any host step that must remove or
/// recreate `.git` or `.wilco` (undo, git init) calls [`kill_project_scopes`] first.
pub fn prepare(s: &Sandbox) -> Result<(), String> {
    let root = crate::platform::fs::canonical(&s.root)
        .map_err(|_| "That folder does not exist.".to_string())?;
    // s.data is <data root>/workshop/<id>
    let data_root = s.data.ancestors().nth(2).unwrap_or(&s.data);
    if let Some(e) = crate::workshop::paths::unsafe_root(&root, &s.real_home, data_root) {
        return Err(e.into());
    }
    for name in [".git", ".wilco", ".wilco/home"] {
        let p = s.root.join(name);
        if p.symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(format!(
                "{name} in the project is a link, so Wilco will not run commands there. Remove the link and try again."
            ));
        }
    }
    let fail = |e: std::io::Error| format!("Could not set up the sandbox: {e}.");
    let git = s.root.join(".git");
    if !git.exists() {
        fs::create_dir(&git).map_err(fail)?;
    }
    fs::create_dir_all(s.root.join(".wilco/home")).map_err(fail)?;
    crate::workshop::git::exclude_wilco(&s.root).map_err(fail)?;
    #[cfg(target_os = "macos")]
    // a profile names its folders in strings
    if s.root.to_str().is_none() || s.data.to_str().is_none() {
        return Err(NOT_UTF8.into());
    }
    #[cfg(not(target_os = "linux"))]
    {
        fs::create_dir_all(s.data.join("home")).map_err(fail)?;
        #[cfg(windows)]
        for d in ["Roaming", "Local"] {
            fs::create_dir_all(s.data.join("home").join("AppData").join(d)).map_err(fail)?;
        }
        let temps = TEMPS.lock().unwrap();
        let live: Vec<String> = temps.iter().map(|(u, _)| u.clone()).collect();
        sweep_tmp(&s.data.join("tmp"), &live);
    }
    #[cfg(target_os = "linux")]
    if s.net {
        crate::workshop::net::available()?;
        resolver_dest(Path::new("/etc/resolv.conf"))?;
        fs::create_dir_all(&s.data).map_err(fail)?;
        fs::write(
            s.data.join("resolv.conf"),
            crate::workshop::net::resolv_conf(),
        )
        .map_err(fail)?;
    }
    Ok(())
}

/// Numbers in a version folder's name, for picking the newest.
fn version(name: &str) -> Vec<u64> {
    name.split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect()
}

/// Toolchain folders in the real home, bound read-only, and their bins.
fn toolchains(home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut binds, mut bins) = (vec![], vec![]);
    let rustup = home.join(".rustup");
    if rustup.is_dir() {
        binds.push(rustup);
    }
    let cargo = home.join(".cargo/bin");
    if cargo.is_dir() {
        binds.push(cargo.clone());
        bins.push(cargo);
    }
    let mut tools: Vec<PathBuf> = fs::read_dir(home.join(".local/share/mise/installs"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    tools.sort();
    for tool in tools {
        // the whole version folder: bin/ links into its lib/ (npm, pip)
        let newest = fs::read_dir(&tool)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .max_by_key(|p| version(&p.file_name().unwrap_or_default().to_string_lossy()));
        if let Some(v) = newest {
            if v.join("bin").is_dir() {
                bins.push(v.join("bin"));
            }
            binds.push(v);
        }
    }
    (binds, bins)
}

#[cfg(target_os = "linux")]
/// Where the sandbox's resolver file goes: bwrap cannot mount on a link, so
/// on the file the host's `/etc/resolv.conf` link points to.
fn resolver_dest(conf: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(conf).map_err(|_| NO_RESOLVER.to_string())
}

#[cfg(target_os = "linux")]
/// What the host has at a system path: absent, present, or a link to a target.
fn on_host(p: &str) -> Option<Option<String>> {
    let m = fs::symlink_metadata(p).ok()?;
    Some(m.file_type().is_symlink().then(|| {
        fs::read_link(p)
            .map(|t| t.display().to_string())
            .unwrap_or_default()
    }))
}

/// Kills every live scope of the project and waits until they are gone.
pub fn kill_project_scopes(p: &crate::workshop::paths::Project) -> bool {
    // shortcut: also matches a project whose whole id is "<this id>-…", which ids (name-hash) make near impossible
    let first = unit(&p.id, 0);
    kill_scopes(&format!("{}*", &first[..first.len() - 1]))
}

/// Kills every workshop scope of this user, for the app to call at start:
/// a Wilco killed outright leaves its jobs' scopes behind. True when all are gone.
#[cfg(target_os = "linux")]
pub fn kill_leftover_scopes() -> bool {
    kill_scopes("wilco-shop-*")
}

/// On macOS a command's group has a watcher that ends it when the Wilco that started it ends
/// (see `harden`), and on Windows its job ends with Wilco's handle to it, so none is left for
/// the next Wilco.
#[cfg(not(target_os = "linux"))]
pub fn kill_leftover_scopes() -> bool {
    true
}

/// macOS: each live command's process group, by its unit name. A scope is its group there.
#[cfg(target_os = "macos")]
static GROUPS: Mutex<Vec<(String, i32)>> = Mutex::new(Vec::new());

/// Windows: each live command's job, by its unit name. A scope is its job there.
#[cfg(windows)]
static JOBS: Mutex<Vec<(String, crate::platform::job::Job)>> = Mutex::new(Vec::new());
/// Windows: a command's memory, and the processes it may run at once.
#[cfg(windows)]
const JOB_MEMORY: u64 = 6 << 30;
#[cfg(windows)]
const JOB_PROCESSES: u32 = 512;

/// macOS and Windows: each command's own temp folder (the system's is the person's), by its
/// unit name.
#[cfg(not(target_os = "linux"))]
static TEMPS: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());

/// Every live command's unit name. A run's end kills its unit, so a name is never shared: a
/// second command under a live name would end the first.
static CLAIMED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Takes `unit` for a command about to start, before anything is made under its name;
/// [`ended`] frees it. Err: a live command has it, and nothing was touched.
pub(crate) fn claim(unit: &str) -> Result<(), String> {
    let mut live = CLAIMED.lock().unwrap();
    if live.iter().any(|u| u == unit) {
        return Err(format!("Another command is still running as {unit}."));
    }
    live.push(unit.to_string());
    Ok(())
}

/// `unit` has ended and its process was reaped. On macOS what is left of its group goes, the
/// group is forgotten before its number can be reused, and its temp folder is removed. On
/// Windows its job ends, and with it whatever it still ran.
pub(crate) fn ended(unit: &str) {
    CLAIMED.lock().unwrap().retain(|u| u != unit);
    #[cfg(windows)]
    JOBS.lock().unwrap().retain(|(u, _)| u != unit);
    #[cfg(target_os = "macos")]
    {
        scope(&["kill"], unit);
        GROUPS.lock().unwrap().retain(|(u, _)| u != unit);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut temps = TEMPS.lock().unwrap();
        if let Some(i) = temps.iter().position(|(u, _)| u == unit) {
            let _ = fs::remove_dir_all(&temps.remove(i).1);
        }
    }
    #[cfg(target_os = "linux")]
    let _ = unit;
}

/// `unit`'s own temp folder, empty: another command's beside it is left alone. `ended`
/// removes it.
#[cfg(not(target_os = "linux"))]
fn fresh_tmp(s: &Sandbox, unit: &str) -> PathBuf {
    // made and noted under the lock, so `prepare`'s sweep never takes it for a dead one
    let mut temps = TEMPS.lock().unwrap();
    let tmp = s.data.join("tmp").join(unit);
    let _ = fs::remove_dir_all(&tmp);
    let _ = fs::create_dir_all(&tmp);
    temps.push((unit.to_string(), tmp.clone()));
    tmp
}

/// The whole environment a command gets, where its line can't set it (Windows); None where
/// the line does.
pub(crate) fn command_env(s: &Sandbox, unit: &str) -> Option<Vec<(&'static str, String)>> {
    #[cfg(windows)]
    {
        // never Wilco's environment, even with no Git Bash (`missing` says so first)
        let bash = git_bash(&|k| std::env::var(k).ok()).unwrap_or_default();
        let tmp = fresh_tmp(s, unit);
        Some(windows_env(s, &tmp, &bash, &|k| std::env::var(k).ok()))
    }
    #[cfg(not(windows))]
    {
        let _ = (s, unit);
        None
    }
}

/// Windows: only what Windows and Git Bash need, never Wilco's own environment (the person's
/// can hold tokens, and a command's output is shown): [`env`]'s, with a PATH of Git's, the
/// toolchains' and the person's own, what MSVC and cargo need, and every home and temp folder
/// in the project's data. The toolchains' own homes pass through, or come from the real home, so they still
/// work with USERPROFILE moved. Built on every OS so Linux runs its test.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_env(
    s: &Sandbox,
    tmp: &Path,
    bash: &Path,
    wilco: &dyn Fn(&str) -> Option<String>,
) -> Vec<(&'static str, String)> {
    let git = bash
        .parent()
        .and_then(Path::parent)
        .unwrap_or(Path::new(""));
    let tool_home = |var: &str, dir: &str| {
        wilco(var)
            .map(PathBuf::from)
            .or_else(|| Some(s.real_home.join(dir)).filter(|d| d.is_dir()))
    };
    let (cargo, rustup) = (
        tool_home("CARGO_HOME", ".cargo"),
        tool_home("RUSTUP_HOME", ".rustup"),
    );
    let (_, mut bins) = toolchains(&s.real_home);
    if let Some(c) = cargo.as_ref().map(|c| c.join("bin")).filter(|b| b.is_dir()) {
        if !bins.contains(&c) {
            bins.insert(0, c);
        }
    }
    let mut path = vec![
        git.join("usr").join("bin"),
        git.join("mingw64").join("bin"),
        git.join("cmd"),
    ];
    path.extend(bins.iter().cloned());
    let mut v: Vec<(&'static str, String)> = env(s, &bins)
        .into_iter()
        .filter(|(k, _)| !matches!(*k, "PATH" | "HOME" | "RUSTUP_HOME"))
        .collect();
    // the person's own PATH after Git's and the toolchains': a PATH is no secret, and tools
    // must be found
    let theirs = wilco("PATH").unwrap_or_default();
    path.extend(
        theirs
            .split(';')
            .filter(|p| !p.is_empty())
            .map(PathBuf::from),
    );
    // what Windows, MSVC and cargo need to start and to build
    for k in [
        "SystemRoot",
        "windir",
        "SystemDrive",
        "ComSpec",
        "PATHEXT",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
        "OS",
    ] {
        if let Some(x) = wilco(k) {
            if k == "SystemRoot" {
                path.push(Path::new(&x).join("System32"));
            }
            v.push((k, x));
        }
    }
    let home = s.data.join("home");
    let shown = |p: &Path| p.display().to_string();
    let mut path: Vec<String> = path.iter().map(|p| shown(p)).collect();
    let mut seen = std::collections::HashSet::new();
    // one folder however it is written: Windows reads / as \ and any case as the same
    path.retain(|p| seen.insert(p.to_lowercase().replace('/', "\\")));
    v.extend([
        ("PATH", path.join(";")),
        ("HOME", shown(&home)),
        ("USERPROFILE", shown(&home)),
        ("APPDATA", shown(&home.join("AppData").join("Roaming"))),
        ("LOCALAPPDATA", shown(&home.join("AppData").join("Local"))),
        ("TEMP", shown(tmp)),
        ("TMP", shown(tmp)),
        // a program that asks for administrator runs without it instead of prompting
        ("__COMPAT_LAYER", "RunAsInvoker".into()),
    ]);
    if let Some(c) = cargo {
        v.push(("CARGO_HOME", shown(&c)));
    }
    if let Some(r) = rustup {
        v.push(("RUSTUP_HOME", shown(&r)));
    }
    v
}

/// Removes the temp folders in `tmp` that are not `live`: a Wilco that died left them.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn sweep_tmp(tmp: &Path, live: &[String]) {
    for e in fs::read_dir(tmp).into_iter().flatten().flatten() {
        if !live.iter().any(|u| e.file_name() == u.as_str()) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// Notes that `unit` runs as `child`: on macOS the process group it leads (`harden` made it
/// one); on Windows a job of its own is made and `child` put in it. Err: the child must not run.
pub(crate) fn started(unit: &str, child: &std::process::Child) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    GROUPS
        .lock()
        .unwrap()
        .push((unit.to_string(), child.id() as i32));
    // shortcut: what bash starts in the moment before it joins the job is in Wilco's own job
    // only (ends with Wilco, not with Stop); start it suspended if that ever matters
    #[cfg(windows)]
    {
        let fail = |e: std::io::Error| format!("Could not start the command: {e}.");
        let job = crate::platform::job::Job::new(true, Some(JOB_MEMORY), Some(JOB_PROCESSES))
            .map_err(fail)?;
        job.add(child).map_err(fail)?;
        JOBS.lock().unwrap().push((unit.to_string(), job));
    }
    #[cfg(target_os = "linux")]
    let _ = (unit, child);
    Ok(())
}

/// A scope still being set up or torn down counts as live: nothing is restored beside it.
/// A scope in any of these still has processes, or soon will.
const LIVE: [&str; 5] = [
    "active",
    "activating",
    "deactivating",
    "reloading",
    "refreshing",
];

/// `systemctl list-units --all --plain --no-legend` lines: UNIT LOAD ACTIVE SUB DESCRIPTION.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn any_live(listing: &str) -> bool {
    listing.lines().any(|l| {
        l.split_whitespace()
            .nth(2)
            .is_some_and(|st| LIVE.contains(&st))
    })
}

/// Kills the scopes matching `all` and waits up to 2 s; true when none is left.
#[cfg(not(target_os = "linux"))]
fn kill_scopes(all: &str) -> bool {
    let prefix = all.trim_end_matches('*');
    #[cfg(target_os = "macos")]
    let units: Vec<String> = GROUPS
        .lock()
        .unwrap()
        .iter()
        .filter(|(u, _)| u.starts_with(prefix))
        .map(|(u, _)| u.clone())
        .collect();
    #[cfg(windows)]
    let units: Vec<String> = JOBS
        .lock()
        .unwrap()
        .iter()
        .filter(|(u, _)| u.starts_with(prefix))
        .map(|(u, _)| u.clone())
        .collect();
    let gone = Instant::now() + Duration::from_secs(2);
    for u in &units {
        scope(&["kill", "--signal=SIGKILL"], u);
    }
    loop {
        let live = units.iter().any(|u| scope(&["is-active", "--quiet"], u));
        if !live || Instant::now() > gone {
            return !live;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Kills the scopes matching `all` and waits up to 2 s; true when none is left.
#[cfg(target_os = "linux")]
fn kill_scopes(all: &str) -> bool {
    let gone = Instant::now() + Duration::from_secs(2);
    loop {
        scope(&["kill", "--signal=SIGKILL"], all);
        let live = Command::new("systemctl")
            .args(["--user", "list-units", "--all", "--no-legend", "--plain"])
            .arg(format!("{all}.scope"))
            .output_held()
            .map(|o| any_live(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or(false);
        if !live || Instant::now() > gone {
            return !live;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(target_os = "linux")]
pub fn bwrap_args(s: &Sandbox, cwd: &Path) -> Vec<String> {
    args_on(s, cwd, &on_host)
}

/// The environment a command gets, and nothing else of Wilco's.
fn env(s: &Sandbox, bins: &[PathBuf]) -> Vec<(&'static str, String)> {
    let mut path: Vec<String> = bins.iter().map(|b| b.display().to_string()).collect();
    #[cfg(target_os = "macos")]
    path.push("/opt/homebrew/bin".into());
    path.push("/usr/local/bin:/usr/bin:/bin".into());
    #[cfg(target_os = "linux")]
    let lang = "C.UTF-8";
    // a Mac has no C.UTF-8
    #[cfg(not(target_os = "linux"))]
    let lang = "en_US.UTF-8";
    let mut v = vec![
        ("PATH", path.join(":")),
        ("HOME", format!("{}/.wilco/home", s.root.display())),
        ("TERM", "xterm-256color".into()),
        (
            "LANG",
            std::env::var("LANG").unwrap_or_else(|_| lang.into()),
        ),
        ("CARGO_TERM_COLOR", "always".into()),
        ("FORCE_COLOR", "1".into()),
        ("CLICOLOR_FORCE", "1".into()),
        // no pager or editor waits for keys that never come (commands and the person's shell alike)
        ("PAGER", "cat".into()),
        ("GIT_PAGER", "cat".into()),
        ("EDITOR", "false".into()),
    ];
    let rustup = s.real_home.join(".rustup");
    if rustup.is_dir() {
        v.push(("RUSTUP_HOME", rustup.display().to_string()));
    }
    v
}

#[cfg(target_os = "linux")]
fn args_on(s: &Sandbox, cwd: &Path, host: &dyn Fn(&str) -> Option<Option<String>>) -> Vec<String> {
    let mut a: Vec<String> = vec![];
    let mut add = |xs: &[&str]| a.extend(xs.iter().map(|x| x.to_string()));
    add(&[
        "--die-with-parent",
        "--new-session",
        "--unshare-all",
        "--unshare-user",
        "--disable-userns",
    ]);
    if s.net {
        // pasta's namespace, never the host's: command_line wraps bwrap in
        // net::wrap whenever net is on. pasta makes us root there, so become
        // the person again, without capabilities.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        add(&[
            "--share-net",
            "--uid",
            &uid.to_string(),
            "--gid",
            &gid.to_string(),
        ]);
        add(&["--cap-drop", "ALL"]);
    }
    let (binds, bins) = toolchains(&s.real_home);
    add(&["--clearenv"]);
    for (k, v) in env(s, &bins) {
        add(&["--setenv", k, &v]);
    }
    let root = s.root.display().to_string();
    let home = format!("{root}/.wilco/home");
    add(&["--ro-bind", "/usr", "/usr"]);
    for d in ["/bin", "/sbin", "/lib", "/lib64"] {
        match host(d) {
            Some(Some(t)) => add(&["--symlink", &t, d]),
            _ => add(&["--ro-bind-try", d, d]),
        }
    }
    add(&["--ro-bind", "/etc", "/etc"]);
    for f in MASK_FILES.iter().filter(|f| host(f).is_some()) {
        add(&["--ro-bind", "/dev/null", f]);
    }
    for d in MASK_DIRS.iter().filter(|d| host(d).is_some()) {
        add(&["--tmpfs", d]);
    }
    add(&["--ro-bind-try", "/opt", "/opt"]);
    add(&["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    add(&["--tmpfs", "/var/tmp", "--tmpfs", "/run"]);
    if s.net {
        // prepare has refused a dangling link already
        let dest =
            resolver_dest(Path::new("/etc/resolv.conf")).unwrap_or("/etc/resolv.conf".into());
        let conf = s.data.join("resolv.conf").display().to_string();
        add(&["--ro-bind", &conf, &dest.display().to_string()]);
    }
    for b in &binds {
        let b = b.display().to_string();
        add(&["--ro-bind", &b, &b]);
    }
    let git = format!("{root}/.git");
    add(&["--bind", &root, &root]);
    if Path::new(&git).exists() {
        add(&["--ro-bind", &git, &git]);
    }
    let wilco = format!("{root}/.wilco");
    add(&["--ro-bind", &wilco, &wilco, "--bind", &home, &home]);
    // the sandbox's own root folder too, so no write lands anywhere unseen
    add(&["--remount-ro", "/", "--chdir", &cwd.display().to_string()]);
    a
}

pub fn unit(project_id: &str, n: u32) -> String {
    let id: String = project_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("wilco-shop-{id}-{n}")
}

pub fn command_line(s: &Sandbox, unit: &str, cwd: &Path, command: &str) -> Vec<String> {
    line(s, unit, cwd, &["-c", command])
}

/// sandbox-exec with this project's profile + `bash --noprofile --norc` followed by `bash_args`,
/// in only the environment [`env`] gives. The spawn sets the working folder.
#[cfg(target_os = "macos")]
pub(crate) fn line(s: &Sandbox, unit: &str, _cwd: &Path, bash_args: &[&str]) -> Vec<String> {
    // a profile matches real paths (a Mac's /var is /private/var)
    let real = |p: &Path| crate::platform::fs::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    let s = &Sandbox {
        root: real(&s.root),
        real_home: s.real_home.clone(),
        data: real(&s.data),
        net: s.net,
    };
    let (read, bins) = toolchains(&s.real_home);
    let tmp = fresh_tmp(s, unit);
    #[allow(unused_mut)]
    let mut profile = crate::workshop::seatbelt::profile(s, &tmp, &read);
    #[cfg(test)]
    PROFILE_TAIL.with(|t| profile.push_str(&t.borrow()));
    let mut v: Vec<String> = vec![
        "/usr/bin/sandbox-exec".into(),
        "-p".into(),
        profile,
        "/usr/bin/env".into(),
        "-i".into(),
    ];
    v.extend(env(s, &bins).into_iter().map(|(k, v)| format!("{k}={v}")));
    v.push(format!("TMPDIR={}", tmp.display()));
    v.extend(["/bin/bash", "--noprofile", "--norc"].map(String::from));
    v.extend(bash_args.iter().map(|a| a.to_string()));
    v
}

// A test's own rules after the profile on this thread (a `trace`): the run stays the real one.
#[cfg(all(test, target_os = "macos"))]
thread_local! {
    static PROFILE_TAIL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Git for Windows' `bash --noprofile --norc` followed by `bash_args`: no sandbox, so every
/// command asks first. `harden` sets its environment; the spawn sets the working folder.
#[cfg(windows)]
pub(crate) fn line(_s: &Sandbox, _unit: &str, _cwd: &Path, bash_args: &[&str]) -> Vec<String> {
    let bash =
        git_bash(&|k| std::env::var(k).ok()).map_or("bash.exe".into(), |b| b.display().to_string());
    let mut v = vec![bash, "--noprofile".into(), "--norc".into()];
    v.extend(bash_args.iter().map(|a| a.to_string()));
    v
}

/// systemd-run + bwrap + `bash --noprofile --norc` followed by `bash_args`.
#[cfg(target_os = "linux")]
pub(crate) fn line(s: &Sandbox, unit: &str, cwd: &Path, bash_args: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = ["systemd-run", "--user", "--scope", "--quiet", "--collect"]
        .map(String::from)
        .into();
    v.push(format!("--unit={unit}"));
    for p in SCOPE {
        v.extend(["-p".into(), p.into()]);
    }
    v.push("--".into());
    let mut inner = vec!["bwrap".to_string()];
    inner.extend(bwrap_args(s, cwd));
    inner.extend(["--", "/bin/bash", "--noprofile", "--norc"].map(String::from));
    inner.extend(bash_args.iter().map(|a| a.to_string()));
    if s.net {
        // inside the scope, so Stop kills pasta with the rest
        let hosts = crate::workshop::net::hosts_or_all(crate::workshop::net::host_addresses());
        inner = crate::workshop::net::wrap(&hosts, inner);
    }
    v.extend(inner);
    v
}

/// Windows: `kill` and `is-active` on the unit's job.
#[cfg(windows)]
pub(crate) fn scope(action: &[&str], unit: &str) -> bool {
    let jobs = JOBS.lock().unwrap();
    let Some((_, job)) = jobs.iter().find(|(u, _)| u == unit) else {
        return false;
    };
    match action.first() {
        Some(&"kill") => {
            job.kill();
            true
        }
        _ => job.active(),
    }
}

/// macOS: `kill` and `is-active` on the unit's process group. A group found gone is forgotten,
/// so its number, once free for reuse, is never signalled.
#[cfg(target_os = "macos")]
pub(crate) fn scope(action: &[&str], unit: &str) -> bool {
    let mut groups = GROUPS.lock().unwrap();
    let Some(i) = groups.iter().position(|(u, _)| u == unit) else {
        return false;
    };
    let pgid = groups[i].1;
    // SAFETY: signals to a group this Wilco started and has not seen end
    let r = match action.first() {
        Some(&"kill") => unsafe { libc::killpg(pgid, libc::SIGKILL) },
        _ => unsafe { libc::killpg(pgid, 0) },
    };
    if r != 0 {
        groups.remove(i);
    }
    r == 0
}

#[cfg(target_os = "linux")]
pub(crate) fn scope(action: &[&str], unit: &str) -> bool {
    Command::new("systemctl")
        .arg("--user")
        .args(action)
        .arg(format!("{unit}.scope"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status_held()
        .is_ok_and(|s| s.success())
}

/// Bytes at the end of `b` that start a character not yet complete.
pub(crate) fn unfinished(b: &[u8]) -> usize {
    for k in 1..=b.len().min(3) {
        let c = b[b.len() - k];
        if c < 0x80 {
            return 0;
        }
        if c >= 0xC0 {
            let need = if c >= 0xF0 {
                4
            } else if c >= 0xE0 {
                3
            } else {
                2
            };
            return if need > k { k } else { 0 };
        }
    }
    0
}

/// What one command printed, kept bounded.
struct Output<'a> {
    log: &'a mut dyn Write,
    logged: usize,
    head: Vec<u8>,
    tail: Vec<u8>,
    bytes: u64,
    /// Per stream: bytes of a character split between reads.
    carry: [Vec<u8>; 2],
    /// Text for the screen since the last flush; its first `protect` bytes
    /// belong to the head and are never dropped.
    pending: String,
    protect: usize,
}

impl Output<'_> {
    fn take(&mut self, stream: usize, data: &[u8]) {
        let before = self.bytes;
        self.bytes += data.len() as u64;
        if self.logged <= LOG_MAX {
            let n = data.len().min(LOG_MAX - self.logged);
            let _ = self.log.write_all(&data[..n]);
            self.logged += n;
            if n < data.len() {
                let _ = self.log.write_all(LOG_FULL.as_bytes());
                self.logged = LOG_MAX + 1;
            }
        }
        let h = data.len().min(KEEP - self.head.len());
        self.head.extend_from_slice(&data[..h]);
        self.tail.extend_from_slice(&data[h..]);
        if self.tail.len() > 2 * KEEP {
            self.tail.drain(..self.tail.len() - KEEP);
        }
        let carry = &mut self.carry[stream];
        carry.extend_from_slice(data);
        let rest = carry.split_off(carry.len() - unfinished(carry));
        self.pending.push_str(&String::from_utf8_lossy(carry));
        *carry = rest;
        if before < KEEP as u64 {
            self.protect = self.pending.len();
        }
        // the screen keeps only the last 100 KB past the head anyway
        if self.pending.len() - self.protect > 2 * KEEP {
            let mut cut = self.pending.len() - KEEP;
            while !self.pending.is_char_boundary(cut) {
                cut += 1;
            }
            self.pending.replace_range(self.protect..cut, "");
        }
    }

    fn flush(&mut self, out: &mut dyn FnMut(&str)) {
        if !self.pending.is_empty() {
            out(&self.pending);
            self.pending.clear();
            self.protect = 0;
        }
    }
}

/// A raw syscall's result as an error the spawn fails with.
#[cfg(target_os = "linux")]
fn syscall_ok(r: libc::c_long) -> std::io::Result<()> {
    if r < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// macOS: a process group of its own with a watcher that ends it when Wilco ends (there is no
/// PDEATHSIG), and none of this process's fds. No memory limit: macOS refuses RLIMIT_DATA at
/// the spawn (EINVAL) and Apple silicon never enforced it; Stop, the group kill and the time
/// limit bound a job instead.
#[cfg(target_os = "macos")]
pub fn harden(cmd: &mut Command) {
    crate::platform::process::watch_us(cmd);
    let open_max = match unsafe { libc::sysconf(libc::_SC_OPEN_MAX) } {
        n if n > 0 => n.min(1 << 20) as i32,
        _ => 4096,
    };
    // SAFETY: only async-signal-safe calls between fork and exec, and no allocation
    unsafe {
        cmd.pre_exec(move || {
            // close at exec, not now: std's pipe for a failed exec stays until then
            for fd in 3..open_max {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }
}

/// Windows: no console window. Its environment is [`command_env`]'s, its job (see `started`)
/// holds what it may use.
#[cfg(windows)]
pub fn harden(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
}

/// Ties the child to the spawning thread and keeps this process's fds and keys from it.
#[cfg(target_os = "linux")]
pub fn harden(cmd: &mut Command) {
    // SAFETY: only async-signal-safe syscalls between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            // with the internet on bwrap's parent is pasta, so its
            // --die-with-parent no longer ties the job to Wilco: this does,
            // through the exec into systemd-run and pasta (no setuid, no file
            // caps on the way). Like bwrap's, it fires when the spawning thread ends.
            syscall_ok(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) as libc::c_long)?;
            // fds this process holds open (sockets, the log, keys) close at
            // exec; CLOSE_RANGE_CLOEXEC rather than closing keeps the pipe
            // std uses to report a failed exec
            // (a kernel older than 5.11 fails the spawn here)
            syscall_ok(libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32))?;
            // KEYCTL_JOIN_SESSION_KEYRING with no name: a fresh, empty
            // session keyring, so the person's keys stay out of reach
            syscall_ok(libc::syscall(
                libc::SYS_keyctl,
                1,
                std::ptr::null::<libc::c_char>(),
            ))?;
            Ok(())
        });
    }
}

/// Runs one command in a fresh scope and waits for it.
///
/// bwrap's `--die-with-parent` fires when the *thread* that spawned it ends,
/// not the process: `run` waits in the thread that spawned, so call it from a
/// thread that lives until it returns (never hand the child to another thread).
#[allow(clippy::too_many_arguments)]
pub fn run(
    s: &Sandbox,
    unit: &str,
    cwd: &Path,
    command: &str,
    deadline: &Deadline,
    stop: &AtomicBool,
    log: &mut dyn Write,
    out: &mut dyn FnMut(&str),
) -> Result<Ran, String> {
    prepare(s)?;
    // a Mac's profile names real paths: a folder reached through /var (really /private/var)
    // would leave the command unable to find where it is, and it aborts as it starts
    #[cfg(target_os = "macos")]
    let cwd = &crate::platform::fs::canonical(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    claim(unit)?;
    let argv = command_line(s, unit, cwd, command);
    let start = Instant::now();
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(env) = command_env(s, unit) {
        cmd.env_clear().envs(env);
    }
    harden(&mut cmd);
    let mut child = match cmd.spawn_held() {
        Ok(c) => c,
        Err(e) => {
            ended(unit);
            return Err(format!("Could not start the sandbox ({}): {e}.", argv[0]));
        }
    };
    if let Err(e) = started(unit, &child) {
        let _ = child.kill();
        let _ = child.wait();
        ended(unit);
        return Err(e);
    }
    // bounded: a flood waits in the pipe, not in memory
    let (tx, rx) = mpsc::sync_channel::<(usize, Vec<u8>)>(64);
    fn reader(
        mut r: impl Read + Send + 'static,
        i: usize,
        // pasta's start-up line, which comes first on the job's stderr
        first: bool,
        tx: mpsc::SyncSender<(usize, Vec<u8>)>,
    ) {
        std::thread::spawn(move || {
            let mut buf = vec![0; 64 * 1024];
            let mut noise = crate::workshop::NoiseFilter::new(first);
            while let Ok(n @ 1..) = r.read(&mut buf) {
                let data = noise.feed(&buf[..n]);
                if !data.is_empty() && tx.send((i, data)).is_err() {
                    return;
                }
            }
            let rest = noise.end();
            if !rest.is_empty() {
                let _ = tx.send((i, rest));
            }
        });
    }
    reader(child.stdout.take().expect("piped"), 0, false, tx.clone());
    reader(child.stderr.take().expect("piped"), 1, s.net, tx);
    let mut o = Output {
        log,
        logged: 0,
        head: vec![],
        tail: vec![],
        bytes: 0,
        carry: [vec![], vec![]],
        pending: String::new(),
        protect: 0,
    };
    let tick = Duration::from_millis(50);
    let mut flushed = Instant::now();
    let mut why: Option<String> = None;
    let mut open = true;
    let status = loop {
        if open {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok((i, d)) => o.take(i, &d),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => open = false,
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
        if flushed.elapsed() >= tick {
            o.flush(out);
            flushed = Instant::now();
        }
        if why.is_none() {
            if stop.load(Ordering::SeqCst) {
                why = Some("Stopped".into());
            } else if deadline.passed() {
                why = Some(deadline.said());
            }
            if why.is_some() {
                scope(&["kill", "--signal=SIGKILL"], unit);
            }
        }
        if why.is_some() {
            // covers the moment before the scope exists
            let _ = child.kill();
        }
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
    };
    // nothing the command started outlives it
    scope(&["kill", "--signal=SIGKILL"], unit);
    let gone = Instant::now() + Duration::from_secs(2);
    while scope(&["is-active", "--quiet"], unit) && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(20));
    }
    ended(unit);
    while let Ok((i, d)) = rx.recv_timeout(gone.saturating_duration_since(Instant::now())) {
        o.take(i, &d);
    }
    for i in 0..2 {
        let rest = std::mem::take(&mut o.carry[i]);
        o.pending.push_str(&String::from_utf8_lossy(&rest));
    }
    o.flush(out);
    let _ = o.log.flush();
    let left_out = o.bytes - (o.head.len() + o.tail.len().min(KEEP)) as u64;
    let tail = &o.tail[o.tail.len().saturating_sub(KEEP)..];
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(windows)]
    let signal = None;
    Ok(Ran {
        exit: status.code(),
        signal,
        ms: start.elapsed().as_millis() as u64,
        why,
        head: String::from_utf8_lossy(&o.head).into_owned(),
        tail: String::from_utf8_lossy(tail).into_owned(),
        left_out,
        bytes: o.bytes,
    })
}

pub fn for_model(r: &Ran) -> String {
    let mut m = match (&r.why, r.exit) {
        (Some(w), _) => w.clone(),
        (None, Some(c)) => format!("exit {c} after {:.1} s", r.ms as f64 / 1000.0),
        (None, None) => format!("killed after {:.1} s", r.ms as f64 / 1000.0),
    };
    m.push('\n');
    let h = r
        .head
        .char_indices()
        .nth(1500)
        .map_or(r.head.len(), |(i, _)| i);
    let n = r.tail.chars().count();
    let t = r
        .tail
        .char_indices()
        .nth(n.saturating_sub(4000))
        .map_or(r.tail.len(), |(i, _)| i);
    let (head, tail) = (&r.head[..h], &r.tail[t..]);
    // in the raw output a replacement character mostly stood for one byte
    let raw = |s: &str| (s.len() - 2 * s.matches('\u{fffd}').count()) as u64;
    let cut = r.left_out + raw(&r.head[h..]) + raw(&r.tail[..t]);
    m.push_str(head);
    if cut > 0 {
        m.push_str(&format!("\n… {} KB left out …\n", cut.div_ceil(1024)));
    }
    m.push_str(tail);
    m
}

#[cfg(target_os = "linux")]
/// What bwrap said when the kernel or AppArmor would not let it make a
/// namespace. Ubuntu 24.04 lets it start, then refuses the loopback address.
fn userns_refusal(stderr: &str, apparmor_restricts: bool) -> Option<&'static str> {
    const SIGNS: [&str; 4] = [
        "loopback: Failed RTM_NEWADDR",
        "No permissions to create new namespace",
        "Creating new namespace failed",
        "setting up uid map",
    ];
    SIGNS
        .iter()
        .any(|s| stderr.contains(s))
        .then_some(if apparmor_restricts {
            NO_USERNS_APPARMOR
        } else {
            NO_USERNS
        })
}

#[cfg(target_os = "linux")]
/// A `missing()` answer that is the kernel or AppArmor refusing, not a missing program.
pub fn userns_refused(why: &str) -> bool {
    // the AppArmor line may carry the names of other profiles after it
    why == NO_USERNS || why.starts_with(NO_USERNS_APPARMOR)
}

/// What the workshop lacks here, said plainly; None when it can run.
#[cfg(windows)]
pub fn missing() -> Option<String> {
    if git_bash(&|k| std::env::var(k).ok()).is_none() {
        return Some(NO_GIT_BASH.into());
    }
    crate::workshop::git::available().err()
}

/// What the workshop lacks here, said plainly; None when it can run.
#[cfg(target_os = "macos")]
pub fn missing() -> Option<String> {
    let works = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status_held()
        .is_ok_and(|s| s.success());
    if !works {
        return Some(NO_SANDBOX_EXEC.into());
    }
    crate::workshop::git::available().err()
}

#[cfg(target_os = "linux")]
pub fn missing() -> Option<String> {
    let works = |c: &mut Command| {
        c.stdout(Stdio::null())
            .stderr(Stdio::null())
            .status_held()
            .is_ok_and(|s| s.success())
    };
    let bwrap = [
        "--ro-bind",
        "/",
        "/",
        "--unshare-all",
        "--",
        "/usr/bin/true",
    ];
    // stdout is read and dropped: only what bwrap says on stderr counts
    match crate::platform::process::command("bwrap")
        .args(bwrap)
        .output_held()
    {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            let restricts =
                fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
                    .is_ok_and(|v| v.trim() == "1");
            return Some(
                match userns_refusal(&String::from_utf8_lossy(&o.stderr), restricts) {
                    Some(m) if m == NO_USERNS_APPARMOR => {
                        crate::workshop::net::name_other_profiles(m, "/usr/bin/bwrap")
                    }
                    Some(m) => m.into(),
                    None => NO_BWRAP.into(),
                },
            );
        }
        Err(_) => return Some(NO_BWRAP.into()),
    }
    let scope = [
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        "--",
        "/usr/bin/true",
    ];
    if !works(Command::new("systemd-run").args(scope)) {
        return Some(NO_SYSTEMD.into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_command_gets_only_what_windows_and_git_bash_need() {
        let t = tempfile::tempdir().unwrap();
        let sb = Sandbox {
            root: t.path().join("p"),
            real_home: t.path().join("home"),
            data: t.path().join("data"),
            net: false,
        };
        let wilco = |k: &str| match k {
            "SystemRoot" | "windir" => Some("C:/Windows".to_string()),
            "SystemDrive" => Some("C:".to_string()),
            "ComSpec" => Some("C:/Windows/System32/cmd.exe".to_string()),
            "PATHEXT" => Some(".COM;.EXE;.BAT;.CMD".to_string()),
            "PATH" => Some(r"C:\Python\Scripts;C:\Python;;C:\WINDOWS\system32".into()),
            "ProgramFiles" => Some(r"C:\Program Files".into()),
            "ProgramFiles(x86)" | "ProgramData" | "PROCESSOR_ARCHITECTURE" | "OS" => {
                Some("y".into())
            }
            "NUMBER_OF_PROCESSORS" => Some("8".into()),
            "WILCO_TEST_MARKER" | "GITHUB_TOKEN" | "USERPROFILE" => Some("x".into()),
            _ => None,
        };
        let tmp = sb.data.join("tmp/u");
        let env = windows_env(&sb, &tmp, Path::new("/g/bin/bash.exe"), &wilco);
        let mut keys: Vec<&str> = env.iter().map(|(k, _)| *k).collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "APPDATA",
                "CARGO_TERM_COLOR",
                "CLICOLOR_FORCE",
                "ComSpec",
                "EDITOR",
                "FORCE_COLOR",
                "GIT_PAGER",
                "HOME",
                "LANG",
                "LOCALAPPDATA",
                "NUMBER_OF_PROCESSORS",
                "OS",
                "PAGER",
                "PATH",
                "PATHEXT",
                "PROCESSOR_ARCHITECTURE",
                "ProgramData",
                "ProgramFiles",
                "ProgramFiles(x86)",
                "SystemDrive",
                "SystemRoot",
                "TEMP",
                "TERM",
                "TMP",
                "USERPROFILE",
                "__COMPAT_LAYER",
                "windir"
            ]
        );
        let get = |k: &str| env.iter().find(|(n, _)| *n == k).unwrap().1.clone();
        let home = sb.data.join("home");
        assert_eq!(get("HOME"), home.display().to_string());
        assert_eq!(get("USERPROFILE"), home.display().to_string());
        assert!(Path::new(&get("APPDATA")).starts_with(&home));
        assert!(Path::new(&get("LOCALAPPDATA")).starts_with(&home));
        assert_eq!(get("TEMP"), tmp.display().to_string());
        assert_eq!(get("TMP"), tmp.display().to_string());
        assert_eq!(get("__COMPAT_LAYER"), "RunAsInvoker");
        assert_eq!(get("ComSpec"), "C:/Windows/System32/cmd.exe");
        assert_eq!(get("ProgramFiles"), r"C:\Program Files");
        let path: Vec<String> = get("PATH").split(';').map(String::from).collect();
        let g = Path::new("/g");
        assert_eq!(
            path,
            [
                g.join("usr").join("bin"),
                g.join("mingw64").join("bin"),
                g.join("cmd"),
                // the person's own PATH after Git's: a PATH is no secret, and tools must be found
                Path::new(r"C:\Python\Scripts").to_path_buf(),
                Path::new(r"C:\Python").to_path_buf(),
                // Windows' own folder once, however each names it
                Path::new(r"C:\WINDOWS\system32").to_path_buf(),
            ]
            .map(|p| p.display().to_string())
        );
        // toolchains keep working: their homes pass through, and their bins are on the PATH
        let cargo = t.path().join("cargo");
        fs::create_dir_all(cargo.join("bin")).unwrap();
        let tools = |k: &str| match k {
            "CARGO_HOME" => Some(cargo.display().to_string()),
            "RUSTUP_HOME" => Some("D:/rustup".to_string()),
            k => wilco(k),
        };
        let env = windows_env(&sb, &tmp, Path::new("/g/bin/bash.exe"), &tools);
        let get = |k: &str| env.iter().find(|(n, _)| *n == k).map(|v| v.1.clone());
        assert_eq!(get("CARGO_HOME"), Some(cargo.display().to_string()));
        assert_eq!(get("RUSTUP_HOME").as_deref(), Some("D:/rustup"));
        assert!(get("PATH")
            .unwrap()
            .split(';')
            .any(|p| Path::new(p) == cargo.join("bin")));
    }

    #[test]
    fn temp_folders_a_dead_wilco_left_are_swept_and_live_ones_kept() {
        let t = tempfile::tempdir().unwrap();
        let tmp = t.path().join("tmp");
        for u in ["wilco-shop-p-0", "wilco-shop-p-1", "wilco-shop-p-2"] {
            fs::create_dir_all(tmp.join(u).join("x")).unwrap();
        }
        sweep_tmp(&tmp, &["wilco-shop-p-1".to_string()]);
        let left: Vec<_> = fs::read_dir(&tmp)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["wilco-shop-p-1"]);
        sweep_tmp(&t.path().join("none"), &[]);
    }

    #[test]
    fn git_bash_is_found_where_git_for_windows_puts_it() {
        let env = |k: &str| match k {
            "ProgramFiles" => Some(r"C:\Program Files".to_string()),
            "LocalAppData" => Some(r"C:\Users\ana\AppData\Local".to_string()),
            "PATH" => Some(r"C:\Windows\System32;D:\Tools\Git\cmd".to_string()),
            _ => None,
        };
        let program_files = Path::new(r"C:\Program Files")
            .join("Git")
            .join("bin")
            .join("bash.exe");
        let pf = program_files.to_str().unwrap().to_string();
        let found = git_bash_on(&env, &|p: &Path| p.to_str() == Some(pf.as_str()));
        assert_eq!(found, Some(program_files));
        let local = Path::new(r"C:\Users\ana\AppData\Local")
            .join("Programs")
            .join("Git")
            .join("bin")
            .join("bash.exe");
        let l = local.to_str().unwrap().to_string();
        assert_eq!(
            git_bash_on(&env, &|p: &Path| p.to_str() == Some(l.as_str())),
            Some(local)
        );
        // a Git for Windows elsewhere, found by the git.exe on PATH: its bin beside cmd
        let cmd = Path::new(r"D:\Tools\Git\cmd");
        let (git, bash) = (
            cmd.join("git.exe"),
            cmd.join("..").join("bin").join("bash.exe"),
        );
        let (g, b) = (
            git.to_str().unwrap().to_string(),
            bash.to_str().unwrap().to_string(),
        );
        let on_path =
            move |p: &Path| p.to_str() == Some(g.as_str()) || p.to_str() == Some(b.as_str());
        assert_eq!(git_bash_on(&env, &on_path), Some(bash));
        // WSL's bash in System32 is never Git's
        let wsl = Path::new(r"C:\Windows\System32").join("bash.exe");
        let w = wsl.to_str().unwrap().to_string();
        assert_eq!(
            git_bash_on(&env, &move |p: &Path| p.to_str() == Some(w.as_str())),
            None
        );
        assert_eq!(git_bash_on(&|_: &str| None, &|_: &Path| true), None);
        assert_eq!(
            NO_GIT_BASH,
            "The workshop on Windows needs Git for Windows, which brings bash. Install it with: winget install Git.Git"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_line_is_sandbox_exec_with_the_profile_and_a_clean_environment() {
        let (_t, sb) = layout();
        prepare(&sb).unwrap();
        let l = line(&sb, "u", &sb.root, &["-c", "true"]);
        assert_eq!(&l[..2], ["/usr/bin/sandbox-exec", "-p"]);
        let root = crate::platform::fs::canonical(&sb.root).unwrap();
        let tmp = crate::platform::fs::canonical(&sb.data)
            .unwrap()
            .join("tmp/u");
        assert_eq!(
            l[2],
            crate::workshop::seatbelt::profile(
                &Sandbox {
                    root: root.clone(),
                    real_home: sb.real_home.clone(),
                    data: crate::platform::fs::canonical(&sb.data).unwrap(),
                    net: false,
                },
                &tmp,
                &toolchains(&sb.real_home).0
            )
        );
        assert_eq!(&l[3..5], ["/usr/bin/env", "-i"]);
        assert!(l.contains(&format!("HOME={}/.wilco/home", root.display())));
        assert!(l.contains(&format!("TMPDIR={}", tmp.display())));
        assert!(tmp.is_dir(), "each command's temp folder is there, empty");
        // another command beside it has its own, and its end takes only its own
        fs::write(tmp.join("left"), "").unwrap();
        line(&sb, "v", &sb.root, &[]);
        assert!(tmp.join("left").exists(), "a running command's files stay");
        ended("v");
        assert!(!tmp.with_file_name("v").exists() && tmp.join("left").exists());
        line(&sb, "u", &sb.root, &[]);
        assert!(
            !tmp.join("left").exists(),
            "a new command with the name starts empty"
        );
        ended("u");
        assert!(!tmp.exists(), "the folder goes when its command ends");
        assert_eq!(
            &l[l.len() - 5..],
            ["/bin/bash", "--noprofile", "--norc", "-c", "true"]
        );
    }
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use std::process::Command;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_scope_on_its_way_up_or_down_counts_as_live() {
        let line = |active: &str, sub: &str| {
            format!("wilco-shop-a1-7.scope loaded {active} {sub} cargo build\n")
        };
        for (active, sub) in [
            ("active", "running"),
            ("activating", "start"),
            ("deactivating", "stop-sigterm"),
            ("reloading", "reload"),
        ] {
            assert!(any_live(&line(active, sub)), "{active}");
        }
        for (active, sub) in [("inactive", "dead"), ("failed", "failed")] {
            assert!(!any_live(&line(active, sub)), "{active}");
        }
        assert!(!any_live(""));
        let both = line("inactive", "dead") + &line("deactivating", "stop-sigkill");
        assert!(any_live(&both), "one live scope among the gone ones");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_refused_namespace_says_apparmor_or_the_kernel() {
        let ubuntu = "bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted\n";
        assert_eq!(userns_refusal(ubuntu, true), Some(NO_USERNS_APPARMOR));
        assert_eq!(userns_refusal(ubuntu, false), Some(NO_USERNS));
        let off = "bwrap: No permissions to create new namespace, likely because the kernel does not allow non-privileged user namespaces.\n";
        assert_eq!(userns_refusal(off, false), Some(NO_USERNS));
        assert_eq!(userns_refusal("", true), None);
        assert_eq!(
            userns_refusal("bwrap: execvp true: No such file or directory\n", true),
            None
        );
        assert!(userns_refused(NO_USERNS) && userns_refused(NO_USERNS_APPARMOR));
        // an AppImage or a source build has no /usr/share/wilco: the fix line must not rely on it
        for line in [
            NO_USERNS_APPARMOR,
            crate::workshop::net::APPARMOR_STOPS_PASTA,
        ] {
            assert!(!line.contains("/usr/share/wilco") && line.contains("Troubleshooting"));
        }
        assert!(!userns_refused(NO_BWRAP));
    }

    #[cfg(target_os = "linux")]
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[cfg(unix)]
    fn layout() -> (tempfile::TempDir, Sandbox) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("linia-invoices");
        let home = t.path().join("home");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join(".wilco/home")).unwrap();
        let sb = Sandbox {
            root,
            real_home: home,
            data: t.path().join("data/workshop/linia"),
            net: false,
        };
        (t, sb)
    }

    #[cfg(target_os = "linux")]
    /// A made-up host: merged /usr except /lib64, and two of the secrets.
    fn fake_host(p: &str) -> Option<Option<String>> {
        match p {
            "/bin" | "/sbin" => Some(Some("usr/bin".into())),
            "/lib" => Some(Some("usr/lib".into())),
            "/etc/shadow" | "/etc/ssh" => Some(None),
            _ => None,
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args([
                "-c",
                "user.name=Linia",
                "-c",
                "user.email=linia@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status_held()
            .unwrap();
        assert!(ok.success(), "git {args:?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn bwrap_args_are_exact() {
        let (_t, sb) = layout();
        fs::create_dir_all(sb.real_home.join(".rustup")).unwrap();
        fs::create_dir_all(sb.real_home.join(".cargo/bin")).unwrap();
        let node = sb.real_home.join(".local/share/mise/installs/node");
        fs::create_dir_all(node.join("9.11.2/bin")).unwrap();
        fs::create_dir_all(node.join("22.3.0/bin")).unwrap();
        symlink(node.join("9.11.2"), node.join("latest")).unwrap();
        let h = sb.real_home.display().to_string();
        let r = sb.root.display().to_string();
        let lang = std::env::var("LANG").unwrap_or_else(|_| "C.UTF-8".into());
        let n22 = format!("{h}/.local/share/mise/installs/node/22.3.0");
        let want: Vec<String> = [
            "--die-with-parent",
            "--new-session",
            "--unshare-all",
            "--unshare-user",
            "--disable-userns",
            "--clearenv",
            "--setenv",
            "PATH",
            &format!("{h}/.cargo/bin:{n22}/bin:/usr/local/bin:/usr/bin:/bin"),
            "--setenv",
            "HOME",
            &format!("{r}/.wilco/home"),
            "--setenv",
            "TERM",
            "xterm-256color",
            "--setenv",
            "LANG",
            &lang,
            "--setenv",
            "CARGO_TERM_COLOR",
            "always",
            "--setenv",
            "FORCE_COLOR",
            "1",
            "--setenv",
            "CLICOLOR_FORCE",
            "1",
            "--setenv",
            "PAGER",
            "cat",
            "--setenv",
            "GIT_PAGER",
            "cat",
            "--setenv",
            "EDITOR",
            "false",
            "--setenv",
            "RUSTUP_HOME",
            &format!("{h}/.rustup"),
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/bin",
            "/sbin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--ro-bind",
            "/etc",
            "/etc",
            "--ro-bind",
            "/dev/null",
            "/etc/shadow",
            "--tmpfs",
            "/etc/ssh",
            "--ro-bind-try",
            "/opt",
            "/opt",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--tmpfs",
            "/var/tmp",
            "--tmpfs",
            "/run",
            "--ro-bind",
            &format!("{h}/.rustup"),
            &format!("{h}/.rustup"),
            "--ro-bind",
            &format!("{h}/.cargo/bin"),
            &format!("{h}/.cargo/bin"),
            "--ro-bind",
            &n22,
            &n22,
            "--bind",
            &r,
            &r,
            "--ro-bind",
            &format!("{r}/.git"),
            &format!("{r}/.git"),
            "--ro-bind",
            &format!("{r}/.wilco"),
            &format!("{r}/.wilco"),
            "--bind",
            &format!("{r}/.wilco/home"),
            &format!("{r}/.wilco/home"),
            "--remount-ro",
            "/",
            "--chdir",
            &format!("{r}/src"),
        ]
        .map(String::from)
        .into();
        assert_eq!(args_on(&sb, &sb.root.join("src"), &fake_host), want);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn net_shares_pastas_namespace_as_the_person_and_brings_its_resolver() {
        let (_t, mut sb) = layout();
        sb.net = true;
        let a = bwrap_args(&sb, &sb.root);
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        assert_eq!(
            a[5..12],
            s(&[
                "--share-net",
                "--uid",
                &uid.to_string(),
                "--gid",
                &gid.to_string(),
                "--cap-drop",
                "ALL"
            ])
        );
        let conf = sb.data.join("resolv.conf").display().to_string();
        let i = a
            .iter()
            .position(|x| *x == conf)
            .expect("resolv.conf bound");
        assert_eq!(a[i - 1], "--ro-bind");
        assert_eq!(
            Ok(PathBuf::from(&a[i + 1])),
            resolver_dest(Path::new("/etc/resolv.conf"))
        );
        sb.net = false;
        assert!(!bwrap_args(&sb, &sb.root).contains(&conf));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resolver_goes_where_the_link_points_or_says_why_not() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("stub-resolv.conf");
        fs::write(&real, "nameserver 127.0.0.53\n").unwrap();
        symlink("stub-resolv.conf", t.path().join("good")).unwrap();
        symlink("gone.conf", t.path().join("dangling")).unwrap();
        assert_eq!(resolver_dest(&t.path().join("good")), Ok(real));
        assert_eq!(
            resolver_dest(&t.path().join("dangling")),
            Err(NO_RESOLVER.to_string())
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn secrets_are_masked_only_when_present() {
        let (_t, sb) = layout();
        let a = args_on(&sb, &sb.root, &fake_host);
        for f in MASK_FILES.iter().chain(MASK_DIRS.iter()) {
            let present = matches!(*f, "/etc/shadow" | "/etc/ssh");
            assert_eq!(a.iter().any(|x| x == f), present, "{f}");
        }
        let a = bwrap_args(&sb, &sb.root);
        for f in MASK_FILES.iter().chain(MASK_DIRS.iter()) {
            assert_eq!(a.iter().any(|x| x == f), Path::new(f).exists(), "{f}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn toolchains_bound_read_only_when_present() {
        let (_t, sb) = layout();
        let a = bwrap_args(&sb, &sb.root);
        let home = sb.real_home.display().to_string();
        assert!(!a.iter().any(|x| x.starts_with(&home)), "{a:?}");
        assert!(!a.contains(&"RUSTUP_HOME".to_string()));
        assert!(a.contains(&"/usr/local/bin:/usr/bin:/bin".to_string()));
        fs::create_dir_all(sb.real_home.join(".cargo/bin")).unwrap();
        let a = bwrap_args(&sb, &sb.root);
        let bin = format!("{home}/.cargo/bin");
        let i = a.iter().position(|x| *x == bin).unwrap();
        assert_eq!(a[i - 1], "--ro-bind");
        assert_eq!(a[i + 1], bin);
        assert!(!a.contains(&"RUSTUP_HOME".to_string()));
    }

    /// Every OS: a name a live command has is refused to a second until the first ends.
    #[test]
    fn a_live_unit_name_is_never_given_to_a_second_command() {
        let u = "wilco-shop-claim-test-0";
        claim(u).unwrap();
        assert!(claim(u).is_err_and(|e| e.contains("still running")));
        ended(u);
        claim(u).unwrap();
        ended(u);
    }

    fn sandbox_at(t: &Path, root: PathBuf) -> Sandbox {
        Sandbox {
            root,
            real_home: t.join("home"),
            data: t.join("data/workshop/p"),
            net: true,
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_command_reaped_is_forgotten_so_its_number_is_never_signalled() {
        let mut c = Command::new("sleep");
        c.arg("30");
        harden(&mut c);
        let mut child = crate::platform::process::spawn(&mut c).unwrap();
        started("wilco-shop-forget-0", &child).unwrap();
        assert!(scope(&["is-active"], "wilco-shop-forget-0"));
        child.kill().unwrap();
        child.wait().unwrap();
        ended("wilco-shop-forget-0");
        let known = GROUPS
            .lock()
            .unwrap()
            .iter()
            .any(|(u, _)| u == "wilco-shop-forget-0");
        assert!(!known, "a later Stop finds nothing to signal");
    }

    /// On CI only (never the person's own reports): the newest crash report of a shell tool,
    /// its exception and termination lines.
    #[cfg(target_os = "macos")]
    fn crash_reason() -> String {
        if std::env::var_os("CI").is_none() {
            return String::new();
        }
        let Some(dir) =
            std::env::var_os("HOME").map(|h| Path::new(&h).join("Library/Logs/DiagnosticReports"))
        else {
            return String::new();
        };
        let newest = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                ["env", "bash", "sandbox-exec", "nc"]
                    .iter()
                    .any(|p| n.starts_with(p))
            })
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
        let Some(r) = newest else {
            return String::new();
        };
        let text = fs::read_to_string(r.path()).unwrap_or_default();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| {
                ["asi", "termination", "exception", "indicator"]
                    .iter()
                    .any(|k| l.to_lowercase().contains(k))
            })
            .take(12)
            .collect();
        format!(", {}: {lines:?}", r.file_name().to_string_lossy())
    }

    /// On CI only: what the sandbox denied nc, bash and env in the last minute, by the log.
    #[cfg(target_os = "macos")]
    fn denials() -> Vec<String> {
        if std::env::var_os("CI").is_none() {
            return vec![];
        }
        let who = ["nc", "bash", "env", "printf"]
            .map(|p| format!(r#"eventMessage CONTAINS "Sandbox: {p}(""#))
            .join(" OR ");
        let o = crate::platform::process::output(Command::new("/usr/bin/log").args([
            "show",
            "--style",
            "compact",
            "--last",
            "1m",
            "--predicate",
            &who,
        ]));
        let text = o
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let lines: Vec<String> = text
            .lines()
            .filter(|l| l.contains("deny"))
            .map(|l| l.split("Sandbox: ").last().unwrap_or(l).to_string())
            .collect();
        lines[lines.len().saturating_sub(20)..].to_vec()
    }

    /// The exit of `command` run for real in `sb`'s sandbox, and what it said.
    #[cfg(target_os = "macos")]
    fn ran_in(sb: &Sandbox, command: &str) -> (Option<i32>, String) {
        ran_checked(sb, command, false)
    }

    /// [`ran_in`] for a command that must succeed: any other end is traced too.
    #[cfg(target_os = "macos")]
    fn ran_ok(sb: &Sandbox, command: &str) -> (Option<i32>, String) {
        ran_checked(sb, command, true)
    }

    #[cfg(target_os = "macos")]
    fn ran_checked(sb: &Sandbox, command: &str, must_pass: bool) -> (Option<i32>, String) {
        // a unit of its own: tests run side by side, and the end of one run kills its unit's
        // process group, which with a shared name was another test's still-running command
        static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = RUNS.fetch_add(1, Ordering::SeqCst);
        let mut log = Vec::new();
        let r = run(
            sb,
            &format!("wilco-shop-test-{n}"),
            &sb.root,
            command,
            &Deadline::in_(Duration::from_secs(30)),
            &AtomicBool::new(false),
            &mut log,
            &mut |_| {},
        )
        .unwrap();
        // why it ended too, when it did not end by itself
        let why = r
            .why
            .as_ref()
            .map(|w| format!(" ({w}, after {} ms)", r.ms))
            .unwrap_or_default();
        // a signal it died of, with on CI the reason macOS gave in its crash report and what
        // sandbox-exec's trace says the same run needed
        let failed = r.signal.is_some() || (must_pass && r.exit != Some(0));
        let why = match failed {
            true => {
                let sig = r.signal;
                let reason = crash_reason();
                let trace = tempfile::NamedTempFile::new().unwrap();
                let rule = format!(
                    "\n(trace {})",
                    crate::workshop::seatbelt::quote(trace.path())
                );
                PROFILE_TAIL.with(|t| *t.borrow_mut() = rule);
                let again = run(
                    sb,
                    &format!("wilco-shop-test-{n}-trace"),
                    &sb.root,
                    command,
                    &Deadline::in_(Duration::from_secs(30)),
                    &AtomicBool::new(false),
                    &mut Vec::new(),
                    &mut |_| {},
                );
                PROFILE_TAIL.with(|t| t.borrow_mut().clear());
                let traced = fs::read_to_string(trace.path()).unwrap_or_default();
                let needed: Vec<&str> = traced
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .take(40)
                    .collect();
                format!(
                    "{why} (signal {sig:?}{reason}; traced run: {:?}; trace: {needed:?}; denied: {:?})",
                    again.map(|r| (r.exit, r.signal, r.head)),
                    denials()
                )
            }
            false => why,
        };
        (r.exit, format!("{}{}{why}", r.head, r.tail))
    }

    /// Real sandbox-exec, on a Mac (CI): a project reached through a link (a temp folder's
    /// /var is really /private/var) runs its commands like any other.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_project_named_through_a_link_still_runs_its_commands() {
        let t = tempfile::tempdir().unwrap();
        assert!(t.path().starts_with("/var"), "{}", t.path().display());
        let root = t.path().join("kite");
        fs::create_dir_all(&root).unwrap();
        for net in [false, true] {
            let sb = Sandbox {
                net,
                ..sandbox_at(t.path(), root.clone())
            };
            prepare(&sb).unwrap();
            assert_eq!(
                ran_in(&sb, "echo hi"),
                (Some(0), "hi\n".into()),
                "net {net}"
            );
        }
    }

    /// A command that connects to the unix socket at `path` and sends "x": macOS's nc can't
    /// (`nc -z -U` exits 1 without trying), so perl does it, and says why when refused.
    #[cfg(target_os = "macos")]
    fn unix_connect(path: &str) -> String {
        format!(
            r#"perl -MIO::Socket::UNIX -e '$s = IO::Socket::UNIX->new(Peer => "{path}") or die "$!\n"; print $s "x"'"#
        )
    }

    /// Real sandbox-exec, on a Mac (CI): Wilco's data is always under ~/Library/Application
    /// Support, with a space; a command runs from there, in a project named with an accent.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_command_runs_with_wilcos_data_in_application_support() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("My Projects").join("linia é");
        fs::create_dir_all(&root).unwrap();
        let sb = Sandbox {
            data: t.path().join("Application Support/wilco é/workshop/linia"),
            ..sandbox_at(t.path(), root.clone())
        };
        prepare(&sb).unwrap();
        assert_eq!(
            ran_in(&sb, "echo hi > made.txt; cat made.txt"),
            (Some(0), "hi\n".into())
        );
        assert_eq!(fs::read_to_string(root.join("made.txt")).unwrap(), "hi\n");
    }

    /// Real sandbox-exec, on a Mac (CI): the internet on never reaches this computer itself.
    #[cfg(target_os = "macos")]
    #[test]
    fn with_the_internet_on_a_command_never_reaches_this_computer() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("kite");
        fs::create_dir_all(&root).unwrap();
        let sb = sandbox_at(t.path(), root.clone());
        prepare(&sb).unwrap();
        let v4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let v6 = std::net::TcpListener::bind("[::1]:0").unwrap();
        // a program's socket outside the project, as Docker's is
        let outside = std::os::unix::net::UnixListener::bind(t.path().join("docker.sock")).unwrap();
        let inside = std::os::unix::net::UnixListener::bind(root.join("app.sock")).unwrap();
        inside.set_nonblocking(true).unwrap();
        // this computer's own address as the network sees it is this computer too
        let ip = outside_address().expect("the runner has an address that is not loopback");
        let own = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let (v4p, v6p, ownp) = (
            v4.local_addr().unwrap().port(),
            v6.local_addr().unwrap().port(),
            own.local_addr().unwrap().port(),
        );
        // the project's own socket answers, and what was sent arrives
        let (ok, said) = ran_ok(&sb, &unix_connect("app.sock"));
        assert_eq!(ok, Some(0), "{said}");
        let (c, _) = inside.accept().expect("the connection arrived");
        c.set_nonblocking(false).unwrap();
        let mut got = String::new();
        std::io::Read::read_to_string(&mut &c, &mut got).unwrap();
        assert_eq!(got, "x");
        let refused = [
            format!("nc -z -w 3 127.0.0.1 {v4p}"),
            format!("nc -z -w 3 ::1 {v6p}"),
            format!("nc -z -w 3 localhost {v4p}"),
            format!("nc -z -w 3 {ip} {ownp}"),
            unix_connect(&t.path().join("docker.sock").display().to_string()),
        ];
        // refused by the sandbox: nc says so and exits, it never dies of a signal
        for r in &refused {
            let (exit, said) = ran_in(&sb, r);
            assert!(matches!(exit, Some(c) if c != 0), "{r}: {exit:?} {said}");
        }
        // with the internet off nothing at all, not even the project's own socket
        let off = Sandbox {
            net: false,
            ..sandbox_at(t.path(), root.clone())
        };
        for r in refused.iter().chain([&unix_connect("app.sock")]) {
            let (exit, said) = ran_in(&off, r);
            assert!(
                matches!(exit, Some(c) if c != 0),
                "internet off: {r}: {exit:?} {said}"
            );
        }
        assert!(
            inside.accept().is_err(),
            "the project's socket was reached with the internet off"
        );
        drop((v4, v6, own, outside, inside));
    }

    /// This computer's first address that is up and not loopback, as the network sees it.
    #[cfg(target_os = "macos")]
    fn outside_address() -> Option<std::net::Ipv4Addr> {
        let mut found = None;
        // SAFETY: the list getifaddrs gives is read, then freed once
        unsafe {
            let mut ifs: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut ifs) != 0 {
                return None;
            }
            let mut p = ifs;
            while !p.is_null() && found.is_none() {
                let a = (*p).ifa_addr;
                let up = (*p).ifa_flags & libc::IFF_UP as u32 != 0;
                if up && !a.is_null() && i32::from((*a).sa_family) == libc::AF_INET {
                    let sin = a as *const libc::sockaddr_in;
                    let ip = std::net::Ipv4Addr::from(u32::from_be((*sin).sin_addr.s_addr));
                    found = (!ip.is_loopback()).then_some(ip);
                }
                p = (*p).ifa_next;
            }
            libc::freeifaddrs(ifs);
        }
        found
    }

    /// Real sandbox-exec, on a Mac (CI): with the internet on, a command reaches the system's
    /// name lookup (mDNSResponder's socket) and nothing is denied it; with it off, refused.
    #[cfg(target_os = "macos")]
    #[test]
    fn with_the_internet_on_names_can_be_looked_up() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("kite");
        fs::create_dir_all(&root).unwrap();
        // connect only, nothing sent; the shell's pid stays perl's, to find its denials
        let connect = r#"echo $$; exec perl -MIO::Socket::UNIX -e 'IO::Socket::UNIX->new(Peer => "/var/run/mDNSResponder") or die "$!\n"'"#;
        for net in [true, false] {
            let sb = Sandbox {
                net,
                ..sandbox_at(t.path(), root.clone())
            };
            prepare(&sb).unwrap();
            let (exit, said) = ran_in(&sb, connect);
            let pid = said.lines().next().unwrap_or_default().trim().to_string();
            let denied: Vec<String> = denials()
                .into_iter()
                .filter(|d| d.contains(&format!("({pid})")) && d.contains("mDNSResponder"))
                .collect();
            if net {
                assert_eq!(exit, Some(0), "{said} {denied:?}");
                assert!(denied.is_empty(), "{denied:?}");
            } else {
                assert!(matches!(exit, Some(c) if c != 0), "internet off: {said}");
            }
        }
    }

    /// Real sandbox-exec, on a Mac (CI), and no network needed: with the internet on, a
    /// connection out is let go. TEST-NET 192.0.2.1 never answers, so it times out or is
    /// unreachable, never refused by the sandbox (-G bounds the connect on macOS, -w doesn't).
    #[cfg(target_os = "macos")]
    #[test]
    fn with_the_internet_on_a_connection_out_is_let_go() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("kite");
        fs::create_dir_all(&root).unwrap();
        let sb = sandbox_at(t.path(), root);
        prepare(&sb).unwrap();
        let (exit, said) = ran_in(&sb, "nc -v -z -G 2 -w 2 192.0.2.1 9");
        assert!(matches!(exit, Some(c) if c != 0), "{exit:?} {said}");
        assert!(
            !said.contains("not permitted"),
            "the sandbox refused it: {said}"
        );
        assert!(
            ["timed out", "unreachable", "No route"]
                .iter()
                .any(|w| said.contains(w)),
            "a timeout or unreachable: {said}"
        );
        let denied = denials();
        assert!(
            !denied.iter().any(|d| d.contains("192.0.2.1")),
            "{denied:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn prepare_makes_the_protected_folders_and_refuses_links() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("barn-planner");
        fs::create_dir_all(&root).unwrap();
        let sb = sandbox_at(t.path(), root.clone());
        prepare(&sb).unwrap();
        assert!(root.join(".git").is_dir(), "an empty .git keeps the place");
        assert!(root.join(".wilco/home").is_dir());
        #[cfg(target_os = "linux")]
        assert_eq!(
            fs::read_to_string(sb.data.join("resolv.conf")).unwrap(),
            crate::workshop::net::resolv_conf()
        );
        // a Mac's command has a home in the data (its temp folder comes with its line)
        #[cfg(target_os = "macos")]
        assert!(sb.data.join("home").is_dir());
        // a real repo gets /.wilco/ excluded, once
        fs::remove_dir_all(root.join(".git")).unwrap();
        git(&root, &["init", "-q"]);
        prepare(&sb).unwrap();
        prepare(&sb).unwrap();
        let ex = fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(ex.matches("/.wilco/").count(), 1, "{ex}");

        let other = t.path().join("elsewhere");
        fs::create_dir_all(&other).unwrap();
        fs::remove_dir_all(root.join(".wilco")).unwrap();
        symlink(&other, root.join(".wilco")).unwrap();
        let e = prepare(&sb).unwrap_err();
        assert!(e.contains(".wilco") && e.contains("link"), "{e}");
    }

    #[test]
    fn exclude_goes_to_the_real_git_dir_of_worktrees_and_separate_repos() {
        let t = tempfile::tempdir().unwrap();
        let main = t.path().join("barn-planner");
        fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "start"]);
        git(&main, &["worktree", "add", "-q", "../barn-wt"]);
        let wt = t.path().join("barn-wt");
        assert!(wt.join(".git").is_file());
        prepare(&sandbox_at(t.path(), wt.clone())).unwrap();
        let ex = fs::read_to_string(main.join(".git/info/exclude")).unwrap();
        assert_eq!(ex.matches("/.wilco/").count(), 1, "{ex}");
        assert!(wt.join(".wilco/home").is_dir());

        // a submodule's .git is the same kind of gitdir file
        let sep = t.path().join("modules/linia.git");
        let sub = t.path().join("linia");
        fs::create_dir_all(t.path().join("modules")).unwrap();
        git(
            t.path(),
            &[
                "init",
                "-q",
                &format!("--separate-git-dir={}", sep.display()),
                "linia",
            ],
        );
        assert!(sub.join(".git").is_file());
        prepare(&sandbox_at(t.path(), sub.clone())).unwrap();
        prepare(&sandbox_at(t.path(), sub)).unwrap();
        let ex = fs::read_to_string(sep.join("info/exclude")).unwrap();
        assert_eq!(ex.matches("/.wilco/").count(), 1, "{ex}");
    }

    #[test]
    fn prepare_refuses_roots_that_hold_home_tools_or_data() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        for p in [".rustup", ".cargo/registry"] {
            fs::create_dir_all(home.join(p)).unwrap();
        }
        let data = t.path().join("data/workshop/p");
        fs::create_dir_all(&data).unwrap();
        // /home and /tmp are Unix's
        let unix = ["/home", "/tmp"]
            .map(PathBuf::from)
            .into_iter()
            .filter(|_| cfg!(unix));
        for root in [
            home.join(".rustup"),
            home.join(".cargo/registry"),
            data.clone(),
            t.path().join("data"),
        ]
        .into_iter()
        .chain(unix)
        .chain(cfg!(target_os = "macos").then(|| PathBuf::from("/Users")))
        {
            let e = prepare(&sandbox_at(t.path(), root.clone())).unwrap_err();
            assert!(e.starts_with("Pick a project folder"), "{root:?}: {e}");
            assert!(!root.join(".wilco").exists(), "nothing made in {root:?}");
        }
    }

    #[test]
    fn unit_names_are_systemd_safe() {
        assert_eq!(
            unit("linia-invoices-0a1b2c", 3),
            "wilco-shop-linia-invoices-0a1b2c-3"
        );
        assert_eq!(unit("a b/é.x", 1), "wilco-shop-a-b---x-1");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn command_line_puts_the_scope_around_bwrap() {
        let (_t, sb) = layout();
        let c = command_line(&sb, "wilco-shop-x-1", &sb.root, "echo hi");
        let mut want = s(&[
            "systemd-run",
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "--unit=wilco-shop-x-1",
            "-p",
            "MemoryMax=6G",
            "-p",
            "MemorySwapMax=0",
            "-p",
            "CPUWeight=20",
            "-p",
            "TasksMax=512",
            "--",
            "bwrap",
        ]);
        want.extend(bwrap_args(&sb, &sb.root));
        want.extend(s(&[
            "--",
            "/bin/bash",
            "--noprofile",
            "--norc",
            "-c",
            "echo hi",
        ]));
        assert_eq!(c, want);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn net_puts_pasta_inside_the_scope_around_bwrap() {
        let (_t, mut sb) = layout();
        sb.net = true;
        let c = command_line(&sb, "wilco-shop-x-1", &sb.root, "echo hi");
        let i = c.iter().position(|x| x == "--").unwrap();
        assert_eq!(c[i - 1], "TasksMax=512");
        let mut inner = vec!["bwrap".to_string()];
        inner.extend(bwrap_args(&sb, &sb.root));
        inner.extend(s(&[
            "--",
            "/bin/bash",
            "--noprofile",
            "--norc",
            "-c",
            "echo hi",
        ]));
        let hosts = crate::workshop::net::hosts_or_all(crate::workshop::net::host_addresses());
        assert_eq!(c[i + 1..], crate::workshop::net::wrap(&hosts, inner));
        sb.net = false;
        let c = command_line(&sb, "wilco-shop-x-1", &sb.root, "echo hi");
        assert!(!c.iter().any(|x| x == "pasta" || x == "--share-net"));
    }

    fn ran(head: &str, tail: &str, left_out: u64, bytes: u64) -> Ran {
        Ran {
            exit: Some(0),
            signal: None,
            ms: 1500,
            why: None,
            head: head.into(),
            tail: tail.into(),
            left_out,
            bytes,
        }
    }

    #[test]
    fn for_model_fits_cap_and_says_what_was_cut() {
        let short = for_model(&ran("ok\n", "", 0, 3));
        assert_eq!(short, "exit 0 after 1.5 s\nok\n");
        let big = "é".repeat(100 * 1024 / 2);
        let r = ran(
            &big,
            &big,
            300 * 1024 * 1024,
            300 * 1024 * 1024 + 200 * 1024,
        );
        let m = for_model(&r);
        assert!(m.chars().count() <= crate::work::CAP, "{}", m.len());
        assert!(m.starts_with("exit 0 after 1.5 s\n"));
        let shown = (1500 + 4000) * 2;
        let cut = (r.bytes - shown).div_ceil(1024);
        assert!(m.contains(&format!("… {cut} KB left out …")), "{m:.200}");
        assert!(m.contains(&"é".repeat(1500)) && !m.contains(&"é".repeat(4001)));
        let mut stopped = ran("x", "", 0, 1);
        stopped.why = Some("Stopped".into());
        stopped.exit = None;
        assert_eq!(for_model(&stopped), "Stopped\nx");
    }

    #[test]
    fn for_model_counts_cut_bytes_on_the_raw_output() {
        // 2,000 invalid bytes read as 2,000 replacement characters (3 bytes each)
        let head = "\u{fffd}".repeat(2000);
        let m = for_model(&ran(&head, "", 0, 2000));
        assert!(
            m.ends_with("\n… 1 KB left out …\n"),
            "{:?}",
            &m[m.len() - 40..]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_syscall_fails_the_spawn() {
        assert!(syscall_ok(0).is_ok() && syscall_ok(7).is_ok());
        let mut c = Command::new("/usr/bin/true");
        // SAFETY: only sets errno between fork and exec
        unsafe {
            c.pre_exec(|| {
                *libc::__errno_location() = libc::ENOSYS;
                syscall_ok(-1)
            });
        }
        let e = c.spawn_held().unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::ENOSYS), "{e}");
    }

    #[test]
    fn deadline_says_its_length() {
        let d = Deadline::in_(Duration::from_secs(600));
        assert!(!d.passed());
        d.extend(Duration::from_secs(600));
        assert_eq!(d.said(), "Stopped after 20 min");
        let d = Deadline::in_(Duration::ZERO);
        assert!(d.passed());
        assert_eq!(d.said(), "Stopped after 0 s");
    }

    #[test]
    fn deadline_says_what_is_left() {
        let d = Deadline::in_(Duration::from_secs(600));
        assert!((599..=600).contains(&d.left().as_secs()));
        d.extend(Duration::from_secs(600));
        assert!((1199..=1200).contains(&d.left().as_secs()));
        assert_eq!(Deadline::in_(Duration::ZERO).left(), Duration::ZERO);
    }
}
