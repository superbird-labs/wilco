//! Snapshots before and after every job, Undo and Redo.
//!
//! A snapshot is a commit of the work tree as it is (untracked files
//! included) at `refs/wilco/<side>/<job>/tree`, every branch tip and HEAD
//! beside it, and a copy of the index and of the small ignored files in the
//! project's data folder: nothing a sandboxed command can write. Restoring
//! changes only what differs, in place: `.git` is never removed or recreated,
//! and the project's commands are stopped first.
#[cfg(test)]
use crate::platform::process::HeldStart;
use crate::workshop::git::{self, git, git_raw};
use crate::workshop::paths::{Project, Want};
use crate::workshop::sandbox::kill_project_scopes;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

const COPY_MAX: u64 = 200 << 20;
/// Folders a build or an install makes again: never copied.
const NAMES: [&str; 7] = [
    "node_modules",
    "target",
    "build",
    "dist",
    ".venv",
    "venv",
    ".wilco",
];
const WALK_MAX: usize = 2_000_000;
const BIG: &str = "over 200 MB";
const BUDGET: &str = "over the 200 MB Wilco copies";
const NAMED: &str = "rebuilt, never copied";
const SPECIAL: &str = "not a file or a link";
const MANY: &str = "over the 200,000 files Wilco copies";
const LINKED: &str = "a folder above it is now a link or a file";
const NEWER_JOB: &str = "it changed after the job ended";
const NEWER_UNDO: &str = "it changed after the Undo";
const UNSEEN: &str = "Wilco has no record of how the job left it";
/// A nested repo made after the job: `moved to <where>`.
const MOVED: &str = "moved to ";
pub const PRUNED: &str =
    "This job is too old to undo or redo: Wilco keeps what it needs for the last 20 jobs.";
/// Jobs whose ignored copies and refs are kept.
pub const KEEP_JOBS: usize = 20;
#[cfg(not(test))]
const COUNT_MAX: usize = 200_000;
#[cfg(test)]
const COUNT_MAX: usize = 50;
const STOP: &str =
    "Wilco could not stop this project's commands, so nothing was put back. Try again.";
const ODD: &str = "Git said something Wilco does not understand, so nothing was put back.";
pub const NOT_UNDONE: &str = "This job is not undone, so there is nothing to redo.";
pub const CHANGED_SINCE: &str =
    "You changed the project since the Undo; Redo would put those changes away.";
const NO_MARK: &str =
    "Wilco has no record of the project right after this Undo, so Redo cannot check it is safe.";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Kept {
    pub path: String,
    /// Relative to the job's folder; nothing there when `existed` is false.
    pub copy: String,
    pub existed: bool,
    /// The file as it was when this snapshot's restore should find it (the
    /// job's end for "before", right after the Undo for "after"), as [`stamp`]
    /// says it; a file found otherwise is the person's newer version and stays.
    #[serde(default)]
    pub left: Option<String>,
    /// The person changed it between a job's end and its Go on: `left` stays as is.
    #[serde(default)]
    pub held: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Skipped {
    pub folder: String,
    pub why: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Snapshot {
    pub job: String,
    /// "before" | "after" | "undone" | "redo"
    pub side: String,
    pub at: u64,
    pub tree: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub heads: BTreeMap<String, String>,
    pub index: bool,
    pub kept: Vec<Kept>,
    pub skipped: Vec<Skipped>,
    /// Every `.git` below the root (all in ignored folders): Undo removes any other.
    #[serde(default)]
    pub nested: Vec<String>,
    /// Empty folders git does not see.
    #[serde(default)]
    pub empty: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Mine {
    pub path: String,
    /// The blob before the person's change.
    pub base: Option<String>,
    pub at: u64,
    pub lines: Option<(u32, u32)>,
}

#[derive(Debug)]
pub struct Restored {
    pub files: usize,
    pub kept_as_left: Vec<String>,
    pub skipped: Vec<Skipped>,
}

pub fn job_dir(p: &Project, job: &str) -> PathBuf {
    p.data.join("jobs").join(job)
}

/// Job ids name folders and refs: letters, digits, `-` and `_` only.
pub(crate) fn check_job(job: &str) -> Result<(), String> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    match !job.is_empty() && job.len() <= 64 && job.bytes().all(plain) {
        true => Ok(()),
        false => Err("That is not a job Wilco made.".into()),
    }
}

fn io_says(e: io::Error) -> String {
    format!("Could not take or restore a snapshot: {e}.")
}

/// stdout of a git that succeeded, as bytes (file names may not be UTF-8).
fn out(root: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<Vec<u8>, String> {
    match git_raw(root, args, env, None)? {
        (0, out, _) => Ok(out),
        (_, _, err) => Err(git::last_line(args, &err)),
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A path git or a snapshot names: plain parts only, never into `.git` or `.wilco`.
pub(crate) fn plain_rel(rel: &Path) -> bool {
    let first = rel.components().next().and_then(|c| match c {
        Component::Normal(n) => Some(n.to_string_lossy().to_ascii_lowercase()),
        _ => None,
    });
    !matches!(first.as_deref(), None | Some(".git") | Some(".wilco"))
        && rel.components().all(|c| matches!(c, Component::Normal(_)))
}

pub fn take(p: &Project, job: &str, side: &str, ignored: bool) -> Result<Snapshot, String> {
    check_job(job)?;
    // "undone": right after an Undo; "redo": what a Redo replaced
    if !["before", "after", "undone", "redo"].contains(&side) {
        return Err("A snapshot is taken before or after a job.".into());
    }
    let root = &p.root;
    let dir = job_dir(p, job);
    fs::create_dir_all(&dir).map_err(io_says)?;
    let scratch = tempfile::tempdir().map_err(io_says)?;
    let (tree, big) = git::tree_of_worktree_big(root, scratch.path())?;
    let (head, branch, heads) = (git::head(root), git::branch(root), git::heads(root));
    let msg = format!("Wilco: {side} job {job}");
    let mut args = vec!["commit-tree", &tree, "-m", &msg];
    if let Some(h) = &head {
        args.extend(["-p", h]);
    }
    let who = [
        "GIT_AUTHOR_NAME",
        "GIT_COMMITTER_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_EMAIL",
    ];
    let who: Vec<(&str, &OsStr)> = who
        .iter()
        .map(|k| {
            (
                *k,
                OsStr::new(if k.ends_with("NAME") {
                    "Wilco"
                } else {
                    "wilco@localhost"
                }),
            )
        })
        .collect();
    let commit = String::from_utf8_lossy(&out(root, &args, &who)?)
        .trim()
        .to_string();
    let base = format!("refs/wilco/{side}/{job}");
    // an earlier snapshot of this side leaves no stale branch behind
    for r in git(
        root,
        &["for-each-ref", "--format=%(refname)", &format!("{base}/")],
    )?
    .lines()
    {
        git(root, &["update-ref", "-d", r])?;
    }
    git(root, &["update-ref", &format!("{base}/tree"), &commit])?;
    for (b, tip) in &heads {
        git(root, &["update-ref", &format!("{base}/heads/{b}"), tip])?;
    }
    if let Some(h) = &head {
        git(root, &["update-ref", &format!("{base}/HEAD"), h])?;
    }
    let real = git::dir_of(root).join("index");
    let copy = dir.join(format!("{side}.index"));
    let index = real.is_file();
    if index {
        fs::copy(&real, &copy).map_err(io_says)?;
        // staged blobs may live nowhere else: a ref to the index's tree keeps them from gc
        let tmp = scratch.path().join("index-tree");
        fs::copy(&copy, &tmp).map_err(io_says)?;
        let env = [("GIT_INDEX_FILE", tmp.as_os_str())];
        if let Ok(t) = out(root, &["write-tree"], &env) {
            let t = String::from_utf8_lossy(&t);
            git(root, &["update-ref", &format!("{base}/index"), t.trim()])?;
        }
    } else if copy.exists() {
        fs::remove_file(&copy).map_err(io_says)?;
    }
    let listed = ignored_list(root)?;
    let w = walk(root, &listed.iter().cloned().collect(), true)?;
    // the before copies stay in "ignored", where the tools add theirs
    let into = match side {
        "before" => "ignored".to_string(),
        _ => format!("ignored-{side}"),
    };
    let (kept, mut skipped) = match ignored {
        true => copy_ignored(root, &dir, &into, &listed)?,
        false => (vec![], vec![]),
    };
    skipped.extend(big.into_iter().map(|folder| Skipped {
        folder,
        why: BIG.into(),
    }));
    let snap = Snapshot {
        job: job.into(),
        side: side.into(),
        at: now(),
        tree,
        head,
        branch,
        heads,
        index,
        kept,
        skipped,
        nested: w.nested,
        empty: w
            .empty
            .iter()
            .map(|d| d.to_string_lossy().into_owned())
            .collect(),
    };
    save(p, &snap)?;
    Ok(snap)
}

fn save(p: &Project, s: &Snapshot) -> Result<(), String> {
    let json = serde_json::to_string(s).map_err(|e| e.to_string())?;
    let f = job_dir(p, &s.job).join(format!("{}.json", s.side));
    fs::write(f, json).map_err(io_says)
}

fn load(p: &Project, job: &str, side: &str) -> Result<Snapshot, String> {
    check_job(job)?;
    let f = job_dir(p, job).join(format!("{side}.json"));
    let json = fs::read_to_string(f)
        .map_err(|_| format!("Wilco has no snapshot from {side} this job."))?;
    serde_json::from_str(&json).map_err(|_| "The job's snapshot is damaged.".into())
}

/// What git ignores, a wholly ignored folder as one entry.
fn ignored_list(root: &Path) -> Result<Vec<PathBuf>, String> {
    let args = [
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
    ];
    Ok(out(root, &args, &[])?
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .map(|r| crate::platform::fs::path_from_bytes(r.strip_suffix(b"/").unwrap_or(r)))
        .collect())
}

#[derive(Default)]
struct Walk {
    /// Every `.git` below the root (with `deep`, inside ignored folders too).
    nested: Vec<String>,
    /// Folders not ignored, and those of them that are empty.
    dirs: Vec<PathBuf>,
    empty: Vec<PathBuf>,
}

/// The work tree, links never followed, the root's `.git` and `.wilco` left out.
fn walk(root: &Path, ignored: &HashSet<PathBuf>, deep: bool) -> Result<Walk, String> {
    let mut w = Walk::default();
    let mut todo = vec![(PathBuf::new(), false)];
    let mut seen = 0;
    while let Some((rel, ign)) = todo.pop() {
        let Ok(entries) = fs::read_dir(root.join(&rel)) else {
            continue;
        };
        let mut any = false;
        for e in entries.flatten() {
            any = true;
            let name = e.file_name();
            if rel.as_os_str().is_empty() && (name == ".git" || name == ".wilco") {
                continue;
            }
            seen += 1;
            if seen > WALK_MAX {
                return Err("The project has too many files for Wilco to take a snapshot.".into());
            }
            let at = rel.join(&name);
            if name == ".git" {
                w.nested.push(at.to_string_lossy().into_owned());
                continue;
            }
            let ign = ign || ignored.contains(&at);
            if (deep || !ign) && e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push((at, ign));
            }
        }
        if !ign && !rel.as_os_str().is_empty() {
            if !any {
                w.empty.push(rel.clone());
            }
            w.dirs.push(rel);
        }
    }
    Ok(w)
}

/// Files and links at or under `rel` and their size, stopping past
/// `COPY_MAX` or `COUNT_MAX`; and anything else found (FIFOs, sockets,
/// devices), which is never opened.
fn files_under(root: &Path, rel: &Path) -> (Vec<PathBuf>, u64, Vec<PathBuf>) {
    let (mut files, mut size, mut odd) = (vec![], 0, vec![]);
    let mut todo = vec![rel.to_path_buf()];
    while let Some(at) = todo.pop() {
        let Ok(m) = fs::symlink_metadata(root.join(&at)) else {
            continue;
        };
        if m.is_dir() {
            for name in names_at(root, &at).into_iter().flatten() {
                todo.push(at.join(name));
            }
            continue;
        }
        // a link is never copied on Windows, where making one needs developer mode
        if !m.is_file() && (!m.is_symlink() || cfg!(windows)) {
            odd.push(at);
            continue;
        }
        size += m.len();
        files.push(at);
        if size > COPY_MAX || files.len() > COUNT_MAX {
            break;
        }
    }
    (files, size, odd)
}

/// The names in folder `rel`, listed through the folder held open, no link followed on the way.
#[cfg(unix)]
fn names_at(root: &Path, rel: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    let d = open_no_links(root, rel, libc::O_RDONLY | libc::O_DIRECTORY)?;
    crate::platform::fs::names_in(&d)
}

#[cfg(windows)]
fn names_at(root: &Path, rel: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    let rel = rel.to_string_lossy().replace('\\', "/");
    let found = crate::workshop::fsx_win::list_dir(root, &rel).map_err(io::Error::other)?;
    Ok(found.into_iter().map(|(n, _)| n).collect())
}

/// `rel` under `root` opened with no link followed anywhere on the way.
#[cfg(target_os = "macos")]
fn open_no_links(root: &Path, rel: &Path, flags: libc::c_int) -> io::Result<fs::File> {
    open_beneath_walk(root, rel, flags)
}

/// `rel` under `root` opened with no link followed anywhere on the way.
#[cfg(target_os = "linux")]
fn open_no_links(root: &Path, rel: &Path, flags: libc::c_int) -> io::Result<fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let base = fs::File::open(root)?;
    let rel = match rel.as_os_str().is_empty() {
        true => OsStr::new("."),
        false => rel.as_os_str(),
    };
    let path = std::ffi::CString::new(rel.as_bytes()).map_err(io::Error::other)?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS;
    let r = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            base.as_raw_fd(),
            path.as_ptr(),
            &how as *const libc::open_how,
            std::mem::size_of::<libc::open_how>(),
        )
    };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { fs::File::from_raw_fd(r as libc::c_int) })
}

/// `rel` under `root` opened one name at a time, each with `O_NOFOLLOW`, each folder with
/// `O_DIRECTORY`: no link anywhere on the way is followed, and nothing leads out (macOS has no
/// openat2). Built on every unix so Linux runs its tests.
#[cfg(unix)]
pub(crate) fn open_beneath_walk(
    root: &Path,
    rel: &Path,
    flags: libc::c_int,
) -> io::Result<fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let at = |dir: &fs::File, name: &OsStr, flags: libc::c_int| {
        let name = std::ffi::CString::new(name.as_bytes()).map_err(io::Error::other)?;
        // SAFETY: a folder this owns and a NUL-ended name; the new descriptor is owned here
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_CLOEXEC) };
        match fd {
            fd if fd < 0 => Err(io::Error::last_os_error()),
            // SAFETY: as above
            fd => Ok(unsafe { fs::File::from_raw_fd(fd) }),
        }
    };
    let names = rel
        .components()
        .filter(|c| *c != Component::CurDir)
        .map(|c| match c {
            Component::Normal(n) => Ok(n),
            _ => Err(io::Error::other("not beneath the project")),
        })
        .collect::<io::Result<Vec<_>>>()?;
    let mut dir = fs::File::open(root)?;
    let Some((last, path)) = names.split_last() else {
        return at(&dir, OsStr::new("."), flags);
    };
    for name in path {
        dir = at(
            &dir,
            name,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        )?;
    }
    at(&dir, last, flags | libc::O_NOFOLLOW)
}

/// Copies the file (mode and mtime kept) or link at `rel` under `root` to a
/// path already cleared. No link on the way is followed, so a folder swapped
/// for a link meanwhile is an error, never a copy of what it points to.
#[cfg(windows)]
fn copy_entry(root: &Path, rel: &Path, to: &Path) -> io::Result<()> {
    use crate::workshop::fsx_win::{hold, is_link, open_as_is};
    let held = hold(root, rel, false).map_err(|s| s.io())?;
    let mut from = open_as_is(&held.at, true, true)?;
    let m = from.metadata()?;
    // shortcut: a link is not copied on Windows, where making one needs developer mode
    if is_link(&m) {
        return Err(io::Error::other("a link"));
    }
    if !m.is_file() {
        return Err(io::Error::other("not a file"));
    }
    let mut copy = fs::File::create_new(to)?;
    io::copy(&mut from, &mut copy)?;
    copy.set_modified(m.modified()?)?;
    copy.set_permissions(m.permissions())
}

/// Copies the file (mode and mtime kept) or link at `rel` under `root` to a
/// path already cleared. No link on the way is followed, so a folder swapped
/// for a link meanwhile is an error, never a copy of what it points to.
#[cfg(unix)]
fn copy_entry(root: &Path, rel: &Path, to: &Path) -> io::Result<()> {
    let name = rel
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?;
    use std::os::fd::{AsRawFd, FromRawFd};
    let parent = rel.parent().unwrap_or(Path::new(""));
    // only looked through, never read: Linux has a handle for that
    #[cfg(target_os = "linux")]
    let through = libc::O_PATH;
    #[cfg(not(target_os = "linux"))]
    let through = libc::O_RDONLY;
    let dir = open_no_links(root, parent, through | libc::O_DIRECTORY)?;
    let (d, name) = (
        dir.as_raw_fd(),
        std::ffi::CString::new(name.as_bytes()).map_err(io::Error::other)?,
    );
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a folder held open and a NUL-ended name
    if unsafe { libc::fstatat(d, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if st.st_mode & libc::S_IFMT == libc::S_IFLNK {
        let mut buf = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: as above; readlinkat writes at most buf.len() bytes
        let n = unsafe { libc::readlinkat(d, name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        return symlink(OsStr::from_bytes(&buf[..n as usize]), to);
    }
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // SAFETY: as above
    let fd = unsafe { libc::openat(d, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor just opened, owned here
    let mut from = unsafe { fs::File::from_raw_fd(fd) };
    let m = from.metadata()?;
    if !m.is_file() {
        return Err(io::Error::other("not a file"));
    }
    let mut copy = fs::File::create_new(to)?;
    io::copy(&mut from, &mut copy)?;
    copy.set_permissions(m.permissions())?;
    copy.set_modified(m.modified()?)
}

/// The ignored files to copy back, until 200 MB in all; the rest is skipped.
fn copy_ignored(
    root: &Path,
    dir: &Path,
    sub: &str,
    listed: &[PathBuf],
) -> Result<(Vec<Kept>, Vec<Skipped>), String> {
    let into = dir.join(sub);
    if into.exists() {
        fs::remove_dir_all(&into).map_err(io_says)?;
    }
    let (mut kept, mut skipped, mut total, mut count) = (vec![], vec![], 0, 0);
    for rel in listed {
        // Wilco's own fake home, not the person's
        if rel == Path::new(".wilco") {
            continue;
        }
        let folder = rel.to_string_lossy().into_owned();
        let skip = |why: &str| Skipped {
            folder: folder.clone(),
            why: why.into(),
        };
        let is_dir = fs::symlink_metadata(root.join(rel)).is_ok_and(|m| m.is_dir());
        let named = rel
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| NAMES.contains(&n));
        if is_dir && named {
            skipped.push(skip(NAMED));
            continue;
        }
        let (files, size, odd) = files_under(root, rel);
        if size > COPY_MAX {
            skipped.push(skip(BIG));
            continue;
        }
        if total + size > COPY_MAX {
            skipped.push(skip(BUDGET));
            continue;
        }
        if count + files.len() > COUNT_MAX {
            skipped.push(skip(MANY));
            continue;
        }
        total += size;
        count += files.len();
        skipped.extend(odd.iter().map(|f| Skipped {
            folder: f.to_string_lossy().into(),
            why: SPECIAL.into(),
        }));
        for f in files {
            let Some(path) = f.to_str() else {
                skipped.push(Skipped {
                    folder: f.to_string_lossy().into(),
                    why: "its name is not UTF-8".into(),
                });
                continue;
            };
            let copy = format!("{sub}/{path}");
            let to = dir.join(&copy);
            fs::create_dir_all(to.parent().expect("has a parent")).map_err(io_says)?;
            copy_entry(root, &f, &to).map_err(io_says)?;
            kept.push(Kept {
                path: path.into(),
                copy,
                existed: true,
                left: None,
                held: false,
            });
        }
    }
    Ok((kept, skipped))
}

/// Before a tool's first change to an ignored file: its copy, or a note that
/// it did not exist, so Undo can put it back. Nothing for files git sees.
pub fn keep_ignored(p: &Project, snap: &mut Snapshot, rel: &str) -> Result<(), String> {
    let (abs, rel) = p.inside(rel, Want::Write)?;
    if snap.kept.iter().any(|k| k.path == rel) {
        return Ok(());
    }
    if git_raw(&p.root, &["check-ignore", "-q", "--", &rel], &[], None)?.0 != 0 {
        return Ok(());
    }
    let copy = format!("ignored/{rel}");
    let existed = match fs::symlink_metadata(&abs) {
        Ok(m) if m.is_file() => {
            let to = job_dir(p, &snap.job).join(&copy);
            fs::create_dir_all(to.parent().expect("has a parent")).map_err(io_says)?;
            let _ = fs::remove_file(&to);
            copy_entry(&p.root, Path::new(&rel), &to).map_err(io_says)?;
            true
        }
        Ok(_) => return Ok(()),
        Err(_) => false,
    };
    snap.kept.push(Kept {
        path: rel,
        copy,
        existed,
        left: None,
        held: false,
    });
    save(p, snap)
}

/// What a path is now, enough to see a change: a file's size and mtime, a
/// link's target, "-" when gone, "x" under a link or a file.
fn stamp(at: Option<&Path>) -> String {
    let Some(at) = at else {
        return "x".into();
    };
    match fs::symlink_metadata(at) {
        Ok(m) if m.is_symlink() => {
            let to = fs::read_link(at).unwrap_or_default();
            format!("l:{}", to.to_string_lossy())
        }
        Ok(m) if m.is_file() => {
            let t = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            format!("f:{}:{}", m.len(), t.map_or(0, |t| t.as_nanos()))
        }
        Ok(_) => "o".into(),
        Err(_) => "-".into(),
    }
}

fn stamp_of(root: &Path, rel: &Path) -> String {
    stamp(reach(root, rel, false).ok().flatten().as_deref())
}

/// The ignored files as they are now, for the snapshot's restore to compare
/// with: at the job's end for "before", after the Undo for "after".
/// At each end of the job (a Go on's too), every kept file but the ones the
/// person changed between runs.
pub fn mark_end(p: &Project, snap: &mut Snapshot) -> Result<(), String> {
    for k in snap
        .kept
        .iter_mut()
        .filter(|k| !k.held && plain_rel(Path::new(&k.path)))
    {
        k.left = Some(stamp_of(&p.root, Path::new(&k.path)));
    }
    save(p, snap)
}

/// A Go on starts: a kept file no longer as the last end left it was changed by
/// the person, and keeps that stamp, so Undo leaves their version.
pub fn go_on_starts(p: &Project, snap: &mut Snapshot) -> Result<(), String> {
    for k in snap
        .kept
        .iter_mut()
        .filter(|k| plain_rel(Path::new(&k.path)))
    {
        if k.left
            .as_ref()
            .is_some_and(|l| *l != stamp_of(&p.root, Path::new(&k.path)))
        {
            k.held = true;
        }
    }
    save(p, snap)
}

pub fn skipped_line(s: &Skipped) -> String {
    let f = &s.folder;
    if let Some(to) = s.why.strip_prefix(MOVED) {
        return format!(
            "{f} was made after the job started, so Wilco moved it to {to} instead of removing it."
        );
    }
    let first = match s.why.as_str() {
        BIG => format!("{f} is over 200 MB and isn't copied back."),
        LINKED => return format!("{f} isn't put back: {LINKED}."),
        NEWER_JOB | NEWER_UNDO | UNSEEN => {
            return format!("{f} stays as you have it: {}.", s.why);
        }
        _ => format!("{f} isn't copied back."),
    };
    let hint = match Path::new(f).file_name().and_then(|n| n.to_str()) {
        Some("target") => " cargo rebuilds it on the next run.",
        Some("node_modules") => " npm install puts it back.",
        Some(".venv" | "venv") => " Make it again with python -m venv.",
        Some("build" | "dist") => " The next build makes it again.",
        _ => "",
    };
    first + hint
}

/// A path that differs between the snapshot and now, with the snapshot's side.
struct Change {
    rel: PathBuf,
    name: String,
    /// "000000" when the snapshot does not have it.
    mode: String,
    sha: String,
}

impl Change {
    fn gone(&self) -> bool {
        self.mode == "000000"
    }
}

fn changes(root: &Path, from: &str, to: &str) -> Result<Vec<Change>, String> {
    let raw = out(
        root,
        &["diff-tree", "-r", "-z", "--no-renames", from, to],
        &[],
    )?;
    let mut parts = raw.split(|b| *b == 0).filter(|r| !r.is_empty());
    let mut v = vec![];
    while let Some(head) = parts.next() {
        let path = parts.next().ok_or(ODD)?;
        let head = String::from_utf8_lossy(head);
        // :<from mode> <to mode> <from sha> <to sha> <status>
        let f: Vec<&str> = head.trim_start_matches(':').split(' ').collect();
        let rel = crate::platform::fs::path_from_bytes(path);
        let name = rel.to_string_lossy().into_owned();
        if f.len() < 5 {
            return Err(ODD.into());
        }
        if f[0] == "160000" || f[1] == "160000" {
            return Err(git::nested_says(&name));
        }
        if !plain_rel(&rel) {
            return Err(ODD.into());
        }
        v.push(Change {
            rel,
            name,
            mode: f[0].into(),
            sha: f[2].into(),
        });
    }
    Ok(v)
}

/// `rel` under the root, every parent checked without following links.
/// None when a parent is a link or a file: nothing there is touched. With
/// `make`, missing parents are made; without, a missing parent means `rel`
/// is not there either.
pub(crate) fn reach(root: &Path, rel: &Path, make: bool) -> io::Result<Option<PathBuf>> {
    let mut at = root.to_path_buf();
    let parts: Vec<_> = rel.components().collect();
    let (last, parents) = parts.split_last().expect("not empty");
    for c in parents {
        at.push(c);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound && make => fs::create_dir(&at)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Some(root.join(rel))),
            Err(e) => return Err(e),
        }
    }
    at.push(last);
    Ok(Some(at))
}

/// Clears whatever is at `at` (a path [`reach`] gave).
fn clear(at: &Path) -> io::Result<()> {
    match fs::symlink_metadata(at) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(at),
        Ok(_) => fs::remove_file(at),
        Err(_) => Ok(()),
    }
}

/// Removes the file or link at `rel`; false when a parent is not a real folder.
fn remove(root: &Path, rel: &Path) -> Result<bool, String> {
    let Some(at) = reach(root, rel, false).map_err(io_says)? else {
        return Ok(false);
    };
    if fs::symlink_metadata(&at).is_ok_and(|m| !m.is_dir()) {
        fs::remove_file(&at).map_err(io_says)?;
    }
    Ok(true)
}

fn linked(rel: &Path) -> Skipped {
    Skipped {
        folder: rel.to_string_lossy().into_owned(),
        why: LINKED.into(),
    }
}

/// What a restored file is made of: a blob, streamed from git, or bytes at hand.
enum Src<'a> {
    Blob(&'a str),
    Bytes(&'a [u8]),
}

/// Writes `src` as git mode `mode`, keeping the permission bits of the file
/// it replaces (only the executable bits follow git). False when a parent
/// is not a real folder.
fn write_file(root: &Path, rel: &Path, mode: &str, src: Src) -> Result<bool, String> {
    let Some(at) = reach(root, rel, true).map_err(io_says)? else {
        return Ok(false);
    };
    #[cfg(unix)]
    let old = fs::symlink_metadata(&at)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.permissions().mode() & 0o7777);
    clear(&at).map_err(io_says)?;
    #[cfg(unix)]
    if mode == "120000" {
        let target = match src {
            Src::Blob(sha) => out(root, &["cat-file", "blob", sha], &[])?,
            Src::Bytes(b) => b.to_vec(),
        };
        symlink(OsStr::from_bytes(&target), &at).map_err(io_says)?;
        return Ok(true);
    }
    // Windows: a link comes back as a file of its target's path, as git there checks it out
    let exec = mode == "100755";
    #[cfg(windows)]
    let _ = exec;
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    o.mode(if exec { 0o777 } else { 0o666 });
    let mut f = o.open(&at).map_err(io_says)?;
    match src {
        Src::Blob(sha) => git::git_into(root, &["cat-file", "blob", sha], f)?,
        Src::Bytes(b) => f.write_all(b).map_err(io_says)?,
    }
    #[cfg(unix)]
    if let Some(bits) = old {
        let bits = match exec {
            true => bits | (bits & 0o444) >> 2,
            false => bits & !0o111,
        };
        fs::set_permissions(&at, fs::Permissions::from_mode(bits)).map_err(io_says)?;
    }
    Ok(true)
}

/// A blob into a new file at `to`, streamed.
fn blob_to(root: &Path, sha: &str, to: &Path) -> Result<(), String> {
    git::git_into(
        root,
        &["cat-file", "blob", sha],
        fs::File::create(to).map_err(io_says)?,
    )
}

/// The snapshot's version with the person's edit kept: `merge-file -p`.
/// None when the edits touch the same lines or the file isn't plain text on both sides.
fn merged(root: &Path, c: &Change, base: &str, scratch: &Path) -> Result<Option<Vec<u8>>, String> {
    let Some(current) = reach(root, &c.rel, false).map_err(io_says)? else {
        return Ok(None);
    };
    let regular = fs::symlink_metadata(&current).is_ok_and(|m| m.is_file());
    if !regular || !matches!(c.mode.as_str(), "100644" | "100755") {
        return Ok(None);
    }
    let names = ["ours", "base", "theirs"].map(|n| scratch.join(n));
    if blob_to(root, base, &names[1]).is_err() {
        return Ok(None);
    }
    blob_to(root, &c.sha, &names[0])?;
    fs::copy(&current, &names[2]).map_err(io_says)?;
    let [o, b, t] = names.each_ref().map(|n| n.to_string_lossy().into_owned());
    match git_raw(root, &["merge-file", "-p", &o, &b, &t], &[], None)? {
        (0, out, _) => Ok(Some(out)),
        _ => Ok(None),
    }
}

/// Puts the snapshot's index in place, refusing (with the index put back)
/// when it holds a gitlink.
fn put_index(p: &Project, to: &Snapshot, scratch: &Path) -> Result<(), String> {
    let real = git::dir_of(&p.root).join("index");
    let saved = scratch.join("index-now");
    let had = real.is_file();
    if had {
        fs::copy(&real, &saved).map_err(io_says)?;
    }
    let tmp = real.with_file_name("index.wilco");
    let put = |from: Option<&Path>| -> Result<(), String> {
        match from {
            Some(f) => fs::copy(f, &tmp).and_then(|_| fs::rename(&tmp, &real)),
            None if real.exists() => fs::remove_file(&real),
            None => Ok(()),
        }
        .map_err(io_says)
    };
    let copy = job_dir(p, &to.job).join(format!("{}.index", to.side));
    put(to.index.then_some(copy.as_path()))?;
    if let Err(e) = git::no_nested(&p.root) {
        put(had.then_some(saved.as_path()))?;
        return Err(e);
    }
    Ok(())
}

/// Branches and HEAD as in the snapshot.
fn put_refs(root: &Path, to: &Snapshot) -> Result<(), String> {
    match (&to.branch, &to.head) {
        (Some(b), _) => git(root, &["symbolic-ref", "HEAD", &format!("refs/heads/{b}")])?,
        (None, Some(h)) => git(root, &["update-ref", "--no-deref", "HEAD", h])?,
        (None, None) => String::new(),
    };
    let now = git::heads(root);
    for b in now.keys().filter(|b| !to.heads.contains_key(*b)) {
        git(root, &["update-ref", "-d", &format!("refs/heads/{b}")])?;
    }
    for (b, tip) in to.heads.iter().filter(|(b, tip)| now.get(*b) != Some(tip)) {
        git(root, &["update-ref", &format!("refs/heads/{b}"), tip])?;
    }
    Ok(())
}

pub fn restore(
    p: &Project,
    to: &Snapshot,
    mine: &[Mine],
    keep_mine: bool,
) -> Result<Restored, String> {
    let root = &p.root;
    if !kill_project_scopes(p) {
        return Err(STOP.into());
    }
    let scratch = tempfile::tempdir().map_err(io_says)?;
    let now = git::tree_of_worktree(root, scratch.path())?;
    let all = changes(root, &to.tree, &now)?;
    put_index(p, to, scratch.path())?;
    let mut r = Restored {
        files: 0,
        kept_as_left: vec![],
        skipped: to.skipped.clone(),
    };
    let mine_of = |c: &Change| mine.iter().find(|m| keep_mine && m.path == c.name);
    let (theirs, ours): (Vec<&Change>, Vec<&Change>) =
        all.iter().partition(|c| mine_of(c).is_none());
    // the ignore files first: a path the snapshot's rules ignore is not removed
    let (rules, rest): (Vec<&Change>, Vec<&Change>) = theirs
        .into_iter()
        .partition(|c| !c.gone() && c.rel.file_name() == Some(OsStr::new(".gitignore")));
    // a file too big to copy at the snapshot is not in its tree: never removed for that
    let big = |c: &Change| {
        to.skipped
            .iter()
            .any(|s| s.why == BIG && s.folder == c.name)
    };
    let rest: Vec<&Change> = rest.into_iter().filter(|c| !(c.gone() && big(c))).collect();
    let (gone, rest): (Vec<&Change>, Vec<&Change>) = rest.into_iter().partition(|c| c.gone());
    r.files += rules.len() + rest.len();
    let mut linked_files = vec![];
    for c in &rules {
        if !write_file(root, &c.rel, &c.mode, Src::Blob(&c.sha))? {
            linked_files.push(linked(&c.rel));
        }
    }
    let list: Vec<u8> = gone
        .iter()
        .flat_map(|c| [&crate::platform::fs::path_to_bytes(&c.rel)[..], b"\0"].concat())
        .collect();
    let still = match git_raw(
        root,
        &["check-ignore", "--no-index", "--stdin", "-z"],
        &[],
        Some(&list),
    )? {
        (0 | 1, out, _) => out,
        (_, _, err) => return Err(git::last_line(&["check-ignore"], &err)),
    };
    let still: HashSet<&[u8]> = still.split(|b| *b == 0).collect();
    for c in gone
        .iter()
        .filter(|c| !still.contains(&crate::platform::fs::path_to_bytes(&c.rel)[..]))
    {
        match remove(root, &c.rel)? {
            true => r.files += 1,
            false => linked_files.push(linked(&c.rel)),
        }
    }
    for c in &rest {
        if !write_file(root, &c.rel, &c.mode, Src::Blob(&c.sha))? {
            linked_files.push(linked(&c.rel));
        }
    }
    for c in &ours {
        let left = match mine_of(c).and_then(|m| m.base.as_deref()) {
            Some(base) if !c.gone() => match merged(root, c, base, scratch.path())? {
                Some(data) if write_file(root, &c.rel, &c.mode, Src::Bytes(&data))? => {
                    r.files += 1;
                    false
                }
                Some(_) => {
                    linked_files.push(linked(&c.rel));
                    false
                }
                None => true,
            },
            _ => false,
        };
        if left {
            r.kept_as_left.push(c.name.clone());
        }
    }
    put_refs(root, to)?;
    let dir = job_dir(p, &to.job);
    let newer = match to.side.as_str() {
        "before" => NEWER_JOB,
        _ => NEWER_UNDO,
    };
    for k in to.kept.iter().filter(|k| plain_rel(Path::new(&k.path))) {
        let rel = Path::new(&k.path);
        if keep_mine && mine.iter().any(|m| m.path == k.path) {
            continue;
        }
        let now = stamp_of(root, rel);
        let copy = match k.existed {
            true => stamp(Some(&dir.join(&k.copy))),
            false => "-".into(),
        };
        // already as the snapshot has it: nothing to write
        if now == copy {
            continue;
        }
        // changed since the job ended, or no stamp of how it ended (a crash mid-job):
        // the person's version stays
        let why = match &k.left {
            Some(l) if *l == now => None,
            Some(_) => Some(newer),
            None => Some(UNSEEN),
        };
        if let Some(why) = why {
            r.skipped.push(Skipped {
                folder: k.path.clone(),
                why: why.into(),
            });
            continue;
        }
        let done = match k.existed {
            true => match reach(root, rel, true).map_err(io_says)? {
                Some(at) => {
                    clear(&at).map_err(io_says)?;
                    copy_entry(&dir, Path::new(&k.copy), &at).map_err(io_says)?;
                    true
                }
                None => false,
            },
            false => remove(root, rel)?,
        };
        if !done {
            linked_files.push(linked(rel));
        }
    }
    put_empty(root, to)?;
    r.skipped.extend(linked_files);
    Ok(r)
}

/// Empty folders: the snapshot's made again, others removed (deepest first,
/// so a folder emptied by removing its empty child goes too).
fn put_empty(root: &Path, to: &Snapshot) -> Result<(), String> {
    let ignored = ignored_list(root)?.into_iter().collect();
    let mut dirs = walk(root, &ignored, false)?.dirs;
    let want: HashSet<&Path> = to.empty.iter().map(Path::new).collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs.iter().filter(|d| !want.contains(d.as_path())) {
        if fs::read_dir(root.join(d)).is_ok_and(|mut e| e.next().is_none()) {
            fs::remove_dir(root.join(d)).map_err(io_says)?;
        }
    }
    for e in want.into_iter().filter(|e| plain_rel(e)) {
        if let Some(at) = reach(root, e, true).map_err(io_says)? {
            if fs::symlink_metadata(&at).is_err() {
                fs::create_dir(at).map_err(io_says)?;
            }
        }
    }
    Ok(())
}

/// Moves every `.git` below the root that the snapshot did not have into the
/// job's folder (`repos/<path>`): never deleted, its commits may be nowhere else.
fn move_new_nested(p: &Project, before: &Snapshot) -> Result<Vec<Skipped>, String> {
    let ignored = ignored_list(&p.root)?.into_iter().collect();
    let had: HashSet<&String> = before.nested.iter().collect();
    let repos = job_dir(p, &before.job).join("repos");
    let mut moved = vec![];
    for n in walk(&p.root, &ignored, true)?
        .nested
        .iter()
        .filter(|n| !had.contains(n))
    {
        let Some(at) = reach(&p.root, Path::new(n), false).map_err(io_says)? else {
            continue;
        };
        let mut to = repos.join(n);
        let mut i = 1;
        while fs::symlink_metadata(&to).is_ok() {
            i += 1;
            to = repos.join(format!("{n}.{i}"));
        }
        let fail = |e: io::Error| {
            format!("Wilco could not move {n} out of the project, so nothing was put back: {e}.")
        };
        fs::create_dir_all(to.parent().expect("has a parent")).map_err(fail)?;
        fs::rename(&at, &to).map_err(fail)?;
        moved.push(Skipped {
            folder: n.clone(),
            why: format!("{MOVED}{}", to.display()),
        });
    }
    Ok(moved)
}

/// Writes the snapshot's `.gitignore` files back, so a nested repo the job
/// un-ignored is ignored again.
fn put_rules(p: &Project, s: &Snapshot) -> Result<(), String> {
    let raw = out(&p.root, &["ls-tree", "-r", "-z", &s.tree], &[])?;
    for rec in raw.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let text = String::from_utf8_lossy(rec);
        let Some((head, _)) = text.split_once('\t') else {
            continue;
        };
        let rel = &crate::platform::fs::path_from_bytes(&rec[head.len() + 1..]);
        let f: Vec<&str> = head.split(' ').collect();
        if f.len() == 3 && f[1] == "blob" && plain_rel(rel) && rel.ends_with(".gitignore") {
            write_file(&p.root, rel, f[0], Src::Blob(f[2]))?;
        }
    }
    Ok(())
}

pub fn undo(p: &Project, job: &str, mine: &[Mine], keep_mine: bool) -> Result<Restored, String> {
    let before = load(p, job, "before")?;
    let undone = job_dir(p, job).join("undone");
    if undone.exists() {
        return Err("This job is already undone. Redo puts it back.".into());
    }
    if job_dir(p, job).join("pruned").exists() {
        return Err(PRUNED.into());
    }
    if !kill_project_scopes(p) {
        return Err(STOP.into());
    }
    let moved = move_new_nested(p, &before)?;
    // a restore that failed midway left a half-undone project: the job's
    // version is the "after" taken by that first try, never this state
    let undoing = job_dir(p, job).join("undoing");
    if !undoing.exists() {
        // shortcut: the rules go back only when the "after" snapshot can't be
        // taken, so a Redo still brings the job's .gitignore edits back otherwise.
        // Ignored files are copied too: Redo puts back any the Undo overwrites.
        if take(p, job, "after", true).is_err() {
            put_rules(p, &before)?;
            take(p, job, "after", true)?;
        }
        fs::write(&undoing, "").map_err(io_says)?;
    }
    let mut r = restore(p, &before, mine, keep_mine)?;
    r.skipped.extend(moved);
    // what a Redo should find: a file changed after this is the person's
    let mut after = load(p, job, "after")?;
    mark_end(p, &mut after)?;
    // the project as the Undo left it: a Redo checks nothing changed since
    take(p, job, "undone", false)?;
    fs::write(&undone, "").map_err(io_says)?;
    fs::remove_file(&undoing).map_err(io_says)?;
    Ok(r)
}

/// A Redo is safe: the job is undone and the project is as the Undo left it
/// (files, HEAD and branch), so putting the job back loses nothing.
pub fn redo_check(p: &Project, job: &str) -> Result<(), String> {
    check_job(job)?;
    if !job_dir(p, job).join("undone").exists() {
        return Err(NOT_UNDONE.into());
    }
    if job_dir(p, job).join("pruned").exists() {
        return Err(PRUNED.into());
    }
    let was = load(p, job, "undone").map_err(|_| NO_MARK.to_string())?;
    let scratch = tempfile::tempdir().map_err(io_says)?;
    let tree = git::tree_of_worktree(&p.root, scratch.path())?;
    let root = &p.root;
    let (head, branch) = (git::head(root), git::branch(root));
    let same = head == was.head && branch == was.branch;
    if !job_dir(p, job).join("redoing").exists() {
        return match tree == was.tree && same {
            true => Ok(()),
            false => Err(CHANGED_SINCE.into()),
        };
    }
    // a Redo that failed midway: the job's paths may be half put back, every
    // other path must still be as the Undo left it, HEAD where either left it
    let after = load(p, job, "after")?;
    let job_paths: HashSet<PathBuf> = changes(root, &was.tree, &after.tree)?
        .into_iter()
        .map(|c| c.rel)
        .collect();
    let others = changes(root, &was.tree, &tree)?
        .into_iter()
        .any(|c| !job_paths.contains(&c.rel));
    let moved = !same && (head != after.head || branch != after.branch);
    match others || moved {
        true => Err(CHANGED_SINCE.into()),
        false => Ok(()),
    }
}

/// The job's end state again: files, branches and HEAD; ignored files are not part of it.
/// Checked again once the project's commands are stopped, and what it replaces is kept
/// under `refs/wilco/redo/<job>` (the job's Undo puts that same state back).
pub fn redo(p: &Project, job: &str) -> Result<Restored, String> {
    redo_check(p, job)?;
    let after = load(p, job, "after")?;
    if !kill_project_scopes(p) {
        return Err(STOP.into());
    }
    redo_check(p, job)?;
    // taken again on a retry, so edits made after a failed Redo stay recoverable
    take(p, job, "redo", false)?;
    let redoing = job_dir(p, job).join("redoing");
    if !redoing.exists() {
        fs::write(&redoing, "").map_err(io_says)?;
    }
    let r = restore(p, &after, &[], false)?;
    for mark in ["undone", "undoing", "redoing"] {
        let at = job_dir(p, job).join(mark);
        if at.exists() {
            fs::remove_file(at).map_err(io_says)?;
        }
    }
    Ok(r)
}

/// Keeps the newest `keep` jobs' ignored copies and `refs/wilco/*` refs, and
/// those of `open` and of any job undone or half restored; older jobs lose
/// them and are marked so their Undo and Redo say why they can't. Their
/// records, and any nested repo an Undo moved aside, stay.
pub fn prune(p: &Project, open: &[&str], keep: usize) {
    let mut ids: Vec<String> = fs::read_dir(p.data.join("jobs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| check_job(id).is_ok())
        .collect();
    // ids start with the local time, so newest last
    ids.sort();
    let old = ids.len().saturating_sub(keep);
    let refs = git(
        &p.root,
        &["for-each-ref", "--format=%(refname)", "refs/wilco/"],
    )
    .unwrap_or_default();
    for id in &ids[..old] {
        let dir = job_dir(p, id);
        let held = ["undone", "undoing", "redoing", "pruned"]
            .iter()
            .any(|m| dir.join(m).exists());
        if held || open.contains(&id.as_str()) {
            continue;
        }
        if fs::write(dir.join("pruned"), "").is_err() {
            continue;
        }
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name == "ignored" || name.starts_with("ignored-") {
                let _ = fs::remove_dir_all(e.path());
            }
        }
        let mark = format!("/{id}/");
        for r in refs.lines().filter(|r| r.contains(&mark)) {
            let _ = git(&p.root, &["update-ref", "-d", r]);
        }
    }
}

/// What Undo will do, for the dialog. `who` is the work model's name.
pub fn undo_line(p: &Project, job: &str, who: &str) -> String {
    let name = p
        .root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Ok(before) = load(p, job, "before") else {
        return format!("{name} goes back to how it was before {who} started.");
    };
    let start = format!(
        "{name} goes back to exactly how it was at {}, before {who} started",
        clock(before.at)
    );
    let Ok(scratch) = tempfile::tempdir() else {
        return format!("{start}.");
    };
    let Ok(n) = git::tree_of_worktree(&p.root, scratch.path())
        .and_then(|t| changes(&p.root, &before.tree, &t))
    else {
        return format!("{start}.");
    };
    let n = match n.len() {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    };
    let root = &p.root;
    let moved = git::head(root) != before.head
        || git::branch(root) != before.branch
        || git::heads(root) != before.heads;
    match moved {
        true => format!(
            "{start}: {n}, and {} back where it was.",
            before.branch.as_deref().unwrap_or("HEAD")
        ),
        false => format!("{start}: {n}."),
    }
}

/// Local `hh:mm` of a unix time.
fn clock(at: u64) -> String {
    let tm = crate::platform::fs::local_time(at as i64);
    format!("{:02}:{:02}", tm.hour, tm.min)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases a link-free open must refuse, against both ways of opening.
    #[cfg(unix)]
    fn refuses_links_on_the_way(open: fn(&Path, &Path, libc::c_int) -> io::Result<fs::File>) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("root");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/b/f"), "in").unwrap();
        fs::write(t.path().join("outside"), "out").unwrap();
        symlink(root.join("a"), root.join("l")).unwrap();
        symlink("f", root.join("a/b/s")).unwrap();
        symlink(t.path(), root.join("a/up")).unwrap();
        let read = |rel: &str| {
            open(&root, Path::new(rel), libc::O_RDONLY).map(|f| {
                let mut s = String::new();
                io::Read::read_to_string(&mut &f, &mut s).unwrap();
                s
            })
        };
        assert_eq!(read("a/b/f").unwrap(), "in");
        for bad in [
            "l/b/f",
            "a/b/s",
            "a/up/outside",
            "../outside",
            "a/../../outside",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        assert!(open(&root, Path::new("/etc/hostname"), libc::O_RDONLY).is_err());
        // the root itself, and a folder by its name
        assert!(open(&root, Path::new(""), libc::O_RDONLY | libc::O_DIRECTORY).is_ok());
        assert!(open(&root, Path::new("a/b"), libc::O_RDONLY | libc::O_DIRECTORY).is_ok());
        assert!(open(&root, Path::new("l"), libc::O_RDONLY | libc::O_DIRECTORY).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_component_walk_refuses_a_symlink_anywhere_on_the_way() {
        refuses_links_on_the_way(open_beneath_walk);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn openat2_refuses_the_same() {
        refuses_links_on_the_way(open_no_links);
    }
    use crate::workshop::git::{git, test_home};
    use crate::workshop::paths::open;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    use std::path::Path;
    use std::process::Command;

    /// Git as a person would run it, for fixtures and checks: no global config,
    /// never writing the index on its own.
    fn plain_env(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> String {
        let o = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("HOME", test_home())
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_AUTHOR_NAME", "Linia")
            .env("GIT_AUTHOR_EMAIL", "linia@example.invalid")
            .env("GIT_COMMITTER_NAME", "Linia")
            .env("GIT_COMMITTER_EMAIL", "linia@example.invalid")
            .envs(env.iter().map(|(k, v)| (*k, *v)))
            .output_held()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn plain(dir: &Path, args: &[&str]) -> String {
        plain_env(dir, args, &[])
    }

    fn project(t: &tempfile::TempDir) -> Project {
        let root = t.path().join("linia-invoices");
        fs::create_dir_all(&root).unwrap();
        open(&root, &t.path().join("data"), &t.path().join("home")).unwrap()
    }

    fn init(p: &Project) {
        plain(&p.root, &["init", "-q", "-b", "main"]);
        plain(&p.root, &["config", "user.name", "Linia"]);
        plain(&p.root, &["config", "user.email", "linia@example.invalid"]);
    }

    /// A repo on main with one commit.
    fn repo(t: &tempfile::TempDir) -> Project {
        let p = project(t);
        init(&p);
        put(&p, "README.md", "invoices\n");
        plain(&p.root, &["add", "README.md"]);
        plain(&p.root, &["commit", "-qm", "start"]);
        p
    }

    fn put(p: &Project, rel: &str, text: &str) {
        let f = p.root.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }

    fn read(p: &Project, rel: &str) -> String {
        fs::read_to_string(p.root.join(rel)).unwrap()
    }

    /// The job's own git, as the git tool runs it.
    fn job(p: &Project, args: &[&str]) {
        git(&p.root, args).unwrap();
    }

    #[derive(Debug, PartialEq)]
    #[cfg(unix)]
    struct State {
        files: BTreeMap<String, String>,
        index: Option<Vec<u8>>,
        status: String,
        head: String,
        refs: String,
    }

    /// Everything Undo must put back: every entry's kind, mode and bytes, the
    /// index bytes, the status, HEAD and every branch.
    #[cfg(unix)]
    fn state(p: &Project) -> State {
        let index = fs::read(p.root.join(".git/index")).ok();
        let mut files = BTreeMap::new();
        let mut todo = vec![PathBuf::new()];
        while let Some(rel) = todo.pop() {
            for e in fs::read_dir(p.root.join(&rel)).unwrap().flatten() {
                let at = rel.join(e.file_name());
                if at == Path::new(".git") || at == Path::new(".wilco") {
                    continue;
                }
                let full = p.root.join(&at);
                let m = fs::symlink_metadata(&full).unwrap();
                let v = if m.is_symlink() {
                    format!("link {}", fs::read_link(&full).unwrap().display())
                } else if m.is_dir() {
                    todo.push(at.clone());
                    "dir".into()
                } else if m.len() > 1 << 20 {
                    format!("file {:o} {} bytes", m.mode() & 0o777, m.len())
                } else {
                    let bytes = fs::read(&full).unwrap();
                    let text = String::from_utf8_lossy(&bytes);
                    format!("file {:o} {text}", m.mode() & 0o777)
                };
                files.insert(at.to_string_lossy().into_owned(), v);
            }
        }
        State {
            files,
            index,
            status: plain(
                &p.root,
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--untracked-files=all",
                ],
            ),
            head: fs::read_to_string(p.root.join(".git/HEAD")).unwrap(),
            refs: plain(
                &p.root,
                &[
                    "for-each-ref",
                    "--format=%(objectname) %(refname)",
                    "refs/heads",
                ],
            ),
        }
    }

    fn rev(p: &Project, r: &str) -> String {
        plain(&p.root, &["rev-parse", r]).trim().to_string()
    }

    #[cfg(unix)]
    #[test]
    fn undo_restores_staged_unstaged_and_untracked() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "README.md", "invoices, staged\n");
        plain(&p.root, &["add", "README.md"]);
        put(&p, "README.md", "invoices, staged, then more\n");
        put(&p, "new.txt", "staged new\n");
        plain(&p.root, &["add", "new.txt"]);
        put(&p, "loose.txt", "untracked\n");
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();

        put(&p, "README.md", "the job's\n");
        fs::remove_file(p.root.join("loose.txt")).unwrap();
        put(&p, "src/lib.rs", "pub fn total() {}\n");
        job(&p, &["add", "-A"]);
        job(&p, &["commit", "-q", "-m", "job"]);
        put(&p, "after.txt", "after the commit\n");

        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
        assert!(r.files >= 4, "{r:?}");
    }

    #[cfg(unix)]
    #[test]
    fn undo_restores_an_unborn_repo() {
        let t = tempfile::tempdir().unwrap();
        let p = project(&t);
        init(&p);
        put(&p, "a.txt", "staged\n");
        plain(&p.root, &["add", "a.txt"]);
        put(&p, "b.txt", "untracked\n");
        let was = state(&p);
        let s = take(&p, "j1", "before", true).unwrap();
        assert_eq!(
            (s.head.as_deref(), s.branch.as_deref()),
            (None, Some("main"))
        );

        job(&p, &["add", "-A"]);
        job(&p, &["commit", "-q", "-m", "job"]);
        job(&p, &["switch", "-q", "-c", "side"]);
        put(&p, "c.txt", "job\n");

        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
        assert_eq!(read(&p, ".git/HEAD"), "ref: refs/heads/main\n");
    }

    #[cfg(unix)]
    #[test]
    fn undo_restores_modes_links_and_odd_names() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "my file.txt", "spaces\n");
        put(&p, "ă.txt", "ă\n");
        put(&p, "run.sh", "#!/bin/sh\n");
        fs::set_permissions(p.root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink("my file.txt", p.root.join("ln")).unwrap();
        fs::create_dir(p.root.join("keep")).unwrap();
        plain(&p.root, &["add", "-A"]);
        plain(&p.root, &["commit", "-qm", "odd"]);
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();

        fs::set_permissions(p.root.join("run.sh"), fs::Permissions::from_mode(0o644)).unwrap();
        fs::remove_file(p.root.join("ln")).unwrap();
        symlink("ă.txt", p.root.join("ln")).unwrap();
        put(&p, "ă.txt", "changed\n");
        fs::remove_file(p.root.join("my file.txt")).unwrap();
        put(&p, "made/deep/x", "x\n");
        fs::remove_file(p.root.join("made/deep/x")).unwrap();
        fs::create_dir(p.root.join("empty")).unwrap();
        put(&p, "new dir/fișier", "new\n");
        fs::remove_dir(p.root.join("keep")).unwrap();

        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
    }

    #[cfg(unix)]
    #[test]
    fn undo_restores_branches_and_keeps_the_tips() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();

        put(&p, "a.txt", "a\n");
        job(&p, &["add", "a.txt"]);
        job(&p, &["commit", "-q", "-m", "on main"]);
        let main_job = rev(&p, "main");
        job(&p, &["switch", "-q", "-c", "feature"]);
        for (f, x) in [("b.txt", "b\n"), ("c.txt", "c\n")] {
            put(&p, f, x);
            job(&p, &["add", f]);
            job(&p, &["commit", "-q", "-m", f]);
        }
        let feature = rev(&p, "feature");

        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
        assert!(!state(&p).refs.contains("feature"));
        assert_eq!(rev(&p, "refs/wilco/after/j1/heads/feature"), feature);
        assert_eq!(rev(&p, "refs/wilco/after/j1/HEAD"), feature);
        assert_eq!(rev(&p, "refs/wilco/after/j1/heads/main"), main_job);
    }

    #[cfg(unix)]
    #[test]
    fn ignored_files_come_back_and_big_folders_say_so() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", ".env.local\ncache/\ntarget/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        put(&p, ".env.local", "TOKEN=linia\n");
        let env = p.root.join(".env.local");
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        fs::File::open(&env).unwrap().set_modified(old).unwrap();
        fs::create_dir_all(p.root.join("cache")).unwrap();
        fs::File::create(p.root.join("cache/big"))
            .unwrap()
            .set_len(210 << 20)
            .unwrap();
        put(&p, "target/debug/app", "bin\n");
        let was = state(&p);
        let mut s = take(&p, "j1", "before", true).unwrap();
        let lines: Vec<String> = s.skipped.iter().map(skipped_line).collect();
        assert_eq!(
            lines,
            [
                "cache is over 200 MB and isn't copied back.",
                "target isn't copied back. cargo rebuilds it on the next run.",
            ]
        );

        put(&p, ".env.local", "TOKEN=the job's\n");
        mark_end(&p, &mut s).unwrap();
        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
        assert_eq!(fs::metadata(&env).unwrap().modified().unwrap(), old);
        assert_eq!(r.skipped, s.skipped);
    }

    #[test]
    fn an_ignored_file_edited_after_the_job_survives_undo_and_redo() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", ".env\n.env.local\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for f in [".env", ".env.local"] {
            put(&p, f, "TOKEN=linia\n");
            fs::File::open(p.root.join(f))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let mut s = take(&p, "j1", "before", true).unwrap();
        // the job changes .env.local; it ends; then the person adds a key to .env
        put(&p, ".env.local", "TOKEN=the job's\n");
        mark_end(&p, &mut s).unwrap();
        put(&p, ".env", "TOKEN=linia\nAPI_KEY=new\n");

        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(read(&p, ".env"), "TOKEN=linia\nAPI_KEY=new\n");
        assert_eq!(read(&p, ".env.local"), "TOKEN=linia\n");
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        assert!(
            lines.contains(&".env stays as you have it: it changed after the job ended.".into()),
            "{lines:?}"
        );
        // Redo brings the job's .env.local back and leaves the person's .env alone
        redo(&p, "j1").unwrap();
        assert_eq!(read(&p, ".env.local"), "TOKEN=the job's\n");
        assert_eq!(read(&p, ".env"), "TOKEN=linia\nAPI_KEY=new\n");
    }

    #[test]
    fn undo_with_keep_mine_leaves_an_ignored_file_the_person_saved() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", ".env\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        put(&p, ".env", "TOKEN=linia\n");
        let mut s = take(&p, "j1", "before", true).unwrap();
        put(&p, ".env", "TOKEN=mine, saved in the editor\n");
        mark_end(&p, &mut s).unwrap();
        let mine = [Mine {
            path: ".env".into(),
            base: None,
            at: 0,
            lines: None,
        }];
        undo(&p, "j1", &mine, true).unwrap();
        assert_eq!(read(&p, ".env"), "TOKEN=mine, saved in the editor\n");
    }

    #[cfg(unix)]
    #[test]
    fn ignored_changed_by_a_tool_is_copied_first() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", "target/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        put(&p, "target/notes.txt", "mine\n");
        let was = state(&p);
        let mut s = take(&p, "j1", "before", true).unwrap();

        for rel in ["target/notes.txt", "target/new.txt", "README.md"] {
            keep_ignored(&p, &mut s, rel).unwrap();
            put(&p, rel, "the job's\n");
        }
        let kept: Vec<(&str, bool)> = s.kept.iter().map(|k| (&*k.path, k.existed)).collect();
        assert_eq!(
            kept,
            [("target/notes.txt", true), ("target/new.txt", false)]
        );
        let saved = fs::read_to_string(job_dir(&p, "j1").join("before.json")).unwrap();
        let saved: Snapshot = serde_json::from_str(&saved).unwrap();
        assert_eq!(saved.kept, s.kept);

        mark_end(&p, &mut s).unwrap();
        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
    }

    #[cfg(unix)]
    fn ten(change: &[(usize, &str)]) -> String {
        (1..=10)
            .map(|n| match change.iter().find(|(at, _)| *at == n) {
                Some((_, l)) => format!("{l}\n"),
                None => format!("line {n}\n"),
            })
            .collect()
    }

    /// A job changes line 2 of render.rs and other.txt; then the person edits
    /// render.rs line `line`. Returns the state before the job and the Mine.
    #[cfg(unix)]
    fn person_edits(p: &Project, line: (usize, &str)) -> (State, Vec<Mine>) {
        put(p, "src/render.rs", &ten(&[]));
        put(p, "other.txt", "other\n");
        plain(&p.root, &["add", "-A"]);
        plain(&p.root, &["commit", "-qm", "render"]);
        let was = state(p);
        take(p, "j1", "before", true).unwrap();
        put(p, "src/render.rs", &ten(&[(2, "line 2, the job's")]));
        put(p, "other.txt", "the job's\n");
        let base = plain(&p.root, &["hash-object", "-w", "src/render.rs"]);
        let edited = if line.0 == 2 {
            ten(&[line])
        } else {
            ten(&[(2, "line 2, the job's"), line])
        };
        put(p, "src/render.rs", &edited);
        let mine = vec![Mine {
            path: "src/render.rs".into(),
            base: Some(base.trim().into()),
            at: 0,
            lines: Some((line.0 as u32, line.0 as u32)),
        }];
        (was, mine)
    }

    #[cfg(unix)]
    #[test]
    fn keep_mine_merges_around_the_person_edit() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let (_, mine) = person_edits(&p, (9, "line 9, mine"));
        let r = undo(&p, "j1", &mine, true).unwrap();
        assert_eq!(read(&p, "src/render.rs"), ten(&[(9, "line 9, mine")]));
        assert_eq!(read(&p, "other.txt"), "other\n");
        assert!(r.kept_as_left.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn keep_mine_conflict_keeps_the_person_file() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let (_, mine) = person_edits(&p, (2, "line 2, mine"));
        let r = undo(&p, "j1", &mine, true).unwrap();
        assert_eq!(read(&p, "src/render.rs"), ten(&[(2, "line 2, mine")]));
        assert_eq!(read(&p, "other.txt"), "other\n");
        assert_eq!(r.kept_as_left, ["src/render.rs"]);
    }

    #[cfg(unix)]
    #[test]
    fn undo_mine_too_puts_it_back() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let (was, mine) = person_edits(&p, (9, "line 9, mine"));
        let r = undo(&p, "j1", &mine, false).unwrap();
        assert_eq!(state(&p), was);
        assert!(r.kept_as_left.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn redo_brings_the_job_back() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "loose.txt", "untracked\n");
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();
        put(&p, "README.md", "the job's\n");
        fs::remove_file(p.root.join("loose.txt")).unwrap();
        job(&p, &["add", "-A"]);
        job(&p, &["commit", "-q", "-m", "job"]);
        job(&p, &["switch", "-q", "-c", "feature"]);
        put(&p, "staged.txt", "staged\n");
        job(&p, &["add", "staged.txt"]);
        put(&p, "untracked.txt", "untracked\n");
        let done = state(&p);

        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
        redo(&p, "j1").unwrap();
        assert_eq!(state(&p), done);
    }

    #[test]
    fn redo_refuses_after_a_later_edit_and_keeps_it() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        take(&p, "j1", "before", true).unwrap();
        put(&p, "a.txt", "job\n");
        undo(&p, "j1", &[], false).unwrap();
        put(&p, "b.txt", "mine\n");
        assert_eq!(redo(&p, "j1").unwrap_err(), CHANGED_SINCE);
        assert_eq!(read(&p, "b.txt"), "mine\n");
        assert!(!p.root.join("a.txt").exists());
        // the person's edit gone again: Redo is safe
        fs::remove_file(p.root.join("b.txt")).unwrap();
        redo(&p, "j1").unwrap();
        assert_eq!(read(&p, "a.txt"), "job\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_redo_can_be_tried_again() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "keep/x.txt", "x\n");
        take(&p, "j1", "before", true).unwrap();
        put(&p, "keep/x.txt", "job\n");
        put(&p, "sub/a.txt", "job\n");
        undo(&p, "j1", &[], false).unwrap();
        fs::set_permissions(&p.root, fs::Permissions::from_mode(0o555)).unwrap();
        let failed = redo(&p, "j1");
        fs::set_permissions(&p.root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(failed.is_err());
        redo(&p, "j1").unwrap();
        assert_eq!(read(&p, "sub/a.txt"), "job\n");
        assert_eq!(read(&p, "keep/x.txt"), "job\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_redo_retried_keeps_an_edit_outside_the_job() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "keep/x.txt", "x\n");
        take(&p, "j1", "before", true).unwrap();
        put(&p, "keep/x.txt", "job\n");
        put(&p, "sub/a.txt", "job\n");
        undo(&p, "j1", &[], false).unwrap();
        fs::set_permissions(&p.root, fs::Permissions::from_mode(0o555)).unwrap();
        let failed = redo(&p, "j1");
        fs::set_permissions(&p.root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(failed.is_err());
        put(&p, "README.md", "mine, after the failed Redo\n");
        assert_eq!(redo(&p, "j1").unwrap_err(), CHANGED_SINCE);
        assert_eq!(read(&p, "README.md"), "mine, after the failed Redo\n");
        // put back as the Undo left it: the retry goes on
        put(&p, "README.md", "invoices\n");
        redo(&p, "j1").unwrap();
        assert_eq!(read(&p, "sub/a.txt"), "job\n");
        assert_eq!(read(&p, "keep/x.txt"), "job\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_redo_retried_keeps_what_it_overwrites() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "keep/x.txt", "x\n");
        take(&p, "j1", "before", true).unwrap();
        put(&p, "keep/x.txt", "job\n");
        put(&p, "sub/a.txt", "job\n");
        undo(&p, "j1", &[], false).unwrap();
        fs::set_permissions(&p.root, fs::Permissions::from_mode(0o555)).unwrap();
        let failed = redo(&p, "j1");
        fs::set_permissions(&p.root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(failed.is_err());
        // an edit to the job's own file after the failed Redo: the retry overwrites it
        put(&p, "keep/x.txt", "mine, after the failed Redo\n");
        redo(&p, "j1").unwrap();
        assert_eq!(read(&p, "keep/x.txt"), "job\n");
        assert_eq!(
            plain(&p.root, &["show", "refs/wilco/redo/j1/tree:keep/x.txt"]),
            "mine, after the failed Redo\n"
        );
    }

    #[test]
    fn redo_refuses_a_job_that_is_not_undone() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        take(&p, "j1", "before", true).unwrap();
        put(&p, "a.txt", "job\n");
        assert_eq!(redo(&p, "j1").unwrap_err(), NOT_UNDONE);
        put(&p, "a.txt", "job, then mine\n");
        assert_eq!(redo(&p, "j1").unwrap_err(), NOT_UNDONE);
        assert_eq!(read(&p, "a.txt"), "job, then mine\n");
        // redone once: a second Redo refuses
        undo(&p, "j1", &[], false).unwrap();
        redo(&p, "j1").unwrap();
        assert_eq!(redo(&p, "j1").unwrap_err(), NOT_UNDONE);
    }

    #[test]
    fn redo_refuses_after_a_later_job() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        take(&p, "j1", "before", true).unwrap();
        put(&p, "a.txt", "job\n");
        undo(&p, "j1", &[], false).unwrap();
        // a later job that only committed: the tree is the same, HEAD is not
        take(&p, "j2", "before", true).unwrap();
        job(&p, &["commit", "-q", "--allow-empty", "-m", "j2"]);
        let head = rev(&p, "HEAD");
        assert_eq!(redo(&p, "j1").unwrap_err(), CHANGED_SINCE);
        assert_eq!(rev(&p, "HEAD"), head);
        put(&p, "c.txt", "j2\n");
        assert_eq!(redo(&p, "j1").unwrap_err(), CHANGED_SINCE);
        assert_eq!(read(&p, "c.txt"), "j2\n");
    }

    #[cfg(unix)]
    #[test]
    fn redo_keeps_what_it_replaces_and_can_be_undone() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();
        put(&p, "a.txt", "job\n");
        undo(&p, "j1", &[], false).unwrap();
        redo(&p, "j1").unwrap();
        let kept = load(&p, "j1", "redo").unwrap();
        assert_eq!(rev(&p, "refs/wilco/redo/j1/tree^{tree}"), kept.tree);
        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_refs_survive_gc() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "README.md", "staged\n");
        plain(&p.root, &["add", "README.md"]);
        put(&p, "README.md", "unstaged\n");
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();
        job(&p, &["add", "-A"]);
        job(&p, &["commit", "-q", "-m", "job"]);
        job(&p, &["switch", "-q", "-c", "feature"]);
        put(&p, "f.txt", "f\n");
        job(&p, &["add", "f.txt"]);
        job(&p, &["commit", "-q", "-m", "f"]);
        let feature = rev(&p, "feature");

        undo(&p, "j1", &[], false).unwrap();
        plain(&p.root, &["reflog", "expire", "--expire=now", "--all"]);
        plain(&p.root, &["gc", "-q", "--prune=now"]);
        redo(&p, "j1").unwrap();
        assert_eq!(rev(&p, "HEAD"), feature);
        plain(&p.root, &["reflog", "expire", "--expire=now", "--all"]);
        plain(&p.root, &["gc", "-q", "--prune=now"]);
        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
        assert_eq!(plain(&p.root, &["show", ":README.md"]), "staged\n");
    }

    #[cfg(unix)]
    #[test]
    fn undo_removes_a_nested_repo_the_job_made() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", "vendor/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        fs::create_dir_all(p.root.join("vendor/lib")).unwrap();
        plain(&p.root.join("vendor/lib"), &["init", "-q"]);
        let was = state(&p);
        let s = take(&p, "j1", "before", true).unwrap();
        assert_eq!(s.nested, ["vendor/lib/.git"]);

        fs::create_dir_all(p.root.join("sub")).unwrap();
        plain(&p.root.join("sub"), &["init", "-q"]);
        put(&p, "sub/a.txt", "a\n");
        fs::create_dir_all(p.root.join("vendor/other")).unwrap();
        plain(&p.root.join("vendor/other"), &["init", "-q"]);

        plain(
            &p.root.join("vendor/other"),
            &["commit", "-q", "--allow-empty", "-m", "mine"],
        );

        let r = undo(&p, "j1", &[], false).unwrap();
        assert!(!p.root.join("vendor/other/.git").exists());
        assert!(!p.root.join("sub").exists());
        // never deleted: moved into the job's folder, and the result says where
        let moved = job_dir(&p, "j1").join("repos");
        assert!(moved.join("sub/.git/HEAD").is_file());
        let log = plain(&moved.join("vendor/other"), &["log", "--format=%s"]);
        assert_eq!(log, "mine\n");
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        for n in ["sub/.git", "vendor/other/.git"] {
            let want = format!(
                "{n} was made after the job started, so Wilco moved it to {} instead of removing it.",
                moved.join(n).display()
            );
            assert!(lines.contains(&want), "{lines:?}");
        }
        // vendor/other itself stays: ignored, made by a command
        fs::remove_dir(p.root.join("vendor/other")).unwrap();
        assert_eq!(state(&p), was);
    }

    #[test]
    fn a_huge_untracked_file_is_left_out_with_a_line() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        fs::File::create(p.root.join("dump.bin"))
            .unwrap()
            .set_len(210 << 20)
            .unwrap();
        put(&p, "small.txt", "small\n");
        let s = take(&p, "j1", "before", true).unwrap();
        let files = plain(&p.root, &["ls-tree", "-r", "--name-only", &s.tree]);
        assert_eq!(files, "README.md\nsmall.txt\n");
        let lines: Vec<String> = s.skipped.iter().map(skipped_line).collect();
        assert_eq!(lines, ["dump.bin is over 200 MB and isn't copied back."]);
        // the job deletes the small file and shrinks the big one: Undo puts the small
        // one back and leaves the big one as it is, never deleted
        fs::remove_file(p.root.join("small.txt")).unwrap();
        put(&p, "dump.bin", "trimmed\n");
        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(read(&p, "small.txt"), "small\n");
        assert_eq!(read(&p, "dump.bin"), "trimmed\n");
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        assert_eq!(lines, ["dump.bin is over 200 MB and isn't copied back."]);
    }

    /// A project with an ignored .env and target/, its job "j1" snapshotted.
    fn ignored_job(t: &tempfile::TempDir) -> (Project, Snapshot) {
        let p = repo(t);
        put(&p, ".gitignore", ".env\ntarget/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        put(&p, ".env", "TOKEN=linia\n");
        put(&p, "target/notes.txt", "mine\n");
        let s = take(&p, "j1", "before", true).unwrap();
        (p, s)
    }

    #[test]
    fn a_go_on_that_rewrites_what_the_first_run_wrote_is_undone() {
        let t = tempfile::tempdir().unwrap();
        let (p, mut s) = ignored_job(&t);
        put(&p, ".env", "TOKEN=run one\n");
        mark_end(&p, &mut s).unwrap();
        go_on_starts(&p, &mut s).unwrap();
        put(&p, ".env", "TOKEN=the go on's longer\n");
        mark_end(&p, &mut s).unwrap();
        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(read(&p, ".env"), "TOKEN=linia\n", "{:?}", r.skipped);
    }

    #[test]
    fn what_only_the_go_on_touched_is_undone() {
        let t = tempfile::tempdir().unwrap();
        let (p, mut s) = ignored_job(&t);
        mark_end(&p, &mut s).unwrap();
        go_on_starts(&p, &mut s).unwrap();
        put(&p, ".env", "TOKEN=the go on's\n");
        // in a folder the snapshot didn't copy: the tool keeps a copy first
        keep_ignored(&p, &mut s, "target/notes.txt").unwrap();
        put(&p, "target/notes.txt", "the go on's notes\n");
        mark_end(&p, &mut s).unwrap();
        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(read(&p, ".env"), "TOKEN=linia\n", "{:?}", r.skipped);
        assert_eq!(read(&p, "target/notes.txt"), "mine\n", "{:?}", r.skipped);
    }

    #[test]
    fn an_edit_between_the_runs_stays_after_undo() {
        let t = tempfile::tempdir().unwrap();
        let (p, mut s) = ignored_job(&t);
        mark_end(&p, &mut s).unwrap();
        put(&p, ".env", "TOKEN=linia\nAPI_KEY=mine\n");
        go_on_starts(&p, &mut s).unwrap();
        mark_end(&p, &mut s).unwrap();
        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(read(&p, ".env"), "TOKEN=linia\nAPI_KEY=mine\n");
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        assert!(
            lines.contains(&".env stays as you have it: it changed after the job ended.".into()),
            "{lines:?}"
        );
    }

    #[test]
    fn a_go_on_keeps_the_stamp_of_a_file_the_person_changed_and_no_stamp_leaves_it() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", ".env\n.env.local\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        put(&p, ".env", "TOKEN=linia\n");
        put(&p, ".env.local", "TOKEN=linia\n");
        let mut s = take(&p, "j1", "before", true).unwrap();
        put(&p, ".env.local", "TOKEN=the job's\n");
        mark_end(&p, &mut s).unwrap();
        // between the job's end and its Go on, the person edits .env; the Go on ends
        put(&p, ".env", "TOKEN=linia\nAPI_KEY=new\n");
        go_on_starts(&p, &mut s).unwrap();
        mark_end(&p, &mut s).unwrap();
        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(read(&p, ".env"), "TOKEN=linia\nAPI_KEY=new\n");
        assert_eq!(read(&p, ".env.local"), "TOKEN=linia\n");
        assert!(r.skipped.iter().any(|k| k.why == NEWER_JOB));

        // a job that never ended (Wilco stopped mid-job): its ignored files stay
        take(&p, "j2", "before", true).unwrap();
        put(&p, ".env.local", "TOKEN=the second job's\n");
        let r = undo(&p, "j2", &[], false).unwrap();
        assert_eq!(read(&p, ".env.local"), "TOKEN=the second job's\n");
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        assert!(
            lines.contains(
                &".env.local stays as you have it: Wilco has no record of how the job left it."
                    .into()
            ),
            "{lines:?}"
        );
    }

    #[test]
    fn old_jobs_lose_their_copies_and_refs_but_not_the_open_or_undone_one() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", ".env\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        put(&p, ".env", "TOKEN=linia\n");
        for i in 0..6 {
            take(&p, &format!("j{i}"), "before", true).unwrap();
        }
        fs::write(job_dir(&p, "j1").join("undone"), "").unwrap();
        prune(&p, &["j0"], 2);
        let refs = plain(
            &p.root,
            &["for-each-ref", "--format=%(refname)", "refs/wilco"],
        );
        for i in 0..6 {
            let id = format!("j{i}");
            let kept = ["j0", "j1", "j4", "j5"].contains(&id.as_str());
            assert_eq!(job_dir(&p, &id).join("ignored").exists(), kept, "{id}");
            assert_eq!(refs.contains(&format!("/{id}/")), kept, "{id}: {refs}");
        }
        assert_eq!(undo(&p, "j2", &[], false).unwrap_err(), PRUNED);
        assert!(job_dir(&p, "j2").join("before.json").is_file());
    }

    #[test]
    fn a_gitlink_in_the_index_copy_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        take(&p, "j1", "before", true).unwrap();
        let head = rev(&p, "HEAD");
        let copy = job_dir(&p, "j1").join("before.index");
        plain_env(
            &p.root,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{head},lib"),
            ],
            &[("GIT_INDEX_FILE", &copy)],
        );
        put(&p, "a.txt", "job\n");
        job(&p, &["add", "a.txt"]);
        let index = fs::read(p.root.join(".git/index")).unwrap();
        let err = undo(&p, "j1", &[], false).unwrap_err();
        assert_eq!(
            err,
            "lib has its own git folder. Wilco does not work on nested repositories."
        );
        assert_eq!(fs::read(p.root.join(".git/index")).unwrap(), index);
        assert_eq!(read(&p, "a.txt"), "job\n");
    }

    #[cfg(unix)]
    #[test]
    fn undo_never_writes_through_a_link_the_job_planted() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "src/main.rs", "fn main() {}\n");
        plain(&p.root, &["add", "-A"]);
        plain(&p.root, &["commit", "-qm", "main"]);
        let outside = t.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();
        fs::remove_dir_all(p.root.join("src")).unwrap();
        symlink(&outside, p.root.join("src")).unwrap();

        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert_eq!(state(&p), was);
    }

    #[test]
    fn undo_line_says_what_goes_back() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let s = take(&p, "j1", "before", true).unwrap();
        put(&p, "a.txt", "a\n");
        assert_eq!(
            undo_line(&p, "j1", "Qwen3.6"),
            format!(
                "linia-invoices goes back to exactly how it was at {}, before Qwen3.6 started: 1 file.",
                clock(s.at)
            )
        );
        put(&p, "README.md", "changed\n");
        job(&p, &["add", "-A"]);
        job(&p, &["commit", "-q", "-m", "job"]);
        assert_eq!(
            undo_line(&p, "j1", "Qwen3.6"),
            format!(
                "linia-invoices goes back to exactly how it was at {}, before Qwen3.6 started: 2 files, and main back where it was.",
                clock(s.at)
            )
        );
        assert_eq!(clock(s.at).len(), 5);
    }

    #[test]
    fn skipped_lines_say_how_it_comes_back() {
        let line = |folder: &str, why: &str| {
            skipped_line(&Skipped {
                folder: folder.into(),
                why: why.into(),
            })
        };
        assert_eq!(
            line("web/node_modules", NAMED),
            "web/node_modules isn't copied back. npm install puts it back."
        );
        assert_eq!(
            line(".venv", NAMED),
            ".venv isn't copied back. Make it again with python -m venv."
        );
        assert_eq!(
            line("venv", NAMED),
            "venv isn't copied back. Make it again with python -m venv."
        );
        assert_eq!(
            line("dist", NAMED),
            "dist isn't copied back. The next build makes it again."
        );
        assert_eq!(
            line("build", BUDGET),
            "build isn't copied back. The next build makes it again."
        );
        assert_eq!(
            line("cache", BIG),
            "cache is over 200 MB and isn't copied back."
        );
        assert_eq!(
            line("target", BIG),
            "target is over 200 MB and isn't copied back. cargo rebuilds it on the next run."
        );
    }

    #[test]
    fn job_ids_are_plain() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        for bad in ["", "../x", "a/b", "a b"] {
            assert!(take(&p, bad, "before", true).is_err(), "{bad:?}");
        }
        assert!(take(&p, "j1", "during", true).is_err());
        assert_eq!(job_dir(&p, "j1"), p.data.join("jobs/j1"));
    }

    #[cfg(unix)]
    #[test]
    fn undo_never_follows_a_link_planted_above_an_ignored_file() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", "cache\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        put(&p, "cache/notes", "mine\n");
        // a stand-in for the person's ~/.ssh, never the real one
        let ssh = t.path().join("home/.ssh");
        fs::create_dir_all(&ssh).unwrap();
        fs::write(ssh.join("known_hosts"), "host key\n").unwrap();
        let mut s = take(&p, "j1", "before", true).unwrap();
        keep_ignored(&p, &mut s, "cache/known_hosts").unwrap();
        put(&p, "cache/known_hosts", "the job's\n");
        fs::remove_dir_all(p.root.join("cache")).unwrap();
        symlink(&ssh, p.root.join("cache")).unwrap();
        mark_end(&p, &mut s).unwrap();

        let r = undo(&p, "j1", &[], false).unwrap();
        assert_eq!(
            fs::read_to_string(ssh.join("known_hosts")).unwrap(),
            "host key\n"
        );
        assert!(!ssh.join("notes").exists());
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        for f in ["cache/notes", "cache/known_hosts"] {
            let want = format!("{f} isn't put back: a folder above it is now a link or a file.");
            assert!(lines.contains(&want), "{lines:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn copying_never_goes_through_a_link_on_the_way() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        // a stand-in for the person's ~/.ssh, never the real one
        let ssh = t.path().join("home/.ssh");
        fs::create_dir_all(&ssh).unwrap();
        fs::write(ssh.join("id"), "key\n").unwrap();
        symlink(&ssh, p.root.join("cache")).unwrap();
        symlink(ssh.join("id"), p.root.join("id")).unwrap();
        let to = t.path().join("copy");
        assert!(copy_entry(&p.root, Path::new("cache/id"), &to).is_err());
        assert!(!to.exists());
        // a link itself is copied as a link, never read through
        copy_entry(&p.root, Path::new("id"), &to).unwrap();
        assert_eq!(fs::read_link(&to).unwrap(), ssh.join("id"));
        let (files, _, _) = files_under(&p.root, Path::new("cache"));
        assert_eq!(files, [PathBuf::from("cache")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_in_an_ignored_folder_is_skipped_not_read() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", "run/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        put(&p, "run/log", "log\n");
        let fifo = std::ffi::CString::new(
            p.root
                .join("run/pipe")
                .into_os_string()
                .into_encoded_bytes(),
        )
        .unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let (root, data) = (p.root.clone(), p.data.clone());
        std::thread::spawn(move || {
            let p = Project {
                root,
                id: "fifo".into(),
                data,
            };
            tx.send(take(&p, "j1", "before", true)).unwrap();
        });
        let s = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the snapshot hung on a FIFO")
            .unwrap();
        let kept: Vec<&str> = s.kept.iter().map(|k| &*k.path).collect();
        assert_eq!(kept, ["run/log"]);
        assert_eq!(
            s.skipped,
            [Skipped {
                folder: "run/pipe".into(),
                why: SPECIAL.into()
            }]
        );
    }

    #[cfg(unix)]
    #[test]
    fn undo_keeps_permission_bits() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "secret.txt", "mine\n");
        put(&p, "tool.sh", "#!/bin/sh\n");
        plain(&p.root, &["add", "-A"]);
        plain(&p.root, &["commit", "-qm", "files"]);
        fs::set_permissions(p.root.join("secret.txt"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(p.root.join("tool.sh"), fs::Permissions::from_mode(0o700)).unwrap();
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();
        put(&p, "secret.txt", "the job's\n");
        put(&p, "tool.sh", "#!/bin/sh\necho job\n");
        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
    }

    #[cfg(unix)]
    #[test]
    fn undo_works_when_the_job_unignored_a_nested_repo() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", "vendor/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        fs::create_dir_all(p.root.join("vendor/lib")).unwrap();
        plain(&p.root.join("vendor/lib"), &["init", "-q"]);
        let was = state(&p);
        take(&p, "j1", "before", true).unwrap();
        put(&p, ".gitignore", "");
        put(&p, "a.txt", "job\n");
        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(state(&p), was);
    }

    #[test]
    fn one_undo_per_job() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        take(&p, "j1", "before", true).unwrap();
        put(&p, "a.txt", "job\n");
        undo(&p, "j1", &[], false).unwrap();
        assert_eq!(
            undo(&p, "j1", &[], false).unwrap_err(),
            "This job is already undone. Redo puts it back."
        );
        redo(&p, "j1").unwrap();
        assert_eq!(read(&p, "a.txt"), "job\n");
        undo(&p, "j1", &[], false).unwrap();
        assert!(!p.root.join("a.txt").exists());
    }

    #[test]
    fn ignored_copies_stop_at_the_file_count() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", "many/\nhalf/\nrest/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        for (dir, n) in [
            ("many", COUNT_MAX + 1),
            ("half", COUNT_MAX / 2 + 1),
            ("rest", COUNT_MAX / 2 + 1),
        ] {
            for i in 0..n {
                put(&p, &format!("{dir}/{i}"), "x");
            }
        }
        let s = take(&p, "j1", "before", true).unwrap();
        let folders: Vec<(&str, &str)> = s.skipped.iter().map(|k| (&*k.folder, &*k.why)).collect();
        assert!(folders.contains(&("many", MANY)), "{folders:?}");
        assert_eq!(folders.len(), 2, "{folders:?}");
        assert_eq!(s.kept.len(), COUNT_MAX / 2 + 1);
        assert_eq!(
            skipped_line(&s.skipped[0]),
            format!("{} isn't copied back.", s.skipped[0].folder)
        );
    }
}
