//! Listen: the words spoken in a recording. The speech model takes at most
//! about 35 s of sound at a time, so a recording is cut into pieces in its
//! silences, and each piece is sent on its own.
#[cfg(test)]
use crate::platform::process::HeldStart;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Longest piece we send, with room below the model's limit.
pub const MAX_PIECE: f64 = 30.0;

/// Where the silences are, from ffmpeg's `silencedetect` output. A silence
/// still running at the end has no end; it ends at infinity.
pub fn silences(ffmpeg_stderr: &str) -> Vec<(f64, f64)> {
    let after = |line: &str, key: &str| -> Option<f64> {
        let rest = &line[line.find(key)? + key.len()..];
        rest.split_whitespace().next()?.parse().ok()
    };
    let mut out = Vec::new();
    let mut open = None;
    for line in ffmpeg_stderr.split(['\n', '\r']) {
        if let Some(a) = after(line, "silence_start:") {
            open = Some(a);
        } else if let (Some(a), Some(b)) = (open, after(line, "silence_end:")) {
            out.push((a, b));
            open = None;
        }
    }
    out.extend(open.map(|a| (a, f64::INFINITY)));
    out
}

fn clock(t: &str) -> Option<f64> {
    let mut parts = t.split(':').map(|p| p.parse::<f64>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    Some(h * 3600.0 + m * 60.0 + s)
}

/// How long the sound is, from the same ffmpeg output: the last time it
/// decoded, else what the file says.
pub fn duration(ffmpeg_stderr: &str) -> Option<f64> {
    let last = |key: &str| {
        ffmpeg_stderr
            .rsplit_once(key)?
            .1
            .split([' ', ',', '\n', '\r'])
            .next()
            .and_then(clock)
    };
    last("time=").or_else(|| last("Duration: "))
}

/// Pieces of at most `max` seconds, cut inside silences where there are some.
pub fn cut_points(duration: f64, silences: &[(f64, f64)], max: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut start = 0.0;
    while duration - start > max {
        let limit = start + max;
        // the middle of the latest silence that starts in this piece, or the limit itself;
        // a silence the last cut fell in is passed over, so no piece is only silence
        let cut = silences
            .iter()
            .filter(|(a, _)| *a > start && *a < limit)
            .map(|(a, b)| ((a + b.min(duration)) / 2.0).min(limit))
            .filter(|c| *c > start)
            .reduce(f64::max)
            .unwrap_or(limit);
        out.push((start, cut));
        start = cut;
    }
    if duration > start {
        out.push((start, duration));
    }
    out
}

/// A private folder (only this user can open it), removed with everything in it when dropped.
#[derive(Debug)]
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> Result<Scratch, String> {
        let name = crate::gateway::new_key().replacen("wilco-", "wilco-listen-", 1);
        let p = std::env::temp_dir().join(name);
        crate::platform::fs::private_dir(&p)
            .map_err(|e| format!("Could not make a folder for the pieces: {e}"))?;
        Ok(Scratch(p))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.0.as_os_str().is_empty() {
            return; // handed on: see Mic::finish
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Sends one piece of sound (a WAV file's bytes) to `/v1/audio/transcriptions`.
pub fn transcribe(port: u16, key: &str, model: &str, wav: &[u8]) -> Result<String, String> {
    let boundary = format!("----{}", crate::gateway::new_key());
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"piece.wav\"\r\n\
         Content-Type: audio/wav\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    // No read timeout: the first piece waits while the speech model loads.
    let res = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .build()
        .post(&format!("http://127.0.0.1:{port}/v1/audio/transcriptions"))
        .set("Authorization", &format!("Bearer {key}"))
        .set(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send_bytes(&body);
    match res {
        Ok(r) => {
            let v: serde_json::Value = r.into_json().map_err(|e| e.to_string())?;
            Ok(v["text"].as_str().unwrap_or("").trim().to_string())
        }
        Err(ureq::Error::Status(_, r)) => {
            let v: serde_json::Value = r.into_json().unwrap_or_default();
            Err(refusal(
                v["error"]["message"].as_str().unwrap_or("no reason given"),
            ))
        }
        Err(_) => Err("The engine is not running.".into()),
    }
}

/// What the engine said when it would not listen, in plain words.
fn refusal(said: &str) -> String {
    // seen when the card has no room left for the speech model's sound encoder
    if said.contains("mtmd") {
        return "The speech model could not run: the graphics card is too full. Close a program that uses it, or wait a minute, and try again.".into();
    }
    format!("The engine could not listen: {said}")
}

// arguments as the OS gives them, so a file name that is not UTF-8 reaches ffmpeg as it is
fn ffmpeg(args: &[&dyn AsRef<std::ffi::OsStr>]) -> Result<std::process::Output, String> {
    crate::platform::process::output(
        crate::platform::process::command("ffmpeg")
            .args(["-nostdin", "-hide_banner"])
            .args(args.iter().map(|a| a.as_ref())),
    )
    .map_err(|_| "Listening needs ffmpeg. Install it and try again.".to_string())
}

/// Whether an address answers on `port` with this key and knows the name `listen`.
pub fn can_listen(port: u16, key: &str) -> bool {
    ureq::get(&format!("http://127.0.0.1:{port}/v1/models"))
        .set("Authorization", &format!("Bearer {key}"))
        .timeout(Duration::from_secs(2))
        .call()
        .ok()
        .and_then(|r| r.into_json::<serde_json::Value>().ok())
        .and_then(|v| v["data"].as_array().cloned())
        .is_some_and(|d| d.iter().any(|m| m["id"] == "listen"))
}

/// The words spoken in `file`, piece by piece through the address at `port`.
/// `on_piece(i, n)` runs before piece i of n; `stop` ends it between pieces.
pub fn listen(
    file: &Path,
    port: u16,
    key: &str,
    model: &str,
    on_piece: &mut dyn FnMut(usize, usize),
    stop: &AtomicBool,
) -> Result<String, String> {
    written(file, port, key, model, on_piece, stop).map(|w| w.text())
}

/// A recording written down: each part with where it starts (s), the length (s),
/// and how loud it is each half second, 0 to 100.
pub struct Written {
    pub parts: Vec<(f64, String)>,
    pub length: f64,
    pub peaks: Vec<u8>,
}

impl Written {
    pub fn text(&self) -> String {
        let words: Vec<&str> = self.parts.iter().map(|p| p.1.as_str()).collect();
        words.join(" ")
    }
}

/// The loudest sample each half second of a 16 kHz mono 16-bit WAV, 0 to 100.
pub fn peaks(wav: &[u8]) -> Vec<u8> {
    let Some(at) = wav.windows(4).position(|w| w == b"data") else {
        return vec![];
    };
    let samples = wav.get(at + 8..).unwrap_or_default();
    samples
        .chunks(2 * 8000)
        .map(|c| {
            let top = c
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b).unsigned_abs() as u32)
                .max()
                .unwrap_or(0);
            (top * 100 / 32768) as u8
        })
        .collect()
}

/// [`listen`], keeping where each part starts and the sound's shape.
pub fn written(
    file: &Path,
    port: u16,
    key: &str,
    model: &str,
    on_piece: &mut dyn FnMut(usize, usize),
    stop: &AtomicBool,
) -> Result<Written, String> {
    written_with(
        file,
        port,
        key,
        model,
        on_piece,
        stop,
        crate::distro::on_path("ffmpeg"),
    )
}

/// [`written`], with ffmpeg's presence given: without it the sound is read in Rust
/// (recordings only; a video needs ffmpeg).
pub fn written_with(
    file: &Path,
    port: u16,
    key: &str,
    model: &str,
    on_piece: &mut dyn FnMut(usize, usize),
    stop: &AtomicBool,
    has_ffmpeg: bool,
) -> Result<Written, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    if !file.is_file() {
        return Err(format!("There is no file at {}.", file.display()));
    }
    let unreadable = || format!("Could not read the sound in {name}.");
    if !has_ffmpeg {
        return written_in_rust(file, port, key, model, on_piece, stop);
    }
    let found = ffmpeg(&[
        &"-i",
        &file,
        &"-map",
        &"0:a:0",
        &"-af",
        &"silencedetect=noise=-30dB:d=0.4",
        &"-f",
        &"null",
        &"-",
    ])?;
    let said = String::from_utf8_lossy(&found.stderr);
    let length = duration(&said).filter(|_| found.status.success());
    let Some(length) = length else {
        return Err(unreadable());
    };
    let pieces = cut_points(length, &silences(&said), MAX_PIECE);
    let scratch = Scratch::new()?;
    let wav = scratch.path().join("piece.wav");
    let mut piece = |at: f64, b: f64| -> Result<Vec<u8>, String> {
        let (a, len) = (format!("{at:.3}"), format!("{:.3}", b - at));
        let made = ffmpeg(&[
            &"-v",
            &"error",
            &"-y",
            &"-ss",
            &a,
            &"-t",
            &len,
            &"-i",
            &file,
            &"-map",
            &"0:a:0",
            &"-ac",
            &"1",
            &"-ar",
            &"16000",
            &"-c:a",
            &"pcm_s16le",
            &wav,
        ])?;
        if !made.status.success() {
            return Err(unreadable());
        }
        std::fs::read(&wav).map_err(|e| e.to_string())
    };
    send_pieces(
        &pieces,
        length,
        (port, key, model),
        on_piece,
        stop,
        &mut piece,
    )
}

/// The one loop both readers share: each piece's 16 kHz mono WAV from `bytes_of(from, to)`,
/// sent in order, with where it starts, how loud it is, and Stop checked around each call.
fn send_pieces(
    pieces: &[(f64, f64)],
    length: f64,
    (port, key, model): (u16, &str, &str),
    on_piece: &mut dyn FnMut(usize, usize),
    stop: &AtomicBool,
    bytes_of: &mut dyn FnMut(f64, f64) -> Result<Vec<u8>, String>,
) -> Result<Written, String> {
    let mut w = Written {
        parts: vec![],
        length,
        peaks: vec![],
    };
    for (i, &(at, b)) in pieces.iter().enumerate() {
        on_piece(i + 1, pieces.len());
        if stop.load(Ordering::SeqCst) {
            return Err("Stopped.".into());
        }
        let bytes = bytes_of(at, b)?;
        let text = transcribe(port, key, model, &bytes)?;
        if stop.load(Ordering::SeqCst) {
            return Err("Stopped.".into());
        }
        w.peaks.extend(peaks(&bytes));
        if !text.is_empty() {
            w.parts.push((at, text));
        }
    }
    Ok(w)
}

/// The samples of the piece from `at` to `b` seconds: both ends rounded the same way, so
/// pieces that meet share their boundary sample and none is sent twice.
fn sample_range(at: f64, b: f64, len: usize) -> (usize, usize) {
    let at_sample = |t: f64| ((t * 16000.0).round().max(0.0) as usize).min(len);
    (at_sample(at), at_sample(b))
}

fn written_in_rust(
    file: &Path,
    port: u16,
    key: &str,
    model: &str,
    on_piece: &mut dyn FnMut(usize, usize),
    stop: &AtomicBool,
) -> Result<Written, String> {
    use crate::decode;
    let install = crate::distro::install("ffmpeg");
    if decode::is_video(file) {
        return Err(match install {
            Some(c) => format!("Install ffmpeg to write out videos: {c}"),
            None => "Install ffmpeg to write out videos.".into(),
        });
    }
    let samples = decode::sound_16k_with(file, stop).map_err(|e| {
        // opus, wma and the like: only ffmpeg reads them
        if e == "Stopped." {
            return e;
        }
        match install {
            Some(c) => format!("{e} Install ffmpeg to read more kinds of sound: {c}"),
            None => format!("{e} Install ffmpeg to read more kinds of sound."),
        }
    })?;
    let length = samples.len() as f64 / 16000.0;
    let pieces = cut_points(length, &decode::quiet(&samples, 16000), MAX_PIECE);
    let mut piece = |at: f64, b: f64| {
        let (from, to) = sample_range(at, b, samples.len());
        Ok(crate::talk::wav_bytes(&samples[from..to.max(from)]))
    };
    send_pieces(
        &pieces,
        length,
        (port, key, model),
        on_piece,
        stop,
        &mut piece,
    )
}

/// The recorder: PipeWire's pw-record on Linux, Wilco's own `wilco record` elsewhere.
pub fn recorder() -> PathBuf {
    if cfg!(target_os = "linux") {
        PathBuf::from("pw-record")
    } else {
        crate::platform::helper_exe().unwrap_or_else(|| PathBuf::from("wilco"))
    }
}

/// The microphone, recorded by PipeWire's pw-record into a private folder,
/// in the speech model's own format (16 kHz mono).
pub struct Mic {
    child: std::process::Child,
    scratch: Scratch,
    file: PathBuf,
}

impl Mic {
    /// Starts recording; `target` picks a microphone other than the default.
    pub fn start(program: &Path, target: Option<&str>) -> Result<Mic, String> {
        let scratch = Scratch::new()?;
        let file = scratch.path().join("microphone.wav");
        let mut cmd = crate::sound::self_command(program, "record");
        cmd.args(["--rate", "16000", "--channels", "1", "--format", "s16"]);
        // pw-record holds 100 ms by default: a cut-in would be heard that much later
        cmd.args(["--latency", "20ms"]);
        if let Some(t) = target {
            // a named microphone or nothing: never quietly the default one instead
            cmd.args(["--target", t, "-P", "{ node.dont-fallback = true }"]);
        }
        cmd.arg(&file)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(
                std::fs::File::create(scratch.path().join("microphone.log"))
                    .map_err(|e| e.to_string())?,
            );
        let child = crate::router::spawn_tied(&mut cmd)
            .map_err(|e| format!("The microphone could not be opened: {e}"))?;
        Ok(Mic {
            child,
            scratch,
            file,
        })
    }

    /// The recording, growing while it records.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The private folder the recording is in.
    pub fn folder(&self) -> &Path {
        self.scratch.path()
    }

    /// Ends the recording; the folder (and the file in it) goes when the Scratch is dropped.
    pub fn finish(mut self) -> Result<(Scratch, PathBuf), String> {
        // INT, as Ctrl-C would: pw-record then finishes the file properly
        crate::platform::process::interrupt(&self.child);
        // no INT on Windows; `wilco record` leaves a whole file after every write, so it just ends
        #[cfg(windows)]
        let _ = self.child.kill();
        // a recorder stuck on PipeWire may never answer INT: it gets three seconds
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while matches!(self.child.try_wait(), Ok(None)) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let heard = std::fs::metadata(&self.file).map(|m| m.len()).unwrap_or(0);
        if heard <= 44 {
            let why = std::fs::read_to_string(self.scratch.path().join("microphone.log"))
                .unwrap_or_default();
            let why = why
                .lines()
                .rfind(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            return Err(format!("Nothing was recorded. {why}").trim().to_string());
        }
        let file = std::mem::take(&mut self.file);
        let scratch = std::mem::replace(&mut self.scratch, Scratch(PathBuf::new()));
        Ok((scratch, file))
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::{Arc, Mutex};

    const DETECT: &str = "Input #0, wav, from 'a.wav':
  Duration: 00:01:10.50, bitrate: 256 kb/s
[Parsed_silencedetect_0 @ 0x7f] silence_start: 1.405488
[Parsed_silencedetect_0 @ 0x7f] silence_end: 2.269705 | silence_duration: 0.864218
[Parsed_silencedetect_0 @ 0x7f] silence_start: 28.5
[Parsed_silencedetect_0 @ 0x7f] silence_end: 29.5 | silence_duration: 1
size=N/A time=00:01:09.90 bitrate=N/A speed=900x\r[Parsed_silencedetect_0 @ 0x7f] silence_start: 68
[out#0/null @ 0x55] video:0KiB audio:316KiB
size=N/A time=00:01:10.32 bitrate=N/A speed=2.31e+03x elapsed=0:00:00.00
";

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_still_plays_with_pw_play_and_records_with_pw_record() {
        assert_eq!(recorder(), PathBuf::from("pw-record"));
        assert_eq!(crate::speak::player(), PathBuf::from("pw-play"));
    }

    #[test]
    fn reads_silences_and_an_open_one_at_the_end() {
        assert_eq!(
            silences(DETECT),
            vec![(1.405488, 2.269705), (28.5, 29.5), (68.0, f64::INFINITY)]
        );
        assert!(silences("no silences here").is_empty());
    }

    #[test]
    fn duration_is_the_last_time_decoded() {
        assert_eq!(duration(DETECT), Some(70.32));
        assert_eq!(
            duration("  Duration: 00:02:03.50, start: 0\ntime=N/A"),
            Some(123.5)
        );
        assert_eq!(duration("nothing"), None);
    }

    #[test]
    fn short_sound_is_one_piece() {
        assert_eq!(cut_points(12.0, &[], 30.0), vec![(0.0, 12.0)]);
        assert!(cut_points(0.0, &[], 30.0).is_empty());
    }

    #[test]
    fn no_piece_is_only_a_sliver_of_silence() {
        // a silence running past the limit, and one at the very start
        let pieces = cut_points(70.0, &[(0.0, 0.5), (29.0, 35.0)], 30.0);
        assert!(pieces.iter().all(|(a, b)| b - a >= 1.0), "{pieces:?}");
        let silent = |(a, b): &(f64, f64)| *a >= 29.0 && *b <= 35.0;
        assert!(
            !pieces.iter().any(silent),
            "a piece of only silence: {pieces:?}"
        );
        assert_eq!(pieces.last().unwrap().1, 70.0);
    }

    #[test]
    fn cuts_fall_in_the_latest_silence_that_fits() {
        let s = [
            (10.0, 11.0),
            (25.0, 27.0),
            (40.0, 41.0),
            (68.0, f64::INFINITY),
        ];
        assert_eq!(
            cut_points(70.0, &s, 30.0),
            vec![(0.0, 26.0), (26.0, 40.5), (40.5, 70.0)]
        );
    }

    #[test]
    fn a_silence_past_the_limit_is_cut_where_the_limit_is() {
        // the silence starts before 30 s and runs past it: cut at 30, still in silence
        assert_eq!(
            cut_points(50.0, &[(29.0, 35.0)], 30.0),
            vec![(0.0, 30.0), (30.0, 50.0)]
        );
    }

    #[test]
    fn no_silence_means_hard_cuts() {
        let p = cut_points(75.0, &[], 30.0);
        assert_eq!(p, vec![(0.0, 30.0), (30.0, 60.0), (60.0, 75.0)]);
        assert!(p.iter().all(|(a, b)| b - a <= 30.0));
    }

    #[cfg(unix)]
    #[test]
    fn scratch_is_private_and_goes_away() {
        use std::os::unix::fs::PermissionsExt;
        let s = Scratch::new().unwrap();
        let p = s.path().to_path_buf();
        std::fs::write(p.join("x.wav"), b"x").unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        drop(s);
        assert!(!p.exists());
    }

    /// A fake engine: answers each transcription with `{"text":"piece <n>"}`
    /// and keeps every request's headers and body.
    #[derive(Clone, Default)]
    struct Heard(Arc<Mutex<Vec<Asked>>>);
    /// What was asked: method, path and headers, then the body.
    type Asked = (String, Vec<u8>);

    fn fake() -> (u16, Heard) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let heard = Heard::default();
        let rec = heard.clone();
        std::thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let mut body = Vec::new();
                req.as_reader().read_to_end(&mut body).unwrap();
                let head = format!("{} {} {:?}", req.method(), req.url(), req.headers());
                let n = {
                    let mut h = rec.0.lock().unwrap();
                    h.push((head, body));
                    h.len()
                };
                // an engine takes a moment; Stop can come meanwhile
                std::thread::sleep(std::time::Duration::from_millis(100));
                let _ = req.respond(tiny_http::Response::from_string(format!(
                    r#"{{"text":" piece {n} "}}"#
                )));
            }
        });
        (port, heard)
    }

    #[test]
    fn can_listen_only_where_the_name_is_known() {
        use crate::gateway::{Gateway, Routes};
        let up = |aliases: &[(&str, &str)]| {
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let g = Gateway {
                port: server.server_addr().to_ip().unwrap().port(),
                key: "k".into(),
                routes: Arc::new(std::sync::RwLock::new(Routes {
                    aliases: aliases
                        .iter()
                        .map(|(a, b)| (a.to_string(), b.to_string()))
                        .collect(),
                    ..Default::default()
                })),
                browse: Default::default(),
            };
            let port = g.port;
            std::thread::spawn(move || g.serve_on(server));
            port
        };
        let with = up(&[("listen", "cohere-transcribe-nano")]);
        assert!(can_listen(with, "k"));
        assert!(!can_listen(with, "wrong key"));
        assert!(!can_listen(up(&[("talk", "lfm3-1.7b")]), "k"));
        assert!(!can_listen(crate::router::free_port(), "k"));
    }

    #[test]
    fn transcribe_sends_the_sound_as_a_form() {
        let (port, heard) = fake();
        assert_eq!(
            transcribe(port, "k1", "listen", b"RIFFabc").unwrap(),
            "piece 1"
        );
        let (head, body) = heard.0.lock().unwrap()[0].clone();
        let body = String::from_utf8_lossy(&body);
        assert!(head.starts_with("POST /v1/audio/transcriptions"), "{head}");
        assert!(head.contains("Bearer k1") && head.contains("multipart/form-data; boundary="));
        assert!(body.contains("name=\"model\"\r\n\r\nlisten\r\n"), "{body}");
        assert!(body.contains("filename=\"piece.wav\"") && body.contains("RIFFabc"));
    }

    #[test]
    fn transcribe_with_nothing_there_says_so() {
        let e = transcribe(crate::router::free_port(), "k", "listen", b"x").unwrap_err();
        assert!(e.contains("not running"), "{e}");
    }

    fn ffmpeg() -> bool {
        Command::new("ffmpeg").arg("-version").output_held().is_ok()
    }

    /// 70 s of tone with two pauses, made by ffmpeg.
    fn recording(dir: &Path) -> PathBuf {
        let p = dir.join("talk.ogg");
        let tone = |d: u32| format!("sine=f=300:d={d}");
        let quiet = |d: u32| format!("anullsrc=r=44100:cl=mono:d={d}");
        let ok = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y"])
            .args([
                "-f",
                "lavfi",
                "-i",
                &tone(25),
                "-f",
                "lavfi",
                "-i",
                &quiet(2),
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                &tone(25),
                "-f",
                "lavfi",
                "-i",
                &quiet(2),
            ])
            .args(["-f", "lavfi", "-i", &tone(16)])
            .args(["-filter_complex", "[0][1][2][3][4]concat=n=5:v=0:a=1"])
            .arg(&p)
            .status_held()
            .unwrap()
            .success();
        assert!(ok);
        p
    }

    #[test]
    fn listen_sends_every_piece_in_order() {
        if !ffmpeg() {
            return eprintln!("skipped: no ffmpeg");
        }
        let d = tempfile::tempdir().unwrap();
        let (port, heard) = fake();
        let mut seen = vec![];
        let words = listen(
            &recording(d.path()),
            port,
            "k",
            "listen",
            &mut |i, n| seen.push((i, n)),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(words, "piece 1 piece 2 piece 3");
        assert_eq!(seen, vec![(1, 3), (2, 3), (3, 3)]);
        for (_, body) in heard.0.lock().unwrap().iter() {
            // 16 kHz mono 16-bit WAV, at most 30 s of it
            let at = body.windows(4).position(|w| w == b"RIFF").unwrap();
            let wav = &body[at..];
            assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1);
            assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16000);
            assert!(wav.len() < 44 + 30 * 32000 + 1000);
        }
    }

    #[test]
    fn written_keeps_where_each_part_starts_the_length_and_the_loudness() {
        if !ffmpeg() {
            return eprintln!("skipped: no ffmpeg");
        }
        let d = tempfile::tempdir().unwrap();
        let (port, _heard) = fake();
        let w = written(
            &recording(d.path()),
            port,
            "k",
            "listen",
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        let starts: Vec<f64> = w.parts.iter().map(|p| p.0).collect();
        assert_eq!(starts.len(), 3);
        assert_eq!(starts[0], 0.0);
        assert!(starts[1] > 20.0 && starts[2] > starts[1], "{starts:?}");
        assert_eq!(w.parts[2].1, "piece 3");
        assert!((w.length - 70.0).abs() < 1.0, "{}", w.length);
        // a peak each half second: the tone (at an eighth of full) sounds, the pauses are quiet
        assert!((w.peaks.len() as i64 - 140).abs() <= 3, "{}", w.peaks.len());
        assert!(w.peaks[10] > 5 && w.peaks.contains(&0), "{:?}", w.peaks);
    }

    /// The 70 s recording, built in Rust at 16 kHz: tone, 2 s quiet, tone, 2 s quiet, tone.
    fn recording_wav(dir: &Path, name: &str) -> PathBuf {
        let tone = |s: f64| {
            (0..(s * 16000.0) as usize).map(|i| ((i as f64 * 0.1178).sin() * 4096.0) as i16)
        };
        let mut v: Vec<i16> = tone(25.0).collect();
        v.extend(vec![0; 32000]);
        v.extend(tone(25.0));
        v.extend(vec![0; 32000]);
        v.extend(tone(16.0));
        let p = dir.join(name);
        std::fs::write(&p, crate::talk::wav_bytes(&v)).unwrap();
        p
    }

    #[test]
    fn without_ffmpeg_a_recording_is_cut_and_sent_in_order() {
        let d = tempfile::tempdir().unwrap();
        let (port, heard) = fake();
        let mut seen = vec![];
        let w = written_with(
            &recording_wav(d.path(), "talk.wav"),
            port,
            "k",
            "listen",
            &mut |i, n| seen.push((i, n)),
            &AtomicBool::new(false),
            false,
        )
        .unwrap();
        assert_eq!(w.text(), "piece 1 piece 2 piece 3");
        assert_eq!(seen, vec![(1, 3), (2, 3), (3, 3)]);
        assert!((w.length - 70.0).abs() < 0.1, "{}", w.length);
        for (_, body) in heard.0.lock().unwrap().iter() {
            let at = body.windows(4).position(|w| w == b"RIFF").unwrap();
            let wav = &body[at..];
            assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1);
            assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16000);
            assert!(wav.len() < 44 + 30 * 32000 + 1000);
        }
    }

    #[test]
    fn without_ffmpeg_a_video_says_how_to_get_it_and_asks_nothing() {
        let d = tempfile::tempdir().unwrap();
        let clip = d.path().join("clip.mp4");
        std::fs::write(&clip, b"not really").unwrap();
        // no server at this port: a call would say "not running"
        let e = written_with(
            &clip,
            crate::router::free_port(),
            "k",
            "listen",
            &mut |_, _| {},
            &AtomicBool::new(false),
            false,
        )
        .err()
        .unwrap();
        assert!(e.starts_with("Install ffmpeg to write out videos"), "{e}");
    }

    #[test]
    fn pieces_cut_from_samples_never_overlap() {
        let pieces = cut_points(2.00005, &[(1.00003, 1.5)], 30.0);
        let ranges: Vec<(usize, usize)> = pieces
            .iter()
            .map(|&(a, b)| sample_range(a, b, 32_001))
            .collect();
        assert_eq!(ranges[0].0, 0);
        for w in ranges.windows(2) {
            assert_eq!(w[0].1, w[1].0, "{ranges:?}");
        }
        assert_eq!(ranges.last().unwrap().1, 32_001);
        // a boundary past the end is held there
        assert_eq!(sample_range(1.0, 9.0, 20_000), (16_000, 20_000));
    }

    #[test]
    fn without_ffmpeg_a_sound_symphonia_cannot_read_says_how_to_get_it() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("voice.opus");
        std::fs::write(&f, vec![7u8; 3000]).unwrap();
        let e = written_with(
            &f,
            crate::router::free_port(),
            "k",
            "listen",
            &mut |_, _| {},
            &AtomicBool::new(false),
            false,
        )
        .err()
        .unwrap();
        assert!(
            e.starts_with("Could not read the sound in voice.opus."),
            "{e}"
        );
        assert!(e.contains("Install ffmpeg"), "{e}");
    }

    #[test]
    fn peaks_are_the_loudest_sample_each_half_second() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        wav.extend([0u8; 20]);
        wav.extend(b"data\0\0\0\0");
        wav.extend(std::iter::repeat_n([0u8, 0], 8000).flatten());
        wav.extend(std::iter::repeat_n(i16::MIN.to_le_bytes(), 8000).flatten());
        wav.extend(std::iter::repeat_n(8192i16.to_le_bytes(), 100).flatten());
        assert_eq!(peaks(&wav), [0, 100, 25]);
        assert!(peaks(b"not a wav").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_recording_whose_name_is_not_utf8_is_written_down() {
        use std::os::unix::ffi::OsStrExt;
        if !ffmpeg() {
            return eprintln!("skipped: no ffmpeg");
        }
        let d = tempfile::tempdir().unwrap();
        let odd = d
            .path()
            .join(std::ffi::OsStr::from_bytes(b"caf\xe9 talk.wav"));
        std::fs::rename(recording(d.path()), &odd).unwrap();
        let (port, _heard) = fake();
        let words = listen(
            &odd,
            port,
            "k",
            "listen",
            &mut |_, _| {},
            &AtomicBool::new(false),
        );
        assert_eq!(words.unwrap(), "piece 1 piece 2 piece 3");
    }

    #[test]
    fn stop_ends_between_pieces() {
        if !ffmpeg() {
            return eprintln!("skipped: no ffmpeg");
        }
        let d = tempfile::tempdir().unwrap();
        let (port, heard) = fake();
        let stop = AtomicBool::new(false);
        let e = listen(
            &recording(d.path()),
            port,
            "k",
            "listen",
            &mut |i, _| {
                if i == 2 {
                    stop.store(true, Ordering::SeqCst)
                }
            },
            &stop,
        )
        .unwrap_err();
        assert_eq!(e, "Stopped.");
        assert_eq!(heard.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn stop_while_the_only_piece_is_heard_still_stops() {
        if !ffmpeg() {
            return eprintln!("skipped: no ffmpeg");
        }
        let d = tempfile::tempdir().unwrap();
        let short = d.path().join("short.wav");
        let made = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=f=300:d=5",
            ])
            .arg(&short)
            .status_held()
            .unwrap();
        assert!(made.success());
        let (port, heard) = fake();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let (s2, h2) = (stop.clone(), heard.0.clone());
        // Stop is pressed while the engine works on the one piece
        std::thread::spawn(move || {
            while h2.lock().unwrap().is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            s2.store(true, Ordering::SeqCst);
        });
        let r = listen(&short, port, "k", "listen", &mut |_, _| {}, &stop);
        assert_eq!(r, Err("Stopped.".to_string()));
    }

    #[cfg(unix)]
    /// A stand-in for pw-record: writes what it "hears" until interrupted, like the real one.
    fn fake_recorder(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("fake-record");
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn the_microphone_records_until_finished_into_a_private_file() {
        let d = tempfile::tempdir().unwrap();
        // the last argument is the file; INT ends it cleanly, as pw-record does
        let rec = fake_recorder(
            d.path(),
            r#"for f; do :; done; trap 'exit 0' INT; printf 'RIFF%064d' 0 > "$f"; while :; do sleep 0.05; done"#,
        );
        let mic = Mic::start(&rec, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let (scratch, file) = mic.finish().unwrap();
        assert!(file.starts_with(scratch.path()));
        assert!(std::fs::read(&file).unwrap().starts_with(b"RIFF000"));
        let folder = scratch.path().to_path_buf();
        drop(scratch);
        assert!(
            !folder.exists(),
            "the recording goes when it has been written down"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_microphone_that_cannot_start_says_so() {
        let d = tempfile::tempdir().unwrap();
        let rec = fake_recorder(d.path(), "echo 'no source' >&2; exit 1");
        let mic = Mic::start(&rec, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let e = mic.finish().unwrap_err();
        assert!(e.starts_with("Nothing was recorded."), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_recorder_that_will_not_stop_is_ended_anyway() {
        let d = tempfile::tempdir().unwrap();
        let rec = fake_recorder(
            d.path(),
            r#"for f; do :; done; trap '' INT; printf 'RIFF%064d' 0 > "$f"; while :; do sleep 0.05; done"#,
        );
        let mic = Mic::start(&rec, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let t = std::time::Instant::now();
        let _ = mic.finish();
        assert!(
            t.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            t.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_recording_leaves_nothing() {
        let d = tempfile::tempdir().unwrap();
        let rec = fake_recorder(
            d.path(),
            r#"for f; do :; done; trap 'exit 0' INT; printf 'RIFF' > "$f"; while :; do sleep 0.05; done"#,
        );
        let mic = Mic::start(&rec, None).unwrap();
        let folder = mic.folder().to_path_buf();
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(mic);
        assert!(!folder.exists());
    }

    #[test]
    fn an_engine_that_cannot_run_the_speech_model_is_explained_plainly() {
        let m = refusal("failed to process mtmd chunk");
        assert!(m.contains("graphics card"), "{m}");
        assert!(!m.contains("mtmd"));
        assert_eq!(refusal("bad file"), "The engine could not listen: bad file");
    }

    #[test]
    fn a_file_without_sound_is_explained() {
        if !ffmpeg() {
            return eprintln!("skipped: no ffmpeg");
        }
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("notes.txt");
        std::fs::write(&p, "not a recording").unwrap();
        let e = listen(
            &p,
            1,
            "k",
            "listen",
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(e.contains("Could not read the sound in notes.txt"), "{e}");
        let e = listen(
            &d.path().join("gone.wav"),
            1,
            "k",
            "listen",
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(e.contains("There is no file"), "{e}");
    }
}
