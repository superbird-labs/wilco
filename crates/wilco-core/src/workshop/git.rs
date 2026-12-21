//! Git on the host, for the git tool and the snapshots.
//!
//! The project's files and any nested repo are written by sandboxed commands,
//! so host git must never run a program they could name: hooks, filters,
//! fsmonitor, pagers, editors, diff drivers, signing, or a git inside a
//! nested repo. Host git refuses to change anything while the work tree
//! holds a nested repo or the index a gitlink.
//!
//! The check and the git call it guards are two steps: a sandboxed command
//! running between them could plant a `.git`. Within a job they cannot
//! overlap, because the job loop runs one tool call at a time (Task 9 keeps
//! it so: the git tool and `run` never run concurrently for one project).
//!
//! Filters and diff drivers switched on by `.git/info/attributes` and defined
//! in `.git/config` still run: no command can write either file (they belong
//! to the person), so they are outside the model's reach.
use crate::platform::process::HeldStart;
use crate::workshop::paths::Project;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Given to every host git as `-c`: beats repo config and anything it includes.
pub const FIXED: [&str; 32] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "protocol.allow=never",
    "core.sshCommand=false",
    "core.pager=cat",
    "core.editor=false",
    "core.askPass=",
    "credential.helper=",
    "diff.external=",
    "gpg.program=false",
    "commit.gpgSign=false",
    "tag.gpgSign=false",
    "core.untrackedCache=false",
    "sequence.editor=false",
    "log.showSignature=false",
    "merge.verifySignatures=false",
    "gpg.format=openpgp",
    "gpg.ssh.program=false",
    "gpg.x509.program=false",
    "gpg.ssh.defaultKeyCommand=",
    // only $GIT_DIR/info/attributes (written by no command) may name a filter
    // or diff driver; GIT_ATTR_SOURCE hides the project's .gitattributes
    "core.attributesFile=/dev/null",
    "core.alternateRefsCommand=",
    "uploadpack.packObjectsHook=",
    "core.gitProxy=",
    "interactive.diffFilter=",
    "diff.ignoreSubmodules=all",
    "submodule.recurse=false",
    "status.submoduleSummary=false",
    "user.useConfigOnly=true",
    "gc.auto=0",
    "maintenance.auto=false",
    "init.templateDir=",
];

/// Every hook event git knows (githooks(5)): `hook.<event>.enabled=false`
/// turns off the hooks set in config, which `core.hooksPath` does not cover.
const HOOK_EVENTS: [&str; 28] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

const LIMIT: Duration = Duration::from_secs(120);
pub(crate) const NESTED_MAX: usize = 200_000;
const DIFF_MAX: u64 = 8 << 20;
/// Subcommands that take paths or change the index or the work tree.
const WRITES: [&str; 14] = [
    "add",
    "commit",
    "mv",
    "rm",
    "restore",
    "switch",
    "reset",
    "clean",
    "stash",
    "checkout",
    "rebase",
    "merge",
    "cherry-pick",
    "revert",
];

const NO_NAME: &str = "Git does not know your name yet. In your own terminal run: git config --global user.name \"Your Name\" and git config --global user.email you@example.com";

/// The git dir: `<root>/.git`, or the dir a `gitdir:` file names (a worktree's own dir).
pub(crate) fn dir_of(root: &Path) -> PathBuf {
    let dot = root.join(".git");
    if dot.is_file() {
        if let Some(d) = fs::read_to_string(&dot)
            .ok()
            .and_then(|l| Some(root.join(l.strip_prefix("gitdir:")?.trim())))
        {
            return d;
        }
    }
    dot
}

/// Adds `/.wilco/` and `.wilco-*.tmp` to the repo's `info/exclude` (the common dir's, for a
/// worktree), once. Nothing when `root` is no repo.
pub(crate) fn exclude_wilco(root: &Path) -> std::io::Result<()> {
    if !is_repo(root) {
        return Ok(());
    }
    let dir = dir_of(root);
    let dir = match fs::read_to_string(dir.join("commondir")) {
        Ok(common) => dir.join(common.trim()),
        Err(_) => dir,
    };
    let ex = dir.join("info/exclude");
    let now = fs::read_to_string(&ex).unwrap_or_default();
    // Wilco's fake home, and a write's temp file a crash leaves behind
    let add: String = ["/.wilco/", ".wilco-*.tmp"]
        .iter()
        .filter(|w| !now.lines().any(|l| l == **w))
        .map(|w| format!("{w}\n"))
        .collect();
    if add.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(dir.join("info"))?;
    let sep = if now.is_empty() || now.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    fs::write(&ex, format!("{now}{sep}{add}"))
}

/// A folder holding only `git` -> `true`: host git's PATH and exec path. A
/// git it starts (in a nested repo, whose config a command wrote) does
/// nothing and says the repo is clean; any other program it looks up by name
/// is not found.
fn no_programs() -> Result<&'static Path, String> {
    static DIR: OnceLock<Option<tempfile::TempDir>> = OnceLock::new();
    // shortcut: the folder stays in the temp dir after Wilco quits, one per run
    DIR.get_or_init(|| {
        let d = tempfile::Builder::new()
            .prefix("wilco-git-")
            .tempdir()
            .ok()?;
        // shortcut: Windows gets no stand-in git (a link needs developer mode), so a nested
        // git host git starts fails instead of saying clean; submodules are ignored anyway
        #[cfg(unix)]
        std::os::unix::fs::symlink("/usr/bin/true", d.path().join("git")).ok()?;
        Some(d)
    })
    .as_ref()
    .map(|d| d.path())
    .ok_or_else(|| "Wilco could not prepare git: the temporary folder is not writable.".into())
}

/// The home git reads the person's own config from. Tests never see the real one.
fn home() -> Option<std::ffi::OsString> {
    #[cfg(test)]
    return Some(test_home().into());
    #[cfg(not(test))]
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
}

#[cfg(test)]
pub(crate) fn test_home() -> &'static Path {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| tempfile::tempdir().unwrap()).path()
}

/// The empty tree of the repo's hash: read as the project's .gitattributes.
fn empty_tree(dir: &Path) -> &'static str {
    let config = fs::read_to_string(dir.join("config"))
        .unwrap_or_default()
        .to_ascii_lowercase()
        .replace([' ', '\t'], "");
    if config.contains("objectformat=sha256") {
        "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321"
    } else {
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    }
}

/// A Mac's /usr/bin/git is a stand-in until Apple's command line tools are installed.
pub const NO_GIT: &str = "The workshop needs git: run xcode-select --install";

/// Whether the developer folder `xcode-select -p` printed (None: it failed) holds git.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn git_in(selected: Option<&[u8]>) -> bool {
    selected
        .map(|p| crate::platform::fs::path_from_bytes(p.trim_ascii()).join("usr/bin/git"))
        .is_some_and(|g| g.is_file())
}

/// Git for Windows' git.exe, from PATH: found once, then always that one.
#[cfg(windows)]
fn git_exe() -> Option<&'static Path> {
    static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .map(|d| d.join("git.exe"))
            .find(|g| g.is_file())
    })
    .as_deref()
}

/// Ok when host git can run here.
pub fn available() -> Result<(), String> {
    #[cfg(windows)]
    if git_exe().is_none() {
        return Err(crate::workshop::sandbox::NO_GIT_BASH.into());
    }
    #[cfg(target_os = "macos")]
    {
        // asked once: /usr/bin/git without the tools would offer to install them on every call
        static THERE: OnceLock<bool> = OnceLock::new();
        let there = THERE.get_or_init(|| {
            let o = Command::new("/usr/bin/xcode-select")
                .arg("-p")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output_held();
            git_in(
                o.ok()
                    .filter(|o| o.status.success())
                    .as_ref()
                    .map(|o| &o.stdout[..]),
            )
        });
        if !there {
            return Err(NO_GIT.into());
        }
    }
    Ok(())
}

pub const REPLACED: &str = "The project's .git folder was replaced while the workshop had it open, so Wilco's git won't touch it. Close the project in the workshop and open it again.";

/// What tells one git folder from another: its (device, inode) and when it was made.
type DirId = ((u64, u64), Option<std::time::SystemTime>);

/// The git folder of each project the workshop opened, held open on Unix: while we hold it its
/// inode number cannot be handed to a replacement (filesystems reuse freed numbers at once).
type Known = (DirId, Option<fs::File>);
static GIT_DIRS: std::sync::Mutex<BTreeMap<PathBuf, Known>> =
    std::sync::Mutex::new(BTreeMap::new());

fn id_of(dir: &Path) -> Option<DirId> {
    // a folder made in place of a deleted one may get its inode number: its birth time differs
    let born = std::fs::symlink_metadata(dir)
        .and_then(|m| m.created())
        .ok();
    Some((crate::platform::fs::file_id(dir)?, born))
}

/// Notes the project's git folder as it is now: a different one found later
/// (replaced in the person's own terminal while a sandbox could write it) is refused.
pub fn remember_git_dir(root: &Path) {
    let mut m = GIT_DIRS.lock().unwrap();
    let dir = dir_of(root);
    // the id comes from the opened folder itself, so it is the one held; a link is
    // not followed (it is its own id, and holds nothing)
    #[cfg(unix)]
    let held = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&dir)
            .ok()
    };
    // shortcut: nothing held on Windows, so only the birth time tells a replacement; hold a
    // handle (FILE_FLAG_BACKUP_SEMANTICS) if NTFS reuses ids that fast
    #[cfg(not(unix))]
    let held: Option<fs::File> = None;
    let id = match &held {
        #[cfg(unix)]
        Some(f) => f.metadata().ok().map(|md| {
            use std::os::unix::fs::MetadataExt;
            ((md.dev(), md.ino()), md.created().ok())
        }),
        _ => id_of(&dir),
    };
    match id {
        Some(id) => m.insert(root.to_path_buf(), (id, held)),
        None => m.remove(root),
    };
}

/// Whether the workshop holds this project's git folder.
pub fn knows_git_dir(root: &Path) -> bool {
    GIT_DIRS.lock().unwrap().contains_key(root)
}

/// Lets go of the project's git folder when the workshop closes it.
pub fn forget_git_dir(root: &Path) {
    GIT_DIRS.lock().unwrap().remove(root);
}

/// Host git in `root` with the fixed config and a clean environment. No shell.
fn command(root: &Path, args: &[&str]) -> Result<Command, String> {
    available()?;
    let dir = dir_of(root);
    if let Some((id, _)) = GIT_DIRS.lock().unwrap().get(root) {
        if id_of(&dir) != Some(*id) {
            return Err(REPLACED.into());
        }
    }
    let none = no_programs()?;
    #[cfg(unix)]
    let mut c = Command::new("/usr/bin/git");
    #[cfg(windows)]
    let mut c = Command::new(git_exe().ok_or(crate::workshop::sandbox::NO_GIT_BASH)?);
    c.env_clear();
    // Windows' own folder: without it a program can't load what it needs
    #[cfg(windows)]
    if let Some(r) = std::env::var_os("SystemRoot") {
        c.env("SystemRoot", r);
    }
    if let Some(h) = home() {
        c.env("HOME", h);
    }
    #[cfg(not(test))]
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        c.env("XDG_CONFIG_HOME", x);
    }
    c.env("PATH", none)
        .env("GIT_EXEC_PATH", none)
        .env("GIT_DIR", &dir)
        .env("GIT_WORK_TREE", root)
        .env("GIT_CEILING_DIRECTORIES", root.parent().unwrap_or(root))
        .env("GIT_ATTR_SOURCE", empty_tree(&dir))
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_PAGER", "cat")
        .env("GIT_EDITOR", "false")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("LC_ALL", "C")
        .current_dir(root)
        .stdin(Stdio::null());
    for kv in FIXED {
        c.arg("-c").arg(kv);
    }
    for e in HOOK_EVENTS {
        c.arg("-c").arg(format!("hook.{e}.enabled=false"));
    }
    let mut args = args.iter();
    if let Some(sub) = args.next() {
        c.arg(sub);
        match *sub {
            "diff" | "log" | "show" => {
                c.args(["--no-ext-diff", "--no-textconv", "--ignore-submodules=all"]);
            }
            "status" => {
                c.arg("--ignore-submodules=all");
            }
            _ => {}
        }
    }
    c.args(args);
    Ok(c)
}

pub(crate) const STOPPED: &str = "Stopped";

/// (exit code, stdout, stderr) of a finished git. On `stop` git gets
/// SIGTERM (it removes its lock files then), SIGKILL half a second later.
fn finish(
    c: Command,
    input: Option<&[u8]>,
    limit: Duration,
    stop: Option<&AtomicBool>,
) -> Result<(i32, Vec<u8>, String), String> {
    finish_to(c, input, None, limit, stop)
}

/// [`finish`], stdout written to `to` when given (then the stdout returned is empty).
fn finish_to(
    mut c: Command,
    input: Option<&[u8]>,
    to: Option<fs::File>,
    limit: Duration,
    stop: Option<&AtomicBool>,
) -> Result<(i32, Vec<u8>, String), String> {
    let fail = |e: std::io::Error| format!("Could not run git: {e}.");
    let piped = to.is_none();
    match to {
        Some(f) => c.stdout(f),
        None => c.stdout(Stdio::piped()),
    };
    c.stderr(Stdio::piped());
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = c.spawn_held().map_err(fail)?;
    if let Some(bytes) = input {
        let mut stdin = child.stdin.take().expect("piped");
        let bytes = bytes.to_vec();
        // a thread, so a git that writes before reading all its input can't block us
        std::thread::spawn(move || stdin.write_all(&bytes));
    }
    let drain = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut v = vec![];
            let _ = r.read_to_end(&mut v);
            v
        })
    };
    let out = match piped {
        true => drain(Box::new(child.stdout.take().expect("piped"))),
        false => drain(Box::new(std::io::empty())),
    };
    let err = drain(Box::new(child.stderr.take().expect("piped")));
    let end = Instant::now() + limit;
    let mut nap = Duration::from_millis(1);
    let mut stopped: Option<Instant> = None;
    let status = loop {
        if stopped.is_none() && stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
            crate::platform::process::terminate(child.id());
            stopped = Some(Instant::now());
        }
        if let Some(st) = child.try_wait().map_err(fail)? {
            if stopped.is_some() {
                return Err(STOPPED.into());
            }
            break st;
        }
        if stopped.is_some_and(|t| t.elapsed() > Duration::from_millis(500)) {
            let _ = child.kill();
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Git took longer than 2 minutes and was stopped.".into());
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(20));
    };
    Ok((
        status.code().unwrap_or(-1),
        out.join().unwrap_or_default(),
        String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned(),
    ))
}

/// git's own last `fatal:`/`error:` line (a usage hint may follow it), else
/// its last line, or a plain one when it said nothing.
pub(crate) fn last_line(args: &[&str], err: &str) -> String {
    let lines = || err.lines().rev().map(str::trim).filter(|l| !l.is_empty());
    lines()
        .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
        .or_else(|| lines().next())
        .map(String::from)
        .unwrap_or_else(|| format!("git {} failed.", args.first().unwrap_or(&"")))
}

/// stdout of a git that succeeded, else its error line.
fn text(args: &[&str], (code, out, err): (i32, Vec<u8>, String)) -> Result<String, String> {
    match code {
        0 => Ok(String::from_utf8_lossy(&out).into_owned()),
        _ => Err(last_line(args, &err)),
    }
}

/// One line ended by `sep` into `buf` (cleared, no `sep`), at most `cap` bytes
/// kept and the rest of the line skipped. None at the end; Some(true) when it was cut.
pub(crate) fn capped_line(
    r: &mut impl std::io::BufRead,
    buf: &mut Vec<u8>,
    cap: usize,
    sep: u8,
) -> std::io::Result<Option<bool>> {
    buf.clear();
    let (mut any, mut cut) = (false, false);
    loop {
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            return Ok(any.then_some(cut));
        }
        any = true;
        let (len, ends) = match chunk.iter().position(|b| *b == sep) {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        let room = cap.saturating_sub(buf.len());
        buf.extend_from_slice(&chunk[..len.min(room)]);
        cut |= len > room;
        r.consume(len + ends as usize);
        if ends {
            return Ok(Some(cut));
        }
    }
}

/// (exit code, lines as (bytes, cut), more came, stderr) of [`git_head`].
pub type Head = (i32, Vec<(Vec<u8>, bool)>, bool, String);

/// (exit code, the first `max` lines (ended by `sep`) of stdout each cut at
/// `cap` bytes, whether more came, stderr). git is killed once there are
/// enough lines, so a flood neither fills memory nor blocks.
pub fn git_head(
    root: &Path,
    args: &[&str],
    max: usize,
    cap: usize,
    sep: u8,
    stop: Option<&AtomicBool>,
) -> Result<Head, String> {
    use std::sync::{Arc, Mutex};
    let fail = |e: std::io::Error| format!("Could not run git: {e}.");
    let mut c = command(root, args)?;
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn_held().map_err(fail)?;
    let mut err = child.stderr.take().expect("piped");
    let err = std::thread::spawn(move || {
        let mut v = vec![];
        let _ = (&mut err).take(64 << 10).read_to_end(&mut v);
        let _ = std::io::copy(&mut err, &mut std::io::sink());
        v
    });
    // the watchdog kills only while git is not yet reaped: the lock keeps the pid ours
    let pid = child.id();
    let reaped = Arc::new(Mutex::new(false));
    let late = Arc::new(AtomicBool::new(false));
    let stopped = || stop.is_some_and(|s| s.load(Ordering::SeqCst));
    std::thread::scope(|sc| {
        {
            let (reaped, late) = (reaped.clone(), late.clone());
            sc.spawn(move || {
                let end = Instant::now() + LIMIT;
                loop {
                    std::thread::sleep(Duration::from_millis(20));
                    let done = reaped.lock().unwrap();
                    if *done {
                        return;
                    }
                    // reads take no locks (GIT_OPTIONAL_LOCKS=0), so SIGKILL leaves nothing behind
                    if stopped() {
                        crate::platform::process::kill(pid);
                        return;
                    }
                    if Instant::now() > end {
                        late.store(true, Ordering::SeqCst);
                        crate::platform::process::kill(pid);
                        return;
                    }
                }
            });
        }
        let mut out = std::io::BufReader::new(child.stdout.take().expect("piped"));
        let (mut lines, mut more, mut buf) = (vec![], false, vec![]);
        while let Some(cut) = capped_line(&mut out, &mut buf, cap, sep).map_err(fail)? {
            if lines.len() == max {
                more = true;
                let _ = child.kill();
                break;
            }
            lines.push((std::mem::take(&mut buf), cut));
        }
        drop(out);
        let status = {
            let mut done = reaped.lock().unwrap();
            let status = child.wait().map_err(fail);
            *done = true;
            status?
        };
        if stopped() {
            return Err(STOPPED.into());
        }
        if late.load(Ordering::SeqCst) {
            return Err("Git took longer than 2 minutes and was stopped.".into());
        }
        let err = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
        Ok((status.code().unwrap_or(0), lines, more, err))
    })
}

pub fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    text(args, git_raw(root, args, &[], None)?)
}

pub fn git_raw(
    root: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
    input: Option<&[u8]>,
) -> Result<(i32, Vec<u8>, String), String> {
    git_raw_until(root, args, env, input, None)
}

/// [`git_raw`] that stops git when `stop` is raised ("Stopped").
pub fn git_raw_until(
    root: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
    input: Option<&[u8]>,
    stop: Option<&AtomicBool>,
) -> Result<(i32, Vec<u8>, String), String> {
    let writes = args.first().is_some_and(|a| WRITES.contains(a));
    if writes {
        no_nested(root)?;
    }
    let was = writes.then(|| Was::now(root, env));
    let mut c = command(root, args)?;
    c.envs(env.iter().copied());
    let done = finish(c, input, LIMIT, stop);
    // reset, switch, restore --source, merge…: history can hold a gitlink
    if let Some(was) = was {
        if let Some(rel) = gitlink(root, env) {
            was.put_back(root, env);
            return Err(format!("{} {PUT_BACK}", nested_says(&rel)));
        }
    }
    done
}

/// A read-only git whose stdout goes straight into `to`: a blob of any size never sits in memory.
pub(crate) fn git_into(root: &Path, args: &[&str], to: fs::File) -> Result<(), String> {
    match finish_to(command(root, args)?, None, Some(to), LIMIT, None)? {
        (0, _, _) => Ok(()),
        (_, _, err) => Err(last_line(args, &err)),
    }
}

/// A git reading `from` as its stdin (a file of any size, never read into memory).
pub(crate) fn git_from(
    root: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
    from: fs::File,
) -> Result<(i32, Vec<u8>, String), String> {
    let mut c = command(root, args)?;
    c.envs(env.iter().copied()).stdin(from);
    finish(c, None, LIMIT, None)
}

/// After a refused git: the index, HEAD and branches are back, but files it
/// already wrote are not (the job's Undo restores them).
pub(crate) const PUT_BACK: &str = "Git's index, HEAD and branches are as they were, but files it already changed may not be; Undo puts the whole project back.";

/// The index, HEAD and branches before a git that changes them.
struct Was {
    index: Option<Vec<u8>>,
    head: Option<String>,
    branch: Option<String>,
    heads: BTreeMap<String, String>,
}

fn index_of(root: &Path, env: &[(&str, &OsStr)]) -> PathBuf {
    match env.iter().find(|(k, _)| *k == "GIT_INDEX_FILE") {
        Some((_, f)) => PathBuf::from(f),
        None => dir_of(root).join("index"),
    }
}

impl Was {
    fn now(root: &Path, env: &[(&str, &OsStr)]) -> Was {
        Was {
            index: fs::read(index_of(root, env)).ok(),
            head: head(root),
            branch: branch(root),
            heads: heads(root),
        }
    }

    fn put_back(&self, root: &Path, env: &[(&str, &OsStr)]) {
        let index = index_of(root, env);
        let _ = match &self.index {
            Some(bytes) => fs::write(&index, bytes),
            None => fs::remove_file(&index),
        };
        let _ = match (&self.branch, &self.head) {
            (Some(b), _) => git(root, &["symbolic-ref", "HEAD", &format!("refs/heads/{b}")]),
            (None, Some(h)) => git(root, &["update-ref", "--no-deref", "HEAD", h]),
            (None, None) => Ok(String::new()),
        };
        let now = heads(root);
        for b in now.keys().filter(|b| !self.heads.contains_key(*b)) {
            let _ = git(root, &["update-ref", "-d", &format!("refs/heads/{b}")]);
        }
        for (b, tip) in self.heads.iter().filter(|(b, t)| now.get(*b) != Some(t)) {
            let _ = git(root, &["update-ref", &format!("refs/heads/{b}"), tip]);
        }
    }
}

/// The first gitlink in the index `env` names, if any.
fn gitlink(root: &Path, env: &[(&str, &OsStr)]) -> Option<String> {
    let (_, out, _) = git_raw(root, &["ls-files", "-s", "-z"], env, None).ok()?;
    String::from_utf8_lossy(&out)
        .split('\0')
        .find(|r| r.starts_with("160000 "))
        .and_then(|r| r.split_once('\t'))
        .map(|(_, rel)| rel.to_string())
}

/// Refuses while the work tree holds a nested repo or the index a gitlink:
/// git would absorb a nested `.git` (moving a linked outside repo into ours),
/// write `core.worktree` into the repo a `gitdir:` file names, or stage a repo
/// whose config runs programs in the person's own git later.
pub(crate) fn no_nested(root: &Path) -> Result<(), String> {
    if let Some(rel) = find_nested(root, NESTED_MAX)? {
        return Err(nested_says(&crate::platform::fs::slashed(&rel)));
    }
    match gitlink(root, &[]) {
        Some(rel) => Err(nested_says(&rel)),
        None => Ok(()),
    }
}

pub(crate) fn nested_says(rel: &str) -> String {
    format!("{rel} has its own git folder. Wilco does not work on nested repositories.")
}

/// The folder of the first `.git` (folder, file or link) below the root,
/// links never followed; the root's own `.git` and `.wilco` and what git
/// ignores are skipped, and not counted toward the cap.
pub(crate) fn find_nested(root: &Path, cap: usize) -> Result<Option<PathBuf>, String> {
    // what git ignores, `add -A` skips: a nested repo in node_modules/ can't be absorbed
    let ignored = git(
        root,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
    )
    .unwrap_or_default();
    let ignored: std::collections::HashSet<&str> = ignored
        .split('\0')
        .map(|r| r.trim_end_matches('/'))
        .filter(|r| !r.is_empty())
        .collect();
    let mut dirs = vec![PathBuf::new()];
    let mut seen = 0;
    while let Some(rel) = dirs.pop() {
        let Ok(entries) = fs::read_dir(root.join(&rel)) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            if ignored.contains(&*rel.join(&name).to_string_lossy()) {
                continue;
            }
            let top = rel.as_os_str().is_empty();
            if top && (name == ".git" || name == ".wilco") {
                continue;
            }
            seen += 1;
            if seen > cap {
                return Err(
                    "The project has too many files for Wilco to check for nested repositories."
                        .into(),
                );
            }
            if name == ".git" {
                return Ok(Some(rel));
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(rel.join(name));
            }
        }
    }
    Ok(None)
}

/// The git tool's arguments: Ruling 4's refusals and every path inside the
/// project, by the same rules the approval check uses.
/// `add -f` is refused there, and here any word naming a path at or under a
/// nested repo, ignored or not (ignored ones don't stop [`no_nested`]).
pub fn check_args(args: &[String], p: &Project) -> Result<(), String> {
    if let Some(why) = crate::workshop::risk::judge_git(args, p).refused {
        return Err(why);
    }
    for a in args.iter().skip(1).filter(|a| !a.starts_with('-')) {
        let after = a.split_once(':').map(|(_, path)| path);
        for w in std::iter::once(a.as_str()).chain(after) {
            let Ok((_, rel)) = p.inside(w, crate::workshop::paths::Want::Read) else {
                continue;
            };
            let mut at = PathBuf::new();
            for c in rel.split('/').filter(|c| !c.is_empty()) {
                at.push(c);
                if fs::symlink_metadata(p.root.join(&at).join(".git")).is_ok() {
                    return Err(nested_says(&crate::platform::fs::slashed(&at)));
                }
            }
        }
    }
    Ok(())
}

/// A repo has a HEAD; the empty `.git` the sandbox keeps in place is none.
pub fn is_repo(root: &Path) -> bool {
    dir_of(root).join("HEAD").is_file()
}

/// Makes the repo, filling an existing empty `.git` in place.
pub fn init(p: &Project) -> Result<(), String> {
    if is_repo(&p.root) {
        return Ok(());
    }
    if !crate::workshop::sandbox::kill_project_scopes(p) {
        return Err(
            "Wilco could not stop this project's commands, so it did not set up git. Try again."
                .into(),
        );
    }
    let mut c = command(&p.root, &["init", "-q"])?;
    // with a work tree given, init would write core.worktree into the config
    c.env_remove("GIT_WORK_TREE");
    match finish(c, None, LIMIT, None)? {
        (0, _, _) => {}
        (_, _, err) => return Err(last_line(&["init"], &err)),
    }
    remember_git_dir(&p.root);
    exclude_wilco(&p.root).map_err(|e| format!("Could not set up git: {e}."))
}

pub fn head(root: &Path) -> Option<String> {
    let out = git(root, &["rev-parse", "-q", "--verify", "HEAD^{commit}"]).ok()?;
    Some(out.trim().to_string())
}

pub fn branch(root: &Path) -> Option<String> {
    let out = git(root, &["symbolic-ref", "-q", "--short", "HEAD"]).ok()?;
    Some(out.trim().to_string())
}

/// Branch name -> tip.
pub fn heads(root: &Path) -> BTreeMap<String, String> {
    let out = git(
        root,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname:strip=2)",
            "refs/heads",
        ],
    )
    .unwrap_or_default();
    out.lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(sha, name)| (name.to_string(), sha.to_string()))
        .collect()
}

pub fn identity(root: &Path) -> Result<(), String> {
    git(root, &["var", "GIT_AUTHOR_IDENT"])
        .map(|_| ())
        .map_err(|_| NO_NAME.into())
}

/// Untracked files past this are left out of every snapshot (and said so).
pub const UNTRACKED_MAX: u64 = 200 << 20;

/// The tree of the work tree as it is now, untracked files included, `.wilco`
/// left out. The repo's own index is never written.
pub fn tree_of_worktree(root: &Path, scratch: &Path) -> Result<String, String> {
    Ok(tree_of_worktree_big(root, scratch)?.0)
}

/// [`tree_of_worktree`], and the untracked files over [`UNTRACKED_MAX`] it left out.
pub fn tree_of_worktree_big(root: &Path, scratch: &Path) -> Result<(String, Vec<String>), String> {
    if !is_repo(root) {
        return Err(format!("{} is not a git repository.", root.display()));
    }
    let index = scratch.join("index");
    let real = dir_of(root).join("index");
    let copied = if real.is_file() {
        fs::copy(&real, &index).map(|_| ())
    } else {
        fs::remove_file(&index).or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        })
    };
    copied.map_err(|e| format!("Could not take a snapshot: {e}."))?;
    let env = [("GIT_INDEX_FILE", index.as_os_str())];
    let raw = |args: &[&str], input: Option<&[u8]>| match git_raw(root, args, &env, input)? {
        (0, out, _) => Ok(out),
        (_, _, err) => Err(last_line(args, &err)),
    };
    let untracked = raw(&["ls-files", "-z", "--others", "--exclude-standard"], None)?;
    let big: Vec<&[u8]> = untracked
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .filter(|r| {
            fs::symlink_metadata(root.join(crate::platform::fs::path_from_bytes(r)))
                .is_ok_and(|m| m.is_file() && m.len() > UNTRACKED_MAX)
        })
        .collect();
    let mut specs: Vec<u8> = b".\0".to_vec();
    // naming an ignored .wilco (as info/exclude makes it) fails the add
    let ignored = git_raw(root, &["check-ignore", "-q", ".wilco/"], &[], None)?.0 == 0;
    if !ignored {
        specs.extend_from_slice(b":(exclude,top).wilco\0");
    }
    for b in &big {
        specs.extend_from_slice(b":(exclude,top,literal)");
        specs.extend_from_slice(b);
        specs.push(0);
    }
    let add = ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"];
    raw(&add, Some(&specs))?;
    let tree = String::from_utf8_lossy(&raw(&["write-tree"], None)?)
        .trim()
        .to_string();
    let big = big
        .iter()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect();
    Ok((tree, big))
}

/// A changed file: (path, Some((added, removed))), None for a binary file.
pub type Changed = (String, Option<(u32, u32)>);

/// Changed files between two trees.
pub fn numstat(root: &Path, from_tree: &str, to_tree: &str) -> Result<Vec<Changed>, String> {
    let out = git(
        root,
        &[
            "diff",
            "--numstat",
            "-z",
            "--no-renames",
            from_tree,
            to_tree,
        ],
    )?;
    Ok(out
        .split('\0')
        .filter_map(|rec| {
            let mut f = rec.splitn(3, '\t');
            let (a, r, path) = (f.next()?, f.next()?, f.next()?);
            Some((path.to_string(), a.parse().ok().zip(r.parse().ok())))
        })
        .collect())
}

/// What a file looks like now against `from_tree`, as a unified diff with
/// `a/<rel>` and `b/<rel>` headers. A link is shown as its target, never read through.
pub fn file_diff(root: &Path, from_tree: &str, rel: &str) -> Result<String, String> {
    let fail = |e: std::io::Error| format!("Could not show the change: {e}.");
    let plain = |c: std::path::Component| matches!(c, std::path::Component::Normal(_));
    if rel.is_empty() || !Path::new(rel).components().all(plain) {
        return Err("That path is outside the project.".into());
    }
    let scratch = tempfile::tempdir().map_err(fail)?;
    let (a, b) = (
        scratch.path().join("a").join(rel),
        scratch.path().join("b").join(rel),
    );
    for f in [&a, &b] {
        fs::create_dir_all(f.parent().expect("has a parent")).map_err(fail)?;
    }
    let big = || format!("{rel} is over 8 MB, so Wilco does not show its change.");
    let spec = format!("{from_tree}:{rel}");
    let size = git(root, &["cat-file", "-s", &spec]).ok();
    if size.and_then(|n| n.trim().parse::<u64>().ok()) > Some(DIFF_MAX) {
        return Err(big());
    }
    let before = match git_raw(root, &["cat-file", "blob", &spec], &[], None)? {
        (0, out, _) => out,
        _ => vec![],
    };
    fs::write(&a, before).map_err(fail)?;
    fs::write(&b, current(root, rel).ok_or_else(big)?).map_err(fail)?;
    let mut c = command(root, &["diff", "--no-index", "--no-prefix", "-U3"])?;
    c.arg("--")
        .arg(Path::new("a").join(rel))
        .arg(Path::new("b").join(rel));
    c.current_dir(scratch.path());
    match finish(c, None, LIMIT, None)? {
        (0 | 1, out, _) => Ok(String::from_utf8_lossy(&out).into_owned()),
        (_, _, err) => Err(last_line(&["diff"], &err)),
    }
}

/// The file's bytes as git would store them: a link's target text; nothing
/// when it is gone or sits under a link that leaves the project. None past 8 MB.
fn current(root: &Path, rel: &str) -> Option<Vec<u8>> {
    let path = root.join(rel);
    let parent_inside = path
        .parent()
        .and_then(|d| crate::platform::fs::canonical(d).ok())
        .is_some_and(|d| crate::platform::fs::canonical(root).is_ok_and(|r| d.starts_with(r)));
    if !parent_inside {
        return Some(vec![]);
    }
    let bytes = match fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_symlink() => fs::read_link(&path)
            .map(|t| t.into_os_string().into_encoded_bytes())
            .unwrap_or_default(),
        Ok(m) if m.is_file() => {
            let mut v = vec![];
            // read at most one byte past the cap: the file may grow meanwhile
            if let Ok(f) = fs::File::open(&path) {
                let _ = f.take(DIFF_MAX + 1).read_to_end(&mut v);
            }
            v
        }
        _ => vec![],
    };
    (bytes.len() as u64 <= DIFF_MAX).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_is_there_only_when_the_developer_folder_holds_it() {
        let t = tempfile::tempdir().unwrap();
        assert!(!git_in(None), "xcode-select failed: no tools");
        let dev = t.path().display().to_string();
        assert!(
            !git_in(Some(format!("{dev}\n").as_bytes())),
            "a folder with no git"
        );
        fs::create_dir_all(t.path().join("usr/bin")).unwrap();
        fs::write(t.path().join("usr/bin/git"), "").unwrap();
        assert!(git_in(Some(format!("{dev}\n").as_bytes())));
        assert_eq!(NO_GIT, "The workshop needs git: run xcode-select --install");
    }
    use crate::workshop::paths::open;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::process::Command;

    /// Git as a person would run it, for setting up fixtures: no global config.
    fn plain(dir: &Path, args: &[&str]) {
        let o = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("HOME", test_home())
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Linia")
            .env("GIT_AUTHOR_EMAIL", "linia@example.invalid")
            .env("GIT_COMMITTER_NAME", "Linia")
            .env("GIT_COMMITTER_EMAIL", "linia@example.invalid")
            .output_held()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    fn project(t: &tempfile::TempDir, name: &str) -> Project {
        let root = t.path().join(name);
        fs::create_dir_all(&root).unwrap();
        open(&root, &t.path().join("data"), &t.path().join("home")).unwrap()
    }

    /// A repo with an identity in its own config and one commit.
    fn repo(t: &tempfile::TempDir) -> Project {
        let p = project(t, "linia-invoices");
        plain(&p.root, &["init", "-q"]);
        plain(&p.root, &["config", "user.name", "Linia"]);
        plain(&p.root, &["config", "user.email", "linia@example.invalid"]);
        fs::write(p.root.join("README.md"), "invoices\n").unwrap();
        plain(&p.root, &["add", "README.md"]);
        plain(&p.root, &["commit", "-qm", "start"]);
        p
    }

    /// A script that leaves `marker` when anything runs it. Builtins only:
    /// host git runs with no PATH, and a marker must not depend on that.
    #[cfg(unix)]
    fn marker_script(dir: &Path, name: &str, marker: &Path) -> PathBuf {
        let s = dir.join(name);
        fs::write(
            &s,
            format!("#!/bin/sh\necho ran >> '{}'\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&s, fs::Permissions::from_mode(0o755)).unwrap();
        s
    }

    fn s(words: &str) -> Vec<String> {
        words.split(' ').map(String::from).collect()
    }

    #[cfg(unix)]
    #[test]
    fn hooks_never_run() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let marker = t.path().join("ran");
        let hooks = p.root.join(".git/hooks");
        let other = t.path().join("other-hooks");
        fs::create_dir_all(&other).unwrap();
        for name in [
            "pre-commit",
            "commit-msg",
            "post-commit",
            "reference-transaction",
            "post-index-change",
        ] {
            marker_script(&hooks, name, &marker);
            marker_script(&other, name, &marker);
        }
        let hook = marker_script(t.path(), "hook.sh", &marker);
        plain(
            &p.root,
            &["config", "core.hooksPath", &other.to_string_lossy()],
        );
        // hooks set in config (git 2.54+), which core.hooksPath does not cover
        plain(&p.root, &["config", "hook.linia.event", "pre-commit"]);
        plain(
            &p.root,
            &["config", "hook.linia.command", &hook.to_string_lossy()],
        );
        // an include the project could write sets the hooks folder too
        fs::write(
            p.root.join(".gitconfig"),
            format!("[core]\n\thooksPath = {}\n", other.display()),
        )
        .unwrap();
        plain(&p.root, &["config", "include.path", "../.gitconfig"]);
        fs::write(p.root.join("a.txt"), "a\n").unwrap();
        git(&p.root, &["add", "a.txt"]).unwrap();
        git(&p.root, &["commit", "-q", "-m", "a"]).unwrap();
        git(&p.root, &["switch", "-q", "-c", "side"]).unwrap();
        assert!(!marker.exists(), "a hook ran");
        assert!(head(&p.root).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn fsmonitor_and_pager_and_external_diff_are_ignored() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let marker = t.path().join("ran");
        let m = marker_script(t.path(), "m.sh", &marker);
        let m = m.to_string_lossy();
        for (k, v) in [
            ("core.fsmonitor", &*m),
            ("core.pager", &*m),
            ("pager.log", &*m),
            ("diff.external", &*m),
            ("diff.linia.textconv", &*m),
            ("diff.linia.command", &*m),
            ("filter.linia.clean", &*m),
            ("filter.linia.smudge", &*m),
            ("filter.linia.process", &*m),
            ("log.showSignature", "true"),
            ("gpg.program", &*m),
            ("core.attributesFile", &*m),
        ] {
            plain(&p.root, &["config", k, v]);
        }
        fs::write(p.root.join(".gitattributes"), "* diff=linia filter=linia\n").unwrap();
        fs::write(p.root.join("README.md"), "invoices, more\n").unwrap();
        git(&p.root, &["status"]).unwrap();
        git(&p.root, &["diff"]).unwrap();
        git(&p.root, &["add", "-A"]).unwrap();
        git(&p.root, &["commit", "-q", "-m", "more"]).unwrap();
        git(&p.root, &["log", "-p"]).unwrap();
        git(&p.root, &["show"]).unwrap();
        fs::remove_file(p.root.join("README.md")).unwrap();
        git(&p.root, &["restore", "README.md"]).unwrap();
        tree_of_worktree(&p.root, t.path()).unwrap();
        assert!(!marker.exists(), "a configured program ran");
    }

    #[cfg(unix)]
    #[test]
    fn nested_repos_never_run_their_programs() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let marker = t.path().join("ran");
        let m = marker_script(t.path(), "m.sh", &marker);
        let m = m.to_string_lossy();
        // what a sandboxed command can make: sub/.git is not protected
        let sub = p.root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        plain(&sub, &["init", "-q"]);
        fs::write(sub.join("f"), "a\n").unwrap();
        plain(&sub, &["add", "f"]);
        plain(&sub, &["commit", "-qm", "s"]);
        for (k, v) in [
            ("core.fsmonitor", &*m),
            ("filter.evil.clean", &*m),
            ("hook.evil.event", "pre-commit"),
            ("hook.evil.command", &*m),
        ] {
            plain(&sub, &["config", k, v]);
        }
        fs::write(sub.join(".git/info/attributes"), "* filter=evil\n").unwrap();
        marker_script(&sub.join(".git/hooks"), "pre-commit", &marker);
        let dirty = || {
            // same size, old time: git must read the file, through the filter
            fs::write(sub.join("f"), "b\n").unwrap();
            let f = fs::File::options().write(true).open(sub.join("f")).unwrap();
            f.set_modified(std::time::UNIX_EPOCH).unwrap();
        };
        let nested = Err(nested_says("sub"));
        dirty();
        git(&p.root, &["status"]).unwrap();
        git(&p.root, &["diff"]).unwrap();
        assert_eq!(tree_of_worktree(&p.root, t.path()).map(|_| ()), nested);
        assert_eq!(git(&p.root, &["add", "sub"]).map(|_| ()), nested);
        assert_eq!(git(&p.root, &["add", "-A"]).map(|_| ()), nested);
        assert!(git(&p.root, &["ls-files"])
            .unwrap()
            .lines()
            .all(|l| !l.starts_with("sub")));
        // staged before Wilco looked (here by the person's git), as a submodule
        // that asks not to be ignored: git would look inside
        plain(&p.root, &["add", "sub"]);
        fs::write(
            p.root.join(".gitmodules"),
            "[submodule \"x\"]\n\tpath = sub\n\tignore = none\n",
        )
        .unwrap();
        dirty();
        git(&p.root, &["status"]).unwrap();
        git(&p.root, &["diff"]).unwrap();
        assert_eq!(tree_of_worktree(&p.root, t.path()).map(|_| ()), nested);
        assert_eq!(
            git(&p.root, &["commit", "-q", "-m", "x"]).map(|_| ()),
            nested
        );
        // the gitlink alone, its folder gone, still stops the git tool
        fs::remove_dir_all(&sub).unwrap();
        assert_eq!(git(&p.root, &["add", "-A"]).map(|_| ()), nested);
        assert!(!marker.exists(), "a nested repo's program ran");
    }

    /// An outside repo with one commit: (its root, its .git/config bytes).
    fn outside_repo(t: &tempfile::TempDir) -> (PathBuf, Vec<u8>) {
        let o = t.path().join("barn-planner");
        fs::create_dir_all(&o).unwrap();
        plain(&o, &["init", "-q"]);
        fs::write(o.join("plan.txt"), "barn\n").unwrap();
        plain(&o, &["add", "plan.txt"]);
        plain(&o, &["commit", "-qm", "plan"]);
        let config = fs::read(o.join(".git/config")).unwrap();
        (o, config)
    }

    fn outside_untouched(o: &Path, config: &[u8]) {
        let m = fs::symlink_metadata(o.join(".git")).unwrap();
        assert!(m.is_dir(), "the outside repo's .git moved");
        assert_eq!(fs::read(o.join(".git/config")).unwrap(), config);
        assert!(o.join(".git/HEAD").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_nested_git_is_never_absorbed() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let (o, config) = outside_repo(&t);
        fs::create_dir_all(p.root.join("sub")).unwrap();
        std::os::unix::fs::symlink(o.join(".git"), p.root.join("sub/.git")).unwrap();
        fs::write(
            p.root.join(".gitmodules"),
            "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n",
        )
        .unwrap();
        let nested = Err(nested_says("sub"));
        for args in [
            &["add", "sub"][..],
            &["add", "-A"],
            &["commit", "-q", "-a", "-m", "x"],
            &["rm", "-r", "-f", "-q", "sub"],
        ] {
            assert_eq!(git(&p.root, args).map(|_| ()), nested, "{args:?}");
        }
        assert_eq!(tree_of_worktree(&p.root, t.path()).map(|_| ()), nested);
        outside_untouched(&o, &config);
        assert!(!p.root.join(".git/modules").exists());
    }

    #[test]
    fn a_gitdir_file_to_an_outside_repo_is_never_followed() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let (o, config) = outside_repo(&t);
        fs::create_dir_all(p.root.join("deep/sub")).unwrap();
        fs::write(
            p.root.join("deep/sub/.git"),
            format!("gitdir: {}\n", o.join(".git").display()),
        )
        .unwrap();
        let nested = Err(nested_says("deep/sub"));
        for args in [
            &["add", "deep/sub"][..],
            &["commit", "-q", "-a", "-m", "x"],
            &["mv", "deep", "deep2"],
            &["restore", "README.md"],
            &["switch", "-q", "-c", "side"],
            &["reset", "-q", "--hard"],
            &["clean", "-f", "-d"],
        ] {
            assert_eq!(git(&p.root, args).map(|_| ()), nested, "{args:?}");
        }
        outside_untouched(&o, &config);
        assert!(p.root.join("deep/sub/.git").is_file());
        // reading is fine
        git(&p.root, &["status"]).unwrap();
        git(&p.root, &["log", "-1"]).unwrap();
    }

    #[test]
    fn wilco_home_and_plain_repos_are_not_nested() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        // a crate downloaded by git into the fake home
        fs::create_dir_all(p.root.join(".wilco/home/.cargo/git/checkouts/x/.git")).unwrap();
        fs::create_dir_all(p.root.join("src/deep")).unwrap();
        fs::write(p.root.join("src/deep/a.rs"), "fn a() {}\n").unwrap();
        git(&p.root, &["add", "-A"]).unwrap();
        git(&p.root, &["commit", "-q", "-m", "a"]).unwrap();
        tree_of_worktree(&p.root, t.path()).unwrap();
    }

    #[test]
    fn the_nested_search_is_bounded() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        fs::write(p.root.join(".gitignore"), "big/\n").unwrap();
        fs::create_dir_all(p.root.join("big")).unwrap();
        for i in 0..20 {
            fs::write(p.root.join(format!("big/f{i}")), "x").unwrap();
        }
        // README.md, .gitignore and big itself: what git ignores is not walked
        assert_eq!(find_nested(&p.root, 3), Ok(None));
        for i in 0..5 {
            fs::write(p.root.join(format!("f{i}")), "x").unwrap();
        }
        assert_eq!(
            find_nested(&p.root, 3),
            Err(
                "The project has too many files for Wilco to check for nested repositories.".into()
            )
        );
        assert_eq!(find_nested(&p.root, 1000), Ok(None));
    }

    #[cfg(unix)]
    #[test]
    fn ignored_nested_repos_do_not_block_but_are_never_staged() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let marker = t.path().join("ran");
        let m = marker_script(t.path(), "m.sh", &marker);
        fs::write(p.root.join(".gitignore"), "node_modules/\n").unwrap();
        let x = p.root.join("node_modules/x");
        fs::create_dir_all(&x).unwrap();
        plain(&x, &["init", "-q"]);
        plain(&x, &["config", "core.fsmonitor", &m.to_string_lossy()]);
        fs::write(x.join("index.js"), "module.exports = 1\n").unwrap();
        let tree = tree_of_worktree(&p.root, t.path()).unwrap();
        let names = git(&p.root, &["ls-tree", "-r", "--name-only", &tree]).unwrap();
        assert_eq!(names, ".gitignore\nREADME.md\n");
        git(&p.root, &["add", "-A"]).unwrap();
        git(&p.root, &["commit", "-q", "-m", "ignore node_modules"]).unwrap();
        assert_eq!(
            git(&p.root, &["ls-files"]).unwrap(),
            ".gitignore\nREADME.md\n"
        );
        let nested = Err(nested_says("node_modules/x"));
        for args in [
            "diff node_modules/x",
            "log node_modules/x/index.js",
            "diff -- ./node_modules/x/",
        ] {
            assert_eq!(check_args(&s(args), &p), nested, "{args}");
        }
        assert_eq!(check_args(&s("diff README.md"), &p), Ok(()));
        assert_eq!(check_args(&s("diff node_modules"), &p), Ok(()));
        assert!(!marker.exists());
    }

    #[test]
    fn git_has_a_time_limit() {
        // a slow program on every OS
        let mut c = Command::new(crate::browse::launch::real_python());
        c.args(["-I", "-c", "import time; time.sleep(5)"]);
        let start = std::time::Instant::now();
        assert_eq!(
            finish(c, None, std::time::Duration::from_millis(200), None),
            Err("Git took longer than 2 minutes and was stopped.".into())
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn big_files_are_not_diffed() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let from = tree_of_worktree(&p.root, t.path()).unwrap();
        fs::write(p.root.join("README.md"), vec![b'a'; 9 << 20]).unwrap();
        assert_eq!(
            file_diff(&p.root, &from, "README.md"),
            Err("README.md is over 8 MB, so Wilco does not show its change.".into())
        );
    }

    #[test]
    fn remotes_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let offered = "The git tool only reads: status, diff, log and show. The person commits, with Commit at the end of the job.";
        for (args, want) in [
            ("push", offered),
            ("fetch origin", offered),
            ("-c x=y status", offered),
            ("-C /tmp status", offered),
            ("--git-dir=/tmp status", offered),
            ("config core.hooksPath /tmp", offered),
            ("worktree add ../x", offered),
            ("commit -m fix", offered),
            (
                "log --exec=true",
                "The git tool does not take --exec for log.",
            ),
        ] {
            assert_eq!(check_args(&s(args), &p), Err(want.into()), "{args}");
        }
        assert_eq!(check_args(&s("log -3 --oneline"), &p), Ok(()));
        for args in [
            "log --pretty=oneline",
            "log --pretty=format:%h %s",
            "show --pretty=fuller HEAD",
        ] {
            assert_eq!(check_args(&s(args), &p), Ok(()), "{args}");
        }
    }

    #[test]
    fn paths_outside_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let outside = "That path is outside the project.";
        let private = "Wilco keeps .git and .wilco to itself. Use the git tool for git.";
        for (args, want) in [
            ("log -- ../elsewhere", outside),
            ("diff -- /etc/passwd", outside),
            ("show HEAD:../x", outside),
            ("diff -- .git/config", private),
            ("log -- .wilco/home/x", private),
        ] {
            assert_eq!(check_args(&s(args), &p), Err(want.into()), "{args}");
        }
        assert_eq!(check_args(&s("diff -- README.md"), &p), Ok(()));
    }

    /// Runs `env_cannot_redirect_git_child` in a copy of this test binary
    /// whose environment points git elsewhere.
    #[test]
    fn env_cannot_redirect_git() {
        let t = tempfile::tempdir().unwrap();
        let elsewhere = t.path().join("elsewhere");
        let o = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "workshop::git::tests::env_cannot_redirect_git_child",
                "--nocapture",
            ])
            .env("WILCO_GIT_CHILD", t.path())
            .env("GIT_DIR", &elsewhere)
            .env("GIT_WORK_TREE", &elsewhere)
            .env("GIT_INDEX_FILE", elsewhere.join("index"))
            .env("GIT_CONFIG_PARAMETERS", "'core.hookspath'='/tmp'")
            .env("GIT_CONFIG_GLOBAL", elsewhere.join("config"))
            .env("GIT_EXEC_PATH", &elsewhere)
            .output_held()
            .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            o.status.success(),
            "{out}{}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(out.contains("1 passed"), "{out}");
        assert!(!elsewhere.exists());
    }

    #[test]
    fn env_cannot_redirect_git_child() {
        let Some(dir) = std::env::var_os("WILCO_GIT_CHILD") else {
            return;
        };
        let t = tempfile::Builder::new().tempdir_in(dir).unwrap();
        let p = repo(&t);
        let want = String::from_utf8(
            fs::read(
                p.root
                    .join(".git/refs/heads")
                    .read_dir()
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .path(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(head(&p.root), Some(want.trim().to_string()));
        fs::write(p.root.join("b.txt"), "b\n").unwrap();
        git(&p.root, &["add", "b.txt"]).unwrap();
        assert!(git(&p.root, &["ls-files"]).unwrap().contains("b.txt"));
    }

    #[test]
    fn init_excludes_wilco() {
        let t = tempfile::tempdir().unwrap();
        let p = project(&t, "barn-planner");
        assert!(!is_repo(&p.root));
        init(&p).unwrap();
        assert!(is_repo(&p.root));
        let ex = fs::read_to_string(p.root.join(".git/info/exclude")).unwrap();
        assert_eq!(ex.matches("/.wilco/").count(), 1, "{ex}");
        // a write cut short leaves a temp file: never in the changes
        exclude_wilco(&p.root).unwrap();
        let ex = fs::read_to_string(p.root.join(".git/info/exclude")).unwrap();
        assert_eq!(ex, "/.wilco/\n.wilco-*.tmp\n");
        let config = fs::read_to_string(p.root.join(".git/config")).unwrap();
        assert!(!config.contains("worktree"), "{config}");
        assert_eq!(head(&p.root), None, "unborn");
        assert!(branch(&p.root).is_some());
        assert!(heads(&p.root).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn init_fills_the_empty_git_folder_in_place() {
        let t = tempfile::tempdir().unwrap();
        let p = project(&t, "barn-planner");
        // what sandbox::prepare leaves in a folder that is no repo
        fs::create_dir(p.root.join(".git")).unwrap();
        assert!(!is_repo(&p.root));
        let ino = fs::metadata(p.root.join(".git")).unwrap().ino();
        init(&p).unwrap();
        assert!(is_repo(&p.root));
        assert_eq!(fs::metadata(p.root.join(".git")).unwrap().ino(), ino);
    }

    #[test]
    fn an_empty_git_folder_inside_a_parent_repo_is_no_repo() {
        let t = tempfile::tempdir().unwrap();
        let parent = project(&t, "barn");
        plain(&parent.root, &["init", "-q"]);
        let root = parent.root.join("planner");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("a.txt"), "a\n").unwrap();
        let p = open(&root, &t.path().join("data"), &t.path().join("home")).unwrap();
        assert!(!is_repo(&p.root));
        assert!(git(&p.root, &["status"]).is_err());
        assert!(git(&p.root, &["add", "-A"]).is_err());
        assert!(tree_of_worktree(&p.root, t.path()).is_err());
        assert_eq!(head(&p.root), None);
        assert_eq!(branch(&p.root), None);
        assert!(
            !parent.root.join(".git/index").exists(),
            "the parent was touched"
        );
        assert!(fs::read_dir(root.join(".git")).unwrap().next().is_none());
    }

    #[test]
    fn worktree_projects_use_the_real_git_dir() {
        let t = tempfile::tempdir().unwrap();
        let main = repo(&t);
        plain(
            &main.root,
            &["worktree", "add", "-q", "-b", "feature", "../barn-wt"],
        );
        let wt = open(
            &t.path().join("barn-wt"),
            &t.path().join("data"),
            &t.path().join("home"),
        )
        .unwrap();
        assert!(wt.root.join(".git").is_file());
        assert!(is_repo(&wt.root));
        assert_eq!(branch(&wt.root).as_deref(), Some("feature"));
        assert_eq!(head(&wt.root), head(&main.root));
        assert_eq!(heads(&wt.root).len(), 2);
        fs::write(wt.root.join("wt.txt"), "w\n").unwrap();
        git(&wt.root, &["add", "wt.txt"]).unwrap();
        git(&wt.root, &["commit", "-q", "-m", "in the worktree"]).unwrap();
        assert_ne!(head(&wt.root), head(&main.root));
        assert_eq!(heads(&main.root)["feature"], head(&wt.root).unwrap());
        assert!(git(&main.root, &["status", "--porcelain"])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn worktree_tree_includes_untracked_and_leaves_the_index() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let scratch = t.path().join("scratch");
        fs::create_dir_all(&scratch).unwrap();
        fs::write(p.root.join("new file é.txt"), "new\n").unwrap();
        fs::create_dir_all(p.root.join(".wilco/home")).unwrap();
        fs::write(p.root.join(".wilco/home/cache"), "x\n").unwrap();
        let before = fs::read(p.root.join(".git/index")).unwrap();
        let tree = tree_of_worktree(&p.root, &scratch).unwrap();
        assert_eq!(fs::read(p.root.join(".git/index")).unwrap(), before);
        let names = git(&p.root, &["ls-tree", "-r", "-z", "--name-only", &tree]).unwrap();
        let names: Vec<&str> = names.split('\0').filter(|n| !n.is_empty()).collect();
        assert_eq!(names, ["README.md", "new file é.txt"]);
        // as after the sandbox's prepare: .wilco is in info/exclude too
        exclude_wilco(&p.root).unwrap();
        let tree = tree_of_worktree(&p.root, &scratch).unwrap();
        let names = git(&p.root, &["ls-tree", "-r", "-z", "--name-only", &tree]).unwrap();
        let names: Vec<&str> = names.split('\0').filter(|n| !n.is_empty()).collect();
        assert_eq!(names, ["README.md", "new file é.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn numstat_and_file_diff_cover_new_and_binary_files() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let scratch = t.path().join("scratch");
        fs::create_dir_all(&scratch).unwrap();
        fs::write(p.root.join("logo.png"), [0u8, 1, 2, 0, 3]).unwrap();
        let from = tree_of_worktree(&p.root, &scratch).unwrap();
        fs::write(p.root.join("README.md"), "invoices\nfor Linia\n").unwrap();
        fs::write(p.root.join("new.txt"), "one\ntwo\n").unwrap();
        fs::write(p.root.join("logo.png"), [0u8, 9, 9, 0]).unwrap();
        let to = tree_of_worktree(&p.root, &scratch).unwrap();
        assert_eq!(
            numstat(&p.root, &from, &to).unwrap(),
            vec![
                ("README.md".to_string(), Some((1, 0))),
                ("logo.png".to_string(), None),
                ("new.txt".to_string(), Some((2, 0))),
            ]
        );
        let d = file_diff(&p.root, &from, "README.md").unwrap();
        assert!(d.contains("--- a/README.md\n+++ b/README.md\n"), "{d}");
        assert!(d.contains("+for Linia\n"), "{d}");
        assert!(!d.contains(&*scratch.to_string_lossy()), "{d}");
        let d = file_diff(&p.root, &from, "new.txt").unwrap();
        assert!(
            d.contains("+++ b/new.txt\n") && d.contains("+one\n+two\n"),
            "{d}"
        );
        let d = file_diff(&p.root, &from, "logo.png").unwrap();
        assert!(d.contains("Binary files"), "{d}");
        // a deleted file, and one made a link to a file outside
        fs::remove_file(p.root.join("README.md")).unwrap();
        let d = file_diff(&p.root, &from, "README.md").unwrap();
        assert!(d.contains("-invoices\n"), "{d}");
        fs::write(t.path().join("secret"), "hidden\n").unwrap();
        std::os::unix::fs::symlink(t.path().join("secret"), p.root.join("README.md")).unwrap();
        let d = file_diff(&p.root, &from, "README.md").unwrap();
        assert!(!d.contains("hidden"), "{d}");
    }

    #[test]
    fn identity_missing_says_how() {
        let t = tempfile::tempdir().unwrap();
        let p = project(&t, "barn-planner");
        init(&p).unwrap();
        assert_eq!(
            identity(&p.root),
            Err("Git does not know your name yet. In your own terminal run: git config --global user.name \"Your Name\" and git config --global user.email you@example.com".into())
        );
        plain(&p.root, &["config", "user.name", "Linia"]);
        plain(&p.root, &["config", "user.email", "linia@example.invalid"]);
        assert_eq!(identity(&p.root), Ok(()));
    }

    #[test]
    fn errors_are_git_own_last_line() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let e = git(&p.root, &["show", "no-such-rev"]).unwrap_err();
        assert!(e.starts_with("fatal: "), "{e}");
        assert!(!e.contains('\n'), "{e}");
    }

    #[test]
    fn history_cannot_bring_back_a_gitlink() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let start = head(&p.root).unwrap();
        plain(
            &p.root,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{start},vendor/lib"),
            ],
        );
        plain(&p.root, &["commit", "-qm", "lib"]);
        let with_lib = head(&p.root).unwrap();
        plain(&p.root, &["rm", "-q", "--cached", "vendor/lib"]);
        fs::write(p.root.join(".gitignore"), "vendor/\n").unwrap();
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "no lib"]);
        fs::create_dir_all(p.root.join("vendor/lib")).unwrap();
        plain(&p.root.join("vendor/lib"), &["init", "-q"]);
        let index = fs::read(p.root.join(".git/index")).unwrap();
        let (tip, on, all) = (head(&p.root), branch(&p.root), heads(&p.root));
        for args in [
            vec!["reset", "-q", &with_lib],
            vec![
                "restore",
                "--staged",
                "--source",
                &with_lib,
                "--",
                "vendor/lib",
            ],
            vec!["switch", "-q", "-c", "side", &with_lib],
        ] {
            assert_eq!(
                git(&p.root, &args),
                Err(format!("vendor/lib has its own git folder. Wilco does not work on nested repositories. {PUT_BACK}")),
                "{args:?}"
            );
            assert_eq!(
                fs::read(p.root.join(".git/index")).unwrap(),
                index,
                "{args:?}"
            );
            assert_eq!(
                (head(&p.root), branch(&p.root), heads(&p.root)),
                (tip.clone(), on.clone(), all.clone()),
                "{args:?}"
            );
        }
    }

    /// Filesystems hand a freed inode number to the next new folder (ext4 on the
    /// ARM runner did): the replacement must still be refused. Holding the old
    /// folder open keeps its number taken, so churn cannot bring it back.
    #[cfg(unix)]
    #[test]
    fn a_replacement_never_gets_the_old_inode_number() {
        use std::os::unix::fs::MetadataExt;
        let t = tempfile::tempdir().unwrap();
        let p = project(&t, "churn");
        plain(&p.root, &["init", "-q"]);
        remember_git_dir(&p.root);
        let old = fs::metadata(p.root.join(".git")).unwrap().ino();
        fs::remove_dir_all(p.root.join(".git")).unwrap();
        // the removed folder is still held, so its number is still taken
        let held = GIT_DIRS
            .lock()
            .unwrap()
            .get(&p.root)
            .and_then(|k| k.1.as_ref().map(|f| f.metadata().unwrap().ino()));
        assert_eq!(held, Some(old));
        for n in 0..300 {
            let d = p.root.join(format!("churn{n}"));
            fs::create_dir(&d).unwrap();
            fs::remove_dir(&d).unwrap();
            fs::create_dir(p.root.join(".git")).unwrap();
            assert_ne!(fs::metadata(p.root.join(".git")).unwrap().ino(), old, "{n}");
            assert_eq!(git(&p.root, &["status"]), Err(REPLACED.into()), "{n}");
            fs::remove_dir(p.root.join(".git")).unwrap();
        }
    }

    #[test]
    fn closing_a_project_lets_go_of_its_git_folder() {
        let t = tempfile::tempdir().unwrap();
        let p = project(&t, "closed");
        plain(&p.root, &["init", "-q"]);
        remember_git_dir(&p.root);
        forget_git_dir(&p.root);
        assert!(GIT_DIRS.lock().unwrap().get(&p.root).is_none());
        fs::remove_dir_all(p.root.join(".git")).unwrap();
        plain(&p.root, &["init", "-q"]);
        assert!(git(&p.root, &["status", "--porcelain"]).is_ok());
    }

    #[test]
    fn a_git_folder_replaced_while_open_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let p = project(&t, "replaced");
        plain(&p.root, &["init", "-q"]);
        remember_git_dir(&p.root);
        assert!(git(&p.root, &["status", "--porcelain"]).is_ok());
        // deleted and made again, many times: a freed inode number is often handed straight
        // to the new folder, and that must still count as replaced
        for _ in 0..20 {
            fs::remove_dir_all(p.root.join(".git")).unwrap();
            plain(&p.root, &["init", "-q"]);
            assert_eq!(
                git(&p.root, &["status", "--porcelain"]),
                Err(REPLACED.into())
            );
        }
        // opened again: the new folder is the one Wilco knows
        remember_git_dir(&p.root);
        assert!(git(&p.root, &["status", "--porcelain"]).is_ok());
    }
}
