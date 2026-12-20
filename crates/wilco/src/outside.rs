//! Outside agents on this computer drive the crew's browser: `POST /wilco/browse/<verb>` runs
//! Browse's own tools as `Caller::Outside`, the caller is the loop, and every action waits for
//! the person's card in the panel. An outside session takes the one job slot.
use crate::app::Shared;
use crate::working::{Trail, Working};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use wilco_core::ask::Piece;
use wilco_core::browse::{self, Caller, Slot};
use wilco_core::gateway::BrowseHook;
use wilco_core::work::{self, Approval, Asked, Tool};

/// An outside card unanswered this long is a no.
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// An outside session ends after this long with no call.
pub(crate) const IDLE: Duration = Duration::from_secs(600);
const RUNNING: &str = "A job is running. Wait for it or stop it.";
const SAID_NO: &str = "The person said no.";
const NO_ANSWER: &str = "No answer in 60 seconds counts as no.";
const STOPPED: &str = "Stopped.";
const IN_USE: &str = "The person is using the browser.";
const CUT: &str = "cut here; scroll for the rest";

/// Browse's tools for a caller, on the crew's slot.
type Tools = Box<dyn Fn(Arc<Slot>, Caller) -> Vec<Box<dyn Tool>> + Send + Sync>;
/// Opens the crew's browser on the private desk for a new session.
type Browser = Box<dyn Fn(&Shared) -> Result<(), String> + Send + Sync>;

/// The tool an outside verb runs (`close` runs none).
fn tool_of(verb: &str) -> &str {
    match verb {
        "open" => "go",
        v => v,
    }
}

struct Session {
    caller: String,
    tools: Vec<Arc<dyn Tool>>,
    stop: Arc<AtomicBool>,
    answers: mpsc::Receiver<(String, bool)>,
    steps: usize,
    last: Instant,
    started: Instant,
    trail: Trail,
}

pub(crate) struct Outside {
    session: Mutex<Option<Session>>,
    /// For the panel: `Begin`, the trail's pieces, `End`.
    show: Box<dyn Fn(Value) + Send + Sync>,
    browser: Browser,
    tools: Tools,
    /// Where Sessions are kept.
    sheets: PathBuf,
    within: Duration,
    idle: Duration,
}

/// The app's handler for the gateway's Browse route, and the thread that ends a session at Stop
/// or after 10 minutes with no call.
pub(crate) fn hook(app: AppHandle) -> BrowseHook {
    let a = app.clone();
    let outside = Arc::new(Outside {
        session: Mutex::new(None),
        show: Box::new(move |p| to_panel(&a, p)),
        browser: Box::new(|state| {
            let desk = crate::working::desk_now(state)?;
            // only what the caller opens, each with its card: nothing typed counts as allowed
            crate::browse::crew_for_outside(state, &desk)
        }),
        tools: Box::new(browse::tools),
        sheets: wilco_core::sheets::root(),
        within: ANSWER_WITHIN,
        idle: IDLE,
    });
    let (o, a) = (outside.clone(), app.clone());
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        o.tick(&a.state::<Shared>());
    });
    Arc::new(move |verb, args, caller| outside.call(&app.state::<Shared>(), verb, args, caller))
}

/// A card opens the panel when it is hidden; hiding it again says no.
fn to_panel(app: &AppHandle, p: Value) {
    if p["kind"] == "Approve" && !crate::panel::OPEN.load(Ordering::SeqCst) {
        let _ = app.run_on_main_thread(|| crate::panel::set_open(true));
    }
    let _ = tauri::Emitter::emit(app, "outside", p);
}

/// Snapshot text cut to `max` characters, its frame's closing line kept.
fn capped(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let (body, end) = text.rsplit_once('\n').unwrap_or((text, ""));
    let room = max.saturating_sub(end.chars().count() + CUT.len() + 2);
    let keep: String = body.chars().take(room).collect();
    format!("{keep}\n{CUT}\n{end}")
}

impl Outside {
    fn show(&self, p: &Piece) {
        (self.show)(serde_json::to_value(p).unwrap_or_default());
    }

    /// A trail piece: shown, and kept for Sessions.
    fn trail(&self, x: &mut Session, p: Piece) {
        x.trail.see(&p);
        self.show(&p);
    }

    /// One call from an outside agent, answered in plain text.
    pub(crate) fn call(
        &self,
        state: &Shared,
        verb: &str,
        args: Value,
        caller: &str,
    ) -> Result<String, String> {
        let caller = match wilco_core::docs::clean_name(caller).trim() {
            "" => "An app".to_string(),
            c => c.to_string(),
        };
        let mut s = self.session.lock().unwrap();
        // stopped while no call came: that session is over
        if let Some(x) = s.take_if(|x| x.stop.load(Ordering::SeqCst)) {
            self.end(state, x, STOPPED);
        }
        // another app's calls while this session runs: its cards would name the wrong app
        if s.as_ref().is_some_and(|x| x.caller != caller) {
            return Err(RUNNING.into());
        }
        if verb == "close" {
            return Ok(match s.take() {
                Some(x) => {
                    self.end(state, x, "Closed.");
                    "Closed.".into()
                }
                None => "No Browse session is open.".into(),
            });
        }
        if s.is_none() {
            *s = Some(self.begin(state, &caller)?);
        }
        let x = s.as_mut().expect("a session");
        x.last = Instant::now();
        let out = self.verb(state, x, verb, args);
        x.last = Instant::now();
        out
    }

    /// Takes the one job slot and opens a fresh browser for the caller.
    fn begin(&self, state: &Shared, caller: &str) -> Result<Session, String> {
        // the person took the crew's browser over: never closed under them for an outside app
        let b = &state.browse;
        if b.taken.load(Ordering::SeqCst) && !b.paused.load(Ordering::SeqCst) {
            return Err(IN_USE.into());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, answers) = mpsc::channel();
        let started = Instant::now();
        let w = Working {
            stop: stop.clone(),
            answers: tx,
            pending: None,
            on_desk: true,
            notes: None,
        };
        crate::working::claim(state, started, w)?;
        state.busy.fetch_add(1, Ordering::SeqCst);
        wilco_core::status::board().poke();
        let tools = (self.tools)(state.browse.clone(), Caller::Outside(caller.into()));
        let x = Session {
            caller: caller.into(),
            tools: tools.into_iter().map(Arc::from).collect(),
            stop,
            answers,
            steps: 0,
            last: started,
            started,
            trail: Trail::default(),
        };
        // never a browser a crew job signed in to
        crate::browse::close(&state.browse);
        if let Err(e) = (self.browser)(state) {
            self.release(state, &x);
            return Err(e);
        }
        (self.show)(json!({"kind": "Begin", "caller": caller}));
        Ok(x)
    }

    /// Lets go of the job slot, if it is still this session's.
    fn release(&self, state: &Shared, x: &Session) {
        let mut w = state.working.lock().unwrap();
        if !w.as_ref().is_some_and(|w| Arc::ptr_eq(&w.stop, &x.stop)) {
            return;
        }
        *w = None;
        drop(w);
        crate::working::let_go(state, x.started);
        state.busy.fetch_sub(1, Ordering::SeqCst);
        wilco_core::status::board().poke();
    }

    /// Ends the session: its browser closes, the slot is free, Sessions keep it.
    fn end(&self, state: &Shared, mut x: Session, why: &str) {
        let login = state
            .browse
            .crew
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|c| c.login.clone());
        if let Some(l) = login {
            x.trail.steps.push(crate::working::login_step(&l.name));
        }
        // the crew never inherits what an outside app opened or signed in to
        crate::browse::close(&state.browse);
        self.release(state, &x);
        let asked = [("user".to_string(), format!("{} used Browse", x.caller))];
        crate::sheets::keep_job(
            &self.sheets,
            &Mutex::new(None),
            None,
            &asked,
            why,
            &x.caller,
            x.started,
            (&x.trail.steps, &[]),
        );
        (self.show)(json!({"kind": "End", "text": why}));
    }

    fn verb(
        &self,
        state: &Shared,
        x: &mut Session,
        verb: &str,
        args: Value,
    ) -> Result<String, String> {
        if verb == "open" {
            let mut said = vec![];
            // the login first, behind its own card; the core names only logins on for outside apps
            if let Some(login) = args["login"].as_str() {
                said.push(
                    self.step(state, x, "use_login", json!({"name": login}))?
                        .text,
                );
            }
            said.push(self.step(state, x, "go", json!({"url": args["url"]}))?.text);
            return Ok(said.join("\n"));
        }
        let max = args["max"]
            .as_u64()
            .map_or(work::CAP, |m| (m as usize).clamp(500, work::CAP));
        let a = self.step(state, x, verb, args)?;
        Ok(match (verb, a.picture) {
            ("look", Some(p)) => work::data_url(&p),
            ("snapshot", _) => capped(&a.text, max),
            _ => a.text,
        })
    }

    /// One tool step as the loop runs it: its card first (an action never runs without one),
    /// then the tool, with a working `ask` for the cards that come while it runs.
    fn step(
        &self,
        state: &Shared,
        x: &mut Session,
        verb: &str,
        args: Value,
    ) -> Result<work::Answer, String> {
        let tool = x
            .tools
            .iter()
            .find(|t| t.name() == tool_of(verb))
            .cloned()
            .ok_or_else(|| format!("wilco browse has no verb \"{verb}\"."))?;
        x.steps += 1;
        let id = format!("outside{}", x.steps);
        let (text, done_text) = tool.says(&args);
        let icon = tool.icon_for(&args).to_string();
        self.trail(
            x,
            Piece::Step {
                id: id.clone(),
                tool: icon,
                text,
                done_text,
            },
        );
        match tool.asks(&args, &Asked { approved: &[] }) {
            Some(a) => {
                if let Err(why) = self.ask(state, &x.answers, &x.stop, &id, tool.name(), a) {
                    tool.said_no();
                    return self.failed(x, &id, why);
                }
                self.show(&Piece::Answered { id: id.clone() });
            }
            // whatever the tool would allow: outside apps always get the card
            None if tool.acts_on(&args) => return self.failed(x, &id, tool.why_not(&args)),
            None => {}
        }
        let stop = x.stop.clone();
        let answers = &x.answers;
        let mut k = 0;
        let ran = work::exec(tool.clone(), args, &stop, &mut |a: Approval| {
            k += 1;
            let mid = format!("{id}.{k}");
            let yes = self
                .ask(state, answers, &stop, &mid, tool.name(), a)
                .is_ok();
            self.show(&Piece::Answered { id: mid });
            yes
        });
        match ran {
            Ok(a) => {
                self.trail(x, Piece::StepDone { id, note: None });
                Ok(a)
            }
            Err((why, _)) => self.failed(x, &id, why),
        }
    }

    fn failed(&self, x: &mut Session, id: &str, why: String) -> Result<work::Answer, String> {
        let p = Piece::StepFailed {
            id: id.into(),
            text: why.clone(),
            fix: None,
        };
        self.trail(x, p);
        Err(why)
    }

    /// Shows the card in the panel as the waiting step and waits for the person: Not this,
    /// hiding the panel, Stop or 60 s with no answer are a no.
    fn ask(
        &self,
        state: &Shared,
        answers: &mpsc::Receiver<(String, bool)>,
        stop: &AtomicBool,
        id: &str,
        tool: &str,
        a: Approval,
    ) -> Result<(), String> {
        while answers.try_recv().is_ok() {}
        if let Some(w) = state.working.lock().unwrap().as_mut() {
            w.pending = Some(id.into());
        }
        self.show(&Piece::Approve {
            id: id.into(),
            what: a.what,
            typed: a.typed,
            note: a.note,
            picture: a.picture.as_deref().map(work::data_url),
            rule: a.rule,
            group: a.group,
            tool: Some(tool.into()),
            yes: a.yes,
        });
        let yes = work::wait(answers, id, stop, Some(Instant::now() + self.within));
        if let Some(w) = state.working.lock().unwrap().as_mut() {
            if w.pending.as_deref() == Some(id) {
                w.pending = None;
            }
        }
        match yes {
            Some(true) => Ok(()),
            Some(false) => Err(SAID_NO.into()),
            None if stop.load(Ordering::SeqCst) => Err(STOPPED.into()),
            None => Err(NO_ANSWER.into()),
        }
    }

    /// Ends the session at Stop or after `idle` with no call.
    pub(crate) fn tick(&self, state: &Shared) {
        // a call running holds the session: it is not idle, and it hears Stop itself
        let Ok(mut s) = self.session.try_lock() else {
            return;
        };
        let why = match s.as_ref() {
            Some(x) if x.stop.load(Ordering::SeqCst) => STOPPED,
            Some(x) if x.last.elapsed() >= self.idle => "Ended after 10 minutes with no call.",
            _ => return,
        };
        if let Some(x) = s.take() {
            self.end(state, x, why);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wilco_core::work::Answer;

    /// A tool that says what it was asked and run with.
    struct Fake {
        name: &'static str,
        acts: bool,
        card: Option<String>,
        /// Asks this card while it runs.
        mid: Option<String>,
        unasked: bool,
        ran: Arc<Mutex<Vec<(String, Value)>>>,
        noes: Arc<Mutex<usize>>,
    }

    impl Tool for Fake {
        fn name(&self) -> &'static str {
            self.name
        }
        fn spec(&self) -> Value {
            json!({})
        }
        fn icon(&self) -> &'static str {
            "compass"
        }
        fn says(&self, _: &Value) -> (String, String) {
            (format!("Doing {}", self.name), format!("Did {}", self.name))
        }
        fn asks(&self, _: &Value, _: &Asked) -> Option<Approval> {
            self.card.as_deref().map(card)
        }
        fn limit(&self) -> Duration {
            Duration::from_secs(5)
        }
        fn runs_unasked(&self, _: &Value, _: &Asked) -> bool {
            self.unasked
        }
        fn why_not(&self, _: &Value) -> String {
            "No card, so it does not run.".into()
        }
        fn said_no(&self) {
            *self.noes.lock().unwrap() += 1;
        }
        fn acts(&self) -> bool {
            self.acts
        }
        fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
            self.run_asking(args, stop, &mut |_| false)
        }
        fn run_asking(
            &self,
            args: &Value,
            _: &AtomicBool,
            ask: &mut dyn FnMut(Approval) -> bool,
        ) -> Result<Answer, String> {
            if let Some(a) = &self.mid {
                if !ask(card(a)) {
                    return Err("The page's request was refused.".into());
                }
            }
            self.ran
                .lock()
                .unwrap()
                .push((self.name.to_string(), args.clone()));
            let picture = (self.name == "look").then(|| vec![0xff, 0xd8, 0xff, 0xe0, 1, 2]);
            Ok(Answer {
                text: format!("{} done", self.name),
                short: "done".into(),
                picture,
            })
        }
    }

    fn card(what: &str) -> Approval {
        Approval {
            what: what.into(),
            typed: None,
            note: None,
            picture: None,
            rule: Some("Asked because Ask for everything is on.".into()),
            group: Some("everything".into()),
            covers: None,
            yes: None,
        }
    }

    struct Rig {
        out: Arc<Outside>,
        state: Arc<Shared>,
        pieces: Arc<Mutex<Vec<Value>>>,
        ran: Arc<Mutex<Vec<(String, Value)>>>,
        noes: Arc<Mutex<usize>>,
        callers: Arc<Mutex<Vec<Caller>>>,
        sheets: tempfile::TempDir,
    }

    /// An outside route on fake tools: each acting verb asks a card named after it, `go`
    /// refuses to run unasked though it would like to, and `snapshot` asks mid-step.
    fn rig(within: Duration, idle: Duration) -> Rig {
        let pieces = Arc::new(Mutex::new(vec![]));
        let ran = Arc::new(Mutex::new(vec![]));
        let noes = Arc::new(Mutex::new(0));
        let callers = Arc::new(Mutex::new(vec![]));
        let sheets = tempfile::tempdir().unwrap();
        let (p, r, n, c) = (pieces.clone(), ran.clone(), noes.clone(), callers.clone());
        let out = Arc::new(Outside {
            session: Mutex::new(None),
            show: Box::new(move |v| p.lock().unwrap().push(v)),
            browser: Box::new(|_| Ok(())),
            tools: Box::new(move |_, caller| {
                c.lock().unwrap().push(caller);
                let names = [
                    ("go", true),
                    ("snapshot", false),
                    ("read", false),
                    ("look", false),
                    ("click", true),
                    ("use_login", true),
                    ("tabs", false),
                ];
                names
                    .into_iter()
                    .map(|(name, acts)| {
                        Box::new(Fake {
                            name,
                            acts,
                            card: acts.then(|| format!("Claude Code wants to {name}")),
                            mid: (name == "snapshot").then(|| {
                                "For Claude Code: The page wants to go to other.test".into()
                            }),
                            unasked: false,
                            ran: r.clone(),
                            noes: n.clone(),
                        }) as Box<dyn Tool>
                    })
                    .collect()
            }),
            sheets: sheets.path().to_path_buf(),
            within,
            idle,
        });
        Rig {
            out,
            state: Arc::new(Shared::for_tests()),
            pieces,
            ran,
            noes,
            callers,
            sheets,
        }
    }

    impl Rig {
        /// Calls on a thread of its own, answering the first card that waits with `yes`.
        fn call_answering(
            &self,
            verb: &str,
            args: Value,
            yes: Option<bool>,
        ) -> Result<String, String> {
            let (out, state, verb) = (self.out.clone(), self.state.clone(), verb.to_string());
            let call = std::thread::spawn(move || out.call(&state, &verb, args, "Claude Code"));
            if let Some(yes) = yes {
                let id = self.waiting();
                let mut w = self.state.working.lock().unwrap();
                crate::working::answer(w.as_mut().unwrap(), &id, yes).unwrap();
            }
            call.join().unwrap()
        }

        /// The id of the card waiting for the person, once it waits.
        fn waiting(&self) -> String {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                let w = self.state.working.lock().unwrap();
                if let Some(id) = w.as_ref().and_then(|w| w.pending.clone()) {
                    return id;
                }
                drop(w);
                assert!(Instant::now() < until, "no card waits");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn kinds(&self) -> Vec<String> {
            self.pieces
                .lock()
                .unwrap()
                .iter()
                .map(|p| p["kind"].as_str().unwrap_or_default().to_string())
                .collect()
        }

        fn ran(&self) -> Vec<String> {
            self.ran
                .lock()
                .unwrap()
                .iter()
                .map(|r| r.0.clone())
                .collect()
        }
    }

    #[test]
    fn outside_cards_name_the_caller_and_always_ask() {
        let r = rig(ANSWER_WITHIN, IDLE);
        // reads run with no card
        assert_eq!(
            r.call_answering("tabs", json!({}), None).unwrap(),
            "tabs done"
        );
        assert_eq!(
            *r.callers.lock().unwrap(),
            [Caller::Outside("Claude Code".into())]
        );
        let begin = r.pieces.lock().unwrap()[0].clone();
        assert_eq!(begin, json!({"kind": "Begin", "caller": "Claude Code"}));
        // an action shows its card, waits, and runs only after the yes
        let said = r.call_answering("click", json!({"ref": "@3"}), Some(true));
        assert_eq!(said.unwrap(), "click done");
        let p = r.pieces.lock().unwrap().clone();
        let a = p.iter().find(|p| p["kind"] == "Approve").unwrap();
        assert_eq!(a["what"], "Claude Code wants to click");
        assert_eq!(a["tool"], "click");
        assert!(a["id"].as_str().unwrap().starts_with("outside"));
        assert_eq!(r.ran(), ["tabs", "click"]);
        // a no: nothing runs, and the caller hears it
        let said = r.call_answering("click", json!({"ref": "@3"}), Some(false));
        assert_eq!(said.unwrap_err(), SAID_NO);
        assert_eq!(r.ran(), ["tabs", "click"]);
        assert_eq!(*r.noes.lock().unwrap(), 1);
        assert!(r.kinds().contains(&"StepFailed".to_string()));
        // an action with no card never runs, even when the tool would let it
        let r2 = rig(ANSWER_WITHIN, IDLE);
        let out = Outside {
            tools: Box::new(|_, _| {
                vec![Box::new(Fake {
                    name: "click",
                    acts: true,
                    card: None,
                    mid: None,
                    unasked: true,
                    ran: Default::default(),
                    noes: Default::default(),
                }) as Box<dyn Tool>]
            }),
            ..Arc::try_unwrap(r2.out).ok().unwrap()
        };
        let e = out.call(&r2.state, "click", json!({"ref": "@1"}), "");
        assert_eq!(e.unwrap_err(), "No card, so it does not run.");
        // no name given: "An app"; a name is cleaned of control and direction characters
        let first = r2.pieces.lock().unwrap()[0].clone();
        assert_eq!(first["caller"], "An app");
        let r3 = rig(ANSWER_WITHIN, IDLE);
        let _ = r3.out.call(&r3.state, "tabs", json!({}), "Bot\n\u{202e}x");
        assert_eq!(r3.pieces.lock().unwrap()[0]["caller"], "Botx");
    }

    #[test]
    fn an_unanswered_outside_card_is_a_no_after_60_s() {
        assert_eq!(ANSWER_WITHIN, Duration::from_secs(60));
        let r = rig(Duration::from_millis(300), IDLE);
        let t0 = Instant::now();
        let said = r.call_answering("click", json!({"ref": "@3"}), None);
        assert_eq!(said.unwrap_err(), NO_ANSWER);
        assert!(t0.elapsed() >= Duration::from_millis(300));
        assert!(r.ran().is_empty());
        // the card no longer waits: a late answer finds nothing
        let w = r.state.working.lock().unwrap();
        assert_eq!(w.as_ref().unwrap().pending, None);
    }

    #[test]
    fn outside_logins_need_their_switch_and_a_card() {
        let r = rig(ANSWER_WITHIN, IDLE);
        let (out, state) = (r.out.clone(), r.state.clone());
        let call = std::thread::spawn(move || {
            out.call(
                &state,
                "open",
                json!({"url": "http://linia.test/", "login": "Linia"}),
                "Claude Code",
            )
        });
        // the login's card first, then the address's
        for _ in 0..2 {
            let id = r.waiting();
            let mut w = r.state.working.lock().unwrap();
            crate::working::answer(w.as_mut().unwrap(), &id, true).unwrap();
        }
        assert_eq!(call.join().unwrap().unwrap(), "use_login done\ngo done");
        let ran = r.ran.lock().unwrap().clone();
        assert_eq!(
            ran,
            [
                ("use_login".into(), json!({"name": "Linia"})),
                ("go".into(), json!({"url": "http://linia.test/"}))
            ]
        );
        // a no to the login: the address is never asked about or opened
        let said = r.call_answering(
            "open",
            json!({"url": "http://linia.test/", "login": "Linia"}),
            Some(false),
        );
        assert_eq!(said.unwrap_err(), SAID_NO);
        assert_eq!(r.ran.lock().unwrap().len(), 2);
    }

    #[test]
    fn outside_and_crew_jobs_never_run_together() {
        let r = rig(ANSWER_WITHIN, IDLE);
        let crew = || Working {
            stop: Default::default(),
            answers: mpsc::channel().0,
            pending: None,
            on_desk: true,
            notes: None,
        };
        crate::working::claim(&r.state, Instant::now(), crew()).unwrap();
        let e = r.out.call(&r.state, "tabs", json!({}), "Claude Code");
        assert_eq!(e.unwrap_err(), RUNNING);
        assert!(r.pieces.lock().unwrap().is_empty());
        *r.state.working.lock().unwrap() = None;
        *r.state.answering.lock().unwrap() = None;
        r.out
            .call(&r.state, "tabs", json!({}), "Claude Code")
            .unwrap();
        let e = crate::working::claim(&r.state, Instant::now(), crew());
        assert_eq!(e.unwrap_err(), RUNNING);
        // another app's name while this session runs: refused, its cards would name the wrong app
        let e = r.out.call(&r.state, "tabs", json!({}), "Other");
        assert_eq!(e.unwrap_err(), RUNNING);
        assert_eq!(
            r.out
                .call(&r.state, "close", json!({}), "Claude Code")
                .unwrap(),
            "Closed."
        );
        assert!(r.state.working.lock().unwrap().is_none());
        assert!(r.state.answering.lock().unwrap().is_none());
        crate::working::claim(&r.state, Instant::now(), crew()).unwrap();
    }

    #[test]
    fn the_persons_own_browser_is_never_closed_for_an_outside_app() {
        let r = rig(ANSWER_WITHIN, IDLE);
        // the person took over: the session does not start, and their browser stays
        r.state.browse.take_over().unwrap();
        let e = r.out.call(&r.state, "tabs", json!({}), "Claude Code");
        assert_eq!(e.unwrap_err(), IN_USE);
        assert!(r.state.working.lock().unwrap().is_none(), "no slot taken");
        assert!(r.pieces.lock().unwrap().is_empty());
        assert!(r.state.browse.taken.load(Ordering::SeqCst));
        // a page's own pause is not the person's: the session starts
        r.state.browse.give_back().unwrap();
        r.state.browse.pause();
        r.out
            .call(&r.state, "tabs", json!({}), "Claude Code")
            .unwrap();
    }

    #[test]
    fn the_outside_surface_is_the_list() {
        use wilco_core::gateway::BROWSE_VERBS;
        assert_eq!(
            BROWSE_VERBS,
            [
                "open", "snapshot", "read", "click", "type", "press", "select", "scroll", "wait",
                "tabs", "look", "close"
            ]
        );
        let all = browse::tools(Arc::new(Slot::default()), Caller::Outside("A".into()));
        let mut reached: Vec<&str> = BROWSE_VERBS
            .iter()
            .filter(|v| **v != "close")
            .map(|v| tool_of(v))
            .collect();
        // MCP's tools are the same verbs, in the same order
        let mcp: Vec<&str> = crate::browse_cli::MCP.iter().map(|m| m.1).collect();
        assert_eq!(mcp, BROWSE_VERBS);
        assert!(crate::browse_cli::MCP
            .iter()
            .all(|m| m.0.starts_with("browser_")));
        // `open` with a login reaches use_login, behind its card
        reached.push("use_login");
        for name in &reached {
            assert!(all.iter().any(|t| t.name() == *name), "{name}");
        }
        // nothing else: no upload (a path), no switch_tab or back
        let never: Vec<&str> = all
            .iter()
            .map(|t| t.name())
            .filter(|n| !reached.contains(n))
            .collect();
        assert_eq!(never, ["switch_tab", "back", "upload"]);
        // no argument names a file, cookies, storage or code
        for t in all.iter().filter(|t| reached.contains(&t.name())) {
            let spec = t.spec();
            let props = spec["function"]["parameters"]["properties"]
                .as_object()
                .unwrap();
            for k in props.keys() {
                let bad = [
                    "path",
                    "file",
                    "cookie",
                    "storage",
                    "script",
                    "expression",
                    "eval",
                    "code",
                ];
                assert!(!bad.iter().any(|b| k.contains(b)), "{} takes {k}", t.name());
            }
        }
    }

    #[test]
    fn hiding_the_panel_says_no_to_an_outside_card() {
        let r = rig(ANSWER_WITHIN, IDLE);
        let (out, state) = (r.out.clone(), r.state.clone());
        let call = std::thread::spawn(move || {
            out.call(&state, "click", json!({"ref": "@3"}), "Claude Code")
        });
        r.waiting();
        crate::working::say_no(&r.state.working);
        assert_eq!(call.join().unwrap().unwrap_err(), SAID_NO);
        assert!(r.ran().is_empty());
    }

    #[test]
    fn reads_pass_a_working_ask_for_cards_mid_step() {
        let r = rig(ANSWER_WITHIN, IDLE);
        let said = r.call_answering("snapshot", json!({}), Some(true));
        assert_eq!(said.unwrap(), "snapshot done");
        let p = r.pieces.lock().unwrap().clone();
        let a = p.iter().find(|p| p["kind"] == "Approve").unwrap();
        let id = a["id"].as_str().unwrap();
        assert!(id.ends_with(".1"), "{id}");
        assert!(p.iter().any(|p| p["kind"] == "Answered" && p["id"] == id));
        // a no reaches the tool, which says so
        let said = r.call_answering("snapshot", json!({}), Some(false));
        assert_eq!(said.unwrap_err(), "The page's request was refused.");
    }

    #[test]
    fn look_answers_with_a_jpeg_data_url() {
        let r = rig(ANSWER_WITHIN, IDLE);
        let said = r.call_answering("look", json!({}), None).unwrap();
        assert!(said.starts_with("data:image/jpeg;base64,"), "{said}");
    }

    #[test]
    fn a_snapshot_is_cut_to_max_inside_its_frame() {
        let end = "[END OF PAGE abc]";
        let text = format!(
            "Below is what the page shows.\n\n{}\n{end}",
            "x".repeat(5_000)
        );
        assert_eq!(capped(&text, 6_000), text);
        let cut = capped(&text, 1_000);
        assert!(cut.chars().count() <= 1_000, "{}", cut.chars().count());
        assert!(cut.starts_with("Below is what the page shows."));
        assert!(cut.ends_with(&format!("\n{CUT}\n{end}")));
    }

    #[test]
    fn a_session_ends_at_close_stop_or_ten_minutes_and_is_kept() {
        assert_eq!(IDLE, Duration::from_secs(600));
        let r = rig(ANSWER_WITHIN, Duration::from_millis(200));
        r.out
            .call(&r.state, "tabs", json!({}), "Claude Code")
            .unwrap();
        r.out.tick(&r.state);
        assert!(r.state.working.lock().unwrap().is_some(), "not idle yet");
        // Stop raises the job's flag
        r.state
            .working
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .stop
            .store(true, Ordering::SeqCst);
        r.out.tick(&r.state);
        assert!(r.state.working.lock().unwrap().is_none());
        let end = r.pieces.lock().unwrap().last().cloned().unwrap();
        assert_eq!(end, json!({"kind": "End", "text": STOPPED}));
        // idle
        r.out
            .call(&r.state, "tabs", json!({}), "Claude Code")
            .unwrap();
        std::thread::sleep(Duration::from_millis(250));
        r.out.tick(&r.state);
        assert!(r.state.working.lock().unwrap().is_none());
        // close with nothing open
        assert_eq!(
            r.out
                .call(&r.state, "close", json!({}), "Claude Code")
                .unwrap(),
            "No Browse session is open."
        );
        // Sessions keep each with the caller's name
        let kept = std::fs::read_dir(r.sheets.path())
            .unwrap()
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path().join("sheet.json")).ok())
            .filter(|s| s.contains("Claude Code used Browse"))
            .count();
        assert_eq!(kept, 2);
    }
}
