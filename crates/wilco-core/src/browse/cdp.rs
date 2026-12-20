//! Ports `sw_browser/cdp.py` (superworkspace, MIT, © superbird labs): one pipe to one browser,
//! answers matched by id, events fanned out to listeners, and the gesture tripwire.
//!
//! A deadline belongs to a request, not the pipe: a navigation may take 45 s and a
//! `DOM.resolveNode` may not. Out-of-process frames arrive on the same pipe as flat sessions.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt;
use std::io::{Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// A message longer than this is dropped, not fatal: a screenshot is megabytes, not this.
const MAX_MESSAGE: usize = 64 << 20;
/// A read buffer grown past this by one big message is let go once that message is done.
const BIG_BUFFER: usize = 4 << 20;
/// Messages waiting for the writer; a queue this full means the browser stopped reading.
const QUEUE: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CdpError {
    /// The browser said no: "<message> (<code>)".
    Refused(String),
    /// "<method> did not answer within <s> s. It may still have happened."
    Late(String),
    /// A committing input went out and no answer came: the method.
    MayHaveHappened(String),
    Closed,
}

impl fmt::Display for CdpError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            CdpError::Refused(m) | CdpError::Late(m) => f.write_str(m),
            CdpError::MayHaveHappened(m) => write!(
                f,
                "{m} went out and the browser never answered, so whether the page acted on it is unknown. It has not been sent again. Look at the page."
            ),
            CdpError::Closed => f.write_str("The crew's browser closed."),
        }
    }
}

impl std::error::Error for CdpError {}

type Handler = Arc<dyn Fn(&Value) + Send + Sync>;

struct Listener {
    id: u64,
    event: String,
    session: Option<String>,
    handler: Handler,
}

#[derive(Default)]
struct Waiting {
    /// id -> the answer once it came; an id not here is no longer waited for.
    answers: HashMap<u64, Option<Result<Value, CdpError>>>,
    closed: bool,
}

pub struct Cdp {
    /// To the one writer thread, which owns the pipe to the browser: each message with the
    /// deadline past which it is no longer written (none for `later`).
    queue: SyncSender<(Vec<u8>, Option<Instant>)>,
    waiting: Mutex<Waiting>,
    answered: Condvar,
    next: AtomicU64,
    gestures: AtomicU64,
    listeners: Arc<Mutex<Vec<Listener>>>,
    /// Test hook: the answer to the next mouse release is lost after the browser has it.
    #[cfg(feature = "real-browser-tests")]
    lose_release: std::sync::atomic::AtomicBool,
}

/// A call handed to the pipe by `Cdp::ask`, its answer not yet waited for.
pub struct Asked {
    id: u64,
    end: Instant,
    method: String,
    timeout: Duration,
}

/// Stops listening when dropped.
pub struct Listen {
    list: Weak<Mutex<Vec<Listener>>>,
    id: u64,
}

impl Drop for Listen {
    fn drop(&mut self) {
        if let Some(list) = self.list.upgrade() {
            list.lock().unwrap().retain(|l| l.id != self.id);
        }
    }
}

/// Input that commits to something: by `type`, since one method carries both a wheel turn and a
/// click. Matched as a prefix: a method added to the domain tomorrow is input too.
fn commits(method: &str, params: &Value) -> bool {
    method.starts_with("Input.")
        && !matches!(
            params.get("type").and_then(Value::as_str),
            Some("mouseWheel" | "mouseMoved")
        )
}

fn seconds(d: Duration) -> String {
    if d.subsec_nanos() == 0 {
        d.as_secs().to_string()
    } else {
        format!("{}", d.as_secs_f64())
    }
}

impl Cdp {
    pub fn over(
        from_browser: impl Read + Send + 'static,
        to_browser: impl Write + Send + 'static,
    ) -> Arc<Cdp> {
        let (queue, queued) = sync_channel::<(Vec<u8>, Option<Instant>)>(QUEUE);
        let cdp = Arc::new(Cdp {
            queue,
            waiting: Mutex::new(Waiting::default()),
            answered: Condvar::new(),
            next: AtomicU64::new(1),
            gestures: AtomicU64::new(0),
            listeners: Arc::new(Mutex::new(Vec::new())),
            #[cfg(feature = "real-browser-tests")]
            lose_release: Default::default(),
        });
        let weak = Arc::downgrade(&cdp);
        std::thread::Builder::new()
            .name("cdp-writer".into())
            .spawn(move || {
                let mut out = to_browser;
                // ends when the Cdp is gone (its sender with it) or the pipe breaks
                for (bytes, deadline) in queued {
                    // its sender was already told "late" or "may have happened": it must never land
                    if deadline.is_some_and(|d| Instant::now() >= d) {
                        continue;
                    }
                    if out.write_all(&bytes).and_then(|()| out.flush()).is_err() {
                        if let Some(cdp) = weak.upgrade() {
                            cdp.close();
                        }
                        return;
                    }
                }
            })
            .expect("start the CDP writer");
        let weak = Arc::downgrade(&cdp);
        std::thread::Builder::new()
            .name("cdp-reader".into())
            .spawn(move || read(from_browser, weak))
            .expect("start the CDP reader");
        cdp
    }

    pub fn send(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        let counts = commits(method, &params);
        self.sending(method, params, session, timeout, counts)
    }

    /// A call that is not input and still changes the page (a native select set through
    /// Wilco's world, files put into an input): counted by the tripwire like a click, so
    /// silence means it may have happened.
    pub fn act(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        match self.sending(method, params, session, timeout, true) {
            Err(CdpError::Late(_)) => Err(CdpError::MayHaveHappened(method.to_string())),
            other => other,
        }
    }

    fn sending(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
        counts: bool,
    ) -> Result<Value, CdpError> {
        debug_assert_ne!(
            std::thread::current().name(),
            Some("cdp-reader"),
            "{method}: a listener runs on the reader thread and can only use `later`"
        );
        #[cfg(feature = "real-browser-tests")]
        let release = params["type"] == "mouseReleased";
        let asked = self.asking(method, params, session, timeout)?;
        // counted once it is handed to the pipe, whatever comes back: the page may already have it
        if counts {
            self.gestures.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "real-browser-tests")]
        if release && self.lose_release.swap(false, Ordering::SeqCst) {
            let _ = self.answer(asked);
            return Err(CdpError::Late(format!(
                "{method} did not answer within {} s. It may still have happened.",
                seconds(timeout)
            )));
        }
        self.answer(asked)
    }

    /// The answer to the next mouse release is lost: the browser gets it, Wilco never hears.
    #[cfg(feature = "real-browser-tests")]
    pub fn lose_the_next_release_for_tests(&self) {
        self.lose_release.store(true, Ordering::SeqCst);
    }

    /// Hands a call to the pipe and returns at once; `answer` waits for what it says. Calls
    /// sent after this one are written after it. Never input.
    pub(crate) fn ask(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<Asked, CdpError> {
        debug_assert!(!commits(method, &params), "{method} is input; use gesture");
        self.asking(method, params, session, timeout)
    }

    fn asking(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<Asked, CdpError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        {
            let mut w = self.waiting.lock().unwrap();
            if w.closed {
                return Err(CdpError::Closed);
            }
            w.answers.insert(id, None);
        }
        // the deadline starts here and covers the write
        let now = Instant::now();
        // a timeout too long to add up is as good as none
        let end = now
            .checked_add(timeout)
            .unwrap_or(now + Duration::from_secs(1 << 30));
        if !self.enqueue(id, method, params, session, Some(end)) {
            self.waiting.lock().unwrap().answers.remove(&id);
            return Err(CdpError::Closed);
        }
        Ok(Asked {
            id,
            end,
            method: method.to_string(),
            timeout,
        })
    }

    /// What the browser said to a call handed over by `ask`, waited for until its deadline.
    pub(crate) fn answer(&self, a: Asked) -> Result<Value, CdpError> {
        let mut w = self.waiting.lock().unwrap();
        loop {
            if let Some(Some(_)) = w.answers.get(&a.id) {
                return w.answers.remove(&a.id).flatten().unwrap();
            }
            if w.closed {
                w.answers.remove(&a.id);
                return Err(CdpError::Closed);
            }
            let now = Instant::now();
            if now >= a.end {
                w.answers.remove(&a.id); // a late answer finds nobody and is dropped
                return Err(CdpError::Late(format!(
                    "{} did not answer within {} s. It may still have happened.",
                    a.method,
                    seconds(a.timeout)
                )));
            }
            w = self.answered.wait_timeout(w, a.end - now).unwrap().0;
        }
    }

    /// Like `send`, but once the tripwire counted it, silence means it may have happened.
    pub fn gesture(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        let counts = commits(method, &params);
        match self.send(method, params, session, timeout) {
            Err(CdpError::Late(_)) if counts => Err(CdpError::MayHaveHappened(method.to_string())),
            other => other,
        }
    }

    /// Sent without waiting, errors swallowed: for listeners, which run on the reader thread and
    /// must never call `send`. Never blocks and never drops: a queue too full to take it means the
    /// browser stopped reading, and the connection ends. Never a committing method.
    pub fn later(&self, method: &str, params: Value, session: Option<&str>) {
        if commits(method, &params) {
            debug_assert!(
                false,
                "{method} changes the page; it has to be sent and waited for"
            );
            return;
        }
        if self.waiting.lock().unwrap().closed {
            return;
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.enqueue(id, method, params, session, None);
    }

    /// Asks the browser to close and fails every call, waiting or to come, with `Closed`: for a
    /// browser Wilco cannot trust any more. Its owner then ends the process group.
    pub(crate) fn end(&self) {
        self.later("Browser.close", json!({}), None);
        self.close();
    }

    pub fn when(
        &self,
        event: &str,
        session: Option<&str>,
        f: impl Fn(&Value) + Send + Sync + 'static,
    ) -> Listen {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.listeners.lock().unwrap().push(Listener {
            id,
            event: event.to_string(),
            session: session.map(str::to_string),
            handler: Arc::new(f),
        });
        Listen {
            list: Arc::downgrade(&self.listeners),
            id,
        }
    }

    /// The browser is gone: its pipe closed, or Wilco ended it. Every call fails from now on.
    pub fn closed(&self) -> bool {
        self.waiting.lock().unwrap().closed
    }

    pub fn gestures(&self) -> u64 {
        self.gestures.load(Ordering::Relaxed)
    }

    pub fn listeners(&self) -> usize {
        self.listeners.lock().unwrap().len()
    }

    /// Hands one message to the writer; false (and the connection closed) if it cannot take it.
    fn enqueue(
        &self,
        id: u64,
        method: &str,
        params: Value,
        session: Option<&str>,
        deadline: Option<Instant>,
    ) -> bool {
        let mut m = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            m["sessionId"] = json!(s);
        }
        let mut bytes = serde_json::to_vec(&m).expect("a Value always serializes");
        bytes.push(0);
        match self.queue.try_send((bytes, deadline)) {
            Ok(()) => true,
            // full: the browser stopped reading; disconnected: the pipe broke
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.close();
                false
            }
        }
    }

    fn close(&self) {
        self.waiting.lock().unwrap().closed = true;
        self.answered.notify_all();
    }

    fn deliver(&self, mut m: Value) {
        if let Some(id) = m.get("id").and_then(Value::as_u64) {
            let answer = match m.get("error") {
                Some(e) => Err(CdpError::Refused(format!(
                    "{} ({})",
                    e.get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("refused"),
                    match e.get("code") {
                        Some(Value::String(c)) => c.clone(),
                        Some(c) => c.to_string(),
                        None => "?".to_string(),
                    }
                ))),
                None => Ok(match m.get_mut("result").map(Value::take) {
                    Some(Value::Null) | None => json!({}),
                    Some(r) => r,
                }),
            };
            let mut w = self.waiting.lock().unwrap();
            if let Some(slot @ None) = w.answers.get_mut(&id) {
                *slot = Some(answer);
                drop(w);
                self.answered.notify_all();
            }
            return;
        }
        let Some(method) = m.get("method").and_then(Value::as_str) else {
            return;
        };
        let method = method.to_string();
        let from = m
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string);
        // called outside the lock, so a listener may drop its own Listen
        let handlers: Vec<Handler> = self
            .listeners
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.event == method && (l.session.is_none() || l.session == from))
            .map(|l| l.handler.clone())
            .collect();
        let params = match m.get_mut("params").map(Value::take) {
            Some(Value::Null) | None => json!({}),
            Some(p) => p,
        };
        for h in handlers {
            // a listener must not stop the reader
            let _ = catch_unwind(AssertUnwindSafe(|| h(&params)));
        }
    }
}

fn read(mut from: impl Read, cdp: Weak<Cdp>) {
    let mut chunk = vec![0u8; 64 << 10];
    let mut buf = Vec::new();
    let mut skipping = false; // inside a message already over the cap
    loop {
        let n = match from.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let Some(cdp) = cdp.upgrade() else { return };
        let mut rest = &chunk[..n];
        while let Some(i) = rest.iter().position(|&b| b == 0) {
            if !skipping {
                buf.extend_from_slice(&rest[..i]);
                if let Ok(m) = serde_json::from_slice::<Value>(&buf) {
                    cdp.deliver(m);
                }
            }
            buf.clear();
            if buf.capacity() > BIG_BUFFER {
                buf = Vec::new(); // a screenshot passed: give the memory back
            }
            skipping = false;
            rest = &rest[i + 1..];
        }
        if !skipping {
            buf.extend_from_slice(rest);
            if buf.len() > MAX_MESSAGE {
                buf = Vec::new();
                skipping = true;
            }
        }
    }
    if let Some(cdp) = cdp.upgrade() {
        cdp.close();
    }
}

/// For tests: what reached the browser, each with when it came.
#[cfg(test)]
pub(crate) type Sent = std::sync::mpsc::Receiver<(Value, Instant)>;

/// For tests: the browser's end of a pipe to a `Cdp`. `answers` says what to do with each
/// call: Some(result) or None (silence); events go to the `Cdp` through the third value.
#[cfg(test)]
pub(crate) fn fake_browser(
    answers: impl Fn(&Value) -> Option<Value> + Send + 'static,
) -> (Arc<Cdp>, Sent, impl Fn(Value)) {
    use std::io::BufRead;
    let (cdp_reads, mut to_cdp) = std::io::pipe().unwrap();
    let events = Mutex::new(to_cdp.try_clone().unwrap());
    let tell = move |m: Value| {
        let mut b = serde_json::to_vec(&m).unwrap();
        b.push(0);
        events.lock().unwrap().write_all(&b).unwrap();
    };
    let (from_cdp, cdp_writes) = std::io::pipe().unwrap();
    let cdp = Cdp::over(cdp_reads, cdp_writes);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut from = std::io::BufReader::new(from_cdp);
        loop {
            let mut msg = Vec::new();
            if from.read_until(0, &mut msg).unwrap_or(0) == 0 {
                return;
            }
            msg.pop();
            let asked: Value = serde_json::from_slice(&msg).unwrap();
            // recorded before it is answered, so a caller that has its answer finds it there
            let _ = tx.send((asked.clone(), Instant::now()));
            if let Some(r) = answers(&asked) {
                let mut b = serde_json::to_vec(&json!({"id": asked["id"], "result": r})).unwrap();
                if r.get("error").is_some() {
                    b = serde_json::to_vec(&json!({"id": asked["id"], "error": r["error"]}))
                        .unwrap();
                }
                b.push(0);
                let _ = to_cdp.write_all(&b);
            }
        }
    });
    (cdp, rx, tell)
}

// its pipes time out, which only unix sockets do
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::io::BufReader;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::AtomicUsize;
    use std::thread;

    const LONG: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(100);

    /// The browser's end of the pipe.
    struct Fake {
        from_cdp: BufReader<UnixStream>,
        to_cdp: UnixStream,
    }

    impl Fake {
        fn next(&mut self) -> Value {
            let mut msg = Vec::new();
            self.from_cdp.read_until(0, &mut msg).unwrap();
            assert_eq!(msg.pop(), Some(0), "a message ends with NUL");
            serde_json::from_slice(&msg).unwrap()
        }
        fn raw(&mut self, bytes: &[u8]) {
            self.to_cdp.write_all(bytes).unwrap();
        }
        fn reply(&mut self, m: Value) {
            let mut b = serde_json::to_vec(&m).unwrap();
            b.push(0);
            self.raw(&b);
        }
        fn answer(&mut self, asked: &Value, result: Value) {
            self.reply(json!({"id": asked["id"], "result": result}));
        }
    }

    fn pipe() -> (Arc<Cdp>, Fake) {
        let (cdp_reads, fake_writes) = UnixStream::pair().unwrap();
        let (cdp_writes, fake_reads) = UnixStream::pair().unwrap();
        // a broken Cdp fails the test instead of hanging it
        for s in [&fake_writes, &fake_reads] {
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            s.set_write_timeout(Some(Duration::from_secs(10))).unwrap();
        }
        let cdp = Cdp::over(cdp_reads, cdp_writes);
        (
            cdp,
            Fake {
                from_cdp: BufReader::new(fake_reads),
                to_cdp: fake_writes,
            },
        )
    }

    /// A fake that answers every question with what `f` says, on its own thread.
    fn answering(f: impl Fn(&Value) -> Option<Value> + Send + 'static) -> Arc<Cdp> {
        let (cdp, mut fake) = pipe();
        thread::spawn(move || loop {
            let mut msg = Vec::new();
            if fake.from_cdp.read_until(0, &mut msg).unwrap_or(0) == 0 {
                return;
            }
            msg.pop();
            let asked: Value = serde_json::from_slice(&msg).unwrap();
            if let Some(r) = f(&asked) {
                fake.reply(r);
            }
        });
        cdp
    }

    fn ok(asked: &Value) -> Option<Value> {
        Some(json!({"id": asked["id"], "result": {"method": asked["method"]}}))
    }

    #[test]
    fn an_answer_finds_its_question() {
        let cdp = answering(|a| Some(json!({"id": a["id"], "result": {"product": "Chrome/159"}})));
        let r = cdp
            .send("Browser.getVersion", json!({}), None, LONG)
            .unwrap();
        assert_eq!(r["product"], "Chrome/159");
    }

    #[test]
    fn answers_out_of_order_land_right() {
        let (cdp, mut fake) = pipe();
        let asks: Vec<_> = (0..3)
            .map(|i| {
                let cdp = cdp.clone();
                thread::spawn(move || cdp.send("Runtime.evaluate", json!({"n": i}), None, LONG))
            })
            .collect();
        let mut got: Vec<Value> = (0..3).map(|_| fake.next()).collect();
        got.sort_by_key(|m| m["params"]["n"].as_u64());
        for i in [2, 0, 1] {
            let n = got[i]["params"]["n"].clone();
            fake.answer(&got[i], json!({ "n": n }));
        }
        for (i, t) in asks.into_iter().enumerate() {
            assert_eq!(t.join().unwrap().unwrap()["n"], i);
        }
    }

    #[test]
    fn a_refusal_says_what_the_browser_said() {
        let cdp =
            answering(|a| Some(json!({"id": a["id"], "error": {"code": -1, "message": "no"}})));
        assert_eq!(
            cdp.send("DOM.resolveNode", json!({}), None, LONG),
            Err(CdpError::Refused("no (-1)".into()))
        );
        let named =
            answering(|a| Some(json!({"id": a["id"], "error": {"code": "E1", "message": "no"}})));
        assert_eq!(
            named.send("DOM.resolveNode", json!({}), None, LONG),
            Err(CdpError::Refused("no (E1)".into())),
            "a code that is not a number shows without quotes"
        );
    }

    #[test]
    fn a_deadline_belongs_to_the_request_and_a_late_answer_is_dropped() {
        let (cdp, mut fake) = pipe();
        let slow = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Page.navigate", json!({}), None, SHORT))
        };
        let navigate = fake.next();
        let quick = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("DOM.getDocument", json!({}), None, LONG))
        };
        let document = fake.next();
        fake.answer(&document, json!({"root": 1}));
        assert_eq!(quick.join().unwrap().unwrap()["root"], 1);
        assert_eq!(
            slow.join().unwrap(),
            Err(CdpError::Late(
                "Page.navigate did not answer within 0.1 s. It may still have happened.".into()
            ))
        );
        // the late answer finds nobody; the next question still gets its own answer
        fake.answer(&navigate, json!({"late": true}));
        let next = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Page.reload", json!({}), None, LONG))
        };
        let reload = fake.next();
        fake.answer(&reload, json!({"mine": true}));
        assert_eq!(next.join().unwrap().unwrap(), json!({"mine": true}));
        assert!(
            cdp.waiting.lock().unwrap().answers.is_empty(),
            "nothing left waiting"
        );
    }

    #[test]
    fn events_reach_listeners_and_a_panicking_one_does_not_stop_the_reader() {
        let (cdp, mut fake) = pipe();
        let heard = Arc::new(AtomicUsize::new(0));
        let _bad = cdp.when("Page.loadEventFired", None, |_| panic!("a broken listener"));
        let h = heard.clone();
        let _good = cdp.when("Page.loadEventFired", None, move |p| {
            assert_eq!(p["timestamp"], 1);
            h.fetch_add(1, Ordering::SeqCst);
        });
        fake.reply(json!({"method": "Page.loadEventFired", "params": {"timestamp": 1}}));
        fake.reply(json!({"method": "Page.loadEventFired", "params": {"timestamp": 1}}));
        let t = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Page.enable", json!({}), None, LONG))
        };
        let asked = fake.next();
        fake.answer(&asked, json!({}));
        assert!(t.join().unwrap().is_ok(), "the reader still answers");
        assert_eq!(heard.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_dropped_listener_stops_listening() {
        let (cdp, mut fake) = pipe();
        let heard = Arc::new(AtomicUsize::new(0));
        let h = heard.clone();
        let listen = cdp.when("Page.frameNavigated", None, move |_| {
            h.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(cdp.listeners(), 1);
        drop(listen);
        assert_eq!(cdp.listeners(), 0);
        fake.reply(json!({"method": "Page.frameNavigated", "params": {}}));
        let t = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Page.enable", json!({}), None, LONG))
        };
        let asked = fake.next();
        fake.answer(&asked, json!({}));
        t.join().unwrap().unwrap();
        assert_eq!(heard.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_session_id_is_carried() {
        let (cdp, mut fake) = pipe();
        let mine = Arc::new(AtomicUsize::new(0));
        let m = mine.clone();
        let _l = cdp.when("Page.loadEventFired", Some("s1"), move |_| {
            m.fetch_add(1, Ordering::SeqCst);
        });
        let t = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Page.enable", json!({}), Some("s1"), LONG))
        };
        let asked = fake.next();
        assert_eq!(asked["sessionId"], "s1");
        fake.reply(json!({"method": "Page.loadEventFired", "sessionId": "s2", "params": {}}));
        fake.reply(json!({"method": "Page.loadEventFired", "sessionId": "s1", "params": {}}));
        fake.answer(&asked, json!({}));
        t.join().unwrap().unwrap();
        assert_eq!(
            mine.load(Ordering::SeqCst),
            1,
            "only the session's own events"
        );
        let t = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Browser.getVersion", json!({}), None, LONG))
        };
        let asked = fake.next();
        assert!(asked.get("sessionId").is_none(), "no session, no sessionId");
        fake.answer(&asked, json!({}));
        t.join().unwrap().unwrap();
    }

    #[test]
    fn what_counts_as_a_gesture() {
        for (method, kind, counts) in [
            ("Page.enable", None, false),
            ("Input.dispatchMouseEvent", Some("mouseWheel"), false),
            ("Input.dispatchMouseEvent", Some("mouseMoved"), false),
            ("Input.dispatchMouseEvent", Some("mousePressed"), true),
            ("Input.insertText", None, true),
            ("Input.somethingTheyAddedLater", None, true),
        ] {
            let cdp = answering(ok);
            let params = kind.map_or(json!({}), |k| json!({ "type": k }));
            cdp.send(method, params, None, LONG).unwrap();
            assert_eq!(cdp.gestures(), u64::from(counts), "{method} {kind:?}");
        }
    }

    #[test]
    fn a_gesture_counts_once_whatever_comes_back() {
        let silent = answering(|_| None);
        let press = json!({"type": "mousePressed"});
        assert!(silent
            .gesture("Input.dispatchMouseEvent", press.clone(), None, SHORT)
            .is_err());
        assert_eq!(silent.gestures(), 1);
        let refusing =
            answering(|a| Some(json!({"id": a["id"], "error": {"code": -32000, "message": "no"}})));
        assert_eq!(
            refusing.gesture("Input.dispatchMouseEvent", press, None, LONG),
            Err(CdpError::Refused("no (-32000)".into()))
        );
        assert_eq!(refusing.gestures(), 1);
    }

    #[test]
    fn a_late_gesture_may_have_happened_and_a_late_wheel_does_not() {
        let cdp = answering(|_| None);
        let e = cdp
            .gesture(
                "Input.dispatchKeyEvent",
                json!({"type": "keyDown", "key": "Enter"}),
                None,
                SHORT,
            )
            .unwrap_err();
        assert_eq!(
            e,
            CdpError::MayHaveHappened("Input.dispatchKeyEvent".into())
        );
        assert_eq!(
            e.to_string(),
            "Input.dispatchKeyEvent went out and the browser never answered, so whether the page acted on it is unknown. It has not been sent again. Look at the page."
        );
        let wheel = cdp.gesture(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseWheel"}),
            None,
            SHORT,
        );
        assert!(matches!(wheel, Err(CdpError::Late(_))), "{wheel:?}");
    }

    #[test]
    fn a_closed_pipe_fails_what_was_waiting() {
        let (cdp, mut fake) = pipe();
        let waiting = {
            let cdp = cdp.clone();
            thread::spawn(move || {
                let r = cdp.send("DOM.getDocument", json!({}), None, LONG);
                (r, Instant::now())
            })
        };
        fake.next();
        let closed_at = Instant::now();
        drop(fake);
        let (r, at) = waiting.join().unwrap();
        assert_eq!(r, Err(CdpError::Closed));
        assert!(
            at - closed_at < Duration::from_millis(100),
            "{:?}",
            at - closed_at
        );
        assert_eq!(CdpError::Closed.to_string(), "The crew's browser closed.");
        let t = Instant::now();
        assert_eq!(
            cdp.send("Page.enable", json!({}), None, LONG),
            Err(CdpError::Closed)
        );
        assert!(t.elapsed() < Duration::from_millis(100));
    }

    /// A browser end that hands the reader exactly these reads, in order (None: an interrupted
    /// read), then the end of the pipe.
    /// The first read waits for the gate, so the test's listener is in place before any event.
    struct Reads(
        std::collections::VecDeque<Option<Vec<u8>>>,
        Option<std::sync::mpsc::Receiver<()>>,
    );

    impl Read for Reads {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            if let Some(gate) = self.1.take() {
                let _ = gate.recv();
            }
            match self.0.pop_front() {
                Some(Some(b)) => {
                    into[..b.len()].copy_from_slice(&b);
                    Ok(b.len())
                }
                Some(None) => Err(std::io::ErrorKind::Interrupted.into()),
                None => Ok(0),
            }
        }
    }

    /// The `n` of every `Log.entryAdded`, in order, read until the pipe ends.
    fn heard_from(reads: Vec<Option<&[u8]>>) -> Vec<Value> {
        let (open, gate) = std::sync::mpsc::channel();
        let cdp = Cdp::over(
            Reads(
                reads.into_iter().map(|r| r.map(<[u8]>::to_vec)).collect(),
                Some(gate),
            ),
            std::io::sink(),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let _l = cdp.when("Log.entryAdded", None, move |p| {
            tx.send(p["n"].clone()).unwrap()
        });
        open.send(()).unwrap();
        let end = Instant::now() + LONG;
        let mut w = cdp.waiting.lock().unwrap();
        while !w.closed && Instant::now() < end {
            w = cdp
                .answered
                .wait_timeout(w, Duration::from_millis(10))
                .unwrap()
                .0;
        }
        drop(w);
        rx.try_iter().collect()
    }

    #[test]
    fn messages_split_on_nul_across_reads() {
        let one = br#"{"method":"Log.entryAdded","params":{"n":1}}"#;
        let two_and_three = b"{\"method\":\"Log.entryAdded\",\"params\":{\"n\":2}}\0{\"method\":\"Log.entryAdded\",\"params\":{\"n\":3}}\0";
        let heard = heard_from(vec![
            Some(&one[..10]),
            Some(&one[10..30]),
            Some(&one[30..]),
            Some(b"\0"),
            Some(two_and_three),
        ]);
        assert_eq!(heard, vec![json!(1), json!(2), json!(3)]);
    }

    #[test]
    fn an_interrupted_read_is_tried_again() {
        let heard = heard_from(vec![
            Some(br#"{"method":"Log.entryAdded","#),
            None,
            Some(b"\"params\":{\"n\":1}}\0"),
        ]);
        assert_eq!(heard, vec![json!(1)]);
    }

    #[test]
    fn an_oversized_message_is_dropped() {
        let (cdp, mut fake) = pipe();
        let heard = Arc::new(AtomicUsize::new(0));
        let h = heard.clone();
        let _l = cdp.when("X", None, move |_| {
            h.fetch_add(1, Ordering::SeqCst);
        });
        let feeding = thread::spawn(move || {
            fake.raw(br#"{"method":"X","params":{"s":""#);
            let mb = vec![b'a'; 1 << 20];
            for _ in 0..65 {
                fake.raw(&mb);
            }
            fake.raw(b"\"}}\0");
            fake
        });
        let t = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Page.enable", json!({}), None, Duration::from_secs(30)))
        };
        let mut fake = feeding.join().unwrap();
        let asked = fake.next();
        fake.answer(&asked, json!({"mine": true}));
        assert_eq!(t.join().unwrap().unwrap(), json!({"mine": true}));
        assert_eq!(
            heard.load(Ordering::SeqCst),
            0,
            "the oversized event never fired"
        );
    }

    #[test]
    fn later_sends_without_waiting_and_refuses_a_committing_method() {
        let (cdp, mut fake) = pipe();
        cdp.later("Page.enable", json!({}), Some("s1"));
        let sent = fake.next();
        assert_eq!(
            (sent["method"].as_str(), sent["sessionId"].as_str()),
            (Some("Page.enable"), Some("s1"))
        );
        let refused = catch_unwind(AssertUnwindSafe(|| {
            cdp.later("Input.insertText", json!({"text": "x"}), None)
        }));
        assert_eq!(
            refused.is_err(),
            cfg!(debug_assertions),
            "a debug build says so loudly"
        );
        cdp.later("Page.reload", json!({}), None);
        assert_eq!(
            fake.next()["method"],
            "Page.reload",
            "the committing method never went out"
        );
        assert_eq!(cdp.gestures(), 0);
    }

    /// Runs `f` on a thread; None if it did not finish within `limit` (a hang, not an answer).
    fn within<T: Send + 'static>(
        limit: Duration,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(limit).ok()
    }

    #[test]
    fn later_is_delivered_while_sends_are_in_flight() {
        let (cdp, mut fake) = pipe();
        let continued = Arc::new(AtomicUsize::new(0));
        let c = continued.clone();
        thread::spawn(move || loop {
            let mut msg = Vec::new();
            if fake.from_cdp.read_until(0, &mut msg).unwrap_or(0) == 0 {
                return;
            }
            msg.pop();
            let asked: Value = serde_json::from_slice(&msg).unwrap();
            if asked["method"] == "Fetch.continueRequest" {
                c.fetch_add(1, Ordering::SeqCst);
            } else {
                fake.answer(&asked, json!({}));
            }
        });
        let senders: Vec<_> = (0..8)
            .map(|_| {
                let cdp = cdp.clone();
                thread::spawn(move || {
                    for _ in 0..50 {
                        cdp.send("DOM.getDocument", json!({}), None, LONG).unwrap();
                    }
                })
            })
            .collect();
        for i in 0..200 {
            cdp.later("Fetch.continueRequest", json!({ "requestId": i }), None);
        }
        for t in senders {
            t.join().unwrap();
        }
        let end = Instant::now() + LONG;
        while continued.load(Ordering::SeqCst) < 200 && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            continued.load(Ordering::SeqCst),
            200,
            "every later went out"
        );
    }

    #[test]
    fn a_wedged_browser_ends_sends_and_later_never_waits() {
        // the fake never reads: the pipe fills and every write would block
        let (cdp, _fake) = pipe();
        let big = json!({ "expression": "a".repeat(256 << 10) });
        let c = cdp.clone();
        let ended = within(Duration::from_secs(5), move || {
            (0..4)
                .map(|_| c.send("Runtime.evaluate", big.clone(), None, SHORT))
                .collect::<Vec<_>>()
        })
        .expect("sends hung on a wedged browser");
        assert!(
            ended
                .iter()
                .all(|r| matches!(r, Err(CdpError::Late(_) | CdpError::Closed))),
            "{ended:?}"
        );
        let c = cdp.clone();
        within(Duration::from_secs(1), move || {
            for i in 0..(QUEUE + 10) {
                c.later("Fetch.continueRequest", json!({ "requestId": i }), None);
            }
        })
        .expect("later waited on a wedged browser");
        assert!(
            cdp.waiting.lock().unwrap().closed,
            "a full queue ends the connection"
        );
        let c = cdp.clone();
        let after = within(Duration::from_secs(1), move || {
            c.send("Page.enable", json!({}), None, LONG)
        });
        assert_eq!(after, Some(Err(CdpError::Closed)));
    }

    #[test]
    fn a_wedged_browser_that_closes_is_still_noticed() {
        let (cdp, fake) = pipe();
        let c = cdp.clone();
        let big = json!({ "expression": "a".repeat(1 << 20) });
        let late = within(Duration::from_secs(5), move || {
            c.send("Runtime.evaluate", big, None, SHORT)
        });
        assert!(matches!(late, Some(Err(CdpError::Late(_)))), "{late:?}");
        let Fake { from_cdp, to_cdp } = fake;
        drop(to_cdp); // the browser's output ends while its input is still stuck
        let c = cdp.clone();
        let after = within(Duration::from_secs(1), move || {
            let end = Instant::now() + Duration::from_millis(500);
            loop {
                let r = c.send("Page.enable", json!({}), None, SHORT);
                if r == Err(CdpError::Closed) || Instant::now() > end {
                    return r;
                }
            }
        });
        assert_eq!(after, Some(Err(CdpError::Closed)));
        drop(from_cdp);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_listener_may_not_send_and_wait() {
        let (cdp, mut fake) = pipe();
        let returned = Arc::new(AtomicUsize::new(0));
        let (r, weak) = (returned.clone(), Arc::downgrade(&cdp));
        let _l = cdp.when("Page.loadEventFired", None, move |_| {
            if let Some(cdp) = weak.upgrade() {
                let _ = cdp.send("Page.enable", json!({}), None, SHORT);
                r.fetch_add(1, Ordering::SeqCst);
            }
        });
        fake.reply(json!({"method": "Page.loadEventFired", "params": {}}));
        let t = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Page.reload", json!({}), None, LONG))
        };
        let asked = fake.next();
        assert_eq!(
            asked["method"], "Page.reload",
            "the listener's send never went out"
        );
        fake.answer(&asked, json!({}));
        t.join().unwrap().unwrap();
        assert_eq!(returned.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_unreadable_message_is_dropped() {
        let (cdp, mut fake) = pipe();
        fake.raw(b"{not json\0\xff\xfe\0");
        let t = {
            let cdp = cdp.clone();
            thread::spawn(move || cdp.send("Page.enable", json!({}), None, LONG))
        };
        let asked = fake.next();
        fake.answer(&asked, json!({"fine": true}));
        assert_eq!(t.join().unwrap().unwrap(), json!({"fine": true}));
    }

    #[test]
    fn an_expired_queued_gesture_is_never_written() {
        let (cdp, mut fake) = pipe();
        // a message bigger than the socket buffer holds the writer until the fake reads
        let big = {
            let cdp = cdp.clone();
            let expr = json!({ "expression": "a".repeat(4 << 20) });
            thread::spawn(move || cdp.send("Runtime.evaluate", expr, None, LONG))
        };
        thread::sleep(SHORT);
        let click = cdp.gesture(
            "Input.dispatchMouseEvent",
            json!({"type": "mousePressed"}),
            None,
            SHORT,
        );
        assert_eq!(
            click,
            Err(CdpError::MayHaveHappened("Input.dispatchMouseEvent".into()))
        );
        cdp.later("Page.enable", json!({}), None);
        let first = fake.next();
        assert_eq!(first["method"], "Runtime.evaluate");
        fake.answer(&first, json!({}));
        big.join().unwrap().unwrap();
        assert_eq!(
            fake.next()["method"],
            "Page.enable",
            "the click reported as may have happened never landed"
        );
    }

    #[test]
    fn an_act_through_the_page_counts_and_may_have_happened() {
        let cdp = answering(|_| None);
        let set = json!({"functionDeclaration": "function(){ this.selectedIndex = 1; }"});
        assert_eq!(
            cdp.act("Runtime.callFunctionOn", set, None, SHORT),
            Err(CdpError::MayHaveHappened("Runtime.callFunctionOn".into()))
        );
        assert_eq!(cdp.gestures(), 1);
        let answers = answering(ok);
        answers
            .act("DOM.setFileInputFiles", json!({}), None, LONG)
            .unwrap();
        assert_eq!(answers.gestures(), 1);
    }
}
