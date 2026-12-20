//! The app: Wilco in the bar, the engine and address on a background thread,
//! the panel under the bar, and the commands the panel's page calls.
use crate::{panel, start};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::image::Image;
use tauri::ipc::Channel;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State};
use wilco_core::ask::{self, Asking, Piece};
use wilco_core::{config, engines};

pub use wilco_core::status::Engine as Status;

#[derive(Default)]
struct Link {
    port: u16,
    key: String,
}

impl Shared {
    /// A state of its own for a test, with nothing running.
    #[cfg(test)]
    pub(crate) fn for_tests() -> Shared {
        Shared {
            status: Mutex::new(Status::Starting("Getting ready".into())),
            link: Mutex::new(Link::default()),
            asking: Mutex::new(None),
            busy: AtomicUsize::new(0),
            engine: Mutex::new(None),
            done: Mutex::new(None),
            shelf: Default::default(),
            drawer: Mutex::new(None),
            drawing: Mutex::new(None),
            listening: Mutex::new(None),
            recorder: Mutex::new(None),
            speaking: Mutex::new(None),
            echo: Mutex::new(Default::default()),
            heard: Mutex::new(None),
            realtime: Mutex::new(None),
            conversation: Mutex::new(None),
            answering: Mutex::new(None),
            working: Mutex::new(None),
            attached: Mutex::new(vec![]),
            #[cfg(target_os = "linux")]
            desk: Mutex::new(None),
            #[cfg(target_os = "linux")]
            yours: Default::default(),
            #[cfg(target_os = "linux")]
            screen: Mutex::new(None),
            #[cfg(target_os = "linux")]
            stop_key: Mutex::new(None),
            kept: Mutex::new(None),
            checking: Mutex::new(None),
            #[cfg(target_os = "linux")]
            shop: Mutex::new(None),
            #[cfg(target_os = "linux")]
            browse: Default::default(),
            #[cfg(target_os = "linux")]
            signing: Mutex::new(None),
        }
    }

    /// The local address's port and key, for calls the app makes to it.
    pub(crate) fn link(&self) -> (u16, String) {
        let l = self.link.lock().unwrap();
        (l.port, l.key.clone())
    }
}

pub(crate) struct Shared {
    status: Mutex<Status>,
    link: Mutex<Link>,
    asking: Mutex<Option<Asking>>,
    pub(crate) busy: AtomicUsize,
    /// Tells the engine thread to quit or restart; it answers on `done` when it has quit.
    pub(crate) engine: Mutex<Option<mpsc::Sender<Msg>>>,
    done: Mutex<Option<mpsc::Receiver<()>>>,
    pub(crate) shelf: crate::shelf::Shelf,
    /// The drawing thread, and the stop flag of the picture being drawn.
    pub(crate) drawer: Mutex<Option<mpsc::Sender<crate::pictures::Msg>>>,
    /// The stop flag of the recording being written down.
    pub(crate) listening: Mutex<Option<Arc<AtomicBool>>>,
    /// Ends the microphone recording: true writes it down, false throws it away.
    pub(crate) recorder: Mutex<Option<mpsc::Sender<bool>>>,
    /// The stop flag of the words being said out loud.
    pub(crate) speaking: Mutex<Option<Arc<AtomicBool>>>,
    /// The echo canceller, loaded while a spoken conversation lasts.
    pub(crate) echo: Mutex<wilco_core::echo::Conversation>,
    /// The last spoken question as sound, for the model that hears and answers aloud.
    pub(crate) heard: Mutex<Option<Vec<i16>>>,
    /// That model's side of the spoken conversation.
    pub(crate) realtime: Mutex<Option<wilco_core::realtime::Realtime>>,
    pub(crate) drawing: Mutex<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    /// The sheet of the conversation going on in the panel.
    pub(crate) conversation: Mutex<Option<wilco_core::sheets::Sheet>>,
    /// The model writing an answer now, and when that answer started (which answer it is).
    pub(crate) answering: Mutex<Option<(Instant, String)>>,
    /// The job with tools running now.
    pub(crate) working: Mutex<Option<crate::working::Working>>,
    /// The documents and pages the conversation holds.
    pub(crate) attached: Mutex<Vec<crate::working::Held>>,
    /// The private desk Use this computer works on, while it runs.
    #[cfg(target_os = "linux")]
    pub(crate) desk: Mutex<Option<crate::working::DeskHeld>>,
    /// The tray's choice: Use this computer works on the person's own screen.
    #[cfg(target_os = "linux")]
    pub(crate) yours: std::sync::atomic::AtomicBool,
    /// The person's own screen, while a job works on it (for the tray's picture).
    #[cfg(target_os = "linux")]
    pub(crate) screen: Mutex<Option<Arc<wilco_core::computer::Desk>>>,
    /// Super+Esc bound to `wilco stop` while a job works on the person's own screen.
    #[cfg(target_os = "linux")]
    pub(crate) stop_key: Mutex<Option<wilco_core::screen::Bound>>,
    /// The job that stopped at a limit, for the trail's Go on; any other job lets it go.
    pub(crate) kept: Mutex<Option<crate::working::Kept>>,
    /// The stop flag of the dossier's tool check, while it runs.
    pub(crate) checking: Mutex<Option<Arc<AtomicBool>>>,
    /// The project open in the workshop.
    #[cfg(target_os = "linux")]
    pub(crate) shop: Mutex<Option<crate::workshop::Open>>,
    /// The crew's browser and the person's Browse switch.
    #[cfg(target_os = "linux")]
    pub(crate) browse: Arc<wilco_core::browse::Slot>,
    /// Signing in to a site by hand on the desk, until Save this login or Cancel.
    #[cfg(target_os = "linux")]
    pub(crate) signing: Mutex<Option<crate::browse::Signing>>,
}

pub(crate) enum Msg {
    Quit,
    /// Start the engine again with the models now on disk, saying why (after a download: [`ADDING`]).
    Restart(String),
}

pub(crate) const ADDING: &str = "Adding the new model";

const STILL: &[u8] = include_bytes!("../../../assets/wing/tray-still.png");
const FLIGHT: [&[u8]; 8] = [
    include_bytes!("../../../assets/wing/tray-1.png"),
    include_bytes!("../../../assets/wing/tray-2.png"),
    include_bytes!("../../../assets/wing/tray-3.png"),
    include_bytes!("../../../assets/wing/tray-4.png"),
    include_bytes!("../../../assets/wing/tray-5.png"),
    include_bytes!("../../../assets/wing/tray-6.png"),
    include_bytes!("../../../assets/wing/tray-7.png"),
    include_bytes!("../../../assets/wing/tray-8.png"),
];

pub(crate) fn set_status(app: &AppHandle, s: Status) {
    // a stopped engine took its models with it
    if matches!(s, Status::Failed(_)) {
        wilco_core::status::board().engine_gone();
    }
    *app.state::<Shared>().status.lock().unwrap() = s;
    wilco_core::status::board().poke();
}

pub(crate) fn engine_status(app: &AppHandle) -> Status {
    app.state::<Shared>().status.lock().unwrap().clone()
}

#[tauri::command]
fn hide_panel() {
    panel::set_open(false);
}

#[tauri::command]
fn status(state: State<Shared>) -> Status {
    state.status.lock().unwrap().clone()
}

/// A spoken conversation uses Talk's own model when one is chosen and still here.
fn talk_role(r: &wilco_core::gateway::Routes, speak: Option<bool>) -> &'static str {
    let own = r
        .aliases
        .get("talk-spoken")
        .is_some_and(|id| r.ids.contains(id));
    if speak == Some(true) && own {
        "talk-spoken"
    } else {
        "talk"
    }
}

/// Which model answers, and the picture it sees: the one that reads pictures, with the
/// conversation's newest picture, when the question is about it. With no such model, or no
/// picture any more, Ask's model answers from the words alone.
fn answer_role(
    r: &wilco_core::gateway::Routes,
    speak: Option<bool>,
    picture: bool,
    png: impl FnOnce() -> Result<Vec<u8>, String>,
) -> (&'static str, Option<Vec<u8>>) {
    let sees = picture && r.aliases.get("see").is_some_and(|id| r.ids.contains(id));
    match sees.then(png).and_then(Result::ok) {
        Some(png) => ("see", Some(png)),
        None => (talk_role(r, speak), None),
    }
}

/// The biggest picture the person may add to a question.
const PICTURE_MOST: u64 = 20 << 20;

/// A picture the person added to a question: a screenshot pasted (a `data:` address)
/// or a picture file's path, as pasted or dropped. Only a plain file, at most
/// `PICTURE_MOST`, that is a picture the engine can read.
fn added_picture(image: &str, home: &std::path::Path) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    use std::io::Read as _;
    let too_big = || "That picture is too big: 20 MB at most.".to_string();
    let unread = || "That picture could not be read.".to_string();
    let bytes = if let Some(data) = image.strip_prefix("data:") {
        let (kind, b64) = data.split_once(";base64,").ok_or_else(unread)?;
        if !kind.starts_with("image/") {
            return Err("That is not a picture.".into());
        }
        // turned away by its length before it is decoded: 4 letters carry 3 bytes
        if b64.len() as u64 / 4 * 3 > PICTURE_MOST {
            return Err(too_big());
        }
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| unread())?
    } else {
        let file = crate::listening::resolve(image, home);
        let gone = || format!("There is no picture at {}.", file.display());
        // a plain file only: a device, a pipe or a folder could hang the ask or fill memory
        if !std::fs::metadata(&file).map_err(|_| gone())?.is_file() {
            return Err(gone());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&file)
            .and_then(|f| f.take(PICTURE_MOST + 1).read_to_end(&mut bytes))
            .map_err(|_| gone())?;
        bytes
    };
    if bytes.len() as u64 > PICTURE_MOST {
        return Err(too_big());
    }
    match wilco_core::ask::picture_kind(&bytes) {
        Some(_) => Ok(bytes),
        None => Err("That is not a picture Wilco can read: PNG, JPEG, GIF or BMP.".into()),
    }
}

/// The model chosen to hear and answer aloud, while it is here.
pub(crate) fn voice_to_voice(r: &wilco_core::gateway::Routes) -> Option<String> {
    r.aliases
        .get("voice-to-voice")
        .filter(|id| r.ids.contains(id))
        .cloned()
}

/// Asks the everyday model; the answer comes back piece by piece on `on`,
/// and is also said out loud as it comes when `speak` is set, with what the voice does on `voice`.
/// With `picture` the question is about the conversation's newest picture: it goes
/// with the picture to the model that reads pictures. With `image` (see `added_picture`) the
/// question goes with that picture instead, and fails when no model here reads pictures.
/// Returns the id of the model that answers.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // each is one of the command's named arguments
fn ask(
    messages: Vec<(String, String)>,
    on: Channel<Piece>,
    speak: Option<bool>,
    picture: Option<bool>,
    image: Option<String>,
    voice: Channel<crate::speaking::Said>,
    state: State<Shared>,
    app: AppHandle,
) -> Result<String, String> {
    if !matches!(*state.status.lock().unwrap(), Status::Ready) {
        return Err("Not ready yet.".into());
    }
    let added = image
        .as_deref()
        .map(|i| added_picture(i, &dirs::home_dir().unwrap_or_default()))
        .transpose()?;
    let picture = picture == Some(true) || added.is_some();
    let (role, png) = answer_role(
        &state.shelf.routes().read().unwrap(),
        speak,
        picture,
        || match added {
            Some(png) => Ok(png),
            None => crate::sheets::last_picture(&wilco_core::sheets::root(), &state.conversation),
        },
    );
    if image.is_some() && png.is_none() {
        return Err("No model here reads pictures. Choose one in Models.".into());
    }
    let picture = png.is_some();
    // a spoken question goes as sound to the model that hears and answers aloud, when one
    // is chosen (one about the picture goes to the model that reads pictures)
    let heard = (speak == Some(true))
        .then(|| state.heard.lock().unwrap().take())
        .flatten()
        .filter(|_| !picture);
    let v2v = heard.and_then(|h| Some((h, voice_to_voice(&state.shelf.routes().read().unwrap())?)));
    let model = match &v2v {
        Some((_, id)) => id.clone(),
        None => state.shelf.resolve(role)?,
    };
    let (port, key) = {
        let l = state.link.lock().unwrap();
        (l.port, l.key.clone())
    };
    if let Some(old) = state.asking.lock().unwrap().take() {
        old.stop(); // its answer ends, and is kept, before a new conversation starts
    }
    // the page sends one question alone only to start a conversation (New, or the first)
    if messages.len() == 1 {
        *state.conversation.lock().unwrap() = None;
        drop(state.realtime.lock().unwrap().take());
    }
    state.busy.fetch_add(1, Ordering::SeqCst);
    // the conversation it is asked in: Sessions' Go on while it answers must not take the answer
    let asked_in = crate::sheets::conversation_id(&state.conversation);
    let (asked, answered_by, started) = (messages.clone(), model.clone(), Instant::now());
    *state.answering.lock().unwrap() = Some((started, model.clone()));
    wilco_core::status::board().poke();
    let mut words = String::new();
    let (mut speaker, own_voice) = match (&v2v, speak == Some(true)) {
        (None, true) => (
            Some(crate::speaking::Speaker::start(app.clone(), voice)),
            None,
        ),
        (Some(_), _) => (None, Some(voice)),
        _ => (None, None),
    };
    let app2 = app.clone();
    let answered = move |p| {
        // a model that could not load for room on the card: the answer's failure says so plainly
        let p = match p {
            Piece::Failed(t) => Piece::Failed(room_after_failure(&answered_by).unwrap_or(t)),
            p => p,
        };
        if let Piece::Words(w) = &p {
            words.push_str(w);
            if let Some(s) = speaker.as_mut() {
                s.words(w);
            }
        }
        let end = matches!(p, Piece::Done(_) | Piece::Failed(_));
        if end {
            if let Some(s) = speaker.as_mut() {
                s.end();
            }
        }
        let _ = on.send(p);
        if end {
            let s = app.state::<Shared>();
            {
                let mut a = s.answering.lock().unwrap();
                if a.as_ref().is_some_and(|(t, _)| *t == started) {
                    *a = None;
                }
            }
            s.busy.fetch_sub(1, Ordering::SeqCst);
            if !words.is_empty() {
                crate::sheets::keep_answer(
                    &wilco_core::sheets::root(),
                    &s.conversation,
                    asked_in.clone(),
                    &asked,
                    &words,
                    &answered_by,
                    started,
                );
            }
        }
    };
    let asking = match (v2v, own_voice) {
        (Some((sound, id)), Some(voice)) => {
            crate::speaking::realtime(app2, voice, sound, id, answered)
        }
        _ => {
            let system = (speak == Some(true)).then_some(ask::SPOKEN);
            let body = ask::body(role, messages, system, png.as_deref());
            ask::send(port, &key, body, answered)
        }
    };
    *state.asking.lock().unwrap() = Some(asking);
    Ok(model)
}

/// "No room on the graphics card for <name>." when model `id` failed to load for room on the
/// card; `None` when it failed otherwise, or is not failing at all.
pub(crate) fn room_failure(id: &str, facts: &wilco_core::status::Facts) -> Option<String> {
    use wilco_core::status::{short, ModelState};
    match facts.models.get(id)?.state.as_ref()? {
        ModelState::Failed(why) if wilco_core::draw::card_too_full(why) => {
            Some(format!("No room on the graphics card for {}.", short(id)))
        }
        _ => None,
    }
}

/// `room_failure` once the board has heard how the load ended: the answer's error can come a
/// moment before the model's state. Runs inside the answer's sink, so the wait is short, and a
/// model the board has never heard of is not waited for.
fn room_after_failure(id: &str) -> Option<String> {
    room_after(wilco_core::status::board(), id, Duration::from_millis(300))
}

fn room_after(b: &wilco_core::status::Board, id: &str, wait: Duration) -> Option<String> {
    use wilco_core::status::ModelState;
    let until = Instant::now() + wait;
    let mut f = b.facts();
    f.models.get(id)?;
    loop {
        if !matches!(
            f.models.get(id).and_then(|m| m.state.as_ref()),
            None | Some(ModelState::Loading(_))
        ) {
            return room_failure(id, &f);
        }
        f = b.wait(f.gen, Some(until.checked_duration_since(Instant::now())?));
    }
}

/// Asks model `id` (loaded by the engine on demand) one fixed question; the answer,
/// with its measured speed on the last piece, streams to `on` like `ask`.
#[tauri::command]
fn test_flight(id: String, on: Channel<Piece>, state: State<Shared>) -> Result<(), String> {
    let ready = matches!(*state.status.lock().unwrap(), Status::Ready);
    if let Some(why) = no_flight(ready, state.answering.lock().unwrap().is_some()) {
        return Err(why.into());
    }
    crate::shelf::known(&state, &id)?;
    let (port, key) = {
        let l = state.link.lock().unwrap();
        (l.port, l.key.clone())
    };
    if let Some(old) = state.asking.lock().unwrap().take() {
        old.stop();
    }
    let q = "In two sentences, what does a radio operator mean by wilco?";
    let body = ask::body(&id, vec![("user".into(), q.into())], None, None);
    *state.asking.lock().unwrap() = Some(ask::send(port, &key, body, move |p| {
        let _ = on.send(p);
    }));
    Ok(())
}

/// Why a test flight cannot start now: it would take the engine from an answer.
pub(crate) fn no_flight(ready: bool, answering: bool) -> Option<&'static str> {
    if !ready {
        Some("Not ready yet.")
    } else if answering {
        Some("Wait for the answer to end.")
    } else {
        None
    }
}

/// Stops the answer, and its voice with it.
#[tauri::command]
fn stop(state: State<Shared>) {
    stop_answer(&state);
}

pub(crate) fn stop_answer(state: &Shared) {
    if let Some(s) = state.speaking.lock().unwrap().as_ref() {
        s.store(true, Ordering::SeqCst);
    }
    if let Some(a) = state.asking.lock().unwrap().take() {
        a.stop();
    }
    // a keyring unlock dialog waited on is given up
    #[cfg(target_os = "linux")]
    crate::browse::KEYRING_STOP.store(true, Ordering::SeqCst);
    let desk_or_none = match state.working.lock().unwrap().as_ref() {
        Some(w) => {
            w.stop.store(true, Ordering::SeqCst);
            w.on_desk
        }
        None => true,
    };
    // Stop ends a Browse job and closes the crew's browser with it, or an idle one; the working
    // lock is let go first (the idle closer holds the crew, then working)
    #[cfg(target_os = "linux")]
    if desk_or_none {
        crate::browse::close_soon(&state.browse);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = desk_or_none;
    if let Some(c) = state.checking.lock().unwrap().as_ref() {
        c.store(true, Ordering::SeqCst);
    }
    #[cfg(target_os = "linux")]
    crate::workshop::stop_drafts();
}

pub(crate) fn selftest() -> Option<String> {
    std::env::var("WILCO_SELFTEST").ok()
}

/// The mark tools/private-data.sh leaves in a check's own data folder.
const PRIVATE_MARK: &str = "private-check";

/// Whether `data` is a check's own data folder: marked by tools/private-data.sh and inside
/// the temporary folder `tmp`. Only there may the computer check approve actions by itself.
fn private_check(data: &std::path::Path, tmp: &std::path::Path) -> bool {
    let (Ok(data), Ok(tmp)) = (data.canonicalize(), tmp.canonicalize()) else {
        return false;
    };
    data.starts_with(tmp) && data.join(PRIVATE_MARK).is_file()
}

/// Whether the page may approve the computer check's steps by itself: never in a real
/// data folder, whatever the environment says.
#[tauri::command]
fn selftest_private() -> bool {
    selftest().is_some() && private_check(&engines::data_root(), &std::env::temp_dir())
}

/// The end-to-end check's hook: with WILCO_SELFTEST unset the page gets nothing and this does nothing.
#[tauri::command]
fn selftest_step(step: String, app: AppHandle) -> Option<String> {
    selftest()?;
    eprintln!("selftest: {step}");
    if step == "quit" {
        quit(&app);
    }
    selftest()
}

/// Keeps an engine up until Quit: starts it, watches it, starts it again on
/// Restart. A failure is shown and waits for the next Restart or Quit, so the
/// app never stops listening. `up(first)` starts one; `check` says if it still runs.
fn run_engine<E>(
    msgs: &mpsc::Receiver<Msg>,
    mut up: impl FnMut(bool) -> Result<E, String>,
    mut check: impl FnMut(&mut E) -> Result<(), String>,
    mut status: impl FnMut(Status),
) {
    let mut start = |first: bool, status: &mut dyn FnMut(Status)| match up(first) {
        Ok(e) => {
            status(Status::Ready);
            Some(e)
        }
        Err(e) => {
            status(Status::Failed(e));
            None
        }
    };
    let mut engine = start(true, &mut status);
    loop {
        match msgs.recv_timeout(Duration::from_secs(1)) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(Err(e)) = engine.as_mut().map(&mut check) {
                    engine = None;
                    status(Status::Failed(e));
                }
            }
            Ok(Msg::Restart(why)) => {
                status(Status::Starting(why));
                drop(engine.take()); // the old engine stops before the new one starts
                engine = start(false, &mut status);
            }
            Ok(Msg::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Runs the engine for as long as the app runs, and stops it on Quit.
fn engine_thread(app: AppHandle, msgs: mpsc::Receiver<Msg>, done: mpsc::Sender<()>) {
    std::thread::spawn(move || {
        let cfg = match config::load_or_create() {
            Ok(c) => c,
            Err(e) => return set_status(&app, Status::Failed(e)),
        };
        app.state::<Shared>().shelf.set_dir(&cfg.models_dir);
        let machine = wilco_core::machine::detect();
        let (gateway, server) = match start::open(&cfg) {
            Ok(g) => g,
            Err(e) => return set_status(&app, Status::Failed(e)),
        };
        let shared = app.state::<Shared>();
        *shared.link.lock().unwrap() = Link {
            port: gateway.port,
            key: gateway.key.clone(),
        };
        let routes = gateway.routes.clone();
        // outside agents' Browse calls, gated by the panel's cards
        #[cfg(target_os = "linux")]
        {
            *gateway.browse.write().unwrap() = Some(crate::outside::hook(app.clone()));
        }
        shared.shelf.set(routes.clone(), &machine, vec![], &cfg);
        std::thread::spawn(move || gateway.serve_on(server));
        let a2 = app.clone();
        let mut fetching: Option<wilco_core::status::Downloading> = None;
        let mut progress = move |got: u64, total: u64| {
            fetching
                .get_or_insert_with(|| {
                    wilco_core::status::Downloading::start("engine", "Downloading the engine", None)
                })
                .progress(got, total);
            if got >= total {
                fetching = None;
            }
            set_status(
                &a2,
                Status::Starting(format!(
                    "Downloading the engine, {} of {} MB",
                    got >> 20,
                    total >> 20
                )),
            );
        };
        let a3 = app.clone();
        let mut note = move |n: &str| {
            if n.starts_with("Starting") {
                set_status(&a3, Status::Starting("Starting the engine".into()));
            }
        };
        // This thread owns the engine: the engine is told to die with the thread that started it.
        run_engine(
            &msgs,
            |first| {
                // a choice made since the last start counts
                let cfg = if first {
                    cfg.clone()
                } else {
                    config::load_or_create().unwrap_or(cfg.clone())
                };
                let (engine, models) = start::bring_up(
                    &cfg,
                    &machine,
                    &routes,
                    &engines::data_root().join("run"),
                    &mut progress,
                    &mut note,
                )?;
                shared.shelf.set(routes.clone(), &machine, models, &cfg);
                let pid = engine.pid();
                wilco_core::status::board().report(|f| {
                    f.engine_pid = Some(pid);
                    f.models.clear(); // a new engine: nothing is loaded in it yet
                });
                Ok(engine)
            },
            |e| e.check(),
            |s| set_status(&app, s),
        );
        let _ = done.send(());
    });
}

fn runtime_file(name: &str) -> Option<std::path::PathBuf> {
    Some(wilco_core::platform::fs::runtime_dir()?.join(name))
}

/// A running app and whether it is the old one, by the pid files in `dir`:
/// the old one answers on another single-instance address, so only its pid
/// file finds it.
pub(crate) fn running_in(dir: &std::path::Path) -> Option<(i32, bool)> {
    ["wilco.pid", "super-power-horse.pid"]
        .iter()
        .enumerate()
        .find_map(|(i, f)| {
            let pid = std::fs::read_to_string(dir.join(f))
                .ok()?
                .trim()
                .parse::<i32>()
                .ok()?;
            let exe = wilco_core::platform::process::exe_of(pid as u32)?;
            let name = exe.file_name()?.to_string_lossy().into_owned();
            // a binary replaced by an upgrade reads "horse (deleted)"
            let name = name.trim_end_matches(" (deleted)");
            matches!(name.trim_end_matches(".exe"), "wilco" | "horse").then_some((pid, i == 1))
        })
}

pub(crate) fn running() -> Option<(i32, bool)> {
    running_in(&wilco_core::platform::fs::runtime_dir()?)
}

/// `wilco quit`: asks the running app to stop, the same way logging out does.
pub fn quit_running() {
    match running() {
        Some((pid, old)) => {
            wilco_core::platform::process::terminate(pid as u32);
            say!(
                "Stopping {}.",
                if old {
                    "the older version of Wilco"
                } else {
                    "Wilco"
                }
            );
        }
        None => say!("Wilco is not running."),
    }
}

/// What the bar is told: a call is live whatever else goes on.
fn state_word(call: bool, working: bool) -> &'static str {
    if call {
        "call"
    } else if working {
        "work"
    } else {
        "rest"
    }
}

/// A call is going on, as the running app told the bar.
pub(crate) fn on_call() -> bool {
    runtime_file("wilco.state")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .is_some_and(|s| s.trim() == "call")
}

/// The app's state for the desktop's own bar (the Omarchy widget watches it):
/// `call`, `work`, `rest`, or `off` after Quit.
/// shortcut: a killed app leaves `rest` behind; a pid check would catch that.
fn say_state(state: &str) {
    if let Some(p) = runtime_file("wilco.state") {
        let _ = std::fs::write(p, state);
    }
}

/// Flies the tray wing while the engine starts or an answer is written.
fn tray_thread(app: AppHandle) {
    std::thread::spawn(move || {
        let (mut frame, mut was_working, mut said) = (0usize, false, None);
        let mut doing = (0, false, false);
        loop {
            std::thread::sleep(Duration::from_millis(85));
            let st = app.state::<Shared>();
            // the microphone and the voice change in the talk flow: the board looks again
            let now = (
                st.busy.load(Ordering::SeqCst),
                st.recorder.lock().unwrap().is_some(),
                st.speaking.lock().unwrap().is_some(),
            );
            if now != doing {
                doing = now;
                wilco_core::status::board().poke();
            }
            let working = st.busy.load(Ordering::SeqCst) > 0
                || matches!(*st.status.lock().unwrap(), Status::Starting(_));
            let state = state_word(panel::CALL.load(Ordering::SeqCst), working);
            if said != Some(state) {
                say_state(state);
                said = Some(state);
            }
            if !working && !was_working {
                continue;
            }
            let bytes = if working {
                FLIGHT[frame % FLIGHT.len()]
            } else {
                STILL
            };
            if selftest().is_some() {
                eprintln!(
                    "selftest: tray {}",
                    if working { "flight" } else { "still" }
                );
            }
            frame += 1;
            was_working = working;
            let a = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let (Some(t), Ok(img)) = (a.tray_by_id("wilco"), Image::from_bytes(bytes)) {
                    let _ = t.set_icon(Some(img));
                }
            });
        }
    });
}

pub(crate) fn quit(app: &AppHandle) {
    let shared = app.state::<Shared>();
    // Super+Esc is the person's own again, even with a job still on their screen
    #[cfg(target_os = "linux")]
    drop(shared.stop_key.lock().unwrap().take());
    // a recording or its writing down ends first, so no recording is left on disk
    drop(shared.recorder.lock().unwrap().take());
    if let Some(s) = shared.listening.lock().unwrap().as_ref() {
        s.store(true, Ordering::SeqCst);
    }
    // anything being said stops too, so no player is left talking after Quit
    if let Some(s) = shared.speaking.lock().unwrap().as_ref() {
        s.store(true, Ordering::SeqCst);
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while shared.listening.lock().unwrap().is_some() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    shared.echo.lock().unwrap().settle(false, false);
    if let (Some(tx), Some(rx)) = (
        shared.engine.lock().unwrap().take(),
        shared.done.lock().unwrap().take(),
    ) {
        let _ = tx.send(Msg::Quit);
        let _ = rx.recv_timeout(Duration::from_secs(5));
    }
    if let Some(tx) = shared.drawer.lock().unwrap().take() {
        let _ = tx.send(crate::pictures::Msg::Quit);
    }
    #[cfg(target_os = "linux")]
    crate::workshop::close(app);
    #[cfg(target_os = "linux")]
    crate::browse::close(&shared.browse);
    // a sign-in under way keeps nothing
    #[cfg(target_os = "linux")]
    crate::browse::cancel_login(&shared);
    say_state("off");
    #[cfg(target_os = "linux")]
    crate::working::say_desk(false);
    if let Some(p) = runtime_file("wilco.pid") {
        let _ = std::fs::remove_file(p);
    }
    app.exit(0);
}

pub fn run(open: bool) {
    run_with(open, None)
}

/// `wilco talk`: a running app opens its panel and listens; a new one opens its
/// panel and listens once its page and the engine are ready.
pub fn run_talk() {
    panel::TALK.store(true, Ordering::SeqCst);
    run_with(true, None)
}

/// `wilco open`: the app with its full window open, on `view` when one is named.
pub fn open(view: Option<String>) {
    run_with(false, Some(view))
}

fn run_with(open: bool, sheets: Option<Option<String>>) {
    // first, so every helper started from here on ends with Wilco, however it ends
    #[cfg(windows)]
    if let Err(e) = wilco_core::platform::job::tie_children_to_us() {
        eprintln!("wilco: helpers may outlive Wilco: {e}");
    }
    // the older version listens on another single-instance address: two would run at once
    if let Some((pid, true)) = running() {
        eprintln!("An older version of Wilco is running (process {pid}). Run `wilco quit`, then start Wilco again.");
        std::process::exit(1);
    }
    let (quit_tx, quit_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let builder = tauri::Builder::default();
    // the file pickers: GTK's own on Linux
    #[cfg(not(target_os = "linux"))]
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build());
    builder
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // A second `wilco` or `wilco toggle` opens or closes this one's panel.
            match crate::cmd::parse(&args) {
                Ok(crate::cmd::Cmd::App | crate::cmd::Cmd::Toggle) => {
                    let _ = app.run_on_main_thread(panel::toggle);
                }
                Ok(crate::cmd::Cmd::Open(view)) => {
                    // the view goes into the page's script: only a known one
                    let Ok(view) = crate::sheets::checked_view(view.as_deref()) else {
                        return;
                    };
                    let a = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        crate::panel::set_open(false);
                        crate::sheets::show_at(&a, view.as_deref());
                    });
                }
                Ok(crate::cmd::Cmd::Talk) => {
                    let _ = app.run_on_main_thread(panel::talk);
                }
                Ok(crate::cmd::Cmd::Call(what)) => {
                    let _ = app.run_on_main_thread(move || panel::call(what));
                }
                Ok(crate::cmd::Cmd::UnloadAll) => {
                    let a = app.clone();
                    std::thread::spawn(move || crate::settings::unload_all(&a));
                }
                // Super+Esc during a job on the person's own screen, or `wilco stop`
                Ok(crate::cmd::Cmd::Stop) => stop_answer(&app.state::<Shared>()),
                // the wing's menu, `wilco desk stop`: the pages ask again whether it is up
                #[cfg(target_os = "linux")]
                Ok(crate::cmd::Cmd::DeskStop)
                    if crate::working::end_desk(&app.state::<Shared>()) =>
                {
                    let _ = tauri::Emitter::emit(app, "desk", ());
                }
                _ => {}
            }
        }))
        .manage(Shared {
            status: Mutex::new(Status::Starting("Getting ready".into())),
            link: Mutex::new(Link::default()),
            asking: Mutex::new(None),
            busy: AtomicUsize::new(0),
            engine: Mutex::new(Some(quit_tx)),
            done: Mutex::new(Some(done_rx)),
            shelf: Default::default(),
            drawer: Mutex::new(None),
            drawing: Mutex::new(None),
            listening: Mutex::new(None),
            recorder: Mutex::new(None),
            speaking: Mutex::new(None),
            echo: Mutex::new(Default::default()),
            heard: Mutex::new(None),
            realtime: Mutex::new(None),
            conversation: Mutex::new(None),
            answering: Mutex::new(None),
            working: Mutex::new(None),
            attached: Mutex::new(vec![]),
            kept: Mutex::new(None),
            #[cfg(target_os = "linux")]
            desk: Mutex::new(None),
            #[cfg(target_os = "linux")]
            yours: Default::default(),
            #[cfg(target_os = "linux")]
            screen: Mutex::new(None),
            #[cfg(target_os = "linux")]
            stop_key: Mutex::new(None),
            checking: Mutex::new(None),
            #[cfg(target_os = "linux")]
            shop: Mutex::new(None),
            #[cfg(target_os = "linux")]
            browse: crate::browse::slot(),
            #[cfg(target_os = "linux")]
            signing: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            hide_panel,
            status,
            ask,
            test_flight,
            stop,
            crate::working::work,
            crate::working::approve,
            #[cfg(target_os = "linux")]
            crate::working::start_desk,
            #[cfg(target_os = "linux")]
            crate::working::screen_choice,
            #[cfg(target_os = "linux")]
            crate::working::stop_desk,
            crate::working::tool_check,
            selftest_step,
            selftest_private,
            crate::shelf::models,
            crate::shelf::watch_models,
            crate::shelf::load,
            crate::shelf::unload,
            crate::shelf::use_for,
            crate::shelf::roles,
            crate::shelf::language_check,
            crate::shelf::use_voice,
            crate::shelf::list_model,
            crate::shelf::hidden_models,
            crate::shelf::copy_voice,
            crate::speaking::hear_voice,
            crate::shelf::search,
            crate::shelf::plan,
            crate::shelf::download,
            crate::shelf::stop_download,
            crate::shelf::get_model,
            crate::shelf::get_draw_engine,
            crate::now::watch_now,
            crate::shelf::first_run,
            crate::shelf::use_folder,
            crate::shelf::get_pack,
            crate::library::looks,
            crate::library::set_look,
            crate::library::probe_link,
            crate::library::download_link,
            crate::library::pick_model_file,
            crate::library::add_file,
            crate::pictures::draw,
            crate::pictures::stop_draw,
            crate::pictures::open_picture,
            crate::panel::panel_place,
            crate::panel::call_state,
            crate::listening::listen_file,
            crate::listening::stop_listen,
            crate::listening::record,
            crate::listening::finish_record,
            crate::speaking::say,
            crate::speaking::stop_speaking,
            crate::speaking::stop_voice,
            crate::sheets::list_sheets,
            crate::sheets::sheet_file,
            crate::sheets::delete_sheet,
            crate::sheets::pick_up,
            crate::sheets::take_pick_up,
            crate::sheets::this_computer,
            crate::sheets::open_sheets,
            crate::sheets::reopen_sheet,
            crate::working::read_document,
            crate::working::stop_reading,
            crate::working::remove_attached,
            crate::working::new_conversation,
            crate::working::pick_files,
            crate::working::open_attached,
            crate::working::attached_page,
            crate::working::tools_available,
            crate::working::can,
            #[cfg(target_os = "linux")]
            crate::working::desk_seen,
            #[cfg(target_os = "linux")]
            crate::working::desk_apps,
            #[cfg(target_os = "linux")]
            crate::working::open_app,
            #[cfg(target_os = "linux")]
            crate::working::desk_up,
            #[cfg(target_os = "linux")]
            crate::browse::browse_view,
            #[cfg(target_os = "linux")]
            crate::browse::browse_take_over,
            #[cfg(target_os = "linux")]
            crate::browse::browse_give_back,
            #[cfg(target_os = "linux")]
            crate::browse::browse_mode,
            #[cfg(target_os = "linux")]
            crate::browse::browse_dialog,
            #[cfg(target_os = "linux")]
            crate::browse::browse_held,
            #[cfg(target_os = "linux")]
            crate::browse::login_add,
            #[cfg(target_os = "linux")]
            crate::browse::login_save,
            #[cfg(target_os = "linux")]
            crate::browse::login_cancel,
            #[cfg(target_os = "linux")]
            crate::browse::logins,
            #[cfg(target_os = "linux")]
            crate::browse::login_set,
            #[cfg(target_os = "linux")]
            crate::browse::login_remove,
            #[cfg(target_os = "linux")]
            crate::browse::browse_pick_login,
            #[cfg(target_os = "linux")]
            crate::browse::browse_about,
            #[cfg(target_os = "linux")]
            crate::browse::browser_to_get,
            #[cfg(target_os = "linux")]
            crate::browse::get_browser,
            #[cfg(target_os = "linux")]
            crate::browse::stop_get_browser,
            crate::sheets::keep_call_sheet,
            crate::settings::settings,
            #[cfg(target_os = "linux")]
            crate::settings::set_autostart,
            crate::settings::set_shortcut,
            crate::settings::set_engine,
            crate::settings::pick_pictures_folder,
            crate::settings::move_old_pictures,
            crate::settings::clear_sessions,
            crate::settings::unload_everything,
            crate::settings::quit_app,
            crate::settings::open_link,
            crate::panel::take_talk,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_projects,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_pick_folder,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_open,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_new,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_close,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_view,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_watch,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_tree,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_read,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_diff,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_save,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_mode,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_internet,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_shell,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_shell_break,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_start,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_steer,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_go_on,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_extend,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_keep,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_undo_plan,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_undo,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_redo,
            crate::sheets::workshop_log,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_commit_plan,
            #[cfg(target_os = "linux")]
            crate::workshop::workshop_commit,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            // a menu bar app: no Dock icon
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            // the panel is a pop-up from the tray, not a window of its own on the taskbar
            #[cfg(windows)]
            if let Some(w) = app.get_webview_window("panel") {
                let _ = w.set_skip_taskbar(true);
            }
            panel::install(&app.get_webview_window("panel").expect("panel window"))?;
            // keys someone else holds leave Wilco running without them; Settings says why
            #[cfg(not(target_os = "linux"))]
            if let Err(e) = panel::bind_keys(&handle) {
                eprintln!("wilco: {e}");
            }
            // one picture at a time, with the card cleared of talk models first
            let h = handle.clone();
            *app.state::<Shared>().drawer.lock().unwrap() =
                Some(crate::pictures::thread(move || {
                    let (port, key) = h.state::<Shared>().shelf.engine();
                    for m in wilco_core::live::list(port, &key).unwrap_or_default() {
                        if m.state != wilco_core::live::State::Unloaded {
                            let _ = wilco_core::live::unload(port, &key, &m.id);
                        }
                    }
                }));
            if let Some(p) = runtime_file("wilco.pid") {
                let _ = std::fs::write(p, std::process::id().to_string());
            }
            // a desk said up by a Wilco that was killed went with it
            #[cfg(target_os = "linux")]
            crate::working::say_desk(false);
            // and the Super+Esc it bound for a job on the person's screen goes now, before
            // any job can bind it again
            #[cfg(target_os = "linux")]
            crate::working::clear_stop_key();
            #[cfg(target_os = "linux")]
            std::thread::spawn(crate::workshop::kill_leftovers);
            // before any browser of this Wilco opens: one the last Wilco left would be swept with it
            #[cfg(target_os = "linux")]
            if let Some(rt) = wilco_core::platform::fs::runtime_dir() {
                wilco_core::browse::launch::sweep(&rt.join("wilco/desk"));
            }
            #[cfg(target_os = "linux")]
            wilco_core::browse::files::sweep_parts(&wilco_core::browse::files::cache_dir());
            #[cfg(target_os = "linux")]
            let _ = crate::browse::APP.set(handle.clone());
            #[cfg(target_os = "linux")]
            crate::browse::idle_closer(handle.clone());
            // logout or `wilco quit` (SIGTERM, SIGHUP) quits like the menu does
            let h = handle.clone();
            let _ = ctrlc::set_handler(move || {
                let h2 = h.clone();
                let _ = h.run_on_main_thread(move || quit(&h2));
            });
            // on Omarchy the bar widget is the mark; a tray icon would be a second one
            #[cfg(target_os = "linux")]
            let widget = crate::desktop::config_root()
                .join("omarchy/plugins/superbirdlabs.wilco")
                .exists();
            #[cfg(not(target_os = "linux"))]
            let widget = false;
            if !widget {
                let open_item = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
                let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
                TrayIconBuilder::with_id("wilco")
                    .icon(Image::from_bytes(STILL)?)
                    .tooltip("Wilco")
                    .menu(&Menu::with_items(app, &[&open_item, &quit_item])?)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, e| match e.id.as_ref() {
                        "open" => panel::set_open(true),
                        "quit" => quit(app),
                        _ => {}
                    })
                    .on_tray_icon_event(|_, e| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            rect,
                            ..
                        } = e
                        {
                            #[cfg(target_os = "linux")]
                            let _ = rect;
                            #[cfg(target_os = "linux")]
                            panel::toggle();
                            #[cfg(not(target_os = "linux"))]
                            panel::toggle_at(rect);
                        }
                    })
                    .build(app)?;
            }
            let handle2 = handle.clone();
            engine_thread(handle.clone(), quit_rx, done_tx);
            crate::now::start(handle.clone());
            tray_thread(handle);
            if open {
                panel::set_open(true);
            }
            if let Some(view) = sheets {
                crate::sheets::show_at(&handle2, view.as_deref());
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Wilco could not start");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_private_check_approves_by_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data/wilco");
        std::fs::create_dir_all(&data).unwrap();
        assert!(!private_check(&data, &std::env::temp_dir()), "no mark");
        std::fs::write(data.join(PRIVATE_MARK), "").unwrap();
        assert!(private_check(&data, &std::env::temp_dir()));
        // the mark outside the temporary folder (a real data folder) does not count
        assert!(!private_check(&data, &tmp.path().join("elsewhere")));
    }

    #[test]
    fn the_bar_is_told_call_over_work_and_rest() {
        assert_eq!(state_word(true, true), "call");
        assert_eq!(state_word(true, false), "call");
        assert_eq!(state_word(false, true), "work");
        assert_eq!(state_word(false, false), "rest");
    }

    #[test]
    fn a_model_out_of_room_on_the_card_says_so() {
        use wilco_core::status::{Facts, ModelState};
        let mut f = Facts::default();
        let mut set = |id: &str, st: ModelState| {
            f.models.entry(id.into()).or_default().state = Some(st);
        };
        set(
            "qwen3.6-35b-a3b-fast",
            ModelState::Failed("It stopped. The engine said: load_model: out of memory".into()),
        );
        set(
            "lfm3-1.7b",
            ModelState::Failed("It stopped. The engine said: bad file".into()),
        );
        set("minicpm5-15b-a2.5b", ModelState::Loaded);
        assert_eq!(
            room_failure("qwen3.6-35b-a3b-fast", &f).as_deref(),
            Some("No room on the graphics card for qwen3.6.")
        );
        assert_eq!(
            room_failure("lfm3-1.7b", &f),
            None,
            "failed for another reason"
        );
        assert_eq!(room_failure("minicpm5-15b-a2.5b", &f), None, "not failing");
        assert_eq!(room_failure("unknown", &f), None);
    }

    #[test]
    fn the_room_wait_is_short_and_skipped_for_an_unknown_model() {
        use wilco_core::status::{Board, ModelState};
        let b = Board::new();
        let t = Instant::now();
        assert_eq!(room_after(&b, "ghost", Duration::from_secs(5)), None);
        assert!(
            t.elapsed() < Duration::from_millis(100),
            "no entry: no wait"
        );
        b.report(|f| {
            f.models.entry("m".into()).or_default().state = Some(ModelState::Loading(0.5))
        });
        let t = Instant::now();
        assert_eq!(room_after(&b, "m", Duration::from_millis(150)), None);
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "still loading: capped"
        );
        b.report(|f| {
            f.models.get_mut("m").unwrap().state =
                Some(ModelState::Failed("load_model: out of memory".into()))
        });
        assert!(room_after(&b, "m", Duration::from_millis(150)).is_some());
    }

    /// A fake engine: `up` fails while `fail_up` says so; `check` fails once when told.
    fn drive(script: Vec<Msg>, ups: Vec<Result<(), String>>) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        for m in script {
            tx.send(m).unwrap();
        }
        let mut ups = ups.into_iter();
        let mut seen = vec![];
        run_engine(
            &rx,
            |_| ups.next().unwrap_or(Ok(())),
            |_: &mut ()| Ok(()),
            |s| {
                seen.push(match s {
                    Status::Starting(t) => format!("starting {t}"),
                    Status::Ready => "ready".into(),
                    Status::Failed(t) => format!("failed {t}"),
                })
            },
        );
        seen
    }

    #[cfg(unix)]
    #[test]
    fn a_picture_added_comes_from_a_paste_or_a_file() {
        use base64::Engine as _;
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n rest of it";
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("shot one.png"), PNG).unwrap();
        let pasted = format!("data:image/png;base64,{}", b64(PNG));
        assert_eq!(added_picture(&pasted, d.path()).unwrap(), PNG);
        assert_eq!(added_picture("~/shot one.png", d.path()).unwrap(), PNG);
        let file = format!("file://{}/shot%20one.png", d.path().display());
        assert_eq!(added_picture(&file, d.path()).unwrap(), PNG);
        assert!(added_picture("data:image/png;base64,!!", d.path()).is_err());
        assert!(added_picture("/nope.png", d.path())
            .unwrap_err()
            .contains("/nope.png"));
        // only pictures: not text named .png, not text pasted as one, not another kind of data
        std::fs::write(d.path().join("notes.png"), b"just some words").unwrap();
        assert!(added_picture("~/notes.png", d.path())
            .unwrap_err()
            .contains("not a picture"));
        let text = format!("data:image/png;base64,{}", b64(b"just some words"));
        assert!(added_picture(&text, d.path()).is_err());
        let other = format!("data:text/plain;base64,{}", b64(PNG));
        assert!(added_picture(&other, d.path()).is_err());
        // only plain files: a device or a pipe never hangs the ask or fills memory
        std::os::unix::fs::symlink("/dev/zero", d.path().join("zero.png")).unwrap();
        assert!(added_picture("~/zero.png", d.path()).is_err());
        let fifo = d.path().join("pipe.png");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(added_picture("~/pipe.png", d.path()).is_err());
        // too big: a file, and a paste turned away before it is decoded
        let big = d.path().join("big.png");
        let mut f = std::fs::File::create(&big).unwrap();
        std::io::Write::write_all(&mut f, PNG).unwrap();
        f.set_len(PICTURE_MOST + 1).unwrap();
        assert!(added_picture(big.to_str().unwrap(), d.path())
            .unwrap_err()
            .contains("too big"));
        let huge = format!(
            "data:image/png;base64,{}",
            "A".repeat(PICTURE_MOST as usize / 3 * 4 + 8)
        );
        assert!(added_picture(&huge, d.path())
            .unwrap_err()
            .contains("too big"));
    }

    #[test]
    fn a_test_flight_never_cuts_off_an_answer() {
        assert_eq!(no_flight(true, false), None);
        assert_eq!(no_flight(true, true), Some("Wait for the answer to end."));
        assert_eq!(no_flight(false, false), Some("Not ready yet."));
    }

    #[test]
    fn spoken_talk_uses_its_own_model_only_while_that_model_is_here() {
        let mut r = wilco_core::gateway::Routes::default();
        r.aliases.insert("talk".into(), "small".into());
        r.ids = vec!["small".into()];
        assert_eq!(talk_role(&r, Some(true)), "talk");
        r.aliases.insert("talk-spoken".into(), "gone".into());
        assert_eq!(talk_role(&r, Some(true)), "talk", "its model was deleted");
        r.ids.push("gone".into());
        assert_eq!(talk_role(&r, Some(true)), "talk-spoken");
        assert_eq!(
            talk_role(&r, None),
            "talk",
            "typed questions use Ask's model"
        );
    }

    #[test]
    fn a_question_about_the_picture_goes_to_the_model_that_reads_pictures() {
        let mut r = wilco_core::gateway::Routes::default();
        r.aliases.insert("talk".into(), "lfm3-1.7b".into());
        r.ids = vec!["lfm3-1.7b".into()];
        let png = || Ok(vec![1, 2, 3]);
        assert_eq!(answer_role(&r, Some(true), false, png), ("talk", None));
        assert_eq!(
            answer_role(&r, Some(true), true, png),
            ("talk", None),
            "with no model that reads pictures, it still answers, from the words"
        );
        r.aliases.insert("see".into(), "gemma-gone".into());
        assert_eq!(
            answer_role(&r, None, true, png),
            ("talk", None),
            "its model was deleted"
        );
        r.ids.push("gemma-gone".into());
        assert_eq!(
            answer_role(&r, Some(true), true, png),
            ("see", Some(vec![1, 2, 3]))
        );
        assert_eq!(answer_role(&r, None, false, png), ("talk", None));
        assert_eq!(
            answer_role(&r, None, true, || Err("That picture is gone".into())),
            ("talk", None),
            "a picture that is gone still gets the question answered"
        );
    }

    #[test]
    fn a_restart_says_why_it_starts_again() {
        let seen = drive(
            vec![Msg::Restart("Taking huge off the list".into()), Msg::Quit],
            vec![Ok(()), Ok(())],
        );
        assert_eq!(
            seen,
            ["ready", "starting Taking huge off the list", "ready"]
        );
    }

    #[test]
    fn a_failed_restart_can_be_tried_again() {
        let seen = drive(
            vec![
                Msg::Restart(ADDING.into()),
                Msg::Restart(ADDING.into()),
                Msg::Quit,
            ],
            vec![Ok(()), Err("no".into()), Ok(())],
        );
        assert_eq!(
            seen,
            [
                "ready",
                "starting Adding the new model",
                "failed no",
                "starting Adding the new model",
                "ready"
            ]
        );
    }

    #[test]
    fn a_failed_first_start_still_listens_for_a_restart_and_quit() {
        let seen = drive(
            vec![Msg::Restart(ADDING.into()), Msg::Quit],
            vec![Err("No models found".into()), Ok(())],
        );
        assert_eq!(
            seen,
            [
                "failed No models found",
                "starting Adding the new model",
                "ready"
            ]
        );
    }
}
