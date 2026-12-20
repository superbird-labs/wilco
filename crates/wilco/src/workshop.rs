//! The Workshop in the app: the open project, its files, the person's shell
//! and the switch. One project at a time, held in `Shared.shop`.
//!
//! An old shell is never dropped under the shop lock: its reader may be
//! waiting on that lock to hand over output, and dropping waits for it.
use crate::app::Shared;
use crate::working::Working;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Instant;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};
use wilco_core::ask::Piece;
use wilco_core::sheets::{self, Kind, Sheet, ShopRecord, StepRecord};
use wilco_core::work;
use wilco_core::workshop::event::{Changed, Event, Summary};
use wilco_core::workshop::ledger::{self, End, JobRecord};
use wilco_core::workshop::paths::{self, Mode, Project, Want};
use wilco_core::workshop::sandbox::{self, Deadline, Sandbox};
use wilco_core::workshop::shell::{self, Did, Shell, ShellOut};
use wilco_core::workshop::snapshot::{self, Restored};
use wilco_core::workshop::tools as fsx;
use wilco_core::workshop::{git, risk};

/// Whether a job may have the internet here: Linux needs pasta for it.
#[cfg(target_os = "linux")]
use wilco_core::workshop::net::available as net_available;

/// macOS: the sandbox profile itself lets the network in; Windows has no sandbox to keep it
/// out. Nothing more is needed.
#[cfg(not(target_os = "linux"))]
fn net_available() -> Result<(), String> {
    Ok(())
}

const STOP_FIRST: &str = "Stop the job first.";
const NO_PROJECT: &str = "Open a project in the workshop first.";
/// Terminal text kept for a page that opens late.
const CATCH_UP: usize = 200 << 10;
/// An Out event grows by merging only up to this, so the catch-up drops old text in small steps.
const MERGE: usize = 16 << 10;
/// One command of the person's on screen: the first and the last 100 KB.
const HEAD: usize = 100 << 10;
const TAIL: usize = 100 << 10;
/// Output between commands (from programs left running): shown up to here until the next command.
const LOOSE: usize = 100 << 10;
const HIDDEN: &str = "Output from programs left running is hidden past 100 KB.\n";
const BLANK: &str = "Type a command first.";
const STALE: &str = "The crew changed this file since you pinned it. Press Esc to see its version.";
/// What the model is told of a command's output.
const DID_TAIL: usize = 2048;
/// Commands and edits kept for the model's note (the note itself shows the last 10 commands).
const DID_KEEP: usize = 200;
const SHOW_MAX: u64 = 2 << 20;
const EDIT_MAX: u64 = 8 << 20;
const TREE_MAX: usize = 5000;
/// Job commands number their units from 0 in each job; the person's shells from here up.
const SHELL_UNITS: u32 = 1 << 20;
static SHELLS: AtomicU32 = AtomicU32::new(0);

/// The job of the open project: running, or ended and waiting for Keep, Undo or Commit.
pub(crate) struct JobState {
    pub(crate) record: Arc<Mutex<JobRecord>>,
    pub(crate) running: bool,
    pub(crate) turn: Option<(usize, usize, u64, u64, u8)>,
    pub(crate) steps: Vec<StepRecord>,
    pub(crate) waiting: Option<Value>,
    pub(crate) summary: Option<Summary>,
    /// The tools' shared state while it runs (Extend moves its deadline).
    pub(crate) shop: Option<Arc<fsx::Shop>>,
    /// A model command runs now.
    pub(crate) command: bool,
    /// When its run ended.
    pub(crate) ended_at: Option<u64>,
}

/// A command the person typed, from its start to its end.
struct Typed {
    command: String,
    at: Instant,
    shown: usize,
    /// Kept past `HEAD`, shown at the end; `cut` bytes fell out of it.
    tail: String,
    cut: usize,
    /// The last of its output, for the model.
    did: String,
}

pub(crate) struct Open {
    project: Project,
    home: PathBuf,
    mode: Arc<Mutex<Mode>>,
    internet: Arc<AtomicBool>,
    shell: Option<Shell>,
    /// The live shell's number: output from any other shell is dropped.
    shell_n: u32,
    typed: VecDeque<Typed>,
    /// Output shown since the last command ended, while none runs.
    loose: usize,
    watchers: Vec<Channel<Piece>>,
    terminal: VecDeque<Event>,
    terminal_bytes: usize,
    did: Did,
    job: Option<JobState>,
    /// A snapshot, Undo, Redo or Commit runs with the shop lock let go: other changes wait.
    busy: bool,
}

#[derive(Serialize)]
pub(crate) struct ProjectRow {
    id: String,
    name: String,
    path: String,
    language: Option<String>,
    mode: Mode,
    last_job: Option<String>,
    last_used: u64,
    git: bool,
}

/// The start screen: the projects, and why no job can run here (then the page shows only that).
#[derive(Serialize)]
pub(crate) struct Projects {
    projects: Vec<ProjectRow>,
    sandbox_why: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ShopView {
    id: String,
    name: String,
    path: String,
    branch: Option<String>,
    mode: Mode,
    internet: bool,
    internet_why: Option<String>,
    sandbox_why: Option<String>,
    /// Shown once under the header where nothing keeps commands in: every command asks.
    sandbox_line: Option<String>,
    who: Option<String>,
    changed: Vec<Changed>,
    terminal: Vec<Event>,
    job: Option<JobView>,
    /// The person's shell runs: Undo and Redo stop it first.
    shell: bool,
}

#[derive(Serialize)]
pub(crate) struct JobView {
    id: String,
    task: String,
    model: String,
    running: bool,
    turn: Option<(usize, usize, u64, u64, u8)>,
    steps: Vec<StepRecord>,
    waiting: Option<Value>,
    summary: Option<Summary>,
    ended: Option<End>,
    /// Seconds before the model's running command is stopped (Extend moves it).
    command_left: Option<u64>,
    ended_at: Option<u64>,
}

#[derive(Serialize, Debug, PartialEq)]
pub(crate) struct Entry {
    name: String,
    dir: bool,
    ignored: bool,
    changed: Option<Changed>,
}

#[derive(Serialize)]
pub(crate) struct FileView {
    path: String,
    text: String,
    binary: bool,
    size: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

/// `~/…` for a path in the home.
fn tilde(path: &Path, home: &Path) -> String {
    let home = wilco_core::platform::fs::canonical(home).unwrap_or_else(|_| home.to_path_buf());
    match path.strip_prefix(&home) {
        // `~/` paths read the same on every OS
        Ok(rest) => format!("~/{}", wilco_core::platform::fs::slashed(rest)),
        Err(_) => path.display().to_string(),
    }
}

fn expand(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if path == "~" => home.to_path_buf(),
        None => PathBuf::from(path),
    }
}

fn size_words(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1 << 20) as f64),
        n => format!("{} KB", n.div_ceil(1024)),
    }
}

/// Keeps the last `max` bytes of `s` (on a character boundary); how many went.
fn keep_last(s: &mut String, max: usize) -> usize {
    if s.len() <= max {
        return 0;
    }
    let mut from = s.len() - max;
    while !s.is_char_boundary(from) {
        from += 1;
    }
    s.drain(..from);
    from
}

fn listing(data_root: &Path, home: &Path, sandbox_why: Option<String>) -> Projects {
    Projects {
        projects: rows(data_root, home),
        sandbox_why,
    }
}

pub(crate) fn rows(data_root: &Path, home: &Path) -> Vec<ProjectRow> {
    paths::projects(data_root)
        .into_iter()
        .filter_map(|m| {
            let p = paths::open(Path::new(&m.path), data_root, home).ok()?;
            Some(ProjectRow {
                git: git::is_repo(&p.root),
                path: tilde(&p.root, home),
                id: p.id,
                name: m.name,
                language: m.language,
                mode: m.mode,
                last_job: m.last_job,
                last_used: m.last_used,
            })
        })
        .collect()
}

/// The project at `path` opened and remembered as just used.
fn open_project(p: Project, home: &Path) -> Result<Open, String> {
    git::remember_git_dir(&p.root);
    let mut m = p.recall();
    m.last_used = now();
    m.language = paths::language(&p.root).map(String::from);
    p.remember(&m)
        .map_err(|e| format!("Could not keep the project in Wilco's data: {e}."))?;
    Ok(Open {
        home: home.to_path_buf(),
        mode: Arc::new(Mutex::new(m.mode)),
        internet: Arc::new(AtomicBool::new(false)),
        shell: None,
        shell_n: 0,
        typed: VecDeque::new(),
        loose: 0,
        watchers: vec![],
        terminal: VecDeque::new(),
        terminal_bytes: 0,
        did: Did {
            commands: vec![],
            edits: vec![],
        },
        job: last_job(&p, home),
        busy: false,
        project: p,
    })
}

/// The project's newest job, ended (after a restart or a switch, nothing runs):
/// Keep, Undo, Commit and Go on act on it as before.
fn last_job(p: &Project, home: &Path) -> Option<JobState> {
    let mut ids: Vec<String> = std::fs::read_dir(p.data.join("jobs"))
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    // ids start with the local time: the newest sorts last; a start that failed
    // leaves a folder with no record, which must not hide the job before it
    ids.sort();
    let rec = ids
        .iter()
        .rev()
        .find_map(|id| JobRecord::load(p, id).ok())?;
    let sheet = sheet_of(&sheets::root(), &tilde(&p.root, home), &rec.id);
    let (steps, ms) = sheet.map(|s| (s.steps, s.took_ms)).unwrap_or_default();
    let summary = ledger::summary(p, &rec, ms, steps.len()).ok();
    Some(JobState {
        record: Arc::new(Mutex::new(rec)),
        running: false,
        turn: None,
        steps,
        waiting: None,
        summary,
        shop: None,
        command: false,
        ended_at: None,
    })
}

#[cfg(test)]
fn open_at(path: &str, data_root: &Path, home: &Path) -> Result<Open, String> {
    open_project(paths::open(&expand(path, home), data_root, home)?, home)
}

fn running(o: &Open) -> bool {
    o.job.as_ref().is_some_and(|j| j.running)
}

/// Takes the open project out to be dropped, unless a job runs in it.
fn close_open(slot: &mut Option<Open>) -> Result<Option<Open>, String> {
    if slot.as_ref().is_some_and(running) {
        return Err(STOP_FIRST.into());
    }
    if slot.as_ref().is_some_and(|o| o.busy) {
        return Err(BUSY.into());
    }
    Ok(slot.take())
}

fn changed(o: &Open) -> Vec<Changed> {
    match &o.job {
        Some(j) => ledger::changed(&o.project, &j.record.lock().unwrap()).unwrap_or_default(),
        None => vec![],
    }
}

fn job_view(j: &JobState) -> JobView {
    let r = j.record.lock().unwrap();
    JobView {
        id: r.id.clone(),
        task: r.task.clone(),
        model: r.model.clone(),
        running: j.running,
        turn: j.turn,
        steps: j.steps.clone(),
        waiting: j.waiting.clone(),
        summary: j.summary.clone(),
        ended: r.ended.clone(),
        command_left: j
            .shop
            .as_ref()
            .filter(|_| j.command)
            .map(|s| s.deadline.left().as_secs()),
        ended_at: j.ended_at,
    }
}

/// Why the sandbox can't run here; looked for once per app start.
pub(crate) fn sandbox_why() -> Option<String> {
    static WHY: OnceLock<Option<String>> = OnceLock::new();
    WHY.get_or_init(sandbox::missing).clone()
}

/// The line under the shop's header where nothing keeps commands in.
fn sandbox_line(isolation: wilco_core::platform::Sandbox) -> Option<String> {
    (isolation == wilco_core::platform::Sandbox::None).then(|| fsx::NO_SANDBOX.to_string())
}

fn view(
    o: &Open,
    who: Option<String>,
    internet_why: Option<String>,
    sandbox_why: Option<String>,
) -> ShopView {
    let root = &o.project.root;
    ShopView {
        id: o.project.id.clone(),
        name: o.project.recall().name,
        path: tilde(root, &o.home),
        branch: git::is_repo(root).then(|| git::branch(root)).flatten(),
        mode: *o.mode.lock().unwrap(),
        internet: o.internet.load(Ordering::SeqCst),
        internet_why,
        sandbox_why,
        sandbox_line: sandbox_line(wilco_core::platform::can().sandbox),
        who,
        changed: changed(o),
        terminal: o.terminal.iter().cloned().collect(),
        job: o.job.as_ref().map(job_view),
        shell: shell_live(o),
    }
}

fn text_of(e: &Event) -> usize {
    match e {
        Event::Out { text, .. } => text.len(),
        Event::CmdStart { command, .. } | Event::Waiting { command } => command.len(),
        _ => 0,
    }
}

/// Keeps a terminal event for the catch-up, dropping the oldest past `CATCH_UP`.
fn keep(o: &mut Open, e: Event) {
    o.terminal_bytes += text_of(&e);
    match (o.terminal.back_mut(), e) {
        (Some(Event::Out { who, text }), Event::Out { who: w, text: t })
            if *who == w && text.len() < MERGE =>
        {
            text.push_str(&t)
        }
        (_, e) => o.terminal.push_back(e),
    }
    while o.terminal_bytes > CATCH_UP {
        let Some(old) = o.terminal.pop_front() else {
            break;
        };
        o.terminal_bytes -= text_of(&old);
    }
}

/// To every watcher (those that fail are dropped); terminal events are kept.
fn send(o: &mut Open, p: Piece) {
    if let Piece::Shop(
        e @ (Event::CmdStart { .. }
        | Event::Out { .. }
        | Event::CmdEnd { .. }
        | Event::Waiting { .. }),
    ) = &p
    {
        keep(o, e.clone());
    }
    o.watchers.retain(|w| w.send(p.clone()).is_ok());
}

fn out(text: String) -> Piece {
    Piece::Shop(Event::Out {
        who: "you".into(),
        text,
    })
}

/// What shell `n` said.
fn heard(o: &mut Open, n: u32, said: ShellOut) {
    if n != o.shell_n {
        return;
    }
    match said {
        ShellOut::Text(t) => {
            let Some(c) = o.typed.front_mut() else {
                return loose(o, t);
            };
            c.did.push_str(&t);
            if c.did.len() > 2 * DID_TAIL {
                keep_last(&mut c.did, DID_TAIL);
            }
            let mut room = HEAD - c.shown;
            if room >= t.len() {
                c.shown += t.len();
                return send(o, out(t));
            }
            while !t.is_char_boundary(room) {
                room -= 1;
            }
            c.shown = HEAD;
            c.tail.push_str(&t[room..]);
            c.cut += keep_last(&mut c.tail, TAIL);
            if room > 0 {
                send(o, out(t[..room].to_string()));
            }
        }
        ShellOut::Ended { exit } => {
            // an end with no command running is the shell's own
            if let Some(c) = o.typed.pop_front() {
                finish(o, c, Some(exit), None);
            }
        }
    }
}

/// Output while no command runs: the shell's own line, or programs left running.
fn loose(o: &mut Open, t: String) {
    let mut room = LOOSE.saturating_sub(o.loose);
    if room == 0 {
        return;
    }
    if t.len() <= room {
        o.loose += t.len();
        return send(o, out(t));
    }
    while !t.is_char_boundary(room) {
        room -= 1;
    }
    o.loose = LOOSE;
    send(o, out(t[..room].to_string()));
    send(o, out(HIDDEN.into()));
}

/// A command's end: its kept tail shown, its output noted for the model, its end sent.
fn finish(o: &mut Open, mut c: Typed, exit: Option<i32>, why: Option<String>) {
    if c.shown == HEAD && !c.tail.is_empty() {
        let left = match c.cut {
            0 => String::new(),
            n => format!("\n… {} KB left out …\n", n.div_ceil(1024)),
        };
        send(o, out(left + &c.tail));
    }
    keep_last(&mut c.did, DID_TAIL);
    o.did.commands.push((c.command, c.did));
    if o.did.commands.len() > DID_KEEP {
        o.did.commands.remove(0);
    }
    send(
        o,
        Piece::Shop(Event::CmdEnd {
            who: "you".into(),
            exit,
            ms: c.at.elapsed().as_millis() as u64,
            why,
        }),
    );
}

/// Drops the shell on its own thread, which waits for the shop lock if it must.
fn bury(shell: Option<Shell>) {
    if let Some(s) = shell {
        std::thread::spawn(move || drop(s));
    }
}

/// Ends the shell: the running command ends stopped; those queued behind it never ran.
fn stop_shell(o: &mut Open) {
    o.shell_n = 0;
    if let Some(c) = o.typed.pop_front() {
        finish(o, c, None, Some("Stopped".into()));
    }
    while let Some(c) = o.typed.pop_front() {
        let end = Event::CmdEnd {
            who: "you".into(),
            exit: None,
            ms: c.at.elapsed().as_millis() as u64,
            why: Some("Did not run".into()),
        };
        send(o, Piece::Shop(end));
    }
    bury(o.shell.take());
}

fn start_shell(app: &AppHandle, o: &mut Open) -> Result<(), String> {
    // the startup sweep of leftover scopes must not catch this shell
    kill_leftovers();
    let n = SHELL_UNITS + SHELLS.fetch_add(1, Ordering::SeqCst);
    let sb = Sandbox {
        root: o.project.root.clone(),
        real_home: o.home.clone(),
        data: o.project.data.clone(),
        net: o.internet.load(Ordering::SeqCst),
    };
    let a = app.clone();
    let shell = Shell::start(
        &sb,
        &sandbox::unit(&o.project.id, n),
        Box::new(move |said| {
            let s = a.state::<Shared>();
            let mut g = s.shop.lock().unwrap();
            if let Some(o) = g.as_mut() {
                heard(o, n, said);
            }
        }),
    )?;
    o.shell = Some(shell);
    o.shell_n = n;
    Ok(())
}

/// Starts the shell again, saying `line`.
fn restart_shell(app: &AppHandle, o: &mut Open, line: &str) -> Result<(), String> {
    stop_shell(o);
    send(o, out(line.into()));
    start_shell(app, o)
}

fn type_command(app: &AppHandle, o: &mut Open, command: String) -> Result<(), String> {
    if command.trim().is_empty() {
        return Err(BLANK.into());
    }
    if o.shell.as_ref().is_some_and(|s| !s.alive()) {
        stop_shell(o);
    }
    if o.shell.is_none() {
        start_shell(app, o)?;
    }
    o.shell.as_mut().expect("started").send(&command)?;
    o.loose = 0;
    let net = o.internet.load(Ordering::SeqCst);
    send(
        o,
        Piece::Shop(Event::CmdStart {
            who: "you".into(),
            command: command.clone(),
            cwd: String::new(),
            net,
            limit: None,
        }),
    );
    o.typed.push_back(Typed {
        command,
        at: Instant::now(),
        shown: 0,
        tail: String::new(),
        cut: 0,
        did: String::new(),
    });
    Ok(())
}

/// Flips the internet; true when a running shell must start again with it.
fn internet(
    o: &mut Open,
    on: bool,
    shell: bool,
    available: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if on {
        available()?;
    }
    Ok(o.internet.swap(on, Ordering::SeqCst) != on && shell)
}

/// The paths of `found` (path, is a folder) that git ignores.
fn ignored_of(root: &Path, found: &[(String, bool)]) -> HashSet<String> {
    if !git::is_repo(root) || found.is_empty() {
        return HashSet::new();
    }
    let ask: Vec<u8> = found
        .iter()
        .flat_map(|(p, d)| {
            let mut p = p.clone().into_bytes();
            if *d {
                p.push(b'/');
            }
            p.push(0);
            p
        })
        .collect();
    let args = ["check-ignore", "-z", "--stdin"];
    match git::git_raw(root, &args, &[], Some(&ask)) {
        Ok((0, said, _)) => String::from_utf8_lossy(&said)
            .split('\0')
            .map(|p| p.trim_end_matches('/').to_string())
            .collect(),
        _ => HashSet::new(),
    }
}

fn tree(o: &Open, path: &str) -> Result<Vec<Entry>, String> {
    let (_, rel) = o.project.inside(path, Want::Read)?;
    let root = &o.project.root;
    if !rel.is_empty() && !ignored_of(root, &[(rel.clone(), true)]).is_empty() {
        return Err(format!(
            "{rel} is ignored by git, so Wilco lists it but does not open it."
        ));
    }
    let mut found = vec![];
    // listed through the folder held open, so a link swapped in later leads nowhere
    for (name, dir) in fsx::list_dir(root, &rel)? {
        let name = name.to_string_lossy().into_owned();
        let private = [".git", ".wilco"]
            .iter()
            .any(|p| name.eq_ignore_ascii_case(p));
        if rel.is_empty() && private {
            continue;
        }
        found.push((name, dir));
        // shortcut: a folder past 5000 entries lists only some, enough to see it is huge
        if found.len() >= TREE_MAX {
            break;
        }
    }
    let at = |name: &str| match rel.is_empty() {
        true => name.to_string(),
        false => format!("{rel}/{name}"),
    };
    let paths: Vec<(String, bool)> = found.iter().map(|(n, d)| (at(n), *d)).collect();
    let ignored = ignored_of(root, &paths);
    let changed = changed(o);
    let mut entries: Vec<Entry> = found
        .into_iter()
        .map(|(name, dir)| {
            let p = at(&name);
            Entry {
                ignored: ignored.contains(&p),
                changed: (!dir)
                    .then(|| changed.iter().find(|c| c.path == p).cloned())
                    .flatten(),
                name,
                dir,
            }
        })
        .collect();
    entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
    Ok(entries)
}

fn read(o: &Open, path: &str) -> Result<FileView, String> {
    let (_, rel) = o.project.inside(path, Want::Read)?;
    let file = fsx::open_read(&o.project.root, &rel)?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let big = |n: u64| format!("Too big to show here ({}).", size_words(n));
    if size > SHOW_MAX {
        return Err(big(size));
    }
    let mut bytes = vec![];
    file.take(SHOW_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read {rel}: {e}."))?;
    if bytes.len() as u64 > SHOW_MAX {
        return Err(big(bytes.len() as u64));
    }
    let text = (!bytes.contains(&0))
        .then(|| String::from_utf8(bytes).ok())
        .flatten();
    Ok(FileView {
        path: rel,
        binary: text.is_none(),
        text: text.unwrap_or_default(),
        size,
    })
}

fn diff(o: &Open, path: &str) -> Result<String, String> {
    let (_, rel) = o.project.inside(path, Want::Read)?;
    let from = match &o.job {
        Some(j) => j.record.lock().unwrap().before.tree.clone(),
        None => "HEAD".into(),
    };
    git::file_diff(&o.project.root, &from, &rel)
}

/// The SHA-256 of a file's bytes, in hex: what the page's editor started from.
fn fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The person's save from a pinned file; `base` is the fingerprint of the text the
/// editor started from (of nothing for a new file), so it never lands on the crew's change.
fn save(o: &mut Open, path: &str, text: &str, base: &str) -> Result<(), String> {
    if o.busy {
        return Err(BUSY.into());
    }
    let (_, rel) = o.project.inside(path, Want::Write)?;
    if text.len() as u64 > EDIT_MAX {
        return Err(format!(
            "{rel} is over 8 MB, so Wilco does not save it here."
        ));
    }
    let root = o.project.root.clone();
    let before = fsx::read_here(&root, &rel, EDIT_MAX).ok();
    if fingerprint(before.as_deref().unwrap_or_default()) != base {
        return Err(STALE.into());
    }
    fsx::write(&root, &rel, text.as_bytes())?;
    let after = text.as_bytes();
    if let Some(j) = &o.job {
        let mut rec = j.record.lock().unwrap();
        ledger::person_edit(&o.project, &mut rec, &rel, before.as_deref(), after);
        let _ = rec.save(&o.project);
    }
    let lines = ledger::differing(before.as_deref().unwrap_or_default(), after);
    o.did.edits.retain(|(p, _)| *p != rel);
    o.did.edits.push((rel, lines));
    if o.did.edits.len() > DID_KEEP {
        o.did.edits.remove(0);
    }
    let changed = changed(o);
    send(o, Piece::Shop(Event::Files { changed }));
    Ok(())
}

/// Whether another Wilco runs (another session's, or a check's): its workshop scopes are not ours to kill.
fn others_running(me: u32, procs: impl Iterator<Item = (u32, PathBuf)>) -> bool {
    procs.into_iter().any(|(pid, exe)| {
        let name = exe.file_name().unwrap_or_default().to_string_lossy();
        pid != me && matches!(name.trim_end_matches(" (deleted)"), "wilco" | "horse")
    })
}

/// At app start: a Wilco killed outright leaves its commands' scopes behind.
/// Runs once; a shell starting meanwhile waits for it to finish.
pub(crate) fn kill_leftovers() {
    static SWEPT: OnceLock<()> = OnceLock::new();
    SWEPT.get_or_init(|| {
        // tests run beside other checks' sandboxes, which are not theirs to kill
        if cfg!(test) {
            return;
        }
        let procs = std::fs::read_dir("/proc").into_iter().flatten().flatten();
        let procs = procs.filter_map(|e| {
            let pid = e.file_name().to_str()?.parse().ok()?;
            Some((pid, std::fs::read_link(e.path().join("exe")).ok()?))
        });
        if !others_running(std::process::id(), procs) {
            sandbox::kill_leftover_scopes();
        }
    });
}

/// At quit: the shell goes, and everything it started.
pub(crate) fn close(app: &AppHandle) {
    let old = app.state::<Shared>().shop.lock().unwrap().take();
    drop(old);
}

async fn blocking<T: Send + 'static>(
    app: AppHandle,
    f: impl FnOnce(&AppHandle, &Shared) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || f(&app, &app.state::<Shared>()))
        .await
        .map_err(|e| e.to_string())?
}

fn with_open<T>(s: &Shared, f: impl FnOnce(&mut Open) -> Result<T, String>) -> Result<T, String> {
    f(s.shop.lock().unwrap().as_mut().ok_or(NO_PROJECT)?)
}

const OTHER_OPEN: &str =
    "The workshop has another project open now, so nothing was done. Open this one again.";

/// [`with_open`] only when the open project is `project`, the one the page shows,
/// and nothing is putting it back or saving it meanwhile.
fn with_shown<T>(
    s: &Shared,
    project: &str,
    f: impl FnOnce(&mut Open) -> Result<T, String>,
) -> Result<T, String> {
    with_open(s, |o| shown(o, project).and_then(|_| f(o)))
}

fn shown(o: &Open, project: &str) -> Result<(), String> {
    match () {
        _ if o.project.id != project => Err(OTHER_OPEN.into()),
        _ if o.busy => Err(BUSY.into()),
        _ => Ok(()),
    }
}

const BUSY: &str = "Wilco is still putting the project back or saving it. Try again in a moment.";

/// Marks the open project busy until dropped: its git and copy work runs with the
/// shop lock let go, so the person's shell and the pages never wait on it.
struct Busy<'a>(&'a Shared);

impl<'a> Busy<'a> {
    /// Refused while another busy call runs.
    fn mark(s: &'a Shared, o: &mut Open) -> Result<Busy<'a>, String> {
        if o.busy {
            return Err(BUSY.into());
        }
        o.busy = true;
        Ok(Busy(s))
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        if let Some(o) = self.0.shop.lock().unwrap().as_mut() {
            o.busy = false;
        }
    }
}

fn live_view(s: &Shared, o: &Open) -> ShopView {
    view(
        o,
        s.shelf.resolve("work").ok(),
        net_available().err(),
        sandbox_why(),
    )
}

#[tauri::command]
pub async fn workshop_projects(app: AppHandle) -> Result<Projects, String> {
    blocking(app, |_, _| {
        Ok(listing(
            &wilco_core::folders::data_dir(),
            &home(),
            sandbox_why(),
        ))
    })
    .await
}

/// The folder chooser; None when closed.
#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub async fn workshop_pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = mpsc::channel();
    app.dialog()
        .file()
        .set_title("Open a folder")
        .pick_folder(move |f| {
            let _ = tx.send(f);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .map_err(|e| e.to_string())?;
    picked
        .map(|p| p.into_path().map(|p| p.to_string_lossy().into_owned()))
        .transpose()
        .map_err(|e| e.to_string())
}

/// The folder chooser; None when closed.
#[cfg(target_os = "linux")]
#[tauri::command]
pub async fn workshop_pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        use gtk::prelude::*;
        let d = gtk::FileChooserNative::new(
            Some("Open a folder"),
            None::<&gtk::Window>,
            gtk::FileChooserAction::SelectFolder,
            Some("Open"),
            Some("Cancel"),
        );
        let picked = match d.run() == gtk::ResponseType::Accept {
            true => d.filename(),
            false => None,
        };
        let _ = tx.send(picked);
    })
    .map_err(|e| e.to_string())?;
    let picked = rx.recv().map_err(|e| e.to_string())?;
    Ok(picked.map(|p| p.to_string_lossy().into_owned()))
}

fn open_in(s: &Shared, p: Project, home: &Path) -> Result<ShopView, String> {
    let (v, old) = {
        let mut g = s.shop.lock().unwrap();
        match g.as_ref() {
            Some(o) if o.project.id == p.id => return Ok(live_view(s, o)),
            Some(o) if running(o) => return Err(STOP_FIRST.into()),
            Some(o) if o.busy => return Err(BUSY.into()),
            _ => {}
        }
        let o = open_project(p, home)?;
        let v = live_view(s, &o);
        (v, g.replace(o))
    };
    drop(old);
    Ok(v)
}

#[tauri::command]
pub async fn workshop_open(path: String, app: AppHandle) -> Result<ShopView, String> {
    blocking(app, move |_, s| {
        let home = home();
        let p = paths::open(
            &expand(&path, &home),
            &wilco_core::folders::data_dir(),
            &home,
        )?;
        open_in(s, p, &home)
    })
    .await
}

#[tauri::command]
pub async fn workshop_new(name: String, app: AppHandle) -> Result<ShopView, String> {
    blocking(app, move |_, s| {
        let home = home();
        let dir = paths::new_project(&name, &home)?;
        let p = paths::open(&dir, &wilco_core::folders::data_dir(), &home)?;
        open_in(s, p, &home)
    })
    .await
}

#[tauri::command]
pub async fn workshop_close(app: AppHandle) -> Result<(), String> {
    blocking(app, |_, s| {
        let old = close_open(&mut s.shop.lock().unwrap())?;
        drop(old);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn workshop_view(app: AppHandle) -> Result<Option<ShopView>, String> {
    blocking(app, |_, s| {
        Ok(s.shop.lock().unwrap().as_ref().map(|o| live_view(s, o)))
    })
    .await
}

#[tauri::command]
pub async fn workshop_watch(on: Channel<Piece>, app: AppHandle) -> Result<(), String> {
    blocking(app, move |_, s| {
        with_open(s, |o| {
            watch(o, on);
            Ok(())
        })
    })
    .await
}

/// A page registers its one channel again each time it shows the project: kept once.
fn watch(o: &mut Open, on: Channel<Piece>) {
    o.watchers.retain(|w| w.id() != on.id());
    o.watchers.push(on);
}

#[tauri::command]
pub async fn workshop_tree(path: String, app: AppHandle) -> Result<Vec<Entry>, String> {
    blocking(app, move |_, s| with_open(s, |o| tree(o, &path))).await
}

#[tauri::command]
pub async fn workshop_read(path: String, app: AppHandle) -> Result<FileView, String> {
    blocking(app, move |_, s| with_open(s, |o| read(o, &path))).await
}

#[tauri::command]
pub async fn workshop_diff(path: String, app: AppHandle) -> Result<String, String> {
    blocking(app, move |_, s| with_open(s, |o| diff(o, &path))).await
}

#[tauri::command]
pub async fn workshop_save(
    path: String,
    text: String,
    base: String,
    app: AppHandle,
) -> Result<(), String> {
    blocking(app, move |_, s| {
        with_open(s, |o| save(o, &path, &text, &base))
    })
    .await
}

#[tauri::command]
pub async fn workshop_mode(mode: Mode, app: AppHandle) -> Result<(), String> {
    blocking(app, move |_, s| with_open(s, |o| set_mode(o, mode))).await
}

/// The mode for the next call; what the last ask decided under the old one is forgotten.
fn set_mode(o: &mut Open, mode: Mode) -> Result<(), String> {
    *o.mode.lock().unwrap() = mode;
    if let Some(shop) = o.job.as_ref().and_then(|j| j.shop.as_ref()) {
        *shop.held.lock().unwrap() = None;
    }
    let mut m = o.project.recall();
    m.mode = mode;
    o.project
        .remember(&m)
        .map_err(|e| format!("Could not keep the mode in Wilco's data: {e}."))
}

#[tauri::command]
pub async fn workshop_internet(project: String, on: bool, app: AppHandle) -> Result<(), String> {
    blocking(app, move |app, s| {
        with_shown(s, &project, |o| {
            if !internet(o, on, o.shell.is_some(), net_available)? {
                return Ok(());
            }
            let word = if on { "on" } else { "off" };
            restart_shell(
                app,
                o,
                &format!("Shell restarted with the internet {word}.\n"),
            )
        })
    })
    .await
}

#[tauri::command]
pub async fn workshop_shell(
    project: String,
    command: String,
    app: AppHandle,
) -> Result<(), String> {
    blocking(app, move |app, s| {
        with_shown(s, &project, |o| type_command(app, o, command))
    })
    .await
}

/// Ctrl C: without a terminal emulator, starting the shell again is the way to interrupt.
#[tauri::command]
pub async fn workshop_shell_break(project: String, app: AppHandle) -> Result<(), String> {
    blocking(app, move |app, s| {
        with_shown(s, &project, |o| match o.shell.is_some() {
            true => restart_shell(app, o, "Shell restarted.\n"),
            false => Ok(()),
        })
    })
    .await
}

// ---- jobs ----

const SHOP_RUNNING: &str = "A job is running. Wait for it or stop it.";
const NEEDS_TOOLS: &str = "The workshop needs a model that uses tools. Add one, such as Qwen3.6.";
const HALF_UNDONE: &str = "An Undo did not finish. Undo that job again before starting another.";
const HALF_REDONE: &str =
    "A Redo did not finish. Redo that job again from Sessions before starting another.";
const NO_COMMAND: &str = "No command is running.";
const SHELL_SINCE: &str =
    "Your shell started after you opened this. Undo stops it first, and whatever runs in it ends.";
const SHELL_REDO: &str =
    "Your shell started after you opened this. Redo stops it first, and whatever runs in it ends.";
const ALREADY_UNDONE: &str = "This job is already undone. Redo puts it back.";
const NO_JOB: &str = "Start a job first.";
const UNDONE_FIRST: &str = "This job is undone. Redo puts it back first.";
const SAID_NO: &str = "Not done: you said no";
const DRAFT_SYSTEM: &str = "Write a git commit message for these changes: a subject line under 72 characters, a blank line, then two or three plain sentences. No code fences.";
/// A step's diff kept in its sheet, and the diff a drafted message sees.
const STEP_DIFF: usize = 200 << 10;
const DRAFT_DIFF: usize = 8000;
const SWITCHED: &str = "The workshop has another project open now. Start the job again.";
/// Rows a list sends at most; past it, how many more.
const LIST_MAX: usize = 2000;
const EXTEND: std::time::Duration = std::time::Duration::from_secs(600);

/// The first `LIST_MAX`, and how many more there were.
fn capped<T>(mut v: Vec<T>) -> (Vec<T>, usize) {
    let more = v.len().saturating_sub(LIST_MAX);
    v.truncate(LIST_MAX);
    (v, more)
}

/// The first `LIST_MAX` lines, then "and N more".
fn capped_lines(v: Vec<String>) -> Vec<String> {
    let (mut v, more) = capped(v);
    if more > 0 {
        v.push(format!("and {more} more"));
    }
    v
}

/// Stop flags of the commit messages being drafted: Stop ends them too.
static DRAFTS: Mutex<Vec<Arc<AtomicBool>>> = Mutex::new(Vec::new());

fn drafting() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    DRAFTS.lock().unwrap().push(flag.clone());
    flag
}

fn done_drafting(flag: &Arc<AtomicBool>) {
    DRAFTS.lock().unwrap().retain(|f| !Arc::ptr_eq(f, flag));
}

pub(crate) fn stop_drafts() {
    for f in DRAFTS.lock().unwrap().iter() {
        f.store(true, Ordering::SeqCst);
    }
}

/// Where the app's state lives: the app's, or a test's own.
#[derive(Clone)]
pub(crate) enum Reach {
    App(AppHandle),
    #[cfg(test)]
    Test(&'static Shared),
}

impl Reach {
    fn s(&self) -> &Shared {
        match self {
            Reach::App(a) => a.state::<Shared>().inner(),
            #[cfg(test)]
            Reach::Test(s) => s,
        }
    }
}

/// The engine a job talks to.
pub(crate) struct Engine {
    pub(crate) port: u16,
    pub(crate) key: String,
    pub(crate) model: String,
    pub(crate) ctx: u32,
    /// How the model uses tools best, as its tool check found.
    pub(crate) fit: wilco_core::fit::Fit,
}

/// A new job, or Go on with the person's words.
pub(crate) enum Ask {
    Task(String),
    GoOn(String),
}

/// The engine and the job slot, claimed as `start_work` claims them.
pub(crate) struct Claim {
    started: Instant,
    stop: Arc<AtomicBool>,
    answers: mpsc::Receiver<(String, bool)>,
    notes: mpsc::Receiver<String>,
}

pub(crate) fn claim(s: &Shared) -> Result<Claim, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, answers) = mpsc::channel();
    let (notes_tx, notes) = mpsc::channel();
    let started = Instant::now();
    {
        let mut w = s.working.lock().unwrap();
        if w.is_some() {
            return Err(SHOP_RUNNING.into());
        }
        let mut a = s.answering.lock().unwrap();
        if a.is_some() {
            return Err("Wait for the answer to end.".into());
        }
        *a = Some((started, String::new()));
        *w = Some(Working {
            stop: stop.clone(),
            answers: tx,
            pending: None,
            on_desk: false,
            notes: Some(notes_tx),
        });
    }
    s.busy.fetch_add(1, Ordering::SeqCst);
    wilco_core::status::board().poke();
    Ok(Claim {
        started,
        stop,
        answers,
        notes,
    })
}

fn release(s: &Shared, started: Instant) {
    *s.working.lock().unwrap() = None;
    crate::working::let_go(s, started);
    s.busy.fetch_sub(1, Ordering::SeqCst);
    wilco_core::status::board().poke();
}

pub(crate) fn needs_tools(
    picked: Result<(String, Option<wilco_core::fit::Fit>), String>,
) -> Result<(String, wilco_core::fit::Fit), String> {
    match picked? {
        (m, Some(fit)) => Ok((m, fit)),
        _ => Err(NEEDS_TOOLS.into()),
    }
}

/// An Undo or a Redo that stopped half way leaves the project half restored:
/// what to finish first, if so.
fn half_undone(p: &Project) -> Option<&'static str> {
    // an Undo that wrote `undone` finished, even if it never removed `undoing`
    let marked = |mark: &str| {
        std::fs::read_dir(p.data.join("jobs"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                e.path().join(mark).exists()
                    && !(mark == "undoing" && e.path().join("undone").exists())
            })
    };
    match (marked("undoing"), marked("redoing")) {
        (true, _) => Some(HALF_UNDONE),
        (_, true) => Some(HALF_REDONE),
        _ => None,
    }
}

/// The person's words, with what they did since the model's last turn.
fn asked(text: &str, did: &mut Did) -> Value {
    let note = shell::did_note(did);
    did.commands.clear();
    did.edits.clear();
    let content = match note {
        Some(n) => format!("{text}\n\n{n}"),
        None => text.to_string(),
    };
    serde_json::json!({"role": "user", "content": content})
}

fn messages_path(p: &Project, job: &str) -> PathBuf {
    snapshot::job_dir(p, job).join("messages.json")
}

/// The sheet of `job` in `project`.
/// shortcut: a scan of every sheet, move to an index kept in the job record if Sessions grows past thousands.
fn sheet_of(root: &Path, project: &str, job: &str) -> Option<Sheet> {
    sheets::list(root).into_iter().find(|s| {
        s.workshop
            .as_ref()
            .is_some_and(|w| w.job == job && w.project == project)
    })
}

/// Sets the job up in the open project and runs it on a thread; the claim is let go
/// when it ends, or now when it can't start.
pub(crate) fn begin(
    reach: Reach,
    claim: Claim,
    engine: Engine,
    project: &str,
    ask: Ask,
    on: Option<Channel<Piece>>,
) -> Result<(), String> {
    let s = reach.s();
    let started = claim.started;
    match set_up(s, &engine, project, &ask) {
        Ok(ready) => {
            std::thread::spawn(move || run_job(reach, claim, engine, ask, on, ready));
            Ok(())
        }
        Err(e) => {
            release(s, started);
            Err(e)
        }
    }
}

/// What a job runs with, made under the shop lock.
struct Ready {
    project: Project,
    shop: Arc<fsx::Shop>,
    record: Arc<Mutex<JobRecord>>,
    messages: Vec<Value>,
    rx: mpsc::Receiver<Option<Piece>>,
    tx: mpsc::Sender<Option<Piece>>,
    /// The project as shown in Sessions, and the steps its sheet has already.
    shown: String,
    base: usize,
}

fn set_up(s: &Shared, engine: &Engine, project: &str, ask: &Ask) -> Result<Ready, String> {
    // the startup sweep of leftover scopes must not catch this job's commands
    kill_leftovers();
    let check = |o: &Open| -> Result<(), String> {
        match () {
            _ if o.project.id != project => Err(SWITCHED.into()),
            _ if running(o) => Err(SHOP_RUNNING.into()),
            _ if o.busy => Err(BUSY.into()),
            _ => half_undone(&o.project).map_or(Ok(()), |e| Err(e.into())),
        }
    };
    // the snapshot runs with the shop lock let go, the project marked busy so no
    // Undo, save or other job starts half way; the person's shell output goes on
    let mut taken = match ask {
        Ask::Task(_) => {
            let (p, busy) = with_open(s, |o| {
                check(o)?;
                Ok((o.project.clone(), Busy::mark(s, o)?))
            })?;
            git::init(&p)?;
            let id = ledger::new_job_id();
            let before = snapshot::take(&p, &id, "before", true)?;
            snapshot::prune(&p, &[&id], snapshot::KEEP_JOBS);
            drop(busy);
            Some((id, before))
        }
        Ask::GoOn(_) => None,
    };
    let mut g = s.shop.lock().unwrap();
    let o = g.as_mut().ok_or(NO_PROJECT)?;
    check(o)?;
    let p = o.project.clone();
    let shown = tilde(&p.root, &o.home);
    let (record, messages, base) = match ask {
        Ask::Task(task) => {
            let (id, before) = taken.take().ok_or(NO_JOB)?;
            let rec = JobRecord {
                id,
                task: task.clone(),
                mode: *o.mode.lock().unwrap(),
                model: engine.model.clone(),
                started: now(),
                before,
                tool_wrote: Default::default(),
                mine: vec![],
                commands: vec![],
                asked: 0,
                ended: None,
                undone_from: None,
            };
            rec.save(&p)
                .map_err(|e| format!("Could not keep the job in Wilco's data: {e}."))?;
            let messages = vec![asked(task, &mut o.did)];
            (Arc::new(Mutex::new(rec)), messages, 0)
        }
        Ask::GoOn(text) => {
            let j = o.job.as_ref().ok_or(NO_JOB)?;
            let id = j.record.lock().unwrap().id.clone();
            if ledger::offers_redo(&p, &j.record.lock().unwrap()) {
                return Err(UNDONE_FIRST.into());
            }
            // ignored files the person changed since the last end keep that end's stamp
            snapshot::go_on_starts(&p, &mut j.record.lock().unwrap().before)?;
            let mut messages: Vec<Value> = std::fs::read(messages_path(&p, &id))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            messages.push(asked(text, &mut o.did));
            j.record.lock().unwrap().ended = None;
            let base = sheet_of(&sheets::root(), &shown, &id).map_or(0, |s| s.steps.len());
            (j.record.clone(), messages, base)
        }
    };
    let id = record.lock().unwrap().id.clone();
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(snapshot::job_dir(&p, &id).join("commands.log"))
        .map_err(|e| format!("Could not keep the command log: {e}."))?;
    let (tx, rx) = mpsc::channel::<Option<Piece>>();
    let etx = tx.clone();
    let shop = Arc::new(fsx::Shop {
        project: p.clone(),
        sandbox: Mutex::new(Sandbox {
            root: p.root.clone(),
            real_home: o.home.clone(),
            data: p.data.clone(),
            net: false,
        }),
        mode: o.mode.clone(),
        internet: o.internet.clone(),
        record: record.clone(),
        // never a lock here: a tool emits while it holds the record
        emit: Arc::new(move |e| {
            let _ = etx.send(Some(Piece::Shop(e)));
        }),
        deadline: Arc::new(Deadline::in_(sandbox::COMMAND_LIMIT)),
        log: Mutex::new(log),
        next_unit: AtomicU32::new(0),
        held: Mutex::new(None),
        reads: Default::default(),
        isolation: wilco_core::platform::can().sandbox,
    });
    o.job = Some(JobState {
        record: record.clone(),
        running: true,
        turn: None,
        steps: vec![],
        waiting: None,
        summary: None,
        shop: Some(shop.clone()),
        command: false,
        ended_at: None,
    });
    let at = record.lock().unwrap().before.at;
    let _ = tx.send(Some(Piece::Shop(Event::Saved { at })));
    Ok(Ready {
        project: p,
        shop,
        record,
        messages,
        rx,
        tx,
        shown,
        base,
    })
}

/// To the page that started the job, then to the open project's watchers.
fn deliver(s: &Shared, on: &Option<Channel<Piece>>, p: Piece, steps: Option<Vec<StepRecord>>) {
    if let Some(c) = on {
        let _ = c.send(p.clone());
    }
    let mut g = s.shop.lock().unwrap();
    let Some(o) = g.as_mut() else { return };
    if let Some(j) = o.job.as_mut() {
        match &p {
            Piece::Turn {
                n,
                of,
                secs,
                of_secs,
                used,
            } => j.turn = Some((*n, *of, *secs, *of_secs, *used)),
            Piece::Approve { .. } => j.waiting = serde_json::to_value(&p).ok(),
            Piece::StepDone { id, .. } | Piece::StepFailed { id, .. } | Piece::Answered { id }
                if j.waiting.as_ref().is_some_and(|w| w["id"] == id.as_str()) =>
            {
                j.waiting = None
            }
            Piece::Shop(Event::CmdStart { who, .. }) if who == "model" => j.command = true,
            Piece::Shop(Event::CmdEnd { who, .. }) if who == "model" => j.command = false,
            Piece::Shop(Event::Ended { summary }) => {
                j.summary = Some(summary.clone());
                j.ended_at = Some(now());
            }
            _ => {}
        }
        if let Some(st) = steps {
            j.steps = st;
        }
    }
    send(o, p);
}

/// The job's trail for its sheet: steps as they end, approvals as steps of their own,
/// and the diff of each edit at that moment.
#[derive(Default)]
struct ShopTrail {
    trail: crate::working::Trail,
    /// (step, command, what, internet for that command, when)
    asking: Option<(String, String, String, bool, Instant)>,
    edited: Option<String>,
    files: Vec<(String, Vec<u8>)>,
    base: usize,
}

/// What an approval asks to do, from the tool that asks.
fn ask_verb(tool: Option<&str>) -> &'static str {
    match tool {
        Some("write_file") => "write",
        Some("edit_file") => "edit",
        Some("delete_path") => "delete",
        _ => "run",
    }
}

impl ShopTrail {
    /// True when the steps changed.
    fn see(&mut self, p: &Piece, root: &Path, tree: &str) -> bool {
        if let Piece::Approve {
            id,
            what,
            typed,
            note,
            tool,
            ..
        } = p
        {
            let net = note
                .as_deref()
                .is_some_and(|n| n.ends_with(risk::ONE_COMMAND));
            let verb = ask_verb(tool.as_deref());
            let typed = typed.as_deref().unwrap_or_default();
            // an edit's card holds its change under the path: the step names the path
            let typed = match tool.as_deref() {
                Some("edit_file") => typed.lines().next().unwrap_or_default(),
                _ => typed,
            };
            let typed = format!("{verb} {typed}");
            self.asking = Some((id.clone(), typed, what.clone(), net, Instant::now()));
            return false;
        }
        let mut changed = false;
        if let Some((id, typed, what, net, at)) = self.asking.take() {
            let note = match p {
                Piece::StepFailed { id: i, text, .. } if *i == id && text == SAID_NO => {
                    "You said no".to_string()
                }
                Piece::StepFailed { id: i, text, .. } if *i == id && text == "Stopped" => {
                    "Stopped".to_string()
                }
                _ if net => format!("{what}. You said yes, internet for that command only"),
                _ => format!("{what}. You said yes"),
            };
            self.trail.steps.push(StepRecord {
                tool: "ask".into(),
                text: format!("Asked to {typed}"),
                ms: at.elapsed().as_millis() as u64,
                failed: false,
                note: Some(note),
                file: None,
            });
            changed = true;
        }
        match p {
            Piece::Shop(Event::Wrote { path, .. } | Event::Edited { path, .. }) => {
                self.edited = Some(path.clone())
            }
            Piece::StepDone { .. } | Piece::StepFailed { .. } => {
                let n = self.trail.steps.len();
                self.trail.see(p);
                if self.trail.steps.len() > n {
                    changed = true;
                    let edited = self.edited.take();
                    let ok = matches!(p, Piece::StepDone { .. });
                    if let (Some(path), true) = (edited, ok) {
                        self.keep_diff(root, tree, &path);
                    }
                }
            }
            _ => self.trail.see(p),
        }
        changed
    }

    fn keep_diff(&mut self, root: &Path, tree: &str, path: &str) {
        let Ok(mut d) = git::file_diff(root, tree, path) else {
            return;
        };
        if d.len() > STEP_DIFF {
            let mut end = STEP_DIFF;
            while !d.is_char_boundary(end) {
                end -= 1;
            }
            d.truncate(end);
            d.push_str("\n… the rest is left out.\n");
        }
        let n = self.trail.steps.len() - 1;
        let name = format!("step-{}.diff", self.base + n);
        self.trail.steps[n].file = Some(name.clone());
        self.files.push((name, d.into_bytes()));
    }
}

fn run_job(
    reach: Reach,
    claim: Claim,
    engine: Engine,
    ask: Ask,
    on: Option<Channel<Piece>>,
    ready: Ready,
) {
    let s = reach.s();
    let Ready {
        project,
        shop,
        record,
        messages,
        rx,
        tx,
        shown,
        base,
    } = ready;
    let Claim {
        started,
        stop,
        answers,
        notes,
    } = claim;
    let tree = record.lock().unwrap().before.tree.clone();
    let pump = {
        let (reach, root, tree) = (reach.clone(), project.root.clone(), tree.clone());
        let on = on.clone();
        std::thread::spawn(move || {
            let s = reach.s();
            let mut t = ShopTrail {
                base,
                ..Default::default()
            };
            while let Ok(Some(p)) = rx.recv() {
                if matches!(p, Piece::Approve { .. }) {
                    if let Some(j) = s.shop.lock().unwrap().as_ref().and_then(|o| o.job.as_ref()) {
                        j.record.lock().unwrap().asked += 1;
                    }
                }
                let steps = t.see(&p, &root, &tree).then(|| t.trail.steps.clone());
                deliver(s, &on, p, steps);
            }
            t
        })
    };
    let job = work::Job {
        model: engine.model.clone(),
        system: fsx::SHOP_SYSTEM.into(),
        messages,
        tools: fsx::tools(shop.clone()),
        ctx: engine.ctx,
        max_turns: work::SHOP_TURNS,
        max_actions: work::SHOP_TURNS,
        max_time: work::SHOP_TIME,
        fit: engine.fit,
        live: true,
        notes: Some(notes),
        pause_clock: false,
    };
    let mut ended = None;
    let msgs = work::run(engine.port, &engine.key, job, stop.clone(), answers, |p| {
        match &p {
            Piece::Failed(t) => ended = Some(t.clone()),
            Piece::StepFailed { text, .. } => ended = Some(text.clone()),
            _ => {}
        }
        if let Some(w) = s.working.lock().unwrap().as_mut() {
            match &p {
                Piece::Approve { id, .. } => w.pending = Some(id.clone()),
                Piece::StepDone { id, .. }
                | Piece::StepFailed { id, .. }
                | Piece::Answered { id }
                    if w.pending.as_ref() == Some(id) =>
                {
                    w.pending = None
                }
                _ => {}
            }
        }
        let _ = tx.send(Some(p));
    });
    if stop.load(Ordering::SeqCst) {
        ended = Some("Stopped.".into());
    }
    let id = record.lock().unwrap().id.clone();
    if let Ok(b) = serde_json::to_vec(&msgs) {
        let _ = std::fs::write(messages_path(&project, &id), b);
    }
    let _ = tx.send(None);
    let trail = pump.join().unwrap_or_default();
    {
        // the ignored files as the job left them: Undo leaves any changed after this
        let mut r = record.lock().unwrap();
        let _ = snapshot::mark_end(&project, &mut r.before);
    }
    let rec = record.lock().unwrap().clone();
    let ms = started.elapsed().as_millis() as u64;
    let summary = ledger::summary(&project, &rec, ms, trail.trail.steps.len()).ok();
    let _ = record.lock().unwrap().save(&project);
    let answer = crate::working::answer_of(&msgs);
    let answer = match answer.is_empty() {
        true => ended.unwrap_or_default(),
        false => answer,
    };
    let said = match &ask {
        Ask::Task(t) | Ask::GoOn(t) => t.clone(),
    };
    let shop_record = |files: Vec<Changed>| {
        let (files, more) = capped(files);
        ShopRecord {
            project: shown.clone(),
            name: project.recall().name,
            mode: rec.mode,
            job: rec.id.clone(),
            ended: rec.ended.clone(),
            files,
            commands: rec.commands.iter().filter(|c| c.who == "model").count() as u32,
            tests: summary.as_ref().and_then(|s| s.tests.clone()),
            asked: rec.asked,
            left_out: vec![],
            more_files: (more + summary.as_ref().map_or(0, |s| s.more_files)) as u32,
            project_id: project.id.clone(),
        }
    };
    let files = summary
        .as_ref()
        .map(|s| s.files.clone())
        .unwrap_or_default();
    // copied by path: a log can be gigabytes
    let log = snapshot::job_dir(&project, &id).join("commands.log");
    let root = sheets::root();
    let turns = [
        ("user".to_string(), said),
        ("assistant".to_string(), answer),
    ];
    match (&ask, sheet_of(&root, &shown, &id)) {
        (Ask::GoOn(_), Some(old)) => {
            let _ = sheets::remove_file(&root, &old.id, "commands.log");
            let mut names = vec![];
            for (name, bytes) in &trail.files {
                if sheets::add_file(&root, &old.id, name, bytes).is_ok() {
                    names.push(name.clone());
                }
            }
            if sheets::add_file_from(&root, &old.id, "commands.log", &log).is_ok() {
                names.push("commands.log".into());
            }
            crate::sheets::update_shop(&root, &old.id, |sh| {
                sh.steps.extend(trail.trail.steps);
                sh.turns.extend(turns);
                sh.took_ms += ms;
                for n in names {
                    if !sh.files.contains(&n) {
                        sh.files.push(n);
                    }
                }
                sh.workshop = Some(shop_record(files));
            });
        }
        _ => {
            let mut sheet = Sheet {
                model: Some(engine.model.clone()),
                took_ms: ms,
                steps: trail.trail.steps,
                turns: turns.to_vec(),
                workshop: Some(shop_record(files)),
                ..Sheet::new(Kind::Workshop, &rec.task)
            };
            sheet.prompt = rec.task.clone();
            let kept: Vec<(&str, &[u8])> = trail
                .files
                .iter()
                .map(|(n, b)| (n.as_str(), b.as_slice()))
                .collect();
            crate::sheets::keep_shop(&root, &sheet, &kept, &[("commands.log", &log)]);
        }
    }
    remember_last(&project, &rec, None);
    // only now may Keep, Undo or Commit act: the sheet and the memory are written
    drop(shop);
    {
        let mut g = s.shop.lock().unwrap();
        if let Some(j) = g.as_mut().and_then(|o| o.job.as_mut()) {
            j.running = false;
            j.command = false;
            j.shop = None;
        }
    }
    if let Some(summary) = summary {
        deliver(s, &on, Piece::Shop(Event::Ended { summary }), None);
    }
    release(s, started);
}

/// The project's last job, as its list says it: the sheet's title and how it ended.
fn remember_last(p: &Project, rec: &JobRecord, how: Option<&str>) {
    let title = Sheet::new(Kind::Workshop, &rec.task).title;
    let mut m = p.recall();
    m.last_job = Some(match how {
        Some(h) => format!("{title}, {h}"),
        None => title,
    });
    let _ = p.remember(&m);
}

/// The open job when none runs.
fn done_job(o: &Open) -> Result<&JobState, String> {
    match &o.job {
        Some(j) if j.running => Err(STOP_FIRST.into()),
        Some(j) => Ok(j),
        None => Err(NO_JOB.into()),
    }
}

/// An end action: the job record kept, its sheet and the project memory told.
fn ended(o: &Open, rec: &JobRecord, step: String, how: &str, left_out: Vec<String>) {
    ended_in(&o.project, &o.home, rec, step, how, left_out)
}

fn ended_in(
    p: &Project,
    home: &Path,
    rec: &JobRecord,
    step: String,
    how: &str,
    left_out: Vec<String>,
) {
    let root = sheets::root();
    if let Some(sh) = sheet_of(&root, &tilde(&p.root, home), &rec.id) {
        crate::sheets::update_shop(&root, &sh.id, |sh| {
            if let Some(w) = sh.workshop.as_mut() {
                w.ended = rec.ended.clone();
                w.left_out = left_out;
            }
            sh.steps.push(StepRecord {
                tool: "check".into(),
                text: step,
                ms: 0,
                failed: false,
                note: None,
                file: None,
            });
        });
    }
    remember_last(p, rec, Some(how));
}

fn keep_job(o: &mut Open) -> Result<(), String> {
    let j = done_job(o)?;
    let mut rec = j.record.lock().unwrap();
    rec.ended = Some(End::Kept);
    rec.save(&o.project)
        .map_err(|e| format!("Could not keep the job in Wilco's data: {e}."))?;
    ended(o, &rec, "You kept the job".into(), "kept", vec![]);
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct MineView {
    path: String,
    lines: Option<(u32, u32)>,
    at: u64,
    job_too: bool,
}

#[derive(Serialize)]
pub(crate) struct UndoPlan {
    line: String,
    mine: Vec<MineView>,
    /// Edits of the person's past the list's end.
    mine_more: usize,
    skipped: Vec<String>,
    /// The person's shell is up: Undo stops it first.
    shell: bool,
}

/// The person's edits during the job, the list capped.
fn mine_of(rec: &JobRecord) -> (Vec<MineView>, usize) {
    capped(
        rec.mine
            .iter()
            .map(|m| MineView {
                path: m.path.clone(),
                lines: m.lines,
                at: m.at,
                job_too: ledger::tool_touched(rec, &m.path),
            })
            .collect(),
    )
}

fn undo_plan(o: &Open) -> Result<UndoPlan, String> {
    let rec = done_job(o)?.record.lock().unwrap();
    let (mine, mine_more) = mine_of(&rec);
    Ok(UndoPlan {
        shell: shell_live(o),
        line: ledger::undo_line(&o.project, &rec),
        mine,
        mine_more,
        skipped: capped_lines(
            rec.before
                .skipped
                .iter()
                .map(snapshot::skipped_line)
                .collect(),
        ),
    })
}

#[derive(Serialize)]
pub(crate) struct RestoredView {
    files: usize,
    kept_as_left: Vec<String>,
    skipped: Vec<String>,
}

fn restored_view(r: Restored) -> RestoredView {
    RestoredView {
        files: r.files,
        kept_as_left: r.kept_as_left,
        skipped: r.skipped.iter().map(snapshot::skipped_line).collect(),
    }
}

/// `warned`: the plan the person saw said the shell stops first. The restore runs
/// with the shop lock let go; `project` is the one the page shows.
fn undo(s: &Shared, project: &str, keep_mine: bool, warned: bool) -> Result<RestoredView, String> {
    let (p, home, record, _busy) = with_open(s, |o| {
        shown(o, project)?;
        if done_job(o)?.record.lock().unwrap().ended == Some(End::Undone) {
            return Err(ALREADY_UNDONE.into());
        }
        let shell = shell_live(o);
        if shell && !warned {
            return Err(SHELL_SINCE.into());
        }
        // Undo kills the project's scopes, the shell's too: its command ends here, said plainly
        if shell {
            stop_shell(o);
            send(o, out("Shell stopped for the Undo.\n".into()));
        }
        let record = done_job(o)?.record.clone();
        Ok((o.project.clone(), o.home.clone(), record, Busy::mark(s, o)?))
    })?;
    let mut rec = record.lock().unwrap();
    let r = ledger::undo(&p, &mut rec, keep_mine)?;
    let _ = rec.save(&p);
    let mut left_out: Vec<String> = r
        .kept_as_left
        .iter()
        .map(|p| format!("{p} kept as you left it: your edit and the job's touch the same lines."))
        .collect();
    left_out.extend(r.skipped.iter().map(snapshot::skipped_line));
    ended_in(
        &p,
        &home,
        &rec,
        "You undid the job".into(),
        "undone",
        left_out,
    );
    Ok(restored_view(r))
}

/// The person's shell runs, or ran a command since it started.
fn shell_live(o: &Open) -> bool {
    o.shell.is_some() || !o.typed.is_empty()
}

/// `warned`: the person was told the shell stops first. Every check runs before
/// the shell is stopped; the restore checks again once it is.
fn redo(s: &Shared, job: &str, warned: bool) -> Result<RestoredView, String> {
    let (p, home, record, _busy) = with_open(s, |o| {
        if running(o) {
            return Err(STOP_FIRST.into());
        }
        let current = o
            .job
            .as_ref()
            .filter(|j| j.record.lock().unwrap().id == job);
        let rec = match current {
            Some(j) => j.record.clone(),
            None => Arc::new(Mutex::new(
                JobRecord::load(&o.project, job)
                    .map_err(|_| "That job is not in this project.".to_string())?,
            )),
        };
        // locks go shop, then record, as the pages take them; every check before the
        // shell stops, and the busy mark last (nothing after it can fail under the lock)
        ledger::redo_check(&o.project, &rec.lock().unwrap())?;
        let shell = shell_live(o);
        if shell && !warned {
            return Err(SHELL_REDO.into());
        }
        if o.busy {
            return Err(BUSY.into());
        }
        if shell {
            stop_shell(o);
            send(o, out("Shell stopped for the Redo.\n".into()));
        }
        Ok((o.project.clone(), o.home.clone(), rec, Busy::mark(s, o)?))
    })?;
    let mut rec = record.lock().unwrap();
    let r = ledger::redo(&p, &mut rec)?;
    let _ = rec.save(&p);
    ended_in(
        &p,
        &home,
        &rec,
        "You put the job back".into(),
        "kept",
        vec![],
    );
    Ok(restored_view(r))
}

#[derive(Serialize)]
pub(crate) struct CommitView {
    branch: Option<String>,
    after: Option<String>,
    files: Vec<Changed>,
    /// The job's files past the list's end.
    more: usize,
    message: String,
    identity: Option<String>,
    /// The person's edits, so a file they changed too says which lines.
    mine: Vec<MineView>,
}

/// Code fences dropped, the rest trimmed.
fn unfenced(s: &str) -> String {
    s.lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// The model's commit message for the job's changes; empty when it could not write one.
fn draft(
    e: &Engine,
    task: &str,
    said: &str,
    stat: &str,
    diff: &str,
    stop: &Arc<AtomicBool>,
) -> String {
    let mut diff = diff.to_string();
    if let Some((at, _)) = diff.char_indices().nth(DRAFT_DIFF) {
        diff.truncate(at);
    }
    let content =
        format!("The task: {task}\n\nWhat was said at the end: {said}\n\n{stat}\n\n{diff}");
    let job = work::Job {
        model: e.model.clone(),
        system: DRAFT_SYSTEM.into(),
        messages: vec![serde_json::json!({"role": "user", "content": content})],
        tools: vec![],
        ctx: e.ctx,
        max_turns: 1,
        max_actions: 0,
        max_time: std::time::Duration::from_secs(120),
        ..Default::default()
    };
    let (_tx, answers) = mpsc::channel();
    let msgs = work::run(e.port, &e.key, job, stop.clone(), answers, |_| {});
    match stop.load(Ordering::SeqCst) {
        true => String::new(),
        false => unfenced(&crate::working::answer_of(&msgs)),
    }
}

/// The commit sheet: the job's files and a drafted message (none without an engine).
fn commit_plan(
    s: &Shared,
    e: Option<&Engine>,
    stop: &Arc<AtomicBool>,
) -> Result<CommitView, String> {
    let (p, rec) = with_open(s, |o| {
        let j = done_job(o)?;
        let rec = j.record.lock().unwrap().clone();
        Ok((o.project.clone(), rec))
    })?;
    let plan = ledger::commit_plan(&p, &rec)?;
    let mut message = String::new();
    if let Some(e) = e.filter(|_| !stop.load(Ordering::SeqCst)) {
        let said = std::fs::read(messages_path(&p, &rec.id))
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok())
            .map(|m| crate::working::answer_of(&m))
            .unwrap_or_default();
        let ours: Vec<String> = plan
            .files
            .iter()
            .take(LIST_MAX)
            .map(|f| f.path.clone())
            .collect();
        let (stat, diff) = ledger::diff_since(&p, &rec, &ours, DRAFT_DIFF).unwrap_or_default();
        message = draft(e, &rec.task, &said, &stat, &diff, stop);
    }
    if message.is_empty() {
        message = Sheet::new(Kind::Workshop, &rec.task).title;
    }
    let (files, more) = capped(plan.files);
    let (mine, _) = mine_of(&rec);
    Ok(CommitView {
        mine,
        branch: plan.branch,
        after: plan.after,
        files,
        more,
        message,
        identity: plan.identity.err(),
    })
}

/// Commits the ticked files, only ever the job's own, with the person's message.
fn commit(s: &Shared, project: &str, paths: &[String], message: &str) -> Result<String, String> {
    let mut paths = paths.to_vec();
    paths.sort();
    paths.dedup();
    let (p, home, record, _busy) = with_open(s, |o| {
        shown(o, project)?;
        let record = done_job(o)?.record.clone();
        Ok((o.project.clone(), o.home.clone(), record, Busy::mark(s, o)?))
    })?;
    let mut rec = record.lock().unwrap();
    let ours: Vec<String> = ledger::commit_plan(&p, &rec)?
        .files
        .into_iter()
        .map(|f| f.path)
        .collect();
    if let Some(p) = paths.iter().find(|p| !ours.contains(p)) {
        return Err(format!("{p} is not one of this job's files."));
    }
    let hash = ledger::commit(&p, &paths, message)?;
    rec.ended = Some(End::Committed {
        hash: hash.clone(),
        message: message.into(),
    });
    let _ = rec.save(&p);
    let step = match paths.len() {
        1 => format!("You committed {hash}, 1 file"),
        n => format!("You committed {hash}, {n} files"),
    };
    ended_in(&p, &home, &rec, step, &format!("committed {hash}"), vec![]);
    Ok(hash)
}

fn extend(o: &Open) -> Result<(), String> {
    match &o.job {
        Some(JobState {
            shop: Some(shop),
            command: true,
            ..
        }) => {
            shop.deadline.extend(EXTEND);
            Ok(())
        }
        _ => Err(NO_COMMAND.into()),
    }
}

/// The person's words to the running job: a yes waited for gets a no first.
/// Ok(false): no job runs, so the words are for Go on.
fn steer(s: &Shared, text: &str) -> Result<bool, String> {
    let mut w = s.working.lock().unwrap();
    let Some(w) = w.as_mut() else {
        return Ok(false);
    };
    let Some(notes) = w.notes.clone() else {
        return Err(SHOP_RUNNING.into());
    };
    if let Some(id) = w.pending.clone() {
        crate::working::answer(w, &id, false)?;
    }
    notes
        .send(format!("The person says: {text}"))
        .map_err(|_| "That job has ended.".to_string())?;
    Ok(true)
}

/// The project the panel's /code works on: the one used last.
/// The name of the project the panel's /code works in: the one used last.
pub(crate) fn last_project() -> Option<String> {
    let m = paths::projects(&wilco_core::folders::data_dir())
        .into_iter()
        .next();
    m.map(|m| m.name)
}

fn newest_project(data_root: &Path, home: &Path) -> Result<Project, String> {
    let m = paths::projects(data_root)
        .into_iter()
        .max_by_key(|m| m.last_used)
        .ok_or(NO_PROJECT)?;
    paths::open(Path::new(&m.path), data_root, home)
}

/// Starts a job or Go on from the app: the switches set, the work model picked.
fn start(
    app: &AppHandle,
    s: &Shared,
    ask: Ask,
    switches: Option<(Mode, bool)>,
    on: Option<Channel<Piece>>,
) -> Result<String, String> {
    if let Some(why) = sandbox_why() {
        return Err(why);
    }
    if !matches!(crate::app::engine_status(app), crate::app::Status::Ready) {
        return Err("Not ready yet.".into());
    }
    // the job is for the project open now: one opened meanwhile gets none of it
    let project = with_open(s, |o| Ok(o.project.id.clone()))?;
    let c = claim(s)?;
    let started = c.started;
    let picked = (|| {
        let (port, key) = s.link();
        let quiet = Channel::new(|_| Ok(()));
        let shown = on.as_ref().unwrap_or(&quiet);
        let (model, fit) = needs_tools(crate::working::pick(
            s, port, &key, false, shown, &c.stop, started,
        ))?;
        if c.stop.load(Ordering::SeqCst) {
            return Err("Stopped.".to_string());
        }
        // the switches change only once a model will do the job
        if let Some((mode, on_)) = switches {
            with_open(s, |o| {
                if o.project.id != project {
                    return Err(SWITCHED.to_string());
                }
                if running(o) {
                    return Err(SHOP_RUNNING.to_string());
                }
                set_mode(o, mode)?;
                if internet(o, on_, o.shell.is_some(), net_available)? {
                    let word = if on_ { "on" } else { "off" };
                    restart_shell(
                        app,
                        o,
                        &format!("Shell restarted with the internet {word}.\n"),
                    )?;
                }
                Ok(())
            })?;
        }
        let ctx = crate::working::ctx_of(s, &model);
        Ok(Engine {
            port,
            key,
            model,
            ctx,
            fit,
        })
    })();
    let engine = match picked {
        Ok(e) => e,
        Err(e) => {
            release(s, started);
            return Err(e);
        }
    };
    *s.answering.lock().unwrap() = Some((started, engine.model.clone()));
    let model = engine.model.clone();
    begin(Reach::App(app.clone()), c, engine, &project, ask, on)?;
    Ok(model)
}

/// The switches a job from the panel runs with: the project's own mode and internet,
/// so /code never changes what the full app shows.
fn panel_switches(o: &Open) -> (Mode, bool) {
    (*o.mode.lock().unwrap(), o.internet.load(Ordering::SeqCst))
}

/// The panel's /code: a job on the project used last, with its mode and internet as they are.
pub(crate) fn from_panel(
    messages: &[(String, String)],
    on: Channel<Piece>,
    app: &AppHandle,
) -> Result<String, String> {
    let s = app.state::<Shared>();
    // the open project stays as it is when no job could run
    if let Some(why) = sandbox_why() {
        return Err(why);
    }
    let task = messages.last().map(|m| m.1.clone()).unwrap_or_default();
    let home = home();
    let p = newest_project(&wilco_core::folders::data_dir(), &home)?;
    let switches = panel_open(s.inner(), p, &home)?;
    start(app, s.inner(), Ask::Task(task), Some(switches), Some(on))
}

/// The panel's project opened (or kept, when it is open already) and its switches.
fn panel_open(s: &Shared, p: Project, home: &Path) -> Result<(Mode, bool), String> {
    open_in(s, p, home)?;
    with_open(s, |o| Ok(panel_switches(o)))
}

#[tauri::command]
pub async fn workshop_start(
    task: String,
    mode: Mode,
    internet: bool,
    on: Channel<Piece>,
    app: AppHandle,
) -> Result<String, String> {
    blocking(app, move |app, s| {
        start(app, s, Ask::Task(task), Some((mode, internet)), Some(on))
    })
    .await
}

#[tauri::command]
pub async fn workshop_go_on(
    text: String,
    on: Channel<Piece>,
    app: AppHandle,
) -> Result<String, String> {
    blocking(app, move |app, s| {
        start(app, s, Ask::GoOn(text), None, Some(on))
    })
    .await
}

#[tauri::command]
pub async fn workshop_steer(text: String, app: AppHandle) -> Result<(), String> {
    blocking(app, move |app, s| match steer(s, &text)? {
        true => Ok(()),
        false => start(app, s, Ask::GoOn(text), None, None).map(|_| ()),
    })
    .await
}

#[tauri::command]
pub async fn workshop_extend(app: AppHandle) -> Result<(), String> {
    blocking(app, |_, s| with_open(s, |o| extend(o))).await
}

#[tauri::command]
pub async fn workshop_keep(project: String, app: AppHandle) -> Result<(), String> {
    blocking(app, move |_, s| with_shown(s, &project, keep_job)).await
}

#[tauri::command]
pub async fn workshop_undo_plan(app: AppHandle) -> Result<UndoPlan, String> {
    blocking(app, |_, s| with_open(s, |o| undo_plan(o))).await
}

#[tauri::command]
pub async fn workshop_undo(
    project: String,
    keep_mine: bool,
    shell: bool,
    app: AppHandle,
) -> Result<RestoredView, String> {
    blocking(app, move |_, s| undo(s, &project, keep_mine, shell)).await
}

#[tauri::command]
pub async fn workshop_redo(
    job: String,
    shell: bool,
    app: AppHandle,
) -> Result<RestoredView, String> {
    blocking(app, move |_, s| redo(s, &job, shell)).await
}

/// The drafted message uses the engine only when nothing else does.
#[tauri::command]
pub async fn workshop_commit_plan(app: AppHandle) -> Result<CommitView, String> {
    blocking(app, |app, s| {
        let ready = matches!(crate::app::engine_status(app), crate::app::Status::Ready);
        let started = Instant::now();
        let model = s.shelf.resolve("work").ok().filter(|_| ready).filter(|m| {
            let mut a = s.answering.lock().unwrap();
            a.is_none() && a.replace((started, m.clone())).is_none()
        });
        let engine = model.map(|model| {
            let (port, key) = s.link();
            let ctx = crate::working::ctx_of(s, &model);
            Engine {
                port,
                key,
                model,
                ctx,
                fit: Default::default(),
            }
        });
        let stop = drafting();
        let r = commit_plan(s, engine.as_ref(), &stop);
        done_drafting(&stop);
        if engine.is_some() {
            crate::working::let_go(s, started);
        }
        r
    })
    .await
}

#[tauri::command]
pub async fn workshop_commit(
    project: String,
    paths: Vec<String>,
    message: String,
    app: AppHandle,
) -> Result<String, String> {
    blocking(app, move |_, s| commit(s, &project, &paths, &message)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_no_sandbox_line_shows_only_where_there_is_none() {
        use wilco_core::platform::Sandbox as Kind;
        assert_eq!(sandbox_line(Kind::None).as_deref(), Some(fsx::NO_SANDBOX));
        assert_eq!(sandbox_line(Kind::Bwrap), None);
        assert_eq!(sandbox_line(Kind::SandboxExec), None);
    }
    use std::fs;

    /// HOME and the XDG folders in a temp folder, for the host git these tests run.
    fn isolated() {
        static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
        DIR.get_or_init(|| {
            let d = tempfile::tempdir().unwrap();
            std::env::set_var("HOME", d.path());
            std::env::set_var("XDG_CONFIG_HOME", d.path().join("config"));
            std::env::set_var("XDG_DATA_HOME", d.path().join("data"));
            d
        });
    }

    struct T {
        _dir: tempfile::TempDir,
        home: PathBuf,
        data: PathBuf,
        root: PathBuf,
    }

    fn t() -> T {
        isolated();
        let dir = tempfile::tempdir().unwrap();
        let (home, data, root) = (
            dir.path().join("home"),
            dir.path().join("data"),
            dir.path().join("linia-invoices"),
        );
        for d in [&home, &data, &root.join("src")] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();
        T {
            _dir: dir,
            home,
            data,
            root,
        }
    }

    fn repo(root: &Path, branch: &str) {
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::create_dir_all(root.join(".git/refs/heads")).unwrap();
        fs::write(
            root.join(".git/HEAD"),
            format!("ref: refs/heads/{branch}\n"),
        )
        .unwrap();
    }

    fn opened(t: &T) -> Open {
        open_at(t.root.to_str().unwrap(), &t.data, &t.home).unwrap()
    }

    fn job(running: bool) -> JobState {
        let snap = serde_json::json!({
            "job": "20261218-120000-abcd", "side": "before", "at": 0, "tree": "x",
            "head": null, "branch": null, "heads": {}, "index": false, "kept": [], "skipped": []
        });
        let rec = serde_json::json!({
            "id": "20261218-120000-abcd", "task": "Fix the total", "mode": "risky",
            "model": "qwen3.6", "started": 0, "before": snap, "tool_wrote": {}, "mine": [],
            "commands": [], "asked": 0, "ended": null
        });
        JobState {
            record: Arc::new(Mutex::new(serde_json::from_value(rec).unwrap())),
            running,
            turn: None,
            steps: vec![],
            waiting: None,
            summary: None,
            shop: None,
            command: false,
            ended_at: None,
        }
    }

    fn typed(o: &mut Open, n: u32, command: &str) {
        o.shell_n = n;
        o.typed.push_back(Typed {
            command: command.into(),
            at: Instant::now(),
            shown: 0,
            tail: String::new(),
            cut: 0,
            did: String::new(),
        });
    }

    fn outs(o: &Open) -> String {
        o.terminal
            .iter()
            .map(|e| match e {
                Event::Out { text, .. } => text.clone(),
                Event::CmdEnd { exit, .. } => format!("[{exit:?}]"),
                _ => String::new(),
            })
            .collect()
    }

    /// Splits `s` at `sep` where no bracket of `open`/`close` is open.
    fn top_split(s: &str, sep: char) -> Vec<String> {
        let (mut depth, mut cur, mut out) = (0i32, String::new(), vec![]);
        let mut quote = None;
        for c in s.chars() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '\'' | '"' | '`') => quote = Some(c),
                (None, '(' | '[' | '{' | '<') => depth += 1,
                (None, ')' | ']' | '}' | '>') => depth -= 1,
                (None, c) if c == sep && depth == 0 => {
                    out.push(std::mem::take(&mut cur));
                    continue;
                }
                _ => {}
            }
            cur.push(c);
        }
        out.push(cur);
        out
    }

    /// The text after `open` (an opening bracket at `s[0]`) up to its match.
    fn inside(s: &str, open: char, close: char) -> Option<&str> {
        let mut depth = 0;
        for (i, c) in s.char_indices() {
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[1..i]);
                }
            }
        }
        None
    }

    fn camel(s: &str) -> String {
        let mut out = String::new();
        let mut up = false;
        for c in s.chars() {
            match c {
                '_' => up = true,
                c if up => {
                    out.extend(c.to_uppercase());
                    up = false;
                }
                c => out.push(c),
            }
        }
        out
    }

    /// Tauri reads a command's arguments by their camelCase names: a page that sends
    /// `keep_mine` (or a word the command doesn't take) gets every call refused.
    #[test]
    fn every_invoke_key_is_a_parameter_of_its_command() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut params: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for e in fs::read_dir(base.join("src")).unwrap().flatten() {
            let src = fs::read_to_string(e.path()).unwrap();
            for part in src.split("#[tauri::command]").skip(1) {
                let at = part.find("fn ").unwrap() + 3;
                let name: String = part[at..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                let open = at + part[at..].find('(').unwrap();
                let args = inside(&part[open..], '(', ')').unwrap();
                let names = top_split(args, ',')
                    .into_iter()
                    .filter_map(|a| {
                        let (n, ty) = a.split_once(':')?;
                        let skip = ["AppHandle", "State<", "Window", "WebviewWindow"];
                        (!skip.iter().any(|s| ty.contains(s))).then(|| camel(n.trim()))
                    })
                    .collect();
                params.insert(name, names);
            }
        }
        assert!(params.len() > 50, "{} commands found", params.len());
        let mut seen = 0;
        for dir in ["ui/app", "ui/dropdown"] {
            for e in fs::read_dir(base.join("../..").join(dir))
                .unwrap()
                .flatten()
            {
                let path = e.path();
                if path.extension().is_none_or(|x| x != "js") {
                    continue;
                }
                let js = fs::read_to_string(&path).unwrap();
                for part in js.split("invoke('").skip(1) {
                    let Some((cmd, rest)) = part.split_once('\'') else {
                        continue;
                    };
                    let rest = rest.trim_start();
                    let Some(rest) = rest.strip_prefix(',') else {
                        continue;
                    };
                    let rest = rest.trim_start();
                    if !rest.starts_with('{') {
                        continue;
                    }
                    let want = params
                        .get(cmd)
                        .unwrap_or_else(|| panic!("{}: no command {cmd}", path.display()));
                    let body = inside(rest, '{', '}').unwrap();
                    for piece in top_split(body, ',') {
                        let p = piece.trim();
                        if p.is_empty() || p.starts_with("...") {
                            continue;
                        }
                        let key = top_split(p, ':')[0].trim().trim_matches('\'').to_string();
                        seen += 1;
                        assert!(
                            want.contains(&key),
                            "{}: {cmd} takes {want:?}, the page sends {key}",
                            path.display()
                        );
                    }
                }
            }
        }
        assert!(seen > 50, "{seen} keys checked");
    }

    #[test]
    fn the_page_says_each_mode_as_mode_does() {
        let page = include_str!("../../../ui/app/workshop.js");
        for m in [Mode::Everything, Mode::Risky, Mode::Free] {
            assert!(page.contains(&format!("'{}'", m.label())), "{}", m.label());
            assert!(page.contains(&format!("'{}'", m.line())), "{}", m.line());
        }
    }

    #[test]
    fn projects_reply_carries_why_the_sandbox_cannot_run() {
        let t = t();
        opened(&t);
        let v = serde_json::to_value(listing(&t.data, &t.home, Some("No bwrap.".into()))).unwrap();
        assert_eq!(v["sandbox_why"], "No bwrap.");
        assert_eq!(v["projects"][0]["name"], "linia-invoices");
        let v = serde_json::to_value(listing(&t.data, &t.home, None)).unwrap();
        assert!(v["sandbox_why"].is_null());
    }

    #[test]
    fn projects_rows_say_git_or_not() {
        let t = t();
        repo(&t.root, "main");
        let barn = t.home.join("projects/barn-planner");
        fs::create_dir_all(&barn).unwrap();
        opened(&t);
        open_at("~/projects/barn-planner", &t.data, &t.home).unwrap();
        let mut rows = rows(&t.data, &t.home);
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        let seen: Vec<_> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.git, r.language.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                ("barn-planner", false, None),
                ("linia-invoices", true, Some("Rust"))
            ]
        );
        assert_eq!(rows[0].path, "~/projects/barn-planner");
        assert!(rows[0].id.starts_with("barn-planner-"));
        assert_eq!(
            rows[1].path,
            wilco_core::platform::fs::canonical(&t.root)
                .unwrap()
                .display()
                .to_string()
        );
        assert_eq!(rows[1].mode, Mode::Risky);
    }

    #[test]
    fn view_after_open_has_mode_and_branch() {
        let t = t();
        repo(&t.root, "linia");
        let o = opened(&t);
        let mut m = o.project.recall();
        m.mode = Mode::Free;
        o.project.remember(&m).unwrap();
        let v = view(&opened(&t), Some("qwen3.6-35b-a3b".into()), None, None);
        assert_eq!(v.name, "linia-invoices");
        assert_eq!(v.mode, Mode::Free);
        assert_eq!(v.branch.as_deref(), Some("linia"));
        assert_eq!(v.who.as_deref(), Some("qwen3.6-35b-a3b"));
        assert!(!v.internet && v.job.is_none() && v.changed.is_empty());
        let j = serde_json::to_value(&v).unwrap();
        assert_eq!(j["mode"], "free");
        // a folder with no git has no branch
        fs::remove_dir_all(t.root.join(".git")).unwrap();
        assert_eq!(view(&opened(&t), None, None, None).branch, None);
    }

    #[cfg(unix)]
    #[test]
    fn save_refuses_outside_and_records_mine() {
        let t = t();
        let mut o = opened(&t);
        let outside = t.root.parent().unwrap().join("x");
        assert_eq!(
            save_now(&mut o, "../x", "a").unwrap_err(),
            "That path is outside the project."
        );
        assert!(!outside.exists());
        assert!(save_now(&mut o, ".git/config", "a").is_err());
        std::os::unix::fs::symlink(t.home.join("notes"), t.root.join("notes.txt")).unwrap();
        assert_eq!(
            save_now(&mut o, "notes.txt", "a").unwrap_err(),
            "notes.txt is a link. Wilco does not write through links."
        );
        assert!(!t.home.join("notes").exists());
        // no job: the file is saved and the model hears of it
        fs::write(t.root.join("src/a.rs"), "one\ntwo\nthree\n").unwrap();
        save_now(&mut o, "src/a.rs", "one\n2\nthree\n").unwrap();
        assert_eq!(
            fs::read_to_string(t.root.join("src/a.rs")).unwrap(),
            "one\n2\nthree\n"
        );
        assert_eq!(o.did.edits, [("src/a.rs".to_string(), Some((2, 2)))]);
        // with a job, the save is the person's in its record
        o.job = Some(job(true));
        save_now(&mut o, "src/b.rs", "fn b() {}\n").unwrap();
        let rec = o.job.as_ref().unwrap().record.lock().unwrap().clone();
        assert_eq!(rec.mine.len(), 1);
        assert_eq!(rec.mine[0].path, "src/b.rs");
        assert_eq!(o.did.edits.len(), 2);
    }

    #[test]
    fn terminal_catch_up_is_bounded() {
        let t = t();
        let mut o = opened(&t);
        for i in 0..100 {
            send(
                &mut o,
                Piece::Shop(Event::CmdStart {
                    who: "you".into(),
                    command: format!("cat part{i}"),
                    cwd: String::new(),
                    net: false,
                    limit: None,
                }),
            );
            send(&mut o, out(format!("{}{i:05}\n", "x".repeat(10_000))));
        }
        send(&mut o, Piece::Shop(Event::Files { changed: vec![] }));
        let kept: usize = o.terminal.iter().map(text_of).sum();
        assert!(kept <= CATCH_UP, "{kept}");
        assert_eq!(kept, o.terminal_bytes);
        assert!(kept > CATCH_UP - 20_000, "{kept}");
        assert!(outs(&o).ends_with("00099\n"));
        assert!(!o.terminal.iter().any(|e| matches!(e, Event::Files { .. })));
        // many small pieces merge, so the count stays small too
        for _ in 0..50_000 {
            send(&mut o, out("y".into()));
        }
        assert!(o.terminal.len() < 100, "{}", o.terminal.len());
    }

    #[test]
    fn a_waiting_command_is_kept_for_the_catch_up() {
        let t = t();
        let mut o = opened(&t);
        let w = Event::Waiting {
            command: "cargo add chrono".into(),
        };
        send(&mut o, Piece::Shop(w.clone()));
        assert_eq!(o.terminal.back(), Some(&w));
        assert_eq!(o.terminal_bytes, "cargo add chrono".len());
    }

    #[test]
    fn shell_output_is_capped_on_screen_and_for_the_model() {
        let t = t();
        let mut o = opened(&t);
        typed(&mut o, 7, "yes | head -c 300000");
        // another shell's output, and an end with no command, are dropped
        heard(&mut o, 6, ShellOut::Text("old".into()));
        for _ in 0..30 {
            heard(&mut o, 7, ShellOut::Text("y\n".repeat(5000)));
        }
        heard(&mut o, 7, ShellOut::Text("last line\n".into()));
        heard(&mut o, 7, ShellOut::Ended { exit: 0 });
        heard(&mut o, 7, ShellOut::Ended { exit: 1 });
        let seen = outs(&o);
        assert!(!seen.contains("old"));
        assert!(seen.len() <= HEAD + TAIL + 100, "{}", seen.len());
        assert!(
            seen.contains("… 93 KB left out …"),
            "{}",
            &seen[HEAD..HEAD + 40]
        );
        assert!(
            seen.ends_with("last line\n[Some(0)]"),
            "{}",
            &seen[seen.len() - 30..]
        );
        assert_eq!(o.did.commands.len(), 1);
        let (cmd, said) = &o.did.commands[0];
        assert_eq!(cmd, "yes | head -c 300000");
        assert!(said.len() <= DID_TAIL && said.ends_with("last line\n"));
        assert!(o.typed.is_empty());
    }

    fn names(v: &[Entry]) -> Vec<(&str, bool, bool)> {
        v.iter()
            .map(|e| (e.name.as_str(), e.dir, e.ignored))
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn tree_hides_and_refuses_git_and_wilco() {
        let t = t();
        repo(&t.root, "main");
        fs::create_dir_all(t.root.join(".GIT")).unwrap();
        fs::create_dir_all(t.root.join(".wilco/home")).unwrap();
        std::os::unix::fs::symlink(".git", t.root.join("lnk")).unwrap();
        let o = opened(&t);
        let all = tree(&o, "").unwrap();
        assert_eq!(
            names(&all),
            [
                ("src", true, false),
                ("Cargo.toml", false, false),
                ("lnk", false, false)
            ]
        );
        for p in [
            ".git",
            ".GIT",
            ".wilco",
            ".wilco/home",
            "lnk",
            "src/../.git",
        ] {
            assert!(tree(&o, p).is_err(), "{p}");
        }
        assert_eq!(
            tree(&o, "../").unwrap_err(),
            "That path is outside the project."
        );
        // inside a folder, a name like .git is just a name, and listed
        fs::create_dir_all(t.root.join("src/.wilco")).unwrap();
        assert_eq!(names(&tree(&o, "src").unwrap()), [(".wilco", true, false)]);
    }

    #[test]
    fn tree_lists_folders_first_and_ignored_dim_never_opened() {
        let t = t();
        repo(&t.root, "main");
        fs::write(t.root.join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::create_dir_all(t.root.join("target/debug")).unwrap();
        fs::create_dir_all(t.root.join("docs")).unwrap();
        fs::write(t.root.join("a.log"), "x").unwrap();
        fs::write(t.root.join("README.md"), "x").unwrap();
        let o = opened(&t);
        assert_eq!(
            names(&tree(&o, "").unwrap()),
            [
                ("docs", true, false),
                ("src", true, false),
                ("target", true, true),
                (".gitignore", false, false),
                ("Cargo.toml", false, false),
                ("README.md", false, false),
                ("a.log", false, true),
            ]
        );
        assert_eq!(
            tree(&o, "target").unwrap_err(),
            "target is ignored by git, so Wilco lists it but does not open it."
        );
        assert!(tree(&o, "Cargo.toml").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn read_shows_text_binary_and_refuses_the_rest() {
        let t = t();
        repo(&t.root, "main");
        fs::write(t.root.join(".git/config"), "[core]\n").unwrap();
        let outside = t.root.parent().unwrap().join("secret.txt");
        fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, t.root.join("out.txt")).unwrap();
        std::os::unix::fs::symlink(".git/config", t.root.join("cfg")).unwrap();
        fs::write(t.root.join("logo.png"), b"\x89PNG\0\x01").unwrap();
        fs::write(t.root.join("big.txt"), "x".repeat((2 << 20) + 1)).unwrap();
        fs::write(t.root.join("src/a.rs"), "fn a() {}\n").unwrap();
        let o = opened(&t);
        let f = read(&o, "src/a.rs").unwrap();
        assert_eq!(
            (f.path.as_str(), f.text.as_str(), f.binary, f.size),
            ("src/a.rs", "fn a() {}\n", false, 10)
        );
        let f = read(&o, "logo.png").unwrap();
        assert!(f.binary && f.text.is_empty());
        assert_eq!(
            read(&o, "out.txt").err().unwrap(),
            "That path is outside the project."
        );
        assert!(read(&o, ".git/config").is_err());
        assert!(read(&o, "cfg").is_err());
        assert_eq!(
            read(&o, "big.txt").err().unwrap(),
            "Too big to show here (2.0 MB)."
        );
    }

    #[test]
    fn diff_without_a_job_is_against_head_and_stays_inside() {
        let t = t();
        repo(&t.root, "main");
        fs::write(t.root.join("src/a.rs"), "one\n").unwrap();
        let o = opened(&t);
        let d = diff(&o, "src/a.rs").unwrap();
        assert!(d.contains("+one"), "{d}");
        assert_eq!(
            diff(&o, "../x").unwrap_err(),
            "That path is outside the project."
        );
        assert!(diff(&o, ".git/HEAD").is_err());
    }

    /// A save as the page sends it: from the file as it is now.
    fn save_now(o: &mut Open, path: &str, text: &str) -> Result<(), String> {
        let now = fs::read(o.project.root.join(path)).unwrap_or_default();
        save(o, path, text, &fingerprint(&now))
    }

    #[test]
    fn save_refuses_when_the_file_changed_since_pinned() {
        let t = t();
        let mut o = opened(&t);
        fs::write(t.root.join("src/a.rs"), "one\n").unwrap();
        let pinned = fingerprint(b"one\n");
        // the crew writes the file while the person edits it
        fs::write(t.root.join("src/a.rs"), "theirs\n").unwrap();
        assert_eq!(
            save(&mut o, "src/a.rs", "mine\n", &pinned).unwrap_err(),
            "The crew changed this file since you pinned it. Press Esc to see its version."
        );
        assert_eq!(
            fs::read_to_string(t.root.join("src/a.rs")).unwrap(),
            "theirs\n"
        );
        assert!(o.did.edits.is_empty());
        save(&mut o, "src/a.rs", "mine\n", &fingerprint(b"theirs\n")).unwrap();
        assert_eq!(
            fs::read_to_string(t.root.join("src/a.rs")).unwrap(),
            "mine\n"
        );
        // a new file starts from nothing
        assert!(save(&mut o, "src/new.rs", "x", &pinned).is_err());
        save(&mut o, "src/new.rs", "x", &fingerprint(b"")).unwrap();
    }

    #[test]
    fn watch_keeps_one_watcher_per_channel() {
        let t = t();
        let mut o = opened(&t);
        let page = Channel::new(|_| Ok(()));
        watch(&mut o, page.clone());
        watch(&mut o, page.clone());
        assert_eq!(
            o.watchers.len(),
            1,
            "a page shown again is not a second watcher"
        );
        watch(&mut o, Channel::new(|_| Ok(())));
        assert_eq!(o.watchers.len(), 2, "another window is");
    }

    #[test]
    fn save_refuses_over_8_mb() {
        let t = t();
        let mut o = opened(&t);
        assert_eq!(
            save_now(&mut o, "big.txt", &"x".repeat((8 << 20) + 1)).unwrap_err(),
            "big.txt is over 8 MB, so Wilco does not save it here."
        );
        assert!(!t.root.join("big.txt").exists());
    }

    #[test]
    fn a_stopped_command_shows_its_tail_and_is_noted() {
        let t = t();
        let mut o = opened(&t);
        typed(&mut o, 7, "cat huge.log");
        for _ in 0..30 {
            heard(&mut o, 7, ShellOut::Text("z\n".repeat(5000)));
        }
        heard(&mut o, 7, ShellOut::Text("the end\n".into()));
        stop_shell(&mut o);
        let seen = outs(&o);
        assert!(seen.contains("KB left out"), "{}", seen.len());
        assert!(
            seen.ends_with("the end\n[None]"),
            "{}",
            &seen[seen.len() - 30..]
        );
        assert_eq!(o.did.commands.len(), 1);
        assert!(o.did.commands[0].1.ends_with("the end\n"));
        assert!(o.typed.is_empty() && o.shell_n == 0);
        // the old shell's output after the stop is dropped
        heard(&mut o, 7, ShellOut::Text("late".into()));
        assert!(!outs(&o).contains("late"));
    }

    #[test]
    fn stop_shell_notes_only_the_command_that_started() {
        let t = t();
        let mut o = opened(&t);
        typed(&mut o, 7, "cargo build");
        typed(&mut o, 7, "cargo test");
        heard(&mut o, 7, ShellOut::Text("Compiling\n".into()));
        stop_shell(&mut o);
        let noted: Vec<_> = o.did.commands.iter().map(|(c, _)| c.as_str()).collect();
        assert_eq!(noted, ["cargo build"]);
        // the queued one still ends on screen, so the page closes its line
        let ends: Vec<_> = o
            .terminal
            .iter()
            .filter_map(|e| match e {
                Event::CmdEnd { why, .. } => why.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(ends, ["Stopped", "Did not run"]);
    }

    #[test]
    fn output_between_commands_is_capped() {
        let t = t();
        let mut o = opened(&t);
        o.shell_n = 7;
        for _ in 0..30 {
            heard(&mut o, 7, ShellOut::Text("w\n".repeat(5000)));
        }
        let seen = outs(&o);
        assert_eq!(seen.matches(HIDDEN).count(), 1);
        assert!(seen.ends_with(HIDDEN));
        assert_eq!(seen.len(), LOOSE + HIDDEN.len());
        // a command clears the budget; past it, output is hidden again only after another 100 KB
        o.loose = 0;
        heard(&mut o, 7, ShellOut::Text("again\n".into()));
        assert!(outs(&o).ends_with("again\n"));
    }

    #[test]
    fn close_refused_while_running() {
        let t = t();
        let mut o = opened(&t);
        o.job = Some(job(true));
        let mut slot = Some(o);
        assert_eq!(close_open(&mut slot).err().unwrap(), "Stop the job first.");
        assert!(slot.is_some());
        slot.as_mut().unwrap().job.as_mut().unwrap().running = false;
        assert!(close_open(&mut slot).unwrap().is_some());
        assert!(slot.is_none());
    }

    #[test]
    fn internet_unavailable_says_why() {
        let t = t();
        let mut o = opened(&t);
        let why = "Install passt to give jobs the internet.";
        assert_eq!(
            internet(&mut o, true, false, || Err(why.into())).unwrap_err(),
            why
        );
        assert!(!o.internet.load(Ordering::SeqCst));
        let v = view(&o, None, Some(why.into()), None);
        assert_eq!((v.internet, v.internet_why.as_deref()), (false, Some(why)));
        // available, with no shell running: nothing to restart
        assert_eq!(internet(&mut o, true, false, || Ok(())), Ok(false));
        assert!(o.internet.load(Ordering::SeqCst));
        assert_eq!(
            internet(&mut o, false, false, || Err(why.into())),
            Ok(false)
        );
        assert!(!o.internet.load(Ordering::SeqCst));
        // a running shell restarts on a flip, not when the switch stays where it is
        assert_eq!(internet(&mut o, true, true, || Ok(())), Ok(true));
        assert_eq!(internet(&mut o, true, true, || Ok(())), Ok(false));
        assert_eq!(internet(&mut o, false, true, || Ok(())), Ok(true));
    }

    #[test]
    fn leftovers_are_killed_only_when_no_other_wilco_runs() {
        let procs = |v: &[(u32, &str)]| {
            v.iter()
                .map(|(p, e)| (*p, PathBuf::from(e)))
                .collect::<Vec<_>>()
                .into_iter()
        };
        let me = [(10, "/usr/bin/wilco"), (11, "/usr/bin/bash")];
        assert!(!others_running(10, procs(&me)));
        assert!(others_running(
            10,
            procs(&[
                (10, "/usr/bin/wilco"),
                (12, "/home/x/.local/bin/wilco (deleted)")
            ])
        ));
        assert!(others_running(10, procs(&[(13, "/usr/bin/horse")])));
    }

    // ---- jobs, against a scripted engine ----

    use serde_json::json;
    use tauri::ipc::InvokeResponseBody;

    type Got = Arc<Mutex<Vec<Value>>>;

    fn shared() -> &'static Shared {
        Box::leak(Box::new(Shared::for_tests()))
    }

    /// A gateway answering request n with `replies[n]`, then "done"; the requests it saw.
    fn engine(replies: Vec<String>) -> (u16, Got) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen: Got = Arc::default();
        let s2 = seen.clone();
        std::thread::spawn(move || {
            let mut replies = replies.into_iter();
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                let (mut buf, mut b) = (vec![], [0u8; 65536]);
                let mut chat = true;
                let body = loop {
                    let n = s.read(&mut b).unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    buf.extend_from_slice(&b[..n]);
                    let Some(h) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&buf[..h]).to_lowercase();
                    chat = head.starts_with("post /v1/chat/completions");
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map_or(0, |v| v.trim().parse().unwrap());
                    if buf.len() >= h + 4 + len {
                        break serde_json::from_slice(&buf[h + 4..h + 4 + len]).ok();
                    }
                };
                // the loop's /tokenize and /props get no answer: it counts on its estimate
                if !chat {
                    let _ = s.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                }
                s2.lock().unwrap().push(body.unwrap_or_default());
                let r = replies.next().unwrap_or_else(|| say("done"));
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                let _ = s.write_all(r.as_bytes());
            }
        });
        (port, seen)
    }

    fn say(t: &str) -> String {
        let words = json!({"choices":[{"delta":{"content":t}}]});
        format!("data: {words}\n\ndata: [DONE]\n\n")
    }

    fn call(name: &str, args: Value) -> String {
        let call = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1",
            "function":{"name":name,"arguments":args.to_string()}}]}}]});
        let end = json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]});
        format!("data: {call}\n\ndata: {end}\n\ndata: [DONE]\n\n")
    }

    fn channel() -> (Channel<Piece>, Got) {
        let got: Got = Arc::default();
        let g = got.clone();
        let c = Channel::new(move |b| {
            if let InvokeResponseBody::Json(j) = b {
                g.lock().unwrap().push(serde_json::from_str(&j).unwrap());
            }
            Ok(())
        });
        (c, got)
    }

    fn kinds(got: &Got) -> Vec<String> {
        got.lock()
            .unwrap()
            .iter()
            .map(|p| match p["kind"].as_str().unwrap() {
                "Shop" => format!("Shop {}", p["e"]["type"].as_str().unwrap()),
                k => k.to_string(),
            })
            .collect()
    }

    fn go(
        s: &'static Shared,
        port: u16,
        ask: Ask,
        on: Option<Channel<Piece>>,
    ) -> Result<(), String> {
        let c = claim(s)?;
        let e = Engine {
            port,
            key: "k".into(),
            model: "qwen3.6".into(),
            ctx: 32_768,
            fit: Default::default(),
        };
        let id = s
            .shop
            .lock()
            .unwrap()
            .as_ref()
            .map(|o| o.project.id.clone());
        begin(Reach::Test(s), c, e, &id.unwrap_or_default(), ask, on)
    }

    fn wait_end(s: &Shared) {
        let until = Instant::now() + std::time::Duration::from_secs(90);
        while s.working.lock().unwrap().is_some() {
            assert!(Instant::now() < until, "the job did not end");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Says yes to each step that waits for the person until the job ends.
    #[cfg(windows)]
    fn yes_until_the_end(s: &Shared) {
        let until = Instant::now() + std::time::Duration::from_secs(90);
        let mut asked = false;
        loop {
            // the lock only for the look: the job takes it too
            let mut g = s.working.lock().unwrap();
            let Some(w) = g.as_mut() else {
                assert!(
                    asked,
                    "no command asked: Windows has no sandbox, so each must"
                );
                return;
            };
            if let Some(id) = w.pending.clone() {
                crate::working::answer(w, &id, true).unwrap();
                asked = true;
            }
            drop(g);
            assert!(Instant::now() < until, "the job did not end");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn wait_for(got: &Got, kind: &str) {
        let until = Instant::now() + std::time::Duration::from_secs(60);
        while !kinds(got).iter().any(|k| k == kind) {
            assert!(Instant::now() < until, "no {kind}: {:?}", kinds(got));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn job_id(s: &Shared) -> String {
        let g = s.shop.lock().unwrap();
        let r = g
            .as_ref()
            .unwrap()
            .job
            .as_ref()
            .unwrap()
            .record
            .lock()
            .unwrap();
        r.id.clone()
    }

    fn sheet_of_job(job: &str) -> Sheet {
        sheets::list(&sheets::root())
            .into_iter()
            .find(|s| s.workshop.as_ref().is_some_and(|w| w.job == job))
            .expect("a workshop sheet")
    }

    /// The open project's id, as the page shows it.
    fn pid(s: &Shared) -> String {
        with_open(s, |o| Ok(o.project.id.clone())).unwrap()
    }

    fn opened_in(s: &Shared, t: &T) {
        *s.shop.lock().unwrap() = Some(opened(t));
    }

    #[test]
    fn a_job_snapshots_edits_and_ends_with_a_summary() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let (port, _) = engine(vec![
            call(
                "write_file",
                json!({"path": "src/a.rs", "text": "fn a() {}\n"}),
            ),
            call("run", json!({"command": "true"})),
            say("Wrote src/a.rs and ran true."),
        ]);
        let (on, got) = channel();
        go(s, port, Ask::Task("Add fn a to linia".into()), Some(on)).unwrap();
        // no sandbox on Windows: each command asks first, and the person says yes
        #[cfg(windows)]
        yes_until_the_end(s);
        wait_end(s);
        let k = kinds(&got);
        for want in [
            "Shop saved",
            "CallDraft",
            "Turn",
            "Shop wrote",
            "Shop cmd_start",
            "Shop cmd_end",
            "Shop ended",
        ] {
            assert!(k.iter().any(|x| x == want), "{want}: {k:?}");
        }
        assert_eq!(k.first().map(String::as_str), Some("Shop saved"));
        // a folder with no git got one, and the file is there
        assert!(git::is_repo(&t.root));
        assert_eq!(
            fs::read_to_string(t.root.join("src/a.rs")).unwrap(),
            "fn a() {}\n"
        );
        let id = job_id(s);
        let sheet = sheet_of_job(&id);
        assert_eq!(sheet.kind, Kind::Workshop);
        assert_eq!(sheet.title, "Add fn a to linia");
        // the Workshop's short tool list is offered whole: no load steps. On Windows the command
        // asked first, and that is a step of its own
        let steps = if cfg!(windows) { 3 } else { 2 };
        assert_eq!(sheet.steps.len(), steps, "{:?}", sheet.steps);
        #[cfg(windows)]
        assert_eq!(
            (sheet.steps[1].tool.as_str(), sheet.steps[1].text.as_str()),
            ("ask", "Asked to run true")
        );
        assert_eq!(sheet.steps[0].file.as_deref(), Some("step-0.diff"));
        let diff = sheets::file(&sheets::root(), &sheet.id, "step-0.diff").unwrap();
        assert!(String::from_utf8_lossy(&diff).contains("+fn a() {}"));
        let log = sheets::file(&sheets::root(), &sheet.id, "commands.log").unwrap();
        assert!(String::from_utf8_lossy(&log).contains("$ true"));
        assert_eq!(
            sheet.turns.last().map(|t| t.1.as_str()),
            Some("Wrote src/a.rs and ran true.")
        );
        let w = sheet.workshop.unwrap();
        // a command that could not run says why here
        let why: Vec<String> = got
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p["e"]["type"] == "cmd_end")
            .map(|p| p["e"]["why"].to_string())
            .collect();
        assert_eq!(
            (w.commands, w.ended, w.files.len()),
            (1, None, 1),
            "{why:?} {}",
            String::from_utf8_lossy(&log)
        );
        let g = s.shop.lock().unwrap();
        // Sessions opens the workshop on this project by its id
        assert_eq!(w.project_id, g.as_ref().unwrap().project.id);
        let o = g.as_ref().unwrap();
        let j = o.job.as_ref().unwrap();
        assert!(!j.running && j.summary.is_some());
        assert!(
            job_view(j).ended_at.is_some(),
            "the page can say when it ended"
        );
        assert_eq!(
            o.project.recall().last_job.as_deref(),
            Some("Add fn a to linia")
        );
    }

    #[test]
    fn second_job_refused_while_one_runs() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        // the first job waits on its yes: Ask for everything asks for the write
        *s.shop
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .mode
            .lock()
            .unwrap() = Mode::Everything;
        let (port, _) = engine(vec![call(
            "write_file",
            json!({"path": "src/a.rs", "text": "x\n"}),
        )]);
        let (on, got) = channel();
        go(s, port, Ask::Task("One".into()), Some(on)).unwrap();
        wait_for(&got, "Approve");
        assert_eq!(
            go(s, port, Ask::Task("Two".into()), None).unwrap_err(),
            "A job is running. Wait for it or stop it."
        );
        crate::app::stop_answer(s);
        wait_end(s);
    }

    #[test]
    fn a_yes_clears_the_waiting_tile_while_its_step_runs() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        with_open(s, |o| {
            o.job = Some(job(true));
            Ok(())
        })
        .unwrap();
        let waiting = || with_open(s, |o| Ok(o.job.as_ref().unwrap().waiting.clone())).unwrap();
        let ask = |id: &str| Piece::Approve {
            id: id.into(),
            what: "Runs a command".into(),
            typed: Some("cargo build".into()),
            note: None,
            picture: None,
            rule: None,
            group: None,
            tool: Some("run".into()),
            yes: None,
        };
        deliver(s, &None, ask("s1"), None);
        assert!(waiting().is_some());
        deliver(s, &None, Piece::Answered { id: "s9".into() }, None);
        assert!(waiting().is_some(), "another step's yes");
        deliver(s, &None, Piece::Answered { id: "s1".into() }, None);
        assert!(waiting().is_none(), "a page opened now shows no tile");
    }

    #[test]
    fn approval_steps_say_what_was_asked() {
        // from the tool that asked, never from the step's words
        assert_eq!(ask_verb(Some("write_file")), "write");
        assert_eq!(ask_verb(Some("edit_file")), "edit");
        assert_eq!(ask_verb(Some("delete_path")), "delete");
        assert_eq!(ask_verb(Some("run")), "run");
        assert_eq!(ask_verb(Some("git")), "run");
        assert_eq!(ask_verb(None), "run");
        let mut t = ShopTrail::default();
        let root = Path::new("/nonexistent");
        t.see(
            &Piece::Step {
                id: "s1".into(),
                tool: "pen".into(),
                text: "Running something".into(),
                done_text: String::new(),
            },
            root,
            "",
        );
        t.see(
            &Piece::Approve {
                id: "s1".into(),
                what: "Write src/a.rs".into(),
                typed: Some("src/a.rs".into()),
                note: None,
                picture: None,
                rule: None,
                group: None,
                tool: Some("write_file".into()),
                yes: None,
            },
            root,
            "",
        );
        t.see(
            &Piece::StepFailed {
                id: "s1".into(),
                text: SAID_NO.into(),
                fix: None,
            },
            root,
            "",
        );
        assert_eq!(t.trail.steps[0].text, "Asked to write src/a.rs");
    }

    #[test]
    fn steer_while_asking_says_no_then_sends_the_note() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        *s.shop
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .mode
            .lock()
            .unwrap() = Mode::Everything;
        let (port, seen) = engine(vec![
            call("write_file", json!({"path": "src/a.rs", "text": "x\n"})),
            say("Using tabs."),
        ]);
        let (on, got) = channel();
        go(s, port, Ask::Task("Indent it".into()), Some(on)).unwrap();
        wait_for(&got, "Approve");
        assert!(steer(s, "Use tabs, not spaces.").unwrap());
        wait_end(s);
        let failed = got
            .lock()
            .unwrap()
            .iter()
            .any(|p| p["kind"] == "StepFailed" && p["text"] == "Not done: you said no");
        assert!(failed, "{:?}", kinds(&got));
        assert!(!t.root.join("src/a.rs").exists());
        let second = seen.lock().unwrap()[1]["messages"].to_string();
        assert!(
            second.contains("The person says: Use tabs, not spaces."),
            "{second}"
        );
        let sheet = sheet_of_job(&job_id(s));
        let asked = sheet
            .steps
            .iter()
            .find(|st| st.text.starts_with("Asked to"));
        let asked = asked.expect("the approval is a step");
        assert_eq!(asked.text, "Asked to write src/a.rs");
        assert_eq!(asked.note.as_deref(), Some("You said no"));
        assert_eq!(sheet.workshop.unwrap().asked, 1);
    }

    #[test]
    fn go_on_keeps_the_snapshot() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let (port, seen) = engine(vec![
            call("write_file", json!({"path": "src/a.rs", "text": "one\n"})),
            say("Wrote one."),
            call("write_file", json!({"path": "src/b.rs", "text": "two\n"})),
            say("Wrote two."),
        ]);
        go(s, port, Ask::Task("Write one".into()), None).unwrap();
        wait_end(s);
        let id = job_id(s);
        let tree = {
            let g = s.shop.lock().unwrap();
            let r = g
                .as_ref()
                .unwrap()
                .job
                .as_ref()
                .unwrap()
                .record
                .lock()
                .unwrap();
            r.before.tree.clone()
        };
        go(s, port, Ask::GoOn("Now write two".into()), None).unwrap();
        wait_end(s);
        assert_eq!(job_id(s), id, "the same job");
        let g = s.shop.lock().unwrap();
        let o = g.as_ref().unwrap();
        let j = o.job.as_ref().unwrap();
        assert_eq!(j.record.lock().unwrap().before.tree, tree);
        let files: Vec<String> = j
            .summary
            .as_ref()
            .unwrap()
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect();
        assert_eq!(
            files,
            ["src/a.rs", "src/b.rs"],
            "both runs against one snapshot"
        );
        drop(g);
        // the model saw its earlier work, then the person's words
        let third = seen.lock().unwrap()[2]["messages"].clone();
        let all = third.to_string();
        assert!(
            all.contains("Write one") && all.contains("Wrote one."),
            "{all}"
        );
        assert_eq!(
            third.as_array().unwrap().last().unwrap()["content"],
            "Now write two"
        );
        // one sheet for the job, its steps from both runs
        let sheet = sheet_of_job(&id);
        assert_eq!(sheet.steps.len(), 2, "{:?}", sheet.steps);
        assert_eq!(sheet.steps[1].file.as_deref(), Some("step-1.diff"));
        assert_eq!(sheet.workshop.unwrap().files.len(), 2);
    }

    #[test]
    fn an_ignored_file_the_job_changed_comes_back_on_undo() {
        let t = t();
        let s = shared();
        fs::write(t.root.join(".gitignore"), "*.local\n").unwrap();
        fs::write(t.root.join("notes.local"), "mine\n").unwrap();
        opened_in(s, &t);
        let (port, _) = engine(vec![
            call(
                "write_file",
                json!({"path": "notes.local", "text": "the job's\n"}),
            ),
            say("Rewrote the notes."),
        ]);
        go(s, port, Ask::Task("Tidy the notes".into()), None).unwrap();
        wait_end(s);
        assert_eq!(
            fs::read_to_string(t.root.join("notes.local")).unwrap(),
            "the job's\n"
        );
        // the job's end stamped how it left the file, so Undo knows nobody changed it since
        let r = undo(s, &pid(s), true, true).unwrap();
        assert_eq!(
            fs::read_to_string(t.root.join("notes.local")).unwrap(),
            "mine\n",
            "{:?}",
            r.skipped
        );
    }

    #[test]
    fn a_go_on_leaves_an_ignored_file_the_person_changed_between_runs() {
        let t = t();
        let s = shared();
        fs::write(t.root.join(".gitignore"), "*.local\n").unwrap();
        fs::write(t.root.join("notes.local"), "mine\n").unwrap();
        opened_in(s, &t);
        let (port, _) = engine(vec![say("Looked."), say("Looked again.")]);
        go(s, port, Ask::Task("Look around".into()), None).unwrap();
        wait_end(s);
        fs::write(
            t.root.join("notes.local"),
            "mine, edited between the runs\n",
        )
        .unwrap();
        go(s, port, Ask::GoOn("Look again".into()), None).unwrap();
        wait_end(s);
        let r = undo(s, &pid(s), true, true).unwrap();
        assert_eq!(
            fs::read_to_string(t.root.join("notes.local")).unwrap(),
            "mine, edited between the runs\n",
            "{:?}",
            r.skipped
        );
    }

    #[test]
    fn redo_beside_pages_reading_the_view_never_deadlocks() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let (port, _) = engine(vec![
            call(
                "write_file",
                json!({"path": "src/render.rs", "text": "x\n"}),
            ),
            say("Changed render."),
        ]);
        go(s, port, Ask::Task("Fix render".into()), None).unwrap();
        wait_end(s);
        let id = pid(s);
        undo(s, &id, true, true).unwrap();
        let job = job_id(s);
        let stop = Arc::new(AtomicBool::new(false));
        // pages take the shop lock, then the job record's
        let readers: Vec<_> = (0..3)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        let _ = with_open(s, |o| {
                            let _ = (changed(o), undo_plan(o), tree(o, ""));
                            Ok(o.job.as_ref().map(job_view))
                        });
                        // a page asks again soon, not in a spin that starves every other caller
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                })
            })
            .collect();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(redo(s, &job, true)).unwrap());
        let r = rx.recv_timeout(std::time::Duration::from_secs(30));
        stop.store(true, Ordering::SeqCst);
        match r {
            Ok(r) => assert!(r.is_ok(), "{:?}", r.err()),
            Err(_) => panic!("Redo did not finish: the locks deadlocked"),
        }
        readers.into_iter().for_each(|h| h.join().unwrap());
    }

    #[test]
    fn undo_plan_lists_the_person_edit_and_skipped_folders() {
        let t = t();
        let s = shared();
        fs::write(t.root.join(".gitignore"), "target/\n").unwrap();
        fs::create_dir_all(t.root.join("target")).unwrap();
        fs::write(t.root.join("target/big.bin"), vec![0u8; 1024]).unwrap();
        fs::write(t.root.join("src/render.rs"), "one\ntwo\n").unwrap();
        opened_in(s, &t);
        let (port, _) = engine(vec![
            call(
                "write_file",
                json!({"path": "src/render.rs", "text": "one\n2\n"}),
            ),
            say("Changed render."),
        ]);
        go(s, port, Ask::Task("Fix render".into()), None).unwrap();
        wait_end(s);
        // the person changes the line the job changed: the merge can't keep both
        with_open(s, |o| save_now(o, "src/render.rs", "one\nTWO\n")).unwrap();
        let plan = with_open(s, |o| undo_plan(o)).unwrap();
        assert!(
            plan.line.starts_with("linia-invoices goes back"),
            "{}",
            plan.line
        );
        assert_eq!(plan.mine.len(), 1);
        assert_eq!(
            (
                plan.mine[0].path.as_str(),
                plan.mine[0].lines,
                plan.mine[0].job_too
            ),
            ("src/render.rs", Some((2, 2)), true)
        );
        assert_eq!(
            plan.skipped,
            ["target isn't copied back. cargo rebuilds it on the next run."]
        );
        assert!(!plan.shell, "no shell runs: nothing to warn about");
        // the commit sheet says which lines the person edited
        let c = commit_plan(s, None, &Arc::default()).unwrap();
        assert_eq!(
            c.mine
                .iter()
                .map(|m| (m.path.as_str(), m.lines))
                .collect::<Vec<_>>(),
            [("src/render.rs", Some((2, 2)))]
        );
        // a command of the person's runs: the plan warns, and Undo stops the shell first
        with_open(s, |o| {
            typed(o, 7, "cargo watch");
            Ok(())
        })
        .unwrap();
        assert!(with_open(s, |o| undo_plan(o)).unwrap().shell);
        // the plan shown said no shell: the Undo refuses and the shell keeps running
        assert_eq!(
            undo(s, &pid(s), true, false).err().as_deref(),
            Some(SHELL_SINCE)
        );
        assert_eq!(with_open(s, |o| Ok(o.typed.len())).unwrap(), 1);
        // Keep mine: the person's file stays as they left it, and the sheet says undone
        let r = undo(s, &pid(s), true, true).unwrap();
        assert_eq!(r.kept_as_left, ["src/render.rs"]);
        let stopped = with_open(s, |o| {
            Ok(o.typed.is_empty()
                && o.terminal
                    .iter()
                    .any(|e| matches!(e, Event::CmdEnd { why: Some(w), .. } if w == "Stopped")))
        })
        .unwrap();
        assert!(stopped, "the person's command ended before the Undo");
        // an Undo that fails its first checks stops nothing
        with_open(s, |o| {
            typed(o, 7, "cargo watch");
            Ok(())
        })
        .unwrap();
        assert_eq!(
            undo(s, &pid(s), true, true).err().as_deref(),
            Some("This job is already undone. Redo puts it back.")
        );
        assert_eq!(with_open(s, |o| Ok(o.typed.len())).unwrap(), 1);
        with_open(s, |o| {
            o.typed.clear();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(t.root.join("src/render.rs")).unwrap(),
            "one\nTWO\n"
        );
        let sheet = sheet_of_job(&job_id(s));
        let w = sheet.workshop.unwrap();
        assert_eq!(w.ended, Some(End::Undone));
        assert!(
            w.left_out
                .iter()
                .any(|l| l.starts_with("src/render.rs kept as you left it")),
            "{:?}",
            w.left_out
        );
        assert_eq!(sheet.steps.last().unwrap().text, "You undid the job");
        // a shell runs: a Redo the person was not warned about refuses and stops nothing
        with_open(s, |o| {
            typed(o, 7, "cargo watch");
            Ok(())
        })
        .unwrap();
        assert_eq!(redo(s, &w.job, false).err().as_deref(), Some(SHELL_REDO));
        // the project changed since the Undo: refused before the shell is touched
        fs::write(t.root.join("later.txt"), "mine\n").unwrap();
        assert_eq!(
            redo(s, &w.job, true).err().as_deref(),
            Some("You changed the project since the Undo; Redo would put those changes away.")
        );
        assert_eq!(with_open(s, |o| Ok(o.typed.len())).unwrap(), 1);
        assert_eq!(
            fs::read_to_string(t.root.join("later.txt")).unwrap(),
            "mine\n"
        );
        fs::remove_file(t.root.join("later.txt")).unwrap();
        // Redo puts the job back, the shell stopped first
        redo(s, &w.job, true).unwrap();
        assert_eq!(with_open(s, |o| Ok(o.typed.len())).unwrap(), 0);
        assert_eq!(
            sheet_of_job(&w.job).workshop.unwrap().ended,
            Some(End::Kept)
        );
        // a kept job is not redone again
        assert_eq!(
            redo(s, &w.job, false).err().as_deref(),
            Some("This job is not undone, so there is nothing to redo.")
        );
    }

    #[test]
    fn commit_updates_sheet_and_memory() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let (port, seen) = engine(vec![
            call(
                "write_file",
                json!({"path": "src/a.rs", "text": "fn a() {}\n"}),
            ),
            say("Wrote a."),
            say("```\nAdd fn a\n\nIt adds fn a to linia.\n```"),
        ]);
        go(s, port, Ask::Task("Add fn a".into()), None).unwrap();
        wait_end(s);
        with_open(s, |o| save_now(o, "notes.txt", "mine\n")).unwrap();
        let root = t.root.clone();
        git::git_raw(&root, &["config", "user.name", "Linia"], &[], None).unwrap();
        git::git_raw(
            &root,
            &["config", "user.email", "linia@example.invalid"],
            &[],
            None,
        )
        .unwrap();
        let e = Engine {
            port,
            key: "k".into(),
            model: "qwen3.6".into(),
            ctx: 32_768,
            fit: Default::default(),
        };
        let plan = commit_plan(s, Some(&e), &Arc::default()).unwrap();
        assert_eq!(plan.message, "Add fn a\n\nIt adds fn a to linia.");
        // the draft sees the job's changes, not the person's
        let asked = seen.lock().unwrap().last().unwrap()["messages"].to_string();
        assert!(
            asked.contains("src/a.rs") && !asked.contains("notes.txt"),
            "{asked}"
        );
        // stopped, the draft is not waited for: the title stands in
        let stopped = commit_plan(s, Some(&e), &Arc::new(AtomicBool::new(true))).unwrap();
        assert_eq!(stopped.message, "Add fn a");
        assert_eq!(plan.identity, None);
        let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["src/a.rs"], "only the job's files");
        // a file that is not the job's is never committed from here
        assert_eq!(
            commit(s, &pid(s), &["notes.txt".into()], "x").unwrap_err(),
            "notes.txt is not one of this job's files."
        );
        let twice = ["src/a.rs".to_string(), "src/a.rs".to_string()];
        let hash = commit(s, &pid(s), &twice, "Add fn a").unwrap();
        let sheet = sheet_of_job(&job_id(s));
        assert_eq!(
            sheet.workshop.unwrap().ended,
            Some(End::Committed {
                hash: hash.clone(),
                message: "Add fn a".into()
            })
        );
        assert_eq!(
            sheet.steps.last().unwrap().text,
            format!("You committed {hash}, 1 file")
        );
        let m = with_open(s, |o| Ok(o.project.recall())).unwrap();
        assert_eq!(m.last_job, Some(format!("Add fn a, committed {hash}")));
        // notes.txt stays out of the commit
        let shown = git::git(&root, &["show", "--stat", "--format=", "HEAD"]).unwrap();
        assert!(
            shown.contains("src/a.rs") && !shown.contains("notes.txt"),
            "{shown}"
        );
    }

    #[test]
    fn the_last_job_comes_back_after_a_reopen_and_can_be_undone() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let (port, _) = engine(vec![
            call(
                "write_file",
                json!({"path": "src/a.rs", "text": "fn a() {}\n"}),
            ),
            say("Wrote src/a.rs."),
        ]);
        go(s, port, Ask::Task("Add fn a to linia".into()), None).unwrap();
        wait_end(s);
        let id = job_id(s);
        // a later start that failed before its record: an empty, newer folder
        let data = with_open(s, |o| Ok(o.project.data.clone())).unwrap();
        fs::create_dir_all(data.join("jobs").join(format!("{id}-later"))).unwrap();
        // Wilco quits, or another project opens: the job lives only on disk now
        *s.shop.lock().unwrap() = None;
        opened_in(s, &t);
        assert_eq!(job_id(s), id);
        let v = with_open(s, |o| Ok(view(o, None, None, None))).unwrap();
        let j = v.job.expect("the job is back");
        assert!(!j.running && j.ended.is_none());
        let files: Vec<String> = j
            .summary
            .expect("its summary")
            .files
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(files, ["src/a.rs"]);
        assert!(!j.steps.is_empty(), "its steps, from its sheet");
        undo(s, &pid(s), false, false).unwrap();
        assert!(!t.root.join("src/a.rs").exists());
    }

    #[test]
    fn the_panel_keeps_the_projects_internet_and_mode() {
        let t = t();
        let s = shared();
        let p = || paths::open(&t.root, &t.data, &t.home).unwrap();
        assert_eq!(panel_open(s, p(), &t.home), Ok((Mode::Risky, false)));
        // the full app turned the internet on and chose Free: /code keeps both
        with_open(s, |o| {
            o.internet.store(true, Ordering::SeqCst);
            *o.mode.lock().unwrap() = Mode::Free;
            Ok(())
        })
        .unwrap();
        assert_eq!(panel_open(s, p(), &t.home), Ok((Mode::Free, true)));
        assert!(with_open(s, |o| Ok(o.internet.load(Ordering::SeqCst))).unwrap());
    }

    #[test]
    fn while_wilco_puts_the_project_back_the_lock_is_free_and_changes_wait() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let id = pid(s);
        let busy = with_open(s, |o| Busy::mark(s, o)).unwrap();
        // the lock is free: a page reads the view meanwhile
        assert!(with_open(s, |o| Ok(o.busy)).unwrap());
        assert_eq!(
            with_open(s, |o| Busy::mark(s, o).map(drop)),
            Err(BUSY.into())
        );
        assert_eq!(undo(s, &id, true, true).err(), Some(BUSY.into()));
        assert_eq!(with_shown(s, &id, |_| Ok(())), Err(BUSY.into()));
        assert_eq!(
            close_open(&mut s.shop.lock().unwrap()).err(),
            Some(BUSY.into())
        );
        drop(busy);
        assert!(!with_open(s, |o| Ok(o.busy)).unwrap());
    }

    #[test]
    fn end_actions_refuse_a_project_the_page_does_not_show() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let id = with_open(s, |o| Ok(o.project.id.clone())).unwrap();
        assert_eq!(
            with_shown(s, "barn-planner-0a1b2c", |_| Ok(())),
            Err(OTHER_OPEN.into())
        );
        assert_eq!(with_shown(s, &id, |_| Ok(1)), Ok(1));
    }

    #[test]
    fn keep_says_kept() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let (port, _) = engine(vec![say("Nothing to change.")]);
        go(s, port, Ask::Task("Look at linia".into()), None).unwrap();
        wait_end(s);
        with_open(s, keep_job).unwrap();
        let sheet = sheet_of_job(&job_id(s));
        assert_eq!(sheet.workshop.unwrap().ended, Some(End::Kept));
        assert_eq!(sheet.steps.last().unwrap().text, "You kept the job");
        let m = with_open(s, |o| Ok(o.project.recall())).unwrap();
        assert_eq!(m.last_job.as_deref(), Some("Look at linia, kept"));
    }

    #[test]
    fn a_half_finished_undo_blocks_a_new_job() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let data = s
            .shop
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .project
            .data
            .clone();
        fs::create_dir_all(data.join("jobs/20261218-120000-abcd")).unwrap();
        fs::write(data.join("jobs/20261218-120000-abcd/undoing"), "").unwrap();
        let (port, _) = engine(vec![]);
        assert_eq!(
            go(s, port, Ask::Task("Two".into()), None).unwrap_err(),
            HALF_UNDONE
        );
        assert!(s.working.lock().unwrap().is_none(), "the claim is let go");
    }

    #[test]
    fn an_undo_that_ended_before_its_mark_went_blocks_nothing() {
        let t = t();
        let o = opened(&t);
        let job = o.project.data.join("jobs/20261218-120000-abcd");
        fs::create_dir_all(&job).unwrap();
        fs::write(job.join("undoing"), "").unwrap();
        assert_eq!(half_undone(&o.project), Some(HALF_UNDONE));
        // a crash after `undone` was written: the Undo is done
        fs::write(job.join("undone"), "").unwrap();
        assert_eq!(half_undone(&o.project), None);
    }

    #[test]
    fn a_half_finished_redo_blocks_a_new_job() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let data = s
            .shop
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .project
            .data
            .clone();
        fs::create_dir_all(data.join("jobs/20261218-120000-abcd")).unwrap();
        fs::write(data.join("jobs/20261218-120000-abcd/redoing"), "").unwrap();
        let (port, _) = engine(vec![]);
        assert_eq!(
            go(s, port, Ask::Task("Two".into()), None).unwrap_err(),
            HALF_REDONE
        );
        assert!(s.working.lock().unwrap().is_none(), "the claim is let go");
    }

    #[test]
    fn extend_only_while_a_command_runs() {
        let t = t();
        let mut o = opened(&t);
        assert_eq!(extend(&o).unwrap_err(), "No command is running.");
        let mut j = job(true);
        j.command = true;
        o.job = Some(j);
        assert_eq!(extend(&o).unwrap_err(), "No command is running.");
    }

    #[test]
    fn panel_code_without_a_project_says_so() {
        let t = t();
        assert_eq!(
            newest_project(&t.data, &t.home).err().unwrap(),
            "Open a project in the workshop first."
        );
        let barn = t.home.join("projects/barn-planner");
        fs::create_dir_all(&barn).unwrap();
        open_at("~/projects/barn-planner", &t.data, &t.home).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        opened(&t);
        let p = newest_project(&t.data, &t.home).unwrap();
        assert_eq!(
            p.root,
            wilco_core::platform::fs::canonical(&t.root).unwrap()
        );
    }

    #[test]
    fn a_model_that_cannot_use_tools_is_refused() {
        assert_eq!(
            needs_tools(Ok(("qwen3.6".into(), Some(Default::default())))),
            Ok(("qwen3.6".into(), Default::default()))
        );
        assert_eq!(
            needs_tools(Ok(("gemma".into(), None))).unwrap_err(),
            "The workshop needs a model that uses tools. Add one, such as Qwen3.6."
        );
    }

    #[test]
    fn an_end_action_right_at_the_end_is_recorded() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let (port, _) = engine(vec![say("Nothing to change.")]);
        let kept: Arc<Mutex<Option<Result<(), String>>>> = Arc::default();
        let k = kept.clone();
        // Keep is pressed the moment the page hears the job ended
        let on = Channel::new(move |b| {
            if let InvokeResponseBody::Json(j) = b {
                let p: Value = serde_json::from_str(&j).unwrap();
                if p["kind"] == "Shop" && p["e"]["type"] == "ended" {
                    *k.lock().unwrap() = Some(with_open(s, keep_job));
                }
            }
            Ok(())
        });
        go(s, port, Ask::Task("Look at linia".into()), Some(on)).unwrap();
        wait_end(s);
        assert_eq!(*kept.lock().unwrap(), Some(Ok(())));
        let sheet = sheet_of_job(&job_id(s));
        assert_eq!(sheet.workshop.unwrap().ended, Some(End::Kept));
        assert_eq!(sheet.steps.last().unwrap().text, "You kept the job");
        let m = with_open(s, |o| Ok(o.project.recall())).unwrap();
        assert_eq!(m.last_job.as_deref(), Some("Look at linia, kept"));
    }

    #[test]
    fn a_job_for_a_project_no_longer_open_is_refused() {
        let t = t();
        let s = shared();
        opened_in(s, &t);
        let (port, _) = engine(vec![]);
        let c = claim(s).unwrap();
        let e = Engine {
            port,
            key: "k".into(),
            model: "qwen3.6".into(),
            ctx: 32_768,
            fit: Default::default(),
        };
        let r = begin(
            Reach::Test(s),
            c,
            e,
            "barn-planner-1234",
            Ask::Task("x".into()),
            None,
        );
        assert_eq!(r.unwrap_err(), SWITCHED);
        assert!(s.working.lock().unwrap().is_none());
    }

    #[test]
    fn long_lists_are_capped_with_how_many_more() {
        let (kept, more) = capped((0..2003).collect::<Vec<u32>>());
        assert_eq!((kept.len(), more), (2000, 3));
        assert_eq!(capped(vec![1, 2]), (vec![1, 2], 0));
        let mut lines: Vec<String> = (0..2001).map(|i| i.to_string()).collect();
        lines = capped_lines(lines);
        assert_eq!(lines.len(), 2001);
        assert_eq!(lines.last().unwrap(), "and 1 more");
    }

    /// A live Shop for the open project, as a running job has.
    fn live_shop(o: &Open, dir: &Path) -> Arc<fsx::Shop> {
        let j = job(true);
        Arc::new(fsx::Shop {
            project: o.project.clone(),
            sandbox: Mutex::new(Sandbox {
                root: o.project.root.clone(),
                real_home: o.home.clone(),
                data: o.project.data.clone(),
                net: false,
            }),
            mode: o.mode.clone(),
            internet: o.internet.clone(),
            record: j.record,
            emit: Arc::new(|_| {}),
            deadline: Arc::new(Deadline::in_(std::time::Duration::from_secs(1))),
            log: Mutex::new(fs::File::create(dir.join("commands.log")).unwrap()),
            next_unit: AtomicU32::new(0),
            held: Mutex::new(None),
            reads: Default::default(),
            isolation: wilco_core::platform::can().sandbox,
        })
    }

    #[test]
    fn changing_the_mode_forgets_what_the_last_ask_decided() {
        let t = t();
        let mut o = opened(&t);
        let shop = live_shop(&o, &t.home);
        *shop.held.lock().unwrap() = Some(("run".into(), json!({"command": "ls"}), false));
        let mut j = job(true);
        j.shop = Some(shop.clone());
        o.job = Some(j);
        set_mode(&mut o, Mode::Everything).unwrap();
        assert!(shop.held.lock().unwrap().is_none());
        assert_eq!(*o.mode.lock().unwrap(), Mode::Everything);
        assert_eq!(o.project.recall().mode, Mode::Everything);
    }

    #[test]
    fn extend_moves_a_running_command_s_deadline() {
        let t = t();
        let mut o = opened(&t);
        let shop = live_shop(&o, &t.home);
        let mut j = job(true);
        j.shop = Some(shop.clone());
        j.command = true;
        o.job = Some(j);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(shop.deadline.passed());
        extend(&o).unwrap();
        assert!(!shop.deadline.passed());
    }

    #[test]
    fn the_view_says_how_long_a_running_command_has_left() {
        let t = t();
        let mut o = opened(&t);
        let shop = live_shop(&o, &t.home);
        let mut j = job(true);
        j.shop = Some(shop.clone());
        o.job = Some(j);
        let left = |o: &Open| job_view(o.job.as_ref().unwrap()).command_left;
        assert_eq!(left(&o), None, "no command runs");
        o.job.as_mut().unwrap().command = true;
        extend(&o).unwrap();
        assert!((590..=601).contains(&left(&o).unwrap()), "{:?}", left(&o));
    }

    #[test]
    fn stop_reaches_a_drafted_message() {
        let flag = drafting();
        crate::app::stop_answer(shared());
        assert!(flag.load(Ordering::SeqCst));
        done_drafting(&flag);
    }
}
