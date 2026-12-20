//! What the machine is doing right now, in one place: every model in the
//! engine, the voice, the drawing engine, downloads, and what is missing for
//! each job. The parts of the app report here as things change; the app turns
//! it into one picture, in plain words, and pushes it to the panel, the full
//! app and the bar. Nothing here polls: reporting wakes whoever waits.
use crate::catalog;
use crate::machine::MachineClass;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/* ---------- the engine's router, as it says it ---------- */

#[derive(Debug, Clone, PartialEq)]
pub enum ModelState {
    Unloaded,
    /// 0.0 to 1.0
    Loading(f32),
    Loaded,
    /// Idle for a while: the engine let go of its memory, it wakes when asked.
    Sleeping,
    /// It stopped while loading or running; the words say why.
    Failed(String),
}

/// What a model holds, in bytes, as the engine reports it when it is loaded.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Memory {
    pub gpu: u64,
    pub ram: u64,
}

fn state_from(s: &serde_json::Value) -> Option<ModelState> {
    let value = s["status"].as_str().or(s["value"].as_str())?;
    let code = s["exit_code"].as_i64().unwrap_or(0);
    let failed = s["failed"].as_bool() == Some(true) || code != 0;
    Some(match value {
        "loaded" => ModelState::Loaded,
        "loading" => ModelState::Loading(loading_progress(&s["progress"])),
        "sleeping" => ModelState::Sleeping,
        "unloaded" if failed => ModelState::Failed(format!("It stopped, exit code {code}.")),
        "unloaded" => ModelState::Unloaded,
        _ => return None,
    })
}

/// How far a load is, 0 to 1, over all its stages: the router counts each stage
/// (the model, then its picture or sound part) from 0 again.
pub fn loading_progress(p: &serde_json::Value) -> f32 {
    let value = p["value"].as_f64().unwrap_or(0.0) as f32;
    let stages = p["stages"].as_array().map_or(0, |s| s.len());
    let at = p["stages"]
        .as_array()
        .and_then(|s| s.iter().position(|x| x == &p["current"]));
    match at {
        Some(i) if stages > 1 => (i as f32 + value) / stages as f32,
        _ => value,
    }
}

/// Every model in the router's `/models` list, with its state.
pub fn parse_models(json: &str) -> Result<Vec<(String, ModelState)>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let data = v["data"]
        .as_array()
        .ok_or("The engine sent no model list.")?;
    Ok(data
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str()?.to_string();
            Some((id, state_from(&m["status"]).unwrap_or(ModelState::Unloaded)))
        })
        .collect())
}

/// One line of the router's `/models/sse`: the model, its new state, and its
/// memory when the engine says it (once, when it is first loaded).
pub fn parse_event(line: &str) -> Option<(String, ModelState, Option<Memory>)> {
    let v: serde_json::Value = serde_json::from_str(line.strip_prefix("data:")?.trim()).ok()?;
    let data = &v["data"];
    let memory = data["memory"]["devices"].as_array().map(|devices| {
        let mut m = Memory::default();
        for d in devices {
            let bytes: u64 = ["model", "context", "compute"]
                .iter()
                .filter_map(|k| d[k].as_u64())
                .sum();
            if d["kind"].as_str() == Some("host") {
                m.ram += bytes;
            } else {
                m.gpu += bytes;
            }
        }
        m
    });
    Some((v["model"].as_str()?.to_string(), state_from(data)?, memory))
}

/// The engine's own words for the last thing that went wrong, from its log:
/// `[35779] 0.00.107.949 E llama_model_load: error loading model: ...`.
pub fn last_error(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().collect();
    let end = lines.iter().rposition(|l| l.contains(" E "))?;
    // the first line of the last run of errors says what happened; the rest say it gave up
    let mut start = end;
    while start > 0 && lines[start - 1].contains(" E ") {
        start -= 1;
    }
    let text = lines[start].split_once(" E ")?.1.trim();
    // the part of the engine that said it, `srv    load_model: `, is not for people
    let text = match text.split_once("  ") {
        Some((part, rest)) if !part.contains(' ') => rest.trim(),
        _ => text,
    };
    let text = match text.split_once(": ") {
        Some((who, rest)) if !who.contains(' ') => rest,
        _ => text,
    };
    Some(text.trim().to_string())
}

/// The engine's words for what went wrong after byte `from` of its log (where it was when the load began).
pub fn last_error_after(log: &str, from: usize) -> Option<String> {
    last_error(log.get(from..)?)
}

/// Looks `id` up with `look` once: a miss is remembered, so it is not looked for again.
pub fn remembered(
    missed: &mut std::collections::HashSet<String>,
    id: &str,
    look: impl FnOnce() -> Option<u64>,
) -> Option<u64> {
    if missed.contains(id) {
        return None;
    }
    let got = look();
    if got.is_none() {
        missed.insert(id.to_string());
    }
    got
}

/// Writes `text` beside `path` and renames it over, so a reader never sees half of it.
pub fn write_whole(path: &std::path::Path, text: &str) {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/* ---------- what the parts of the app report ---------- */

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    pub state: Option<ModelState>,
    pub memory: Option<Memory>,
    /// Asked to unload, and not unloaded yet.
    pub unloading: bool,
    /// Loading again after it slept.
    pub waking: bool,
    pub since: Option<Instant>,
}

#[derive(Debug, Clone)]
pub struct Download {
    pub name: String,
    pub done: u64,
    pub total: u64,
    /// Where this run started, for its speed: a resumed download counts only what it fetches now.
    pub first: u64,
    pub started: Instant,
    /// When the last bytes came.
    pub moved: Instant,
    /// The command that stops it, when it can be stopped.
    pub stop: Option<&'static str>,
    /// Ended without finishing: when, and why.
    pub ended: Option<(Instant, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Voice {
    Starting,
    Ready,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Drawer {
    Starting,
    Drawing {
        done: u32,
        total: u32,
    },
    /// Started and waiting for the next picture.
    Idle,
}

/// The engine as a whole.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "text")]
pub enum Engine {
    /// Getting the engine ready; the text says what is happening.
    Starting(String),
    Ready,
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// Counts changes.
    pub gen: u64,
    pub models: BTreeMap<String, Model>,
    pub downloads: BTreeMap<String, Download>,
    pub voice: Option<Voice>,
    pub drawer: Option<Drawer>,
    /// The router's process, for the memory of models it started before we watched.
    pub engine_pid: Option<u32>,
}

pub struct Board {
    facts: Mutex<Facts>,
    changed: Condvar,
}

/// The one board of the running app.
pub fn board() -> &'static Board {
    static BOARD: OnceLock<Board> = OnceLock::new();
    BOARD.get_or_init(Board::new)
}

impl Board {
    pub fn new() -> Board {
        Board {
            facts: Mutex::new(Facts::default()),
            changed: Condvar::new(),
        }
    }

    /// Changes the facts and wakes whoever waits for them.
    pub fn report(&self, f: impl FnOnce(&mut Facts)) {
        let mut facts = self.facts.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut facts);
        facts.gen += 1;
        self.changed.notify_all();
    }

    /// Something outside the facts changed (the engine, the microphone): look again.
    pub fn poke(&self) {
        self.report(|_| {});
    }

    pub fn facts(&self) -> Facts {
        self.facts.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The facts once they changed after `seen`, or after `tick`; with no tick it waits for a change.
    pub fn wait(&self, seen: u64, tick: Option<Duration>) -> Facts {
        let facts = self.facts.lock().unwrap_or_else(|e| e.into_inner());
        let facts = match tick {
            Some(t) => {
                self.changed
                    .wait_timeout_while(facts, t, |f| f.gen == seen)
                    .unwrap_or_else(|e| e.into_inner())
                    .0
            }
            None => self
                .changed
                .wait_while(facts, |f| f.gen == seen)
                .unwrap_or_else(|e| e.into_inner()),
        };
        facts.clone()
    }

    /// A model's new state from the router.
    pub fn model(&self, id: &str, state: ModelState, memory: Option<Memory>) {
        self.report(|f| {
            let m = f.models.entry(id.to_string()).or_default();
            m.waking = matches!(state, ModelState::Loading(_))
                && (m.waking || m.state == Some(ModelState::Sleeping));
            if matches!(state, ModelState::Unloaded | ModelState::Failed(_)) {
                m.unloading = false;
                m.memory = None;
            }
            if memory.is_some() {
                m.memory = memory;
            }
            if m.state.as_ref() != Some(&state) {
                m.since = Some(Instant::now());
            }
            m.state = Some(state);
        });
    }

    /// The engine stopped: none of its models is running any more.
    pub fn engine_gone(&self) {
        self.report(|f| {
            f.models.clear();
            f.engine_pid = None;
        });
    }

    /// The router was asked to unload `id`.
    pub fn unloading(&self, id: &str) {
        self.report(|f| f.models.entry(id.to_string()).or_default().unloading = true);
    }
}

impl Default for Board {
    fn default() -> Self {
        Board::new()
    }
}

/// A download, on the board while it runs. Dropped when finished; `fail` leaves why.
pub struct Downloading {
    key: String,
    board: &'static Board,
    ended: bool,
}

impl Downloading {
    pub fn start(key: &str, name: &str, stop: Option<&'static str>) -> Downloading {
        Downloading::on(board(), key, name, stop)
    }

    pub fn on(
        board: &'static Board,
        key: &str,
        name: &str,
        stop: Option<&'static str>,
    ) -> Downloading {
        let now = Instant::now();
        board.report(|f| {
            f.downloads.insert(
                key.to_string(),
                Download {
                    name: name.to_string(),
                    done: 0,
                    total: 0,
                    first: u64::MAX,
                    started: now,
                    moved: now,
                    stop,
                    ended: None,
                },
            );
        });
        Downloading {
            key: key.to_string(),
            board,
            ended: false,
        }
    }

    /// Reports every whole megabyte, not every chunk.
    pub fn progress(&self, done: u64, total: u64) {
        let same = self
            .board
            .facts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .downloads
            .get(&self.key)
            .is_some_and(|d| d.done >> 20 == done >> 20 && d.total == total);
        if same {
            return;
        }
        self.board.report(|f| {
            if let Some(d) = f.downloads.get_mut(&self.key) {
                if d.first == u64::MAX {
                    (d.first, d.started) = (done, Instant::now());
                }
                (d.done, d.total, d.moved) = (done, total, Instant::now());
            }
        });
    }

    /// Ended without finishing: it stays on the board a while with the reason.
    pub fn fail(mut self, why: &str) {
        self.ended = true;
        self.board.report(|f| {
            if let Some(d) = f.downloads.get_mut(&self.key) {
                d.ended = Some((Instant::now(), why.to_string()));
            }
        });
    }
}

impl Drop for Downloading {
    fn drop(&mut self) {
        if !self.ended {
            self.board.report(|f| {
                f.downloads.remove(&self.key);
            });
        }
    }
}

/* ---------- the picture: what is running, in plain words ---------- */

/// What a button next to a running thing or a missing piece does.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Act {
    pub label: String,
    /// The app command it calls.
    pub cmd: &'static str,
    /// Its argument: the model or catalog id.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Thing {
    /// model, voice, draw, download, mic, speaking
    pub kind: &'static str,
    pub id: String,
    /// What it is, in plain words: the model's name, "The voice", "Downloading the drawing engine".
    pub name: String,
    /// Loading, Waking, Ready, Asleep, Unloading, Failed, Starting, Drawing,
    /// Downloading, Stalled, Stopped, On, Speaking
    pub state: &'static str,
    pub progress: Option<f32>,
    /// The state in a plain sentence.
    pub text: String,
    /// Bytes on the graphics card and in memory, when known.
    pub gpu: u64,
    pub ram: u64,
    pub act: Option<Act>,
}

/// The one line the footer and the bar say.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub state: String,
    pub detail: String,
    /// work: the machine is doing something; fail: something went wrong; rest
    pub level: &'static str,
    /// The whole line as one sentence, for the bar.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Missing {
    /// The job, as Roles words it.
    pub job: &'static str,
    pub text: String,
    pub fix: Option<Act>,
}

/// What the machine holds right now, in bytes (from /proc/meminfo and nvidia-smi).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct MachineMemory {
    pub ram_used: u64,
    pub ram_total: u64,
    /// None without a card nvidia-smi can read.
    pub gpu_used: Option<u64>,
    pub gpu_total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Now {
    pub engine: Engine,
    pub line: Line,
    pub running: Vec<Thing>,
    pub missing: Vec<Missing>,
    pub memory: Option<MachineMemory>,
    /// The jobs being done right now, for the Models board to light up.
    pub using: Vec<Using>,
}

/// A job (a role: talk, listen, voice...) being done right now, and what it is doing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Using {
    pub role: String,
    /// answering, listening, reading aloud
    pub doing: &'static str,
}

/// The jobs in use now: the model answering (by the first job that names it,
/// typed questions first), the microphone, and the voice.
pub fn using(seen: &Seen) -> Vec<Using> {
    const ASKED: &[&str] = &[
        "talk",
        "talk-spoken",
        "voice-to-voice",
        "quick",
        "talk-careful",
        "see",
    ];
    let mut out = vec![];
    if let Some(id) = seen.answering {
        if let Some(r) = ASKED
            .iter()
            .find(|r| seen.roles.get(**r).is_some_and(|m| m == id))
        {
            out.push(Using {
                role: r.to_string(),
                doing: "answering",
            });
        }
    }
    if seen.mic {
        out.push(Using {
            role: "listen".into(),
            doing: "listening",
        });
    }
    if seen.speaking {
        out.push(Using {
            role: "voice".into(),
            doing: "reading aloud",
        });
    }
    out
}

/// Everything the picture is made from, at one moment.
pub struct Seen<'a> {
    pub engine: &'a Engine,
    pub facts: &'a Facts,
    /// The microphone is recording.
    pub mic: bool,
    /// Words are being said out loud.
    pub speaking: bool,
    /// Role to model id, to say what a model is for.
    pub roles: &'a BTreeMap<String, String>,
    pub now: Instant,
    /// The model writing an answer right now.
    pub answering: Option<&'a str>,
}

/// How long a stopped download or a failed model stays in the picture.
pub const KEEP_ENDED: Duration = Duration::from_secs(60);
/// No bytes for this long and a download is stalled.
pub const STALLED: Duration = Duration::from_secs(15);

/// A model's name as the footer says it: `minicpm5-15b-a2.5b` is `minicpm5`.
pub fn short(id: &str) -> &str {
    id.split('-').next().filter(|s| !s.is_empty()).unwrap_or(id)
}

/// Bytes as people say them: `310 MB`, `8.7 GB`.
pub fn size(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.1} GB", b as f64 / (1u64 << 30) as f64)
    } else {
        format!("{} MB", (b + (1 << 19)) >> 20)
    }
}

/// `310/650 MB`, `3.1/8.7 GB`.
fn of(done: u64, total: u64) -> String {
    if total >= 1 << 30 {
        let g = |b: u64| b as f64 / (1u64 << 30) as f64;
        format!("{:.1}/{:.1} GB", g(done), g(total))
    } else {
        format!("{}/{} MB", done >> 20, total >> 20)
    }
}

/// Time left in plain words: `40 s`, `2 min`, `1 h 5 min`.
pub fn time_left(secs: u64) -> String {
    match secs {
        0..60 => format!("{} s", secs.max(1)),
        60..3600 => format!("{} min", (secs + 30) / 60),
        _ => format!("{} h {} min", secs / 3600, (secs % 3600 + 30) / 60),
    }
}

/// Speed in bytes a second and time left, once a few seconds of this run say it.
fn pace(d: &Download, now: Instant) -> Option<(u64, u64)> {
    let secs = now.duration_since(d.started).as_secs_f64();
    let got = d.done.saturating_sub(d.first.min(d.done));
    if secs < 2.0 || got == 0 || d.total == 0 {
        return None;
    }
    let rate = got as f64 / secs;
    Some((
        rate as u64,
        (d.total.saturating_sub(d.done) as f64 / rate) as u64,
    ))
}

/// What a model is for, as Roles words it, when it has a job.
fn job_of(id: &str, roles: &BTreeMap<String, String>) -> Option<&'static str> {
    const ORDER: &[(&str, &str)] = &[
        ("talk", "answers what you type"),
        ("talk-spoken", "answers when you talk"),
        ("quick", "quick answers"),
        ("talk-careful", "careful answers"),
        ("see", "reads pictures"),
        ("listen", "writes down speech"),
    ];
    ORDER
        .iter()
        .find(|(r, _)| roles.get(*r).is_some_and(|m| m == id))
        .map(|(_, w)| *w)
}

fn memory_words(gpu: u64, ram: u64) -> String {
    match (gpu, ram) {
        (0, 0) => String::new(),
        (0, r) => format!("{} in memory", size(r)),
        (g, 0) => format!("{} on the graphics card", size(g)),
        (g, r) => format!("{} on the graphics card, {} in memory", size(g), size(r)),
    }
}

/// Everything running, and the one line that says what the machine is doing.
pub fn picture(seen: &Seen) -> (Line, Vec<Thing>) {
    let f = seen.facts;
    let mut running = vec![];
    let act = |label: &str, cmd: &'static str, id: &str| {
        Some(Act {
            label: label.into(),
            cmd,
            id: id.into(),
        })
    };

    for (key, d) in &f.downloads {
        if d.ended
            .as_ref()
            .is_some_and(|(t, _)| seen.now.duration_since(*t) > KEEP_ENDED)
        {
            continue;
        }
        let stalled = d.ended.is_none() && seen.now.duration_since(d.moved) > STALLED;
        let (state, text) = match &d.ended {
            Some((_, why)) if why == "Stopped." => (
                "Stopped",
                "Stopped. It carries on from where it stopped.".to_string(),
            ),
            Some((_, why)) => ("Failed", why.clone()),
            None if d.total == 0 => ("Downloading", "Starting".to_string()),
            None if stalled => (
                "Stalled",
                format!(
                    "{}, nothing came for {}",
                    of(d.done, d.total),
                    time_left(seen.now.duration_since(d.moved).as_secs())
                ),
            ),
            None => {
                let mut t = of(d.done, d.total);
                if let Some((rate, left)) = pace(d, seen.now) {
                    t = format!("{t}, {}/s, {} left", size(rate), time_left(left));
                }
                ("Downloading", t)
            }
        };
        running.push(Thing {
            kind: "download",
            id: key.clone(),
            name: d.name.clone(),
            state,
            progress: (d.total > 0).then(|| d.done as f32 / d.total as f32),
            text,
            gpu: 0,
            ram: 0,
            act: if d.ended.is_none() {
                d.stop.and_then(|cmd| act("Stop", cmd, key))
            } else {
                None
            },
        });
    }

    for (id, m) in &f.models {
        let Some(st) = &m.state else { continue };
        let old = m
            .since
            .is_some_and(|t| seen.now.duration_since(t) > KEEP_ENDED);
        let (gpu, ram) = m.memory.map_or((0, 0), |x| (x.gpu, x.ram));
        let (state, text, button) = match st {
            ModelState::Unloaded if m.unloading => {
                ("Unloading", "Leaving memory".to_string(), None)
            }
            ModelState::Unloaded => continue,
            ModelState::Failed(_) if old => continue,
            ModelState::Failed(why) => (
                "Failed",
                format!("Could not load. {why}"),
                act("Try again", "load", id),
            ),
            _ if m.unloading => ("Unloading", "Leaving memory".to_string(), None),
            ModelState::Loading(p) => (
                if m.waking { "Waking" } else { "Loading" },
                format!(
                    "{}, {}%",
                    if m.waking { "Waking up" } else { "Loading" },
                    (p * 100.0).round()
                ),
                act("Unload", "unload", id),
            ),
            ModelState::Loaded => {
                let mem = memory_words(gpu, ram);
                let text = if mem.is_empty() {
                    "Ready".to_string()
                } else {
                    format!("Ready, {mem}")
                };
                ("Ready", text, act("Unload", "unload", id))
            }
            ModelState::Sleeping => (
                "Asleep",
                "Asleep, its memory let go; it wakes when asked".to_string(),
                act("Unload", "unload", id),
            ),
        };
        // unloading the model writing an answer would cut the answer off without a word
        let (text, button) = if seen.answering == Some(id.as_str()) && button.is_some() {
            (
                format!("{text}. Answering now: Unload comes back when the answer ends"),
                None,
            )
        } else {
            (text, button)
        };
        let name = match job_of(id, seen.roles) {
            Some(job) => format!("{id}, {job}"),
            None => id.clone(),
        };
        running.push(Thing {
            kind: "model",
            id: id.clone(),
            name,
            state,
            progress: match st {
                ModelState::Loading(p) => Some(*p),
                _ => None,
            },
            text,
            gpu: if state == "Ready" { gpu } else { 0 },
            ram: if state == "Ready" { ram } else { 0 },
            act: button,
        });
    }

    match &f.voice {
        Some(Voice::Starting) => running.push(Thing {
            act: act("Unload", "stop_voice", "voice"),
            ..thing(
                "voice",
                "The voice",
                "Starting",
                "Starting, on the processor",
            )
        }),
        Some(Voice::Ready) => running.push(Thing {
            act: act("Unload", "stop_voice", "voice"),
            ..thing(
                "voice",
                "The voice",
                "Ready",
                "Ready on the processor; it stops after five quiet minutes",
            )
        }),
        None => {}
    }
    match &f.drawer {
        Some(Drawer::Starting) => running.push(thing(
            "draw",
            "The drawing engine",
            "Starting",
            "Starting, on the graphics card",
        )),
        Some(Drawer::Drawing { done, total }) => running.push(Thing {
            progress: (*total > 0).then(|| *done as f32 / *total as f32),
            act: act("Stop", "stop_draw", "draw"),
            ..thing(
                "draw",
                "The drawing engine",
                "Drawing",
                &format!("Drawing, step {done} of {total}"),
            )
        }),
        Some(Drawer::Idle) => running.push(thing(
            "draw",
            "The drawing engine",
            "Ready",
            "Ready; it stops after five quiet minutes",
        )),
        None => {}
    }
    if seen.mic {
        running.push(thing("mic", "The microphone", "On", "Recording"));
    }
    if seen.speaking {
        running.push(Thing {
            act: act("Stop", "stop_speaking", "speaking"),
            ..thing("speaking", "Speaking", "Speaking", "Saying words out loud")
        });
    }

    (line(seen, &running), running)
}

fn thing(kind: &'static str, name: &str, state: &'static str, text: &str) -> Thing {
    Thing {
        kind,
        id: kind.to_string(),
        name: name.into(),
        state,
        progress: None,
        text: text.into(),
        gpu: 0,
        ram: 0,
        act: None,
    }
}

fn say(state: &str, detail: &str, level: &'static str) -> Line {
    let text = if detail.is_empty() {
        state.to_string()
    } else if level == "work" {
        format!("{state} {detail}")
    } else {
        format!("{state}: {detail}")
    };
    Line {
        state: state.into(),
        detail: detail.into(),
        level,
        text,
    }
}

/// The one line: the most important thing the machine is doing.
fn line(seen: &Seen, running: &[Thing]) -> Line {
    match seen.engine {
        Engine::Starting(t) if t == "Getting ready" => return say(t, "", "work"),
        Engine::Starting(t) => return say("Getting ready", t, "work"),
        // the bar and the tray get one line; the whole reason stays on the panel
        Engine::Failed(t) => return say("Could not start", t.lines().next().unwrap_or(""), "fail"),
        Engine::Ready => {}
    }
    let first =
        |kind: &str, state: &str| running.iter().find(|t| t.kind == kind && t.state == state);
    let pct = |t: &Thing| format!("{}%", (t.progress.unwrap_or(0.0) * 100.0).round());
    let download = |t: &Thing| {
        let left = t
            .text
            .split(", ")
            .filter(|p| p.ends_with(" left"))
            .map(|p| p.trim_end_matches(" left"));
        let mut s = format!(
            "{} {}",
            t.name
                .trim_start_matches("Downloading ")
                .trim_start_matches("the "),
            t.text.split(", ").next().unwrap_or("")
        );
        if let Some(l) = left.last() {
            s = format!("{s} · {l}");
        }
        s
    };
    if let Some(t) = first("download", "Downloading") {
        return say("Downloading", &download(t), "work");
    }
    if let Some(t) = first("download", "Stalled") {
        return say(
            "Download stalled",
            &format!("{}, {}", t.name, t.text),
            "fail",
        );
    }
    if let Some(t) = first("model", "Loading") {
        return say("Loading", &format!("{} · {}", short(&t.id), pct(t)), "work");
    }
    if let Some(t) = first("model", "Waking") {
        return say("Waking", &format!("{} · {}", short(&t.id), pct(t)), "work");
    }
    if let Some(t) = first("model", "Unloading") {
        return say("Unloading", short(&t.id), "work");
    }
    if first("voice", "Starting").is_some() {
        return say("Voice starting", "", "work");
    }
    if first("draw", "Starting").is_some() {
        return say("Drawing engine starting", "", "work");
    }
    if let Some(t) = first("draw", "Drawing") {
        return say("Drawing", t.text.trim_start_matches("Drawing, "), "work");
    }
    if seen.mic {
        return say("Listening", "the microphone is on", "work");
    }
    if seen.speaking {
        return say("Speaking", "", "work");
    }
    if let Some(t) = first("model", "Failed") {
        return say("Could not load", short(&t.id), "fail");
    }
    if let Some(t) = first("download", "Failed") {
        return say("Not downloaded", &t.text, "fail");
    }
    let ready: Vec<&str> = running
        .iter()
        .filter(|t| t.kind == "model" && t.state == "Ready")
        .map(|t| short(&t.id))
        .collect();
    let detail = match ready.as_slice() {
        [] => "nothing in memory".to_string(),
        ids => format!("{} in memory", ids.join(" and ")),
    };
    let mut l = say("Ready", &detail, "rest");
    l.text = format!("Ready, {detail}");
    l
}

/* ---------- what is missing for each job ---------- */

/// What this computer has for each job.
#[derive(Debug, Clone, Copy, Default)]
pub struct Have {
    pub talk: bool,
    pub see: bool,
    pub listen: bool,
    pub voice: bool,
    pub draw_model: bool,
    pub draw_engine: bool,
    /// A graphics card that can draw.
    pub card: bool,
}

/// The catalog model recommended here for `role`, as the button that gets it.
fn get(role: &str, class: MachineClass) -> Option<Act> {
    let e = catalog::starter(class)
        .into_iter()
        .find(|e| e.roles.iter().any(|r| r == role))?;
    let bytes = e.files.iter().map(|f| f.size).sum();
    Some(Act {
        label: format!("Get {}, {}", e.name, size(bytes)),
        cmd: "get_model",
        id: e.id.clone(),
    })
}

/// Each job with nothing to do it, and the one thing that fixes it.
/// `no_draw`: the platform's line when it cannot draw, which is then the whole Draw row.
pub fn missing(h: &Have, class: MachineClass, no_draw: Option<&str>) -> Vec<Missing> {
    let mut out = vec![];
    let mut need = |has: bool, job: &'static str, text: &str, fix: Option<Act>| {
        if !has {
            let none = fix.is_none();
            out.push(Missing {
                job,
                text: if none {
                    format!("{text} None in the catalog suits this computer.")
                } else {
                    text.to_string()
                },
                fix,
            });
        }
    };
    need(
        h.talk,
        "Answers what you type",
        "No model to answer with.",
        get("quick", class).or_else(|| get("talk", class)),
    );
    need(
        h.see,
        "Reads pictures",
        "No model that reads pictures.",
        get("see", class),
    );
    need(
        h.listen,
        "Writes down speech",
        "No model that writes down speech.",
        get("listen", class),
    );
    need(
        h.voice,
        "Reads aloud",
        "No voice yet. Kokoro is fetched the first time something is read aloud.",
        get("speak", class),
    );
    if let Some(line) = no_draw {
        out.push(Missing {
            job: "Draws pictures",
            text: line.into(),
            fix: None,
        });
    } else if !h.card {
        out.push(Missing {
            job: "Draws pictures",
            text: "Drawing needs a graphics card.".into(),
            fix: None,
        });
    } else if !h.draw_model {
        need(
            false,
            "Draws pictures",
            "No drawing model.",
            get("draw", class),
        );
    } else if !h.draw_engine {
        out.push(Missing {
            job: "Draws pictures",
            text: "The drawing engine is not downloaded yet. It comes the first time you draw."
                .into(),
            fix: Some(Act {
                label: "Get the drawing engine".into(),
                cmd: "get_draw_engine",
                id: String::new(),
            }),
        });
    }
    out
}

/* ---------- the machine's memory ---------- */

/// (total, available) bytes from /proc/meminfo.
pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let kb = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
            .map_or(0, |k| k * 1024)
    };
    (kb("MemTotal:"), kb("MemAvailable:"))
}

/// (used, total) bytes of the fullest card, from
/// `nvidia-smi --query-gpu=memory.used,memory.total --format=csv,noheader,nounits`.
pub fn parse_gpu_memory(csv: &str) -> Option<(u64, u64)> {
    csv.lines()
        .filter_map(|l| {
            let mut it = l.split(',').map(|x| x.trim().parse::<u64>().ok());
            Some((it.next()?? << 20, it.next()?? << 20))
        })
        .max_by_key(|(_, total)| *total)
}

/// The memory used and free right now. Only reads: /proc/meminfo, and nvidia-smi when there is one.
pub fn machine_memory() -> MachineMemory {
    let (ram_total, avail) =
        parse_meminfo(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default());
    let gpu = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| parse_gpu_memory(&String::from_utf8_lossy(&o.stdout)));
    MachineMemory {
        ram_used: ram_total.saturating_sub(avail),
        ram_total,
        gpu_used: gpu.map(|g| g.0),
        gpu_total: gpu.map(|g| g.1),
    }
}

/// The memory a model's own process holds (its resident set), for a model
/// loaded before we watched: the router's child that serves `id`.
pub fn process_ram(router: u32, id: &str) -> Option<u64> {
    let dirs = std::fs::read_dir("/proc").ok()?;
    for d in dirs.flatten() {
        let Some(pid) = d.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let ppid = stat
            .rsplit_once(") ")
            .and_then(|(_, rest)| rest.split(' ').nth(1))
            .and_then(|p| p.parse::<u32>().ok());
        if ppid != Some(router) {
            continue;
        }
        let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let args: Vec<&[u8]> = cmd.split(|b| *b == 0).collect();
        let serves = args
            .windows(2)
            .any(|w| w[0] == b"--alias" && w[1] == id.as_bytes());
        if serves {
            let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
            return status
                .lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
                .map(|kb| kb * 1024);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // the real router's words (llama.cpp b13265), trimmed
    const LIST: &str = r#"{"data":[
      {"id":"lfm3","status":{"value":"loaded","args":["x"]}},
      {"id":"bad","status":{"value":"unloaded","exit_code":1,"failed":true}},
      {"id":"minicpm5-15b-a2.5b","status":{"value":"loading","progress":{"value":0.42}}},
      {"id":"qwen3.6-35b-a3b","status":{"value":"sleeping"}},
      {"id":"cohere","status":{"value":"unloaded"}}],"object":"list"}"#;

    #[test]
    fn reads_every_state_the_router_lists() {
        let m = parse_models(LIST).unwrap();
        assert_eq!(
            m,
            vec![
                ("lfm3".into(), ModelState::Loaded),
                (
                    "bad".into(),
                    ModelState::Failed("It stopped, exit code 1.".into())
                ),
                ("minicpm5-15b-a2.5b".into(), ModelState::Loading(0.42)),
                ("qwen3.6-35b-a3b".into(), ModelState::Sleeping),
                ("cohere".into(), ModelState::Unloaded),
            ]
        );
        assert!(parse_models("nope").is_err());
    }

    #[test]
    fn reads_router_events_with_their_memory() {
        let loaded = r#"data: {"model":"lfm3","event":"status_change","data":{"status":"loaded","memory":{"n_ctx":262144,"devices":[{"kind":"host","name":"Host","model":1000,"context":200,"compute":30},{"kind":"gpu","name":"CUDA0","model":5000,"context":600,"compute":70}]}}}"#;
        assert_eq!(
            parse_event(loaded),
            Some((
                "lfm3".into(),
                ModelState::Loaded,
                Some(Memory {
                    gpu: 5670,
                    ram: 1230
                })
            ))
        );
        let loading = r#"data: {"model":"m","event":"status_change","data":{"status":"loading","progress":{"stages":["text_model"],"current":"text_model","value":0.5}}}"#;
        assert_eq!(
            parse_event(loading),
            Some(("m".into(), ModelState::Loading(0.5), None))
        );
        let slept = r#"data: {"model":"m","event":"status_change","data":{"status":"sleeping"}}"#;
        assert_eq!(parse_event(slept).unwrap().1, ModelState::Sleeping);
        let died = r#"data: {"model":"bad","event":"status_change","data":{"status":"unloaded","exit_code":1}}"#;
        assert!(matches!(
            parse_event(died).unwrap().1,
            ModelState::Failed(_)
        ));
        let fine = r#"data: {"model":"m","event":"status_change","data":{"status":"unloaded","exit_code":0}}"#;
        assert_eq!(parse_event(fine).unwrap().1, ModelState::Unloaded);
        assert_eq!(parse_event(": keepalive"), None);
    }

    #[test]
    fn a_model_killed_without_an_error_of_its_own_does_not_take_an_old_one() {
        let old = "[1] 0.00.1 E srv  load_model: failed to load model, '/m/other.gguf'\n";
        let log = format!("{old}[1] 0.00.2 I srv  loading m\n[1] 0.00.3 I srv  child exited\n");
        assert_eq!(last_error_after(&log, old.len()), None);
        let log = format!("{log}[2] 0.00.4 E srv  load_model: out of memory\n");
        assert_eq!(last_error_after(&log, old.len()).unwrap(), "out of memory");
        assert_eq!(
            last_error_after(&log, log.len() + 10),
            None,
            "a log started again"
        );
    }

    #[test]
    fn the_model_answering_now_offers_no_unload_and_says_why() {
        let roles = BTreeMap::new();
        let b = Board::new();
        b.model("m", ModelState::Loaded, None);
        b.model("other", ModelState::Loaded, None);
        let f = b.facts();
        let mut s = seen(&f, &roles, Instant::now());
        s.answering = Some("m");
        let (_, r) = picture(&s);
        let m = r.iter().find(|t| t.id == "m").unwrap();
        assert_eq!(m.act, None);
        assert!(m.text.contains("Answering now"), "{}", m.text);
        assert_eq!(
            r.iter()
                .find(|t| t.id == "other")
                .unwrap()
                .act
                .as_ref()
                .unwrap()
                .cmd,
            "unload"
        );
    }

    #[test]
    fn a_dead_engine_leaves_nothing_behind_on_the_board() {
        let b = Board::new();
        b.model("m", ModelState::Loaded, None);
        b.report(|f| f.engine_pid = Some(7));
        b.engine_gone();
        let f = b.facts();
        assert!(f.models.is_empty() && f.engine_pid.is_none());
    }

    #[test]
    fn the_bar_gets_the_first_line_of_a_failed_start_only() {
        let f = Facts::default();
        let roles = BTreeMap::new();
        let mut s = seen(&f, &roles, Instant::now());
        let failed =
            Engine::Failed("The engine stopped. Last lines of its log:\n/home/me/x\nboom".into());
        s.engine = &failed;
        let l = picture(&s).0;
        assert_eq!(
            l.text,
            "Could not start: The engine stopped. Last lines of its log:"
        );
        assert!(!l.detail.contains('\n'));
    }

    #[test]
    fn a_model_not_found_among_the_processes_is_not_looked_for_again() {
        let mut missed = std::collections::HashSet::new();
        let mut looked = 0;
        for _ in 0..3 {
            let got = remembered(&mut missed, "m", || {
                looked += 1;
                None
            });
            assert_eq!(got, None);
        }
        assert_eq!(looked, 1);
        assert_eq!(remembered(&mut missed, "n", || Some(5)), Some(5));
    }

    #[test]
    fn the_bar_file_is_replaced_whole_never_written_in_place() {
        use std::os::unix::fs::MetadataExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("line");
        write_whole(&p, "Loading");
        let before = std::fs::metadata(&p).unwrap().ino();
        write_whole(&p, "Ready");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "Ready");
        assert_ne!(
            std::fs::metadata(&p).unwrap().ino(),
            before,
            "a reader never sees it half written"
        );
        assert_eq!(
            std::fs::read_dir(d.path()).unwrap().count(),
            1,
            "no temporary file left"
        );
    }

    #[test]
    fn loading_in_stages_counts_the_whole_way_once() {
        let ev = |cur: &str, v: f32| {
            format!(
                r#"data: {{"model":"m","event":"status_change","data":{{"status":"loading","progress":{{"stages":["text_model","mmproj"],"current":"{cur}","value":{v}}}}}}}"#
            )
        };
        assert_eq!(
            parse_event(&ev("text_model", 0.9)).unwrap().1,
            ModelState::Loading(0.45)
        );
        assert_eq!(
            parse_event(&ev("mmproj", 0.0)).unwrap().1,
            ModelState::Loading(0.5)
        );
        assert_eq!(
            parse_event(&ev("mmproj", 1.0)).unwrap().1,
            ModelState::Loading(1.0)
        );
    }

    #[test]
    fn a_starting_engine_does_not_say_the_same_words_twice() {
        let f = Facts::default();
        let roles = BTreeMap::new();
        let mut s = seen(&f, &roles, Instant::now());
        let starting = Engine::Starting("Getting ready".into());
        s.engine = &starting;
        let l = picture(&s).0;
        assert_eq!((l.detail.as_str(), l.text.as_str()), ("", "Getting ready"));
    }

    #[test]
    fn the_engine_log_says_why_a_model_failed() {
        let log = "[1] 0.00.1 I srv  ok\n\
            [43587] 0.00.107.949 E llama_model_load: error loading model: failed to load model from /m/bad.gguf\n\
            [43587] 0.00.107.952 E cmn  common_init_: failed to load model '/m/bad.gguf'\n\
            [43587] 0.00.108.907 E srv  server_run_i: exiting due to model loading error\n\
            [1] 0.00.2 I srv  child exited";
        assert_eq!(
            last_error(log).unwrap(),
            "error loading model: failed to load model from /m/bad.gguf"
        );
        assert_eq!(last_error("all fine\n"), None);
    }

    fn seen<'a>(f: &'a Facts, roles: &'a BTreeMap<String, String>, now: Instant) -> Seen<'a> {
        Seen {
            engine: &Engine::Ready,
            facts: f,
            mic: false,
            speaking: false,
            roles,
            now,
            answering: None,
        }
    }

    #[test]
    fn the_job_in_use_is_the_one_answering_listening_or_reading_aloud() {
        let f = Facts::default();
        let roles = BTreeMap::from([
            ("talk".to_string(), "m".to_string()),
            ("quick".to_string(), "m".to_string()),
            ("talk-spoken".to_string(), "s".to_string()),
            ("voice-to-voice".to_string(), "v".to_string()),
        ]);
        let now = Instant::now();
        let at = |answering, mic, speaking| {
            using(&Seen {
                answering,
                mic,
                speaking,
                ..seen(&f, &roles, now)
            })
        };
        let u = |role: &str, doing: &'static str| Using {
            role: role.into(),
            doing,
        };
        assert_eq!(at(None, false, false), vec![]);
        // two jobs on one model: the one asked is the typed one
        assert_eq!(at(Some("m"), false, false), vec![u("talk", "answering")]);
        assert_eq!(
            at(Some("s"), false, false),
            vec![u("talk-spoken", "answering")]
        );
        assert_eq!(
            at(Some("v"), false, false),
            vec![u("voice-to-voice", "answering")]
        );
        assert_eq!(
            at(Some("m"), true, true),
            vec![
                u("talk", "answering"),
                u("listen", "listening"),
                u("voice", "reading aloud")
            ]
        );
        // a model no job names: nothing to light up
        assert_eq!(at(Some("other"), false, false), vec![]);
    }

    fn board_with(f: impl FnOnce(&Board)) -> Facts {
        let b = Board::new();
        f(&b);
        b.facts()
    }

    #[test]
    fn a_model_goes_loading_ready_asleep_unloading_gone() {
        let roles = BTreeMap::from([("talk".to_string(), "minicpm5-15b-a2.5b".to_string())]);
        let id = "minicpm5-15b-a2.5b";
        let b = Board::new();
        let look = |b: &Board| {
            let f = b.facts();
            picture(&seen(&f, &roles, Instant::now()))
        };
        b.model(id, ModelState::Loading(0.42), None);
        let (l, r) = look(&b);
        assert_eq!(
            (l.state.as_str(), l.detail.as_str(), l.level),
            ("Loading", "minicpm5 · 42%", "work")
        );
        assert_eq!(l.text, "Loading minicpm5 · 42%");
        assert_eq!(r[0].name, "minicpm5-15b-a2.5b, answers what you type");
        assert_eq!((r[0].state, r[0].progress), ("Loading", Some(0.42)));
        assert_eq!(r[0].act.as_ref().unwrap().cmd, "unload");

        b.model(
            id,
            ModelState::Loaded,
            Some(Memory {
                gpu: 3 << 30,
                ram: 300 << 20,
            }),
        );
        let (l, r) = look(&b);
        assert_eq!(
            (l.state.as_str(), l.level, l.text.as_str()),
            ("Ready", "rest", "Ready, minicpm5 in memory")
        );
        assert_eq!(
            r[0].text,
            "Ready, 3.0 GB on the graphics card, 300 MB in memory"
        );
        assert_eq!((r[0].gpu, r[0].ram), (3 << 30, 300 << 20));

        b.model(id, ModelState::Sleeping, None);
        assert_eq!(look(&b).1[0].state, "Asleep");
        b.model(id, ModelState::Loading(0.0), None);
        assert_eq!(look(&b).0.state, "Waking");
        b.model(id, ModelState::Loaded, None);
        assert_eq!(
            look(&b).1[0].gpu,
            3 << 30,
            "memory kept from the first load"
        );

        b.unloading(id);
        let (l, r) = look(&b);
        assert_eq!(
            (l.state.as_str(), l.detail.as_str()),
            ("Unloading", "minicpm5")
        );
        assert_eq!((r[0].state, r[0].act.clone()), ("Unloading", None));
        b.model(id, ModelState::Unloaded, None);
        let (l, r) = look(&b);
        assert!(r.is_empty(), "{r:?}");
        assert_eq!(l.text, "Ready, nothing in memory");
    }

    #[test]
    fn a_failed_model_says_why_and_offers_another_try_for_a_while() {
        let roles = BTreeMap::new();
        let f = board_with(|b| {
            b.model(
                "bad",
                ModelState::Failed("It stopped, exit code 1. The engine said: no such file".into()),
                None,
            )
        });
        let (l, r) = picture(&seen(&f, &roles, Instant::now()));
        assert_eq!(
            (l.state.as_str(), l.detail.as_str(), l.level),
            ("Could not load", "bad", "fail")
        );
        assert!(r[0].text.contains("no such file"), "{}", r[0].text);
        assert_eq!(r[0].act.as_ref().unwrap().label, "Try again");
        let later = Instant::now() + KEEP_ENDED + Duration::from_secs(1);
        assert!(picture(&seen(&f, &roles, later)).1.is_empty());
    }

    fn fake_download(done: u64, total: u64, secs_ago: u64, moved_ago: u64) -> Facts {
        let now = Instant::now();
        let mut f = Facts::default();
        f.downloads.insert(
            "draw-engine".into(),
            Download {
                name: "Downloading the drawing engine".into(),
                done,
                total,
                first: 0,
                started: now - Duration::from_secs(secs_ago),
                moved: now - Duration::from_secs(moved_ago),
                stop: Some("stop_download"),
                ended: None,
            },
        );
        f
    }

    #[test]
    fn a_download_says_bytes_speed_and_time_left() {
        let roles = BTreeMap::new();
        let f = fake_download(310 << 20, 650 << 20, 31, 0);
        let (l, r) = picture(&seen(&f, &roles, Instant::now()));
        assert_eq!(r[0].text, "310/650 MB, 10 MB/s, 34 s left");
        assert_eq!(r[0].act.as_ref().unwrap().cmd, "stop_download");
        assert_eq!(l.text, "Downloading drawing engine 310/650 MB · 34 s");
        let big = fake_download(3 << 30, 9 << 30, 600, 0);
        let (l, _) = picture(&seen(&big, &roles, Instant::now()));
        assert_eq!(l.detail, "drawing engine 3.0/9.0 GB · 20 min");
    }

    #[test]
    fn a_download_with_no_bytes_for_a_while_is_stalled() {
        let roles = BTreeMap::new();
        let f = fake_download(310 << 20, 650 << 20, 60, 40);
        let (l, r) = picture(&seen(&f, &roles, Instant::now()));
        assert_eq!(r[0].state, "Stalled");
        assert_eq!(r[0].text, "310/650 MB, nothing came for 40 s");
        assert_eq!((l.state.as_str(), l.level), ("Download stalled", "fail"));
    }

    #[test]
    fn a_download_reports_whole_megabytes_and_leaves_when_done_or_says_why_it_stopped() {
        static B: OnceLock<Board> = OnceLock::new();
        let b = B.get_or_init(Board::new);
        let d = Downloading::on(b, "voice", "Downloading the voice", None);
        let gen = b.facts().gen;
        d.progress(5 << 20, 100 << 20);
        d.progress((5 << 20) + 10, 100 << 20);
        assert_eq!(
            b.facts().gen,
            gen + 1,
            "the same megabyte is not reported again"
        );
        assert_eq!(b.facts().downloads["voice"].done, 5 << 20);
        drop(d);
        assert!(b.facts().downloads.is_empty());
        let d = Downloading::on(b, "models", "Downloading LFM3", Some("stop_download"));
        d.fail("Stopped.");
        let f = b.facts();
        let (_, r) = picture(&seen(&f, &BTreeMap::new(), Instant::now()));
        assert_eq!((r[0].state, r[0].act.clone()), ("Stopped", None));
        assert!(r[0].text.contains("carries on"));
    }

    #[test]
    fn the_engine_starting_or_failing_comes_first() {
        let f = fake_download(1 << 20, 2 << 20, 1, 0);
        let roles = BTreeMap::new();
        let mut s = seen(&f, &roles, Instant::now());
        let starting = Engine::Starting("Starting the engine".into());
        s.engine = &starting;
        assert_eq!(picture(&s).0.text, "Getting ready Starting the engine");
        let failed = Engine::Failed("No models found".into());
        s.engine = &failed;
        let l = picture(&s).0;
        assert_eq!(
            (l.level, l.text.as_str()),
            ("fail", "Could not start: No models found")
        );
    }

    #[test]
    fn voice_drawing_mic_and_speaking_are_in_the_picture() {
        let roles = BTreeMap::new();
        let mut f = Facts {
            voice: Some(Voice::Starting),
            ..Default::default()
        };
        assert_eq!(
            picture(&seen(&f, &roles, Instant::now())).0.state,
            "Voice starting"
        );
        f.voice = Some(Voice::Ready);
        f.drawer = Some(Drawer::Drawing { done: 3, total: 8 });
        let (l, r) = picture(&seen(&f, &roles, Instant::now()));
        assert_eq!(l.text, "Drawing step 3 of 8");
        let draw = r.iter().find(|t| t.kind == "draw").unwrap();
        assert_eq!(draw.act.as_ref().unwrap().cmd, "stop_draw");
        let voice = r.iter().find(|t| t.kind == "voice").unwrap();
        assert_eq!(voice.state, "Ready");
        assert_eq!(voice.act.as_ref().unwrap().cmd, "stop_voice");
        f.drawer = Some(Drawer::Idle);
        let mut s = seen(&f, &roles, Instant::now());
        s.mic = true;
        s.speaking = true;
        let (l, r) = picture(&s);
        assert_eq!(l.text, "Listening the microphone is on");
        assert!(r.iter().any(|t| t.kind == "mic"));
        assert_eq!(
            r.iter()
                .find(|t| t.kind == "speaking")
                .unwrap()
                .act
                .as_ref()
                .unwrap()
                .cmd,
            "stop_speaking"
        );
        s.mic = false;
        assert_eq!(picture(&s).0.state, "Speaking");
    }

    #[test]
    fn missing_pieces_come_with_the_one_thing_that_fixes_them() {
        let none = missing(
            &Have {
                card: true,
                ..Default::default()
            },
            MachineClass::Gpu4,
            None,
        );
        let jobs: Vec<_> = none.iter().map(|m| m.job).collect();
        assert_eq!(
            jobs,
            [
                "Answers what you type",
                "Reads pictures",
                "Writes down speech",
                "Reads aloud",
                "Draws pictures"
            ]
        );
        assert_eq!(none[0].fix.as_ref().unwrap().id, "lfm3-1.7b");
        assert!(
            none[0].fix.as_ref().unwrap().label.starts_with("Get LFM3"),
            "{:?}",
            none[0].fix
        );
        assert_eq!(none[4].fix.as_ref().unwrap().id, "flux3-image-klein");
        assert_eq!(none[3].fix.as_ref().unwrap().cmd, "get_model");

        let all = Have {
            talk: true,
            see: true,
            listen: true,
            voice: true,
            draw_model: true,
            draw_engine: true,
            card: true,
        };
        assert!(missing(&all, MachineClass::Gpu4, None).is_empty());
        let engine = missing(
            &Have {
                draw_engine: false,
                ..all
            },
            MachineClass::Gpu4,
            None,
        );
        assert_eq!(engine[0].fix.as_ref().unwrap().cmd, "get_draw_engine");
        let no_card = missing(&Have { card: false, ..all }, MachineClass::Cpu8, None);
        assert_eq!(
            (no_card[0].text.as_str(), no_card[0].fix.clone()),
            ("Drawing needs a graphics card.", None)
        );
        // nothing in the catalog reads pictures on a small computer without a card
        let small = missing(&Have { see: false, ..all }, MachineClass::Cpu8, None);
        assert!(small[0].fix.is_none() && small[0].text.contains("None in the catalog"));
    }

    #[test]
    fn draw_off_for_the_platform_is_one_row_with_its_line_and_no_fix() {
        let all = Have {
            talk: true,
            see: true,
            listen: true,
            voice: true,
            draw_model: true,
            draw_engine: true,
            card: true,
        };
        let line = Some("Draw is not on Linux ARM yet.");
        for h in [
            all,
            Have {
                draw_model: false,
                draw_engine: false,
                ..all
            },
            Have { card: false, ..all },
        ] {
            let m = missing(&h, MachineClass::Gpu4, line);
            assert_eq!(m.len(), 1, "{m:?}");
            assert_eq!(m[0].job, "Draws pictures");
            assert_eq!(m[0].text, "Draw is not on Linux ARM yet.");
            assert!(m[0].fix.is_none());
        }
    }

    #[test]
    fn reads_the_machine_memory() {
        assert_eq!(
            parse_meminfo("MemTotal:       32000 kB\nMemFree: 1 kB\nMemAvailable:   12000 kB\n"),
            (32000 * 1024, 12000 * 1024)
        );
        assert_eq!(
            parse_gpu_memory("1200, 4096\n"),
            Some((1200 << 20, 4096 << 20))
        );
        assert_eq!(parse_gpu_memory("[N/A], [N/A]\n"), None);
        assert_eq!(parse_gpu_memory(""), None);
    }

    #[test]
    fn plain_words_for_sizes_and_times() {
        assert_eq!(short("qwen3.6-35b-a3b-fast"), "qwen3.6");
        assert_eq!(short("Kokoro"), "Kokoro");
        assert_eq!(
            (size(310 << 20), size(9 << 29)),
            ("310 MB".into(), "4.5 GB".into())
        );
        assert_eq!(
            [time_left(0), time_left(40), time_left(130), time_left(3900)],
            ["1 s", "40 s", "2 min", "1 h 5 min"]
        );
    }

    #[test]
    fn waiting_wakes_on_a_report_and_sleeps_at_rest() {
        static B: OnceLock<Board> = OnceLock::new();
        let b = B.get_or_init(Board::new);
        let seen = b.facts().gen;
        let t = Instant::now();
        assert_eq!(
            b.wait(seen, Some(Duration::from_millis(100))).gen,
            seen,
            "nothing changed"
        );
        assert!(t.elapsed() >= Duration::from_millis(100));
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            B.get().unwrap().poke();
        });
        assert_eq!(b.wait(seen, None).gen, seen + 1);
    }
}
