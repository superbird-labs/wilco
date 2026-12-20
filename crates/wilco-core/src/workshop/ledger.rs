//! The job record, the person's edits during a job, and Commit.
#[cfg(test)]
use crate::platform::process::HeldStart;
use crate::workshop::event::{Changed, Summary};
use crate::workshop::git::{self, git_raw};
use crate::workshop::paths::{Mode, Project};
use crate::workshop::snapshot::{self, Mine, Restored, Snapshot};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone)]
pub struct JobRecord {
    pub id: String,
    pub task: String,
    pub mode: Mode,
    pub model: String,
    pub started: u64,
    pub before: Snapshot,
    /// The last blob the job wrote through a tool; None = deleted.
    pub tool_wrote: BTreeMap<String, Option<String>>,
    pub mine: Vec<Mine>,
    pub commands: Vec<CommandRecord>,
    pub asked: u32,
    pub ended: Option<End>,
    /// How the job had ended before its Undo: a Redo puts that back.
    #[serde(default)]
    pub undone_from: Option<End>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CommandRecord {
    /// "model" or "you"
    pub who: String,
    pub command: String,
    pub exit: Option<i32>,
    pub ms: u64,
    pub tests: Option<String>,
}

pub use super::event::End;

const RUNNERS: [&str; 14] = [
    "cargo test",
    "cargo nextest",
    "npm test",
    "npm run test",
    "pnpm test",
    "yarn test",
    "pytest",
    "python -m pytest",
    "python -m unittest",
    "go test",
    "make test",
    "node --test",
    "npx vitest",
    "npx jest",
];
const LFS: &str = "This project keeps files in Git LFS, which Wilco's git does not run, so they would be committed whole. Commit in your own terminal.";
const OUTSIDE: &str = "That path is outside the project.";
/// Files a summary carries at most.
const SUMMARY_FILES: usize = 2000;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `YYYYMMDD-HHMMSS-<4 hex>`, local time.
pub fn new_job_id() -> String {
    let tm = crate::platform::fs::local_time(now() as i64);
    let mut r = [0u8; 2];
    let _ = getrandom::fill(&mut r);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:02x}{:02x}",
        tm.year, tm.month, tm.day, tm.hour, tm.min, tm.sec, r[0], r[1]
    )
}

fn record_path(p: &Project, job: &str) -> io::Result<PathBuf> {
    snapshot::check_job(job).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    Ok(snapshot::job_dir(p, job).join("job.json"))
}

impl JobRecord {
    /// `<job dir>/job.json`; the model's messages for Go on sit beside it in `messages.json`.
    pub fn save(&self, p: &Project) -> io::Result<()> {
        let path = record_path(p, &self.id)?;
        fs::create_dir_all(path.parent().expect("in the job dir"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec(self)?)?;
        fs::rename(tmp, path)
    }

    pub fn load(p: &Project, job: &str) -> io::Result<JobRecord> {
        Ok(serde_json::from_slice(&fs::read(record_path(p, job)?)?)?)
    }
}

/// The first and last line of `after` that differ from `before` (1-based); None when equal.
pub fn differing(before: &[u8], after: &[u8]) -> Option<(u32, u32)> {
    let lines = |b: &[u8]| -> Vec<Vec<u8>> {
        b.split_inclusive(|c| *c == b'\n')
            .map(<[u8]>::to_vec)
            .collect()
    };
    let (a, b) = (lines(before), lines(after));
    if a == b {
        return None;
    }
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(a.len().min(b.len()) - pre)
        .take_while(|(x, y)| x == y)
        .count();
    let first = pre + 1;
    Some((first as u32, (b.len() - suf).max(first) as u32))
}

/// Records the person's save of `rel` during the job. A file saved again
/// keeps its first base (what it was before the person touched it).
pub fn person_edit(
    p: &Project,
    rec: &mut JobRecord,
    rel: &str,
    before: Option<&[u8]>,
    after: &[u8],
) {
    let lines = differing(before.unwrap_or_default(), after);
    let at = now();
    if let Some(m) = rec.mine.iter_mut().find(|m| m.path == rel) {
        m.at = at;
        m.lines = match (m.lines, lines) {
            (Some((a, b)), Some((c, d))) => Some((a.min(c), b.max(d))),
            (x, y) => x.or(y),
        };
        return;
    }
    let base = before.and_then(|b| {
        match git_raw(&p.root, &["hash-object", "-w", "--stdin"], &[], Some(b)) {
            Ok((0, out, _)) => Some(String::from_utf8_lossy(&out).trim().to_string()),
            _ => None,
        }
    });
    rec.mine.push(Mine {
        path: rel.into(),
        base,
        at,
        lines,
    });
}

/// A tool of the job wrote or deleted `path`, itself or a folder holding it.
pub fn tool_touched(rec: &JobRecord, path: &str) -> bool {
    rec.tool_wrote.contains_key(path)
        || rec.tool_wrote.keys().any(|k| {
            path.strip_prefix(k.as_str())
                .is_some_and(|r| r.starts_with('/'))
        })
}

/// The files changed since the job started. `job`: not the person's alone.
pub fn changed(p: &Project, rec: &JobRecord) -> Result<Vec<Changed>, String> {
    let scratch = tempfile::tempdir().map_err(|e| format!("Could not list the changes: {e}."))?;
    let now = git::tree_of_worktree(&p.root, scratch.path())?;
    Ok(git::numstat(&p.root, &rec.before.tree, &now)?
        .into_iter()
        .map(|(path, n)| {
            let you = rec.mine.iter().any(|m| m.path == path);
            // shortcut: a file the person edited that the job changed only through
            // a command counts as the person's alone; upgrade by hashing files
            // around each model command if the owner hits it
            let job = !you || tool_touched(rec, &path);
            let (added, removed) = n.unwrap_or_default();
            Changed {
                path,
                added,
                removed,
                binary: n.is_none(),
                job,
                you,
            }
        })
        .collect())
}

/// The number written before `word` on the line ("4 passed").
fn count(line: &str, word: &str) -> Option<u32> {
    let words: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || ",;|()=".contains(c))
        .filter(|w| !w.is_empty())
        .collect();
    words
        .windows(2)
        .find(|w| w[1] == word)
        .and_then(|w| w[0].parse().ok())
}

/// (passed, failed) as the runner printed them; (0, 0) when it didn't.
fn counts(out: &str) -> (u32, u32) {
    let lines: Vec<&str> = out.lines().collect();
    let both = |l: &str| {
        (
            count(l, "passed").unwrap_or(0),
            count(l, "failed").unwrap_or(0),
        )
    };
    // cargo: one line per test binary, summed
    let cargo: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| l.contains("test result:"))
        .collect();
    if !cargo.is_empty() {
        return cargo
            .iter()
            .map(|l| both(l))
            .fold((0, 0), |(p, f), (a, b)| {
                (p.saturating_add(a), f.saturating_add(b))
            });
    }
    // node: "# pass 3" (tap) or "ℹ pass 3" (spec)
    let node = |word: &str| {
        lines.iter().rev().find_map(|l| {
            let mut w = l.split_whitespace();
            matches!(w.next(), Some("#" | "ℹ")).then_some(())?;
            (w.next()? == word).then_some(())?;
            w.next()?.parse::<u32>().ok()
        })
    };
    if let Some(pass) = node("pass") {
        return (pass, node("fail").unwrap_or(0));
    }
    // jest and vitest: the "Tests" line; pytest: its last summary line
    let tests = lines.iter().rev().find(|l| {
        let t = l.trim_start();
        t.starts_with("Tests:") || t.starts_with("Tests ")
    });
    tests
        .or_else(|| lines.iter().rev().find(|l| both(l) != (0, 0)))
        .map(|l| both(l))
        .unwrap_or((0, 0))
}

/// "3 passed", "2 of 3 failed", "failed" or "passed" for a test command; None for any other.
pub fn tests_line(command: &str, exit: Option<i32>, output_tail: &str) -> Option<String> {
    let words: Vec<&str> = command
        .split_whitespace()
        .map(|w| if w == "python3" { "python" } else { w })
        .collect();
    let is_test = RUNNERS.iter().any(|r| {
        let r: Vec<&str> = r.split(' ').collect();
        words.windows(r.len()).any(|w| w == r.as_slice())
    });
    if !is_test {
        return None;
    }
    let (pass, fail) = counts(output_tail);
    Some(match () {
        _ if fail > 0 => format!("{fail} of {} failed", pass.saturating_add(fail)),
        _ if exit != Some(0) => "failed".into(),
        _ if pass > 0 => format!("{pass} passed"),
        _ => "passed".into(),
    })
}

/// The end of a job: files, totals, the model's commands and its last test result.
pub fn summary(p: &Project, rec: &JobRecord, ms: u64, steps: usize) -> Result<Summary, String> {
    let mut files = changed(p, rec)?;
    let model = || rec.commands.iter().filter(|c| c.who == "model");
    let root = &p.root;
    let (added, removed) = (
        files
            .iter()
            .map(|f| f.added)
            .fold(0u32, u32::saturating_add),
        files
            .iter()
            .map(|f| f.removed)
            .fold(0u32, u32::saturating_add),
    );
    // a page draws a few; the rest only as a count
    let more_files = files.len().saturating_sub(SUMMARY_FILES);
    files.truncate(SUMMARY_FILES);
    Ok(Summary {
        added,
        removed,
        commands: model().map(|c| (c.command.clone(), c.exit, c.ms)).collect(),
        tests: model().filter_map(|c| c.tests.clone()).next_back(),
        files,
        more_files,
        moved: git::head(root) != rec.before.head
            || git::branch(root) != rec.before.branch
            || git::heads(root) != rec.before.heads,
        ms,
        steps,
    })
}

/// `git diff --stat` and the first `max` bytes of the diff of `paths` since
/// the job started, for a drafted commit message.
pub fn diff_since(
    p: &Project,
    rec: &JobRecord,
    paths: &[String],
    max: usize,
) -> Result<(String, String), String> {
    if paths.is_empty() {
        return Ok(Default::default());
    }
    let scratch = tempfile::tempdir().map_err(|e| format!("Could not show the changes: {e}."))?;
    let now = git::tree_of_worktree(&p.root, scratch.path())?;
    let text = |args: &[&str]| -> Result<String, String> {
        // read only as far as needed: git is stopped past it
        let (_, lines, _, _) = git::git_head(&p.root, args, max / 64 + 1, max, b'\n', None)?;
        let mut out = String::new();
        for (l, _) in lines {
            if out.len() >= max {
                break;
            }
            out.push_str(&String::from_utf8_lossy(&l));
            out.push('\n');
        }
        Ok(out)
    };
    let (from, to) = (rec.before.tree.as_str(), now.as_str());
    let specs: Vec<String> = paths.iter().map(|p| format!(":(literal){p}")).collect();
    let with = |head: &[&'static str]| {
        let mut a: Vec<&str> = head.to_vec();
        a.extend([from, to, "--"]);
        a.extend(specs.iter().map(String::as_str));
        a
    };
    Ok((text(&with(&["diff", "--stat"]))?, text(&with(&["diff"]))?))
}

/// True: the job is undone and only Redo is offered. False: Undo is. A
/// restore that failed leaves this as it was, so the same button tries again
/// (and a refused git switch in the job is covered by its Undo).
pub fn offers_redo(p: &Project, rec: &JobRecord) -> bool {
    snapshot::job_dir(p, &rec.id).join("undone").exists()
}

pub fn undo_line(p: &Project, rec: &JobRecord) -> String {
    snapshot::undo_line(p, &rec.id, &rec.model)
}

/// Undo; on an error the record is unchanged and the error is the line to show.
pub fn undo(p: &Project, rec: &mut JobRecord, keep_mine: bool) -> Result<Restored, String> {
    let r = snapshot::undo(p, &rec.id, &rec.mine, keep_mine)?;
    rec.undone_from = rec.ended.replace(End::Undone);
    Ok(r)
}

/// Refused unless the job is undone and nothing changed since the Undo.
pub fn redo_check(p: &Project, rec: &JobRecord) -> Result<(), String> {
    snapshot::redo_check(p, &rec.id)
}

/// Redo; on an error the record is unchanged and the error is the line to show.
pub fn redo(p: &Project, rec: &mut JobRecord) -> Result<Restored, String> {
    let r = snapshot::redo(p, &rec.id)?;
    rec.ended = Some(rec.undone_from.take().unwrap_or(End::Kept));
    Ok(r)
}

pub struct CommitPlan {
    pub branch: Option<String>,
    /// Short head.
    pub after: Option<String>,
    /// The job's files; those the person changed too are marked `you`.
    pub files: Vec<Changed>,
    pub identity: Result<(), String>,
}

/// Host git ignores the project's attributes, so an LFS file would go in
/// whole; a nested repo is never touched.
fn can_commit(root: &Path) -> Result<(), String> {
    git::no_nested(root)?;
    let found = |at: &str| {
        let args = [
            "grep",
            "-q",
            "-F",
            "-e",
            "filter=lfs",
            at,
            "--",
            ".gitattributes",
            "*/.gitattributes",
        ];
        matches!(git_raw(root, &args, &[], None), Ok((0, _, _)))
    };
    let info = fs::read_to_string(git::dir_of(root).join("info/attributes"));
    match found("--untracked")
        || found("--cached")
        || found("HEAD")
        || info.is_ok_and(|s| s.contains("filter=lfs"))
    {
        true => Err(LFS.into()),
        false => Ok(()),
    }
}

pub fn commit_plan(p: &Project, rec: &JobRecord) -> Result<CommitPlan, String> {
    let root = &p.root;
    can_commit(root)?;
    Ok(CommitPlan {
        branch: git::branch(root),
        after: git::git(root, &["rev-parse", "--short", "HEAD"])
            .ok()
            .map(|h| h.trim().to_string()),
        files: changed(p, rec)?.into_iter().filter(|c| c.job).collect(),
        identity: git::identity(root),
    })
}

/// A file as git stores it: a link's target, or the file held open to stream.
enum Entry {
    Link(Vec<u8>),
    File(&'static str, fs::File),
}

/// The file at `rel` as git would store it, never read through a link;
/// None when it is gone (or under a link, where git can't see it either).
fn entry(root: &Path, rel: &str) -> io::Result<Option<Entry>> {
    let Some(at) = snapshot::reach(root, Path::new(rel), false)? else {
        return Ok(None);
    };
    let m = match fs::symlink_metadata(&at) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if m.file_type().is_symlink() {
        let target = fs::read_link(&at)?.into_os_string().into_encoded_bytes();
        return Ok(Some(Entry::Link(target)));
    }
    // shortcut: parents are checked, then opened by path; only the person's
    // own shell could swap one in between (no job runs during Commit)
    #[cfg(unix)]
    let f = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&at)?
    };
    #[cfg(windows)]
    let f = crate::platform::fs::open_no_follow(&at)?;
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(io::Error::other(format!("{rel} is not a file")));
    }
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        match m.permissions().mode() & 0o100 {
            0 => "100644",
            _ => "100755",
        }
    };
    // Windows keeps no run bit: the mode git already has stays (see commit)
    #[cfg(windows)]
    let mode = "100644";
    Ok(Some(Entry::File(mode, f)))
}

/// Commits exactly `paths` as they are in the work tree (gone ones as
/// deleted) on top of HEAD, through a temporary index: the person's other
/// staged work stays staged and uncommitted. No hook runs. The short hash.
pub fn commit(p: &Project, paths: &[String], message: &str) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("Write a commit message first.".into());
    }
    if paths.is_empty() {
        return Err("Tick at least one file to commit.".into());
    }
    let mut rels = vec![];
    for s in paths {
        let rel = Path::new(s);
        if !snapshot::plain_rel(rel) {
            return Err(OUTSIDE.into());
        }
        let parts: Vec<_> = rel.iter().map(|c| c.to_string_lossy()).collect();
        rels.push(parts.join("/"));
    }
    let root = &p.root;
    git::identity(root)?;
    can_commit(root)?;
    let fail = |e: io::Error| format!("Could not commit: {e}.");
    let scratch = tempfile::tempdir().map_err(fail)?;
    let index = scratch.path().join("index");
    let literal = ("GIT_LITERAL_PATHSPECS", OsStr::new("1"));
    let env = [("GIT_INDEX_FILE", index.as_os_str()), literal];
    let run = |args: &[&str], env: &[(&str, &OsStr)], input: Option<&[u8]>| match git_raw(
        root, args, env, input,
    )? {
        (0, out, _) => Ok(String::from_utf8_lossy(&out).trim().to_string()),
        (_, _, err) => Err(git::last_line(args, &err)),
    };
    let old = git::head(root);
    if let Some(h) = &old {
        run(&["read-tree", h], &env, None)?;
    }
    for rel in &rels {
        let hash = ["hash-object", "-w", "--stdin"];
        let hashed = |e: Entry| match e {
            Entry::Link(target) => Ok(("120000", run(&hash, &env, Some(&target))?)),
            Entry::File(mode, f) => match git::git_from(root, &hash, &env, f)? {
                (0, out, _) => {
                    // Windows has no run bit: a file git knows as runnable stays so
                    #[cfg(windows)]
                    let mode = match run(&["ls-files", "--stage", "--", rel], &env, None)? {
                        known if known.starts_with("100755 ") => "100755",
                        _ => mode,
                    };
                    Ok((mode, String::from_utf8_lossy(&out).trim().to_string()))
                }
                (_, _, err) => Err(git::last_line(&hash, &err)),
            },
        };
        match entry(root, rel).map_err(fail)? {
            Some(e) => {
                let (mode, blob) = hashed(e)?;
                let info = format!("{mode},{blob},{rel}");
                run(&["update-index", "--add", "--cacheinfo", &info], &env, None)?;
            }
            None => {
                run(&["update-index", "--force-remove", "--", rel], &env, None)?;
            }
        }
    }
    let tree = run(&["write-tree"], &env, None)?;
    if let Some(h) = &old {
        if run(&["rev-parse", &format!("{h}^{{tree}}")], &env, None)? == tree {
            return Err("Nothing new to commit.".into());
        }
    }
    let mut args = vec!["commit-tree", &tree];
    if let Some(h) = &old {
        args.extend(["-p", h]);
    }
    args.extend(["-F", "-"]);
    let message = format!("{}\n", message.trim_end());
    let new = run(&args, &env, Some(message.as_bytes()))?;
    let was = old.as_deref().unwrap_or("");
    run(&["update-ref", "HEAD", &new, was], &env, None)?;
    // the real index matches the new commit for these paths only
    let mut reset = vec!["reset", "-q", "--"];
    reset.extend(rels.iter().map(String::as_str));
    run(&reset, &[literal], None)?;
    run(&["rev-parse", "--short", &new], &[], None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workshop::git::test_home;
    use crate::workshop::paths::open;
    #[cfg(unix)]
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::process::Command;

    /// Git as a person would run it, for fixtures and checks: no global config.
    fn plain_in(dir: &Path, args: &[&str], input: Option<&[u8]>) -> String {
        let mut c = Command::new("git");
        c.args(args)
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
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = c.spawn_held().unwrap();
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.unwrap_or_default()).unwrap();
        }
        let o = child.wait_with_output().unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn plain(dir: &Path, args: &[&str]) -> String {
        plain_in(dir, args, None)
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

    fn put(p: &Project, rel: &str, text: &str) {
        let f = p.root.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }

    fn read(p: &Project, rel: &str) -> String {
        fs::read_to_string(p.root.join(rel)).unwrap()
    }

    /// A repo on main with README.md, src/a.rs and src/gone.rs committed.
    fn repo(t: &tempfile::TempDir) -> Project {
        let p = project(t);
        init(&p);
        put(&p, "README.md", "invoices\n");
        put(&p, "src/a.rs", "fn a() {}\n");
        put(&p, "src/gone.rs", "fn gone() {}\n");
        plain(&p.root, &["add", "."]);
        plain(&p.root, &["commit", "-qm", "start"]);
        p
    }

    fn record(p: &Project, job: &str) -> JobRecord {
        JobRecord {
            id: job.into(),
            task: "Fix the invoice totals".into(),
            mode: Mode::Risky,
            model: "Qwen3.6".into(),
            started: 1_766_000_000,
            before: snapshot::take(p, job, "before", false).unwrap(),
            tool_wrote: BTreeMap::new(),
            mine: vec![],
            commands: vec![],
            asked: 0,
            ended: None,
            undone_from: None,
        }
    }

    fn file(path: &str, added: u32, removed: u32, job: bool, you: bool) -> Changed {
        Changed {
            path: path.into(),
            added,
            removed,
            binary: false,
            job,
            you,
        }
    }

    const NO_NAME: &str = "Git does not know your name yet. In your own terminal run: git config --global user.name \"Your Name\" and git config --global user.email you@example.com";

    #[test]
    fn job_ids_have_the_date_and_four_hex() {
        let id = new_job_id();
        let b = id.as_bytes();
        assert_eq!(id.len(), 20, "{id}");
        assert!(b[..8].iter().all(u8::is_ascii_digit), "{id}");
        assert_eq!(b[8], b'-');
        assert!(b[9..15].iter().all(u8::is_ascii_digit), "{id}");
        assert_eq!(b[15], b'-');
        assert!(b[16..].iter().all(u8::is_ascii_hexdigit), "{id}");
    }

    #[test]
    fn commit_takes_exactly_the_given_files() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        // the person's own staged work, not part of the job
        put(&p, "notes.txt", "call Linia\n");
        plain(&p.root, &["add", "notes.txt"]);
        // the job's changes, and the person's unticked edit
        put(&p, "src/a.rs", "fn a() { total() }\n");
        fs::remove_file(p.root.join("src/gone.rs")).unwrap();
        put(&p, "README.md", "invoices, by Linia\n");
        let paths = vec!["src/a.rs".to_string(), "src/gone.rs".to_string()];
        let hash = commit(&p, &paths, "Fix the invoice totals").unwrap();
        assert_eq!(
            hash,
            plain(&p.root, &["rev-parse", "--short", "HEAD"]).trim()
        );
        assert_eq!(
            plain(&p.root, &["show", "--name-status", "--format=", "HEAD"]),
            "M\tsrc/a.rs\nD\tsrc/gone.rs\n"
        );
        assert_eq!(
            plain(&p.root, &["log", "-1", "--format=%B%an"]),
            "Fix the invoice totals\nLinia\n"
        );
        assert_eq!(
            plain(&p.root, &["status", "--porcelain"]),
            " M README.md\nA  notes.txt\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn commit_on_an_unborn_branch() {
        let t = tempfile::tempdir().unwrap();
        let p = project(&t);
        init(&p);
        put(&p, "invoice.txt", "total\n");
        put(&p, "run.sh", "#!/bin/sh\n");
        fs::set_permissions(p.root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink("invoice.txt", p.root.join("latest")).unwrap();
        put(&p, "later.txt", "not yet\n");
        let paths: Vec<String> = ["invoice.txt", "run.sh", "latest"]
            .map(String::from)
            .to_vec();
        commit(&p, &paths, "Start the invoices").unwrap();
        assert_eq!(plain(&p.root, &["rev-list", "--count", "HEAD"]), "1\n");
        assert_eq!(git::branch(&p.root).as_deref(), Some("main"));
        let tree = plain(&p.root, &["ls-tree", "HEAD"]);
        let modes: Vec<&str> = tree.lines().map(|l| l.split(' ').next().unwrap()).collect();
        assert_eq!(modes, ["100644", "120000", "100755"], "{tree}");
        assert_eq!(plain(&p.root, &["show", "HEAD:latest"]), "invoice.txt");
        assert_eq!(plain(&p.root, &["status", "--porcelain"]), "?? later.txt\n");
    }

    #[cfg(unix)]
    #[test]
    fn commit_never_runs_hooks() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let marker = t.path().join("hook-ran");
        let hooks = p.root.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        for h in [
            "pre-commit",
            "prepare-commit-msg",
            "commit-msg",
            "post-commit",
            "reference-transaction",
            "post-index-change",
        ] {
            let f = hooks.join(h);
            fs::write(&f, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
            fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        }
        plain(&p.root, &["config", "core.hooksPath", ".git/hooks"]);
        put(&p, "src/a.rs", "fn a() { 1 }\n");
        commit(&p, &["src/a.rs".to_string()], "One").unwrap();
        assert!(!marker.exists());
        assert_eq!(
            plain(&p.root, &["show", "--name-only", "--format=", "HEAD"]),
            "src/a.rs\n"
        );
    }

    #[test]
    fn commit_needs_a_message_and_a_name() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        put(&p, "src/a.rs", "fn a() { 1 }\n");
        let paths = ["src/a.rs".to_string()];
        assert_eq!(
            commit(&p, &paths, "  \n"),
            Err("Write a commit message first.".into())
        );
        plain(&p.root, &["config", "--unset", "user.name"]);
        plain(&p.root, &["config", "--unset", "user.email"]);
        assert_eq!(commit(&p, &paths, "One"), Err(NO_NAME.into()));
        let rec = record(&p, "j-name");
        assert_eq!(commit_plan(&p, &rec).unwrap().identity, Err(NO_NAME.into()));
        assert_eq!(plain(&p.root, &["rev-list", "--count", "HEAD"]), "1\n");
    }

    #[test]
    fn commit_refuses_lfs_and_nested_repos() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let rec = record(&p, "j-lfs");
        put(&p, "src/a.rs", "fn a() { 1 }\n");
        put(
            &p,
            "art/.gitattributes",
            "*.psd filter=lfs diff=lfs merge=lfs -text\n",
        );
        let paths = ["src/a.rs".to_string()];
        let lfs = "This project keeps files in Git LFS, which Wilco's git does not run, so they would be committed whole. Commit in your own terminal.";
        assert_eq!(commit(&p, &paths, "One"), Err(lfs.into()));
        assert_eq!(commit_plan(&p, &rec).err(), Some(lfs.into()));
        fs::remove_file(p.root.join("art/.gitattributes")).unwrap();
        // committed at HEAD but gone from the work tree still counts
        put(&p, ".gitattributes", "*.bin filter=lfs -text\n");
        plain(&p.root, &["add", ".gitattributes"]);
        plain(&p.root, &["commit", "-qm", "lfs"]);
        fs::remove_file(p.root.join(".gitattributes")).unwrap();
        assert_eq!(commit(&p, &paths, "One"), Err(lfs.into()));
        plain(&p.root, &["rm", "-q", "--cached", ".gitattributes"]);
        plain(&p.root, &["commit", "-qm", "no lfs"]);

        fs::create_dir_all(p.root.join("vendor/lib")).unwrap();
        plain(&p.root.join("vendor/lib"), &["init", "-q"]);
        let nested =
            "vendor/lib has its own git folder. Wilco does not work on nested repositories.";
        assert_eq!(commit(&p, &paths, "One"), Err(nested.into()));
        assert_eq!(commit_plan(&p, &rec).err(), Some(nested.into()));
        assert_eq!(plain(&p.root, &["rev-list", "--count", "HEAD"]), "3\n");
    }

    #[cfg(unix)]
    #[test]
    fn commit_refuses_paths_outside_and_never_reads_through_links() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        for bad in ["../x", ".git/config", "/etc/passwd", ".wilco/home/a", ""] {
            assert_eq!(
                commit(&p, &[bad.to_string()], "One"),
                Err("That path is outside the project.".into()),
                "{bad}"
            );
        }
        // src replaced by a link to an outside folder: src/a.rs is gone to git
        let outside = t.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("a.rs"), "secret\n").unwrap();
        fs::remove_dir_all(p.root.join("src")).unwrap();
        symlink(&outside, p.root.join("src")).unwrap();
        commit(&p, &["src/a.rs".to_string()], "Drop a").unwrap();
        assert_eq!(
            plain(&p.root, &["show", "--name-status", "--format=", "HEAD"]),
            "D\tsrc/a.rs\n"
        );
    }

    #[test]
    fn changed_marks_the_person_edits() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let mut rec = record(&p, "j-changed");
        // the job wrote a.rs through a tool, a command made c.rs
        put(&p, "src/a.rs", "fn a() {}\nfn b() {}\n");
        rec.tool_wrote.insert("src/a.rs".into(), Some("x".into()));
        put(&p, "src/c.rs", "fn c() {}\n");
        // the person edited README.md and a.rs
        let was = read(&p, "README.md");
        put(&p, "README.md", "linia invoices\n");
        person_edit(
            &p,
            &mut rec,
            "README.md",
            Some(was.as_bytes()),
            b"linia invoices\n",
        );
        let was = read(&p, "src/a.rs");
        put(&p, "src/a.rs", "fn a() {}\nfn b() {}\nfn d() {}\n");
        person_edit(
            &p,
            &mut rec,
            "src/a.rs",
            Some(was.as_bytes()),
            b"fn a() {}\nfn b() {}\nfn d() {}\n",
        );
        assert_eq!(
            changed(&p, &rec).unwrap(),
            vec![
                file("README.md", 1, 1, false, true),
                file("src/a.rs", 2, 0, true, true),
                file("src/c.rs", 1, 0, true, false),
            ]
        );
        let plan = commit_plan(&p, &rec).unwrap();
        assert_eq!(plan.branch.as_deref(), Some("main"));
        assert_eq!(
            plan.after,
            Some(
                plain(&p.root, &["rev-parse", "--short", "HEAD"])
                    .trim()
                    .into()
            )
        );
        assert_eq!(
            plan.files,
            vec![
                file("src/a.rs", 2, 0, true, true),
                file("src/c.rs", 1, 0, true, false)
            ]
        );
        assert_eq!(plan.identity, Ok(()));
    }

    #[test]
    fn person_edit_records_lines_and_base() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let mut rec = record(&p, "j-mine");
        let first = b"a\nb\nc\nd\n";
        person_edit(&p, &mut rec, "notes.txt", Some(first), b"a\nB\nc\nd\n");
        let blob = plain_in(&p.root, &["hash-object", "--stdin"], Some(first));
        assert_eq!(rec.mine.len(), 1);
        assert_eq!(rec.mine[0].path, "notes.txt");
        assert_eq!(rec.mine[0].base.as_deref(), Some(blob.trim()));
        assert_eq!(rec.mine[0].lines, Some((2, 2)));
        assert_eq!(
            plain(&p.root, &["cat-file", "blob", blob.trim()]).as_bytes(),
            first
        );
        // a second edit keeps the first base and widens the lines
        person_edit(
            &p,
            &mut rec,
            "notes.txt",
            Some(b"a\nB\nc\nd\n"),
            b"a\nB\nc\nD\n",
        );
        assert_eq!(rec.mine.len(), 1);
        assert_eq!(rec.mine[0].base.as_deref(), Some(blob.trim()));
        assert_eq!(rec.mine[0].lines, Some((2, 4)));
        // a new file has no base; a removed line is marked where it was
        person_edit(&p, &mut rec, "new.txt", None, b"x\ny\n");
        assert_eq!(rec.mine[1].base, None);
        assert_eq!(rec.mine[1].lines, Some((1, 2)));
        person_edit(
            &p,
            &mut rec,
            "cut.txt",
            Some(b"1\n2\n3\n4\n5\n"),
            b"1\n2\n4\n5\n",
        );
        assert_eq!(rec.mine[2].lines, Some((3, 3)));
    }

    #[test]
    fn tests_line_never_overflows_on_printed_counts() {
        let max = "test result: ok. 4294967295 passed; 1 failed";
        assert_eq!(
            tests_line("cargo test", Some(101), max).as_deref(),
            Some("1 of 4294967295 failed")
        );
        let two =
            "test result: ok. 4294967295 passed; 0 failed\ntest result: ok. 7 passed; 0 failed";
        assert_eq!(
            tests_line("cargo test", Some(0), two).as_deref(),
            Some("4294967295 passed")
        );
    }

    #[test]
    fn tests_line_reads_each_runner() {
        let cargo = "running 2 tests\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\n     Running tests/b.rs\ntest result: ok. 1 passed; 0 failed; 0 ignored\n";
        let cargo_fail = "test result: FAILED. 1 passed; 2 failed; 0 ignored\n";
        let pytest = "============ 4 passed, 1 failed in 0.12s ============\n";
        let pytest_q = "....\n4 passed in 0.03s\n";
        let jest = "Test Suites: 1 failed, 1 passed, 2 total\nTests:       2 failed, 5 passed, 7 total\nSnapshots:   0 total\n";
        let vitest = " Test Files  2 passed (2)\n      Tests  6 passed (6)\n   Duration  1.2s\n";
        let node = "# tests 3\n# suites 0\n# pass 3\n# fail 0\n";
        let node_spec = "ℹ tests 3\nℹ pass 2\nℹ fail 1\n";
        let go = "ok  \tlinia/invoices\t0.004s\n";
        let go_fail = "--- FAIL: TestTotal (0.00s)\nFAIL\tlinia/invoices\t0.004s\n";
        let cases: &[(&str, Option<i32>, &str, Option<&str>)] = &[
            ("cargo test", Some(0), cargo, Some("3 passed")),
            (
                "cargo test -p linia",
                Some(101),
                cargo_fail,
                Some("2 of 3 failed"),
            ),
            ("cargo nextest run", Some(0), "", Some("passed")),
            ("cd app && npm test", Some(1), jest, Some("2 of 7 failed")),
            ("npm run test", Some(0), vitest, Some("6 passed")),
            ("pnpm test", Some(0), vitest, Some("6 passed")),
            ("yarn test", Some(1), "", Some("failed")),
            ("pytest -q", Some(1), pytest, Some("1 of 5 failed")),
            ("python -m pytest", Some(0), pytest_q, Some("4 passed")),
            ("python3 -m unittest", Some(0), "OK\n", Some("passed")),
            ("go test ./...", Some(0), go, Some("passed")),
            ("go test ./...", Some(1), go_fail, Some("failed")),
            ("make test", Some(0), cargo, Some("3 passed")),
            ("node --test", Some(0), node, Some("3 passed")),
            ("node --test", Some(1), node_spec, Some("1 of 3 failed")),
            ("npx vitest run", Some(0), vitest, Some("6 passed")),
            ("npx jest", Some(1), jest, Some("2 of 7 failed")),
            // all counted ones passed, but the run failed (a later crate didn't build)
            ("cargo test", Some(101), cargo, Some("failed")),
            ("cargo test", None, "", Some("failed")),
            ("cargo build", Some(0), cargo, None),
            ("ls tests", Some(0), "", None),
            ("npm install", Some(0), "", None),
        ];
        for (cmd, exit, out, want) in cases {
            assert_eq!(
                tests_line(cmd, *exit, out).as_deref(),
                *want,
                "{cmd} {exit:?}"
            );
        }
    }

    #[test]
    fn summary_counts_files_commands_and_tests() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let mut rec = record(&p, "j-sum");
        put(&p, "src/a.rs", "fn a() {}\nfn b() {}\n");
        fs::remove_file(p.root.join("src/gone.rs")).unwrap();
        let run = |who: &str, command: &str, exit, tests: Option<&str>| CommandRecord {
            who: who.into(),
            command: command.into(),
            exit,
            ms: 1200,
            tests: tests.map(String::from),
        };
        rec.commands = vec![
            run("model", "cargo test", Some(101), Some("1 of 3 failed")),
            run("model", "cargo test", Some(0), Some("3 passed")),
            run("model", "ls", Some(0), None),
            run("you", "npm test", Some(1), Some("failed")),
        ];
        let s = summary(&p, &rec, 65_000, 9).unwrap();
        assert_eq!(
            s.files,
            vec![
                file("src/a.rs", 1, 0, true, false),
                file("src/gone.rs", 0, 1, true, false)
            ]
        );
        assert_eq!((s.added, s.removed), (1, 1));
        assert_eq!(
            s.commands,
            vec![
                ("cargo test".to_string(), Some(101), 1200),
                ("cargo test".to_string(), Some(0), 1200),
                ("ls".to_string(), Some(0), 1200),
            ]
        );
        assert_eq!(s.tests.as_deref(), Some("3 passed"));
        assert_eq!((s.ms, s.steps), (65_000, 9));
    }

    #[test]
    fn record_round_trips() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let mut rec = record(&p, "j-round");
        rec.tool_wrote.insert("src/a.rs".into(), Some("abc".into()));
        rec.tool_wrote.insert("src/gone.rs".into(), None);
        person_edit(&p, &mut rec, "README.md", Some(b"invoices\n"), b"x\n");
        rec.commands.push(CommandRecord {
            who: "model".into(),
            command: "cargo test".into(),
            exit: Some(0),
            ms: 900,
            tests: Some("3 passed".into()),
        });
        rec.asked = 2;
        rec.ended = Some(End::Committed {
            hash: "3f2a91c".into(),
            message: "Fix the invoice totals".into(),
        });
        rec.save(&p).unwrap();
        assert!(snapshot::job_dir(&p, "j-round").join("job.json").is_file());
        let back = JobRecord::load(&p, "j-round").unwrap();
        let json = |r: &JobRecord| serde_json::to_value(r).unwrap();
        assert_eq!(json(&back), json(&rec));
        assert_eq!(
            json(&rec)["ended"],
            serde_json::json!({"state": "committed", "hash": "3f2a91c", "message": "Fix the invoice totals"})
        );
        assert_eq!(json(&rec)["mode"], "risky");
        assert!(JobRecord::load(&p, "../j-round").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn one_undo_then_only_redo_and_a_failed_undo_can_be_tried_again() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let mut rec = record(&p, "j-undo");
        assert!(!offers_redo(&p, &rec));
        assert!(undo_line(&p, &rec).contains("before Qwen3.6 started"));
        put(&p, "README.md", "invoices, the job's\n");
        fs::remove_file(p.root.join("src/a.rs")).unwrap();
        // a.rs can't be written back: the restore fails after README.md went back
        let src = p.root.join("src");
        fs::set_permissions(&src, fs::Permissions::from_mode(0o555)).unwrap();
        let failed = undo(&p, &mut rec, false);
        fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(failed.is_err());
        assert_eq!(rec.ended, None);
        assert!(!offers_redo(&p, &rec), "Undo stays offered to try again");
        undo(&p, &mut rec, false).unwrap();
        assert_eq!(rec.ended, Some(End::Undone));
        assert!(offers_redo(&p, &rec));
        assert_eq!(read(&p, "README.md"), "invoices\n");
        assert_eq!(read(&p, "src/a.rs"), "fn a() {}\n");
        assert!(undo(&p, &mut rec, false).is_err());
        // the job's version survived the failed try
        redo(&p, &mut rec).unwrap();
        assert_eq!(rec.ended, Some(End::Kept));
        assert!(!offers_redo(&p, &rec));
        assert_eq!(read(&p, "README.md"), "invoices, the job's\n");
        assert!(!p.root.join("src/a.rs").exists());
    }

    #[test]
    fn undo_is_offered_after_a_refused_switch() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let start = git::head(&p.root).unwrap();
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
        let with_lib = git::head(&p.root).unwrap();
        plain(&p.root, &["rm", "-q", "--cached", "vendor/lib"]);
        put(&p, ".gitignore", "vendor/\n");
        plain(&p.root, &["add", ".gitignore"]);
        plain(&p.root, &["commit", "-qm", "no lib"]);
        fs::create_dir_all(p.root.join("vendor/lib")).unwrap();
        plain(&p.root.join("vendor/lib"), &["init", "-q"]);
        let mut rec = record(&p, "j-switch");
        assert!(git::git(&p.root, &["switch", "-q", "-c", "side", &with_lib]).is_err());
        assert!(!offers_redo(&p, &rec));
        undo(&p, &mut rec, false).unwrap();
        assert_eq!(read(&p, ".gitignore"), "vendor/\n");
        assert_eq!(git::branch(&p.root).as_deref(), Some("main"));
        assert!(offers_redo(&p, &rec));
    }

    #[test]
    fn redo_after_a_commit_brings_the_commit_back_and_commit_refuses_nothing_new() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let mut rec = record(&p, "j-commit");
        put(&p, "src/a.rs", "fn a() { 1 }\n");
        let hash = commit(&p, &["src/a.rs".into()], "Fix a").unwrap();
        rec.ended = Some(End::Committed {
            hash: hash.clone(),
            message: "Fix a".into(),
        });
        undo(&p, &mut rec, false).unwrap();
        redo(&p, &mut rec).unwrap();
        assert_eq!(
            rec.ended,
            Some(End::Committed {
                hash,
                message: "Fix a".into()
            })
        );
        let head = git::head(&p.root);
        assert_eq!(
            commit(&p, &["src/a.rs".into()], "Fix a again").unwrap_err(),
            "Nothing new to commit."
        );
        assert_eq!(git::head(&p.root), head);
    }

    #[test]
    fn commit_reads_a_big_file_without_trouble() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let big: Vec<u8> = (0..(9 << 20)).map(|i| (i % 251) as u8).collect();
        fs::write(p.root.join("data.bin"), &big).unwrap();
        commit(&p, &["data.bin".into()], "Data").unwrap();
        let blob = plain(&p.root, &["rev-parse", "HEAD:data.bin"]);
        let want = plain_in(&p.root, &["hash-object", "--stdin"], Some(&big));
        assert_eq!(blob, want);
    }

    #[test]
    fn a_summary_sends_at_most_2000_files_and_says_when_the_branch_moved() {
        let t = tempfile::tempdir().unwrap();
        let p = repo(&t);
        let rec = record(&p, "j-many");
        let s = summary(&p, &rec, 0, 0).unwrap();
        assert!(s.files.is_empty() && !s.moved && s.more_files == 0);
        // the job only committed: no file differs, the branch does
        plain(&p.root, &["commit", "-q", "--allow-empty", "-m", "job"]);
        assert!(summary(&p, &rec, 0, 0).unwrap().moved);
        for i in 0..2003 {
            put(&p, &format!("gen/f{i}.txt"), "x\n");
        }
        let s = summary(&p, &rec, 0, 0).unwrap();
        assert_eq!((s.files.len(), s.more_files, s.added), (2000, 3, 2003));
    }
}
