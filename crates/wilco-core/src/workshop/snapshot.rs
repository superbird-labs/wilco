//! The snapshot before every job, and Undo.
//!
//! A snapshot is a commit of the work tree as it is (staged, unstaged and
//! untracked work; ignored files are not part of it) at
//! `refs/wilco/before/<job>/tree`, with a copy of the index in the job's folder
//! and its tree at `…/index`, so gc keeps the staged blobs. Undo puts both back,
//! changing only what differs, in place, never through a link a command
//! planted; the job's own version stays at `refs/wilco/after/<job>/tree`. HEAD
//! and the branches are left alone: a job can't move them (`.git` is read-only
//! in the sandbox and the git tool only reads).
#[cfg(test)]
use crate::platform::process::HeldStart;
use crate::workshop::git::{self, git, git_raw};
use crate::workshop::paths::Project;
use crate::workshop::sandbox::kill_project_scopes;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

const BIG: &str = "over 200 MB";
/// Grew over 200 MB in the job: the after-version can't hold it, so it is never written over.
const GREW: &str = "over 200 MB now";
/// An older Wilco's job: it kept copies of ignored files this Wilco can't put back.
const OLD: &str = "an older Wilco's ignored files";
const LINKED: &str = "a folder above it is now a link or a file";
/// A nested repo made after the job: `moved to <where>`.
const MOVED: &str = "moved to ";
pub const PRUNED: &str =
    "This job is too old to undo: Wilco keeps what it needs for the last 20 jobs.";
/// Jobs whose snapshot refs are kept.
pub const KEEP_JOBS: usize = 20;
const STOP: &str =
    "Wilco could not stop this project's commands, so nothing was put back. Try again.";
const ODD: &str = "Git said something Wilco does not understand, so nothing was put back.";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Skipped {
    pub folder: String,
    pub why: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Snapshot {
    pub job: String,
    pub at: u64,
    pub tree: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub index: bool,
    /// Untracked files too big to keep.
    pub skipped: Vec<Skipped>,
}

/// The person's save of a file during the job.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Mine {
    pub path: String,
    pub at: u64,
    pub lines: Option<(u32, u32)>,
}

#[derive(Debug)]
pub struct Restored {
    pub files: usize,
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

/// The work tree and the index now, as `side` ("before" or "after") of `job`.
pub fn take(p: &Project, job: &str, side: &str) -> Result<Snapshot, String> {
    check_job(job)?;
    let root = &p.root;
    let dir = job_dir(p, job);
    fs::create_dir_all(&dir).map_err(io_says)?;
    let scratch = tempfile::tempdir().map_err(io_says)?;
    let (tree, big) = git::tree_of_worktree_big(root, scratch.path())?;
    let (head, branch) = (git::head(root), git::branch(root));
    let msg = format!("Wilco: {side} job {job}");
    let mut args = vec!["commit-tree", &tree, "-m", &msg];
    if let Some(h) = &head {
        args.extend(["-p", h]);
    }
    let who = [
        ("GIT_AUTHOR_NAME", "Wilco"),
        ("GIT_COMMITTER_NAME", "Wilco"),
        ("GIT_AUTHOR_EMAIL", "wilco@localhost"),
        ("GIT_COMMITTER_EMAIL", "wilco@localhost"),
    ]
    .map(|(k, v)| (k, OsStr::new(v)));
    let commit = String::from_utf8_lossy(&out(root, &args, &who)?)
        .trim()
        .to_string();
    let base = format!("refs/wilco/{side}/{job}");
    git(root, &["update-ref", &format!("{base}/tree"), &commit])?;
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
    Ok(Snapshot {
        job: job.into(),
        at: now(),
        tree,
        head,
        branch,
        index,
        skipped: big
            .into_iter()
            .map(|folder| Skipped {
                folder,
                why: BIG.into(),
            })
            .collect(),
    })
}

pub fn skipped_line(s: &Skipped) -> String {
    let f = &s.folder;
    match s.why.as_str() {
        BIG => format!("{f} is over 200 MB and isn't copied back."),
        GREW => format!("{f} is over 200 MB and changed during the job, so Undo left it as it is."),
        OLD => "This job ran on an older Wilco: the ignored files it changed can't be put back."
            .into(),
        LINKED => format!("{f} isn't put back: {LINKED}."),
        why => match why.strip_prefix(MOVED) {
            Some(to) => format!(
                "{f} was made after the job started, so Wilco moved it to {to} instead of removing it."
            ),
            None => format!("{f} isn't copied back."),
        },
    }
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

/// Writes blob `sha` as git mode `mode`, keeping the permission bits of the file
/// it replaces (only the executable bits follow git). False when a parent
/// is not a real folder.
fn write_file(root: &Path, rel: &Path, mode: &str, sha: &str) -> Result<bool, String> {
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
        let target = out(root, &["cat-file", "blob", sha], &[])?;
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
    let f = o.open(&at).map_err(io_says)?;
    git::git_into(root, &["cat-file", "blob", sha], f)?;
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
    let copy = job_dir(p, &to.job).join("before.index");
    put(to.index.then_some(copy.as_path()))?;
    if let Err(e) = git::no_nested(&p.root) {
        put(had.then_some(saved.as_path()))?;
        return Err(e);
    }
    Ok(())
}

/// The work tree and the index as `to` has them.
fn restore(p: &Project, to: &Snapshot) -> Result<Restored, String> {
    let root = &p.root;
    let scratch = tempfile::tempdir().map_err(io_says)?;
    let (now, big_now) = git::tree_of_worktree_big(root, scratch.path())?;
    let all = changes(root, &to.tree, &now)?;
    put_index(p, to, scratch.path())?;
    let mut r = Restored {
        files: 0,
        skipped: to.skipped.clone(),
    };
    // the ignore files first: a path the snapshot's rules ignore is not removed
    let (rules, rest): (Vec<&Change>, Vec<&Change>) = all
        .iter()
        .partition(|c| !c.gone() && c.rel.file_name() == Some(OsStr::new(".gitignore")));
    // a file too big to keep at the snapshot is not in its tree: never removed for that
    let big = |c: &Change| {
        to.skipped
            .iter()
            .any(|s| s.why == BIG && s.folder == c.name)
    };
    let rest: Vec<&Change> = rest.into_iter().filter(|c| !(c.gone() && big(c))).collect();
    let (grew, rest): (Vec<&Change>, Vec<&Change>) = rest
        .into_iter()
        .partition(|c| !c.gone() && big_now.contains(&c.name));
    r.skipped.extend(grew.iter().map(|c| Skipped {
        folder: c.name.clone(),
        why: GREW.into(),
    }));
    let (gone, rest): (Vec<&Change>, Vec<&Change>) = rest.into_iter().partition(|c| c.gone());
    r.files += rules.len() + rest.len();
    let mut linked_files = vec![];
    for c in &rules {
        if !write_file(root, &c.rel, &c.mode, &c.sha)? {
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
        if !remove(root, &c.rel)? {
            linked_files.push(linked(&c.rel));
            continue;
        }
        r.files += 1;
        // folders made for it go too (one that was empty before the job goes with them)
        let mut d = c.rel.parent();
        while let Some(dir) = d.filter(|d| !d.as_os_str().is_empty()) {
            if fs::remove_dir(root.join(dir)).is_err() {
                break;
            }
            d = dir.parent();
        }
    }
    for c in &rest {
        if !write_file(root, &c.rel, &c.mode, &c.sha)? {
            linked_files.push(linked(&c.rel));
        }
    }
    r.skipped.extend(linked_files);
    Ok(r)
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
            write_file(&p.root, rel, f[0], f[2])?;
        }
    }
    Ok(())
}

/// Moves every `.git` below the root (outside ignored folders) into the job's
/// folder (`repos/<path>`): never deleted, its commits may be nowhere else.
fn move_new_nested(p: &Project, job: &str) -> Result<Vec<Skipped>, String> {
    let repos = job_dir(p, job).join("repos");
    let mut moved = vec![];
    while let Some(dir) = git::find_nested(&p.root, git::NESTED_MAX)? {
        let n = dir.join(".git").to_string_lossy().into_owned();
        let fail = |e: io::Error| {
            format!("Wilco could not move {n} out of the project, so nothing was put back: {e}.")
        };
        let Some(at) = reach(&p.root, Path::new(&n), false).map_err(io_says)? else {
            return Err(fail(io::Error::other(LINKED)));
        };
        let mut to = repos.join(&n);
        let mut i = 1;
        while fs::symlink_metadata(&to).is_ok() {
            i += 1;
            to = repos.join(format!("{n}.{i}"));
        }
        fs::create_dir_all(to.parent().expect("has a parent")).map_err(fail)?;
        fs::rename(&at, &to).map_err(fail)?;
        moved.push(Skipped {
            folder: n.clone(),
            why: format!("{MOVED}{}", to.display()),
        });
    }
    Ok(moved)
}

/// Puts the project back as `before` has it; the job's version is kept as
/// "after" first. A restore that failed midway is simply tried again.
pub fn undo(p: &Project, before: &Snapshot) -> Result<Restored, String> {
    let dir = job_dir(p, &before.job);
    if dir.join("pruned").exists() {
        return Err(PRUNED.into());
    }
    if !kill_project_scopes(p) {
        return Err(STOP.into());
    }
    // the rules first: a nested repo the job un-ignored is the person's, never moved
    put_rules(p, before)?;
    let moved = move_new_nested(p, &before.job)?;
    // the first try keeps the job's version (its .gitignore edits aside); a retry
    // must not overwrite it with a half-undone one
    let undoing = dir.join("undoing");
    if !undoing.exists() {
        take(p, &before.job, "after")?;
        fs::write(&undoing, "").map_err(io_says)?;
    }
    let mut r = restore(p, before)?;
    r.skipped.extend(moved);
    let old = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("ignored"));
    if old {
        r.skipped.push(Skipped {
            folder: String::new(),
            why: OLD.into(),
        });
    }
    fs::remove_file(&undoing).map_err(io_says)?;
    Ok(r)
}

/// Keeps the newest `keep` jobs' `refs/wilco/*` refs, and those of `open` and
/// of a job half undone; older jobs lose them and are marked so their Undo
/// says why it can't. Their records, and any nested repo an Undo moved aside, stay.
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
        let held = ["undoing", "pruned"].iter().any(|m| dir.join(m).exists());
        if held || open.contains(&id.as_str()) {
            continue;
        }
        if fs::write(dir.join("pruned"), "").is_err() {
            continue;
        }
        // copies of ignored files older Wilcos kept
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("ignored") {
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
pub fn undo_line(p: &Project, before: &Snapshot, who: &str) -> String {
    let name = p
        .root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let start = format!(
        "{name} goes back to how it was at {}, before {who} started",
        clock(before.at)
    );
    // ignored files are not in the snapshot: say so, a deleted one is gone
    let ignored = "Ignored files (build output, .env) are not part of it: any the job changed or deleted stay that way.";
    let Ok(scratch) = tempfile::tempdir() else {
        return format!("{start}. {ignored}");
    };
    match git::tree_of_worktree(&p.root, scratch.path())
        .and_then(|t| changes(&p.root, &before.tree, &t))
    {
        Ok(n) if n.len() == 1 => format!("{start}: 1 file. {ignored}"),
        Ok(n) => format!("{start}: {} files. {ignored}", n.len()),
        Err(_) => format!("{start}. {ignored}"),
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
    use crate::workshop::git::test_home;
    use crate::workshop::paths::open;
    #[cfg(unix)]
    use std::collections::BTreeMap;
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
    fn undo_puts_back_staged_and_unstaged_work_and_keeps_the_job_on_a_ref() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", "*.log\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore logs"]);
        put(&p, "README.md", "invoices, staged\n");
        plain(&p.root, &["add", "README.md"]);
        put(&p, "README.md", "invoices, staged, then more\n");
        put(&p, "new.txt", "staged new\n");
        plain(&p.root, &["add", "new.txt"]);
        put(&p, "loose.txt", "untracked\n");
        put(&p, "keep.log", "ignored, untouched\n");
        let was = state(&p);
        let before = take(&p, "j1", "before").unwrap();

        // the job changes files only: .git is read-only in its sandbox
        put(&p, "README.md", "the job's\n");
        fs::remove_file(p.root.join("loose.txt")).unwrap();
        fs::remove_file(p.root.join("new.txt")).unwrap();
        put(&p, "src/lib.rs", "pub fn total() {}\n");

        let r = undo(&p, &before).unwrap();
        assert_eq!(state(&p), was);
        assert_eq!(r.files, 4);
        assert_eq!(
            plain(&p.root, &["show", ":README.md"]),
            "invoices, staged\n"
        );
        // nothing of the job is lost: its version stays on a private ref
        let kept = plain(&p.root, &["show", "refs/wilco/after/j1/tree:src/lib.rs"]);
        assert_eq!(kept, "pub fn total() {}\n");
        assert!(!job_dir(&p, "j1").join("undoing").exists());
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
        let s = take(&p, "j1", "before").unwrap();
        assert_eq!(
            (s.head.as_deref(), s.branch.as_deref()),
            (None, Some("main"))
        );
        put(&p, "a.txt", "job\n");
        put(&p, "c/d.txt", "job\n");
        undo(&p, &s).unwrap();
        assert_eq!(state(&p), was);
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
        plain(&p.root, &["add", "-A"]);
        plain(&p.root, &["commit", "-qm", "odd"]);
        let was = state(&p);
        let s = take(&p, "j1", "before").unwrap();

        fs::set_permissions(p.root.join("run.sh"), fs::Permissions::from_mode(0o644)).unwrap();
        fs::remove_file(p.root.join("ln")).unwrap();
        symlink("ă.txt", p.root.join("ln")).unwrap();
        put(&p, "ă.txt", "changed\n");
        fs::remove_file(p.root.join("my file.txt")).unwrap();
        put(&p, "new dir/deep/fișier", "new\n");

        undo(&p, &s).unwrap();
        assert_eq!(state(&p), was);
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
        let s = take(&p, "j1", "before").unwrap();
        put(&p, "secret.txt", "the job's\n");
        put(&p, "tool.sh", "#!/bin/sh\necho job\n");
        undo(&p, &s).unwrap();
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
        let s = take(&p, "j1", "before").unwrap();
        put(&p, "README.md", "the job's\n");
        plain(&p.root, &["reflog", "expire", "--expire=now", "--all"]);
        plain(&p.root, &["gc", "-q", "--prune=now"]);
        undo(&p, &s).unwrap();
        assert_eq!(state(&p), was);
        assert_eq!(plain(&p.root, &["show", ":README.md"]), "staged\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_undo_is_tried_again_and_keeps_the_first_after() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let was = state(&p);
        let s = take(&p, "j1", "before").unwrap();
        put(&p, "a.txt", "job\n");
        // as if the first try stopped half way
        take(&p, "j1", "after").unwrap();
        fs::write(job_dir(&p, "j1").join("undoing"), "").unwrap();
        fs::remove_file(p.root.join("a.txt")).unwrap();
        undo(&p, &s).unwrap();
        assert_eq!(state(&p), was);
        let kept = plain(&p.root, &["show", "refs/wilco/after/j1/tree:a.txt"]);
        assert_eq!(kept, "job\n");
    }

    #[cfg(unix)]
    #[test]
    fn undo_moves_a_nested_repo_the_job_made_and_leaves_the_person_one() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, ".gitignore", "vendor/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "ignore"]);
        fs::create_dir_all(p.root.join("vendor/lib")).unwrap();
        plain(&p.root.join("vendor/lib"), &["init", "-q"]);
        let was = state(&p);
        let s = take(&p, "j1", "before").unwrap();

        // the job makes a repo, and un-ignores the person's
        fs::create_dir_all(p.root.join("sub")).unwrap();
        plain(&p.root.join("sub"), &["init", "-q"]);
        plain(
            &p.root.join("sub"),
            &["commit", "-q", "--allow-empty", "-m", "mine"],
        );
        put(&p, "sub/a.txt", "a\n");
        put(&p, ".gitignore", "");

        let r = undo(&p, &s).unwrap();
        assert_eq!(state(&p), was);
        // never deleted: moved into the job's folder, and the result says where
        let moved = job_dir(&p, "j1").join("repos/sub/.git");
        let log = plain(&moved, &["log", "--format=%s"]);
        assert_eq!(log, "mine\n");
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        let want = format!(
            "sub/.git was made after the job started, so Wilco moved it to {} instead of removing it.",
            moved.display()
        );
        assert_eq!(lines, [want]);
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
        let s = take(&p, "j1", "before").unwrap();
        let files = plain(&p.root, &["ls-tree", "-r", "--name-only", &s.tree]);
        assert_eq!(files, "README.md\nsmall.txt\n");
        let lines: Vec<String> = s.skipped.iter().map(skipped_line).collect();
        assert_eq!(lines, ["dump.bin is over 200 MB and isn't copied back."]);
        // the job deletes the small file and shrinks the big one: Undo puts the small
        // one back and leaves the big one as it is, never deleted
        fs::remove_file(p.root.join("small.txt")).unwrap();
        put(&p, "dump.bin", "trimmed\n");
        let r = undo(&p, &s).unwrap();
        assert_eq!(read(&p, "small.txt"), "small\n");
        assert_eq!(read(&p, "dump.bin"), "trimmed\n");
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        assert_eq!(lines, ["dump.bin is over 200 MB and isn't copied back."]);
    }

    #[test]
    fn a_file_that_grew_over_200_mb_in_the_job_is_left_as_it_is() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "dump.bin", "small\n");
        let s = take(&p, "j1", "before").unwrap();
        // the after-version can't hold it either: writing the old one over it would lose it
        fs::OpenOptions::new()
            .write(true)
            .open(p.root.join("dump.bin"))
            .unwrap()
            .set_len(210 << 20)
            .unwrap();
        let r = undo(&p, &s).unwrap();
        assert_eq!(
            fs::metadata(p.root.join("dump.bin")).unwrap().len(),
            210 << 20
        );
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        assert_eq!(
            lines,
            ["dump.bin is over 200 MB and changed during the job, so Undo left it as it is."]
        );
    }

    #[test]
    fn undo_of_an_older_wilcos_job_says_ignored_files_stay() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let s = take(&p, "j1", "before").unwrap();
        // an older Wilco kept copies of the ignored files a job changed; this one can't use them
        fs::create_dir_all(job_dir(&p, "j1").join("ignored")).unwrap();
        let r = undo(&p, &s).unwrap();
        let lines: Vec<String> = r.skipped.iter().map(skipped_line).collect();
        assert_eq!(
            lines,
            ["This job ran on an older Wilco: the ignored files it changed can't be put back."]
        );
    }

    #[test]
    fn a_gitlink_in_the_index_copy_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let s = take(&p, "j1", "before").unwrap();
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
        let index = fs::read(p.root.join(".git/index")).unwrap();
        let err = undo(&p, &s).unwrap_err();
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
        let s = take(&p, "j1", "before").unwrap();
        fs::remove_dir_all(p.root.join("src")).unwrap();
        symlink(&outside, p.root.join("src")).unwrap();

        undo(&p, &s).unwrap();
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert_eq!(state(&p), was);
    }

    #[test]
    fn old_jobs_lose_their_refs_but_not_the_open_or_half_undone_one() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let mut s = vec![];
        for i in 0..6 {
            s.push(take(&p, &format!("j{i}"), "before").unwrap());
        }
        fs::write(job_dir(&p, "j1").join("undoing"), "").unwrap();
        fs::create_dir_all(job_dir(&p, "j2").join("ignored")).unwrap();
        prune(&p, &["j0"], 2);
        let refs = plain(
            &p.root,
            &["for-each-ref", "--format=%(refname)", "refs/wilco"],
        );
        for i in 0..6 {
            let id = format!("j{i}");
            let kept = ["j0", "j1", "j4", "j5"].contains(&id.as_str());
            assert_eq!(refs.contains(&format!("/{id}/")), kept, "{id}: {refs}");
        }
        // an older Wilco's copies of ignored files go too
        assert!(!job_dir(&p, "j2").join("ignored").exists());
        assert_eq!(undo(&p, &s[2]).unwrap_err(), PRUNED);
    }

    #[test]
    fn undo_line_says_what_goes_back() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let s = take(&p, "j1", "before").unwrap();
        put(&p, "a.txt", "a\n");
        assert_eq!(
            undo_line(&p, &s, "Qwen3.6"),
            format!(
                "linia-invoices goes back to how it was at {}, before Qwen3.6 started: 1 file. \
                 Ignored files (build output, .env) are not part of it: any the job changed or \
                 deleted stay that way.",
                clock(s.at)
            )
        );
        put(&p, "README.md", "changed\n");
        assert!(undo_line(&p, &s, "Qwen3.6").contains("started: 2 files. Ignored"));
        assert_eq!(clock(s.at).len(), 5);
    }

    #[test]
    fn skipped_lines_say_why() {
        let line = |folder: &str, why: &str| {
            skipped_line(&Skipped {
                folder: folder.into(),
                why: why.into(),
            })
        };
        assert_eq!(
            line("dump.bin", BIG),
            "dump.bin is over 200 MB and isn't copied back."
        );
        assert_eq!(
            line("src/a.rs", LINKED),
            "src/a.rs isn't put back: a folder above it is now a link or a file."
        );
        // an older Wilco's reasons still read
        assert_eq!(
            line("node_modules", "rebuilt, never copied"),
            "node_modules isn't copied back."
        );
    }

    #[test]
    fn job_ids_are_plain() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        for bad in ["", "../x", "a/b", "a b"] {
            assert!(take(&p, bad, "before").is_err(), "{bad:?}");
        }
        assert_eq!(job_dir(&p, "j1"), p.data.join("jobs/j1"));
    }

    /// A job record saved by an older Wilco, with the fields Undo no longer uses, still loads and undoes.
    #[test]
    fn an_older_snapshot_still_loads() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let s = take(&p, "j1", "before").unwrap();
        let old = serde_json::json!({
            "job": "j1", "side": "before", "at": s.at, "tree": s.tree, "head": s.head,
            "branch": "main", "heads": {"main": s.head}, "index": true,
            "kept": [{"path": ".env", "copy": "ignored/.env", "existed": true, "left": null, "held": false}],
            "skipped": [{"folder": "target", "why": "rebuilt, never copied"}],
            "nested": [], "empty": []
        });
        let back: Snapshot = serde_json::from_value(old).unwrap();
        put(&p, "a.txt", "job\n");
        undo(&p, &back).unwrap();
        assert!(!p.root.join("a.txt").exists());
    }
}
