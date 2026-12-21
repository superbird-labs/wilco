//! The sandbox every command runs in: bwrap inside its own systemd scope.
//!
//! The project is writable; its `.git` and `.wilco` are read-only mount
//! points (only `.wilco/home` is writable), so a command can neither write
//! nor remove nor replace them. Everything else is read-only or absent.
use std::fs;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

pub struct Sandbox {
    pub root: PathBuf,
    pub real_home: PathBuf,
    /// The project's data dir, outside the project.
    pub data: PathBuf,
    pub net: bool,
}

/// No swap: a runaway build would otherwise push the person's apps out to swap.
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
const MASK_FILES: [&str; 4] = [
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/sudoers",
    "/etc/security/opasswd",
];
const MASK_DIRS: [&str; 7] = [
    "/etc/sudoers.d",
    "/etc/ssh",
    "/etc/NetworkManager/system-connections",
    "/etc/wireguard",
    "/etc/ssl/private",
    "/etc/credstore",
    "/etc/credstore.encrypted",
];
const NO_BWRAP: &str = "The workshop needs bubblewrap (bwrap). Install the bubblewrap package.";
const NO_USERNS_APPARMOR: &str = "Ubuntu's AppArmor stops the workshop's sandbox. To allow it, follow Troubleshooting in the Wilco README (github.com/superbird-labs/wilco); it works for every kind of install.";
const NO_USERNS: &str = "This computer's kernel does not allow the workshop's sandbox. Ask an administrator to allow unprivileged user namespaces (user.max_user_namespaces above 0, kernel.unprivileged_userns_clone=1).";
const NO_RESOLVER: &str = "The internet cannot go on: /etc/resolv.conf points to a file that is not there. Check this computer's network settings, then turn the internet on again.";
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
    let root = s
        .root
        .canonicalize()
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

/// Where the sandbox's resolver file goes: bwrap cannot mount on a link, so
/// on the file the host's `/etc/resolv.conf` link points to.
fn resolver_dest(conf: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(conf).map_err(|_| NO_RESOLVER.to_string())
}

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
pub fn kill_leftover_scopes() -> bool {
    kill_scopes("wilco-shop-*")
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
fn any_live(listing: &str) -> bool {
    listing.lines().any(|l| {
        l.split_whitespace()
            .nth(2)
            .is_some_and(|st| LIVE.contains(&st))
    })
}

/// Kills the scopes matching `all` and waits up to 2 s; true when none is left.
fn kill_scopes(all: &str) -> bool {
    let gone = Instant::now() + Duration::from_secs(2);
    loop {
        scope(&["kill", "--signal=SIGKILL"], all);
        let live = Command::new("systemctl")
            .args(["--user", "list-units", "--all", "--no-legend", "--plain"])
            .arg(format!("{all}.scope"))
            .output()
            .map(|o| any_live(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or(false);
        if !live || Instant::now() > gone {
            return !live;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn bwrap_args(s: &Sandbox, cwd: &Path) -> Vec<String> {
    args_on(s, cwd, &on_host)
}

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
    let mut path: Vec<String> = bins.iter().map(|b| b.display().to_string()).collect();
    path.push("/usr/local/bin:/usr/bin:/bin".into());
    let root = s.root.display().to_string();
    let home = format!("{root}/.wilco/home");
    let lang = std::env::var("LANG").unwrap_or_else(|_| "C.UTF-8".into());
    add(&["--clearenv", "--setenv", "PATH", &path.join(":")]);
    add(&[
        "--setenv",
        "HOME",
        &home,
        "--setenv",
        "TERM",
        "xterm-256color",
    ]);
    add(&[
        "--setenv",
        "LANG",
        &lang,
        "--setenv",
        "CARGO_TERM_COLOR",
        "always",
    ]);
    add(&[
        "--setenv",
        "FORCE_COLOR",
        "1",
        "--setenv",
        "CLICOLOR_FORCE",
        "1",
    ]);
    // no pager or editor waits for keys that never come (commands and the person's shell alike)
    add(&[
        "--setenv",
        "PAGER",
        "cat",
        "--setenv",
        "GIT_PAGER",
        "cat",
        "--setenv",
        "EDITOR",
        "false",
    ]);
    let rustup = s.real_home.join(".rustup");
    if rustup.is_dir() {
        add(&["--setenv", "RUSTUP_HOME", &rustup.display().to_string()]);
    }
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

/// systemd-run + bwrap + `bash --noprofile --norc` followed by `bash_args`.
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

pub(crate) fn scope(action: &[&str], unit: &str) -> bool {
    Command::new("systemctl")
        .arg("--user")
        .args(action)
        .arg(format!("{unit}.scope"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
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
fn syscall_ok(r: libc::c_long) -> std::io::Result<()> {
    if r < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Ties the child to the spawning thread and keeps this process's fds and keys from it.
pub(crate) fn harden(cmd: &mut Command) {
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
    let argv = command_line(s, unit, cwd, command);
    let start = Instant::now();
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    harden(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start the sandbox: {e}."))?;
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
            let mut noise = crate::workshop::net::NoiseFilter::new(first);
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
    Ok(Ran {
        exit: status.code(),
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

/// A `missing()` answer that is the kernel or AppArmor refusing, not a missing program.
pub fn userns_refused(why: &str) -> bool {
    // the AppArmor line may carry the names of other profiles after it
    why == NO_USERNS || why.starts_with(NO_USERNS_APPARMOR)
}

pub fn missing() -> Option<String> {
    let works = |c: &mut Command| {
        c.stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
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
    match Command::new("bwrap")
        .args(bwrap)
        .stdout(Stdio::null())
        .output()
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
    use std::os::unix::fs::symlink;
    use std::process::Command;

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

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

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
            .status()
            .unwrap();
        assert!(ok.success(), "git {args:?}");
    }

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

    fn sandbox_at(t: &Path, root: PathBuf) -> Sandbox {
        Sandbox {
            root,
            real_home: t.join("home"),
            data: t.join("data/workshop/p"),
            net: true,
        }
    }

    #[test]
    fn prepare_makes_the_protected_folders_and_refuses_links() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("barn-planner");
        fs::create_dir_all(&root).unwrap();
        let sb = sandbox_at(t.path(), root.clone());
        prepare(&sb).unwrap();
        assert!(root.join(".git").is_dir(), "an empty .git keeps the place");
        assert!(root.join(".wilco/home").is_dir());
        assert_eq!(
            fs::read_to_string(sb.data.join("resolv.conf")).unwrap(),
            crate::workshop::net::resolv_conf()
        );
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
        for root in [
            PathBuf::from("/home"),
            PathBuf::from("/tmp"),
            home.join(".rustup"),
            home.join(".cargo/registry"),
            data.clone(),
            t.path().join("data"),
        ] {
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
        let e = c.spawn().unwrap_err();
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
