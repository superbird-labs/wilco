//! Listen in the panel: a recording or video dropped on it, or its path
//! pasted in the box, written down by the speech model.
use crate::app::Shared;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use wilco_core::listen;

/// What the page hears about a recording being written down.
#[derive(Serialize, Clone)]
#[serde(tag = "kind")]
pub enum Heard {
    /// Getting ready; the text says what is happening.
    Waiting {
        text: String,
    },
    /// The microphone is on.
    Recording,
    /// The person spoke over the answer: its voice and its words were stopped.
    CutIn,
    /// How loud it is right now, 0 to 1 (while talking).
    Level {
        level: f32,
    },
    Piece {
        done: usize,
        total: usize,
    },
    /// `sure`: how sure the speech model was that it heard speech, 0 to 1.
    Done {
        text: String,
        sure: f32,
    },
    Failed {
        text: String,
    },
}

/// A path as people paste it: quoted, from a file manager as `file://` with
/// `%20` for spaces, or starting with `~`.
pub(crate) fn resolve(said: &str, home: &std::path::Path) -> PathBuf {
    let s = said.trim().trim_matches(|c| c == '\'' || c == '"');
    if let Some(rest) = s.strip_prefix("file://") {
        let b = rest.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = (b[i] == b'%' && i + 3 <= b.len())
                .then(|| std::str::from_utf8(&b[i + 1..i + 3]).ok())
                .flatten()
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            match hex {
                Some(h) => {
                    out.push(h);
                    i += 3;
                }
                None => {
                    out.push(b[i]);
                    i += 1;
                }
            }
        }
        return PathBuf::from(String::from_utf8_lossy(&out).to_string());
    }
    match s.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(s),
    }
}

/// Writes down the words in `path`; progress and the words come on `on`. One at a time.
#[tauri::command]
pub fn listen_file(
    path: String,
    on: tauri::ipc::Channel<Heard>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    use tauri::Manager;
    let shared = app.state::<Shared>();
    let file = resolve(&path, &dirs::home_dir().unwrap_or_default());
    if !file.is_file() {
        return Err(format!("There is no file at {}.", file.display()));
    }
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut l = shared.listening.lock().unwrap();
        if l.is_some() {
            return Err(
                "A recording is already being written down. Wait for it, or stop it.".into(),
            );
        }
        *l = Some(stop.clone());
    }
    shared.busy.fetch_add(1, Ordering::SeqCst);
    let (port, key) = shared.link();
    let name = file
        .file_name()
        .map_or(path.clone(), |n| n.to_string_lossy().to_string());
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let bytes = std::fs::metadata(&file).map_or(0, |m| m.len());
        let written = listen::written(
            &file,
            port,
            &key,
            "listen",
            &mut |done, total| {
                let _ = on.send(Heard::Piece { done, total });
            },
            &stop,
        );
        let words = written.as_ref().map(|w| w.text()).map_err(Clone::clone);
        let heard = written.ok().map(|w| crate::sheets::recording(&w, bytes));
        keep_words(&app, &name, &words, heard, started);
        let s = app.state::<Shared>();
        *s.listening.lock().unwrap() = None;
        s.busy.fetch_sub(1, Ordering::SeqCst);
        let _ = on.send(match words {
            Ok(text) => Heard::Done { text, sure: 1.0 },
            Err(text) => Heard::Failed { text },
        });
    });
    Ok(())
}

/// Words written down become a sheet; the recording itself never does, only its shape.
fn keep_words(
    app: &tauri::AppHandle,
    title: &str,
    words: &Result<String, String>,
    recording: Option<wilco_core::sheets::Recording>,
    started: std::time::Instant,
) {
    use tauri::Manager;
    let Ok(text) = words else { return };
    if text.trim().is_empty() {
        return;
    }
    let mut sheet = crate::sheets::finished(wilco_core::sheets::Kind::Listen, title, started);
    sheet.text = text.clone();
    sheet.recording = recording;
    sheet.model = app.state::<Shared>().shelf.resolve("listen").ok();
    crate::sheets::keep(&sheet, &[]);
}

/// Longest a recording runs before it is ended by itself.
const LONGEST: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Records the microphone until `finish_record`; then, if kept, writes it down like a file.
/// With `talk` it also ends by itself once something was said and then it went
/// quiet, and the words are a question for Ask rather than a sheet of their own.
#[tauri::command]
pub fn record(
    on: tauri::ipc::Channel<Heard>,
    talk: Option<bool>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    let talk = talk == Some(true);
    use tauri::Manager;
    let shared = app.state::<Shared>();
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut l = shared.listening.lock().unwrap();
        if l.is_some() {
            return Err("Something is already being written down. Wait for it, or stop it.".into());
        }
        *l = Some(stop.clone());
    }
    shared.busy.fetch_add(1, Ordering::SeqCst);
    let (keep_tx, keep_rx) = std::sync::mpsc::channel::<bool>();
    *shared.recorder.lock().unwrap() = Some(keep_tx);
    let (port, key) = shared.link();
    // its own thread for the whole recording: the recorder is tied to the thread that starts it
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let ears_dir = wilco_core::ears::dir();
        if talk {
            fetch_ears(&ears_dir, &on);
        }
        let mut ears = talk.then(|| wilco_core::ears::shared(&ears_dir));
        let judge = ears
            .as_mut()
            .and_then(|e| e.as_mut())
            .map(|e| e as &mut dyn wilco_core::talk::Judge);
        let shared = app.state::<Shared>();
        let named = std::env::var("WILCO_MIC").ok();
        // the person can cut in over the answer once the models hear speech and the
        // microphone cannot hear the voice: echo cancelled, or on headphones
        let cancelled = judge
            .is_some()
            .then(|| cancel_echo(&shared, named.as_deref()))
            .flatten();
        let cut_in = cancelled.is_some() || (judge.is_some() && wilco_core::echo::headphones());
        let target = cancelled.or(named);
        let voice_on = || shared.speaking.lock().unwrap().is_some();
        // ended by finish_record (a closed channel is a cancel)
        let tick = std::time::Duration::from_millis(30);
        let mut ended = || match keep_rx.recv_timeout(tick) {
            Ok(k) => Some(k),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            Err(_) => Some(false),
        };
        // a turn that cannot be cut in opens the microphone once the voice is done
        let mut gave_up = None;
        while talk && !cut_in && voice_on() && gave_up.is_none() {
            gave_up = ended();
        }
        let mut sure = 1.0;
        let words = match gave_up {
            Some(_) => Err("Cancelled. The recording was thrown away.".to_string()),
            None => listen::Mic::start(&listen::recorder(), target.as_deref()),
        }
        .and_then(|mic| {
            let _ = on.send(Heard::Recording);
            // also ended by itself: after LONGEST, or in talk when you have finished
            let start = if talk {
                wilco_core::talk::wait_turn(
                    &mic,
                    &mut ended,
                    &mut |level| {
                        let _ = on.send(Heard::Level { level });
                    },
                    wilco_core::talk::TURN_LONGEST,
                    judge,
                    &mut |cut| {
                        if !cut {
                            return voice_on();
                        }
                        let _ = on.send(Heard::CutIn);
                        crate::app::stop_answer(&shared);
                        false
                    },
                )?
            } else {
                keep_rx
                    .recv_timeout(LONGEST)
                    .unwrap_or_else(|e| matches!(e, std::sync::mpsc::RecvTimeoutError::Timeout))
                    .then_some((0, 1.0))
            };
            // decided: a Cancel from now on stops the writing down instead (finish_record)
            app.state::<Shared>().recorder.lock().unwrap().take();
            let Some((start, how_sure)) = start else {
                return Err("Cancelled. The recording was thrown away.".to_string());
            };
            sure = how_sure;
            let (_scratch, file) = mic.finish()?;
            // what was heard while the voice played is not part of the question
            let file = match start {
                0 => file,
                _ => wilco_core::talk::trim(&file, start)?,
            };
            // the question as sound too, for a model that hears and answers aloud
            if talk && crate::app::voice_to_voice(&shared.shelf.routes().read().unwrap()).is_some()
            {
                *shared.heard.lock().unwrap() = Some(wilco_core::talk::Tail::default().read(&file));
            }
            listen::listen(
                &file,
                port,
                &key,
                "listen",
                &mut |done, total| {
                    let _ = on.send(Heard::Piece { done, total });
                },
                &stop,
            )
            // what a speech model makes up from noise is never a question
            .and_then(|w| match talk && wilco_core::talk::misheard(&w, sure) {
                true => Err(wilco_core::talk::MISHEARD.to_string()),
                false => Ok(w),
            })
        });
        if !talk {
            keep_words(&app, "From the microphone", &words, None, started);
        }
        let s = app.state::<Shared>();
        // no question: the echo cancelling ends once the answer being said (if one is)
        // is done, and so does the spoken conversation, unless the turn was only not
        // caught: then it listens again, the conversation kept
        if !words.as_ref().is_ok_and(|w| !w.trim().is_empty()) {
            let said = s.speaking.lock().unwrap().is_some();
            s.echo.lock().unwrap().settle(false, said);
            drop(s.heard.lock().unwrap().take());
            if !words
                .as_ref()
                .is_err_and(|e| e == wilco_core::talk::MISHEARD)
            {
                drop(s.realtime.lock().unwrap().take());
            }
        }
        *s.recorder.lock().unwrap() = None;
        *s.listening.lock().unwrap() = None;
        s.busy.fetch_sub(1, Ordering::SeqCst);
        let _ = on.send(match words {
            Ok(text) => Heard::Done { text, sure },
            Err(text) => Heard::Failed { text },
        });
    });
    Ok(())
}

/// No echo canceller here yet: cutting in needs headphones.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn cancel_echo(_: &Shared, _: Option<&str>) -> Option<String> {
    None
}

/// The microphone with the app's voice taken out, the canceller loaded the first
/// time a spoken conversation needs it; None where PipeWire cannot cancel echo.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn cancel_echo(s: &Shared, mic: Option<&str>) -> Option<String> {
    let speaker = std::env::var("WILCO_SPEAKER").ok();
    let source = wilco_core::echo::devices(mic, speaker.as_deref()).and_then(|(m, sp)| {
        s.echo
            .lock()
            .unwrap()
            .on(&m, &sp, || wilco_core::echo::Echo::load(&m, &sp))
            .map(|e| e.source.clone())
    });
    source
        .map_err(|e| eprintln!("No echo cancelling, so no cutting in unless on headphones: {e}"))
        .ok()
}

/// The models that hear when a turn is over, fetched the first time Talk needs
/// them (11 MB), with the progress in plain words. Tried once a run: offline,
/// turns end by their quiet instead.
fn fetch_ears(dir: &std::path::Path, on: &tauri::ipc::Channel<Heard>) {
    static TRIED: AtomicBool = AtomicBool::new(false);
    if TRIED.swap(true, Ordering::SeqCst) {
        return;
    }
    let mut shown = u64::MAX;
    let fetched = wilco_core::ears::ensure(dir, &mut |done, total| {
        if done < total && done >> 20 != shown {
            shown = done >> 20;
            let _ = on.send(Heard::Waiting {
                text: format!(
                    "Getting ready to hear when you are done, {shown} of {} MB",
                    total >> 20
                ),
            });
        }
    });
    if let Err(e) = fetched {
        eprintln!("The models that hear the end of a turn could not be fetched: {e}");
    }
}

/// Ends the recording: `keep` writes it down, otherwise it is thrown away.
#[tauri::command]
pub fn finish_record(keep: bool, app: tauri::AppHandle) {
    use tauri::Manager;
    let shared = app.state::<Shared>();
    let recorder = shared.recorder.lock().unwrap().take();
    match recorder {
        Some(tx) => {
            let _ = tx.send(keep);
        }
        // the recording already ended by itself: a Cancel stops its writing down
        None if !keep => {
            if let Some(s) = shared.listening.lock().unwrap().as_ref() {
                s.store(true, Ordering::SeqCst);
            }
        }
        None => {}
    }
}

#[tauri::command]
pub fn stop_listen(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(s) = app.state::<Shared>().listening.lock().unwrap().as_ref() {
        s.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_read_the_way_people_paste_it() {
        let home = std::path::Path::new("/home/u");
        assert_eq!(resolve("/a/b.mp3", home), PathBuf::from("/a/b.mp3"));
        assert_eq!(
            resolve("  '/a/my talk.mp4' ", home),
            PathBuf::from("/a/my talk.mp4")
        );
        assert_eq!(resolve("\"/a/b.wav\"", home), PathBuf::from("/a/b.wav"));
        assert_eq!(
            resolve("~/Music/x.ogg", home),
            PathBuf::from("/home/u/Music/x.ogg")
        );
        assert_eq!(
            resolve("file:///a/my%20talk.mp4", home),
            PathBuf::from("/a/my talk.mp4")
        );
        assert_eq!(
            resolve("file:///a/caf%C3%A9.mp3", home),
            PathBuf::from("/a/café.mp3")
        );
    }
}
