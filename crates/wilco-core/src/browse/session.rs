//! Port of superworkspace `sw_browser/cookies.py` and `sw_browser/storage.py` (MIT,
//! © superbird labs): a session taken out of a browser, and put back into another.
//!
//! The person signs in themselves; nothing here is ever given a password. The browsers are the
//! crew's own, each with a fresh profile, so their whole cookie jar is only what was signed into
//! there.
use super::cdp::Cdp;
use super::guard::{go_on, Fetch, Stage};
use super::page::{Page, PageError, WORLD};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::Duration;

const CALL: Duration = Duration::from_secs(30);
/// One tab's storage read, as a page read is.
const READ: Duration = Duration::from_secs(15);
/// Characters of `localStorage` (keys and values) one session keeps at most; an origin that
/// would pass it is left out whole, and named.
pub const MOST_STORAGE: usize = 2_000_000;
/// How long a restore waits for its document to open before it gives up on the tab.
pub const OPENS: Duration = Duration::from_secs(5);
/// How long closing a tab Wilco cannot clean may take before the whole browser goes instead.
const CLOSES: Duration = Duration::from_secs(2);

/// Where sites send a signed-out visitor. A path outlives sign-in form markup.
pub const SIGNED_OUT: [&str; 10] = [
    "/login",
    "/signin",
    "/sign-in",
    "/sign_in",
    "/accounts/login",
    "/i/flow/login",
    "/auth",
    "/session/new",
    "/uas/login",
    // LinkedIn's, for a signed-out visitor to a search or a profile.
    "/authwall",
];

/// Cookies, and what each origin kept in `localStorage`.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Session {
    pub cookies: Vec<Value>,
    pub storage: BTreeMap<String, BTreeMap<String, String>>,
    /// Origins whose storage `take` left out, the whole session's being past `MOST_STORAGE`.
    #[serde(skip)]
    pub left_out: Vec<String>,
}

/// A session is someone's sign-in: logs and panics see how many cookies, never one of them.
impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Session({} cookies)", self.cookies.len())
    }
}

/// Only the fields `Storage.setCookies` accepts: one extra field refuses the whole batch.
/// A session cookie's `expires` (-1) is left out too, or the browser takes it as long expired.
pub fn settable(c: &Value) -> Value {
    const KEEP: [&str; 10] = [
        "name",
        "value",
        "domain",
        "path",
        "secure",
        "httpOnly",
        "sameSite",
        "expires",
        "url",
        "partitionKey",
    ];
    let session = c["session"] == true || c["expires"].as_f64().is_some_and(|e| e <= 0.0);
    let kept: Map<String, Value> = KEEP
        .iter()
        .filter(|k| !(session && **k == "expires"))
        .filter_map(|k| Some((k.to_string(), c.get(*k).filter(|v| !v.is_null())?.clone())))
        .collect();
    Value::Object(kept)
}

/// Where `localStorage` is looked for (spec call 9): each tab's origin, then `https://` and each
/// cookie domain; an opaque or empty origin is left out, and each comes once.
pub fn origins(cookies: &[Value], tab_origins: &[String]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let from_cookies = cookies
        .iter()
        .filter_map(|c| c["domain"].as_str())
        .map(|d| d.trim_start_matches('.'))
        .filter(|d| !d.is_empty())
        .map(|d| format!("https://{}", d.to_lowercase()));
    for o in tab_origins.iter().cloned().chain(from_cookies) {
        if !o.is_empty() && o != "null" && !all.contains(&o) {
            all.push(o);
        }
    }
    all
}

/// The browser's cookies and the `localStorage` of every origin in `origins` that holds
/// something. Only origins with a frame open in `page` answer; the others are left out.
pub fn take(cdp: &Cdp, page: &Page, tab_origins: &[String]) -> Result<Session, String> {
    page.send("DOMStorage.enable", json!({}))
        .map_err(|e| e.to_string())?;
    take_in(cdp, &[page.session.as_str()], tab_origins)
}

/// `take` across tabs: each origin's storage is read in the first of `tabs` (sessions) that
/// answers for it.
pub fn take_in(cdp: &Cdp, tabs: &[&str], tab_origins: &[String]) -> Result<Session, String> {
    let jar = cdp
        .send("Storage.getCookies", json!({}), None, CALL)
        .map_err(|e| e.to_string())?;
    let cookies = match &jar["cookies"] {
        Value::Array(a) => a.clone(),
        _ => Vec::new(),
    };
    let mut open = 0;
    for t in tabs {
        open += cdp
            .send("DOMStorage.enable", json!({}), Some(t), READ)
            .is_ok() as usize;
    }
    if open == 0 && !tabs.is_empty() {
        return Err("The browser's tabs closed before their storage was read.".into());
    }
    let (mut storage, mut left_out, mut used) = (BTreeMap::new(), Vec::new(), 0);
    for origin in origins(&cookies, tab_origins) {
        // an origin the browser holds no frame of has no storage area to read: nothing kept
        let items: BTreeMap<String, String> = tabs
            .iter()
            .filter_map(|t| {
                cdp.send(
                    "DOMStorage.getDOMStorageItems",
                    json!({"storageId": {"securityOrigin": origin, "isLocalStorage": true}}),
                    Some(t),
                    READ,
                )
                .ok()
            })
            .map(|answer| {
                answer["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|pair| Some((pair[0].as_str()?.into(), pair[1].as_str()?.into())))
                    .collect::<BTreeMap<String, String>>()
            })
            .find(|items| !items.is_empty())
            .unwrap_or_default();
        let size: usize = items.iter().map(|(k, v)| k.len() + v.len()).sum();
        if items.is_empty() {
            continue;
        }
        if used + size > MOST_STORAGE {
            left_out.push(origin);
            continue;
        }
        used += size;
        storage.insert(origin, items);
    }
    Ok(Session {
        cookies,
        storage,
        left_out,
    })
}

/// Storage still to be put back, shared by every tab of one browser: each origin goes back in
/// one tab only, the first whose document of it opens. `localStorage` is the profile's, so the
/// others find it there, and a key the site removed in one tab never comes back from another.
#[derive(Clone, Default)]
pub struct Pending(Arc<Mutex<Waiting>>);

#[derive(Default)]
struct Waiting {
    origins: BTreeMap<String, BTreeMap<String, String>>,
    /// Origins a tab took and has not yet seen open.
    held: usize,
}

impl Pending {
    pub fn new(origins: BTreeMap<String, BTreeMap<String, String>>) -> Pending {
        Pending(Arc::new(Mutex::new(Waiting { origins, held: 0 })))
    }

    /// Nothing waits and no tab holds an origin.
    pub fn over(&self) -> bool {
        let w = self.0.lock().unwrap();
        w.origins.is_empty() && w.held == 0
    }

    pub fn waits(&self, origin: &str) -> bool {
        self.0.lock().unwrap().origins.contains_key(origin)
    }

    fn claim(&self, origin: &str) -> Option<BTreeMap<String, String>> {
        let mut w = self.0.lock().unwrap();
        let kept = w.origins.remove(origin)?;
        w.held += 1;
        Some(kept)
    }

    /// A claimed origin is done with: put back for the next document of it unless it `opened`.
    fn done(&self, origin: String, kept: BTreeMap<String, String>, opened: bool) {
        let mut w = self.0.lock().unwrap();
        w.held -= 1;
        if !opened {
            w.origins.insert(origin, kept);
        }
    }
}

/// Puts `s` into a browser before anything is opened in `page`: a page served signed out first
/// may keep that. Cookies go in first. `localStorage` cannot go in before a frame of its origin
/// is open (Task 1), so each origin's keys go back by a script that runs before the page's own,
/// added only while a document of that origin is about to open in the tab and taken away once
/// it has: no other origin's document is ever handed another's keys, and a key the site later
/// removes stays removed. No origin is loaded to do it. The storage still to go back, for the
/// tabs opened later.
pub fn put(cdp: &Cdp, page: &Page, s: &Session, stop: &AtomicBool) -> Result<Pending, String> {
    let stopped = || stop.load(Ordering::SeqCst);
    if stopped() {
        return Err("Stopped.".into());
    }
    if !s.cookies.is_empty() {
        let cookies: Vec<Value> = s.cookies.iter().map(settable).collect();
        cdp.send(
            "Storage.setCookies",
            json!({ "cookies": cookies }),
            None,
            CALL,
        )
        .map_err(|e| e.to_string())?;
    }
    let pending = Pending::new(s.storage.clone());
    put_into(page, &pending, stop)?;
    Ok(pending)
}

/// The storage `pending` still holds goes back in `page` too, a document's frames included.
pub fn put_into(page: &Page, pending: &Pending, stop: &AtomicBool) -> Result<(), String> {
    if pending.over() {
        return Ok(());
    }
    if stop.load(Ordering::SeqCst) {
        return Err("Stopped.".into());
    }
    let (tx, rx) = mpsc::channel();
    let at = Some(page.session.as_str());
    let t = tx.clone();
    let opened = page.cdp.when("Page.frameNavigated", at, move |p| {
        let _ = t.send(Seen::Opened(p.clone()));
    });
    let (weak, session) = (Arc::downgrade(&page.cdp), page.session.clone());
    let (c, s2) = (weak.clone(), session.clone());
    // true once the restore is over; held while a response is handed over or the rest drained,
    // so each is answered once, by the restore or here
    let over = Arc::new(Mutex::new(false));
    let o = over.clone();
    // every document's response waits here a moment, so a script can go in before it opens
    page.fetch
        .route(
            Stage::Response,
            Some(Arc::new(move |p: &Value| {
                let over = o.lock().unwrap();
                if *over || tx.send(Seen::Opening(p.clone())).is_err() {
                    if let Some(c) = c.upgrade() {
                        go_on(&c, &s2, p);
                    }
                }
            })),
        )
        .map_err(|e| e.to_string())?;
    let tab = Tab {
        cdp: weak,
        fetch: page.fetch.clone(),
        session,
        main: page.target.clone(),
        ended: page.ended.clone(),
    };
    let pending = pending.clone();
    std::thread::Builder::new()
        .name("browse-storage".into())
        .spawn(move || {
            restore(&tab, &pending, &rx);
            let _ = tab.fetch.route(Stage::Response, None);
            drop(opened);
            // what paused before the browser heard it goes on, once
            let mut over = over.lock().unwrap();
            *over = true;
            let c = tab.cdp.upgrade();
            for seen in rx.try_iter() {
                if let (Seen::Opening(p), Some(c)) = (seen, &c) {
                    go_on(c, &tab.session, &p);
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

enum Seen {
    /// A document's response, held by `Fetch` before it opens.
    Opening(Value),
    /// A document opened in a frame.
    Opened(Value),
}

pub(super) fn origin_of(url: &str) -> String {
    url::Url::parse(url)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}

/// The script that writes `kept` into `origin`'s storage, read with `JSON.parse` so a key such
/// as `__proto__` is a key like any other.
fn script(origin: &str, kept: &BTreeMap<String, String>) -> String {
    let data = serde_json::to_string(kept).unwrap_or_else(|_| "{}".into());
    format!(
        "(() => {{ if (location.origin !== {}) return; const kept = JSON.parse({}); \
         for (const k of Object.keys(kept)) localStorage.setItem(k, kept[k]); }})();",
        Value::from(origin),
        Value::from(data)
    )
}

/// Holds each origin's script in the tab only from its main-frame document's response to that
/// document opening, until every origin has been put back or the browser is gone.
/// The tab a restore works in.
struct Tab {
    cdp: Weak<Cdp>,
    fetch: Arc<Fetch>,
    session: String,
    main: String,
    ended: Arc<Mutex<Option<String>>>,
}

/// Whether a held main-frame response will open a document: not a redirect, not empty (204,
/// 205), not a download.
fn opens_a_document(p: &Value) -> bool {
    let status = p["responseStatusCode"].as_u64().unwrap_or(0);
    let attachment = p["responseHeaders"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|h| {
            h["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case("content-disposition"))
                && h["value"]
                    .as_str()
                    .is_some_and(|v| v.trim_start().to_lowercase().starts_with("attachment"))
        });
    !(300..400).contains(&status) && !matches!(status, 204 | 205) && !attachment
}

/// An origin a tab took from `Pending`: its keys, the script holding them, the frame it is for.
struct Held {
    origin: String,
    kept: BTreeMap<String, String>,
    id: String,
    frame: String,
}

fn restore(tab: &Tab, pending: &Pending, rx: &mpsc::Receiver<Seen>) {
    let mut held = None;
    restoring(tab, pending, rx, &mut held);
    // the tab or the browser went first: another tab may still put it back
    if let Some(h) = held {
        pending.done(h.origin, h.kept, false);
    }
}

fn restoring(tab: &Tab, pending: &Pending, rx: &mpsc::Receiver<Seen>, held: &mut Option<Held>) {
    let (cdp, session, main) = (&tab.cdp, tab.session.as_str(), tab.main.as_str());
    let call = |c: &Cdp, m: &str, p: Value| c.send(m, p, Some(session), CALL);
    let unscript = |c: &Cdp, h: Held, opened: bool| {
        let _ = call(
            c,
            "Page.removeScriptToEvaluateOnNewDocument",
            json!({ "identifier": h.id }),
        );
        pending.done(h.origin, h.kept, opened);
    };
    while held.is_some() || !pending.over() {
        let seen = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(seen) => seen,
            Err(mpsc::RecvTimeoutError::Timeout) if cdp.strong_count() > 0 => continue,
            Err(_) => return,
        };
        let Some(c) = cdp.upgrade() else { return };
        match seen {
            Seen::Opening(p) => {
                let origin = origin_of(p["request"]["url"].as_str().unwrap_or_default());
                // a document of another origin (any frame) never opens while the script is in
                if held.as_ref().is_some_and(|h| h.origin != origin) {
                    unscript(&c, held.take().unwrap(), false);
                }
                // the tab's own document or one of its frames' (a frame of another site runs
                // apart, with storage of its own under the tab's site, so nothing of this is its)
                let claimed = match held.is_none() && opens_a_document(&p) {
                    true => pending.claim(&origin),
                    false => None,
                };
                if let Some(kept) = claimed {
                    // the browser holds the script for the document until it opens, so it answers
                    // only once the response below is let go: asked first, waited for after
                    let asked = c.ask(
                        "Page.addScriptToEvaluateOnNewDocument",
                        json!({"source": script(&origin, &kept), "worldName": WORLD}),
                        Some(session),
                        OPENS,
                    );
                    c.later(
                        "Fetch.continueRequest",
                        json!({"requestId": p["requestId"]}),
                        Some(session),
                    );
                    let id = asked.and_then(|a| c.answer(a)).ok();
                    let frame = p["frameId"].as_str().unwrap_or_default().to_string();
                    match id.and_then(|a| a["identifier"].as_str().map(String::from)) {
                        Some(id) => {
                            *held = Some(Held {
                                origin,
                                kept,
                                id,
                                frame,
                            })
                        }
                        // the script may land in whatever opens next, and cannot be taken back:
                        // the tab goes, and its scripts with it
                        None => {
                            pending.done(origin.clone(), kept, false);
                            *tab.ended.lock().unwrap() = Some(format!(
                                "Wilco closed the tab: the saved login for {origin} could not be put back safely. Open the page again."
                            ));
                            let closed = c.send(
                                "Target.closeTarget",
                                json!({ "targetId": main }),
                                None,
                                CLOSES,
                            );
                            // a tab that may still hold the script cannot be left open
                            if closed.is_err() {
                                c.end();
                            }
                            return;
                        }
                    }
                    continue;
                }
                let _ = call(
                    &c,
                    "Fetch.continueRequest",
                    json!({"requestId": p["requestId"]}),
                );
            }
            Seen::Opened(p) => {
                let frame = &p["frame"];
                let id = frame["id"].as_str().unwrap_or_default();
                // its own frame opened, or the tab's page did, which takes every frame with it
                let ends = |h: &Held| h.frame == id || frame.get("parentId").is_none();
                if held.as_ref().is_some_and(ends) {
                    let h = held.take().unwrap();
                    let same = h.frame == id
                        && origin_of(frame["url"].as_str().unwrap_or_default()) == h.origin;
                    unscript(&c, h, same);
                }
            }
        }
    }
}

/// The sites the session's cookies are for, without the leading dot, each once.
pub fn domains(s: &Session) -> Vec<String> {
    let mut d: Vec<String> = s
        .cookies
        .iter()
        .filter_map(|c| c["domain"].as_str())
        .map(|d| d.trim_start_matches('.').to_lowercase())
        .filter(|d| !d.is_empty())
        .collect();
    d.sort();
    d.dedup();
    d
}

/// Spec call 10: expired only when every cookie for `home` has a time and that time has passed.
/// A session cookie never expires here; a login with no cookie for `home` is not called expired.
pub fn expired(s: &Session, home: &str, now: u64) -> bool {
    let home = home.to_lowercase();
    let mut theirs = s.cookies.iter().filter(|c| {
        let d = c["domain"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches('.')
            .to_lowercase();
        !d.is_empty() && (home == d || home.ends_with(&format!(".{d}")))
    });
    let dead = |c: &Value| {
        let e = c["expires"].as_f64().unwrap_or(-1.0);
        c["session"] != true && e > 0.0 && e <= now as f64
    };
    let mut any = false;
    let all_dead = theirs.all(|c| {
        any = true;
        dead(c)
    });
    any && all_dead
}

/// That route or inside it, never a bare prefix: `/auth` is not `/authorize`. A false alarm
/// would stop a job on a page where the person is signed in.
pub fn under(path: &str, base: &str) -> bool {
    let base = base.trim_end_matches('/');
    path.trim_end_matches('/') == base || path.starts_with(&format!("{base}/"))
}

/// Why the page looks signed out (a sign-in path, a password field), as a sentence, or None.
/// Read in Wilco's world of every frame, so a page cannot hide its password box from it, nor
/// by putting the form in a frame.
pub fn looks_signed_out(page: &Page) -> Result<Option<String>, PageError> {
    let path = page
        .evaluate("location.pathname")?
        .as_str()
        .unwrap_or_default()
        .to_string();
    if let Some(landed) = SIGNED_OUT.iter().find(|b| under(&path, b)) {
        return Ok(Some(format!(
            "The page went to {landed}, its sign-in page."
        )));
    }
    let password = "window.__sw.all('input').some((e) => \
        (Element.prototype.getAttribute.call(e, 'type') || '').toLowerCase() === 'password' \
        || window.__sw.masked(e))";
    if page.any_frame(password)? {
        return Ok(Some("The page asks for a password.".into()));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::cdp::fake_browser;
    use crate::browse::guard::Fetch;
    use std::time::Instant;

    /// A restore for linia.test whose browser never answers the script: one document of
    /// linia.test about to open in the main frame. Returns what reached the browser and why the tab ended.
    fn never_scripted(
        close: impl Fn() -> Option<Value> + Send + 'static,
    ) -> (Arc<Cdp>, Vec<(Value, Instant)>, Option<String>) {
        let (cdp, sent, _) = fake_browser(move |a| match a["method"].as_str() {
            Some("Page.addScriptToEvaluateOnNewDocument") => None,
            Some("Target.closeTarget") => close(),
            _ => Some(json!({})),
        });
        let ended = Arc::new(Mutex::new(None));
        let tab = Tab {
            cdp: Arc::downgrade(&cdp),
            fetch: Arc::new(Fetch::new(&cdp, "S")),
            session: "S".into(),
            main: "T".into(),
            ended: ended.clone(),
        };
        let (tx, rx) = mpsc::channel();
        tx.send(Seen::Opening(json!({"requestId": "r1", "frameId": "T",
            "request": {"url": "http://linia.test/", "method": "GET"},
            "responseStatusCode": 200, "responseHeaders": []})))
            .unwrap();
        let pending = kept(&[("http://linia.test", "token", "tok")]);
        let started = Instant::now();
        restore(&tab, &pending, &rx);
        assert!(started.elapsed() < OPENS + CLOSES + Duration::from_secs(1));
        // what reached the browser by then
        std::thread::sleep(Duration::from_millis(200));
        let seen: Vec<_> = sent.try_iter().collect();
        let close = seen
            .iter()
            .find(|(m, _)| m["method"] == "Target.closeTarget")
            .unwrap_or_else(|| panic!("no closeTarget in {:?}", methods(&seen)));
        assert_eq!(close.0["params"]["targetId"], "T");
        assert!(close.1 - started < OPENS + Duration::from_secs(1));
        let why = ended.lock().unwrap().clone();
        (cdp, seen, why)
    }

    fn kept(pairs: &[(&str, &str, &str)]) -> Pending {
        let mut m: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for (o, k, v) in pairs {
            m.entry(o.to_string())
                .or_default()
                .insert(k.to_string(), v.to_string());
        }
        Pending::new(m)
    }

    fn tab_on(cdp: &Arc<Cdp>, session: &str, main: &str) -> Tab {
        Tab {
            cdp: Arc::downgrade(cdp),
            fetch: Arc::new(Fetch::new(cdp, session)),
            session: session.into(),
            main: main.into(),
            ended: Arc::default(),
        }
    }

    fn opening(id: &str, frame: &str, url: &str) -> Seen {
        Seen::Opening(json!({"requestId": id, "frameId": frame,
            "request": {"url": url, "method": "GET"},
            "responseStatusCode": 200, "responseHeaders": []}))
    }

    fn opened(frame: &str, parent: Option<&str>, url: &str) -> Seen {
        let mut f = json!({"id": frame, "url": url});
        if let Some(p) = parent {
            f["parentId"] = p.into();
        }
        Seen::Opened(json!({ "frame": f }))
    }

    /// Waits for the call `method` on `session` among what reached the browser, kept in `log`.
    fn sent_on(
        sent: &super::super::cdp::Sent,
        log: &mut Vec<Value>,
        method: &str,
        session: &str,
    ) -> Value {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            log.extend(sent.try_iter().map(|(m, _)| m));
            if let Some(m) = log
                .iter()
                .find(|m| m["method"] == method && m["sessionId"] == session)
            {
                return m.clone();
            }
            assert!(Instant::now() < end, "no {method} on {session} in {log:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn scripting() -> (Arc<Cdp>, super::super::cdp::Sent) {
        let (cdp, sent, _) = fake_browser(|a| match a["method"].as_str() {
            Some("Page.addScriptToEvaluateOnNewDocument") => Some(json!({"identifier": "1"})),
            _ => Some(json!({})),
        });
        (cdp, sent)
    }

    #[test]
    fn an_origin_goes_back_in_one_tab_only() {
        // p1 and a popup both wait on linia.test: once p1's document of it opened, the popup's
        // never gets the keys again (the site may have removed one meanwhile)
        let (cdp, sent) = scripting();
        let pending = kept(&[("http://linia.test", "token", "tok-ana-7")]);
        let (t1, r1) = mpsc::channel();
        let (t2, r2) = mpsc::channel();
        let (p1, popup) = (tab_on(&cdp, "S1", "T1"), tab_on(&cdp, "S2", "T2"));
        let (k1, k2) = (pending.clone(), pending.clone());
        let a = std::thread::spawn(move || restore(&p1, &k1, &r1));
        let b = std::thread::spawn(move || restore(&popup, &k2, &r2));
        let mut log = vec![];
        t1.send(opening("r1", "T1", "http://linia.test/")).unwrap();
        sent_on(
            &sent,
            &mut log,
            "Page.addScriptToEvaluateOnNewDocument",
            "S1",
        );
        t1.send(opened("T1", None, "http://linia.test/")).unwrap();
        sent_on(
            &sent,
            &mut log,
            "Page.removeScriptToEvaluateOnNewDocument",
            "S1",
        );
        // the popup's restore may be over already: nothing waits any more
        let _ = t2.send(opening("r2", "T2", "http://linia.test/"));
        a.join().unwrap();
        b.join().unwrap();
        log.extend(sent.try_iter().map(|(m, _)| m));
        assert!(
            !log.iter()
                .any(|m| m["method"] == "Page.addScriptToEvaluateOnNewDocument"
                    && m["sessionId"] == "S2"),
            "{log:?}"
        );
        assert!(pending.over());
    }

    #[test]
    fn a_frame_of_another_origin_gets_its_storage_back() {
        let (cdp, sent) = scripting();
        let pending = kept(&[("http://auth.linia.test", "device", "d-1")]);
        let (tx, rx) = mpsc::channel();
        let (t, k) = (tab_on(&cdp, "S", "T"), pending.clone());
        let done = std::thread::spawn(move || restore(&t, &k, &rx));
        let mut log = vec![];
        tx.send(opened("T", None, "http://linia.test/sign-in.html"))
            .unwrap();
        tx.send(opening("r1", "F1", "http://auth.linia.test/"))
            .unwrap();
        let script = sent_on(
            &sent,
            &mut log,
            "Page.addScriptToEvaluateOnNewDocument",
            "S",
        );
        assert!(script["params"]["source"].as_str().unwrap().contains("d-1"));
        tx.send(opened("F1", Some("T"), "http://auth.linia.test/"))
            .unwrap();
        sent_on(
            &sent,
            &mut log,
            "Page.removeScriptToEvaluateOnNewDocument",
            "S",
        );
        done.join().unwrap();
        assert!(pending.over());
    }

    #[test]
    fn a_frame_that_never_opens_gives_its_origin_back() {
        // the tab's next page drops the frame: its keys wait for the next document of theirs
        let (cdp, sent) = scripting();
        let pending = kept(&[("http://auth.linia.test", "device", "d-1")]);
        let (tx, rx) = mpsc::channel();
        let (t, k) = (tab_on(&cdp, "S", "T"), pending.clone());
        let done = std::thread::spawn(move || restore(&t, &k, &rx));
        let mut log = vec![];
        tx.send(opening("r1", "F1", "http://auth.linia.test/"))
            .unwrap();
        sent_on(
            &sent,
            &mut log,
            "Page.addScriptToEvaluateOnNewDocument",
            "S",
        );
        tx.send(opened("T", None, "http://linia.test/")).unwrap();
        sent_on(
            &sent,
            &mut log,
            "Page.removeScriptToEvaluateOnNewDocument",
            "S",
        );
        assert!(pending.waits("http://auth.linia.test"));
        drop(tx);
        drop(cdp);
        done.join().unwrap();
    }

    fn methods(seen: &[(Value, Instant)]) -> Vec<String> {
        seen.iter()
            .map(|(m, _)| m["method"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    #[test]
    fn a_script_never_answered_closes_the_tab() {
        let (cdp, seen, why) = never_scripted(|| Some(json!({"success": true})));
        let m = methods(&seen);
        assert!(why.is_some_and(|w| w.starts_with("Wilco closed the tab")));
        // the tab went, not the browser
        assert!(!m.contains(&"Browser.close".to_string()), "{m:?}");
        assert!(cdp
            .send("Browser.getVersion", json!({}), None, OPENS)
            .is_ok());
    }

    #[test]
    fn a_tab_that_will_not_close_ends_the_browser() {
        for answer in [
            Some(json!({"error": {"code": -32000, "message": "No target"}})),
            None,
        ] {
            let (cdp, seen, why) = never_scripted(move || answer.clone());
            let m = methods(&seen);
            assert!(m.contains(&"Target.closeTarget".to_string()), "{m:?}");
            assert!(m.contains(&"Browser.close".to_string()), "{m:?}");
            assert!(why.is_some());
            // every call after says the browser closed
            assert_eq!(
                cdp.send("Browser.getVersion", json!({}), None, OPENS),
                Err(super::super::cdp::CdpError::Closed)
            );
        }
    }

    #[test]
    fn a_cookie_is_trimmed_to_what_can_be_set_back() {
        assert_eq!(
            settable(
                &json!({"name": "a", "value": "b", "domain": ".x.test", "size": 12,
                "session": true, "expires": -1, "priority": "Medium", "sourcePort": 443,
                "partitionKey": null})
            ),
            json!({"name": "a", "value": "b", "domain": ".x.test"})
        );
        let kept = json!({"name": "sid", "value": "v", "domain": "linia.test", "path": "/",
            "secure": true, "httpOnly": true, "sameSite": "Lax", "expires": 1_900_000_000.5,
            "partitionKey": {"topLevelSite": "https://linia.test", "hasCrossSiteAncestor": false}});
        let mut more = kept.clone();
        more["session"] = json!(false);
        more["sourceScheme"] = json!("Secure");
        assert_eq!(settable(&more), kept);
    }

    #[test]
    fn debug_never_prints_a_cookie() {
        let s = Session {
            cookies: vec![
                json!({"name": "s3cr3t-name", "value": "s3cr3t", "domain": "linia.test"}),
            ],
            storage: BTreeMap::from([(
                "http://linia.test".into(),
                BTreeMap::from([("token".into(), "s3cr3t".into())]),
            )]),
            left_out: vec!["s3cr3t".into()],
        };
        let said = format!("{s:?} {s:#?} {:?}", Some(&s));
        assert!(!said.contains("s3cr3t"), "{said}");
        assert_eq!(format!("{s:?}"), "Session(1 cookies)");
    }

    fn cookie(domain: &str, expires: f64) -> Value {
        json!({"name": "c", "value": "v", "domain": domain, "expires": expires,
               "session": expires < 0.0})
    }

    #[test]
    fn expired_only_when_every_home_cookie_has() {
        let now = 1_800_000_000;
        let s = |c: Vec<Value>| Session {
            cookies: c,
            ..Default::default()
        };
        let live = now as f64 + 3600.0;
        let dead = now as f64 - 3600.0;
        // a session cookie never runs out on its own
        assert!(!expired(
            &s(vec![cookie(".linia.test", -1.0)]),
            "linia.test",
            now
        ));
        assert!(!expired(
            &s(vec![
                cookie("linia.test", live),
                cookie(".linia.test", dead)
            ]),
            "linia.test",
            now
        ));
        assert!(expired(
            &s(vec![
                cookie("linia.test", dead),
                cookie(".linia.test", now as f64)
            ]),
            "linia.test",
            now
        ));
        // another site's live cookie does not keep this one; a parent domain's covers it
        assert!(expired(
            &s(vec![
                cookie("other.test", live),
                cookie(".linia.test", dead)
            ]),
            "app.linia.test",
            now
        ));
        assert!(!expired(
            &s(vec![cookie("other.test", dead), cookie("Linia.test", live)]),
            "LINIA.test",
            now
        ));
        // nothing for home: not called expired; "alinia.test" is not under "linia.test"
        assert!(!expired(
            &s(vec![cookie("other.test", dead)]),
            "linia.test",
            now
        ));
        assert!(!expired(
            &s(vec![cookie("linia.test", dead)]),
            "alinia.test",
            now
        ));
        assert!(!expired(&s(vec![]), "linia.test", now));
    }

    #[test]
    fn a_sign_in_path_is_a_path_not_a_prefix() {
        let signed_out = |p: &str| SIGNED_OUT.iter().any(|b| under(p, b));
        for p in [
            "/authorize",
            "/authors/ada",
            "/auth0/callback",
            "/logins",
            "/sign-international",
            "/",
            "",
        ] {
            assert!(!signed_out(p), "{p}");
        }
        for p in [
            "/auth",
            "/auth/",
            "/auth/start",
            "/login",
            "/login/",
            "/i/flow/login",
            "/authwall",
        ] {
            assert!(signed_out(p), "{p}");
        }
    }

    #[test]
    fn domains_are_bare_and_once() {
        let s = Session {
            cookies: vec![
                cookie(".linia.test", -1.0),
                cookie("linia.test", -1.0),
                cookie("auth.linia.test", -1.0),
            ],
            ..Default::default()
        };
        assert_eq!(domains(&s), ["auth.linia.test", "linia.test"]);
    }

    #[test]
    fn storage_is_looked_for_in_tabs_and_https_cookie_domains() {
        let cookies = [
            cookie(".linia.test", -1.0),
            cookie("auth.linia.test", -1.0),
            cookie("linia.test", -1.0),
        ];
        let tabs = [
            "http://linia.test".to_string(),
            "null".into(),
            String::new(),
            "http://linia.test".into(),
        ];
        assert_eq!(
            origins(&cookies, &tabs),
            [
                "http://linia.test",
                "https://linia.test",
                "https://auth.linia.test"
            ]
        );
    }
}
