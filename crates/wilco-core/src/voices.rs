//! Voices: the voice models on disk and their speakers, copying a voice in,
//! and the chosen voice kept running as a llama-server on the processor, so a
//! sentence starts to sound in a fraction of a second instead of a new
//! llama-tts each time.
use crate::speak::Voice;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Where the owner keeps the voices they tried on this computer.
pub fn tested_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".cache/sph-voice-spike")
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// The model's file name without .gguf.
    pub id: String,
    /// The folder it is in, as it is shown.
    pub folder: String,
    pub model: PathBuf,
    pub mmproj: PathBuf,
    /// Bytes of both files.
    pub size: u64,
    /// The speakers it carries, in its own order.
    pub speakers: Vec<String>,
    pub default_speaker: Option<String>,
}

/// Every voice model under `root` (Draw's `image/` folder aside): a folder with
/// a projector that makes speech and the model beside it.
pub fn find(root: &Path) -> Vec<Found> {
    let mut files = vec![];
    crate::scanner::collect_gguf(root, &mut files, 0);
    let image = root.join("image");
    files.retain(|p| !p.starts_with(&image));
    files.sort();
    let mmproj = |p: &Path| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().contains("mmproj"))
    };
    let len = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let mut out: Vec<Found> = vec![];
    for mm in files.iter().filter(|p| mmproj(p)) {
        let Some(meta) = crate::gguf::read_meta(mm) else {
            continue;
        };
        if !meta.flag("clip.has_gen_audio_encoder") {
            continue;
        }
        let model = files.iter().find(|m| {
            m.parent() == mm.parent() && !mmproj(m) && crate::roles::from_files(m, Some(mm)).voice
        });
        let Some(model) = model else { continue };
        let id = model
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if out.iter().any(|f| f.id == id) {
            continue;
        }
        out.push(Found {
            id,
            folder: mm
                .parent()
                .and_then(|d| d.file_name())
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            model: model.clone(),
            mmproj: mm.clone(),
            size: len(model) + len(mm),
            speakers: meta.voices.clone(),
            default_speaker: meta.text("clip.gen.audio.default_voice").map(String::from),
        });
    }
    out
}

/// The voice called `id` in the models folder, with `speaker` if it has one by that name.
pub fn chosen(models_dir: &Path, id: &str, speaker: Option<&str>) -> Option<Voice> {
    let f = find(models_dir).into_iter().find(|f| f.id == id)?;
    Some(Voice {
        speaker: speaker
            .filter(|s| f.speakers.iter().any(|x| x == s))
            .map(String::from),
        model: f.model,
        mmproj: f.mmproj,
    })
}

/// The default voice's id: Kokoro's model file, as Speak fetches it.
pub const KOKORO: &str = "Kokoro-82M-F32";

/// The voice Speak, Talk and the address use: the chosen one, else Kokoro
/// (fetched and checked the first time).
pub fn to_use(
    models_dir: &Path,
    voice: Option<&str>,
    speaker: Option<&str>,
    on: &mut dyn FnMut(u64, u64),
) -> Result<Voice, String> {
    if let Some(v) = voice.and_then(|id| chosen(models_dir, id, speaker)) {
        return Ok(v);
    }
    let v = crate::speak::ensure_voice(models_dir, on)?;
    // a speaker chosen for another voice, now gone, would only make Kokoro fail
    Ok(chosen(models_dir, KOKORO, speaker.filter(|_| voice.is_none())).unwrap_or(v))
}

/// Copies a voice's two files into `voices/<its folder>/`. The originals stay
/// where they are; a file already there is never replaced (the same file is
/// left as it is, a different one stops the copy before anything is written).
pub fn copy(v: &Found, voices_dir: &Path) -> Result<Found, String> {
    let dest = voices_dir.join(&v.folder);
    let pairs: Vec<(PathBuf, PathBuf)> = [&v.model, &v.mmproj]
        .iter()
        .map(|src| {
            (
                src.to_path_buf(),
                dest.join(src.file_name().unwrap_or_default()),
            )
        })
        .collect();
    for (src, to) in &pairs {
        if let Ok(have) = std::fs::metadata(to) {
            if have.len() != std::fs::metadata(src).map_err(|e| e.to_string())?.len() {
                return Err(format!(
                    "{} is already there and is a different file. Nothing was changed.",
                    to.display()
                ));
            }
        }
    }
    std::fs::create_dir_all(&dest)
        .map_err(|e| format!("Could not make {}: {e}", dest.display()))?;
    for (src, to) in &pairs {
        if to.exists() {
            continue;
        }
        let part = to.with_extension("gguf.part");
        let _ = std::fs::remove_file(&part);
        let copied = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .and_then(|mut out| {
                std::io::copy(&mut std::fs::File::open(src)?, &mut out)?;
                out.sync_all()
            })
            // a link fails when the name is taken, so a file that appeared meanwhile is kept
            .and_then(|_| std::fs::hard_link(&part, to));
        let _ = std::fs::remove_file(&part);
        copied.map_err(|e| format!("Could not copy {}: {e}", src.display()))?;
    }
    find(&dest)
        .into_iter()
        .find(|f| f.id == v.id)
        .ok_or_else(|| "The copied voice could not be read.".to_string())
}

/// The voice as a running server. Keep it while speaking: the server is not
/// stopped for being idle while it is held.
#[derive(Debug)]
pub struct Resident {
    pub port: u16,
    pub key: String,
    _held: Arc<()>,
}

struct Server {
    child: Child,
    port: u16,
    key: String,
    voice: (PathBuf, PathBuf),
    held: Arc<()>,
    _run: crate::listen::Scratch,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(bin: &Path, voice: &Voice) -> Result<Server, String> {
    let run = crate::listen::Scratch::new()?;
    let log = run.path().join("voice.log");
    let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let (port, key) = (crate::router::free_port(), crate::gateway::new_key());
    let mut cmd = crate::platform::process::command(bin);
    cmd.arg("-m")
        .arg(&voice.model)
        .arg("-mm")
        .arg(&voice.mmproj)
        .args(["--device", "none", "-ngl", "0", "--host", "127.0.0.1"])
        .args(["--port", &port.to_string(), "--api-key", &key])
        // the graphics card is for talk and pictures
        .env("CUDA_VISIBLE_DEVICES", "")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    let child = crate::router::spawn_tied(&mut cmd)
        .map_err(|e| format!("Could not start the voice: {e}"))?;
    let mut s = Server {
        child,
        port,
        key,
        voice: (voice.model.clone(), voice.mmproj.clone()),
        held: Arc::new(()),
        _run: run,
    };
    let t = Instant::now();
    loop {
        if let Ok(Some(_)) = s.child.try_wait() {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            let last = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            return Err(format!(
                "The voice stopped before it was ready: {}",
                last.trim()
            ));
        }
        let health = format!("http://127.0.0.1:{port}/health");
        if ureq::get(&health)
            .timeout(Duration::from_secs(1))
            .call()
            .is_ok_and(|r| r.status() == 200)
        {
            // the port could have been taken by another program: ours refuses
            // a request without the key, and only then is the key sent
            let models = format!("http://127.0.0.1:{port}/v1/models");
            let status = |req: ureq::Request| match req.timeout(Duration::from_secs(2)).call() {
                Ok(r) => r.status(),
                Err(ureq::Error::Status(n, _)) => n,
                Err(_) => 0,
            };
            let ours = matches!(s.child.try_wait(), Ok(None))
                && status(ureq::get(&models)) == 401
                && status(ureq::get(&models).set("Authorization", &format!("Bearer {}", s.key)))
                    == 200;
            return if ours {
                Ok(s)
            } else {
                Err("Something that is not the voice answered on its port.".into())
            };
        }
        if t.elapsed() > Duration::from_secs(60) {
            return Err("The voice did not start in time.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

type Ask = (PathBuf, Voice, mpsc::Sender<Result<Resident, String>>);

enum Cmd {
    Ask(Ask),
    /// The person asked it to stop: now, even while held.
    Stop,
}

/// The voice server's state, on the board.
fn say(v: Option<crate::status::Voice>) {
    crate::status::board().report(|f| f.voice = v);
}

/// One long-lived thread owns the server (it dies with the thread that starts
/// it): started on the first ask, swapped for another voice, stopped after
/// `idle` with nobody holding it.
fn owner(idle: Duration) -> mpsc::Sender<Cmd> {
    let (tx, rx) = mpsc::channel::<Cmd>();
    std::thread::spawn(move || {
        let mut server: Option<Server> = None;
        loop {
            match rx.recv_timeout(idle) {
                Ok(Cmd::Stop) => {
                    server = None;
                    say(None);
                }
                Ok(Cmd::Ask((bin, voice, reply))) => {
                    let want = (voice.model.clone(), voice.mmproj.clone());
                    let alive = server
                        .as_mut()
                        .is_some_and(|s| s.voice == want && matches!(s.child.try_wait(), Ok(None)));
                    // another voice in use is not cut off mid-sentence: the asker uses llama-tts
                    if !alive
                        && server.as_mut().is_some_and(|s| {
                            Arc::strong_count(&s.held) > 1 && matches!(s.child.try_wait(), Ok(None))
                        })
                    {
                        let _ = reply.send(Err("The voice is busy with another voice.".into()));
                        continue;
                    }
                    if !alive {
                        server = None; // the old voice stops before the new one starts
                        say(Some(crate::status::Voice::Starting));
                        match start(&bin, &voice) {
                            Ok(s) => server = Some(s),
                            Err(e) => {
                                say(None);
                                let _ = reply.send(Err(e));
                                continue;
                            }
                        }
                        say(Some(crate::status::Voice::Ready));
                    }
                    let s = server.as_ref().expect("started");
                    let _ = reply.send(Ok(Resident {
                        port: s.port,
                        key: s.key.clone(),
                        _held: s.held.clone(),
                    }));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if server
                        .as_ref()
                        .is_some_and(|s| Arc::strong_count(&s.held) == 1)
                    {
                        server = None;
                        say(None);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    });
    tx
}

fn ask(owner: &mpsc::Sender<Cmd>, bin: &Path, voice: &Voice) -> Result<Resident, String> {
    let (tx, rx) = mpsc::channel();
    owner
        .send(Cmd::Ask((bin.to_path_buf(), voice.clone(), tx)))
        .map_err(|_| "The voice is not running.".to_string())?;
    rx.recv()
        .map_err(|_| "The voice is not running.".to_string())?
}

/// Stopped after five quiet minutes, like the drawing engine.
const IDLE: Duration = Duration::from_secs(5 * 60);

/// The voice running as a server with `bin` (llama-server), started if it is not.
pub fn resident(bin: &Path, voice: &Voice) -> Result<Resident, String> {
    ask(&the_owner(), bin, voice)
}

fn the_owner() -> mpsc::Sender<Cmd> {
    static OWNER: OnceLock<Mutex<mpsc::Sender<Cmd>>> = OnceLock::new();
    let o = OWNER.get_or_init(|| Mutex::new(owner(IDLE)));
    o.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Stops the voice server now, if it runs.
pub fn stop() {
    let _ = the_owner().send(Cmd::Stop);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gguf::tests::projector;

    fn put(path: &Path, bytes: Vec<u8>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// A voice folder shaped like the real one: the model, and its projector with speakers.
    fn voice_dir(dir: &Path, arch: &str, stem: &str, speakers: &[&str], default: Option<&str>) {
        put(
            &dir.join(format!("{stem}.gguf")),
            projector(&[("general.architecture", Some(arch))], &[]),
        );
        let mut keys = vec![
            ("general.architecture", Some("clip")),
            ("clip.has_gen_audio_encoder", None),
        ];
        if let Some(d) = default {
            keys.push(("clip.gen.audio.default_voice", Some(d)));
        }
        let names: Vec<String> = speakers.iter().map(|s| format!("voice.{s}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        put(
            &dir.join(format!("mmproj-{stem}.gguf")),
            projector(&keys, &names),
        );
    }

    #[test]
    fn kokoro_is_the_voice_speak_fetches() {
        assert_eq!(format!("{KOKORO}.gguf"), crate::speak::VOICE_FILES[0].0);
    }

    #[test]
    fn voices_are_found_with_their_speakers_and_nothing_else_is() {
        let d = tempfile::tempdir().unwrap();
        voice_dir(
            &d.path().join("voices/Kokoro-82M-GGUF"),
            "kokoro",
            "Kokoro-82M-F32",
            &["af_heart", "am_adam"],
            Some("af_heart"),
        );
        voice_dir(
            &d.path().join("ZONOS3-Mini-GGUF"),
            "zonos3",
            "ZONOS3-Mini-Q8_0",
            &["Savannah_en-American_F_1"],
            None,
        );
        // a talk model with a picture projector, and Draw's folder
        put(
            &d.path().join("talk/lfm.gguf"),
            projector(&[("general.architecture", Some("lfm3"))], &[]),
        );
        put(
            &d.path().join("talk/mmproj-lfm.gguf"),
            projector(
                &[
                    ("general.architecture", Some("clip")),
                    ("clip.has_vision_encoder", None),
                ],
                &[],
            ),
        );
        voice_dir(&d.path().join("image/odd"), "kokoro", "odd", &[], None);
        let found = find(d.path());
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["ZONOS3-Mini-Q8_0", "Kokoro-82M-F32"]);
        let k = &found[1];
        assert_eq!(k.folder, "Kokoro-82M-GGUF");
        assert_eq!(k.speakers, ["af_heart", "am_adam"]);
        assert_eq!(k.default_speaker.as_deref(), Some("af_heart"));
        assert!(k.size > 0);

        let v = chosen(d.path(), "Kokoro-82M-F32", Some("am_adam")).unwrap();
        assert_eq!(v.speaker.as_deref(), Some("am_adam"));
        assert!(v
            .mmproj
            .ends_with("voices/Kokoro-82M-GGUF/mmproj-Kokoro-82M-F32.gguf"));
        // a speaker of another voice is not passed on, it would only fail
        assert_eq!(
            chosen(d.path(), "Kokoro-82M-F32", Some("alba"))
                .unwrap()
                .speaker,
            None
        );
        assert_eq!(chosen(d.path(), "gone", None), None);
    }

    #[test]
    fn the_chosen_voice_is_used_and_kokoro_when_there_is_none_or_it_is_gone() {
        let d = tempfile::tempdir().unwrap();
        voice_dir(
            &d.path().join("voices/pocket-tts"),
            "pockettts",
            "pocket-tts-en",
            &["alba", "jean"],
            None,
        );
        let kokoro = d.path().join("voices/Kokoro-82M-GGUF");
        std::fs::create_dir_all(&kokoro).unwrap();
        for (name, size, _) in crate::speak::VOICE_FILES {
            std::fs::File::create(kokoro.join(name))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
        let none = &mut |_, _| panic!("nothing is fetched");
        let v = to_use(d.path(), Some("pocket-tts-en"), Some("jean"), none).unwrap();
        assert!(v.model.ends_with("pocket-tts/pocket-tts-en.gguf"));
        assert_eq!(v.speaker.as_deref(), Some("jean"));
        let v = to_use(d.path(), Some("gone"), Some("jean"), none).unwrap();
        assert_eq!(
            (v.model, v.speaker),
            (kokoro.join("Kokoro-82M-F32.gguf"), None)
        );
        assert!(to_use(d.path(), None, None, none)
            .unwrap()
            .model
            .ends_with("Kokoro-82M-F32.gguf"));
    }

    #[test]
    fn a_voice_is_copied_never_moved_and_nothing_is_replaced() {
        let d = tempfile::tempdir().unwrap();
        let tried = d.path().join("tried");
        voice_dir(
            &tried.join("pocket-tts"),
            "pockettts",
            "pocket-tts-en",
            &["alba"],
            None,
        );
        let src = find(&tried).remove(0);
        let voices = d.path().join("models/voices");
        let got = copy(&src, &voices).unwrap();
        assert_eq!(got.model, voices.join("pocket-tts/pocket-tts-en.gguf"));
        assert_eq!(got.speakers, ["alba"]);
        assert!(
            src.model.exists() && src.mmproj.exists(),
            "the originals stay"
        );
        assert_eq!(
            std::fs::read(&src.mmproj).unwrap(),
            std::fs::read(&got.mmproj).unwrap()
        );
        assert!(!voices.join("pocket-tts/pocket-tts-en.gguf.part").exists());
        // again: the same files are left as they are
        assert_eq!(copy(&src, &voices).unwrap(), got);
        // a different file of that name is never replaced, and nothing else is written
        std::fs::remove_file(&got.model).unwrap();
        std::fs::write(&got.mmproj, "mine").unwrap();
        let e = copy(&src, &voices).unwrap_err();
        assert!(e.contains("different file"), "{e}");
        assert_eq!(std::fs::read_to_string(&got.mmproj).unwrap(), "mine");
        assert!(!got.model.exists());
    }

    #[cfg(unix)]
    /// A llama-server stand-in: answers /health, and notes how it was started.
    fn fake_server(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("llama-server");
        std::fs::write(
            &p,
            format!(
                r#"#!/bin/sh
echo "$@" >> '{}/started'
exec python3 -I -c '
import sys, http.server
a = sys.argv
port, key = int(a[a.index("--port") + 1]), a[a.index("--api-key") + 1]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s):
        # like llama-server: only /health is open without the key
        ok = s.path == "/health" or s.headers.get("Authorization") == "Bearer " + key
        s.send_response(200 if ok else 401); s.end_headers(); s.wfile.write(b"ok")
    def log_message(s, *a): pass
http.server.HTTPServer(("127.0.0.1", port), H).serve_forever()
' "$@"
"#,
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    fn alive(port: u16) -> bool {
        ureq::get(&format!("http://127.0.0.1:{port}/health"))
            .timeout(Duration::from_millis(500))
            .call()
            .is_ok()
    }

    #[cfg(unix)]
    #[test]
    fn the_voice_stays_running_while_held_and_stops_when_idle() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_server(d.path());
        let v = |n: &str| Voice {
            model: d.path().join(format!("{n}.gguf")),
            mmproj: d.path().join(format!("mmproj-{n}.gguf")),
            speaker: Some("alba".into()),
        };
        let o = owner(Duration::from_millis(400));
        let a = ask(&o, &bin, &v("pocket")).unwrap();
        assert!(alive(a.port));
        let started = std::fs::read_to_string(d.path().join("started")).unwrap();
        assert!(
            started.contains("--device none -ngl 0 --host 127.0.0.1"),
            "{started}"
        );
        assert!(
            started.contains(&format!("--api-key {}", a.key)),
            "{started}"
        );
        // the same voice again is the same server, a second start is not needed
        let b = ask(&o, &bin, &v("pocket")).unwrap();
        assert_eq!((b.port, started.lines().count()), (a.port, 1));
        drop(b);
        // held, it outlives the quiet time
        std::thread::sleep(Duration::from_millis(1000));
        assert!(alive(a.port));
        // another voice waits while this one is held: what it is saying is not cut off
        let e = ask(&o, &bin, &v("zonos")).unwrap_err();
        assert!(e.contains("busy"), "{e}");
        assert!(alive(a.port));
        // and replaces it once it is let go
        let old = a.port;
        drop(a);
        let c = ask(&o, &bin, &v("zonos")).unwrap();
        assert_ne!(c.port, old);
        assert!(!alive(old));
        drop(c);
        let t = Instant::now();
        let port = ask(&o, &bin, &v("zonos")).unwrap().port;
        while alive(port) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!alive(port), "stopped once nobody held it for a while");
    }

    #[cfg(unix)]
    #[test]
    fn stop_ends_the_voice_even_while_held() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_server(d.path());
        let v = Voice {
            model: d.path().join("p.gguf"),
            mmproj: d.path().join("mmproj-p.gguf"),
            speaker: None,
        };
        let o = owner(Duration::from_secs(60));
        let a = ask(&o, &bin, &v).unwrap();
        assert!(alive(a.port));
        o.send(Cmd::Stop).unwrap();
        let t = Instant::now();
        while alive(a.port) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!alive(a.port));
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_answers_without_the_key_is_not_taken_for_the_voice() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        // answers everything: not our llama-server, which wants the key
        let bin = d.path().join("llama-server");
        std::fs::write(
            &bin,
            r#"#!/bin/sh
exec python3 -I -c '
import sys, http.server
a = sys.argv
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s):
        s.send_response(200); s.end_headers(); s.wfile.write(b"ok")
    def log_message(s, *a): pass
http.server.HTTPServer(("127.0.0.1", int(a[a.index("--port") + 1])), H).serve_forever()
' "$@"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let v = Voice {
            model: "/x.gguf".into(),
            mmproj: "/y.gguf".into(),
            speaker: None,
        };
        let e = ask(&owner(Duration::from_secs(60)), &bin, &v).unwrap_err();
        assert!(e.contains("not the voice"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_voice_that_cannot_start_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("llama-server");
        std::fs::write(
            &bin,
            "#!/bin/sh\necho 'error: unknown model architecture' >&2; exit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let v = Voice {
            model: "/x.gguf".into(),
            mmproj: "/y.gguf".into(),
            speaker: None,
        };
        let e = ask(&owner(Duration::from_secs(60)), &bin, &v).unwrap_err();
        assert_eq!(
            e,
            "The voice stopped before it was ready: error: unknown model architecture"
        );
    }
}
