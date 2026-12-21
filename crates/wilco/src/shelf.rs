//! The models on this computer, as the panel sees them: what each is, what it
//! is used for, whether it is on the card right now, and getting more.
use crate::app::{Msg, Shared};
use crate::library::{free_space, remaining, room_for};
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use wilco_core::gateway::Routes;
use wilco_core::{
    card, catalog, config, hub, live, machine, models, models::LocalModel, modelscope, roles,
    scanner, status, voices,
};

#[derive(Default)]
pub struct Shelf {
    routes: Mutex<Arc<RwLock<Routes>>>,
    /// (largest graphics card memory, computer memory, models folder)
    room: Mutex<(u64, u64, std::path::PathBuf)>,
    pub(crate) local: Mutex<Vec<LocalModel>>,
    /// One live connection per engine start; the panel's latest channel gets the news.
    watching: Mutex<Option<(usize, live::Watching)>>,
    /// Counts engine starts.
    starts: std::sync::atomic::AtomicUsize,
    listener: Arc<Mutex<Option<Channel<Change>>>>,
    downloading: Mutex<Option<Arc<AtomicBool>>>,
}

impl Shelf {
    pub fn set(
        &self,
        routes: Arc<RwLock<Routes>>,
        m: &machine::Machine,
        local: Vec<LocalModel>,
        cfg: &config::Config,
    ) {
        *self.routes.lock().unwrap() = routes;
        let vram = m
            .cards
            .iter()
            .filter(|c| c.vendor.holds_models())
            .map(|c| c.vram)
            .max()
            .unwrap_or(0);
        *self.room.lock().unwrap() = (vram, m.ram, cfg.models_dir.clone());
        *self.local.lock().unwrap() = local;
        self.starts.fetch_add(1, Ordering::SeqCst);
    }
    /// The models folder, known before the engine starts.
    pub fn set_dir(&self, dir: &Path) {
        self.room.lock().unwrap().2 = dir.to_path_buf();
    }
    /// (largest graphics card memory, computer memory, models folder)
    pub(crate) fn room_now(&self) -> (u64, u64, std::path::PathBuf) {
        self.room.lock().unwrap().clone()
    }
    pub fn routes(&self) -> Arc<RwLock<Routes>> {
        self.routes.lock().unwrap().clone()
    }
    pub fn resolve(&self, role: &str) -> Result<String, String> {
        self.routes().read().unwrap().resolve(Some(role))
    }
    /// Counts engine starts: a new count is a new engine.
    pub(crate) fn starts(&self) -> usize {
        self.starts.load(Ordering::SeqCst)
    }

    /// What this computer has for each job, for what is missing.
    pub(crate) fn have(&self, m: &machine::Machine) -> status::Have {
        let (port, key) = self.engine();
        let on_card = live::list(port, &key).unwrap_or_default();
        let local = self.local.lock().unwrap().clone();
        let can = |role: &str| {
            local
                .iter()
                .any(|x| roles::fits(role, &can_of(x, &on_card)))
        };
        let dir = self.room.lock().unwrap().2.clone();
        status::Have {
            talk: self.resolve("talk").is_ok(),
            see: can("see"),
            listen: can("listen"),
            voice: !voices::find(&dir).is_empty(),
            draw_model: wilco_core::draw::DrawSet::find(&dir).is_some(),
            draw_engine: wilco_core::engines::sd_ready(m),
            card: m
                .cards
                .iter()
                .any(|c| c.vendor.holds_models() && c.vram > 0),
        }
    }

    pub(crate) fn engine(&self) -> (u16, String) {
        let r = self.routes();
        let r = r.read().unwrap();
        (r.upstream, r.upstream_key.clone())
    }
}

#[derive(Serialize)]
pub struct Row {
    id: String,
    /// Bytes on disk, all parts and the extra file included.
    size: u64,
    /// What it is chosen for: talk, quick, see...
    roles: Vec<String>,
    state: live::State,
    /// What it takes besides text, as the engine says: image, audio.
    inputs: Vec<String>,
    /// The context it runs with: our setting, else the model's own.
    context: u32,
    /// Everything known about it: its file and its card.
    facts: card::Facts,
    /// How it runs on this computer.
    fit: hub::Fit,
    /// What it does: talks, sees, hears, speaks.
    can: roles::Can,
}

fn facts_of(m: &LocalModel) -> card::Facts {
    card::facts(&m.id, &m.path, m.mmproj.as_deref())
}

/// A model's files on disk: all its parts, and its extra file (pictures or sound).
fn size_on_disk(m: &LocalModel) -> u64 {
    let len = |p: &Path| std::fs::metadata(p).map(|x| x.len()).unwrap_or(0);
    let stem = m
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let (base, _) = scanner::part_of(&stem);
    let parts: u64 = std::fs::read_dir(m.path.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "gguf"))
        .filter(|p| {
            p.file_stem()
                .is_some_and(|s| scanner::part_of(&s.to_string_lossy()).0 == base)
        })
        .map(|p| len(&p))
        .sum();
    parts.max(len(&m.path)) + m.mmproj.as_deref().map_or(0, len)
}

#[tauri::command]
pub async fn models(state: State<'_, Shared>) -> Result<Vec<Row>, String> {
    let shelf = &state.shelf;
    let (port, key) = shelf.engine();
    let on_card = live::list(port, &key).unwrap_or_default();
    let aliases = shelf.routes().read().unwrap().aliases.clone();
    let local = shelf.local.lock().unwrap().clone();
    let (vram, ram, _) = shelf.room.lock().unwrap().clone();
    Ok(local
        .iter()
        .map(|m| {
            let live = on_card.iter().find(|l| l.id == m.id);
            let size = size_on_disk(m);
            Row {
                id: m.id.clone(),
                size,
                fit: hub::fit(size, vram, ram),
                can: can_of(m, &on_card),
                roles: aliases
                    .iter()
                    .filter(|(_, id)| **id == m.id)
                    .map(|(r, _)| r.clone())
                    .collect(),
                state: live.map_or(live::State::Unloaded, |l| l.state.clone()),
                inputs: live.map_or(vec![], |l| l.inputs.clone()),
                context: m.ctx.unwrap_or(live.map_or(0, |l| l.context)),
                facts: facts_of(m),
            }
        })
        .collect())
}

#[derive(Serialize, Clone)]
pub struct Change {
    id: String,
    state: live::State,
}

/// Sends every change of every model's state until the panel asks again.
#[tauri::command]
pub fn watch_models(on: Channel<Change>, state: State<'_, Shared>) {
    let shelf = &state.shelf;
    *shelf.listener.lock().unwrap() = Some(on);
    let (port, key) = shelf.engine();
    let start = shelf.starts.load(Ordering::SeqCst);
    let mut watching = shelf.watching.lock().unwrap();
    if watching.as_ref().is_some_and(|(s, _)| *s == start) {
        return;
    }
    let listener = shelf.listener.clone();
    let w = live::watch(port, &key, move |id, state| {
        if let Some(on) = listener.lock().unwrap().as_ref() {
            let _ = on.send(Change { id, state });
        }
    });
    if let Some((_, old)) = watching.replace((start, w)) {
        old.stop();
    }
}

pub(crate) fn check_known(ids: &[String], id: &str) -> Result<(), String> {
    if ids.iter().any(|i| i == id) {
        Ok(())
    } else {
        Err(format!("There is no model called \"{id}\" here."))
    }
}

pub(crate) fn known(state: &Shared, id: &str) -> Result<(), String> {
    check_known(&state.shelf.routes().read().unwrap().ids, id)
}

#[tauri::command]
pub async fn load(id: String, state: State<'_, Shared>) -> Result<(), String> {
    known(&state, &id)?;
    let (port, key) = state.shelf.engine();
    live::load(port, &key, &id)
}

/// Unloading the model writing an answer would cut it off without a word.
fn answering_now(answering: Option<&str>, id: &str) -> bool {
    answering == Some(id)
}

#[tauri::command]
pub async fn unload(id: String, state: State<'_, Shared>) -> Result<(), String> {
    known(&state, &id)?;
    let answering = state
        .answering
        .lock()
        .unwrap()
        .as_ref()
        .map(|(_, m)| m.clone());
    if answering_now(answering.as_deref(), &id) {
        return Err(format!("{id} is writing an answer: wait for it to end."));
    }
    let (port, key) = state.shelf.engine();
    live::unload(port, &key, &id)
}

/// What a model can do: as the engine lists it, else from its files.
fn can_of(m: &LocalModel, on_card: &[live::Model]) -> roles::Can {
    match on_card.iter().find(|l| l.id == m.id) {
        Some(l) => roles::from_modalities(&l.inputs, &l.outputs, models::is_transcriber(m)),
        None => roles::from_files(&m.path, m.mmproj.as_deref()),
    }
}

#[derive(Serialize)]
pub struct Choice {
    id: String,
    size: u64,
    /// How it runs here, in plain words.
    fit: String,
    /// A voice's folder, and its speakers.
    folder: String,
    speakers: Vec<String>,
    default_speaker: Option<String>,
    /// A model's facts (a voice has none).
    facts: Option<card::Facts>,
}

#[derive(Serialize)]
pub struct RoleRow {
    role: String,
    /// The model it uses now; none means the default (Talk: the same as Ask).
    current: Option<String>,
    /// The voice's speaker now.
    speaker: Option<String>,
    choices: Vec<Choice>,
}

#[derive(Serialize)]
pub struct Roles {
    roles: Vec<RoleRow>,
    /// Voices tried on this computer and not yet in the models folder, to copy in.
    tried: Vec<Choice>,
}

fn voice_choice(f: voices::Found) -> Choice {
    Choice {
        id: f.id,
        size: f.size,
        fit: "Runs on the processor".into(),
        folder: f.folder,
        speakers: f.speakers,
        default_speaker: f.default_speaker,
        facts: None,
    }
}

/// Each role, the model it uses, and every model on disk that can do it.
#[tauri::command]
pub async fn roles(state: State<'_, Shared>) -> Result<Roles, String> {
    let shelf = &state.shelf;
    let (port, key) = shelf.engine();
    let on_card = live::list(port, &key).unwrap_or_default();
    let aliases = shelf.routes().read().unwrap().aliases.clone();
    let local = shelf.local.lock().unwrap().clone();
    let (vram, ram, dir) = shelf.room.lock().unwrap().clone();
    let cfg = config::load_or_create()?;
    let fit = |size: u64, cpu: bool| {
        if cpu || vram == 0 {
            "Runs on the processor"
        } else if size <= vram {
            "Fits on the graphics card, fast"
        } else if size <= vram + ram {
            "Part on the graphics card, slower"
        } else {
            "Too big for this computer"
        }
        .to_string()
    };
    let found = voices::find(&dir);
    let mut rows = vec![];
    for role in roles::ROLES {
        let (current, speaker, choices) = if *role == "voice" {
            let kokoro = voices::KOKORO;
            let current = cfg
                .voice
                .clone()
                .filter(|v| found.iter().any(|f| &f.id == v))
                .or_else(|| {
                    found
                        .iter()
                        .any(|f| f.id == kokoro)
                        .then(|| kokoro.to_string())
                });
            let speaker = cfg.speaker.clone().or_else(|| {
                found
                    .iter()
                    .find(|f| Some(&f.id) == current.as_ref())
                    .and_then(|f| f.default_speaker.clone())
            });
            (
                current,
                speaker,
                found.iter().cloned().map(voice_choice).collect(),
            )
        } else {
            let choices: Vec<Choice> = local
                .iter()
                .filter(|m| roles::fits(role, &can_of(m, &on_card)))
                .map(|m| {
                    let size = size_on_disk(m);
                    Choice {
                        id: m.id.clone(),
                        size,
                        fit: fit(size, models::is_transcriber(m)),
                        folder: String::new(),
                        speakers: vec![],
                        default_speaker: None,
                        facts: Some(facts_of(m)),
                    }
                })
                .collect();
            (aliases.get(*role).cloned(), None, choices)
        };
        // hearing and speaking in one model is offered only when there is one
        if *role == "voice-to-voice" && choices.is_empty() {
            continue;
        }
        rows.push(RoleRow {
            role: role.to_string(),
            current,
            speaker,
            choices,
        });
    }
    let tried = voices::find(&voices::tested_dir())
        .into_iter()
        .filter(|t| !found.iter().any(|f| f.id == t.id))
        .map(voice_choice)
        .collect();
    Ok(Roles { roles: rows, tried })
}

#[derive(Serialize)]
pub struct LanguageCheck {
    /// The question's language, by name.
    language: String,
    /// The job checked, and the model it uses, which does not list the language.
    role: String,
    model: String,
    /// A model on this computer that lists it and can do the job.
    offer: Option<String>,
}

/// Whether the model `role` uses lists the language `text` is written in; None when it
/// does, when its card lists no languages, or when the language cannot be told.
#[tauri::command]
pub async fn language_check(
    text: String,
    role: String,
    state: State<'_, Shared>,
) -> Result<Option<LanguageCheck>, String> {
    let Some(lang) = card::language_of(&text) else {
        return Ok(None);
    };
    let shelf = &state.shelf;
    // a job with no model of its own (talk-spoken, see) is talk's: the note and the offer are both for talk then
    let (role, model) = match shelf.resolve(&role) {
        Ok(m) => (role, m),
        Err(_) => ("talk".to_string(), shelf.resolve("talk")?),
    };
    let (port, key) = shelf.engine();
    let on_card = live::list(port, &key).unwrap_or_default();
    let local = shelf.local.lock().unwrap().clone();
    let Some(chosen) = local.iter().find(|m| m.id == model) else {
        return Ok(None);
    };
    let others: Vec<(&str, card::Facts)> = local
        .iter()
        .filter(|m| m.id != model && roles::fits(&role, &can_of(m, &on_card)))
        .map(|m| (m.id.as_str(), facts_of(m)))
        .collect();
    let others = others.iter().map(|(id, f)| (*id, f));
    Ok(
        card::better(lang, &facts_of(chosen), others).map(|offer| LanguageCheck {
            language: card::language_name(lang),
            role: role.clone(),
            model,
            offer: offer.map(str::to_string),
        }),
    )
}

/// Makes `role` (talk, quick, listen...) mean this model, now and after a restart.
#[tauri::command]
pub fn use_for(role: String, id: String, state: State<'_, Shared>) -> Result<(), String> {
    if role == "voice" || !roles::ROLES.contains(&role.as_str()) {
        return Err(format!(
            "\"{role}\" is not something a model can be chosen for."
        ));
    }
    known(&state, &id)?;
    let (port, key) = state.shelf.engine();
    let on_card = live::list(port, &key).unwrap_or_default();
    let fits = state
        .shelf
        .local
        .lock()
        .unwrap()
        .iter()
        .find(|m| m.id == id)
        .is_some_and(|m| roles::fits(&role, &can_of(m, &on_card)));
    if !fits {
        return Err(format!("{id} cannot do that."));
    }
    config::choose(&role, &id)?;
    state
        .shelf
        .routes()
        .write()
        .unwrap()
        .aliases
        .insert(role, id);
    Ok(())
}

/// Why model `id` cannot come off the list: a job uses it, or it is the last one.
fn cannot_hide(
    id: &str,
    aliases: &std::collections::BTreeMap<String, String>,
    count: usize,
) -> Option<String> {
    if let Some((role, _)) = aliases.iter().find(|(_, m)| *m == id) {
        let job = match role.as_str() {
            "talk" => "answering what you type",
            "talk-spoken" => "answering when you talk",
            "quick" => "quick answers",
            "talk-careful" => "careful answers",
            "work" => "jobs with tools",
            "see" => "reading pictures",
            "listen" => "writing down speech",
            "voice-to-voice" => "hearing and answering aloud",
            r => r,
        };
        return Some(format!(
            "{id} is used for {job}. Choose another model for it first."
        ));
    }
    (count <= 1).then(|| format!("{id} is the only model left."))
}

/// Takes a model off the list (`listed` false) or puts it back. Its files
/// stay where they are; the engine starts again without it, or with it.
/// Why the engine cannot start again right now: it would cut off an answer, a recording or a download.
pub(crate) fn not_now(answering: bool, busy: usize, mic: bool) -> Option<&'static str> {
    if answering {
        Some("Wait for the answer to end: the engine starts again for this.")
    } else if mic {
        Some("Wait until it stops listening: the engine starts again for this.")
    } else if busy > 0 {
        Some("Wait for what it is doing to end: the engine starts again for this.")
    } else {
        None
    }
}

/// Takes a model off the list (`listed` false) or puts it back. Its files
/// stay where they are; the engine starts again without it, or with it.
#[tauri::command]
pub fn list_model(id: String, listed: bool, state: State<'_, Shared>) -> Result<(), String> {
    if listed {
        if !config::load_or_create()?.hidden.contains(&id) {
            return Err(format!("{id} is not off the list."));
        }
    } else {
        known(&state, &id)?;
        let aliases = state.shelf.routes().read().unwrap().aliases.clone();
        let count = state.shelf.local.lock().unwrap().len();
        if let Some(why) = cannot_hide(&id, &aliases, count) {
            return Err(why);
        }
    }
    if let Some(why) = not_now(
        state.answering.lock().unwrap().is_some(),
        state.busy.load(Ordering::SeqCst),
        state.recorder.lock().unwrap().is_some(),
    ) {
        return Err(why.into());
    }
    config::list(&id, listed)?;
    if let Some(tx) = state.engine.lock().unwrap().as_ref() {
        let _ = tx.send(Msg::Restart(if listed {
            format!("Putting {id} back")
        } else {
            format!("Taking {id} off the list")
        }));
    }
    Ok(())
}

/// The models taken off the list, to put back.
#[tauri::command]
pub fn hidden_models() -> Result<Vec<String>, String> {
    Ok(config::load_or_create()?.hidden)
}

/// Speak's voice from now on, with one of its speakers; Speak, Talk and the address use it at once.
#[tauri::command]
pub fn use_voice(
    id: String,
    speaker: Option<String>,
    state: State<'_, Shared>,
) -> Result<(), String> {
    let dir = state.shelf.room.lock().unwrap().2.clone();
    let found = voices::find(&dir);
    let Some(f) = found.iter().find(|f| f.id == id) else {
        return Err(format!("There is no voice called \"{id}\" here."));
    };
    if let Some(s) = &speaker {
        if !f.speakers.contains(s) {
            return Err(format!("{id} has no speaker called \"{s}\"."));
        }
    }
    config::choose_voice(&id, speaker.as_deref())?;
    state.shelf.routes().write().unwrap().voice = voices::chosen(&dir, &id, speaker.as_deref());
    Ok(())
}

/// Copies a voice tried on this computer into `<models>/voices/`, then uses it.
/// The originals stay; nothing already there is replaced.
#[tauri::command]
pub async fn copy_voice(id: String, state: State<'_, Shared>) -> Result<(), String> {
    let Some(src) = voices::find(&voices::tested_dir())
        .into_iter()
        .find(|f| f.id == id)
    else {
        return Err(format!("There is no voice called \"{id}\" to copy."));
    };
    let dir = state.shelf.room.lock().unwrap().2.clone();
    let got = voices::copy(&src, &dir.join("voices"))?;
    use_voice(got.id, None, state)
}

/// Where models can be found.
enum Source {
    Hf,
    ModelScope,
}

fn source(from: Option<&str>) -> Result<Source, String> {
    match from {
        None | Some("hf") => Ok(Source::Hf),
        Some("modelscope") => Ok(Source::ModelScope),
        Some(other) => Err(format!(
            "There is no place called \"{other}\" to get models from."
        )),
    }
}

#[tauri::command]
pub async fn search(
    query: Option<String>,
    from: Option<String>,
) -> Result<Vec<hub::Found>, String> {
    match source(from.as_deref())? {
        Source::Hf => hub::search(query.as_deref()),
        Source::ModelScope => modelscope::search(query.as_deref()),
    }
}

#[tauri::command]
pub async fn plan(
    repo: String,
    from: Option<String>,
    state: State<'_, Shared>,
) -> Result<hub::Pick, String> {
    let (vram, ram, _) = state.shelf.room.lock().unwrap().clone();
    match source(from.as_deref())? {
        Source::Hf => hub::plan(&repo, vram, ram),
        Source::ModelScope => modelscope::plan(&repo, vram, ram),
    }
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind")]
pub enum Fetch {
    Progress {
        done: u64,
        total: u64,
    },
    /// On disk and checked; the engine is restarting to add it.
    Done,
    Failed {
        text: String,
    },
}

/// Downloads the version of `repo` that suits this computer into the models
/// folder, then restarts the engine with it. One download at a time.
#[tauri::command]
pub fn download(
    repo: String,
    from: Option<String>,
    on: Channel<Fetch>,
    app: AppHandle,
) -> Result<(), String> {
    let from = source(from.as_deref())?;
    let name = format!("Downloading {}", repo.rsplit('/').next().unwrap_or(&repo));
    fetch_then_restart(
        app,
        on,
        name,
        true,
        move |vram, ram, dir, progress, stop| match from {
            Source::Hf => {
                let p = hub::plan(&repo, vram, ram)?;
                room_for(remaining(dir, &p), p.fit, free_space(dir))?;
                hub::download(&p, dir, progress, stop).map(|_| ())
            }
            Source::ModelScope => {
                let p = modelscope::plan(&repo, vram, ram)?;
                room_for(remaining(dir, &p), p.fit, free_space(dir))?;
                modelscope::download(&p, dir, progress, stop).map(|_| ())
            }
        },
    )
}

/// Runs a download on its own thread with progress on `on`, then restarts the
/// engine so the new models are used. One download at a time; Stop stops it.
pub(crate) fn fetch_then_restart(
    app: AppHandle,
    on: Channel<Fetch>,
    name: String,
    restart: bool,
    job: impl FnOnce(u64, u64, &Path, &mut dyn FnMut(u64, u64), &AtomicBool) -> Result<(), String>
        + Send
        + 'static,
) -> Result<(), String> {
    let state = app.state::<Shared>();
    let (vram, ram, dir) = state.shelf.room.lock().unwrap().clone();
    hub::check_dir(&dir)?;
    let stop = claim(&state)?;
    let app2 = app.clone();
    std::thread::spawn(move || {
        let shared = app2.state::<Shared>();
        shared.busy.fetch_add(1, Ordering::SeqCst);
        let board = status::Downloading::start("models", &name, Some("stop_download"));
        let result = job(
            vram,
            ram,
            &dir,
            &mut |done, total| {
                board.progress(done, total);
                let _ = on.send(Fetch::Progress { done, total });
            },
            &stop,
        );
        shared.busy.fetch_sub(1, Ordering::SeqCst);
        *shared.shelf.downloading.lock().unwrap() = None;
        match &result {
            Ok(_) => drop(board),
            Err(text) => board.fail(text),
        }
        match result {
            Ok(_) => {
                let _ = on.send(Fetch::Done);
                // only a model the engine runs needs it started again (that stops what it is doing)
                if restart {
                    if let Some(tx) = shared.engine.lock().unwrap().as_ref() {
                        let _ = tx.send(Msg::Restart(crate::app::ADDING.into()));
                    }
                }
            }
            Err(text) => {
                let _ = on.send(Fetch::Failed { text });
            }
        }
    });
    Ok(())
}

/// Takes the one download slot; Stop sets the flag it returns.
fn claim(state: &Shared) -> Result<Arc<AtomicBool>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let mut d = state.shelf.downloading.lock().unwrap();
    if d.is_some() {
        return Err("Another download is running. Wait for it, or stop it.".into());
    }
    *d = Some(stop.clone());
    Ok(stop)
}

/// A model that draws is not gotten where the platform has no Draw.
pub(crate) fn draw_refused(e: &catalog::Entry, no_draw: Option<&str>) -> Result<(), String> {
    match no_draw {
        Some(line) if e.roles.iter().any(|r| r == "draw") => Err(line.into()),
        _ => Ok(()),
    }
}

/// Gets one model from the catalog (what a missing job needs), then restarts the engine with it.
#[tauri::command]
pub fn get_model(id: String, on: Channel<Fetch>, app: AppHandle) -> Result<(), String> {
    let entry = catalog::catalog()
        .iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("There is no model called \"{id}\" in the catalog."))?;
    draw_refused(entry, wilco_core::platform::can().draw)?;
    let name = format!("Downloading {}", entry.name);
    let restart = catalog::in_engine(entry);
    fetch_then_restart(app, on, name, restart, move |_, _, dir, progress, stop| {
        catalog::download(&[entry], dir, progress, stop)
    })
}

/// Fetches the drawing engine now, rather than with the first picture. Stop stops it.
#[tauri::command]
pub fn get_draw_engine(app: AppHandle) -> Result<(), String> {
    if let Some(line) = wilco_core::platform::can().draw {
        return Err(line.into());
    }
    let stop = claim(&app.state::<Shared>())?;
    std::thread::spawn(move || {
        let shared = app.state::<Shared>();
        shared.busy.fetch_add(1, Ordering::SeqCst);
        let board = status::Downloading::start(
            "draw-engine",
            "Downloading the drawing engine",
            Some("stop_download"),
        );
        let r = wilco_core::engines::ensure_sd(
            &machine::detect(),
            &mut |d, t| board.progress(d, t),
            &stop,
        );
        shared.busy.fetch_sub(1, Ordering::SeqCst);
        *shared.shelf.downloading.lock().unwrap() = None;
        match r {
            Ok(_) => drop(board),
            Err(e) => board.fail(&e),
        }
    });
    Ok(())
}

/// Folders other apps keep models in, under the home folder.
const ELSEWHERE: &[&str] = &[
    "models",
    ".cache/llama.cpp",
    ".lmstudio/models",
    ".cache/lm-studio/models",
    ".cache/huggingface/hub",
    "Downloads",
];

#[derive(Serialize)]
pub struct Folder {
    path: String,
    /// The path as people write it: `~/Downloads`.
    label: String,
    models: Vec<String>,
}

#[derive(Serialize)]
pub struct FirstRun {
    /// What this computer can do, in plain words.
    can: String,
    /// Folders with talk models in them, to use with no download.
    found: Vec<Folder>,
    starter: catalog::Pack,
    talk: catalog::Pack,
}

fn talk_models(preset: Option<&Path>, dir: &Path) -> Vec<String> {
    models::import(preset, dir, &|p| p.exists())
        .0
        .iter()
        .filter(|m| !models::is_transcriber(m))
        .map(|m| m.id.clone())
        .collect()
}

fn found_elsewhere(models_dir: &Path) -> Vec<Folder> {
    let home = dirs::home_dir().unwrap_or_default();
    ELSEWHERE
        .iter()
        .map(|d| (home.join(d), format!("~/{d}")))
        .filter(|(d, _)| d != models_dir && d.is_dir())
        .filter_map(|(d, label)| {
            let models = talk_models(None, &d);
            (!models.is_empty()).then(|| Folder {
                path: d.to_string_lossy().into(),
                label,
                models,
            })
        })
        .collect()
}

/// What the first-run sheet shows, or nothing when there is a model to talk to.
#[tauri::command]
pub async fn first_run() -> Result<Option<FirstRun>, String> {
    let cfg = config::load_or_create()?;
    if !talk_models(cfg.preset.as_deref(), &cfg.models_dir).is_empty() {
        return Ok(None);
    }
    let m = machine::detect();
    let no_draw = wilco_core::platform::can().draw;
    Ok(Some(FirstRun {
        can: catalog::can_do(&m, no_draw),
        found: found_elsewhere(&cfg.models_dir),
        starter: catalog::pack(
            &catalog::without_draw(catalog::starter(m.class), no_draw),
            &cfg.models_dir,
        ),
        talk: catalog::pack(&catalog::just_talk(m.class), &cfg.models_dir),
    }))
}

/// Uses the models in a folder the first-run sheet found: it becomes the
/// models folder, and the engine starts with them.
#[tauri::command]
pub fn use_folder(path: String, state: State<'_, Shared>) -> Result<(), String> {
    let dir = Path::new(&path);
    let models_dir = state.shelf.room.lock().unwrap().2.clone();
    if !found_elsewhere(&models_dir)
        .iter()
        .any(|f| Path::new(&f.path) == dir)
    {
        return Err(format!("There are no models to use in {path}."));
    }
    config::use_models_dir(dir)?;
    state.shelf.room.lock().unwrap().2 = dir.to_path_buf();
    if let Some(tx) = state.engine.lock().unwrap().as_ref() {
        let _ = tx.send(Msg::Restart(crate::app::ADDING.into()));
    }
    Ok(())
}

/// Downloads the starter pack (`starter`) or just the quick model (`talk`)
/// for this computer, then restarts the engine with them.
#[tauri::command]
pub fn get_pack(which: String, on: Channel<Fetch>, app: AppHandle) -> Result<(), String> {
    let class = machine::detect().class;
    let (entries, name) = match which.as_str() {
        "starter" => (catalog::starter(class), "Downloading the starter pack"),
        "talk" => (catalog::just_talk(class), "Downloading a quick model"),
        _ => return Err(format!("There is no pack called \"{which}\".")),
    };
    fetch_then_restart(
        app,
        on,
        name.into(),
        true,
        move |_, _, dir, progress, stop| catalog::download(&entries, dir, progress, stop),
    )
}

#[tauri::command]
pub fn stop_download(state: State<'_, Shared>) {
    if let Some(s) = state.shelf.downloading.lock().unwrap().as_ref() {
        s.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawing_model_is_refused_where_the_platform_cannot_draw() {
        let by = |id: &str| catalog::catalog().iter().find(|e| e.id == id).unwrap();
        let line = Some("Draw is not on Linux ARM yet.");
        let flux = by("flux3-image-klein");
        assert_eq!(
            draw_refused(flux, line),
            Err("Draw is not on Linux ARM yet.".into())
        );
        assert_eq!(draw_refused(flux, None), Ok(()));
        let talk = catalog::catalog()
            .iter()
            .find(|e| !e.roles.iter().any(|r| r == "draw"))
            .unwrap();
        assert_eq!(draw_refused(talk, line), Ok(()));
    }

    #[test]
    fn from_names_the_place() {
        assert!(matches!(source(None), Ok(Source::Hf)));
        assert!(matches!(source(Some("hf")), Ok(Source::Hf)));
        assert!(matches!(source(Some("modelscope")), Ok(Source::ModelScope)));
        assert_eq!(
            source(Some("ftp")).err(),
            Some("There is no place called \"ftp\" to get models from.".to_string())
        );
    }

    #[test]
    fn a_look_for_a_model_not_here_is_refused() {
        let ids = vec!["a".to_string(), "b".to_string()];
        assert_eq!(check_known(&ids, "b"), Ok(()));
        assert_eq!(
            check_known(&ids, "zz"),
            Err("There is no model called \"zz\" here.".to_string())
        );
    }

    #[test]
    fn the_models_folder_is_known_before_the_engine_starts() {
        let shelf = Shelf::default();
        assert!(hub::check_dir(&shelf.room.lock().unwrap().2).is_err());
        // an absolute place on this OS: "/tmp/models" has no drive on Windows
        shelf.set_dir(&std::env::temp_dir().join("models"));
        assert!(hub::check_dir(&shelf.room.lock().unwrap().2).is_ok());
    }

    #[test]
    fn the_model_writing_an_answer_is_not_unloaded() {
        assert!(answering_now(Some("m"), "m"));
        assert!(!answering_now(Some("m"), "other"));
        assert!(!answering_now(None, "m"));
    }

    #[test]
    fn a_model_a_job_uses_or_the_last_one_stays_on_the_list() {
        let aliases = std::collections::BTreeMap::from([("see".to_string(), "qwen".to_string())]);
        assert_eq!(
            cannot_hide("qwen", &aliases, 3).unwrap(),
            "qwen is used for reading pictures. Choose another model for it first."
        );
        assert_eq!(
            cannot_hide("huge", &aliases, 1).unwrap(),
            "huge is the only model left."
        );
        assert_eq!(cannot_hide("huge", &aliases, 3), None);
        let work = std::collections::BTreeMap::from([("work".to_string(), "qwen".to_string())]);
        assert_eq!(
            cannot_hide("qwen", &work, 3).unwrap(),
            "qwen is used for jobs with tools. Choose another model for it first."
        );
    }

    #[test]
    fn the_list_never_changes_under_an_answer_a_recording_or_a_download() {
        let wait = |answering, busy, mic| not_now(answering, busy, mic);
        assert_eq!(wait(false, 0, false), None);
        assert_eq!(
            wait(true, 1, false).unwrap(),
            "Wait for the answer to end: the engine starts again for this."
        );
        assert_eq!(
            wait(false, 0, true).unwrap(),
            "Wait until it stops listening: the engine starts again for this."
        );
        assert_eq!(
            wait(false, 1, false).unwrap(),
            "Wait for what it is doing to end: the engine starts again for this."
        );
    }
}
