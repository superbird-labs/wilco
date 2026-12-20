//! Speak: words to sound on the processor, with llama.cpp's own `llama-tts`
//! and the Kokoro voice (Apache-2.0).
use crate::hub::{self, Fit, HubFile, Pick};
use crate::platform::process::HeldStart;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const VOICE_REPO: &str = "ggml-org/Kokoro-82M-GGUF";
/// The voice's two files: name, size and sha256, as Hugging Face publishes them.
pub(crate) const VOICE_FILES: [(&str, u64, &str); 2] = [
    (
        "Kokoro-82M-F32.gguf",
        61_774_240,
        "be19298184f1a2577eb20e4689f1e2b315cbf474c39e113f192991fef3c85c6e",
    ),
    (
        "mmproj-Kokoro-82M-F16.gguf",
        208_456_512,
        "071d20f53b7c5d64b08a24bff5dfb77c2ea0df843a7c6c2356998a735ec6929d",
    ),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub model: PathBuf,
    pub mmproj: PathBuf,
    /// One of the voice's speakers; its own default when none.
    pub speaker: Option<String>,
}

pub fn ensure_voice(models_dir: &Path, on: &mut dyn FnMut(u64, u64)) -> Result<Voice, String> {
    // the panel and the gateway may both ask at the first use; one download, the other waits
    static FETCHING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
    ensure_voice_from(hub::HUB, models_dir, on)
}

/// The voice in `<models>/voices/Kokoro-82M-GGUF/`, downloaded and checked first when missing.
pub fn ensure_voice_from(
    base: &str,
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
) -> Result<Voice, String> {
    let dir = models_dir
        .join("voices")
        .join(VOICE_REPO.rsplit('/').next().unwrap_or(""));
    let voice = Voice {
        model: dir.join(VOICE_FILES[0].0),
        mmproj: dir.join(VOICE_FILES[1].0),
        speaker: None,
    };
    let here = |p: &Path, size| std::fs::metadata(p).is_ok_and(|m| m.len() == size);
    if here(&voice.model, VOICE_FILES[0].1) && here(&voice.mmproj, VOICE_FILES[1].1) {
        return Ok(voice);
    }
    let files: Vec<HubFile> = VOICE_FILES
        .iter()
        .map(|(path, size, sha256)| HubFile {
            path: path.to_string(),
            size: *size,
            sha256: sha256.to_string(),
        })
        .collect();
    let pick = Pick {
        repo: VOICE_REPO.into(),
        quant: "F32".into(),
        size: files.iter().map(|f| f.size).sum(),
        files,
        fit: Fit::Slower,
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    hub::download_from(base, &pick, &models_dir.join("voices"), on, &stop)?;
    Ok(voice)
}

/// The text in pieces that end a sentence, each long enough to be worth a run
/// of the engine (so "Dr. Smith" stays together).
pub fn sentences(text: &str) -> Vec<String> {
    cut(text, true).0
}

/// The whole sentences in `text`, and how many bytes of it they took. While
/// more text may come (`done` false) a mark at the very end is not yet an end:
/// it may be the "1." of "1.5", and the rest waits.
pub(crate) fn cut(text: &str, done: bool) -> (Vec<String>, usize) {
    let mut out = vec![];
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = i + c.len_utf8();
        let ends = matches!(c, '.' | '!' | '?' | '…')
            && match chars.peek() {
                Some((_, n)) => n.is_whitespace(),
                None => done,
            };
        if ends && text[start..end].trim().chars().count() >= 30 {
            out.push(text[start..end].trim().to_string());
            start = end;
        }
    }
    if done {
        if !text[start..].trim().is_empty() {
            out.push(text[start..].trim().to_string());
        }
        start = text.len();
    }
    (out, start)
}

/// Writes `text` spoken into the WAV file `out`, which must not exist yet.
pub fn synthesize(tts: &Path, voice: &Voice, text: &str, out: &Path) -> Result<(), String> {
    synthesize_until(tts, voice, text, out, &AtomicBool::new(false))
}

/// `synthesize`, ended at once (and its half-made file removed) when `stop` is set.
pub fn synthesize_until(
    tts: &Path,
    voice: &Voice,
    text: &str,
    out: &Path,
    stop: &AtomicBool,
) -> Result<(), String> {
    if out.exists() {
        return Err(format!(
            "{} is already there. Nothing was changed.",
            out.display()
        ));
    }
    let mut ran = crate::platform::process::command(tts)
        .arg("-m")
        .arg(&voice.model)
        .arg("-mm")
        .arg(&voice.mmproj)
        .args(["-p", text, "-o"])
        .arg(out)
        .args(["--device", "none", "-ngl", "0"])
        .args(voice.speaker.iter().flat_map(|v| ["--tts-voice", v]))
        // the graphics card is for talk and pictures; also keeps CUDA from taking room on it
        .env("CUDA_VISIBLE_DEVICES", "")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn_held()
        .map_err(|e| format!("Could not start the voice engine: {e}"))?;
    // read what it says as it goes, so a talkative engine never blocks on a full pipe
    let mut err = ran.stderr.take().expect("piped");
    let said = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut err, &mut s);
        s
    });
    let status = loop {
        if let Some(st) = ran.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if stop.load(Ordering::SeqCst) {
            let _ = ran.kill();
            let _ = ran.wait();
            let _ = std::fs::remove_file(out);
            return Err("Stopped.".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    };
    if status.success() && out.is_file() {
        return Ok(());
    }
    let _ = std::fs::remove_file(out);
    let log = said.join().unwrap_or_default();
    let said = log
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    Err(format!(
        "Could not make the speech. The engine said: {}",
        said.trim()
    ))
}

/// The program that plays the sound: pw-play, or the stand-in a check names in
/// WILCO_PLAYER so that nothing is ever played in the room.
pub fn player() -> PathBuf {
    player_from(std::env::var_os("WILCO_PLAYER"))
}

fn player_from(set: Option<std::ffi::OsString>) -> PathBuf {
    // Wilco's own `wilco play` where there is no PipeWire
    let here = if cfg!(target_os = "linux") {
        PathBuf::from("pw-play")
    } else {
        crate::platform::helper_exe().unwrap_or_else(|| PathBuf::from("wilco"))
    };
    set.map_or(here, PathBuf::from)
}

/// Says `text` through `player` (pw-play), making the next sentence while one plays;
/// `stop` cuts the sentence playing off and says no more. `server` is a resident
/// voice (port, key); llama-tts makes the sentences when there is none or it fails.
pub fn speak(
    tts: &Path,
    voice: &Voice,
    server: Option<(u16, String)>,
    text: &str,
    player: &Path,
    stop: &AtomicBool,
) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    for piece in sentences(text) {
        let _ = tx.send(piece);
    }
    drop(tx);
    speak_from(tts, voice, server, rx, player, None, stop, &mut |_| {})
}

/// The words spoken by a resident voice server, as a WAV that streams while it is
/// made (`stream` set) or arrives whole.
pub fn from_server(
    port: u16,
    key: &str,
    speaker: Option<&str>,
    text: &str,
    stream: bool,
) -> Result<ureq::Response, String> {
    let mut body = serde_json::json!({ "input": text, "response_format": "wav" });
    if stream {
        body["stream_format"] = "audio".into();
    }
    if let Some(s) = speaker {
        body["voice"] = s.into();
    }
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(2))
        // a stalled voice must not hold Stop; a busy one still sends within this
        .timeout_read(QUIET)
        .build()
        .post(&format!("http://127.0.0.1:{port}/v1/audio/speech"))
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(body)
        .map_err(|e| format!("The voice did not answer: {e}"))
}

/// The longest a voice server may go without sending sound.
const QUIET: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// A sentence's sound as it comes: pieces of a WAV, an error before any, then the end.
pub type Sound = std::sync::mpsc::Receiver<Result<Vec<u8>, String>>;

/// Where the voice is, every 50 ms, in step with the player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playing {
    /// How loud the sound playing is, 0 to 1.
    pub level: f32,
    /// Which sentence is playing, counted from 0 in the order they were given.
    pub sentence: usize,
    /// How far into that sentence's sound, and how long it is so far (it may still be coming).
    pub at_ms: u64,
    pub of_ms: u64,
    /// The sentence's whole sound has come: `of_ms` is its length, no longer growing.
    pub whole: bool,
}

/// `speak`, for sentences that may still be coming (an answer being written):
/// it ends when the sender is gone and everything sent was said. `level` hears
/// where the voice is and how loud, every 50 ms, in step with the player; `target`
/// names the speakers to play into, the default ones when None.
#[allow(clippy::too_many_arguments)]
pub fn speak_from(
    tts: &Path,
    voice: &Voice,
    server: Option<(u16, String)>,
    pieces: std::sync::mpsc::Receiver<String>,
    player: &Path,
    target: Option<&str>,
    stop: &AtomicBool,
    level: &mut dyn FnMut(Playing),
) -> Result<(), String> {
    let scratch = crate::listen::Scratch::new()?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Sound>(1);
    let scratch = &scratch;
    std::thread::scope(|s| {
        // the maker owns the sender, so the player's loop ends when the maker does
        s.spawn(move || {
            let mut server = server;
            for i in 0.. {
                let piece = loop {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    match pieces.recv_timeout(std::time::Duration::from_millis(50)) {
                        Ok(p) => break p,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                };
                let (out, sound) = std::sync::mpsc::channel();
                if tx.send(sound).is_err() {
                    return; // the player stopped
                }
                // the whole sentence is fetched now, while the one before it plays
                let streamed = server.as_ref().map(|(port, key)| {
                    from_server(*port, key, voice.speaker.as_deref(), &piece, true).and_then(|r| {
                        match r.status() {
                            200 => Ok(r.into_reader()),
                            n => Err(format!("The voice said {n}.")),
                        }
                    })
                });
                if let Some(Ok(mut r)) = streamed {
                    let mut buf = vec![0u8; 16 << 10];
                    let mut sent = false;
                    let whole = loop {
                        match std::io::Read::read(&mut r, &mut buf) {
                            Ok(0) => break sent,
                            Ok(n) => {
                                if stop.load(Ordering::SeqCst)
                                    || out.send(Ok(buf[..n].to_vec())).is_err()
                                {
                                    return;
                                }
                                sent = true;
                            }
                            Err(_) => break false,
                        }
                    };
                    if whole {
                        continue;
                    }
                    server = None;
                    if sent {
                        continue; // part of it was said; llama-tts says the next ones
                    }
                }
                server = None; // it failed once: llama-tts says the rest
                let wav = scratch.path().join(format!("{i}.wav"));
                let made = synthesize_until(tts, voice, &piece, &wav, stop)
                    .and_then(|_| std::fs::read(&wav).map_err(|e| e.to_string()));
                let _ = std::fs::remove_file(&wav);
                let failed = made.is_err();
                let _ = out.send(made);
                if failed {
                    return; // there is nothing more to say
                }
            }
        });
        play(rx, player, target, stop, level)
    })
}

/// Plays each sound from `rx` in turn as its pieces come, each through its own
/// run of `player` into `target`; `stop` cuts the sound playing off. `level`
/// hears where the voice is and how loud, every 50 ms, in step with the player.
pub fn play(
    rx: std::sync::mpsc::Receiver<Sound>,
    player: &Path,
    target: Option<&str>,
    stop: &AtomicBool,
    level: &mut dyn FnMut(Playing),
) -> Result<(), String> {
    std::thread::scope(|s| {
        // owned here, so returning early closes it and a maker waiting to send gives up
        let rx = rx;
        let stopped = || Err("Stopped.".to_string());
        for sentence in 0.. {
            let sound = match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(m) => m,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !stop.load(Ordering::SeqCst) => {
                    continue
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return stopped(),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };
            // the player starts with the first piece of sound, not the whole sentence
            let first = loop {
                if stop.load(Ordering::SeqCst) {
                    return stopped();
                }
                match sound.recv_timeout(std::time::Duration::from_millis(30)) {
                    Ok(made) => break Some(made?),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
                }
            };
            let Some(first) = first else { continue };
            let mut shown = None;
            let mut playing = crate::sound::self_command(player, "play")
                .args(target.iter().flat_map(|t| ["--target", t]))
                .arg("-")
                .stdin(std::process::Stdio::piped())
                .spawn_held()
                .map_err(|e| format!("Could not play the sound: {e}"))?;
            // timed from when the player runs: starting one can take a while on a busy Mac
            let began = std::time::Instant::now();
            let mut input = playing.stdin.take().expect("piped");
            // the sound given to the player so far, for its loudness
            let given = Arc::new(Mutex::new(first.clone()));
            let giving = given.clone();
            let whole = Arc::new(AtomicBool::new(false));
            let came = whole.clone();
            s.spawn(move || {
                use std::io::Write;
                if input.write_all(&first).is_err() {
                    return;
                }
                loop {
                    match sound.recv_timeout(std::time::Duration::from_millis(30)) {
                        Ok(Ok(b)) if input.write_all(&b).is_ok() => {
                            giving.lock().unwrap().extend_from_slice(&b)
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                            if !stop.load(Ordering::SeqCst) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            return came.store(true, Ordering::SeqCst); // all of it came
                        }
                        _ => return, // the end of the sentence closes the player's input
                    }
                }
            });
            let played = loop {
                if let Some(s) = playing.try_wait().map_err(|e| e.to_string())? {
                    break s;
                }
                if stop.load(Ordering::SeqCst) {
                    let _ = playing.kill();
                    let _ = playing.wait();
                    return stopped();
                }
                // shortcut: timed from the start of the player, not its real clock; close
                // enough for a line on the page, ask the player for its position if it drifts
                let at = (began.elapsed().as_millis() / LEVEL_MS) as usize;
                if shown != Some(at) {
                    let l = levels(&given.lock().unwrap());
                    let loud = loudest_since(&l, shown, at);
                    shown = Some(at);
                    level(Playing {
                        level: loud,
                        sentence,
                        at_ms: began.elapsed().as_millis() as u64,
                        of_ms: l.len() as u64 * LEVEL_MS as u64,
                        whole: whole.load(Ordering::SeqCst),
                    });
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            };
            if stop.load(Ordering::SeqCst) {
                return stopped(); // Ctrl-C reaches the player too
            }
            if !played.success() {
                return Err("Could not play the sound.".to_string());
            }
        }
        // the maker also ends early when stopped, before anything was said
        if stop.load(Ordering::SeqCst) {
            return stopped();
        }
        Ok(())
    })
}

const LEVEL_MS: u128 = 50;

/// The head of a mono 16-bit WAV of `len` bytes of sound; u32::MAX while it is still coming.
pub fn wav_head(rate: u32, len: u32) -> Vec<u8> {
    let mut w = b"RIFF".to_vec();
    w.extend_from_slice(&len.saturating_add(36).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&[1, 0, 1, 0]);
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&[2, 0, 16, 0]);
    w.extend_from_slice(b"data");
    w.extend_from_slice(&len.to_le_bytes());
    w
}

/// The loudest of `l` after slot `shown` up to slot `at`: a level shown late (a slow clock, a
/// player slow to start) still shows what it skipped.
fn loudest_since(l: &[f32], shown: Option<usize>, at: usize) -> f32 {
    let from = shown.map_or(0, |s| s + 1);
    l.iter()
        .take(at + 1)
        .skip(from)
        .fold(0.0, |a: f32, &b| a.max(b))
}

/// How loud each 50 ms of a 16-bit WAV is, 0 to 1, on the microphone's scale;
/// empty for anything else.
fn levels(b: &[u8]) -> Vec<f32> {
    let (mut rate, mut channels, mut bits, mut pos) = (0usize, 1usize, 0u16, 12usize);
    while pos + 8 <= b.len() {
        let size = u32::from_le_bytes(b[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = pos + 8;
        if &b[pos..pos + 4] == b"fmt " && body + 16 <= b.len() {
            channels = u16::from_le_bytes([b[body + 2], b[body + 3]]).max(1) as usize;
            rate = u32::from_le_bytes(b[body + 4..body + 8].try_into().unwrap()) as usize;
            bits = u16::from_le_bytes([b[body + 14], b[body + 15]]);
        }
        if &b[pos..pos + 4] == b"data" {
            if bits != 16 || rate == 0 {
                return vec![];
            }
            // a data size left unknown (0 or too big) means the rest of the file
            let end = (body + size).min(b.len());
            let end = if size == 0 { b.len() } else { end };
            let window = rate * channels * LEVEL_MS as usize / 1000;
            let samples: Vec<f32> = b[body..end]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c) as f32 / 32768.0)
                .collect();
            return samples
                .chunks(window.max(1))
                .map(|w| {
                    let rms = (w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32).sqrt();
                    ((20.0 * rms.max(1e-6).log10() + 60.0) / 60.0).clamp(0.0, 1.0)
                })
                .collect();
        }
        pos = body + size + size % 2;
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 100 ms of quiet, then 100 ms of a loud tone, as a 16-bit WAV of `data_size`.
    fn quiet_then_loud(data_size: Option<u32>) -> Vec<u8> {
        let rate = 24000u32;
        let samples: Vec<i16> = (0..rate as usize / 5)
            .map(|i| {
                if i < rate as usize / 10 {
                    0
                } else {
                    ((i as f32 * 0.1).sin() * 16000.0) as i16
                }
            })
            .collect();
        let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&[1, 0, 1, 0]);
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 2).to_le_bytes());
        w.extend_from_slice(&[2, 0, 16, 0]);
        w.extend_from_slice(b"data");
        w.extend_from_slice(&data_size.unwrap_or(samples.len() as u32 * 2).to_le_bytes());
        w.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        w
    }

    #[test]
    fn a_wav_gives_its_loudness_every_50_ms() {
        let w = quiet_then_loud(None);
        let l = levels(&w);
        assert_eq!(l.len(), 4);
        assert!(l[0] < 0.05 && l[1] < 0.05, "{l:?}");
        assert!(l[2] > 0.8 && l[3] > 0.8, "{l:?}");
        assert!(levels(b"not a wav").is_empty());
    }

    #[cfg(unix)]
    fn fake(dir: &Path, name: &str, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    /// Writes the words it was given into the `-o` file, and its arguments into `args`.
    fn fake_tts(dir: &Path) -> PathBuf {
        let args = dir.join("args");
        fake(
            dir,
            "llama-tts",
            &format!(
                r#"printf '%s\n' "$@" > '{}'
while [ $# -gt 0 ]; do case "$1" in -p) t="$2"; shift;; -o) o="$2"; shift;; esac; shift; done
printf '%s|' "$t" > "$o""#,
                args.display()
            ),
        )
    }

    #[cfg(unix)]
    fn voice(d: &Path) -> Voice {
        Voice {
            model: d.join("k.gguf"),
            mmproj: d.join("mmproj-k.gguf"),
            speaker: None,
        }
    }

    #[cfg(unix)]
    /// A resident voice server: says each sentence as `RIFF<words>|`, in two pieces
    /// `gap` apart, and keeps what it was asked. `status` other than 200 refuses.
    fn fake_server(status: u16, gap: u64) -> (u16, Arc<Mutex<Vec<serde_json::Value>>>) {
        fake_server_saying(status, gap, |w| {
            vec![b"RIFF".to_vec(), format!("{w}|").into_bytes()]
        })
    }

    #[cfg(unix)]
    /// `fake_server`, sending what `parts` makes of the words, the last piece `gap` late.
    fn fake_server_saying(
        status: u16,
        gap: u64,
        parts: fn(&str) -> Vec<Vec<u8>>,
    ) -> (u16, Arc<Mutex<Vec<serde_json::Value>>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let got = Arc::new(Mutex::new(vec![]));
        let rec = got.clone();
        std::thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let mut body = String::new();
                std::io::Read::read_to_string(req.as_reader(), &mut body).unwrap();
                let mut v: serde_json::Value = serde_json::from_str(&body).unwrap();
                v["_path"] = req.url().into();
                v["_auth"] = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.to_string())
                    .into();
                let words = v["input"].as_str().unwrap_or("").to_string();
                rec.lock().unwrap().push(v);
                if status != 200 {
                    let _ = req
                        .respond(tiny_http::Response::from_string("no").with_status_code(status));
                    continue;
                }
                std::thread::spawn(move || {
                    struct Two(Vec<Vec<u8>>, u64);
                    impl std::io::Read for Two {
                        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                            if self.0.is_empty() {
                                return Ok(0);
                            }
                            if self.0.len() == 1 {
                                std::thread::sleep(std::time::Duration::from_millis(self.1));
                            }
                            let c = self.0.remove(0);
                            buf[..c.len()].copy_from_slice(&c);
                            Ok(c.len())
                        }
                    }
                    let body = Two(parts(&words), gap);
                    let _ = crate::gateway::stream_reply(req, 200, "audio/wav", body);
                });
            }
        });
        (port, got)
    }
    #[cfg(unix)]
    use std::sync::{Arc, Mutex};

    #[cfg(unix)]
    const THREE: &str =
        "The first sentence is right here. The second one comes after it. And a third.";

    #[cfg(unix)]
    #[test]
    fn a_resident_voice_says_each_sentence_streamed_into_the_player() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("heard");
        let player = fake(
            d.path(),
            "pw-play",
            &format!(
                "printf '%s ' \"$1\" >> '{0}.args'; cat \"$1\" >> '{0}'",
                log.display()
            ),
        );
        let (port, got) = fake_server(200, 0);
        let v = Voice {
            speaker: Some("alba".into()),
            ..voice(d.path())
        };
        speak(
            &fake_tts(d.path()),
            &v,
            Some((port, "voice-key".into())),
            THREE,
            &player,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "RIFFThe first sentence is right here.|RIFFThe second one comes after it.|RIFFAnd a third.|"
        );
        // the sound goes to the player as it comes, on its standard input
        assert_eq!(
            std::fs::read_to_string(format!("{}.args", log.display())).unwrap(),
            "- - - "
        );
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0]["_path"], "/v1/audio/speech");
        assert_eq!(got[0]["_auth"], "Bearer voice-key");
        assert_eq!(got[0]["voice"], "alba");
        assert_eq!(got[0]["stream_format"], "audio");
        assert!(!d.path().join("args").exists(), "llama-tts was never run");
    }

    #[cfg(unix)]
    #[test]
    fn the_first_sound_plays_before_the_sentence_is_finished() {
        let d = tempfile::tempdir().unwrap();
        let started = d.path().join("started");
        let player = fake(
            d.path(),
            "pw-play",
            &format!("touch '{}'; cat > /dev/null", started.display()),
        );
        let (port, _) = fake_server(200, 3000);
        let t = std::time::Instant::now();
        let (s2, stop) = (started.clone(), Arc::new(AtomicBool::new(false)));
        let stop2 = stop.clone();
        let tts = fake_tts(d.path());
        let v = voice(d.path());
        let h = std::thread::spawn(move || {
            speak(
                &tts,
                &v,
                Some((port, "k".into())),
                "Hello there, how are you?",
                &player,
                &stop2,
            )
        });
        while !s2.exists() && t.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            t.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            t.elapsed()
        );
        stop.store(true, Ordering::SeqCst);
        assert_eq!(h.join().unwrap(), Err("Stopped.".to_string()));
    }

    #[cfg(unix)]
    /// Says THREE through `port` into a player that keeps what it hears; gives up after 8 s.
    fn heard_from(port: u16) -> String {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("heard");
        let player = fake(
            d.path(),
            "pw-play",
            &format!("cat \"$1\" >> '{}'", log.display()),
        );
        let tts = fake_tts(d.path());
        let v = voice(d.path());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let said = speak(
                &tts,
                &v,
                Some((port, "k".into())),
                THREE,
                &player,
                &AtomicBool::new(false),
            );
            let _ = tx.send(said);
        });
        let said = rx
            .recv_timeout(std::time::Duration::from_secs(8))
            .expect("a stalled voice held the sentence");
        assert_eq!(said, Ok(()));
        std::fs::read_to_string(&log).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_resident_voice_gives_its_loudness_while_it_plays() {
        let d = tempfile::tempdir().unwrap();
        // a streamed WAV does not know its size: the server sends 0xFFFFFFFF
        let (port, _) = fake_server_saying(200, 0, |_| vec![quiet_then_loud(Some(u32::MAX))]);
        let args = d.path().join("args");
        let player = fake(
            d.path(),
            "pw-play",
            &format!(
                "echo \"$@\" > '{}'; cat > /dev/null; sleep 0.4",
                args.display()
            ),
        );
        let mut heard = vec![];
        speak_from(
            &fake_tts(d.path()),
            &voice(d.path()),
            Some((port, "k".into())),
            {
                let (tx, rx) = std::sync::mpsc::channel();
                tx.send("Hello there.".to_string()).unwrap();
                tx.send("Bye now.".to_string()).unwrap();
                rx
            },
            &player,
            Some("wilco_echo_1_speaker"),
            &AtomicBool::new(false),
            &mut |p| heard.push(p),
        )
        .unwrap();
        // where in which sentence the voice is, and how long that sentence's sound is (200 ms)
        assert!(heard.iter().all(|p| p.of_ms == 200), "{heard:?}");
        // the server sent each sentence's sound whole before the player was done with it
        assert!(heard.iter().any(|p| p.whole), "{heard:?}");
        let second = heard
            .iter()
            .position(|p| p.sentence == 1)
            .expect("the second sentence");
        assert!(heard[..second].iter().all(|p| p.sentence == 0), "{heard:?}");
        assert!(heard[second - 1].at_ms > heard[0].at_ms, "{heard:?}");
        assert!(heard[second].at_ms < heard[second - 1].at_ms, "{heard:?}");
        let heard: Vec<f32> = heard.iter().map(|p| p.level).collect();
        // through the echo canceller's speakers when one is named
        assert_eq!(
            std::fs::read_to_string(&args).unwrap(),
            "--target wilco_echo_1_speaker -\n"
        );
        assert!(heard.first().is_some_and(|l| *l < 0.05), "{heard:?}");
        assert!(heard.iter().any(|l| *l > 0.8), "{heard:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_voice_server_that_stalls_ends_the_sentence_and_llama_tts_says_the_rest() {
        let (port, got) = fake_server(200, 60_000);
        assert_eq!(
            heard_from(port),
            "RIFFThe second one comes after it.|And a third.|"
        );
        assert_eq!(
            got.lock().unwrap().len(),
            1,
            "a failed voice is not asked again"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_voice_server_that_answers_nothing_hands_the_sentence_to_llama_tts() {
        let (port, _) = fake_server_saying(200, 0, |_| vec![]);
        assert_eq!(
            heard_from(port),
            "The first sentence is right here.|The second one comes after it.|And a third.|"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_voice_server_that_fails_hands_over_to_llama_tts() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("heard");
        let player = fake(
            d.path(),
            "pw-play",
            &format!("cat \"$1\" >> '{}'", log.display()),
        );
        let (port, got) = fake_server(500, 0);
        let v = Voice {
            speaker: Some("alba".into()),
            ..voice(d.path())
        };
        speak(
            &fake_tts(d.path()),
            &v,
            Some((port, "k".into())),
            THREE,
            &player,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "The first sentence is right here.|The second one comes after it.|And a third.|"
        );
        assert_eq!(
            got.lock().unwrap().len(),
            1,
            "after one failure the rest goes to llama-tts"
        );
        let args = std::fs::read_to_string(d.path().join("args")).unwrap();
        assert!(args.contains("--tts-voice\nalba\n"), "{args}");
        // a server that is not there at all is the same
        std::fs::remove_file(&log).unwrap();
        speak(
            &fake_tts(d.path()),
            &v,
            Some((crate::router::free_port(), "k".into())),
            "Just one.",
            &player,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "Just one.|");
    }

    #[test]
    fn sentences_split_at_their_ends_and_short_ones_stay_with_the_next() {
        assert_eq!(
            sentences("Dr. Smith went to the shops today. Did he buy bread?  Yes!\nHe bought two loaves and a cake…"),
            [
                "Dr. Smith went to the shops today.",
                "Did he buy bread?  Yes!\nHe bought two loaves and a cake…"
            ]
        );
        assert_eq!(sentences("no marks at all here"), ["no marks at all here"]);
        assert_eq!(sentences("version 1.5 is out"), ["version 1.5 is out"]);
        assert!(sentences("  \n ").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn synthesize_runs_the_voice_on_the_processor() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("out.wav");
        synthesize(&fake_tts(d.path()), &voice(d.path()), "-hello there", &out).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "-hello there|");
        let args = std::fs::read_to_string(d.path().join("args")).unwrap();
        let v = voice(d.path());
        let want = format!(
            "-m\n{}\n-mm\n{}\n-p\n-hello there\n-o\n{}\n--device\nnone\n-ngl\n0\n",
            v.model.display(),
            v.mmproj.display(),
            out.display()
        );
        assert_eq!(args, want);
    }

    #[cfg(unix)]
    #[test]
    fn synthesize_never_replaces_a_file() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("mine.wav");
        std::fs::write(&out, "keep").unwrap();
        let e = synthesize(&fake_tts(d.path()), &voice(d.path()), "hi", &out).unwrap_err();
        assert!(e.contains("already there") && e.contains("mine.wav"), "{e}");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_engine_says_why_and_leaves_no_file() {
        let d = tempfile::tempdir().unwrap();
        let tts = fake(
            d.path(),
            "llama-tts",
            r#"while [ $# -gt 0 ]; do [ "$1" = -o ] && o="$2"; shift; done
echo half > "$o"; echo 'loading' >&2; echo 'failed to load model' >&2; exit 1"#,
        );
        let out = d.path().join("out.wav");
        let e = synthesize(&tts, &voice(d.path()), "hi", &out).unwrap_err();
        assert_eq!(
            e,
            "Could not make the speech. The engine said: failed to load model"
        );
        assert!(!out.exists());
    }

    #[cfg(unix)]
    #[test]
    fn speak_plays_every_sentence_in_order() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("heard");
        let player = fake(
            d.path(),
            "pw-play",
            &format!("cat \"$1\" >> '{}'", log.display()),
        );
        speak(
            &fake_tts(d.path()),
            &voice(d.path()),
            None,
            "The first sentence is right here. The second one comes after it. And a third.",
            &player,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "The first sentence is right here.|The second one comes after it.|And a third.|"
        );
    }

    #[cfg(unix)]
    #[test]
    fn stop_cuts_the_sentence_off_and_says_no_more() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("heard");
        // a player that takes a long time over each sentence
        let player = fake(
            d.path(),
            "pw-play",
            &format!("cat \"$1\" >> '{}'; sleep 30", log.display()),
        );
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            s2.store(true, Ordering::SeqCst);
        });
        let t = std::time::Instant::now();
        let r = speak(
            &fake_tts(d.path()),
            &voice(d.path()),
            None,
            "The first sentence is right here. The second one comes after it. And a third.",
            &player,
            &stop,
        );
        assert_eq!(r, Err("Stopped.".to_string()));
        assert!(
            t.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "The first sentence is right here.|"
        );
    }

    #[cfg(unix)]
    #[test]
    fn stop_while_a_sentence_is_being_made_stops_at_once() {
        let d = tempfile::tempdir().unwrap();
        let slow = fake(d.path(), "llama-tts", "sleep 30");
        let player = fake(d.path(), "pw-play", "true");
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            s2.store(true, Ordering::SeqCst);
        });
        let t = std::time::Instant::now();
        let r = speak(
            &slow,
            &voice(d.path()),
            None,
            "A long sentence with no end in sight",
            &player,
            &stop,
        );
        assert_eq!(r, Err("Stopped.".to_string()));
        assert!(
            t.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            t.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn sentences_still_coming_are_said_as_they_come() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("heard");
        let player = fake(
            d.path(),
            "pw-play",
            &format!("cat \"$1\" >> '{}'", log.display()),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let (l2, t2) = (log.clone(), tx.clone());
        std::thread::spawn(move || {
            t2.send("First.".to_string()).unwrap();
            // the first is said before the second has even been written
            let t = std::time::Instant::now();
            while !l2.exists() && t.elapsed() < std::time::Duration::from_secs(5) {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            t2.send("Second.".to_string()).unwrap();
        });
        drop(tx);
        speak_from(
            &fake_tts(d.path()),
            &voice(d.path()),
            None,
            rx,
            &player,
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "First.|Second.|");
    }

    #[cfg(unix)]
    #[test]
    fn stop_while_waiting_for_the_next_sentence_stops_at_once() {
        let d = tempfile::tempdir().unwrap();
        let player = fake(d.path(), "pw-play", "true");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            s2.store(true, Ordering::SeqCst);
        });
        let t = std::time::Instant::now();
        let r = speak_from(
            &fake_tts(d.path()),
            &voice(d.path()),
            None,
            rx,
            &player,
            None,
            &stop,
            &mut |_| {},
        );
        assert_eq!(r, Err("Stopped.".to_string()));
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        drop(tx); // still open all along: the answer was still being written
    }

    #[test]
    fn a_level_shown_late_is_the_loudest_since_the_last_one() {
        let l = [0.0, 0.1, 0.9, 0.2, 0.0];
        assert_eq!(loudest_since(&l, None, 0), 0.0);
        // a slow clock skipped the loud 50 ms: it is still shown
        assert_eq!(loudest_since(&l, Some(0), 3), 0.9);
        assert_eq!(loudest_since(&l, Some(3), 4), 0.0);
        // a player started late: its first level covers all it missed
        assert_eq!(loudest_since(&l, None, 6), 0.9);
        assert_eq!(loudest_since(&l, Some(5), 6), 0.0, "past the end is quiet");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_player_can_be_a_stand_in() {
        assert_eq!(player_from(None), PathBuf::from("pw-play"));
        assert_eq!(
            player_from(Some("/x/keep-it".into())),
            PathBuf::from("/x/keep-it")
        );
    }

    #[cfg(unix)]
    #[test]
    fn stopped_before_anything_was_said_is_not_said() {
        let d = tempfile::tempdir().unwrap();
        let player = fake(d.path(), "pw-play", "true");
        let r = speak(
            &fake_tts(d.path()),
            &voice(d.path()),
            None,
            "Hello there, how are you today?",
            &player,
            &AtomicBool::new(true),
        );
        assert_eq!(r, Err("Stopped.".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn speak_without_a_player_says_so() {
        let d = tempfile::tempdir().unwrap();
        let player = fake(d.path(), "pw-play", "exit 1");
        let e = speak(
            &fake_tts(d.path()),
            &voice(d.path()),
            None,
            "Hello.",
            &player,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(e.starts_with("Could not play the sound"), "{e}");
        let e = speak(
            &fake_tts(d.path()),
            &voice(d.path()),
            None,
            "Hello.",
            &d.path().join("nowhere"),
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(e.starts_with("Could not play the sound"), "{e}");
    }

    #[test]
    fn a_voice_already_here_is_used_without_the_network() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("voices/Kokoro-82M-GGUF");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, size, _) in VOICE_FILES {
            std::fs::File::create(dir.join(name))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
        let mut called = false;
        let v =
            ensure_voice_from("http://127.0.0.1:9", d.path(), &mut |_, _| called = true).unwrap();
        assert_eq!(
            v,
            Voice {
                model: dir.join("Kokoro-82M-F32.gguf"),
                mmproj: dir.join("mmproj-Kokoro-82M-F16.gguf"),
                speaker: None,
            }
        );
        assert!(!called, "no progress when nothing is fetched");
    }

    #[test]
    fn a_different_file_in_the_voices_place_is_never_replaced() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("voices/Kokoro-82M-GGUF");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Kokoro-82M-F32.gguf"), "mine").unwrap();
        let e = ensure_voice_from("http://127.0.0.1:9", d.path(), &mut |_, _| {}).unwrap_err();
        assert!(e.contains("different file"), "{e}");
        assert_eq!(
            std::fs::read_to_string(dir.join("Kokoro-82M-F32.gguf")).unwrap(),
            "mine"
        );
    }
}
