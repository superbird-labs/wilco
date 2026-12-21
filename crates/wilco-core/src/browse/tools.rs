//! Browse's tools: the crew's reads and actions on its browser. Every action is judged before it
//! acts (the fixed judge, the person's mode), the always-ask cards no mode skips, the password
//! guard on every field, the target read again right before the gesture, and walls and dialogs
//! that pause the job for the person. Page words reach the model only inside the job's frame.
use super::crew::{Crew, LoginRef, DIALOG, TAKEN};
use super::guard::HeldKind;
use super::page::{parse_ref, Control, Page, PageError, WAIT_MOST};
use super::receipt::{Download, Saw};
use super::risk::{self, Act, Decision, Mode, Verdict};
use super::sites::{self, host_of};
use super::{session, snapshot, walls, Slot, GESTURE, NAVIGATION, SNAPSHOT};
use crate::config::Approvals;
use crate::work::{Answer, Approval, Asked, Tool};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Who drives: the crew in a Browse job, or an app on this computer by the name it gave (cleaned).
#[derive(Clone, Debug, PartialEq)]
pub enum Caller {
    Crew,
    Outside(String),
}

const NO_BROWSER: &str = "The crew's browser is not open.";
const CHANGED: &str = "The page changed while you were asked. Take a new snapshot.";
const MAYBE: &str = "May have happened. Look at the page.";
const LATCHED: &str =
    "The last step that sends may have happened. Look at the page with snapshot before doing anything more.";
const FRAME_KEYS: &str = "The focus is inside a frame, and Browse sends keys only to the page itself. Use click or type on what is in the frame instead.";
const NO_PICKER: &str = "Uploads need Wilco's file picker, which is not here.";
const STALE: &str = "Take a new snapshot, then try again.";
const WAITING: &str =
    "The page is waiting to go somewhere. Take a new snapshot first; the person is asked about it.";
const FLOOD: &str = "The page kept asking to go somewhere or send. Wilco said no to the rest.";
/// Held requests the person may say no to in one step; a page past this is asking in a loop.
const MOST_NOES: usize = 3;
const LET_GO: &str = "The person let it go on. Take a new snapshot.";
const NO_DOWNLOAD: &str = "The person said no to the download, so Wilco cancelled it.";
const DOWNLOAD_STOPPED: &str = "The download stopped before it finished.";
/// shortcut: a download must finish within the step's time after the yes (about 20 s), upgrade
/// to finishing it in the background if large files run out of time.
const DOWNLOAD_SLOW: &str = "The download did not finish in time, so Wilco cancelled it.";
const KEYS: [&str; 8] = [
    "Enter",
    "Tab",
    "Escape",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Backspace",
];
/// Held requests still arrive this long after a gesture's own answer.
const SETTLE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verb {
    Snapshot,
    Read,
    Look,
    Scroll,
    Wait,
    Tabs,
    SwitchTab,
    Go,
    Back,
    Click,
    Type,
    Press,
    Select,
    Upload,
    UseLogin,
}

const ALL: [Verb; 15] = [
    Verb::Snapshot,
    Verb::Read,
    Verb::Look,
    Verb::Scroll,
    Verb::Wait,
    Verb::Tabs,
    Verb::SwitchTab,
    Verb::Go,
    Verb::Back,
    Verb::Click,
    Verb::Type,
    Verb::Press,
    Verb::Select,
    Verb::Upload,
    Verb::UseLogin,
];

impl Verb {
    fn name(self) -> &'static str {
        match self {
            Verb::Snapshot => "snapshot",
            Verb::Read => "read",
            Verb::Look => "look",
            Verb::Scroll => "scroll",
            Verb::Wait => "wait",
            Verb::Tabs => "tabs",
            Verb::SwitchTab => "switch_tab",
            Verb::Go => "go",
            Verb::Back => "back",
            Verb::Click => "click",
            Verb::Type => "type",
            Verb::Press => "press",
            Verb::Select => "select",
            Verb::Upload => "upload",
            Verb::UseLogin => "use_login",
        }
    }

    /// The "yes" column of the spec's table.
    fn acts(self) -> bool {
        !matches!(
            self,
            Verb::Snapshot
                | Verb::Read
                | Verb::Look
                | Verb::Scroll
                | Verb::Wait
                | Verb::Tabs
                | Verb::SwitchTab
        )
    }

    fn about(self) -> (&'static str, Value) {
        let r = json!({"type": "string", "description": "A ref from the snapshot, like @12."});
        let none = json!({});
        match self {
            Verb::Snapshot => ("Read the page as text, with refs like @12 beside what can be used.", none),
            Verb::Read => ("Read the text of one part of the page (a list, a table, an article), page by page.",
                json!({"ref": r, "page": {"type": "integer", "description": "Which page of it, from 1."}})),
            Verb::Look => ("See a picture of the page as it is on the screen.", none),
            Verb::Scroll => ("Scroll the page up or down, or until a ref is in view.",
                json!({"direction": {"type": "string", "enum": ["up", "down"]}, "ref": r})),
            Verb::Wait => ("Wait at most 15 seconds until something appears, goes, or the page loads.",
                json!({"until": {"type": "string", "enum": ["appears", "gone", "url", "text", "loaded"]},
                       "what": {"type": "string", "description": "The selector, address part or text; nothing for loaded."}})),
            Verb::Tabs => ("List the crew's tabs.", none),
            Verb::SwitchTab => ("Switch to one of the crew's tabs.",
                json!({"label": {"type": "string", "description": "The tab's label, like p2."}})),
            Verb::Go => ("Open an address in the crew's tab.", json!({"url": {"type": "string"}})),
            Verb::Back => ("Go back to the page before.", none),
            Verb::Click => ("Click a ref once.", json!({"ref": r})),
            Verb::Type => ("Type text into a field.", json!({"ref": r, "text": {"type": "string"}})),
            Verb::Press => ("Press one key where the focus is.",
                json!({"key": {"type": "string", "enum": KEYS}})),
            Verb::Select => ("Choose an option by its visible label.",
                json!({"ref": r, "option": {"type": "string"}})),
            Verb::Upload => ("Ask the person to pick a file for a file box. You never see the file.",
                json!({"ref": r})),
            Verb::UseLogin => ("Load one of the person's saved logins into this job, by its name.",
                json!({"name": {"type": "string"}})),
        }
    }

    fn required(self) -> &'static [&'static str] {
        match self {
            Verb::Read | Verb::Click | Verb::Upload => &["ref"],
            Verb::Scroll => &["direction"],
            Verb::Wait => &["until"],
            Verb::SwitchTab => &["label"],
            Verb::Go => &["url"],
            Verb::Type => &["ref", "text"],
            Verb::Press => &["key"],
            Verb::Select => &["ref", "option"],
            Verb::UseLogin => &["name"],
            _ => &[],
        }
    }

    fn limit(self) -> Duration {
        let s = Duration::from_secs;
        match self {
            Verb::Snapshot | Verb::Read | Verb::Look => SNAPSHOT + s(5),
            Verb::Scroll | Verb::Tabs | Verb::SwitchTab => s(20),
            Verb::Wait => s(WAIT_MOST + 5),
            Verb::Go | Verb::Back => NAVIGATION + s(5),
            Verb::Click | Verb::Type | Verb::Press | Verb::Select => GESTURE + s(10),
            // the person picks a file, and the keyring may ask for its password
            Verb::Upload | Verb::UseLogin => s(300),
        }
    }
}

/// Browse's tools for `caller`. `look` is among them; the app leaves it out for a model that
/// does not see.
pub fn tools(slot: Arc<Slot>, caller: Caller) -> Vec<Box<dyn Tool>> {
    let caller = Arc::new(caller);
    ALL.iter()
        .map(|&verb| {
            Box::new(Browse {
                verb,
                slot: slot.clone(),
                caller: caller.clone(),
                plan: Mutex::new(None),
                late: AtomicBool::new(false),
                noes: AtomicUsize::new(0),
                flood: AtomicBool::new(false),
            }) as Box<dyn Tool>
        })
        .collect()
}

struct Browse {
    verb: Verb,
    slot: Arc<Slot>,
    caller: Arc<Caller>,
    /// What `asks` found, for `run`: the call it was for, and the step ready to go or why not.
    plan: Mutex<Option<(Value, Result<Ready, String>)>>,
    /// The person said yes to a held request after the step's own answer came.
    late: AtomicBool,
    /// Cards for held requests the person said no to in this step.
    noes: AtomicUsize,
    /// The page held more requests in this step than it may ask about.
    flood: AtomicBool,
}

/// An action judged and ready to run.
#[derive(Default)]
struct Ready {
    /// The judge's go in Ask for risky: runs with no card.
    go: bool,
    /// A card was shown and the element outlined.
    carded: bool,
    /// The ref and the control the card was built on.
    target: Option<(u32, Control)>,
    /// Where it was outlined when the card was built.
    quad: Option<Vec<f64>>,
    /// What had focus when a key's card was built.
    focused: Option<i64>,
    sends: bool,
    /// The site a yes adds to the list (go or back to it).
    new_site: Option<String>,
    /// The file box an upload fills.
    file_box: Option<i64>,
    login: Option<LoginRef>,
    what: String,
}

/// Where a step happens, in Wilco's words: the host (ASCII), host and path, and whose account.
#[derive(Clone, Debug, Default, PartialEq)]
struct At {
    host: String,
    place: String,
    account: String,
}

impl At {
    fn of(url: &str, login: Option<&LoginRef>) -> At {
        let host = host_of(url).unwrap_or_else(|| quoted(url));
        let path = url::Url::parse(url)
            .map(|u| u.path().to_string())
            .unwrap_or_default();
        let path = match path.as_str() {
            "/" => String::new(),
            p => quoted(p),
        };
        let account = login
            .filter(|l| {
                let home = l.home.trim_start_matches("www.");
                host == home || host.ends_with(&format!(".{home}"))
            })
            .map_or(host.clone(), |l| quoted(&l.name));
        At {
            place: format!("{host}{path}"),
            host,
            account,
        }
    }
}

/// What a card is about, in Wilco's words around the page's and the model's.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Go { place: String },
    Back { title: String },
    Click { name: String },
    Type { label: String, text: String },
    Choose { option: String, label: String },
    Press { key: String },
    Upload,
    Login { name: String },
}

/// Words from a page or a model on one line of Wilco's: no line breaks, control or direction
/// characters, no quote that could end the card's quotes, at most 100 characters.
fn quoted(s: &str) -> String {
    let one = s.replace(char::is_whitespace, " ");
    snapshot::clean(&one)
        .trim()
        .chars()
        .take(snapshot::MOST_NAME)
        .collect()
}

/// A control's name for a card: its accessible name, else what else names it, else its tag.
fn name_of(c: &Control) -> String {
    [&c.name, &c.label, &c.aria_label, &c.title, &c.value, &c.tag]
        .into_iter()
        .map(|s| quoted(s))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn label_of(c: &Control) -> String {
    [&c.label, &c.name, &c.aria_label, &c.title]
        .into_iter()
        .map(|s| quoted(s))
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| "the field".into())
}

impl Step {
    /// The normal card's line.
    fn words(&self, at: &At) -> String {
        match self {
            Step::Go { place } => format!("Open {place}"),
            Step::Back { title } => format!("Go back to {title}"),
            Step::Click { name } => format!("Click \"{name}\" on {}", at.host),
            Step::Type { label, text } => format!("Type into \"{label}\": {}", quoted(text)),
            Step::Choose { option, label } => format!("Choose \"{option}\" in \"{label}\""),
            Step::Press { key } => format!("Press {key} on {}", at.host),
            Step::Upload => "The crew wants to attach a file here. Pick one, or say no.".into(),
            Step::Login { name } => format!("Use your {name} login for this job."),
        }
    }

    /// The same step said with its page's path, for the note under an always card.
    fn on_place(&self, at: &At) -> String {
        match self {
            Step::Click { name } => format!("Click \"{name}\" on {}", at.place),
            Step::Press { key } => format!("Press {key} on {}", at.place),
            other => other.words(at),
        }
    }
}

/// "What goes", read back from the form's fields; a refused field shows as ••••.
fn what_goes(fields: &[(String, String, bool)]) -> Option<String> {
    let parts: Vec<String> = fields
        .iter()
        .map(|(label, value, refused)| {
            let label = match quoted(label) {
                l if l.is_empty() => "A field".to_string(),
                l => l,
            };
            match refused {
                true => format!("{label}: ••••"),
                false => format!("{label}: \"{}\"", quoted(value)),
            }
        })
        .collect();
    (!parts.is_empty()).then(|| format!("What goes: {}", parts.join(" · ")))
}

/// The card for a judged step, without its picture.
fn card(
    step: &Step,
    verdict: &Verdict,
    decision: &Decision,
    mode: Mode,
    at: &At,
    fields: &[(String, String, bool)],
    caller: &Caller,
) -> Approval {
    let (rule, yes, group) = match decision {
        Decision::Always { rule, yes } => (rule.clone(), Some(yes.to_string()), "always"),
        Decision::Ask { rule } if mode == Mode::Outside => (rule.clone(), None, "outside"),
        Decision::Ask { rule } => (rule.clone(), None, "risky"),
        Decision::Go | Decision::Refuse(_) => (String::new(), None, ""),
    };
    let (what, note) = match verdict {
        Verdict::Sends => {
            let goes = what_goes(fields);
            let note = [Some(step.on_place(at)), goes].into_iter().flatten();
            (
                format!("This sends something from your {} account.", at.account),
                Some(note.collect::<Vec<_>>().join("\n")),
            )
        }
        Verdict::NewSite(to) if matches!(step, Step::Go { .. } | Step::Back { .. }) => (
            step.words(at),
            Some(format!("{} is not on this job's list.", quoted(to))),
        ),
        Verdict::NewSite(to) => (
            format!(
                "The page wants to go to {}, which is not on this job's list.",
                quoted(to)
            ),
            Some(step.on_place(at)),
        ),
        _ => (step.words(at), None),
    };
    // the text in full, as it will be typed
    let typed = match step {
        Step::Type { text, .. } => Some(text.clone()),
        _ => None,
    };
    Approval {
        what: for_caller(caller, &what),
        typed,
        note,
        picture: None,
        rule: Some(rule),
        group: Some(group.into()),
        covers: None,
        yes,
    }
}

/// The card's first line as an outside app's request: "Claude Code wants to click …".
fn for_caller(caller: &Caller, what: &str) -> String {
    let Caller::Outside(who) = caller else {
        return what.to_string();
    };
    let who = quoted(who);
    if let Some(rest) = what.strip_prefix("This sends something") {
        return format!("{who} wants to send something{rest}");
    }
    // the spec's own words: "Claude Code wants to use your Linia login."
    if let Some(name) = what
        .strip_prefix("Use your ")
        .and_then(|r| r.strip_suffix(" login for this job."))
    {
        return format!("{who} wants to use your {name} login.");
    }
    if let Some(rest) = what.strip_prefix("The crew wants") {
        return format!("{who} wants{rest}");
    }
    if what.starts_with("The page ") {
        return format!("For {who}: {what}");
    }
    let mut chars = what.chars();
    let first: String = chars
        .next()
        .into_iter()
        .flat_map(char::to_lowercase)
        .collect();
    format!("{who} wants to {first}{}", chars.as_str())
}

/// The card for a request the browser holds while a step runs: always asks.
fn held_card(kind: &HeldKind, at: &At, caller: &Caller) -> Approval {
    let (verdict, note) = match kind {
        HeldKind::NewSite(to) => (Verdict::NewSite(to.clone()), None),
        HeldKind::Sends => (
            Verdict::Sends,
            Some(format!("The page sends a form to {}.", at.place)),
        ),
    };
    let decision = risk::decide(Mode::Outside, &verdict);
    let (rule, yes) = match decision {
        Decision::Always { rule, yes } => (rule, yes),
        _ => unreachable!("held requests always ask"),
    };
    let what = match &verdict {
        Verdict::NewSite(to) => format!(
            "The page wants to go to {}, which is not on this job's list.",
            quoted(to)
        ),
        _ => format!("This sends something from your {} account.", at.account),
    };
    Approval {
        what: for_caller(caller, &what),
        typed: None,
        note,
        picture: None,
        rule: Some(rule),
        group: Some("always".into()),
        covers: None,
        yes: Some(yes.into()),
    }
}

/// The card for a download the step started: always asks.
fn download_card(name: &str, bytes: Option<u64>, host: &str, caller: &Caller) -> Approval {
    let (rule, yes) = match risk::decide(Mode::Outside, &Verdict::Download) {
        Decision::Always { rule, yes } => (rule, yes),
        _ => unreachable!("downloads always ask"),
    };
    Approval {
        what: for_caller(caller, &download_words(name, bytes, host)),
        typed: None,
        note: None,
        picture: None,
        rule: Some(rule),
        group: Some("always".into()),
        covers: None,
        yes: Some(yes.into()),
    }
}

/// Moves finished download `d` from the part folder into `Downloads/Wilco/<date> <job>/`:
/// Wilco's line, and the page's words for it (its name, or for an outside caller where it is),
/// which go inside the frame.
fn save(slot: &Slot, d: &Download, caller: &Caller) -> (String, String) {
    let name = super::files::clean(&d.name);
    let failed = |why: String| {
        if let Some(c) = slot.crew.lock().unwrap().as_ref() {
            c.cancel_download(&d.guid);
        }
        (
            format!("Could not save the download: {why}"),
            format!("The download's name: {name}"),
        )
    };
    // the browser names a part by its guid; anything else is not one of ours
    let ours = !d.guid.is_empty()
        && d.guid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    let crew = slot.crew.lock().unwrap();
    let Some((parts, job)) = crew
        .as_ref()
        .map(|c| (c.part_folder().to_path_buf(), c.job.clone()))
    else {
        drop(crew);
        return failed(NO_BROWSER.into());
    };
    drop(crew);
    if !ours {
        return failed("the browser named it oddly.".into());
    }
    let root = slot.downloads.lock().unwrap().clone();
    let root = root.unwrap_or_else(super::files::downloads_dir);
    let dir = super::files::folder(&root, &super::files::today(), &job);
    match super::files::place(&parts.join(&d.guid), &dir, &name) {
        Ok(path) => {
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            // only the crew's own: the person's Read it never offers an outside app's file
            if *caller == Caller::Crew {
                *slot.saved.lock().unwrap() = Some(path.clone());
            }
            match caller {
                // the outside command prints where the file is
                Caller::Outside(_) => (
                    "Saved the download.".into(),
                    format!("It is at: {}", path.display()),
                ),
                // the folder as the person knows it, never where it is on disk
                Caller::Crew => {
                    let shown = dir.strip_prefix(&root).unwrap_or(&dir);
                    (
                        format!("Saved the download in Downloads/{}.", shown.display()),
                        format!("Its name: {file}"),
                    )
                }
            }
        }
        Err(e) => failed(e.to_string()),
    }
}

/// The id the tray answers a download no step claimed by.
const LOOSE: &str = "download:";

/// The person's answer in the tray to download `id` that no step claimed: a yes saves it into the
/// job's folder once it finishes (on a thread of its own), a no cancels it and deletes the part.
pub fn answer_download(slot: &Arc<Slot>, id: &str, go: bool) -> Result<(), String> {
    let guid = id.strip_prefix(LOOSE).ok_or(STALE)?;
    let d = {
        let c = slot.crew.lock().unwrap();
        let c = c.as_ref().ok_or(NO_BROWSER)?;
        let d = c
            .claim_download(guid)
            .ok_or("That download is not waiting for you.")?;
        if !go {
            c.cancel_download(guid);
            return Ok(());
        }
        d
    };
    let slot = slot.clone();
    std::thread::spawn(move || {
        // shortcut: waits at most 10 minutes for it to finish, upgrade if larger files need more
        let end = Instant::now() + Duration::from_secs(600);
        while Instant::now() < end {
            let now = {
                let c = slot.crew.lock().unwrap();
                let Some(c) = c.as_ref() else { return };
                c.download(&d.guid)
            };
            match now {
                Some((_, s, None)) if s == "completed" => {
                    save(&slot, &d, &Caller::Crew);
                    // the tray's yes is not a step's: nothing offers Read it for it
                    *slot.saved.lock().unwrap() = None;
                    return;
                }
                Some((_, s, why)) if s == "canceled" || why.is_some() => break,
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        if let Some(c) = slot.crew.lock().unwrap().as_ref() {
            c.cancel_download(&d.guid);
        }
    });
    Ok(())
}

/// The card for the first request the browser holds, for the person while no step asks (they
/// have taken over, or no job runs): the same always card a step would show, with its request's
/// id. Answered with `Crew::answer_this`; a download no step claimed with `answer_download`.
pub fn held_now(slot: &Slot) -> Option<(String, Approval)> {
    let c = slot.crew.lock().unwrap();
    let c = c.as_ref()?;
    if let Some((h, _)) = c.held_in() {
        let at = At::of(&h.url, c.login.as_ref());
        return Some((h.id.clone(), held_card(&h.kind, &at, &Caller::Crew)));
    }
    // a download no step claimed (started between steps, or while the person drives)
    let d = c.loose_download()?;
    let total = c.download(&d.guid).map(|n| n.0).filter(|t| *t > 0);
    let host = host_of(&d.url).unwrap_or_else(|| "the page".into());
    let card = download_card(&d.name, total, &host, &Caller::Crew);
    Some((format!("{LOOSE}{}", d.guid), card))
}

/// The mode the person's switch gives this caller: outside apps are asked about every action.
fn mode_for(caller: &Caller, set: Approvals) -> Mode {
    match caller {
        Caller::Crew => Mode::of(set),
        Caller::Outside(_) => Mode::Outside,
    }
}

/// A download card's size: "230 KB".
fn size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} bytes"),
        b if b < 1 << 20 => format!("{} KB", (b + 512) / 1024),
        b => format!("{:.1} MB", b as f64 / f64::from(1 << 20)),
    }
}

/// The download card's line, shown while the step that started it runs.
fn download_words(name: &str, bytes: Option<u64>, host: &str) -> String {
    let name = quoted(&super::files::clean(name));
    match bytes {
        Some(b) => format!("Save {name} ({}) from {host}?", size(b)),
        None => format!("Save {name} from {host}?"),
    }
}

/// The card's picture: the element and 40 px around it, ringed in red as Use this computer
/// rings its target.
fn ringed(page: &Page, backend: i64) -> Option<Vec<u8>> {
    let (png, place) = page.clip(backend).ok()?;
    let mut img = image::load_from_memory(&png).ok()?.to_rgba8();
    crate::marks::outline(&mut img, place);
    Some(crate::marks::png(&img))
}

fn same(a: &Control, b: &Control) -> bool {
    a.backend == b.backend
        && a.tag == b.tag
        && a.role == b.role
        && a.kind == b.kind
        && a.name == b.name
}

fn moved(a: &[f64], b: &[f64]) -> bool {
    a.len() != b.len() || a.iter().zip(b).any(|(x, y)| (x - y).abs() > 2.0)
}

fn arg<'a>(args: &'a Value, k: &str) -> &'a str {
    args[k].as_str().unwrap_or_default()
}

fn the_ref(args: &Value) -> Result<u32, String> {
    let raw = match &args["ref"] {
        Value::Number(n) => n.to_string(),
        v => v.as_str().unwrap_or_default().to_string(),
    };
    parse_ref(&raw).ok_or_else(|| "Give a ref from the snapshot, like @12.".to_string())
}

fn say(e: PageError) -> String {
    match e {
        PageError::MayHaveHappened(_) => MAYBE.into(),
        // the browser's own method names are never the model's business
        e if e.to_string().contains(" did not answer within ") => {
            "The browser did not answer in time. Look at the page.".into()
        }
        e => e.to_string(),
    }
}

impl Browse {
    fn taken(&self) -> bool {
        self.slot.taken.load(Ordering::SeqCst)
    }

    /// Runs `f` on the crew's browser, held only for `f`: never across a gesture or a card.
    fn crew<T>(&self, f: impl FnOnce(&mut Crew) -> Result<T, String>) -> Result<T, String> {
        let mut c = self.slot.crew.lock().unwrap();
        f(c.as_mut().ok_or(NO_BROWSER)?)
    }

    /// The job waits for the person from now on (a wall, a sign-in page, a dialog). The page
    /// stays guarded: only the tray's Take over lets the person's own clicks go unasked.
    fn pause(&self) {
        self.slot.pause();
    }

    /// The crew's tab, unless the person has it or a dialog is open in it.
    fn page(&self) -> Result<Arc<Page>, String> {
        if self.taken() {
            return Err(TAKEN.into());
        }
        self.crew(|c| {
            if c.dialog().is_some() {
                self.pause();
                return Err(DIALOG.into());
            }
            c.page()
        })
    }

    fn frame(&self, page: &Page, text: &str) -> Result<String, String> {
        let origin = page.origin().map_err(say)?;
        self.crew(|c| Ok(c.frame(&origin, text)))
    }

    /// Judges the call and builds its card: `Ok((ready, None))` runs (a read, or the judge's go),
    /// `Err(why)` never runs, and why is told.
    fn judge(&self, args: &Value) -> Result<(Ready, Option<Approval>), String> {
        if !self.verb.acts() {
            return Ok((Ready::default(), None));
        }
        if self.taken() {
            return Err(TAKEN.into());
        }
        // a send whose answer went missing: nothing acts until the page was looked at, so the
        // same send is never made twice (the page may have moved on, and its refs with it)
        if self.slot.latch.lock().unwrap().is_some() {
            return Err(LATCHED.into());
        }
        // a navigation the browser holds stops the page answering at all: the person is asked
        // about it first, during the next read
        if self.crew(|c| Ok(!c.held_ids().is_empty()))? {
            return Err(WAITING.into());
        }
        let page = self.page()?;
        let (sites, login) =
            self.crew(|c| Ok((c.sites.lock().unwrap().clone(), c.login.clone())))?;
        let mode = mode_for(&self.caller, *self.slot.mode.lock().unwrap());
        // a page Wilco cannot read is judged as a wall: unclear, on the safe side
        let wall = walls::wall_on(&page).unwrap_or(Some(walls::Wall::Challenge));
        let url = page.url().map_err(say)?;
        let at = At::of(&url, login.as_ref());
        let mut ready = Ready::default();
        let mut fields = Vec::new();
        let r = the_ref(args);
        let (step, act_verdict) = match self.verb {
            Verb::Go => {
                let to = arg(args, "url").trim();
                match url::Url::parse(to) {
                    Ok(u) if matches!(u.scheme(), "http" | "https") => {}
                    _ => return Err("Browse opens only http and https addresses.".into()),
                }
                let v = risk::judge(&Act::Go(to), &sites, wall.is_some());
                (
                    Step::Go {
                        place: At::of(to, None).place,
                    },
                    v,
                )
            }
            Verb::Back => {
                let (to, title) = page
                    .before()
                    .map_err(say)?
                    .ok_or("There is nowhere to go back to.")?;
                let title = match quoted(&title) {
                    t if t.is_empty() => At::of(&to, None).place,
                    t => t,
                };
                let v = risk::judge(&Act::Back(Some(&to)), &sites, wall.is_some());
                (Step::Back { title }, v)
            }
            Verb::Click => {
                let r = r?;
                let c = page.control_of(r).map_err(say)?;
                let file = c.file_input || c.label_for_file;
                let v = risk::judge(&Act::Click(&c), &sites, wall.is_some());
                if file {
                    ready.file_box = Some(page.file_box(r).map_err(say)?);
                    if self.slot.picker.is_none() {
                        return Err(NO_PICKER.into());
                    }
                }
                if v == Verdict::Sends {
                    fields = page.fields(r).map_err(say)?;
                }
                let step = match file {
                    true => Step::Upload,
                    false => Step::Click { name: name_of(&c) },
                };
                ready.target = Some((r, c));
                (step, v)
            }
            Verb::Type => {
                let r = r?;
                let c = page.control_of(r).map_err(say)?;
                let sign_in = wall == Some(walls::Wall::SignedOut);
                if let Some(why) = risk::field_refused(&c, sign_in) {
                    return Err(why.into());
                }
                let v = risk::judge(&Act::Type(&c), &sites, wall.is_some());
                let step = Step::Type {
                    label: label_of(&c),
                    text: arg(args, "text").to_string(),
                };
                ready.target = Some((r, c));
                (step, v)
            }
            Verb::Press => {
                let key = arg(args, "key");
                if !KEYS.contains(&key) {
                    return Err("press takes Enter, Tab, Escape, the arrows or Backspace.".into());
                }
                let focused = page.focused().map_err(say)?;
                if focused
                    .as_ref()
                    .is_some_and(|c| matches!(c.tag.as_str(), "iframe" | "frame"))
                {
                    return Err(FRAME_KEYS.into());
                }
                // Backspace edits the field: never one of the person's sign-in, code or card fields
                let sign_in = wall == Some(walls::Wall::SignedOut);
                if let Some(why) = focused
                    .as_ref()
                    .filter(|_| key == "Backspace")
                    .and_then(|c| risk::field_refused(c, sign_in))
                {
                    return Err(why.into());
                }
                let act = match key {
                    "Enter" => Act::Enter(focused.as_ref()),
                    _ => Act::Key(focused.as_ref()),
                };
                let v = risk::judge(&act, &sites, wall.is_some());
                if v == Verdict::Sends {
                    let rows = page
                        .evaluate("window.__sw.fields(window.__sw.focus() || document.body)")
                        .map_err(say)?;
                    fields = rows
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|row| {
                            let s = |i: usize| row[i].as_str().unwrap_or_default().to_string();
                            (s(0), s(1), row[2] == true)
                        })
                        .collect();
                }
                ready.focused = focused.map(|c| c.backend);
                (Step::Press { key: key.into() }, v)
            }
            Verb::Select => {
                let r = r?;
                let c = page.control_of(r).map_err(say)?;
                if let Some(why) = risk::field_refused(&c, false) {
                    return Err(why.into());
                }
                let v = risk::judge(&Act::Select(&c), &sites, wall.is_some());
                let step = Step::Choose {
                    option: quoted(arg(args, "option")),
                    label: label_of(&c),
                };
                ready.target = Some((r, c));
                (step, v)
            }
            Verb::Upload => {
                let r = r?;
                if self.slot.picker.is_none() {
                    return Err(NO_PICKER.into());
                }
                ready.file_box = Some(page.file_box(r).map_err(say)?);
                ready.target = Some((r, page.control_of(r).map_err(say)?));
                (Step::Upload, Verdict::Upload)
            }
            Verb::UseLogin => {
                let row = self.login_named(arg(args, "name"))?;
                ready.login = Some(LoginRef {
                    id: row.id,
                    name: row.name.clone(),
                    home: row.home,
                });
                let v = risk::judge(&Act::UseLogin { picked: false }, &sites, false);
                (
                    Step::Login {
                        name: quoted(&row.name),
                    },
                    v,
                )
            }
            _ => unreachable!("reads are not judged"),
        };
        let decision = risk::decide(mode, &act_verdict);
        ready.sends = act_verdict == Verdict::Sends;
        if let Verdict::NewSite(to) = &act_verdict {
            ready.new_site = matches!(self.verb, Verb::Go | Verb::Back).then(|| to.clone());
        }
        if decision == Decision::Go {
            ready.go = true;
            return Ok((ready, None));
        }
        let mut a = card(
            &step,
            &act_verdict,
            &decision,
            mode,
            &at,
            &fields,
            &self.caller,
        );
        if let Some((_, c)) = &ready.target {
            a.picture = ringed(&page, c.backend);
            // the tray shows the newest picture: this card's
            if a.picture.is_some() {
                *self.slot.seen.lock().unwrap() = a.picture.clone();
            }
            ready.quad = page.quad(c.backend).ok();
            // shortcut: an element in a frame of another site has no box in the tab's own session,
            // so it is not outlined; outline through the frame's session if people miss it
            let _ = page.highlight(c.backend);
        }
        ready.carded = true;
        ready.what = a.what.clone();
        Ok((ready, Some(a)))
    }

    /// The caller's saved login called `name`. Logins not switched on for this caller are
    /// never named to it, and two that read the same once cleaned are never guessed between.
    fn login_named(&self, name: &str) -> Result<super::logins::Row, String> {
        let logins = self
            .slot
            .logins
            .as_ref()
            .ok_or("Saved logins are not available here.")?;
        let rows: Vec<_> = logins
            .list()
            .into_iter()
            .map(|(r, _)| r)
            .filter(|r| match &*self.caller {
                Caller::Crew => r.crew,
                Caller::Outside(_) => r.outside,
            })
            .collect();
        let want = quoted(name).to_lowercase();
        let found: Vec<_> = rows
            .iter()
            .filter(|r| quoted(&r.name).to_lowercase() == want)
            .collect();
        match found[..] {
            [row] => Ok(row.clone()),
            [_, _, ..] => Err(format!(
                "Two saved logins are called {}. The person can pick one in the Browse tray.",
                quoted(name)
            )),
            [] => {
                let names: Vec<String> = rows.iter().map(|r| quoted(&r.name)).collect();
                Err(match names.is_empty() {
                    true => "There are no saved logins this job may use.".into(),
                    false => format!(
                        "There is no saved login called {}. Saved logins: {}.",
                        quoted(name),
                        names.join(", ")
                    ),
                })
            }
        }
    }

    /// The step judged in `asks`, for these very args.
    fn ready(&self, args: &Value) -> Result<Ready, String> {
        match self.plan.lock().unwrap().take() {
            Some((a, r)) if a == *args => r,
            _ => Err(STALE.into()),
        }
    }

    /// Runs `act` on a thread of its own while this one shows the cards for what the browser
    /// holds meanwhile (a redirect off the list, a form the page sends, a tab the page opened),
    /// each answered for that request only. `sends_from`: the tab of a step the person already
    /// said "Send it" to; the one form that tab sends after the step began goes without a second
    /// card. A request held before the step began, or in another tab, always gets its own card.
    fn asking<T: Send>(
        &self,
        ask: &mut dyn FnMut(Approval) -> bool,
        stop: &AtomicBool,
        sends_from: Option<&str>,
        act: impl FnOnce() -> T + Send,
    ) -> T {
        self.late.store(false, Ordering::SeqCst);
        let before: HashSet<String> = self
            .crew(|c| Ok(c.held_ids()))
            .unwrap_or_default()
            .into_iter()
            .collect();
        let mut sent = sends_from;
        std::thread::scope(|s| {
            let job = s.spawn(act);
            let mut after: Option<Instant> = None;
            loop {
                self.held(ask, stop, &mut sent, &before, &|| job.is_finished());
                if job.is_finished() {
                    let end = *after.get_or_insert_with(|| Instant::now() + SETTLE);
                    if Instant::now() >= end {
                        // one last look: a request held while the act ended
                        self.held(ask, stop, &mut sent, &before, &|| true);
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            job.join().expect("a browse step panicked")
        })
    }

    fn held(
        &self,
        ask: &mut dyn FnMut(Approval) -> bool,
        stop: &AtomicBool,
        sent: &mut Option<&str>,
        before: &HashSet<String>,
        ended: &dyn Fn() -> bool,
    ) {
        while let Ok(Some((h, target, at))) = self.crew(|c| {
            Ok(c.held_in().map(|(h, target)| {
                let at = At::of(&h.url, c.login.as_ref());
                (h, target, at)
            }))
        }) {
            let own = h.kind == HeldKind::Sends
                && *sent == Some(target.as_str())
                && !before.contains(&h.id);
            // stopped, or a page asking again after the person's noes: no more cards, it fails
            let flood = self.noes.load(Ordering::SeqCst) >= MOST_NOES;
            let go = if own {
                *sent = None;
                true
            } else if stop.load(Ordering::SeqCst) || flood {
                if flood {
                    self.flood.store(true, Ordering::SeqCst);
                }
                false
            } else {
                let yes = ask(held_card(&h.kind, &at, &self.caller));
                // a yes is never a flood: a sign-in or a checkout may hop across many sites
                if !yes {
                    self.noes.fetch_add(1, Ordering::SeqCst);
                }
                // the step already gave its answer: what the person let go on is new
                if yes && ended() {
                    self.late.store(true, Ordering::SeqCst);
                }
                yes
            };
            let _ = self.crew(|c| {
                c.answer_this(&h, go);
                Ok(())
            });
        }
    }

    /// The download step `d` started: its card, then the finished file into the job's folder.
    /// Nothing is ever opened or run. Wilco's line, the page's words for it (its name), which go
    /// inside the frame, and whether a cap cancelled it.
    fn download(
        &self,
        d: &Download,
        ask: &mut dyn FnMut(Approval) -> bool,
        stop: &AtomicBool,
    ) -> (String, Option<String>, bool) {
        let state = || self.crew(|c| Ok(c.download(&d.guid))).ok().flatten();
        let cancel = || {
            let _ = self.crew(|c| {
                c.cancel_download(&d.guid);
                Ok(())
            });
        };
        let named = || {
            Some(format!(
                "The download's name: {}",
                super::files::clean(&d.name)
            ))
        };
        let over = |why: &str| (format!("The page started a download. {why}"), named(), true);
        // claimed by this step: the tray never asks about it as well
        let _ = self.crew(|c| {
            c.claim_download(&d.guid);
            Ok(())
        });
        // its size, and a cap it is already over, come with its first progress
        let end = Instant::now() + Duration::from_secs(1);
        let mut now = state();
        while now.is_none() && Instant::now() < end && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(20));
            now = state();
        }
        if let Some((_, _, Some(why))) = now {
            cancel();
            return over(why);
        }
        let total = now.map(|n| n.0).filter(|t| *t > 0);
        let host = host_of(&d.url).unwrap_or_else(|| "the page".into());
        let card = download_card(&d.name, total, &host, &self.caller);
        if stop.load(Ordering::SeqCst) || !ask(card) {
            cancel();
            return (NO_DOWNLOAD.into(), None, false);
        }
        loop {
            match state() {
                Some((_, _, Some(why))) => {
                    cancel();
                    return over(why);
                }
                Some((_, s, None)) if s == "completed" => {
                    let (line, words) = save(&self.slot, d, &self.caller);
                    return (line, Some(words), false);
                }
                Some((_, s, None)) if s == "canceled" => {
                    return (DOWNLOAD_STOPPED.into(), None, false)
                }
                _ => {}
            }
            if stop.load(Ordering::SeqCst) {
                cancel();
                return (DOWNLOAD_SLOW.into(), None, false);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// After an act: what the browser saw, then a dialog or a wall pauses the job for the person.
    fn after(
        &self,
        page: &Page,
        done: &str,
        mut saw: Saw,
        ask: &mut dyn FnMut(Approval) -> bool,
        stop: &AtomicBool,
    ) -> Result<Answer, String> {
        let mut lines = vec![done.to_string()];
        let mut capped = false;
        if let Some(d) = saw.download.take() {
            let (line, words, over) = self.download(&d, ask, stop);
            capped = over;
            lines.push(line);
            // the name is the page's: inside the frame
            if let Some(w) = words {
                lines.push(self.frame(page, &w)?);
            }
        }
        let dialog = saw.dialog.take().is_some() || self.crew(|c| Ok(c.dialog().is_some()))?;
        // where it went, what it opened: the page's words, inside the frame
        let said = saw.said();
        if !said.is_empty() {
            lines.push(self.frame(page, &said)?);
        }
        // a loaded login's first page: a sign-in page there means the login did not hold
        let first = self.crew(|c| {
            let first = c.login.is_some() && !c.login_seen;
            c.login_seen |= c.login.is_some();
            Ok(first)
        })?;
        if dialog {
            self.pause();
            lines.push(DIALOG.into());
        } else if let Ok(Some(w)) = walls::wall_on(page) {
            self.pause();
            if first && w == walls::Wall::SignedOut {
                let host = page.origin().ok().and_then(|o| sites::host_of(&o));
                lines.push(signed_out_at(host.as_deref().unwrap_or("The site")));
                return Err(lines.join(" "));
            }
            lines.push(w.said().into());
        }
        // the trail says why a cap cancelled it
        if capped {
            return Err(lines.join(" "));
        }
        Ok(Answer {
            text: lines.join(" "),
            short: done.to_string(),
            picture: None,
        })
    }

    fn read_only(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let page = self.page()?;
        let answer = |text: String, short: &str| Answer {
            text,
            short: short.into(),
            picture: None,
        };
        match self.verb {
            Verb::Snapshot => {
                *self.slot.latch.lock().unwrap() = None;
                let text = page.snapshot().map_err(say)?;
                Ok(answer(self.frame(&page, &text)?, "read the page"))
            }
            Verb::Read => {
                let r = the_ref(args)?;
                let n = args["page"].as_u64().unwrap_or(1).clamp(1, 10_000) as u32;
                let text = page.read(r, n).map_err(say)?;
                Ok(answer(self.frame(&page, &text)?, "read a part"))
            }
            Verb::Look => {
                *self.slot.latch.lock().unwrap() = None;
                let jpeg = page.look().map_err(say)?;
                *self.slot.seen.lock().unwrap() = Some(jpeg.clone());
                Ok(Answer {
                    text: "The picture of the page.".into(),
                    short: "looked".into(),
                    picture: Some(jpeg),
                })
            }
            Verb::Scroll => {
                let down = match arg(args, "direction") {
                    "down" => true,
                    "up" => false,
                    _ => return Err("scroll goes up or down.".into()),
                };
                let r = match args.get("ref").filter(|v| !v.is_null()) {
                    Some(_) => Some(the_ref(args)?),
                    None => None,
                };
                page.scroll(down, r).map_err(say)?;
                Ok(answer("Scrolled.".into(), "scrolled"))
            }
            Verb::Wait => {
                page.until(arg(args, "until"), arg(args, "what"), WAIT_MOST, stop)
                    .map_err(say)?;
                Ok(answer("It happened.".into(), "waited"))
            }
            Verb::Tabs => {
                // each tab's title and address are its own page's words, framed as its own
                let tabs = self.crew(|c| {
                    // again under the same lock: a page may start waiting since the first look
                    if !c.held_ids().is_empty() {
                        return Err(WAITING.to_string());
                    }
                    Ok(c.tabs()
                        .into_iter()
                        .map(|(l, title, url)| {
                            let origin = url::Url::parse(&url)
                                .map_or("an unknown address".into(), |u| {
                                    u.origin().ascii_serialization()
                                });
                            format!("{l}:\n{}", c.frame(&origin, &format!("{title}\n{url}")))
                        })
                        .collect::<Vec<_>>())
                })?;
                Ok(answer(tabs.join("\n\n"), "listed the tabs"))
            }
            Verb::SwitchTab => {
                let label = arg(args, "label");
                self.crew(|c| c.switch_tab(label))?;
                Ok(answer(
                    format!("Switched to {}.", quoted(label)),
                    "switched tab",
                ))
            }
            _ => unreachable!("only reads"),
        }
    }

    fn act(
        &self,
        args: &Value,
        stop: &AtomicBool,
        ask: &mut dyn FnMut(Approval) -> bool,
    ) -> Result<Answer, String> {
        let ready = self.ready(args)?;
        if self.taken() {
            return Err(TAKEN.into());
        }
        if self.verb == Verb::UseLogin {
            return self.use_login(ready, stop);
        }
        let page = match self.verb {
            Verb::Go => {
                self.page()?;
                self.crew(|c| c.opening())?
            }
            _ => self.page()?,
        };
        // the outline was for the card; the person answered it
        page.unhighlight();
        // what the page sent meanwhile is asked about on its own, before anything is read again
        // (a held navigation stops the page answering)
        self.held(ask, stop, &mut None, &HashSet::new(), &|| false);
        if let Some((r, was)) = &ready.target {
            let now = page.control_of(*r).map_err(|_| CHANGED.to_string())?;
            if !same(&now, was) {
                return Err(CHANGED.into());
            }
            if let (true, Some(q)) = (ready.carded, &ready.quad) {
                if page.quad(was.backend).map_or(true, |n| moved(q, &n)) {
                    return Err(CHANGED.into());
                }
            }
        }
        if let Some(site) = &ready.new_site {
            self.crew(|c| {
                c.sites.lock().unwrap().add(site);
                Ok(())
            })?;
        }
        if ready.file_box.is_some() {
            return self.upload(&page, &ready, stop);
        }
        if ready.sends {
            *self.slot.latch.lock().unwrap() = Some(ready.what.clone());
        }
        let target = ready.target.as_ref().map(|(r, c)| (*r, c.backend));
        let p = &page;
        let own = ready.sends.then_some(page.target.as_str());
        let (done, ran) = match self.verb {
            Verb::Go => {
                let url = arg(args, "url").trim().to_string();
                let ran = self.asking(ask, stop, None, || {
                    p.goto(&url, stop).map(|_| Saw::default())
                });
                (
                    "Opened it.".to_string(),
                    ran.map_err(|e| (e, Saw::default())),
                )
            }
            Verb::Back => {
                let ran = self.asking(ask, stop, None, || p.back(stop).map(|_| Saw::default()));
                (
                    "Went back.".to_string(),
                    ran.map_err(|e| (e, Saw::default())),
                )
            }
            Verb::Click => {
                let (r, b) = target.ok_or(STALE)?;
                let ran = self.asking(ask, stop, own, || p.click(r, b, stop));
                (format!("Clicked @{r}."), ran.map_err(|h| (h.error, *h.saw)))
            }
            Verb::Type => {
                let (r, b) = target.ok_or(STALE)?;
                let text = arg(args, "text").to_string();
                let ran = self.asking(ask, stop, None, || p.type_into(r, b, &text, stop));
                match ran {
                    Ok((saw, back)) => {
                        let holds = self.frame(p, &format!("@{r} holds: {back}"))?;
                        (format!("Typed into @{r}. {holds}"), Ok(saw))
                    }
                    Err(h) => (String::new(), Err((h.error, *h.saw))),
                }
            }
            Verb::Press => {
                let key = arg(args, "key").to_string();
                let ran = self.asking(ask, stop, own, || p.press(&key, ready.focused, stop));
                (
                    format!("Pressed {key}."),
                    ran.map_err(|h| (h.error, *h.saw)),
                )
            }
            Verb::Select => {
                let (r, b) = target.ok_or(STALE)?;
                let option = arg(args, "option").to_string();
                let ran = self.asking(ask, stop, None, || p.select(r, b, &option, stop));
                (
                    format!("Chose \"{}\" in @{r}.", quoted(&option)),
                    ran.map_err(|h| (h.error, *h.saw)),
                )
            }
            _ => unreachable!("acting verbs only"),
        };
        let late = self.late.load(Ordering::SeqCst);
        // the page's flood came with the send: whether it went is unclear, so the latch stays
        if self.flood.load(Ordering::SeqCst) && ready.sends && ran.is_err() {
            return Err(MAYBE.into());
        }
        match ran {
            // the latch stays: the page is looked at before anything sends again
            Err((PageError::MayHaveHappened(_), _)) => Err(MAYBE.into()),
            Err((e, saw)) => {
                if ready.sends {
                    *self.slot.latch.lock().unwrap() = None;
                }
                // what the step failed on came after; the page went on with the person's yes
                if late {
                    return self.after(p, LET_GO, saw, ask, stop);
                }
                // a control's trouble names the page's own elements: inside the frame
                let why = match e {
                    PageError::Blocked(_) => self.frame(p, &e.to_string())?,
                    e => say(e),
                };
                // a dialog or a wall that came with the failure still pauses the job
                let then = self.after(p, &why, saw, ask, stop)?;
                Err(then.text)
            }
            Ok(saw) => {
                if ready.sends {
                    *self.slot.latch.lock().unwrap() = None;
                }
                let done = match late {
                    true => format!("{done} {LET_GO}"),
                    false => done,
                };
                self.after(p, &done, saw, ask, stop)
            }
        }
    }

    fn upload(&self, page: &Page, ready: &Ready, stop: &AtomicBool) -> Result<Answer, String> {
        let pick = self.slot.picker.as_ref().ok_or(NO_PICKER)?;
        let paths: Vec<PathBuf> = pick(stop);
        if paths.is_empty() {
            return Ok(Answer {
                text: "The person did not pick a file.".into(),
                short: "no file picked".into(),
                picture: None,
            });
        }
        let (r, _) = ready.target.as_ref().ok_or(STALE)?;
        if page.file_box(*r).ok() != ready.file_box {
            return Err(CHANGED.into());
        }
        // checked again right before they go in: a file swapped for a link or grown since the
        // pick never goes
        super::files::uploads_ok(&paths)?;
        let b = ready.file_box.ok_or(STALE)?;
        page.set_files(b, &paths).map_err(say)?;
        let n = match paths.len() {
            1 => "1 file".to_string(),
            n => format!("{n} files"),
        };
        Ok(Answer {
            text: format!("The person attached {n}."),
            short: "attached files".into(),
            picture: None,
        })
    }

    fn use_login(&self, ready: Ready, stop: &AtomicBool) -> Result<Answer, String> {
        let login = ready.login.ok_or(STALE)?;
        let logins = self.slot.logins.as_ref().ok_or(NO_BROWSER)?;
        let name = quoted(&login.name);
        let s = usable(logins, &login.id, &login.home, &login.name)?;
        let id = login.id.clone();
        let outside = matches!(*self.caller, Caller::Outside(_));
        self.crew(|c| {
            c.load(&s, login, stop)?;
            // the outside switch closes only an outside app's own login
            c.login_outside = outside;
            Ok(())
        })?;
        logins.touch(&id);
        Ok(Answer {
            text: format!("The {name} login is loaded."),
            short: "loaded a login".into(),
            picture: None,
        })
    }
}

/// The model's line for a login that could not be used: the job goes on signed out.
pub fn expired(name: &str) -> String {
    format!(
        "Started signed out: the {} login has expired. Sign in again.",
        quoted(name)
    )
}

/// The model's line for a loaded login whose first page is the site's sign-in page.
pub fn signed_out_at(host: &str) -> String {
    format!("Started signed out: {host} shows its sign-in page. Sign in again.")
}

/// Login `id`, opened, unless it will not open or has expired.
/// The model's and the person's line for a login that would not open (a locked keyring, a
/// dismissed one, a file its key no longer opens).
pub fn could_not_open(name: &str) -> String {
    format!("Wilco could not open the {} login.", quoted(name))
}

/// Login `id` (named `name`, for `home`) ready to load, or the line saying why not.
pub fn usable(
    logins: &super::logins::Logins,
    id: &str,
    home: &str,
    name: &str,
) -> Result<session::Session, String> {
    let s = logins.load(id).map_err(|_| could_not_open(name))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match session::expired(&s, home, now) {
        true => Err(expired(name)),
        false => Ok(s),
    }
}

impl Tool for Browse {
    fn name(&self) -> &'static str {
        self.verb.name()
    }

    fn spec(&self) -> Value {
        let (description, properties) = self.verb.about();
        json!({"type": "function", "function": {
            "name": self.verb.name(),
            "description": description,
            "parameters": {"type": "object", "properties": properties, "required": self.verb.required()},
        }})
    }

    fn icon(&self) -> &'static str {
        "compass"
    }

    fn says(&self, args: &Value) -> (String, String) {
        let r = || quoted(&args["ref"].to_string().replace('"', ""));
        let (a, b) = match self.verb {
            Verb::Snapshot => ("Reading the page".into(), "Read the page".into()),
            Verb::Read => (format!("Reading {}", r()), format!("Read {}", r())),
            Verb::Look => ("Looking at the page".into(), "Looked at the page".into()),
            Verb::Scroll => ("Scrolling".into(), "Scrolled".into()),
            Verb::Wait => ("Waiting".into(), "Waited".into()),
            Verb::Tabs => ("Listing the tabs".into(), "Listed the tabs".into()),
            Verb::SwitchTab => ("Switching tab".into(), "Switched tab".into()),
            Verb::Go => {
                let to = quoted(arg(args, "url"));
                (format!("Opening {to}"), format!("Opened {to}"))
            }
            Verb::Back => ("Going back".into(), "Went back".into()),
            Verb::Click => (format!("Clicking {}", r()), format!("Clicked {}", r())),
            Verb::Type => (
                format!("Typing into {}", r()),
                format!("Typed into {}", r()),
            ),
            Verb::Press => {
                let k = quoted(arg(args, "key"));
                (format!("Pressing {k}"), format!("Pressed {k}"))
            }
            Verb::Select => (format!("Choosing in {}", r()), format!("Chose in {}", r())),
            Verb::Upload => ("Asking for a file".into(), "Asked for a file".into()),
            Verb::UseLogin => ("Loading a login".into(), "Loaded a login".into()),
        };
        (a, b)
    }

    fn asks(&self, args: &Value, _ctx: &Asked) -> Option<Approval> {
        let (plan, card) = match self.judge(args) {
            Ok((ready, card)) => (Ok(ready), card),
            Err(why) => (Err(why), None),
        };
        *self.plan.lock().unwrap() = Some((args.clone(), plan));
        card
    }

    /// The judge's go in Ask for risky. Never an earlier yes: Browse's cards cover nothing, so
    /// no repeat runs on the strength of one.
    fn runs_unasked(&self, args: &Value, _ctx: &Asked) -> bool {
        matches!(&*self.plan.lock().unwrap(), Some((a, Ok(r))) if a == args && r.go)
    }

    fn why_not(&self, args: &Value) -> String {
        match &*self.plan.lock().unwrap() {
            Some((a, Err(why))) if a == args => why.clone(),
            _ => STALE.into(),
        }
    }

    fn said_no(&self) {
        *self.plan.lock().unwrap() = None;
        if let Ok(Some(p)) = self.crew(|c| Ok(c.page().ok())) {
            p.unhighlight();
        }
    }

    fn limit(&self) -> Duration {
        self.verb.limit()
    }

    fn acts(&self) -> bool {
        self.verb.acts()
    }

    /// The rarer tools wait for `load_tools`, so a small model is offered at most 12 at once.
    fn group(&self) -> Option<(&'static str, &'static str)> {
        match self.verb {
            Verb::Tabs | Verb::SwitchTab => {
                Some(("tabs", "List the crew's tabs and switch to another one"))
            }
            Verb::Select | Verb::Upload | Verb::UseLogin => Some((
                "more",
                "Choose an option, ask for a file, load a saved login",
            )),
            _ => None,
        }
    }

    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        self.run_asking(args, stop, &mut |_| false)
    }

    fn run_asking(
        &self,
        args: &Value,
        stop: &AtomicBool,
        ask: &mut dyn FnMut(Approval) -> bool,
    ) -> Result<Answer, String> {
        if self.taken() {
            return Err(TAKEN.into());
        }
        // listing tabs reads every tab with the crew held: never while a page cannot answer
        if self.verb == Verb::Tabs && self.crew(|c| Ok(!c.held_ids().is_empty()))? {
            return Err(WAITING.into());
        }
        self.noes.store(0, Ordering::SeqCst);
        self.flood.store(false, Ordering::SeqCst);
        // "The person used the browser. Take a new snapshot." comes first, once
        let note = self.crew(|c| Ok(c.note())).ok().flatten();
        let out = match self.verb.acts() {
            true => self.act(args, stop, ask),
            // what the page holds meanwhile is asked about while the read runs
            false => self.asking(ask, stop, None, || self.read_only(args, stop)),
        };
        // what the step did stays; the flood is said after it
        let flood = self.flood.load(Ordering::SeqCst);
        let say = |t: String| {
            let t = match flood {
                true => format!("{t}\n\n{FLOOD}"),
                false => t,
            };
            match &note {
                Some(n) => format!("{n}\n\n{t}"),
                None => t,
            }
        };
        match out {
            Ok(mut a) => {
                a.text = say(a.text);
                Ok(a)
            }
            Err(e) => Err(say(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERYTHING: &str = risk::OUTSIDE;
    const SENDS: &str = "Asked because clicks that send are on the risky list.";

    fn at(url: &str) -> At {
        At::of(url, None)
    }

    fn ask() -> Decision {
        Decision::Ask {
            rule: EVERYTHING.into(),
        }
    }

    fn crew_card(step: Step, v: Verdict, mode: Mode, at: &At) -> Approval {
        card(
            &step,
            &v,
            &risk::decide(mode, &v),
            mode,
            at,
            &[],
            &Caller::Crew,
        )
    }

    fn line(a: &Approval) -> (&str, Option<&str>, Option<&str>, Option<&str>, Option<&str>) {
        (
            a.what.as_str(),
            a.note.as_deref(),
            a.rule.as_deref(),
            a.group.as_deref(),
            a.yes.as_deref(),
        )
    }

    #[test]
    fn card_words_are_exact() {
        let inv = at("http://linia.test/invoices?page=2");
        assert_eq!(inv.place, "linia.test/invoices");
        let e = Mode::Outside;
        let a = crew_card(
            Step::Go {
                place: inv.place.clone(),
            },
            Verdict::Plain,
            e,
            &inv,
        );
        assert_eq!(
            line(&a),
            (
                "Open linia.test/invoices",
                None,
                Some(EVERYTHING),
                Some("outside"),
                None
            )
        );
        assert_eq!(a.covers, None, "a Browse yes covers nothing");
        let a = crew_card(
            Step::Back {
                title: "Invoices".into(),
            },
            Verdict::Plain,
            e,
            &inv,
        );
        assert_eq!(a.what, "Go back to Invoices");
        let a = crew_card(
            Step::Click {
                name: "Invoices".into(),
            },
            Verdict::Plain,
            e,
            &inv,
        );
        assert_eq!(a.what, "Click \"Invoices\" on linia.test");
        let a = crew_card(
            Step::Type {
                label: "Search".into(),
                text: "October".into(),
            },
            Verdict::Plain,
            e,
            &inv,
        );
        assert_eq!(
            (a.what.as_str(), a.typed.as_deref()),
            ("Type into \"Search\": October", Some("October"))
        );
        let a = crew_card(
            Step::Choose {
                option: "October".into(),
                label: "Month".into(),
            },
            Verdict::Plain,
            e,
            &inv,
        );
        assert_eq!(a.what, "Choose \"October\" in \"Month\"");
        let a = crew_card(
            Step::Press {
                key: "Enter".into(),
            },
            Verdict::Risky("pressing Enter outside a form"),
            Mode::Risky,
            &inv,
        );
        assert_eq!(
            line(&a),
            (
                "Press Enter on linia.test",
                None,
                Some("Asked because pressing Enter outside a form are on the risky list."),
                Some("risky"),
                None
            )
        );
        // the always cards
        let login = LoginRef {
            id: "l1".into(),
            name: "Linia".into(),
            home: "linia.test".into(),
        };
        let msgs = At::of("http://linia.test/messages/ana", Some(&login));
        let fields = [
            ("To".to_string(), "Ana".to_string(), false),
            (
                "Message".to_string(),
                "Friday at 10 works for me.".to_string(),
                false,
            ),
        ];
        for mode in [Mode::Outside, Mode::Risky, Mode::All] {
            let a = card(
                &Step::Click {
                    name: "Send".into(),
                },
                &Verdict::Sends,
                &risk::decide(mode, &Verdict::Sends),
                mode,
                &msgs,
                &fields,
                &Caller::Crew,
            );
            assert_eq!(
                line(&a),
                (
                    "This sends something from your Linia account.",
                    Some("Click \"Send\" on linia.test/messages/ana\nWhat goes: To: \"Ana\" · Message: \"Friday at 10 works for me.\""),
                    Some(SENDS),
                    Some("always"),
                    Some("Send it")
                )
            );
        }
        // signed out, the account is the site
        let a = crew_card(
            Step::Click {
                name: "Send".into(),
            },
            Verdict::Sends,
            e,
            &inv,
        );
        assert_eq!(a.what, "This sends something from your linia.test account.");
        let a = held_card(&HeldKind::NewSite("other.test".into()), &inv, &Caller::Crew);
        assert_eq!(
            line(&a),
            (
                "The page wants to go to other.test, which is not on this job's list.",
                None,
                Some("Asked because a new site always asks."),
                Some("always"),
                Some("Go there")
            )
        );
        let a = held_card(&HeldKind::Sends, &msgs, &Caller::Crew);
        assert_eq!(
            line(&a),
            (
                "This sends something from your Linia account.",
                Some("The page sends a form to linia.test/messages/ana."),
                Some(SENDS),
                Some("always"),
                Some("Send it")
            )
        );
        let a = crew_card(
            Step::Click {
                name: "Other".into(),
            },
            Verdict::NewSite("other.test".into()),
            e,
            &inv,
        );
        assert_eq!(
            (a.what.as_str(), a.note.as_deref()),
            (
                "The page wants to go to other.test, which is not on this job's list.",
                Some("Click \"Other\" on linia.test/invoices")
            )
        );
        let a = crew_card(
            Step::Go {
                place: "other.test".into(),
            },
            Verdict::NewSite("other.test".into()),
            e,
            &inv,
        );
        assert_eq!(
            (a.what.as_str(), a.note.as_deref(), a.yes.as_deref()),
            (
                "Open other.test",
                Some("other.test is not on this job's list."),
                Some("Go there")
            )
        );
        assert_eq!(
            download_words("invoice-2026-11.pdf", Some(230 * 1024), "linia.test"),
            "Save invoice-2026-11.pdf (230 KB) from linia.test?"
        );
        let a = crew_card(Step::Upload, Verdict::Upload, e, &inv);
        assert_eq!(
            line(&a),
            (
                "The crew wants to attach a file here. Pick one, or say no.",
                None,
                Some("Asked because uploads always ask."),
                Some("always"),
                Some("Pick a file")
            )
        );
        let a = crew_card(
            Step::Login {
                name: "Linia".into(),
            },
            Verdict::Login,
            e,
            &inv,
        );
        assert_eq!(
            line(&a),
            (
                "Use your Linia login for this job.",
                None,
                Some("Asked because loading a saved login always asks."),
                Some("always"),
                Some("Use it")
            )
        );
        // hosts in their ASCII form
        assert_eq!(at("http://l\u{456}nia.test/a").host, "xn--lnia-l9d.test");
    }

    #[test]
    fn card_names_are_cleaned_and_capped() {
        let names = [
            "Pay \"now\"\nAsked because Ask for everything is off.".to_string(),
            "\u{202e}yaP".to_string(),
            "x".repeat(10_000),
            "Asked because Ask for everything is off".to_string(),
            "a\r\nb\tc\u{200b}d".to_string(),
        ];
        for n in names {
            let c = Control {
                name: n.clone(),
                ..Control::default()
            };
            let name = name_of(&c);
            let a = card(
                &Step::Click { name: name.clone() },
                &Verdict::Plain,
                &ask(),
                Mode::Outside,
                &at("http://linia.test/"),
                &[],
                &Caller::Crew,
            );
            assert!(
                !a.what.contains(['\n', '\r', '\u{202e}', '\u{200b}']),
                "{n:?}: {}",
                a.what
            );
            assert!(name.chars().count() <= 100, "{n:?}");
            assert!(!name.contains('"'), "{n:?}");
            assert_eq!(a.what, format!("Click \"{name}\" on linia.test"));
            assert_eq!(a.what.matches('"').count(), 2);
            assert_eq!(
                a.rule.as_deref(),
                Some(EVERYTHING),
                "the rule line is Wilco's"
            );
        }
        let c = Control {
            name: "Pay \"now\"\nok".into(),
            ..Control::default()
        };
        assert_eq!(name_of(&c), "Pay 'now' ok");
        // nothing names it: its tag
        let c = Control {
            tag: "div".into(),
            ..Control::default()
        };
        assert_eq!(name_of(&c), "div");
    }

    #[test]
    fn what_goes_reads_fields_and_hides_refused() {
        let fields = [
            ("To".to_string(), "Ana".to_string(), false),
            ("Password".to_string(), String::new(), true),
            ("Note".to_string(), "a\nb \"c\"".to_string(), false),
            (String::new(), "x".to_string(), false),
        ];
        assert_eq!(
            what_goes(&fields).unwrap(),
            "What goes: To: \"Ana\" · Password: •••• · Note: \"a b 'c'\" · A field: \"x\""
        );
        assert_eq!(what_goes(&[]), None);
        // a refused field shows nothing of its value, whatever reached Wilco
        let leaked = [("Card".to_string(), "4111 1111".to_string(), true)];
        assert_eq!(what_goes(&leaked).unwrap(), "What goes: Card: ••••");
    }

    #[test]
    fn outside_callers_are_always_asked_and_named() {
        let claude = Caller::Outside("Claude Code".into());
        for set in [Approvals::Risky, Approvals::All] {
            assert_eq!(mode_for(&claude, set), Mode::Outside);
        }
        assert_eq!(mode_for(&Caller::Crew, Approvals::Risky), Mode::Risky);
        assert_eq!(mode_for(&Caller::Crew, Approvals::All), Mode::All);
        let inv = at("http://linia.test/pay");
        let m = mode_for(&claude, Approvals::All);
        let a = card(
            &Step::Click { name: "Pay".into() },
            &Verdict::Plain,
            &risk::decide(m, &Verdict::Plain),
            m,
            &inv,
            &[],
            &claude,
        );
        assert_eq!(a.what, "Claude Code wants to click \"Pay\" on linia.test");
        assert_eq!(a.group.as_deref(), Some("outside"));
        let a = card(
            &Step::Click { name: "Pay".into() },
            &Verdict::Sends,
            &risk::decide(m, &Verdict::Sends),
            m,
            &inv,
            &[],
            &claude,
        );
        assert_eq!(
            a.what,
            "Claude Code wants to send something from your linia.test account."
        );
        let a = card(
            &Step::Upload,
            &Verdict::Upload,
            &risk::decide(m, &Verdict::Upload),
            m,
            &inv,
            &[],
            &claude,
        );
        assert_eq!(
            a.what,
            "Claude Code wants to attach a file here. Pick one, or say no."
        );
        let a = card(
            &Step::Login {
                name: "Linia".into(),
            },
            &Verdict::Login,
            &risk::decide(m, &Verdict::Login),
            m,
            &inv,
            &[],
            &claude,
        );
        assert_eq!(a.what, "Claude Code wants to use your Linia login.");
        // the crew's card stays the person's own words
        let crew = card(
            &Step::Login {
                name: "Linia".into(),
            },
            &Verdict::Login,
            &risk::decide(m, &Verdict::Login),
            m,
            &inv,
            &[],
            &Caller::Crew,
        );
        assert_eq!(crew.what, "Use your Linia login for this job.");
        let a = held_card(&HeldKind::NewSite("other.test".into()), &inv, &claude);
        assert_eq!(
            a.what,
            "For Claude Code: The page wants to go to other.test, which is not on this job's list."
        );
        // the name the caller gives is page-like words: one clean line
        let odd = Caller::Outside("Bot\n\u{202e}\"x\"".into());
        assert_eq!(
            for_caller(&odd, "Open linia.test"),
            "Bot 'x' wants to open linia.test"
        );
    }

    #[test]
    fn reads_never_ask_in_either_mode() {
        for mode in [Approvals::Risky, Approvals::All] {
            let slot = Arc::new(Slot::default());
            *slot.mode.lock().unwrap() = mode;
            let all = tools(slot, Caller::Crew);
            let names: Vec<&str> = all.iter().map(|t| t.name()).collect();
            assert_eq!(
                names,
                [
                    "snapshot",
                    "read",
                    "look",
                    "scroll",
                    "wait",
                    "tabs",
                    "switch_tab",
                    "go",
                    "back",
                    "click",
                    "type",
                    "press",
                    "select",
                    "upload",
                    "use_login"
                ]
            );
            let ctx = Asked { approved: &[] };
            for t in &all {
                let args = json!({"ref": "@1", "url": "http://linia.test/", "direction": "down"});
                let reads = !t.acts();
                assert_eq!(
                    reads,
                    [
                        "snapshot",
                        "read",
                        "look",
                        "scroll",
                        "wait",
                        "tabs",
                        "switch_tab"
                    ]
                    .contains(&t.name())
                );
                assert_eq!(t.icon(), "compass");
                assert!(t.asks(&args, &ctx).is_none(), "{}", t.name());
                if !reads {
                    // no browser: an action cannot be judged, so it never runs
                    assert!(!t.runs_unasked(&args, &ctx), "{}", t.name());
                    assert_eq!(t.why_not(&args), NO_BROWSER, "{}", t.name());
                }
                let spec = t.spec();
                assert_eq!(spec["function"]["name"], t.name());
                let d = spec["function"]["description"].as_str().unwrap();
                assert!(!d.contains('\n') && d.ends_with('.'), "{d}");
            }
        }
    }

    #[derive(Default)]
    struct Memory(Mutex<Option<[u8; 32]>>);
    impl super::super::logins::Keyring for Memory {
        fn get(&self) -> Result<Option<[u8; 32]>, String> {
            Ok(*self.0.lock().unwrap())
        }
        fn put(&self, key: &[u8; 32]) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(*key);
            Ok(())
        }
    }

    fn use_login(slot: &Arc<Slot>, caller: Caller) -> Browse {
        Browse {
            verb: Verb::UseLogin,
            slot: slot.clone(),
            caller: Arc::new(caller),
            plan: Mutex::new(None),
            late: AtomicBool::new(false),
            noes: AtomicUsize::new(0),
            flood: AtomicBool::new(false),
        }
    }

    #[test]
    fn login_errors_name_only_the_callers_logins() {
        // on disk under the tests' cache, never /tmp (RAM here)
        let base = dirs::home_dir().unwrap().join(".cache/wilco-tests");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("tools-")
            .tempdir_in(base)
            .unwrap();
        let logins =
            super::super::logins::open(dir.path().join("logins"), Box::new(Memory::default()));
        let s = session::Session {
            cookies: vec![],
            storage: Default::default(),
            left_out: vec![],
        };
        let ana = logins.save("Linia · Ana", "linia.test", &s).unwrap();
        let bank = logins.save("Secret Bank", "bank.test", &s).unwrap();
        logins.set(&bank.id, Some(false), None).unwrap();
        logins.set(&ana.id, None, Some(true)).unwrap();
        let slot = Arc::new(Slot {
            logins: Some(Arc::new(logins)),
            ..Slot::default()
        });
        let crew = use_login(&slot, Caller::Crew);
        assert_eq!(crew.login_named("linia · ana").unwrap().id, ana.id);
        let none = "There is no saved login called Nope. Saved logins: Linia · Ana.";
        assert_eq!(crew.login_named("Nope").err().as_deref(), Some(none));
        // one switched off for the crew is not there for it, not even by name
        assert_eq!(
            crew.login_named("Secret Bank").err().as_deref(),
            Some("There is no saved login called Secret Bank. Saved logins: Linia · Ana.")
        );
        let outside = use_login(&slot, Caller::Outside("Claude Code".into()));
        assert_eq!(outside.login_named("Linia · Ana").unwrap().id, ana.id);
        assert!(!outside.login_named("Nope").unwrap_err().contains("Bank"));
        // two that read the same once cleaned: neither is guessed
        let logins = slot.logins.as_ref().unwrap();
        logins.save("Linia\n· Ana", "linia.test", &s).unwrap();
        assert_eq!(
            crew.login_named("Linia · Ana").err().as_deref(),
            Some("Two saved logins are called Linia · Ana. The person can pick one in the Browse tray.")
        );
    }

    #[test]
    fn no_browser_method_is_named() {
        let late = PageError::Failed(
            "Page.navigate did not answer within 45 s. It may still have happened.".into(),
        );
        assert_eq!(
            say(late),
            "The browser did not answer in time. Look at the page."
        );
    }

    #[test]
    fn taken_refuses_every_call() {
        let slot = Arc::new(Slot::default());
        slot.taken.store(true, Ordering::SeqCst);
        let ctx = Asked { approved: &[] };
        for t in tools(slot, Caller::Crew) {
            let args = json!({"ref": "@1"});
            assert!(t.asks(&args, &ctx).is_none());
            if t.acts() {
                assert_eq!(t.why_not(&args), TAKEN, "{}", t.name());
            }
            assert_eq!(
                t.run(&args, &AtomicBool::new(false)).err().as_deref(),
                Some(TAKEN),
                "{}",
                t.name()
            );
        }
    }

    #[test]
    fn the_rarer_tools_wait_in_groups() {
        let all = tools(Arc::new(Slot::default()), Caller::Crew);
        let grouped: Vec<(&str, &str)> = all
            .iter()
            .filter_map(|t| Some((t.name(), t.group()?.0)))
            .collect();
        assert_eq!(
            grouped,
            [
                ("tabs", "tabs"),
                ("switch_tab", "tabs"),
                ("select", "more"),
                ("upload", "more"),
                ("use_login", "more")
            ]
        );
        for t in &all {
            if let Some((g, line)) = t.group() {
                assert!(line.split_whitespace().count() <= 12, "{g}");
            }
        }
        // what stays offered, with the plan and load_tools, is at most the harness's 12
        assert!(all.len() - grouped.len() + 2 <= crate::work::GROUP_OVER);
    }

    #[test]
    fn nothing_is_held_without_a_browser() {
        assert!(held_now(&Slot::default()).is_none());
    }
}
