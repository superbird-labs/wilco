//! Port of superworkspace `sw_browser/page.py` (MIT, © superbird labs), its reading half: one tab,
//! opened, read, waited on and looked at.
//!
//! The helpers (`dom.js`) live in an isolated world named "wilco" in every frame: page scripts
//! share the DOM with it but not its globals or prototypes, so a page that replaces
//! `window.__sw` or patches `Element.prototype` lies only to itself. Refs resolve into that
//! world, and every expression Wilco evaluates runs there.
use super::cdp::{Cdp, CdpError, Listen};
use super::guard::Fetch;
use super::receipt::{Dialog, Download, Saw};
use super::refs::{Node as RefNode, Refs};
use super::risk;
use super::snapshot::{self, Node};
use super::{GESTURE, NAVIGATION, SNAPSHOT};
use crate::work::CAP;
use base64::Engine;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

const DOM_JS: &str = include_str!("dom.js");
const WILCO_JS: &str = include_str!("wilco.js");
pub(super) const WORLD: &str = "wilco";

/// A page holding a request open never fires load, so this is when to stop waiting; the floor
/// is the tick frameworks paint on after load.
const LOAD: Duration = Duration::from_secs(15);
const SETTLE_FLOOR: Duration = Duration::from_millis(100);
/// A plain read of the page: well under a navigation.
const READ: Duration = Duration::from_secs(15);
/// How long a frame may go without its world before Wilco stops waiting for it.
const NO_WORLD: Duration = Duration::from_secs(5);
const NO_COVER: &str =
    "Wilco could not hide this page's password and card fields, so it takes no picture. Use snapshot.";
/// A target from `Target.createTarget` has no size of its own; this is the one pictures use.
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 800;
/// Frames read into a snapshot: a page of ad frames is not more page.
const MOST_FRAMES: usize = 6;
pub const WAIT_MOST: u64 = 15;
/// Rows one part gives `read`; a feed of more is cut, and the header says so.
const MOST_ROWS: usize = 2000;
/// Characters one read takes from the page at most, so 2,000 long rows are not 8 MB on the pipe.
const MOST_TEXT: usize = 1_000_000;
const WORDS: [&str; 5] = ["appears", "gone", "url", "text", "loaded"];
/// Flicks towards one element before giving up: a list that loads as it scrolls needs several.
const SCROLL_TRIES: u32 = 8;
/// A flick is twelve wheel events 8 ms apart, about a human tenth of a second.
const WHEEL_STEPS: u32 = 12;
const WHEEL_GAP: Duration = Duration::from_millis(8);
const AFTER_FLICK: Duration = Duration::from_millis(120);
/// How long after a gesture its receipt watches.
const RECEIPT: Duration = Duration::from_secs(2);
const KEYS: [(&str, i64); 8] = [
    ("Enter", 13),
    ("Tab", 9),
    ("Escape", 27),
    ("ArrowUp", 38),
    ("ArrowDown", 40),
    ("ArrowLeft", 37),
    ("ArrowRight", 39),
    ("Backspace", 8),
];

/// The focused element in the page's own frame, through open shadow roots.
const FOCUSED: &str = "(() => { const a = window.__sw.focus(); \
    return a && a !== document.body && a !== document.documentElement ? a : null; })()";

/// What a box holds now, read back from the page rather than assumed from what was typed.
const TEXT_OF: &str =
    "function(){ return typeof this.value === 'string' ? this.value : (this.innerText || ''); }";

/// Said when a dialog opened part way through a gesture and the rest was held back.
const HELD: &str = "The page opened a dialog in the middle of this step, so the rest of it was not sent. The dialog waits for the person.";
const CHANGED: &str = "The page changed while you were asked. Take a new snapshot.";

/// Screens above and below, where the viewport is and its size.
const WHERE: &str = "(() => { const h = innerHeight || 1; \
    const all = document.documentElement ? document.documentElement.scrollHeight : 0; \
    return [scrollY / h, Math.max(0, all - scrollY - h) / h, scrollX, scrollY, innerWidth, innerHeight]; })()";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageError {
    /// The element is not there, and asking again will not find it.
    Gone(String),
    /// The element is there and cannot be used; the sentence names what.
    Blocked(String),
    /// A gesture went out and no answer came back; never sent again.
    MayHaveHappened(String),
    Failed(String),
}

impl fmt::Display for PageError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            PageError::Gone(s)
            | PageError::Blocked(s)
            | PageError::MayHaveHappened(s)
            | PageError::Failed(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for PageError {}

impl From<CdpError> for PageError {
    fn from(e: CdpError) -> Self {
        match e {
            CdpError::MayHaveHappened(_) => PageError::MayHaveHappened(e.to_string()),
            e => PageError::Failed(e.to_string()),
        }
    }
}

/// A gesture that did not go through, with what the browser did meanwhile.
#[derive(Debug, Clone, PartialEq)]
pub struct Halted {
    pub error: PageError,
    /// Boxed: a Saw is large, and an error travels through every `?`.
    pub saw: Box<Saw>,
}

impl From<PageError> for Halted {
    fn from(error: PageError) -> Self {
        Halted {
            error,
            saw: Box::default(),
        }
    }
}

impl fmt::Display for Halted {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for Halted {}

/// A frame's owner element, held in its parent's world, with where the parent's viewport starts
/// in the page's and the owner's content quad.
struct Owner {
    held: Held,
    parent_at: (f64, f64),
    quad: Vec<f64>,
}

/// Where a box sits inside a picture: x, y, width, height.
pub type Place = (u32, u32, u32, u32);

/// What the judge reads about a control before anything touches it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Control {
    pub tag: String,
    /// From the accessibility tree.
    pub role: String,
    /// The `type` attribute, lowercase.
    pub kind: String,
    pub autocomplete: String,
    pub editable: bool,
    pub in_form: bool,
    pub form_method: String,
    pub form_action: Option<String>,
    pub only_button: bool,
    pub submit: bool,
    /// The accessible name.
    pub name: String,
    /// Empty for a field on the refused list.
    pub value: String,
    pub aria_label: String,
    pub title: String,
    /// A link's address, resolved.
    pub href: Option<String>,
    pub download: bool,
    pub frame_origin: String,
    pub file_input: bool,
    pub label_for_file: bool,
    /// `-webkit-text-security` other than none.
    pub masked: bool,
    /// What covers it, as dom.js says it.
    pub covered: Option<String>,
    /// The field's label, for cards.
    pub label: String,
    pub backend: i64,
}

/// What the page shares with its listeners: Wilco's world in each frame, the frames that run in
/// a process of their own, the open receipt and whether a file picker is wanted.
#[derive(Default)]
struct Worlds {
    /// frame id -> the session that reaches it and Wilco's context there
    by_frame: Mutex<HashMap<String, (String, i64)>>,
    made: Condvar,
    /// Frames from other sites, in the order they came: (frame id, its session, its parent).
    apart: Mutex<Vec<(String, String, String)>>,
    /// The listeners on each session, dropped when that session goes.
    listening: Mutex<HashMap<String, Vec<Listen>>>,
    /// What the open receipt has seen; None when no gesture is being watched.
    noting: Mutex<Option<Saw>>,
    expecting_file: AtomicBool,
}

/// A node held in Wilco's world: the session that reaches it, the object, and its frame.
struct Held {
    session: String,
    object: String,
    frame: String,
}

pub struct Page {
    pub target: String,
    pub(super) cdp: Arc<Cdp>,
    pub(super) session: String,
    refs: Mutex<Refs>,
    worlds: Arc<Worlds>,
    /// Why Wilco closed this tab, once it has; every call after says so.
    pub(super) ended: Arc<Mutex<Option<String>>>,
    /// The tab's one owner of `Fetch`.
    pub(super) fetch: Arc<Fetch>,
}

/// A new tab of the crew's, blank, with the helpers in it.
pub fn open(cdp: &Arc<Cdp>) -> Result<Page, PageError> {
    let made = cdp.send(
        "Target.createTarget",
        json!({"url": "about:blank"}),
        None,
        READ,
    )?;
    let target = made["targetId"].as_str().unwrap_or_default().to_string();
    attach(cdp, &target)
}

/// A session on tab `target`, listening; `apart` when its first document may come before the
/// helpers do, so a world made there counts as late.
fn session_on(cdp: &Arc<Cdp>, target: &str, apart: bool) -> Result<Page, PageError> {
    // flatten: out-of-process frames arrive on this pipe as sessions
    let attached = cdp.send(
        "Target.attachToTarget",
        json!({"targetId": target, "flatten": true}),
        None,
        READ,
    )?;
    let session = attached["sessionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let worlds = Arc::new(Worlds::default());
    watch(cdp, &worlds, &session, apart);
    let fetch = Arc::new(Fetch::new(cdp, &session));
    Ok(Page {
        target: target.to_string(),
        cdp: cdp.clone(),
        session,
        refs: Mutex::new(Refs::default()),
        worlds,
        ended: Arc::default(),
        fetch,
    })
}

/// What every tab is told before it is used, in order.
fn setup() -> [(&'static str, Value); 7] {
    [
        ("Runtime.enable", json!({})),
        ("Page.enable", json!({})),
        ("DOM.enable", json!({})),
        (
            "Emulation.setDeviceMetricsOverride",
            json!({"width": WIDTH, "height": HEIGHT, "deviceScaleFactor": 1, "mobile": false}),
        ),
        // the browser puts it into every new document, in Wilco's world, before the page's scripts
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": install(false), "worldName": WORLD}),
        ),
        // loads matched to their navigation by loader id
        ("Page.setLifecycleEventsEnabled", json!({"enabled": true})),
        (
            "Page.setInterceptFileChooserDialog",
            json!({"enabled": true}),
        ),
    ]
}

/// A tab the browser holds at its start (one a page opened). Until its first document opens
/// it may have no page to answer, so, as for a frame held at its start, everything goes in
/// without waiting, then `ready` runs with the tab (the guard goes on, its first page is let go).
/// A world made in the blank document it began with counts as late: its opener could reach that
/// window, which a same-site first page keeps.
pub(super) fn attach_held<T>(
    cdp: &Arc<Cdp>,
    target: &str,
    ready: impl FnOnce(&Page) -> Result<T, String>,
) -> Result<(Page, T), String> {
    let page = session_on(cdp, target, true).map_err(|e| e.to_string())?;
    let t = ready(&page)?;
    let s = Some(page.session.as_str());
    for (method, params) in setup() {
        cdp.later(method, params, s);
    }
    cdp.later("Target.setAutoAttach", adopt(), s);
    cdp.later(
        "Page.createIsolatedWorld",
        json!({"frameId": target, "worldName": WORLD}),
        s,
    );
    Ok((page, t))
}

/// A tab that already exists; its documents get the helpers too.
pub fn attach(cdp: &Arc<Cdp>, target: &str) -> Result<Page, PageError> {
    let page = session_on(cdp, target, false)?;
    for (method, params) in setup() {
        page.send(method, params)?;
    }
    // popups and downloads are told to the whole connection, and only when asked for
    cdp.send(
        "Target.setDiscoverTargets",
        json!({"discover": true}),
        None,
        READ,
    )?;
    // a frame from another site runs in a process of its own and arrives as a session, held at
    // its start until it has the helpers
    page.send("Target.setAutoAttach", adopt())?;
    // and the documents already open
    let tree = page.send("Page.getFrameTree", json!({}))?;
    for frame in frames(&tree["frameTree"], usize::MAX) {
        let Some(id) = frame["id"].as_str() else {
            continue;
        };
        let made = page.send(
            "Page.createIsolatedWorld",
            json!({"frameId": id, "worldName": WORLD}),
        )?;
        let Some(ctx) = made["executionContextId"].as_i64() else {
            continue;
        };
        value(page.send(
            "Runtime.evaluate",
            json!({"expression": install(true), "contextId": ctx}),
        )?)?;
        page.worlds
            .by_frame
            .lock()
            .unwrap()
            .insert(id.to_string(), (page.session.clone(), ctx));
    }
    Ok(page)
}

fn adopt() -> Value {
    json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true})
}

/// Listens on one session of the page, its own or a frame's from another site: Wilco's worlds as
/// they come and go, file pickers, and frames that move to a process of their own. `apart` for a
/// frame's session, whose document may have been open before the helpers could be put in.
fn watch(cdp: &Arc<Cdp>, worlds: &Arc<Worlds>, session: &str, apart: bool) {
    let s = Some(session);
    let mut l = Vec::new();
    let (w, c, me) = (
        Arc::downgrade(worlds),
        Arc::downgrade(cdp),
        session.to_string(),
    );
    l.push(cdp.when("Runtime.executionContextCreated", s, move |p| {
        let ctx = &p["context"];
        if ctx["name"] != WORLD || ctx["auxData"]["type"] != "isolated" {
            return;
        }
        let (Some(frame), Some(id), Some(w)) = (
            ctx["auxData"]["frameId"].as_str(),
            ctx["id"].as_i64(),
            w.upgrade(),
        ) else {
            return;
        };
        if let (true, Some(c)) = (apart, c.upgrade()) {
            // queued before anything can ask this world, so it lands first; never twice, or a
            // document guarded from its start would lose its guard to one put in late
            c.later(
                "Runtime.evaluate",
                json!({"expression": once(), "contextId": id}),
                Some(&me),
            );
        }
        w.by_frame
            .lock()
            .unwrap()
            .insert(frame.to_string(), (me.clone(), id));
        w.made.notify_all();
    }));
    let (w, me) = (Arc::downgrade(worlds), session.to_string());
    l.push(cdp.when("Runtime.executionContextDestroyed", s, move |p| {
        let id = p["executionContextId"].as_i64();
        if let Some(w) = w.upgrade() {
            // context ids are per session
            w.by_frame
                .lock()
                .unwrap()
                .retain(|_, (s, c)| !(*s == me && Some(*c) == id));
        }
    }));
    let (w, me) = (Arc::downgrade(worlds), session.to_string());
    l.push(cdp.when("Runtime.executionContextsCleared", s, move |_| {
        if let Some(w) = w.upgrade() {
            w.by_frame.lock().unwrap().retain(|_, (s, _)| *s != me);
        }
    }));
    // A native file picker is modal with nobody at the machine: the tab hangs. Answered with
    // nothing unless a tool asked for a file.
    let (w, c, me) = (
        Arc::downgrade(worlds),
        Arc::downgrade(cdp),
        session.to_string(),
    );
    l.push(cdp.when("Page.fileChooserOpened", s, move |p| {
        let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
            return;
        };
        if w.expecting_file.load(Ordering::SeqCst) {
            return;
        }
        c.later(
            "DOM.setFileInputFiles",
            json!({"files": [], "backendNodeId": p["backendNodeId"]}),
            Some(&me),
        );
        if let Some(saw) = w.noting.lock().unwrap().as_mut() {
            saw.chooser_cancelled = true;
        };
    }));
    let (w, c) = (Arc::downgrade(worlds), Arc::downgrade(cdp));
    l.push(cdp.when("Target.attachedToTarget", s, move |p| {
        let (Some(w), Some(c), Some(child)) = (w.upgrade(), c.upgrade(), p["sessionId"].as_str())
        else {
            return;
        };
        let info = &p["targetInfo"];
        // a page of frames is not more page: past the budget a frame runs without the helpers
        if info["type"] == "iframe" && w.apart.lock().unwrap().len() < MOST_FRAMES {
            let frame = info["targetId"].as_str().unwrap_or_default();
            let parent = info["parentFrameId"].as_str().unwrap_or_default();
            w.apart
                .lock()
                .unwrap()
                .push((frame.into(), child.into(), parent.into()));
            watch(&c, &w, child, true);
            for (method, params) in [
                ("Runtime.enable", json!({})),
                ("Page.enable", json!({})),
                ("DOM.enable", json!({})),
                (
                    "Page.addScriptToEvaluateOnNewDocument",
                    json!({"source": install(false), "worldName": WORLD}),
                ),
                (
                    "Page.setInterceptFileChooserDialog",
                    json!({"enabled": true}),
                ),
                ("Target.setAutoAttach", adopt()),
            ] {
                c.later(method, params, Some(child));
            }
            if p["waitingForDebugger"] != true {
                // its document was already open: a world for it now
                c.later(
                    "Page.createIsolatedWorld",
                    json!({"frameId": frame, "worldName": WORLD}),
                    Some(child),
                );
            }
        }
        // whatever was held at its start (a frame, a worker) goes on
        c.later("Runtime.runIfWaitingForDebugger", json!({}), Some(child));
    }));
    let w = Arc::downgrade(worlds);
    l.push(cdp.when("Target.detachedFromTarget", s, move |p| {
        if let (Some(w), Some(gone)) = (w.upgrade(), p["sessionId"].as_str()) {
            w.apart.lock().unwrap().retain(|(_, s, _)| s != gone);
            w.by_frame.lock().unwrap().retain(|_, (s, _)| s != gone);
            let listening = w.listening.lock().unwrap().remove(gone);
            // dropped after the lock: a Listen takes the connection's listener lock
            drop(listening);
        }
    }));
    worlds
        .listening
        .lock()
        .unwrap()
        .insert(session.to_string(), l);
}

/// `dom.js` returns its helpers from a function body. Always assigned: a page's named element
/// (`<form name="__sw">`) is a property of `window` in every world, Wilco's too.
/// `late` for a document already open when the helpers go in: its scripts ran before the guard.
fn install(late: bool) -> String {
    format!("window.__sw = (function(){{\n{DOM_JS}\n}})();\n(function(SW, late){{\n{WILCO_JS}\n}})(window.__sw, {late});")
}

/// The helpers, unless this world has them: an own property of the world's `window`, which a
/// page's named element (found on the prototype chain) cannot fake.
fn once() -> String {
    format!(
        "if (!Object.prototype.hasOwnProperty.call(window, '__sw')) {{\n{}\n}}",
        install(true)
    )
}

/// What a frame shows: its document and the address within it, so a single-page app's route
/// change (same document, new address) counts as another page for refs.
fn shows(frame: &Value) -> Option<String> {
    Some(format!(
        "{} {}",
        frame["loaderId"].as_str()?,
        frame["url"].as_str().unwrap_or_default()
    ))
}

/// The page's own frame and every frame below it, depth first, at most `most` below.
pub(super) fn frames(tree: &Value, most: usize) -> Vec<&Value> {
    fn below<'a>(tree: &'a Value, out: &mut Vec<&'a Value>) {
        for child in tree["childFrames"].as_array().into_iter().flatten() {
            out.push(&child["frame"]);
            below(child, out);
        }
    }
    let mut out = vec![&tree["frame"]];
    below(tree, &mut out);
    out.truncate(most.saturating_add(1));
    out
}

/// A reference however a model quotes it back: `@12`, `ref=12`, `[ref=12]`, `[@12]`, `[12]` or
/// `12`. A selector is never a bare number, so none of these is ambiguous.
pub fn parse_ref(s: &str) -> Option<u32> {
    let mut t = s.trim();
    if let Some(inner) = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        t = inner.trim();
    }
    let digits = t
        .strip_prefix('@')
        .or_else(|| t.strip_prefix("ref="))
        .unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The expression a wait polls and how long it may poll, in seconds. A vocabulary rather than
/// an expression: what a model names reaches the page JSON-quoted, never as code.
fn waiting(until: &str, what: &str, secs: u64) -> Result<(String, u64), PageError> {
    let q = Value::from(what).to_string();
    let js = match until {
        "appears" => format!("!!document.querySelector({q})"),
        "gone" => format!("!document.querySelector({q})"),
        "url" => format!("location.href.indexOf({q}) !== -1"),
        // Wilco's world: masked words and refused fields never match
        "text" => format!("window.__sw.shown(document.body).indexOf({q}) !== -1"),
        "loaded" => "document.readyState === 'complete'".to_string(),
        _ => {
            return Err(PageError::Failed(format!(
                "'{until}' is not something to wait for. Use one of {}.",
                WORDS.join(", ")
            )))
        }
    };
    if until != "loaded" && what.is_empty() {
        return Err(PageError::Failed(format!(
            "Waiting for '{until}' needs a selector or some text."
        )));
    }
    Ok((js, secs.min(WAIT_MOST)))
}

/// A CDP evaluation's value; a thrown exception as a sentence.
fn value(answer: Value) -> Result<Value, PageError> {
    if let Some(thrown) = answer.get("exceptionDetails") {
        let e = &thrown["exception"];
        let said = [&e["description"], &e["value"], &thrown["text"]]
            .into_iter()
            .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
            .unwrap_or("the page threw");
        return Err(PageError::Failed(said.to_string()));
    }
    Ok(answer["result"]["value"].clone())
}

/// A count as people write it: 2,500.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Only web addresses are opened: never files, the browser's own pages, data or script URLs.
fn may_open(url: &str) -> Result<String, PageError> {
    match url::Url::parse(url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => Ok(u.into()),
        Ok(u) => Err(PageError::Failed(format!(
            "Browse opens only http and https addresses, and this one is {}:.",
            u.scheme()
        ))),
        Err(_) => Err(PageError::Failed(format!(
            "{url} is not a whole web address. Start it with https://."
        ))),
    }
}

/// Whether a layout box `[x, y, width, height]` meets the viewport `(x, y, width, height)`;
/// None for a box with no size, which goes with its parent.
fn meets(b: [f64; 4], (x, y, w, h): (f64, f64, f64, f64)) -> Option<bool> {
    let [bx, by, bw, bh] = b;
    if bw <= 0.0 || bh <= 0.0 {
        return None;
    }
    Some(bx < x + w && bx + bw > x && by < y + h && by + bh > y)
}

/// What load a navigation waits for, by the main frame's loader id.
#[derive(Debug)]
enum Wait {
    /// A jump within the document: no load comes.
    Nothing,
    /// This document's load.
    For(String),
    /// Any new document's (history entries do not say which).
    NotFrom(String),
}

/// Whether a load of `loader` in `frame` ends the wait.
fn landed(want: &Wait, main: &str, frame: &str, loader: &str) -> bool {
    frame == main
        && match want {
            Wait::Nothing => false,
            Wait::For(l) => loader == l,
            Wait::NotFrom(l) => loader != l,
        }
}

impl Page {
    pub(super) fn send(&self, method: &str, params: Value) -> Result<Value, PageError> {
        self.still_open()?;
        Ok(self.cdp.send(method, params, Some(&self.session), READ)?)
    }

    /// Like `send`, but returns at once when `stop` is raised; the answer is then let go.
    fn send_stoppable(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        stop: &AtomicBool,
    ) -> Result<Value, PageError> {
        self.still_open()?;
        let (tx, rx) = mpsc::channel();
        let (cdp, session, m) = (self.cdp.clone(), self.session.clone(), method.to_string());
        std::thread::spawn(move || {
            let _ = tx.send(cdp.send(&m, params, Some(&session), timeout));
        });
        loop {
            if stop.load(Ordering::SeqCst) {
                self.stop_loading();
                return Err(stopped());
            }
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(r) => return Ok(r?),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(CdpError::Closed.into()),
            }
        }
    }

    fn stop_loading(&self) {
        self.cdp
            .later("Page.stopLoading", json!({}), Some(&self.session));
    }

    /// Navigate inside `go` and the page has loaded when this returns. `Page.navigate` answers
    /// on commit, not load; armed before, since a fast page loads before the answer comes, and
    /// matched by loader id, so the last page's load cannot end the wait. `go` says which load.
    fn settling(
        &self,
        stop: &AtomicBool,
        go: impl FnOnce() -> Result<Wait, PageError>,
    ) -> Result<(), PageError> {
        let (main, _) = self.main_frame()?;
        let (tx, rx) = mpsc::channel::<(String, String)>();
        let tx2 = tx.clone();
        let s = Some(self.session.as_str());
        let said = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let _load = self.cdp.when("Page.lifecycleEvent", s, move |p| {
            if p["name"] == "load" {
                let _ = tx.send((said(&p["frameId"]), said(&p["loaderId"])));
            }
        });
        // a page back from the back-forward cache fires no load
        let _restored = self.cdp.when("Page.frameNavigated", s, move |p| {
            if p["type"] == "BackForwardCacheRestore" {
                let _ = tx2.send((said(&p["frame"]["id"]), said(&p["frame"]["loaderId"])));
            }
        });
        let want = go()?;
        if !matches!(want, Wait::Nothing) {
            let end = Instant::now() + LOAD;
            while Instant::now() < end {
                if stop.load(Ordering::SeqCst) {
                    self.stop_loading();
                    return Err(stopped());
                }
                if let Ok((frame, loader)) = rx.recv_timeout(Duration::from_millis(50)) {
                    if landed(&want, &main, &frame, &loader) {
                        break;
                    }
                }
            }
        }
        std::thread::sleep(SETTLE_FLOOR);
        Ok(())
    }

    pub fn goto(&self, url: &str, stop: &AtomicBool) -> Result<(), PageError> {
        // the address as parsed, so the browser opens exactly what was checked
        let url = &may_open(url)?;
        self.settling(stop, || {
            let answer =
                self.send_stoppable("Page.navigate", json!({"url": url}), NAVIGATION, stop)?;
            if let Some(text) = answer["errorText"].as_str().filter(|t| !t.is_empty()) {
                return Err(PageError::Failed(format!("{url} did not load: {text}")));
            }
            Ok(match answer["loaderId"].as_str() {
                Some(l) => Wait::For(l.to_string()),
                None => Wait::Nothing,
            })
        })
    }

    pub fn back(&self, stop: &AtomicBool) -> Result<(), PageError> {
        let history = self.send("Page.getNavigationHistory", json!({}))?;
        let at = history["currentIndex"].as_i64().unwrap_or(0);
        if at <= 0 {
            return Err(PageError::Failed("There is nowhere to go back to.".into()));
        }
        let entry = history["entries"][(at - 1) as usize]["id"].clone();
        let (_, now) = self.main_frame()?;
        self.settling(stop, || {
            self.send_stoppable(
                "Page.navigateToHistoryEntry",
                json!({"entryId": entry}),
                NAVIGATION,
                stop,
            )?;
            Ok(Wait::NotFrom(now))
        })
    }

    /// Wilco's world in `frame`, waiting a moment for one a new document is still making.
    fn world(&self, frame: &str) -> Result<(String, i64), PageError> {
        let end = Instant::now() + NO_WORLD;
        let mut by_frame = self.worlds.by_frame.lock().unwrap();
        loop {
            if let Some(found) = by_frame.get(frame) {
                return Ok(found.clone());
            }
            let now = Instant::now();
            if now >= end {
                return Err(PageError::Failed(
                    "The page is not ready to be read. Wait for it with wait(\"loaded\").".into(),
                ));
            }
            by_frame = self
                .worlds
                .made
                .wait_timeout(by_frame, end - now)
                .unwrap()
                .0;
        }
    }

    fn main_frame(&self) -> Result<(String, String), PageError> {
        let tree = self.send("Page.getFrameTree", json!({}))?;
        let f = &tree["frameTree"]["frame"];
        Ok((
            f["id"].as_str().unwrap_or(&self.target).to_string(),
            f["loaderId"].as_str().unwrap_or_default().to_string(),
        ))
    }

    /// The session that reaches `frame`: a frame from another site has its own.
    fn session_of(&self, frame: &str) -> String {
        if let Some((s, _)) = self.worlds.by_frame.lock().unwrap().get(frame) {
            return s.clone();
        }
        let apart = self.worlds.apart.lock().unwrap();
        apart
            .iter()
            .find(|(f, _, _)| f == frame)
            .map_or_else(|| self.session.clone(), |(_, s, _)| s.clone())
    }

    /// Every frame of the page with the session that reaches it: the page's own tree first, then
    /// each tree of a frame from another site.
    fn all_frames(&self) -> Result<Vec<(Value, String)>, PageError> {
        let tree = self.send("Page.getFrameTree", json!({}))?;
        let mut all: Vec<(Value, String)> = frames(&tree["frameTree"], usize::MAX)
            .into_iter()
            .map(|f| (f.clone(), self.session.clone()))
            .collect();
        let apart: Vec<String> = self
            .worlds
            .apart
            .lock()
            .unwrap()
            .iter()
            .map(|(_, s, _)| s.clone())
            .collect();
        for session in apart {
            // one that went away meanwhile is simply not there
            if let Ok(t) = self
                .cdp
                .send("Page.getFrameTree", json!({}), Some(&session), READ)
            {
                all.extend(
                    frames(&t["frameTree"], usize::MAX)
                        .into_iter()
                        .map(|f| (f.clone(), session.clone())),
                );
            }
        }
        Ok(all)
    }

    /// Why Wilco closed this tab, once it has.
    pub fn ended(&self) -> Option<String> {
        self.ended.lock().unwrap().clone()
    }

    fn still_open(&self) -> Result<(), PageError> {
        match self.ended() {
            Some(why) => Err(PageError::Failed(why)),
            None => Ok(()),
        }
    }

    /// Whether `expression` is true in Wilco's world of the page's own frame or of any other
    /// frame that has the helpers (same site or apart). A frame that does not answer within
    /// `NO_WORLD` counts as not.
    pub(super) fn any_frame(&self, expression: &str) -> Result<bool, PageError> {
        if self.evaluate(expression)? == true {
            return Ok(true);
        }
        let (main, _) = self.main_frame()?;
        let others: Vec<(String, i64)> = self
            .worlds
            .by_frame
            .lock()
            .unwrap()
            .iter()
            .filter(|(f, _)| **f != main)
            .map(|(_, w)| w.clone())
            .collect();
        Ok(others.iter().any(|(session, ctx)| {
            self.cdp
                .send(
                    "Runtime.evaluate",
                    json!({"expression": expression, "contextId": ctx, "returnByValue": true}),
                    Some(session),
                    NO_WORLD,
                )
                .ok()
                .and_then(|a| value(a).ok())
                == Some(Value::Bool(true))
        }))
    }

    /// An expression in Wilco's world of the page's own frame.
    pub(super) fn evaluate(&self, expression: &str) -> Result<Value, PageError> {
        let (frame, _) = self.main_frame()?;
        let (session, ctx) = self.world(&frame)?;
        value(self.cdp.send(
            "Runtime.evaluate",
            json!({"expression": expression, "contextId": ctx, "returnByValue": true}),
            Some(&session),
            READ,
        )?)
    }

    fn text(&self, expression: &str) -> Result<String, PageError> {
        Ok(self
            .evaluate(expression)?
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    pub fn url(&self) -> Result<String, PageError> {
        self.text("location.href")
    }

    pub fn title(&self) -> Result<String, PageError> {
        self.text("document.title")
    }

    pub fn origin(&self) -> Result<String, PageError> {
        self.text("location.origin")
    }

    /// The page as a model reads it: the accessibility tree of the page and up to six frames,
    /// the screen's part first, opening with how much page is above and below.
    pub fn snapshot(&self) -> Result<String, PageError> {
        let tree = self.cdp.send(
            "Accessibility.getFullAXTree",
            json!({}),
            Some(&self.session),
            SNAPSHOT,
        )?;
        let mut all = self.all_frames()?;
        all.truncate(MOST_FRAMES + 1);
        let main = &all[0].0;
        let frame = main["id"].as_str().unwrap_or(&self.target).to_string();
        let document = shows(main).unwrap_or_default();
        let Some(tree) = snapshot::as_tree(nodes_of(tree)) else {
            return Ok(snapshot::NOTHING_YET.into());
        };
        let mut nodes = snapshot::compact(&tree, "");
        let mut documents = HashMap::from([(frame.clone(), document.clone())]);
        // embedded sign-in and check widgets live in frames; one from another site is read
        // through its own session
        for (child, session) in &all[1..] {
            let (Some(id), Some(loader)) = (child["id"].as_str(), shows(child)) else {
                continue;
            };
            let Ok(inside) = self.cdp.send(
                "Accessibility.getFullAXTree",
                json!({"frameId": id}),
                Some(session),
                Duration::from_secs(10),
            ) else {
                continue;
            };
            if let Some(sub) = snapshot::as_tree(nodes_of(inside)) {
                documents.insert(id.to_string(), loader.clone());
                let host = url::Url::parse(child["url"].as_str().unwrap_or_default())
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .unwrap_or_default();
                nodes.push(Node {
                    role: "frame".into(),
                    name: host,
                    children: snapshot::in_frame(snapshot::compact(&sub, ""), id, &loader),
                    ..Node::default()
                });
            }
        }
        let place = self.evaluate(WHERE)?;
        let n = |i: usize| place[i].as_f64().unwrap_or(0.0);
        let (above, below) = (n(0), n(1));
        let view = (n(2), n(3), n(4), n(5));
        let shot = self.dom_shot(&self.session)?;
        let screen = on_screen(&shot, &frame, view);
        // a password, masked, one-time code or card field's value never reaches the model; a
        // frame Wilco could not look into has every value hidden
        let mut secret = secret_fields(&shot);
        for (child, session) in &all[1..] {
            let id = child["id"].as_str().unwrap_or_default();
            if !secret.contains_key(id) && session != &self.session {
                if let Ok(theirs) = self.dom_shot(session) {
                    secret.extend(secret_fields(&theirs));
                }
            }
        }
        // only a node with a value, or a text: a wrapper with the style is not a field, its
        // fields and texts are
        snapshot::hide(&mut nodes, &|n| {
            let f = if n.frame.is_empty() { &frame } else { &n.frame };
            (!n.value.is_empty() || snapshot::TEXT.contains(&n.role.as_str()))
                && match (secret.get(f), n.backend) {
                    (Some(ids), Some(b)) => ids.contains(&b),
                    (Some(_), None) => !n.value.is_empty(),
                    (None, _) => true,
                }
        });
        let head = format!("{above:.1} screens above, {below:.1} below");
        let mut refs = self.refs.lock().unwrap();
        // references into a document a frame no longer shows retire before numbering, so a
        // stale one says take a new snapshot rather than failing in the browser
        refs.documents_now(&documents);
        let text = snapshot::render(
            &nodes,
            &mut refs,
            &frame,
            &document,
            &|b| screen.get(&b).copied(),
            CAP - head.chars().count() - 1,
        )
        .map_err(PageError::Failed)?;
        if text == snapshot::NOTHING_YET {
            return Ok(text);
        }
        Ok(format!("{head}\n{text}"))
    }

    /// The DOM with the computed style `secret_fields` needs, as one session sees it.
    fn dom_shot(&self, session: &str) -> Result<Value, PageError> {
        Ok(self.cdp.send(
            "DOMSnapshot.captureSnapshot",
            json!({"computedStyles": ["-webkit-text-security"]}),
            Some(session),
            SNAPSHOT,
        )?)
    }

    /// The rows of one part, a list's items or the part itself, one per line, in pages of at
    /// most `work::CAP` characters (Ruling 14).
    pub fn read(&self, r: u32, page: u32) -> Result<String, PageError> {
        let got = self.call_on(
            r,
            &format!(
                "function(fields){{ const rows = window.__sw.harvestFrom(this, fields); \
                 const kept = []; let used = 0; \
                 for (const row of rows.slice(0, {MOST_ROWS})) {{ \
                   used += (row.text || '').length; if (used > {MOST_TEXT}) break; kept.push(row); }} \
                 return {{rows: kept, total: rows.length, full: used > {MOST_TEXT}}}; }}"
            ),
            &[json!(["text"])],
        )?;
        let total = got["total"].as_u64().unwrap_or(0) as usize;
        let lines: Vec<String> = got["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["text"].as_str())
            .map(snapshot::clean)
            .filter(|l| !l.trim().is_empty())
            .collect();
        if lines.is_empty() {
            return Ok(format!("Part @{r} has no text to read."));
        }
        let kept = got["rows"].as_array().map_or(0, Vec::len);
        let cut = if got["full"] == true {
            format!(
                " (the first {} of {} rows, as many as fit in 1 MB of text)",
                thousands(kept),
                thousands(total)
            )
        } else if total > MOST_ROWS {
            format!(
                " (the first {} of {} rows)",
                thousands(MOST_ROWS),
                thousands(total)
            )
        } else {
            String::new()
        };
        let room = CAP - format!("Part @{r}, page {} of {}{cut}", u32::MAX, u32::MAX).len() - 1;
        let mut pages: Vec<String> = vec![String::new()];
        for line in lines {
            // a row is at most dom.js's 4,000 characters, so it always fits a page
            let line: String = line.chars().take(room).collect();
            let last = pages.last_mut().expect("one page at least");
            let used = last.chars().count();
            if used > 0 && used + 1 + line.chars().count() > room {
                pages.push(line);
            } else {
                if used > 0 {
                    last.push('\n');
                }
                last.push_str(&line);
            }
        }
        let n = pages.len() as u32;
        let p = page.max(1);
        if p > n {
            let pages = if n == 1 { "page" } else { "pages" };
            return Err(PageError::Failed(format!("Part @{r} has {n} {pages}.")));
        }
        Ok(format!(
            "Part @{r}, page {p} of {n}{cut}\n{}",
            pages[(p - 1) as usize]
        ))
    }

    /// The viewport as a JPEG, 1280×800 at quality 70, with every password, code and card field
    /// drawn as nothing: what the person typed there by hand is never pictured.
    pub fn look(&self) -> Result<Vec<u8>, PageError> {
        let worlds = self.cover()?;
        let shot = self.cdp.send(
            "Page.captureScreenshot",
            json!({"format": "jpeg", "quality": 70}),
            Some(&self.session),
            SNAPSHOT,
        );
        self.uncover(&worlds);
        let shot = shot?;
        base64::engine::general_purpose::STANDARD
            .decode(shot["data"].as_str().unwrap_or_default())
            .map_err(|_| PageError::Failed("The browser sent a picture that does not open.".into()))
    }

    /// Covers the refused fields in Wilco's world of every frame; a frame without that world
    /// (not loaded yet, or past the frame budget) means no picture at all.
    fn cover(&self) -> Result<Vec<(String, i64)>, PageError> {
        let frames = self.all_frames()?;
        let by = self.worlds.by_frame.lock().unwrap().clone();
        let mut worlds = vec![];
        for (f, _) in &frames {
            match by.get(f["id"].as_str().unwrap_or_default()) {
                Some(w) => worlds.push(w.clone()),
                None => return Err(PageError::Failed(NO_COVER.into())),
            }
        }
        for (i, (session, ctx)) in worlds.iter().enumerate() {
            let done = self
                .cdp
                .send(
                    "Runtime.evaluate",
                    json!({"expression": "window.__sw.cover(true)", "contextId": ctx,
                           "returnByValue": true}),
                    Some(session),
                    NO_WORLD,
                )
                .ok()
                .and_then(|a| value(a).ok())
                .is_some_and(|v| v.is_number());
            if !done {
                self.uncover(&worlds[..i]);
                return Err(PageError::Failed(NO_COVER.into()));
            }
        }
        Ok(worlds)
    }

    fn uncover(&self, worlds: &[(String, i64)]) {
        for (session, ctx) in worlds {
            let _ = self.cdp.send(
                "Runtime.evaluate",
                json!({"expression": "window.__sw.cover(false)", "contextId": ctx}),
                Some(session),
                NO_WORLD,
            );
        }
    }

    /// Waits until the page says so: `until` is one of `appears gone url text loaded`, `what`
    /// the selector or text (not for `loaded`); at most 15 s.
    pub fn until(
        &self,
        until: &str,
        what: &str,
        secs: u64,
        stop: &AtomicBool,
    ) -> Result<(), PageError> {
        let (js, secs) = waiting(until, what, secs)?;
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err(stopped());
            }
            if Instant::now() >= end {
                return Err(PageError::Failed(format!(
                    "Waited {secs}s and {} never happened.",
                    format!("{until} {what}").trim()
                )));
            }
            if self.holds(&js)? {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// Whether `js` is true in the page now. A page between documents (no world yet, or one
    /// that went with its document) is not yet, not a failure; an exception is.
    fn holds(&self, js: &str) -> Result<bool, PageError> {
        let (frame, _) = self.main_frame()?;
        let Some((session, ctx)) = self.worlds.by_frame.lock().unwrap().get(&frame).cloned() else {
            return Ok(false);
        };
        match self.cdp.send(
            "Runtime.evaluate",
            json!({"expression": js, "contextId": ctx, "returnByValue": true}),
            Some(&session),
            READ,
        ) {
            Ok(answer) => Ok(value(answer)? == true),
            Err(CdpError::Refused(_)) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// A reference back to a remote object in Wilco's world. Stale and never given are told
    /// apart; a node the page redrew is found again when exactly one node of the same document
    /// has its role and name; two are never guessed between, and a detached node is never used.
    pub fn resolve(&self, r: u32) -> Result<String, PageError> {
        Ok(self.held(r)?.object)
    }

    /// What each frame of the page shows now, by frame id.
    fn documents(&self) -> Result<HashMap<String, String>, PageError> {
        Ok(self
            .all_frames()?
            .iter()
            .filter_map(|(f, _)| Some((f["id"].as_str()?.into(), shows(f)?)))
            .collect())
    }

    /// The very node a card was built on (`backend`), still in its document: never healed onto
    /// another, since the person said yes to that one (Ruling 5).
    fn held_as_asked(&self, r: u32, backend: i64) -> Result<Held, PageError> {
        let documents = self.documents()?;
        let node = {
            let mut refs = self.refs.lock().unwrap();
            refs.documents_now(&documents);
            if refs.meant(r).is_none() {
                return Err(PageError::Gone(format!(
                    "@{r} is not a ref this page has given."
                )));
            }
            refs.look_up(r).cloned()
        };
        node.filter(|n| n.backend == backend)
            .and_then(|n| self.live(&n))
            .ok_or_else(|| PageError::Gone(CHANGED.into()))
    }

    fn held(&self, r: u32) -> Result<Held, PageError> {
        let documents = self.documents()?;
        let (meant, live) = {
            let mut refs = self.refs.lock().unwrap();
            refs.documents_now(&documents);
            let Some(meant) = refs.meant(r).cloned() else {
                return Err(PageError::Gone(format!(
                    "@{r} is not a ref this page has given."
                )));
            };
            (meant, refs.look_up(r).is_some())
        };
        if live {
            if let Some(held) = self.live(&meant) {
                return Ok(held);
            }
        }
        if documents.get(&meant.frame) == Some(&meant.document) {
            if let Some(held) = self.heal(r, &meant)? {
                return Ok(held);
            }
        }
        Err(PageError::Gone(format!(
            "@{r} pointed at something on a page that has since changed. Take a new snapshot."
        )))
    }

    /// The object for a node still in its document, in Wilco's world of its frame.
    fn live(&self, node: &RefNode) -> Option<Held> {
        let (session, ctx) = self.world(&node.frame).ok()?;
        let found = self
            .cdp
            .send(
                "DOM.resolveNode",
                json!({"backendNodeId": node.backend, "executionContextId": ctx}),
                Some(&session),
                READ,
            )
            .ok()?;
        let held = Held {
            object: found["object"]["objectId"].as_str()?.to_string(),
            session,
            frame: node.frame.clone(),
        };
        let there = self
            .call(&held, "function(){ return this.isConnected; }", &[])
            .ok()?;
        (there == true).then_some(held)
    }

    fn heal(&self, r: u32, meant: &RefNode) -> Result<Option<Held>, PageError> {
        if meant.name.is_empty() {
            // unnamed, a role alone matches every row
            return Ok(None);
        }
        let (main, _) = self.main_frame()?;
        let params = if meant.frame == main {
            json!({})
        } else {
            json!({"frameId": meant.frame})
        };
        let found = self.cdp.send(
            "Accessibility.getFullAXTree",
            params,
            Some(&self.session_of(&meant.frame)),
            SNAPSHOT,
        )?;
        let same: Vec<i64> = nodes_of(found)
            .iter()
            .filter(|n| n["ignored"] != true)
            .filter(|n| n["role"]["value"].as_str() == Some(meant.role.as_str()))
            .filter(|n| snapshot::name_of(n) == meant.name)
            .filter_map(|n| n["backendDOMNodeId"].as_i64())
            .collect();
        let [backend] = same[..] else {
            return Ok(None);
        };
        let again = RefNode {
            backend,
            ..meant.clone()
        };
        let Some(held) = self.live(&again) else {
            return Ok(None);
        };
        self.refs.lock().unwrap().repoint(r, again);
        Ok(Some(held))
    }

    /// What the judge needs about `@r`, read in one round trip in Wilco's world, its name and
    /// role from the accessibility tree.
    pub fn control_of(&self, r: u32) -> Result<Control, PageError> {
        self.control(&self.held(r)?)
    }

    /// The control that has focus in the page's own frame (through open shadow roots, not into
    /// frames: focus inside one reads as the frame), or None.
    pub fn focused(&self) -> Result<Option<Control>, PageError> {
        let (frame, _) = self.main_frame()?;
        let (session, ctx) = self.world(&frame)?;
        let answer = self.cdp.send(
            "Runtime.evaluate",
            json!({"expression": FOCUSED, "contextId": ctx}),
            Some(&session),
            READ,
        )?;
        let Some(object) = answer["result"]["objectId"].as_str().map(str::to_string) else {
            value(answer)?;
            return Ok(None);
        };
        self.control(&Held {
            session,
            object,
            frame,
        })
        .map(Some)
    }

    /// The label and value of each field of the form holding `@r`, for "What goes"; a field on
    /// the refused list comes with no value and `true`. Outside a form, nothing.
    pub fn fields(&self, r: u32) -> Result<Vec<(String, String, bool)>, PageError> {
        let rows = self.call_on(r, "function(){ return window.__sw.fields(this); }", &[])?;
        Ok(rows
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| {
                let s = |i: usize| row[i].as_str().unwrap_or_default().to_string();
                (s(0), s(1), row[2] == true)
            })
            .collect())
    }

    fn control(&self, h: &Held) -> Result<Control, PageError> {
        let f = self.call(h, "function(){ return window.__sw.control(this); }", &[])?;
        let ax = self.cdp.send(
            "Accessibility.getPartialAXTree",
            json!({"objectId": h.object, "fetchRelatives": false}),
            Some(&h.session),
            READ,
        )?;
        let node = nodes_of(ax).into_iter().next().unwrap_or_default();
        let backend = match node["backendDOMNodeId"].as_i64() {
            Some(b) => b,
            None => self.cdp.send(
                "DOM.describeNode",
                json!({"objectId": h.object}),
                Some(&h.session),
                READ,
            )?["node"]["backendNodeId"]
                .as_i64()
                .unwrap_or_default(),
        };
        let s = |k: &str| f[k].as_str().unwrap_or_default().to_string();
        let name = snapshot::name_of(&node);
        let labelled = s("labelled");
        Ok(Control {
            tag: s("tag"),
            role: node["role"]["value"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            kind: s("kind"),
            autocomplete: s("autocomplete"),
            editable: f["editable"] == true,
            in_form: f["in_form"] == true,
            form_method: s("form_method"),
            form_action: f["form_action"].as_str().map(str::to_string),
            only_button: f["only_button"] == true,
            submit: f["submit"] == true,
            value: s("value"),
            aria_label: s("aria_label"),
            title: s("title"),
            href: f["href"].as_str().map(str::to_string),
            download: f["download"] == true,
            frame_origin: s("frame_origin"),
            file_input: f["file_input"] == true,
            label_for_file: f["label_for_file"] == true,
            masked: f["masked"] == true,
            covered: f["covered"].as_str().map(str::to_string),
            label: if labelled.is_empty() {
                name.clone()
            } else {
                labelled
            },
            name,
            backend,
        })
    }

    /// Input, once and never again: silence after the tripwire counted it may have happened.
    /// A JavaScript dialog the input opened holds the browser's answer until someone answers
    /// it, so a dialog seen meanwhile ends the wait: the input happened.
    fn input(&self, method: &str, params: Value) -> Result<(), PageError> {
        // the page is waiting on a dialog: nothing more goes in until the person answers it
        if self.dialog_seen() {
            return Err(PageError::Blocked(HELD.into()));
        }
        let (tx, rx) = mpsc::channel();
        let (cdp, session, m) = (self.cdp.clone(), self.session.clone(), method.to_string());
        std::thread::spawn(move || {
            let _ = tx.send(cdp.gesture(&m, params, Some(&session), GESTURE));
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(r) => return r.map(drop).map_err(PageError::from),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.dialog_seen() {
                        return Ok(());
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(CdpError::Closed.into()),
            }
        }
    }

    /// A wheel flick, smoothstep-eased the way a hand does it: one big delta reads as a jump and
    /// some panes ignore it. A wheel turn is not counted by the tripwire.
    fn flick(&self, x: f64, y: f64, dx: f64, dy: f64) -> Result<(), PageError> {
        let ease = |t: f64| t * t * (3.0 - 2.0 * t);
        let n = f64::from(WHEEL_STEPS);
        for i in 0..WHEEL_STEPS {
            let step = ease(f64::from(i + 1) / n) - ease(f64::from(i) / n);
            self.input(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx * step, "deltaY": dy * step}),
            )?;
            std::thread::sleep(WHEEL_GAP);
        }
        std::thread::sleep(AFTER_FLICK);
        Ok(())
    }

    /// The frame holding `frame`: a frame from another site says so when it arrives, any other
    /// is in the frame tree.
    fn parent_of(&self, frame: &str) -> Result<String, PageError> {
        let apart = {
            let apart = self.worlds.apart.lock().unwrap();
            apart
                .iter()
                .find(|(f, _, _)| f == frame)
                .map(|(_, _, p)| p.clone())
        };
        if let Some(p) = apart {
            return Ok(p);
        }
        self.all_frames()?
            .iter()
            .find(|(f, _)| f["id"] == frame)
            .and_then(|(f, _)| f["parentId"].as_str().map(str::to_string))
            .ok_or_else(|| PageError::Gone("Its frame went away. Take a new snapshot.".into()))
    }

    /// Where a frame's viewport starts in the page's (each owner scrolled into view first: dom.js
    /// answers in the frame's own coordinates and input goes to the page), and every owner
    /// element up the chain, held in its parent's world, outermost first.
    fn frame_at(&self, frame: &str) -> Result<((f64, f64), Vec<Owner>), PageError> {
        let (main, _) = self.main_frame()?;
        if frame == main {
            return Ok(((0.0, 0.0), Vec::new()));
        }
        let parent = self.parent_of(frame)?;
        // the owner element lives in the parent's document, so in the parent's session
        let session = self.session_of(&parent);
        let owner = self.cdp.send(
            "DOM.getFrameOwner",
            json!({"frameId": frame}),
            Some(&session),
            READ,
        )?["backendNodeId"]
            .clone();
        let _ = self.cdp.send(
            "DOM.scrollIntoViewIfNeeded",
            json!({"backendNodeId": owner}),
            Some(&session),
            READ,
        );
        let model = self.cdp.send(
            "DOM.getBoxModel",
            json!({"backendNodeId": owner}),
            Some(&session),
            READ,
        )?;
        let quad: Vec<f64> = model["model"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        if quad.len() != 8 {
            return Err(PageError::Blocked(
                "Its frame has no box on the page.".into(),
            ));
        }
        // that box is in its session's top frame: the page's own, or a frame from another site
        let top = {
            let apart = self.worlds.apart.lock().unwrap();
            apart
                .iter()
                .find(|(_, s, _)| *s == session)
                .map(|(f, _, _)| f.clone())
        };
        let (tx, ty) = match top {
            Some(top) => self.frame_at(&top)?.0,
            None => (0.0, 0.0),
        };
        let (parent_at, mut owners) = self.frame_at(&parent)?;
        let (ws, ctx) = self.world(&parent)?;
        let found = self.cdp.send(
            "DOM.resolveNode",
            json!({"backendNodeId": owner, "executionContextId": ctx}),
            Some(&ws),
            READ,
        )?;
        let object = found["object"]["objectId"]
            .as_str()
            .ok_or_else(|| PageError::Gone("Its frame went away. Take a new snapshot.".into()))?
            .to_string();
        let at = (quad[0] + tx, quad[1] + ty);
        owners.push(Owner {
            held: Held {
                session: ws,
                object,
                frame: parent,
            },
            parent_at,
            quad,
        });
        Ok((at, owners))
    }

    /// Where to act on a node, as in `page.py`'s `_aim`: scrolled to with real wheel input up to
    /// 8 times; refused, with what is wrong, when it is covered, clipped, hardly visible or has
    /// no size, or when a frame holding it is. Gives the point and the frame owners above it.
    fn aim(&self, what: &str, h: &Held) -> Result<((f64, f64), Vec<Owner>), PageError> {
        let blocked = |why: &str| {
            // dom.js names page elements by tag, id and class: the page's words
            let why: String = snapshot::clean(why)
                .chars()
                .take(snapshot::MOST_PROSE)
                .collect();
            PageError::Blocked(format!("{what} is there and cannot be used: {why}"))
        };
        let mut scrolls = 0;
        loop {
            let ((fx, fy), owners) = self.frame_at(&h.frame)?;
            let a = self.call(h, "function(){ return window.__sw.spot(this); }", &[])?;
            let s = &a["scroll"];
            if s.is_object() {
                scrolls += 1;
                if scrolls > SCROLL_TRIES {
                    return Err(PageError::Blocked(format!(
                        "Scrolled to {what} {SCROLL_TRIES} times and it never came into view."
                    )));
                }
                self.flick(
                    fx + num(&s["x"]),
                    fy + num(&s["y"]),
                    num(&s["deltaX"]),
                    num(&s["deltaY"]),
                )?;
                continue;
            }
            if a["ok"] != true {
                return Err(blocked(a["error"].as_str().unwrap_or("it cannot be used")));
            }
            let (x, y) = (fx + num(&a["x"]), fy + num(&a["y"]));
            if !(0.0..f64::from(WIDTH)).contains(&x) || !(0.0..f64::from(HEIGHT)).contains(&y) {
                return Err(blocked("it sits in a frame that is out of view"));
            }
            for o in &owners {
                let q = &o.quad;
                let level = (q[1] - q[3]).abs() < 0.5
                    && (q[5] - q[7]).abs() < 0.5
                    && (q[0] - q[6]).abs() < 0.5
                    && (q[2] - q[4]).abs() < 0.5;
                let why = if level {
                    let (px, py) = (x - o.parent_at.0, y - o.parent_at.1);
                    self.call(
                        &o.held,
                        "function(x, y, w, h){ return window.__sw.owner(this, x, y, w, h); }",
                        &[json!(px), json!(py), json!(q[2] - q[0]), json!(q[7] - q[1])],
                    )?
                } else {
                    json!("its frame is drawn stretched, shrunk or turned, so where a click lands cannot be told")
                };
                if let Some(why) = why.as_str() {
                    return Err(blocked(why));
                }
            }
            return Ok(((x, y), owners));
        }
    }

    /// Clicks `h` where `aim` says, with the click guard armed on it and on each frame owner above
    /// it: a press or click that lands on anything else is stopped in the page and refused here.
    fn click_held(&self, what: &str, h: &Held) -> Result<(), PageError> {
        let ((x, y), owners) = self.aim(what, h)?;
        let guarded: Vec<&Held> = std::iter::once(h)
            .chain(owners.iter().map(|o| &o.held))
            .collect();
        let ms = GESTURE.as_millis() as u64;
        let mut armed = Vec::new();
        let mut sent = Ok(());
        for g in &guarded {
            match self.call(
                g,
                "function(ms){ return window.__sw.arm(this, ms); }",
                &[json!(ms)],
            ) {
                Ok(v) if v == true => armed.push(*g),
                Ok(v) => {
                    sent = Err(PageError::Blocked(if v == "gone" {
                        "This page took Wilco's guard away. Open the page again first.".into()
                    } else {
                        "This page was open before Wilco could guard it. Open the page again first."
                            .into()
                    }));
                    break;
                }
                Err(e) => {
                    sent = Err(e);
                    break;
                }
            }
        }
        if sent.is_ok() {
            sent = self.click_at(x, y, what, &armed);
        }
        if sent.is_err() || self.dialog_seen() {
            // queued, not awaited: a dialog holds the page's scripts until the person answers
            for g in armed {
                self.cdp.later(
                    "Runtime.callFunctionOn",
                    json!({"objectId": g.object, "functionDeclaration": "function(){ window.__sw.disarm(); }"}),
                    Some(&g.session),
                );
            }
            return sent;
        }
        let (mut hit, mut gone) = (false, false);
        for g in &guarded {
            // a click that navigated took the world with it, and its guard
            if let Ok(v) = self.call(g, "function(){ return window.__sw.disarm(); }", &[]) {
                hit |= v["hit"].is_string();
                gone |= v["alive"] != true;
            }
        }
        if gone {
            return Err(PageError::MayHaveHappened(format!(
                "The page took Wilco's guard away while {what} was clicked, so where the click landed is not known. Look at the page."
            )));
        }
        if hit {
            return Err(PageError::Blocked(format!(
                "Something else was under {what} when it was clicked; nothing was clicked."
            )));
        }
        Ok(())
    }

    fn dialog_seen(&self) -> bool {
        let noting = self.worlds.noting.lock().unwrap();
        noting.as_ref().is_some_and(|saw| saw.dialog.is_some())
    }

    /// Whether every guard in `armed` still has its listeners: a page's handler may run
    /// document.open() between two inputs and take them all away.
    fn guarded(&self, armed: &[&Held]) -> Result<bool, PageError> {
        for g in armed {
            if self.call(g, "function(){ return window.__sw.alive(); }", &[])? != true {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Moves, presses and releases, the guards checked before each press and release.
    fn click_at(&self, x: f64, y: f64, what: &str, armed: &[&Held]) -> Result<(), PageError> {
        self.input(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseMoved", "x": x, "y": y}),
        )?;
        for kind in ["mousePressed", "mouseReleased"] {
            // a dialog holds the page's scripts; the input after it is refused anyway
            if !self.dialog_seen() && !self.guarded(armed)? {
                return Err(if kind == "mousePressed" {
                    PageError::Blocked(
                        "This page took Wilco's guard away. Open the page again first.".into(),
                    )
                } else {
                    PageError::MayHaveHappened(format!(
                        "The page took Wilco's guard away in the middle of {what}; the rest was not sent. Look at the page."
                    ))
                });
            }
            self.input(
                "Input.dispatchMouseEvent",
                json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1}),
            )?;
        }
        Ok(())
    }

    /// Watches what `act` causes, for 2 s after it (a navigation commits after the click's
    /// answer); skipped when `act` fails, and its listeners always dropped. What was seen comes
    /// back with an error too.
    fn noting<T>(
        &self,
        stop: &AtomicBool,
        act: impl FnOnce() -> Result<T, PageError>,
    ) -> Result<(T, Saw), Halted> {
        // input to a tab behind another (a popup it opened) lands nowhere, silently
        self.send("Page.bringToFront", json!({}))?;
        *self.worlds.noting.lock().unwrap() = Some(Saw::default());
        let seeing = self.seeing();
        let done = act();
        if done.is_ok() {
            let end = Instant::now() + RECEIPT;
            while Instant::now() < end && !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        drop(seeing);
        let saw = self
            .worlds
            .noting
            .lock()
            .unwrap()
            .take()
            .unwrap_or_default();
        match done {
            Ok(t) => Ok((t, saw)),
            Err(error) => Err(Halted {
                error,
                saw: Box::new(saw),
            }),
        }
    }

    /// The listeners of one receipt; each keeps the first of its kind.
    fn seeing(&self) -> Vec<Listen> {
        fn noted(w: &Weak<Worlds>, f: impl FnOnce(&mut Saw)) {
            if let Some(w) = w.upgrade() {
                if let Some(saw) = w.noting.lock().unwrap().as_mut() {
                    f(saw);
                }
            }
        }
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let s = Some(self.session.as_str());
        let (w, me) = (Arc::downgrade(&self.worlds), self.target.clone());
        let mut l = vec![self.cdp.when("Target.targetCreated", None, move |p| {
            let i = &p["targetInfo"];
            if i["type"] == "page" && i["openerId"].as_str() == Some(me.as_str()) {
                noted(&w, |saw| {
                    saw.popup.get_or_insert_with(|| text(&i["targetId"]));
                });
            }
        })];
        let w = Arc::downgrade(&self.worlds);
        l.push(self.cdp.when("Browser.downloadWillBegin", None, move |p| {
            let ours = w.upgrade().is_some_and(|w| {
                let frame = p["frameId"].as_str().unwrap_or_default();
                w.by_frame.lock().unwrap().contains_key(frame)
            });
            if ours {
                noted(&w, |saw| {
                    saw.download.get_or_insert_with(|| Download {
                        guid: text(&p["guid"]),
                        name: text(&p["suggestedFilename"]),
                        url: text(&p["url"]),
                    });
                });
            }
        }));
        // a frame from another site opens its dialogs on its own session
        let mut sessions = vec![self.session.clone()];
        sessions.extend(
            self.worlds
                .apart
                .lock()
                .unwrap()
                .iter()
                .map(|(_, s, _)| s.clone()),
        );
        for session in &sessions {
            let w = Arc::downgrade(&self.worlds);
            l.push(
                self.cdp
                    .when("Page.javascriptDialogOpening", Some(session), move |p| {
                        noted(&w, |saw| {
                            saw.dialog.get_or_insert_with(|| Dialog {
                                kind: text(&p["type"]),
                                message: text(&p["message"]),
                                url: text(&p["url"]),
                            });
                        });
                    }),
            );
        }
        let w = Arc::downgrade(&self.worlds);
        l.push(self.cdp.when("Page.frameNavigated", s, move |p| {
            // a frame below the page moving is an advert loading, not the page
            if p["frame"]["parentId"].is_null() {
                noted(&w, |saw| {
                    saw.navigated
                        .get_or_insert_with(|| text(&p["frame"]["url"]));
                });
            }
        }));
        // a single-page app's route change: same document, new address
        let (w, me) = (Arc::downgrade(&self.worlds), self.target.clone());
        l.push(self.cdp.when("Page.navigatedWithinDocument", s, move |p| {
            if p["frameId"].as_str() == Some(me.as_str()) {
                noted(&w, |saw| {
                    saw.navigated.get_or_insert_with(|| text(&p["url"]));
                });
            }
        }));
        l
    }

    /// One click on `@r`, the node the card was built on (`backend`), at the point a click
    /// would reach, after scrolling to it.
    pub fn click(&self, r: u32, backend: i64, stop: &AtomicBool) -> Result<Saw, Halted> {
        let h = self.held_as_asked(r, backend)?;
        Ok(self
            .noting(stop, || self.click_held(&format!("@{r}"), &h))?
            .1)
    }

    /// Clicks `@r` (the node the card was built on) to focus it, then in one call in Wilco's
    /// world checks the focus is there and puts the text in; then reads back what it holds.
    /// Never into a field that cannot take text or is a sign-in, code or card field.
    pub fn type_into(
        &self,
        r: u32,
        backend: i64,
        text: &str,
        stop: &AtomicBool,
    ) -> Result<(Saw, String), Halted> {
        let h = self.held_as_asked(r, backend)?;
        let typeable = |why: &Value| match why.as_str() {
            Some("not editable") => Err(PageError::Blocked(format!(
                "@{r} is not something to type into."
            ))),
            Some("refused") => Err(PageError::Blocked(
                "Sign-in fields are yours. Take over to fill this in.".into(),
            )),
            Some(_) => Err(PageError::Blocked(format!(
                "After the click the focus was not in @{r}, so nothing was typed."
            ))),
            None => Ok(()),
        };
        typeable(&self.call(&h, "function(){ return window.__sw.typeable(this); }", &[])?)?;
        let (_, saw) = self.noting(stop, || {
            self.click_held(&format!("@{r}"), &h)?;
            if self.dialog_seen() {
                return Err(PageError::Blocked(HELD.into()));
            }
            let put = value(self.cdp.act(
                "Runtime.callFunctionOn",
                json!({"objectId": h.object, "arguments": [{"value": text}], "returnByValue": true,
                       "functionDeclaration": "function(t){ return window.__sw.typeInto(this, t); }"}),
                Some(&h.session),
                GESTURE,
            )?)?;
            typeable(&put["why"])?;
            // never typed from outside instead: by then the page may have moved the focus
            if put["done"] != true {
                return Err(PageError::Blocked("The page did not take the text.".into()));
            }
            Ok(())
        })?;
        let back = self.call(&h, TEXT_OF, &[])?;
        Ok((saw, back.as_str().unwrap_or_default().to_string()))
    }

    /// The backend id of what has focus in the page's own frame, if anything.
    fn focused_backend(&self) -> Result<Option<i64>, PageError> {
        let (frame, _) = self.main_frame()?;
        let (session, ctx) = self.world(&frame)?;
        let answer = self.cdp.send(
            "Runtime.evaluate",
            json!({"expression": FOCUSED, "contextId": ctx}),
            Some(&session),
            READ,
        )?;
        let Some(object) = answer["result"]["objectId"].as_str() else {
            value(answer)?;
            return Ok(None);
        };
        let node = self.cdp.send(
            "DOM.describeNode",
            json!({"objectId": object}),
            Some(&session),
            READ,
        )?;
        Ok(node["node"]["backendNodeId"].as_i64())
    }

    /// Presses a key where the focus is: `focused` is what had it when the card was built, and
    /// the key goes nowhere if the focus moved since. Checked right before the key, not after:
    /// Tab and the arrows move the focus by design, and Enter may leave the page.
    pub fn press(&self, key: &str, focused: Option<i64>, stop: &AtomicBool) -> Result<Saw, Halted> {
        let Some(&(_, code)) = KEYS.iter().find(|(k, _)| *k == key) else {
            return Err(PageError::Failed(
                "press takes Enter, Tab, Escape, the arrows or Backspace.".into(),
            )
            .into());
        };
        Ok(self
            .noting(stop, || {
                if self.focused_backend()? != focused {
                    return Err(PageError::Blocked(
                        "The focus moved since you were asked, so nothing was pressed.".into(),
                    ));
                }
                // Enter carries its character, or a field never submits its form
                let down = if key == "Enter" {
                    json!({"type": "keyDown", "text": "\r", "unmodifiedText": "\r"})
                } else {
                    json!({"type": "rawKeyDown"})
                };
                let (frame, _) = self.main_frame()?;
                let (session, ctx) = self.world(&frame)?;
                for (i, mut event) in [down, json!({"type": "keyUp"})].into_iter().enumerate() {
                    // a keydown handler may reopen the document: the key up then goes to a
                    // page Wilco never checked
                    let alive = value(self.cdp.send(
                        "Runtime.evaluate",
                        json!({"expression": "window.__sw.alive()", "contextId": ctx, "returnByValue": true}),
                        Some(&session),
                        READ,
                    )?)?;
                    if alive != true {
                        return Err(if i == 0 {
                            PageError::Blocked(
                                "This page took Wilco's guard away. Open the page again first.".into(),
                            )
                        } else {
                            PageError::MayHaveHappened(
                                "The page took Wilco's guard away in the middle of the key; the rest was not sent. Look at the page.".into(),
                            )
                        });
                    }
                    event["key"] = json!(key);
                    event["code"] = json!(key);
                    event["windowsVirtualKeyCode"] = json!(code);
                    event["nativeVirtualKeyCode"] = json!(code);
                    self.input("Input.dispatchKeyEvent", event)?;
                }
                Ok(())
            })?
            .1)
    }

    /// Chooses by visible label in `@r` (the node the card was built on): a native `<select>` is
    /// set in Wilco's world (input and change fired, counted as a gesture, Ruling 12), its
    /// option and label checked again in that same call; a listbox has its option clicked, the
    /// label checked again right before. A turned-off choice or a disabled control is refused.
    pub fn select(
        &self,
        r: u32,
        backend: i64,
        label: &str,
        stop: &AtomicBool,
    ) -> Result<Saw, Halted> {
        let h = self.held_as_asked(r, backend)?;
        let found = self
            .cdp
            .send(
                "Runtime.callFunctionOn",
                json!({"objectId": h.object, "arguments": [{"value": label}],
                   "functionDeclaration": "function(l){ return window.__sw.choice(this, l); }"}),
                Some(&h.session),
                READ,
            )
            .map_err(PageError::from)?;
        let option = match found["result"]["objectId"].as_str() {
            Some(o) if found["result"]["subtype"] == "node" => o.to_string(),
            _ if value(found.clone())? == "disabled" => {
                return Err(PageError::Blocked(format!(
                    "\"{}\" in @{r} cannot be chosen: it is turned off.",
                    short(label)
                ))
                .into())
            }
            _ => {
                let c = self.call(&h, "function(){ return window.__sw.choices(this); }", &[])?;
                let choices = c["choices"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                return Err(PageError::Failed(not_a_choice(
                    label,
                    choices,
                    c["more"].as_u64().unwrap_or(0),
                ))
                .into());
            }
        };
        let what = format!("@{r}");
        if self.call(&h, "function(){ return this.tagName === 'SELECT'; }", &[])? == true {
            return Ok(self
                .noting(stop, || {
                    // there, in view and usable, as for a click
                    self.aim(&what, &h)?;
                    let set = value(self.cdp.act(
                        "Runtime.callFunctionOn",
                        json!({"objectId": h.object, "returnByValue": true,
                               "arguments": [{"objectId": option}, {"value": label}],
                               "functionDeclaration": "function(o, l){ return window.__sw.choose(this, o, l); }"}),
                        Some(&h.session),
                        GESTURE,
                    )?)?;
                    if set != true {
                        return Err(PageError::Gone(CHANGED.into()));
                    }
                    Ok(())
                })?
                .1);
        }
        let option = Held {
            object: option,
            session: h.session.clone(),
            frame: h.frame.clone(),
        };
        let what = format!("\"{}\" in @{r}", short(label));
        Ok(self
            .noting(stop, || {
                let same = self.call(
                    &option,
                    "function(l){ return window.__sw.labelIs(this, l); }",
                    &[json!(label)],
                )?;
                if same != true {
                    return Err(PageError::Gone(CHANGED.into()));
                }
                self.click_held(&what, &option)
            })?
            .1)
    }

    /// 0.85 of a screen down or up with real wheel input; with `r`, until that is in view.
    pub fn scroll(&self, down: bool, r: Option<u32>) -> Result<(), PageError> {
        let Some(r) = r else {
            let dy = f64::from(HEIGHT) * 0.85;
            return self.flick(
                f64::from(WIDTH) / 2.0,
                f64::from(HEIGHT) / 2.0,
                0.0,
                if down { dy } else { -dy },
            );
        };
        let h = self.held(r)?;
        for tries in 0.. {
            let ((fx, fy), _) = self.frame_at(&h.frame)?;
            let s = self.call(
                &h,
                "function(){ return window.__sw.scrollRequest(this); }",
                &[],
            )?;
            if !s.is_object() {
                break;
            }
            if tries == SCROLL_TRIES {
                return Err(PageError::Blocked(format!(
                    "Scrolled to @{r} {SCROLL_TRIES} times and it never came into view."
                )));
            }
            self.flick(
                fx + num(&s["x"]),
                fy + num(&s["y"]),
                num(&s["deltaX"]),
                num(&s["deltaY"]),
            )?;
        }
        Ok(())
    }

    /// Outlines a node in red on the desk, no fill. The browser draws it, so page scripts can
    /// neither see nor fake it. A quad rather than `highlightNode`, whose only line is the
    /// node's own CSS border: a link has none.
    pub fn highlight(&self, backend: i64) -> Result<(), PageError> {
        self.send("Overlay.enable", json!({}))?;
        let quads = self.send("DOM.getContentQuads", json!({"backendNodeId": backend}))?;
        let quad = &quads["quads"][0];
        if !quad.is_array() {
            return Err(PageError::Failed(
                "It has no place on the screen to outline.".into(),
            ));
        }
        self.send(
            "Overlay.highlightQuad",
            json!({"quad": quad, "color": {"r": 0, "g": 0, "b": 0, "a": 0},
                   "outlineColor": {"r": 220, "g": 38, "b": 38, "a": 1}}),
        )?;
        Ok(())
    }

    /// Where the node sits on the screen now: its first content quad, as `highlight` outlines it.
    pub fn quad(&self, backend: i64) -> Result<Vec<f64>, PageError> {
        let quads = self.send("DOM.getContentQuads", json!({"backendNodeId": backend}))?;
        Ok(quads["quads"][0]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect())
    }

    /// The page `back` would go to: its address and title, or None at the first page.
    pub fn before(&self) -> Result<Option<(String, String)>, PageError> {
        let history = self.send("Page.getNavigationHistory", json!({}))?;
        let at = history["currentIndex"].as_i64().unwrap_or(0);
        if at <= 0 {
            return Ok(None);
        }
        let entry = &history["entries"][(at - 1) as usize];
        let s = |k: &str| entry[k].as_str().unwrap_or_default().to_string();
        Ok(Some((s("url"), s("title"))))
    }

    /// The file input `@r` is, or the one the label `@r` is for: its backend id.
    pub fn file_box(&self, r: u32) -> Result<i64, PageError> {
        let h = self.held(r)?;
        let found = self.cdp.send(
            "Runtime.callFunctionOn",
            json!({"objectId": h.object, "functionDeclaration":
                "function(){ const i = this.tagName === 'LABEL' ? this.control : this; \
                 return i && i.tagName === 'INPUT' && i.type === 'file' ? i : null; }"}),
            Some(&h.session),
            READ,
        )?;
        let Some(object) = found["result"]["objectId"].as_str() else {
            return Err(PageError::Gone(format!("@{r} is not a file box.")));
        };
        let node = self.cdp.send(
            "DOM.describeNode",
            json!({ "objectId": object }),
            Some(&h.session),
            READ,
        )?;
        node["node"]["backendNodeId"]
            .as_i64()
            .ok_or_else(|| PageError::Gone(format!("@{r} is not a file box.")))
    }

    pub fn unhighlight(&self) {
        self.cdp
            .later("Overlay.hideHighlight", json!({}), Some(&self.session));
    }

    /// A PNG of the node's box and 40 px around it (cut at the screen's edges), and where the
    /// box sits inside it: (x, y, width, height).
    pub fn clip(&self, backend: i64) -> Result<(Vec<u8>, Place), PageError> {
        let model = self.send("DOM.getBoxModel", json!({"backendNodeId": backend}))?;
        let quad: Vec<f64> = model["model"]["border"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        if quad.len() != 8 {
            return Err(PageError::Failed("It has no box to show.".into()));
        }
        let xs = || quad.iter().step_by(2).copied();
        let ys = || quad.iter().skip(1).step_by(2).copied();
        let (left, right) = (xs().fold(f64::MAX, f64::min), xs().fold(f64::MIN, f64::max));
        let (top, bottom) = (ys().fold(f64::MAX, f64::min), ys().fold(f64::MIN, f64::max));
        let metrics = self.send("Page.getLayoutMetrics", json!({}))?;
        let v = &metrics["cssLayoutViewport"];
        let (vw, vh) = (num(&v["clientWidth"]), num(&v["clientHeight"]));
        let x0 = (left - 40.0).max(0.0).floor();
        let y0 = (top - 40.0).max(0.0).floor();
        let x1 = (right + 40.0).min(vw).ceil();
        let y1 = (bottom + 40.0).min(vh).ceil();
        if x1 <= x0 || y1 <= y0 || right <= x0 || bottom <= y0 || left >= x1 || top >= y1 {
            return Err(PageError::Failed(
                "It is not on the screen, so there is no picture of it.".into(),
            ));
        }
        let shot = self.cdp.send(
            "Page.captureScreenshot",
            json!({"format": "png", "clip": {"x": x0 + num(&v["pageX"]), "y": y0 + num(&v["pageY"]),
                   "width": x1 - x0, "height": y1 - y0, "scale": 1}}),
            Some(&self.session),
            SNAPSHOT,
        )?;
        let png = base64::engine::general_purpose::STANDARD
            .decode(shot["data"].as_str().unwrap_or_default())
            .map_err(|_| {
                PageError::Failed("The browser sent a picture that does not open.".into())
            })?;
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let bx = ((left - x0).max(0.0) as u32).min(w - 1);
        let by = ((top - y0).max(0.0) as u32).min(h - 1);
        let bw = ((right.min(x1) - left.max(x0)).round() as u32).clamp(1, w - bx);
        let bh = ((bottom.min(y1) - top.max(y0)).round() as u32).clamp(1, h - by);
        Ok((png, (bx, by, bw, bh)))
    }

    /// Lets file pickers through while `f` runs, because a tool asked for a file; at any other
    /// time a picker is closed with no file.
    pub fn expecting_a_file<T>(&self, f: impl FnOnce() -> T) -> T {
        struct Back<'a>(&'a AtomicBool);
        impl Drop for Back<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        self.worlds.expecting_file.store(true, Ordering::SeqCst);
        let _back = Back(&self.worlds.expecting_file);
        f()
    }

    /// Puts the files the person picked into that one file input; counted as a gesture.
    pub fn set_files(&self, backend: i64, paths: &[PathBuf]) -> Result<(), PageError> {
        let files = paths
            .iter()
            .map(|p| {
                // never the path: the model and outside apps never see one
                p.to_str().map(str::to_string).ok_or_else(|| {
                    PageError::Failed(
                        "A file has a name the browser cannot take. Rename it and pick it again."
                            .into(),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.cdp.act(
            "DOM.setFileInputFiles",
            json!({"files": files, "backendNodeId": backend}),
            Some(&self.session),
            GESTURE,
        )?;
        Ok(())
    }

    /// Answers the open JavaScript dialog: for the person only, never the model.
    pub fn answer_dialog(&self, accept: bool, text: Option<&str>) -> Result<(), PageError> {
        let mut params = json!({ "accept": accept });
        if let Some(t) = text {
            params["promptText"] = json!(t);
        }
        // a frame from another site holds its own dialogs
        let mut sessions = vec![self.session.clone()];
        sessions.extend(
            self.worlds
                .apart
                .lock()
                .unwrap()
                .iter()
                .map(|(_, s, _)| s.clone()),
        );
        let mut last = None;
        for s in sessions {
            match self.cdp.send(
                "Page.handleJavaScriptDialog",
                params.clone(),
                Some(&s),
                READ,
            ) {
                Ok(_) => return Ok(()),
                Err(e) => last = Some(e),
            }
        }
        Err(last.map_or_else(
            || PageError::Failed("No dialog is open.".into()),
            PageError::from,
        ))
    }

    /// `call_on`, for the real-browser tests in tests/browse.rs only.
    #[cfg(feature = "real-browser-tests")]
    #[doc(hidden)]
    pub fn call_on_for_tests(
        &self,
        r: u32,
        function: &str,
        args: &[Value],
    ) -> Result<Value, PageError> {
        self.call_on(r, function, args)
    }

    /// Runs `function` with `this` as the node `@r` means, resolved fresh, in Wilco's world.
    /// Never given model words as `function`.
    pub(crate) fn call_on(
        &self,
        r: u32,
        function: &str,
        args: &[Value],
    ) -> Result<Value, PageError> {
        self.call(&self.held(r)?, function, args)
    }

    /// Runs `function` with `this` as a node already held; its answer by value.
    fn call(&self, h: &Held, function: &str, args: &[Value]) -> Result<Value, PageError> {
        let args: Vec<Value> = args.iter().map(|a| json!({"value": a})).collect();
        value(self.cdp.send(
            "Runtime.callFunctionOn",
            json!({"objectId": h.object, "functionDeclaration": function, "arguments": args,
                   "returnByValue": true}),
            Some(&h.session),
            READ,
        )?)
    }
}

fn nodes_of(mut answer: Value) -> Vec<Value> {
    match answer.get_mut("nodes").map(Value::take) {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    }
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// Words for a sentence of Wilco's: one clean line, at most a name's length.
fn short(s: &str) -> String {
    snapshot::clean(s)
        .chars()
        .take(snapshot::MOST_NAME)
        .collect()
}

fn not_a_choice(label: &str, choices: &[Value], more: u64) -> String {
    let names: Vec<String> = choices
        .iter()
        .filter_map(Value::as_str)
        .map(short)
        .collect();
    if names.is_empty() {
        return format!(
            "\"{}\" is not one of the choices, and there are none.",
            short(label)
        );
    }
    let more = if more > 0 {
        format!(", and {more} more")
    } else {
        String::new()
    };
    format!(
        "\"{}\" is not one of the choices. They are: {}{more}.",
        short(label),
        names.join(", ")
    )
}

fn stopped() -> PageError {
    PageError::Failed("Stopped.".into())
}

/// Which of the page's own nodes have a box that meets the viewport, by backend id
/// (Ruling 6). A node with no box is left out, so it goes with its parent.
fn on_screen(shot: &Value, frame: &str, view: (f64, f64, f64, f64)) -> HashMap<i64, bool> {
    let mut screen = HashMap::new();
    let docs = shot["documents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let strings = shot["strings"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    // the frame id is an index into the shared string table
    let ours = docs.iter().find(|d| {
        d["frameId"]
            .as_u64()
            .and_then(|i| strings.get(i as usize))
            .and_then(Value::as_str)
            == Some(frame)
    });
    let Some(doc) = ours.or(docs.first()) else {
        return screen;
    };
    let backends = doc["nodes"]["backendNodeId"].as_array();
    let index = doc["layout"]["nodeIndex"].as_array();
    let bounds = doc["layout"]["bounds"].as_array();
    let (Some(backends), Some(index), Some(bounds)) = (backends, index, bounds) else {
        return screen;
    };
    for (i, b) in index.iter().zip(bounds) {
        let (Some(i), Some(b)) = (i.as_u64(), b.as_array()) else {
            continue;
        };
        let Some(backend) = backends.get(i as usize).and_then(Value::as_i64) else {
            continue;
        };
        let at: Vec<f64> = b.iter().filter_map(Value::as_f64).collect();
        let Ok(at) = <[f64; 4]>::try_from(at) else {
            continue;
        };
        if let Some(m) = meets(at, view) {
            *screen.entry(backend).or_insert(false) |= m;
        }
    }
    screen
}

/// The secret fields of each document in a DOM snapshot, by frame id: `risk::field_refused`
/// on each element's type, autocomplete and computed `-webkit-text-security`.
fn secret_fields(shot: &Value) -> HashMap<String, HashSet<i64>> {
    let strings = shot["strings"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let text = |i: &Value| {
        i.as_u64()
            .and_then(|i| strings.get(i as usize))
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let empty = Vec::new();
    let mut all = HashMap::new();
    for doc in shot["documents"].as_array().unwrap_or(&empty) {
        let nodes = &doc["nodes"];
        let backends = nodes["backendNodeId"].as_array().unwrap_or(&empty);
        let attributes = nodes["attributes"].as_array().unwrap_or(&empty);
        let mut masked = HashSet::new();
        let index = doc["layout"]["nodeIndex"].as_array().unwrap_or(&empty);
        let styles = doc["layout"]["styles"].as_array().unwrap_or(&empty);
        for (i, style) in index.iter().zip(styles) {
            let security = style.as_array().and_then(|s| s.first()).map(text);
            if security.is_some_and(|s| !s.is_empty() && s != "none") {
                masked.insert(i.as_u64().unwrap_or(u64::MAX) as usize);
            }
        }
        let mut ids = HashSet::new();
        for (i, backend) in backends.iter().enumerate() {
            let mut c = Control {
                masked: masked.contains(&i),
                ..Control::default()
            };
            let pairs = attributes
                .get(i)
                .and_then(Value::as_array)
                .unwrap_or(&empty);
            for pair in pairs.chunks(2) {
                let value = pair.get(1).map(text).unwrap_or_default().to_string();
                match text(&pair[0]).to_ascii_lowercase().as_str() {
                    "type" => c.kind = value,
                    "autocomplete" => c.autocomplete = value,
                    _ => {}
                }
            }
            if let (Some(b), Some(_)) = (backend.as_i64(), risk::field_refused(&c, false)) {
                ids.insert(b);
            }
        }
        all.insert(text(&doc["frameId"]).to_string(), ids);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_fields_are_found_in_a_dom_snapshot() {
        // strings: 0 "f1", 1 "INPUT", 2 "type", 3 "password", 4 "autocomplete", 5 "Billing CC-Name",
        // 6 "none", 7 "disc", 8 "f2", 9 "TEXTAREA", 10 "one-time-code", 11 "text"
        let shot = json!({
            "strings": ["f1", "INPUT", "type", "password", "autocomplete", "Billing CC-Name",
                        "none", "disc", "f2", "TEXTAREA", "one-time-code", "text"],
            "documents": [
                {"frameId": 0,
                 "nodes": {"backendNodeId": [10, 11, 12, 13, 14],
                           "nodeName": [1, 1, 1, 1, 1],
                           "attributes": [[2, 11], [2, 3], [4, 5], [], [2, 3]]},
                 "layout": {"nodeIndex": [0, 1, 2, 3], "styles": [[6], [6], [6], [7]]}},
                {"frameId": 8,
                 "nodes": {"backendNodeId": [10, 20],
                           "nodeName": [9, 9],
                           "attributes": [[4, 10], []]},
                 "layout": {"nodeIndex": [0, 1], "styles": [[6], [6]]}}
            ]
        });
        let hidden = secret_fields(&shot);
        let set = |v: &[i64]| v.iter().copied().collect::<HashSet<i64>>();
        // 14 has no box, so no style: its type still counts
        assert_eq!(hidden["f1"], set(&[11, 12, 13, 14]));
        assert_eq!(hidden["f2"], set(&[10]), "backend ids are per document");
    }

    #[test]
    fn every_way_a_model_quotes_a_ref_works() {
        for s in [
            "@12",
            "ref=12",
            "[ref=12]",
            "[@12]",
            "[12]",
            "12",
            " @12 ",
            "[ ref=12 ]",
        ] {
            assert_eq!(parse_ref(s), Some(12), "{s:?}");
        }
        for s in [
            "",
            "@",
            "#12",
            "button",
            "@12a",
            "ref=-1",
            "[ref=12",
            "@99999999999",
            "@１２",
        ] {
            assert_eq!(parse_ref(s), None, "{s:?}");
        }
    }

    #[test]
    fn until_refuses_a_word_it_does_not_know() {
        assert_eq!(
            waiting("sees", "x", 5).err(),
            Some(PageError::Failed(
                "'sees' is not something to wait for. Use one of appears, gone, url, text, loaded."
                    .into()
            ))
        );
        assert_eq!(
            waiting("text", "", 5).err(),
            Some(PageError::Failed(
                "Waiting for 'text' needs a selector or some text.".into()
            ))
        );
        assert!(waiting("loaded", "", 5).is_ok());
    }

    #[test]
    fn what_a_wait_names_is_quoted_never_code() {
        let (js, _) = waiting("appears", "');document.title='x';('", 5).unwrap();
        assert_eq!(js, "!!document.querySelector(\"');document.title='x';('\")");
        let (js, _) = waiting("text", "\"</script>", 5).unwrap();
        assert!(js.contains(r#".indexOf("\"</script>")"#), "{js}");
    }

    #[test]
    fn wait_is_capped_at_15_seconds() {
        assert_eq!(waiting("loaded", "", 60).unwrap().1, 15);
        assert_eq!(waiting("loaded", "", 3).unwrap().1, 3);
    }

    #[test]
    fn only_web_addresses_are_opened() {
        for ok in [
            "http://linia.test/",
            "https://linia.test/a?b#c",
            "HTTPS://LINIA.TEST/",
        ] {
            assert!(may_open(ok).is_ok(), "{ok}");
        }
        for no in [
            "file:///etc/passwd",
            "chrome://settings",
            "chrome-extension://abc/x.html",
            "data:text/html,<p>hi",
            "javascript:alert(1)",
            "about:blank",
            "about:config",
            "view-source:http://linia.test/",
            "blob:http://linia.test/1",
            "filesystem:http://linia.test/temporary/x",
            "ftp://linia.test/",
            "ws://linia.test/",
        ] {
            let scheme = no.split(':').next().unwrap().to_ascii_lowercase();
            assert_eq!(
                may_open(no),
                Err(PageError::Failed(format!(
                    "Browse opens only http and https addresses, and this one is {scheme}:."
                ))),
                "{no}"
            );
        }
        assert_eq!(
            may_open("linia.test/invoices"),
            Err(PageError::Failed(
                "linia.test/invoices is not a whole web address. Start it with https://.".into()
            ))
        );
    }

    #[test]
    fn a_box_with_no_width_or_no_height_has_no_place() {
        let view = (0.0, 0.0, 1280.0, 800.0);
        assert_eq!(meets([10.0, 10.0, 0.0, 50.0], view), None);
        assert_eq!(meets([10.0, 10.0, 50.0, 0.0], view), None);
        assert_eq!(meets([10.0, 10.0, 50.0, 50.0], view), Some(true));
        assert_eq!(meets([10.0, 900.0, 50.0, 50.0], view), Some(false));
    }

    #[test]
    fn only_the_navigations_own_load_ends_the_wait() {
        let want = Wait::For("new".into());
        assert!(landed(&want, "main", "main", "new"));
        assert!(!landed(&want, "main", "main", "old"), "a stale load");
        assert!(!landed(&want, "main", "child", "new"), "a frame's load");
        let back = Wait::NotFrom("old".into());
        assert!(landed(&back, "main", "main", "earlier"));
        assert!(!landed(&back, "main", "main", "old"));
        assert!(!landed(&back, "main", "child", "earlier"));
        assert!(!landed(&Wait::Nothing, "main", "main", "new"));
    }

    #[test]
    fn the_address_sent_is_the_parsed_one() {
        assert_eq!(
            may_open("HTTPS://LINIA.TEST/a b?q=1#x"),
            Ok("https://linia.test/a%20b?q=1#x".to_string())
        );
    }

    #[test]
    fn a_wrong_choice_lists_the_choices_cleaned() {
        let choices = [json!("September"), json!("Oct\u{202e}ober \"x\" [ref=3]")];
        assert_eq!(
            not_a_choice("Sm\"arch", &choices, 0),
            "\"Sm'arch\" is not one of the choices. They are: September, October 'x' (ref=3)."
        );
        assert_eq!(
            not_a_choice("x", &[json!("a")], 12),
            "\"x\" is not one of the choices. They are: a, and 12 more."
        );
        assert_eq!(
            not_a_choice("x", &[], 0),
            "\"x\" is not one of the choices, and there are none."
        );
        let long = "y".repeat(500);
        assert!(not_a_choice(&long, &[json!("a")], 0)
            .starts_with(&format!("\"{}\" is not", "y".repeat(100))));
    }

    #[test]
    fn counts_read_with_thousands() {
        assert_eq!(thousands(2000), "2,000");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(999), "999");
    }
}
