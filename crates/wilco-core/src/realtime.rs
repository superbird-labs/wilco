//! Voice to voice: a spoken question goes as sound to a model that hears and
//! answers aloud, through the engine's `/v1/realtime`, instead of being written
//! down, answered in words and the words read aloud. The answer comes back as
//! its words and its sound together.
use base64::Engine as _;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// A piece of the answer.
#[derive(Debug, PartialEq)]
pub enum Said {
    Words(String),
    /// 16-bit mono samples at the session's `rate`, as bytes.
    Sound(Vec<u8>),
}

/// The rate the question is sent at: the microphone's.
const RATE_IN: u32 = 16000;
/// The longest the model may go without a word or a sound.
const QUIET: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });

/// A conversation with the model: what was said stays in its context.
pub struct Realtime {
    ws: WebSocket<TcpStream>,
    /// The rate of the answer's sound.
    pub rate: u32,
}

impl Realtime {
    /// Opens a conversation with `model` on the engine at `port`; the engine
    /// loads the model first if it has to, which can take a while.
    pub fn open(port: u16, key: &str, model: &str, stop: &AtomicBool) -> Result<Realtime, String> {
        let stream = TcpStream::connect(("127.0.0.1", port))
            .map_err(|e| format!("The engine did not answer: {e}"))?;
        let model: String = model
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect();
        let uri: tungstenite::http::Uri =
            format!("ws://127.0.0.1:{port}/v1/realtime?model={model}")
                .parse()
                .map_err(|e| format!("{e}"))?;
        let req = tungstenite::ClientRequestBuilder::new(uri)
            .with_header("Authorization", format!("Bearer {key}"));
        let (ws, _) = tungstenite::client(req, stream)
            .map_err(|e| format!("The model that hears and answers aloud did not answer: {e}"))?;
        let mut rt = Realtime { ws, rate: 24000 };
        let created = rt.until("session.created", Duration::from_secs(300), stop)?;
        if let Some(r) = created["session"]["audio"]["output"]["format"]["rate"].as_u64() {
            rt.rate = r as u32;
        }
        rt.send(serde_json::json!({
            "type": "session.update",
            "session": {
                "type": "realtime",
                "output_modalities": ["text", "audio"],
                "audio": {"input": {"format": {"type": "audio/pcm", "rate": RATE_IN}}},
            },
        }))?;
        rt.until("session.updated", Duration::from_secs(30), stop)?;
        Ok(rt)
    }

    fn send(&mut self, v: serde_json::Value) -> Result<(), String> {
        self.ws
            .send(Message::text(v.to_string()))
            .map_err(|e| format!("The model stopped listening: {e}"))
    }

    /// The next event, or None when nothing came for `wait`.
    fn next(&mut self, wait: Duration) -> Result<Option<serde_json::Value>, String> {
        let _ = self.ws.get_ref().set_read_timeout(Some(wait));
        match self.ws.read() {
            Ok(Message::Text(t)) => Ok(serde_json::from_str(&t).ok()),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(format!("The model stopped answering: {e}")),
        }
    }

    /// Waits for an event of `kind`; an error event fails.
    fn until(
        &mut self,
        kind: &str,
        wait: Duration,
        stop: &AtomicBool,
    ) -> Result<serde_json::Value, String> {
        let began = Instant::now();
        while began.elapsed() < wait {
            if stop.load(Ordering::SeqCst) {
                return Err("Stopped.".into());
            }
            let Some(ev) = self.next(Duration::from_millis(200))? else {
                continue;
            };
            if ev["type"] == "error" {
                return Err(failed(&ev));
            }
            if ev["type"] == kind {
                return Ok(ev);
            }
        }
        Err("The model that hears and answers aloud did not get ready.".into())
    }

    /// Sends a spoken turn, 16 kHz mono samples, and gives the answer to `on`
    /// as it comes. `stop` cancels the answer; it ends once the model says so.
    pub fn answer(
        &mut self,
        samples: &[i16],
        on: &mut dyn FnMut(Said),
        stop: &AtomicBool,
    ) -> Result<(), String> {
        let b64 = base64::engine::general_purpose::STANDARD;
        for piece in samples.chunks(RATE_IN as usize / 5) {
            let bytes: Vec<u8> = piece.iter().flat_map(|s| s.to_le_bytes()).collect();
            self.send(serde_json::json!({"type": "input_audio_buffer.append", "audio": b64.encode(bytes)}))?;
        }
        self.send(serde_json::json!({"type": "input_audio_buffer.commit"}))?;
        self.send(serde_json::json!({"type": "response.create"}))?;
        let (mut cancelled, mut heard) = (false, Instant::now());
        loop {
            if stop.load(Ordering::SeqCst) && !cancelled {
                cancelled = true;
                self.send(serde_json::json!({"type": "response.cancel"}))?;
            }
            if heard.elapsed() > QUIET {
                return Err("The model stopped answering.".into());
            }
            let Some(ev) = self.next(Duration::from_millis(30))? else {
                continue;
            };
            heard = Instant::now();
            match ev["type"].as_str().unwrap_or("") {
                // after Stop, what is still on its way was never said: not on the sheet either
                "response.output_text.delta" | "response.output_audio_transcript.delta"
                    if !cancelled =>
                {
                    if let Some(d) = ev["delta"].as_str().filter(|d| !d.is_empty()) {
                        on(Said::Words(d.to_string()));
                    }
                }
                "response.output_audio.delta" if !cancelled => {
                    if let Some(sound) = ev["delta"].as_str().and_then(|d| b64.decode(d).ok()) {
                        on(Said::Sound(sound));
                    }
                }
                "response.done" => {
                    let status = ev["response"]["status"].as_str().unwrap_or("completed");
                    return match status {
                        "failed" => Err(failed(&ev["response"]["status_details"])),
                        _ => Ok(()),
                    };
                }
                "error" => return Err(failed(&ev)),
                _ => {}
            }
        }
    }
}

fn failed(ev: &serde_json::Value) -> String {
    let why = ev["error"]["message"]
        .as_str()
        .unwrap_or("it did not say why");
    format!("The model that hears and answers aloud stopped: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An engine that holds a realtime conversation as LFM3-Omni does on the
    /// wire: it keeps what it was sent, and answers with two words and a sound.
    fn fake_engine(cancel_after: Option<usize>) -> (u16, std::sync::mpsc::Receiver<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut ws = tungstenite::accept_hdr(
                s,
                |req: &tungstenite::handshake::server::Request, resp| {
                    let _ = tx.send(format!(
                        "{} {}",
                        req.uri(),
                        req.headers()["authorization"].to_str().unwrap()
                    ));
                    Ok(resp)
                },
            )
            .unwrap();
            let send = |ws: &mut WebSocket<TcpStream>, v: serde_json::Value| {
                ws.send(Message::text(v.to_string())).unwrap()
            };
            send(
                &mut ws,
                serde_json::json!({"type": "session.created", "session": {"audio": {"output": {"format": {"rate": 24000}}}}}),
            );
            loop {
                let Ok(Message::Text(t)) = ws.read() else {
                    return;
                };
                let ev: serde_json::Value = serde_json::from_str(&t).unwrap();
                let kind = ev["type"].as_str().unwrap().to_string();
                let _ = tx.send(kind.clone());
                match kind.as_str() {
                    "session.update" => {
                        send(&mut ws, serde_json::json!({"type": "session.updated"}))
                    }
                    "response.create" => {
                        let b64 = base64::engine::general_purpose::STANDARD;
                        for i in 0..5 {
                            if cancel_after == Some(i) {
                                break;
                            }
                            send(
                                &mut ws,
                                serde_json::json!({"type": "response.output_text.delta", "delta": format!("word{i} ")}),
                            );
                            send(
                                &mut ws,
                                serde_json::json!({"type": "response.output_audio.delta", "delta": b64.encode([i as u8, 0])}),
                            );
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        if cancel_after.is_some() {
                            // the engine ends a cancelled response once it reads the cancel
                            let Ok(Message::Text(t)) = ws.read() else {
                                return;
                            };
                            let _ = tx.send(
                                serde_json::from_str::<serde_json::Value>(&t).unwrap()["type"]
                                    .as_str()
                                    .unwrap()
                                    .to_string(),
                            );
                            // words already on their way when the cancel came
                            send(
                                &mut ws,
                                serde_json::json!({"type": "response.output_text.delta", "delta": "late"}),
                            );
                        }
                        send(
                            &mut ws,
                            serde_json::json!({"type": "response.done", "response": {"status": if cancel_after.is_some() { "cancelled" } else { "completed" }}}),
                        );
                    }
                    _ => {}
                }
            }
        });
        (port, rx)
    }

    #[test]
    fn a_spoken_turn_goes_as_sound_and_the_answer_comes_as_words_and_sound() {
        let (port, seen) = fake_engine(None);
        let mut rt = Realtime::open(port, "k", "lfm3-omni 2b", &AtomicBool::new(false)).unwrap();
        assert_eq!(rt.rate, 24000);
        let mut got = vec![];
        rt.answer(
            &vec![7i16; 16000],
            &mut |s| got.push(s),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(got[0], Said::Words("word0 ".into()));
        assert_eq!(got[1], Said::Sound(vec![0, 0]));
        assert_eq!(got.len(), 10);
        let seen: Vec<String> = seen.try_iter().collect();
        assert_eq!(seen[0], "/v1/realtime?model=lfm3-omni%202b Bearer k");
        // a second of sound in pieces of 0.2 s, then the turn ends and the answer is asked for
        assert_eq!(
            seen.iter()
                .filter(|s| *s == "input_audio_buffer.append")
                .count(),
            5
        );
        assert_eq!(
            seen[seen.len() - 2..],
            ["input_audio_buffer.commit", "response.create"]
        );
    }

    #[test]
    fn stop_while_the_model_is_still_loading_gives_up_at_once() {
        // an engine still loading the model: it takes the connection and says nothing
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let _ws = tungstenite::accept(s).unwrap();
            std::thread::sleep(Duration::from_secs(30));
        });
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            flag.store(true, Ordering::SeqCst);
        });
        let t = std::time::Instant::now();
        let r = Realtime::open(port, "k", "omni", &stop);
        assert_eq!(r.err().as_deref(), Some("Stopped."));
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }

    #[test]
    fn stop_cancels_the_answer_and_no_more_sound_is_given() {
        let (port, seen) = fake_engine(Some(2));
        let mut rt = Realtime::open(port, "k", "omni", &AtomicBool::new(false)).unwrap();
        let stop = AtomicBool::new(false);
        let mut sounds = 0;
        let mut words = vec![];
        rt.answer(
            &[1, 2, 3],
            &mut |s| {
                if let Said::Words(w) = &s {
                    words.push(w.clone());
                }
                if matches!(s, Said::Sound(_)) {
                    sounds += 1;
                    stop.store(true, Ordering::SeqCst);
                }
            },
            &stop,
        )
        .unwrap();
        assert_eq!(sounds, 1);
        assert!(
            !words.contains(&"late".to_string()),
            "nothing said after Stop goes on the sheet: {words:?}"
        );
        assert!(seen.try_iter().any(|s| s == "response.cancel"));
    }
}
