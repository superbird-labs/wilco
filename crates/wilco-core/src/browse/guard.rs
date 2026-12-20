//! Held navigations: a tab's main-frame move to a site off the job's list, to a non-web address,
//! or that sends (any method but GET) is paused before a byte of it leaves, until the person says.
//!
//! Also the one owner of `Fetch` in a tab: the guard pauses requests, a session restore pauses
//! responses, and each paused request is answered once, by whoever its stage is routed to.
use super::cdp::{Cdp, CdpError, Listen};
use super::page::{Page, PageError};
use super::sites::{host_of, Sites};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

const CALL: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum HeldKind {
    /// A site off the list (its host, ASCII), or an address that is not http(s) (its scheme).
    NewSite(String),
    /// A main-frame request that sends: a form post, any method but GET.
    Sends,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub id: String,
    pub url: String,
    pub method: String,
    pub kind: HeldKind,
}

/// Who answers paused requests of one stage. Runs on the reader thread: `Cdp::later` only.
pub(super) type Route = Arc<dyn Fn(&Value) + Send + Sync>;

#[derive(Clone, Copy)]
pub(super) enum Stage {
    Request,
    Response,
}

#[derive(Default)]
struct Routes {
    request: Option<Route>,
    response: Option<Route>,
}

/// The one listener for `Fetch.requestPaused` in a tab, and the one place `Fetch.enable` is sent.
pub(super) struct Fetch {
    cdp: Weak<Cdp>,
    session: String,
    routes: Arc<Mutex<Routes>>,
    /// Held while the browser is told the patterns, so two changes never cross. Never the lock
    /// the reader thread takes.
    telling: Mutex<()>,
    _paused: Listen,
}

impl Fetch {
    pub(super) fn new(cdp: &Arc<Cdp>, session: &str) -> Fetch {
        let routes = Arc::new(Mutex::new(Routes::default()));
        let (r, c, s) = (routes.clone(), Arc::downgrade(cdp), session.to_string());
        let paused = cdp.when("Fetch.requestPaused", Some(session), move |p| {
            let response =
                p.get("responseStatusCode").is_some() || p.get("responseErrorReason").is_some();
            let route = {
                let r = r.lock().unwrap();
                if response {
                    r.response.clone()
                } else {
                    r.request.clone()
                }
            };
            match route {
                Some(f) => f(p),
                // paused before the browser heard nobody wants this stage any more
                None => {
                    if let Some(c) = c.upgrade() {
                        go_on(&c, &s, p);
                    }
                }
            }
        });
        Fetch {
            cdp: Arc::downgrade(cdp),
            session: session.to_string(),
            routes,
            telling: Mutex::new(()),
            _paused: paused,
        }
    }

    /// Hands `stage`'s paused requests to `to` (None: they go on), and tells the browser which
    /// stages to pause: Document requests before they are sent, Document responses before they
    /// open.
    pub(super) fn route(&self, stage: Stage, to: Option<Route>) -> Result<(), CdpError> {
        let _one = self.telling.lock().unwrap();
        let patterns = {
            let mut r = self.routes.lock().unwrap();
            match stage {
                Stage::Request => r.request = to,
                Stage::Response => r.response = to,
            }
            let mut p = Vec::new();
            if r.request.is_some() {
                p.push(json!({"urlPattern": "*", "resourceType": "Document", "requestStage": "Request"}));
            }
            if r.response.is_some() {
                p.push(json!({"urlPattern": "*", "resourceType": "Document", "requestStage": "Response"}));
            }
            p
        };
        let c = self.cdp.upgrade().ok_or(CdpError::Closed)?;
        let s = Some(self.session.as_str());
        match patterns.is_empty() {
            true => c.send("Fetch.disable", json!({}), s, CALL),
            false => c.send("Fetch.enable", json!({ "patterns": patterns }), s, CALL),
        }
        .map(|_| ())
    }
}

pub(super) fn go_on(c: &Cdp, session: &str, paused: &Value) {
    c.later(
        "Fetch.continueRequest",
        json!({"requestId": paused["requestId"]}),
        Some(session),
    );
}

/// Why a main-frame request is held, if it is.
fn judge(url: &str, method: &str, sites: &Sites) -> Option<HeldKind> {
    match host_of(url) {
        None => Some(HeldKind::NewSite(
            url.split(':')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase(),
        )),
        Some(h) if !sites.allows(&h) => Some(HeldKind::NewSite(h)),
        Some(_) if method != "GET" => Some(HeldKind::Sends),
        Some(_) => None,
    }
}

#[derive(Default)]
struct Waiting {
    ids: BTreeSet<String>,
    /// The guard is gone: whatever still pauses fails at once.
    dropped: bool,
}

pub struct Guard {
    fetch: Arc<Fetch>,
    waiting: Arc<Mutex<Waiting>>,
}

/// Holds the tab's main-frame requests that are off `sites`, not http(s), or not GET, and hands
/// each to `on_held`, which runs on the reader thread and must not wait: pass it on, then
/// `answer` it. Everything else goes on.
pub fn arm(
    page: &Page,
    sites: Arc<Mutex<Sites>>,
    on_held: impl Fn(Held) + Send + Sync + 'static,
) -> Result<Guard, PageError> {
    Ok(arm_on(&page.fetch, &page.target, sites, on_held, false)?)
}

/// `arm` on a tab the browser holds at its start, which may have no page to answer `Network`
/// yet: that goes in without waiting, ahead of `Fetch`, which the browser answers itself.
pub(super) fn arm_held(
    page: &Page,
    sites: Arc<Mutex<Sites>>,
    on_held: impl Fn(Held) + Send + Sync + 'static,
) -> Result<Guard, PageError> {
    Ok(arm_on(&page.fetch, &page.target, sites, on_held, true)?)
}

/// `arm` on a tab's `Fetch`, whose main frame is `main`.
fn arm_on(
    fetch: &Arc<Fetch>,
    main: &str,
    sites: Arc<Mutex<Sites>>,
    on_held: impl Fn(Held) + Send + Sync + 'static,
    held: bool,
) -> Result<Guard, CdpError> {
    let waiting = Arc::new(Mutex::new(Waiting::default()));
    let (w, c, s, main) = (
        waiting.clone(),
        fetch.cdp.clone(),
        fetch.session.clone(),
        main.to_string(),
    );
    let route: Route = Arc::new(move |p| {
        let Some(c) = c.upgrade() else { return };
        let (url, method) = (
            p["request"]["url"].as_str().unwrap_or_default(),
            p["request"]["method"].as_str().unwrap_or_default(),
        );
        // a frame inside the page loads from wherever it likes, as pictures do
        let kind = match p["frameId"] == main.as_str() {
            // the reader thread never waits: a list in use elsewhere allows nothing, so it asks
            true => match sites.try_lock() {
                Ok(s) => judge(url, method, &s),
                Err(_) => judge(url, method, &Sites::default()),
            },
            false => None,
        };
        let Some(kind) = kind else {
            return go_on(&c, &s, p);
        };
        let id = p["requestId"].as_str().unwrap_or_default().to_string();
        {
            let mut w = w.lock().unwrap();
            if w.dropped {
                drop(w);
                return refuse(&c, &s, &id);
            }
            w.ids.insert(id.clone());
        }
        on_held(Held {
            id,
            url: url.to_string(),
            method: method.to_string(),
            kind,
        });
    });
    // a service worker answering the page's navigations would carry them past the pause: the
    // tab's requests skip service workers (which holds only while Network is on)
    if let Some(c) = fetch.cdp.upgrade() {
        let s = Some(fetch.session.as_str());
        // keeping no bodies: nothing reads them, and the browser would hold up to 100 MB
        let none =
            json!({"maxTotalBufferSize": 0, "maxResourceBufferSize": 0, "maxPostDataSize": 0});
        let bypass = json!({"bypass": true});
        if held {
            // shortcut: sent without waiting, so whether the bypass applies before a held tab's
            // first navigation (rel=noopener, window.open) is untested; the Fetch hold still
            // judges that navigation. Wait for the answers if a worker is seen serving one
            c.later("Network.enable", none, s);
            c.later("Network.setBypassServiceWorker", bypass, s);
        } else {
            c.send("Network.enable", none, s, CALL)?;
            c.send("Network.setBypassServiceWorker", bypass, s, CALL)?;
        }
    }
    fetch.route(Stage::Request, Some(route))?;
    Ok(Guard {
        fetch: fetch.clone(),
        waiting,
    })
}

/// A held navigation that does not go: the page stays where it was.
fn refuse(c: &Cdp, session: &str, id: &str) {
    // Aborted, not BlockedByClient: that one opens the browser's error page in the tab
    c.later(
        "Fetch.failRequest",
        json!({"requestId": id, "errorReason": "Aborted"}),
        Some(session),
    );
}

impl Guard {
    /// Lets a held request go on, or fails it; an id not held (or already answered) is ignored.
    pub fn answer(&self, id: &str, go: bool) {
        if !self.waiting.lock().unwrap().ids.remove(id) {
            return;
        }
        let Some(c) = self.fetch.cdp.upgrade() else {
            return;
        };
        match go {
            true => go_on(&c, &self.fetch.session, &json!({ "requestId": id })),
            false => refuse(&c, &self.fetch.session, id),
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let left = {
            let mut w = self.waiting.lock().unwrap();
            w.dropped = true;
            std::mem::take(&mut w.ids)
        };
        if let Some(c) = self.fetch.cdp.upgrade() {
            for id in left {
                refuse(&c, &self.fetch.session, &id);
            }
        }
        let _ = self.fetch.route(Stage::Request, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::cdp::fake_browser;
    use std::sync::mpsc;
    use std::time::Instant;

    fn paused(id: &str, frame: &str, url: &str, method: &str, response: bool) -> Value {
        let mut p = json!({"requestId": id, "frameId": frame, "resourceType": "Document",
            "request": {"url": url, "method": method}});
        if response {
            p["responseStatusCode"] = json!(200);
        }
        json!({"method": "Fetch.requestPaused", "sessionId": "S", "params": p})
    }

    /// The answers the browser got for each paused request, sorted: (method, request id, reason).
    fn answers(sent: &mpsc::Receiver<(Value, Instant)>) -> Vec<(String, String, String)> {
        std::thread::sleep(Duration::from_millis(300));
        let mut got: Vec<_> = sent
            .try_iter()
            .map(|(m, _)| m)
            .filter(|m| {
                m["method"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("Fetch.")
                    && m["params"]["requestId"].is_string()
            })
            .map(|m| {
                (
                    m["method"].as_str().unwrap().to_string(),
                    m["params"]["requestId"].as_str().unwrap().to_string(),
                    m["params"]["errorReason"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect();
        // the reader and the test answer on two threads: which goes first is not fixed
        got.sort();
        got
    }

    fn patterns(sent: &mpsc::Receiver<(Value, Instant)>) -> Vec<Value> {
        sent.try_iter()
            .map(|(m, _)| m)
            .filter(|m| m["method"] == "Fetch.enable" || m["method"] == "Fetch.disable")
            .map(|m| m["params"]["patterns"].clone())
            .collect()
    }

    #[test]
    fn each_paused_request_is_answered_once_by_its_stage_owner() {
        let (cdp, sent, tell) = fake_browser(|_| Some(json!({})));
        let fetch = Arc::new(Fetch::new(&cdp, "S"));
        let site = Arc::new(Mutex::new(sites()));
        let (held_tx, held_rx) = mpsc::channel();
        let held_tx = Mutex::new(held_tx);
        let guard = arm_on(
            &fetch,
            "T",
            site,
            move |h| {
                held_tx.lock().unwrap().send(h).unwrap();
            },
            false,
        )
        .unwrap();
        let (resp_tx, resp_rx) = mpsc::channel();
        let resp_tx = Mutex::new(resp_tx);
        fetch
            .route(
                Stage::Response,
                Some(Arc::new(move |p: &Value| {
                    resp_tx
                        .lock()
                        .unwrap()
                        .send(p["requestId"].clone())
                        .unwrap();
                })),
            )
            .unwrap();
        let p = patterns(&sent);
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].as_array().unwrap().len(), 2, "{p:?}");
        tell(paused("a", "T", "http://linia.test/", "GET", false));
        tell(paused("b", "T", "http://other.test/", "GET", false));
        tell(paused("c", "F", "http://other.test/frame", "GET", false));
        tell(paused("d", "T", "http://linia.test/", "GET", true));
        tell(paused("e", "T", "http://linia.test/p", "POST", false));
        let held: Vec<Held> = (0..2)
            .map(|_| held_rx.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        assert_eq!(held[0].id, "b");
        assert_eq!(held[0].kind, HeldKind::NewSite("other.test".into()));
        assert_eq!(
            (held[1].id.as_str(), &held[1].kind),
            ("e", &HeldKind::Sends)
        );
        assert_eq!(resp_rx.recv_timeout(Duration::from_secs(5)).unwrap(), "d");
        // the response stage's owner answers d itself; the guard answers its own
        guard.answer("b", true);
        guard.answer("b", false);
        guard.answer("nobody", true);
        let got = answers(&sent);
        assert_eq!(
            got,
            [
                ("Fetch.continueRequest".into(), "a".into(), String::new()),
                ("Fetch.continueRequest".into(), "b".into(), String::new()),
                ("Fetch.continueRequest".into(), "c".into(), String::new()),
            ]
        );
        // dropped: e, never answered, fails; what pauses after goes on, never twice
        drop(guard);
        tell(paused("f", "T", "http://other.test/", "GET", false));
        let got = answers(&sent);
        assert_eq!(
            got,
            [
                ("Fetch.continueRequest".into(), "f".into(), String::new()),
                ("Fetch.failRequest".into(), "e".into(), "Aborted".into()),
            ]
        );
        assert!(held_rx.try_recv().is_err());
        fetch.route(Stage::Response, None).unwrap();
        tell(paused("g", "T", "http://linia.test/", "GET", true));
        assert_eq!(
            answers(&sent),
            [("Fetch.continueRequest".into(), "g".into(), String::new())]
        );
        assert!(resp_rx.try_recv().is_err());
    }

    #[test]
    fn network_keeps_no_bodies_and_workers_are_skipped() {
        let (cdp, sent, _tell) = fake_browser(|_| Some(json!({})));
        let fetch = Arc::new(Fetch::new(&cdp, "S"));
        let _guard = arm_on(&fetch, "T", Arc::new(Mutex::new(sites())), |_| {}, false).unwrap();
        let sent: Vec<Value> = sent.try_iter().map(|(m, _)| m).collect();
        let of = |method: &str| {
            sent.iter()
                .find(|m| m["method"] == method)
                .unwrap_or_else(|| panic!("{method} in {sent:?}"))["params"]
                .clone()
        };
        assert_eq!(
            of("Network.enable"),
            json!({"maxTotalBufferSize": 0, "maxResourceBufferSize": 0, "maxPostDataSize": 0})
        );
        assert_eq!(
            of("Network.setBypassServiceWorker"),
            json!({"bypass": true})
        );
    }

    #[test]
    fn a_busy_list_holds_the_request_and_never_stops_the_reader() {
        let (cdp, sent, tell) = fake_browser(|_| Some(json!({})));
        let fetch = Arc::new(Fetch::new(&cdp, "S"));
        let site = Arc::new(Mutex::new(sites()));
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let guard = arm_on(
            &fetch,
            "T",
            site.clone(),
            move |h| {
                tx.lock().unwrap().send(h).unwrap();
            },
            false,
        )
        .unwrap();
        let busy = site.lock().unwrap();
        tell(paused("a", "T", "http://linia.test/", "GET", false));
        // asked, not let through: the list could not be read
        let h = rx.recv_timeout(Duration::from_secs(2)).expect("held");
        assert_eq!(h.kind, HeldKind::NewSite("linia.test".into()));
        drop(busy);
        guard.answer("a", true);
        assert_eq!(
            answers(&sent),
            [("Fetch.continueRequest".into(), "a".into(), String::new())]
        );
    }

    #[test]
    fn the_browser_is_told_only_the_stages_someone_owns() {
        let (cdp, sent, _) = fake_browser(|_| Some(json!({})));
        let fetch = Arc::new(Fetch::new(&cdp, "S"));
        let guard = arm_on(&fetch, "T", Arc::new(Mutex::new(sites())), |_| {}, false).unwrap();
        fetch
            .route(Stage::Response, Some(Arc::new(|_: &Value| {})))
            .unwrap();
        drop(guard);
        fetch.route(Stage::Response, None).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let stage = |p: &Value| -> Vec<String> {
            p.as_array()
                .into_iter()
                .flatten()
                .map(|x| x["requestStage"].as_str().unwrap().to_string())
                .collect()
        };
        let told: Vec<Vec<String>> = patterns(&sent).iter().map(stage).collect();
        assert_eq!(
            told,
            [
                vec!["Request".to_string()],
                vec!["Request".into(), "Response".into()],
                vec!["Response".into()],
                vec![],
            ]
        );
    }

    fn sites() -> Sites {
        let mut s = Sites::default();
        s.add("linia.test");
        s
    }

    #[test]
    fn what_is_held_and_why() {
        let s = sites();
        assert_eq!(judge("http://linia.test/a", "GET", &s), None);
        assert_eq!(judge("https://app.linia.test/", "GET", &s), None);
        assert_eq!(
            judge("http://other.test/", "GET", &s),
            Some(HeldKind::NewSite("other.test".into()))
        );
        // a new site comes first: its card is the one that adds the site
        assert_eq!(
            judge("http://other.test/", "POST", &s),
            Some(HeldKind::NewSite("other.test".into()))
        );
        assert_eq!(
            judge("http://linia.test/x", "POST", &s),
            Some(HeldKind::Sends)
        );
        assert_eq!(
            judge("http://linia.test/x", "PUT", &s),
            Some(HeldKind::Sends)
        );
        assert_eq!(
            judge("ftp://linia.test/x", "GET", &s),
            Some(HeldKind::NewSite("ftp".into()))
        );
        assert_eq!(
            judge("http://l\u{0456}nia.test/", "GET", &s),
            Some(HeldKind::NewSite("xn--lnia-l9d.test".into()))
        );
    }
}
