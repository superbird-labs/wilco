//! Speak in the panel: an answer read aloud, or an answer to a spoken
//! question said out loud while it is written.
use crate::app::Shared;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use wilco_core::{config, engines, machine, speak, talk, voices};

/// What the page hears about the words being said.
#[derive(Serialize, Clone)]
#[serde(tag = "kind")]
pub enum Said {
    Waiting {
        text: String,
    },
    /// The voice is ready; its sound starts with the first Level. `own`: the model says its own
    /// words (it answers aloud by itself), so no Sentence comes: what it writes is what it says.
    Speaking {
        own: bool,
    },
    /// How loud the voice playing is right now, 0 to 1.
    Level {
        level: f32,
    },
    /// A sentence of a spoken answer, as it will be said (its marks left out), given to the
    /// voice; the page shows these and counts their words.
    Sentence {
        text: String,
    },
    /// How many words of the sentences given have been said so far, never fewer than before:
    /// each sentence's words spread over its sound. A word is what has a letter or a digit in it.
    Spoken {
        words: usize,
    },
    Done,
    Failed {
        text: String,
    },
}

/// Says `text` out loud, stopping anything still being said. An `answer` is read without its
/// formatting marks, and is already a sheet, so it makes no Speak sheet.
#[tauri::command]
pub fn say(
    text: String,
    answer: Option<bool>,
    on: tauri::ipc::Channel<Said>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    let answer = answer == Some(true);
    let pieces = to_say(&text, answer);
    say_with(pieces, None, on, app, (!answer).then_some(text))
}

/// A short sample of a voice and speaker, through the speakers: only ever when
/// the person presses Hear it.
#[tauri::command]
pub fn hear_voice(
    id: String,
    speaker: Option<String>,
    on: tauri::ipc::Channel<Said>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    let cfg = config::load_or_create()?;
    let voice = voices::chosen(&cfg.models_dir, &id, speaker.as_deref())
        .ok_or_else(|| format!("There is no voice called \"{id}\" here."))?;
    let sample = speak::sentences("Hello. This is how I sound when I answer you.");
    say_with(sample, Some(voice), on, app, None)
}

/// Says `pieces` with `with` (the chosen voice when none), keeping `kept` as a Speak sheet.
fn say_with(
    pieces: Vec<String>,
    with: Option<speak::Voice>,
    on: tauri::ipc::Channel<Said>,
    app: tauri::AppHandle,
    kept: Option<String>,
) -> Result<(), String> {
    use tauri::Manager;
    let stop = Arc::new(AtomicBool::new(false));
    // the newest wins: whatever is still being said stops, as with a spoken answer
    if let Some(old) = app
        .state::<Shared>()
        .speaking
        .lock()
        .unwrap()
        .replace(stop.clone())
    {
        old.store(true, Ordering::SeqCst);
    }
    let (tx, rx) = mpsc::channel();
    for piece in pieces {
        let _ = tx.send(piece);
    }
    drop(tx);
    voice(app, on, stop, rx, with, kept, false);
    Ok(())
}

fn to_say(text: &str, answer: bool) -> Vec<String> {
    if !answer {
        return speak::sentences(text);
    }
    let mut spoken = talk::Spoken::default();
    let mut pieces = spoken.push(text);
    pieces.extend(spoken.finish());
    pieces
}

/// An answer said out loud while it is written: whole sentences go to the
/// voice as soon as they are complete.
pub struct Speaker {
    spoken: talk::Spoken,
    tx: Option<mpsc::Sender<String>>,
}

impl Speaker {
    /// Starts the voice; anything still being said stops first (the newest answer wins).
    pub fn start(app: tauri::AppHandle, on: tauri::ipc::Channel<Said>) -> Speaker {
        use tauri::Manager;
        let stop = Arc::new(AtomicBool::new(false));
        if let Some(old) = app
            .state::<Shared>()
            .speaking
            .lock()
            .unwrap()
            .replace(stop.clone())
        {
            old.store(true, Ordering::SeqCst);
        }
        let (tx, rx) = mpsc::channel();
        voice(app, on, stop, rx, None, None, true);
        Speaker {
            spoken: talk::Spoken::default(),
            tx: Some(tx),
        }
    }

    pub fn words(&mut self, words: &str) {
        let pieces = self.spoken.push(words);
        self.send(pieces);
    }

    /// The answer is over: the rest is said, then the voice ends.
    pub fn end(&mut self) {
        let pieces = self.spoken.finish();
        self.send(pieces);
        self.tx = None;
    }

    fn send(&self, pieces: Vec<String>) {
        if let Some(tx) = &self.tx {
            for p in pieces {
                let _ = tx.send(p);
            }
        }
    }
}

/// Says the sentences from `pieces` on a thread of its own, with the chosen voice
/// unless `with` names one; `kept` makes a Speak sheet when all was said. Only
/// the `answer` of a spoken conversation goes through its echo canceller.
fn voice(
    app: tauri::AppHandle,
    on: tauri::ipc::Channel<Said>,
    stop: Arc<AtomicBool>,
    pieces: mpsc::Receiver<String>,
    with: Option<speak::Voice>,
    kept: Option<String>,
    answer: bool,
) {
    use tauri::Manager;
    app.state::<Shared>().busy.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let said = (|| {
            let cfg = config::load_or_create()?;
            let mut shown = u64::MAX;
            let mut fetching: Option<wilco_core::status::Downloading> = None;
            let mut progress = |done: u64, total: u64| {
                fetching
                    .get_or_insert_with(|| {
                        wilco_core::status::Downloading::start(
                            "voice",
                            "Getting the voice ready",
                            None,
                        )
                    })
                    .progress(done, total);
                if done >= total {
                    fetching = None;
                }
                if done >> 20 != shown {
                    shown = done >> 20;
                    let _ = on.send(Said::Waiting {
                        text: format!("Getting the voice ready, {shown} of {} MB", total >> 20),
                    });
                }
            };
            let server = engines::ensure_llama(&machine::detect(), &mut progress)?;
            let voice = match with {
                Some(v) => v,
                None => voices::to_use(
                    &cfg.models_dir,
                    cfg.voice.as_deref(),
                    cfg.speaker.as_deref(),
                    &mut progress,
                )?,
            };
            // the voice kept running; llama-tts makes each sentence if it cannot start
            let resident = voices::resident(&server, &voice).ok();
            let _ = on.send(Said::Speaking { own: false });
            let tts = server.with_file_name(wilco_core::engines::bin("llama-tts"));
            let at = resident.as_ref().map(|r| (r.port, r.key.clone()));
            // a spoken answer's sentences and their words, in the order they are said, for
            // where the voice is (a reading or a sample tells nothing of it)
            let counts = Arc::new(std::sync::Mutex::new(Vec::new()));
            let (given, (fwd, rx), page) = (counts.clone(), mpsc::channel(), on.clone());
            std::thread::spawn(move || {
                for p in pieces {
                    given.lock().unwrap().push(words(&p));
                    if answer {
                        let _ = page.send(Said::Sentence { text: p.clone() });
                    }
                    if fwd.send(p).is_err() {
                        break;
                    }
                }
            });
            let mut told = 0;
            // through the echo canceller while a spoken conversation lasts, so a cut-in is the person's
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let target: Option<String> = None;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let target = answer
                .then(|| {
                    app.state::<Shared>()
                        .echo
                        .lock()
                        .unwrap()
                        .get()
                        .map(|e| e.sink.clone())
                })
                .flatten();
            speak::speak_from(
                &tts,
                &voice,
                at,
                rx,
                &speak::player(),
                target.as_deref(),
                &stop,
                &mut |p| {
                    let _ = on.send(Said::Level { level: p.level });
                    let w = spoken(&counts.lock().unwrap(), &p);
                    if answer && w > told {
                        told = w;
                        let _ = on.send(Said::Spoken { words: w });
                    }
                },
            )
        })();
        if let (Ok(()), Some(text)) = (&said, kept) {
            let sheet = crate::sheets::finished(wilco_core::sheets::Kind::Speak, &text, started);
            crate::sheets::keep(&sheet, &[]);
        }
        let s = app.state::<Shared>();
        voice_ended(&s, &stop);
        s.busy.fetch_sub(1, Ordering::SeqCst);
        let _ = on.send(match said {
            Ok(()) => Said::Done,
            Err(text) => Said::Failed { text },
        });
    });
}

/// A spoken question answered by the model that hears and answers aloud: its
/// words go to `piece` as they come, its sound to the speakers, with what the
/// voice does on `on`. Stopping it cancels the answer.
pub fn realtime(
    app: tauri::AppHandle,
    on: tauri::ipc::Channel<Said>,
    question: Vec<i16>,
    model: String,
    mut piece: impl FnMut(wilco_core::ask::Piece) + Send + 'static,
) -> wilco_core::ask::Asking {
    use tauri::Manager;
    use wilco_core::ask::Piece;
    use wilco_core::realtime::{Realtime, Said as Part};
    let stop = Arc::new(AtomicBool::new(false));
    if let Some(old) = app
        .state::<Shared>()
        .speaking
        .lock()
        .unwrap()
        .replace(stop.clone())
    {
        old.store(true, Ordering::SeqCst);
    }
    app.state::<Shared>().busy.fetch_add(1, Ordering::SeqCst);
    let (sounds, sounds_rx) = mpsc::sync_channel::<speak::Sound>(1);
    let (a2, flag) = (app.clone(), stop.clone());
    std::thread::spawn(move || {
        let s = a2.state::<Shared>();
        let kept = s.realtime.lock().unwrap().take();
        let answered = kept
            .map_or_else(
                || {
                    let (port, key) = s.shelf.engine();
                    Realtime::open(port, &key, &model, &flag)
                },
                Ok,
            )
            .and_then(|mut rt| {
                let rate = rt.rate;
                let mut sound: Option<mpsc::Sender<Result<Vec<u8>, String>>> = None;
                rt.answer(
                    &question,
                    &mut |part| match part {
                        Part::Words(w) => piece(Piece::Words(w)),
                        Part::Sound(b) => {
                            // one sound for the whole answer, played as it comes
                            let tx = sound.get_or_insert_with(|| {
                                let (tx, rx) = mpsc::channel();
                                let _ = tx.send(Ok(speak::wav_head(rate, u32::MAX)));
                                let _ = sounds.send(rx);
                                tx
                            });
                            let _ = tx.send(Ok(b));
                        }
                    },
                    &flag,
                )?;
                Ok(rt)
            });
        drop(sounds);
        match answered {
            Ok(rt) => {
                // the conversation goes on in the model's own context
                *s.realtime.lock().unwrap() = Some(rt);
                piece(Piece::done())
            }
            Err(e) => piece(Piece::Failed(e)),
        }
    });
    let playing = stop.clone();
    std::thread::spawn(move || {
        let stop = playing;
        let _ = on.send(Said::Speaking { own: true });
        let s = app.state::<Shared>();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let target = s.echo.lock().unwrap().get().map(|e| e.sink.clone());
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let target: Option<String> = None;
        let said = speak::play(
            sounds_rx,
            &speak::player(),
            target.as_deref(),
            &stop,
            &mut |p| {
                let _ = on.send(Said::Level { level: p.level });
            },
        );
        voice_ended(&s, &stop);
        s.busy.fetch_sub(1, Ordering::SeqCst);
        let _ = on.send(match said {
            Ok(()) => Said::Done,
            Err(text) => Said::Failed { text },
        });
    });
    wilco_core::ask::Asking::new(stop)
}

/// The words in `piece`, counted as the page counts them.
fn words(piece: &str) -> usize {
    piece
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .count()
}

/// A steady speaking pace, for a sentence whose sound is still coming.
const MS_PER_WORD: u64 = 330;

/// How many words have been said, with `counts` the words of each sentence given: those of
/// the sentences before, and the one playing's spread over its sound (the word in the air
/// counts). While its sound is still coming its length is not known yet: a steady pace,
/// never ahead of the sound so far.
fn spoken(counts: &[usize], p: &speak::Playing) -> usize {
    let before: usize = counts.iter().take(p.sentence).sum();
    match counts.get(p.sentence) {
        Some(&n) if p.of_ms > 0 => {
            let spread = ((n as u64 * p.at_ms).div_ceil(p.of_ms) as usize).min(n);
            let paced = p.at_ms.div_ceil(MS_PER_WORD) as usize;
            before + if p.whole { spread } else { spread.min(paced) }
        }
        _ => before,
    }
}

/// A voice ended. A newer one may have taken its place already; it keeps it. With
/// no talk turn listening and no answer being said, the spoken conversation is over.
fn voice_ended(s: &Shared, stop: &Arc<AtomicBool>) {
    let said = {
        let mut slot = s.speaking.lock().unwrap();
        if slot.as_ref().is_some_and(|f| Arc::ptr_eq(f, stop)) {
            *slot = None;
        }
        slot.is_some()
    };
    let listening = s.listening.lock().unwrap().is_some();
    s.echo.lock().unwrap().settle(listening, said);
}

#[tauri::command]
pub fn stop_speaking(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(s) = app.state::<Shared>().speaking.lock().unwrap().as_ref() {
        s.store(true, Ordering::SeqCst);
    }
}

/// Stops Wilco's voice server (the picker's Unload on "The voice").
#[tauri::command]
pub fn stop_voice() {
    wilco_core::voices::stop();
}

#[cfg(test)]
mod tests {
    use wilco_core::speak::Playing;

    #[test]
    fn the_words_said_are_spread_over_each_sentence_sound() {
        let at = |sentence, at_ms| Playing {
            level: 0.5,
            sentence,
            at_ms,
            of_ms: 1000,
            whole: true,
        };
        let counts = [4, 2];
        // nothing yet; the first word is in the air as soon as the sound starts
        assert_eq!(super::spoken(&counts, &at(0, 0)), 0);
        assert_eq!(super::spoken(&counts, &at(0, 1)), 1);
        assert_eq!(super::spoken(&counts, &at(0, 500)), 2);
        // the first sentence whole, then into the second
        assert_eq!(super::spoken(&counts, &at(0, 1400)), 4);
        assert_eq!(super::spoken(&counts, &at(1, 600)), 6);
        // a sound not known yet, or a sentence not in the list, says no more than is known
        let unknown = Playing {
            of_ms: 0,
            ..at(1, 10)
        };
        assert_eq!(super::spoken(&counts, &unknown), 4);
        assert_eq!(super::spoken(&counts, &at(5, 10)), 6);
    }

    #[test]
    fn the_page_is_told_whether_the_voice_says_its_own_words() {
        let own = serde_json::to_value(super::Said::Speaking { own: true }).unwrap();
        assert_eq!(own, serde_json::json!({"kind": "Speaking", "own": true}));
    }

    #[test]
    fn a_sound_still_coming_is_said_at_a_speaking_pace_never_ahead_of_it() {
        // 400 ms in, 450 ms of sound so far: by the ratio 8 of 9 words, at a speaking pace 2
        let coming = Playing {
            level: 0.5,
            sentence: 0,
            at_ms: 400,
            of_ms: 450,
            whole: false,
        };
        assert_eq!(super::spoken(&[9], &coming), 2);
        // nor ahead of the ratio when the sound so far is long
        let long = Playing {
            of_ms: 40_000,
            ..coming
        };
        assert_eq!(super::spoken(&[9], &long), 1);
        // once it is whole, the words spread over it
        let whole = Playing {
            whole: true,
            ..coming
        };
        assert_eq!(super::spoken(&[9], &whole), 8);
    }

    #[test]
    fn the_words_counted_are_those_said_not_those_written() {
        let pieces = super::to_say(
            "1. Paris is big.\n2. See https://x.org now.\n\n| a | b |\n|---|---|\n```\nlet x = 1;\n```",
            true,
        );
        let n: usize = pieces.iter().map(|p| super::words(p)).sum();
        let said = pieces.join(" ");
        assert!(!said.contains("1.") && !said.contains("let x"), "{said}");
        assert_eq!(
            n,
            said.split_whitespace()
                .filter(|w| w.chars().any(char::is_alphanumeric))
                .count(),
            "{said}"
        );
    }

    #[test]
    fn an_answer_is_read_without_its_marks() {
        let said = super::to_say(
            "**Paris** is the capital of `France`, by far.\n\n- It is big.",
            true,
        )
        .join(" ");
        assert!(!said.contains('*') && !said.contains('`'), "{said}");
        assert!(said.contains("Paris is the capital of France"), "{said}");
        // typed words are said as they are
        assert_eq!(
            super::to_say("Good morning, the kettle is on.", false),
            ["Good morning, the kettle is on."]
        );
    }
}
