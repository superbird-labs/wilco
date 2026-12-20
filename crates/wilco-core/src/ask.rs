//! Ask a question through the local address and get the answer piece by piece,
//! with a way to stop. Used by the dropdown; any client could do the same.
use serde::Serialize;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// How fast an answer was made, as the engine measured it; absent when it did not say.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Speed {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_second: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    /// A piece of the model's reasoning, as it streams (untrusted text).
    Thinking(String),
    Words(String),
    Done(Speed),
    Failed(String),
    /// A tool step began; `tool` is doc, monitor, compass, eye or check.
    Step {
        id: String,
        tool: String,
        text: String,
        done_text: String,
    },
    StepDone {
        id: String,
        note: Option<String>,
    },
    /// `fix` is `"go_on"` or none.
    StepFailed {
        id: String,
        text: String,
        fix: Option<String>,
    },
    /// Waiting for the person's yes; `picture` is a `data:image/png;base64,` URL.
    Approve {
        id: String,
        what: String,
        typed: Option<String>,
        note: Option<String>,
        picture: Option<String>,
        /// Why it asked (the workshop's rule line) and the rule's group.
        rule: Option<String>,
        group: Option<String>,
        /// The tool that asks (`write_file`, `run`…), so a page names the act from it.
        tool: Option<String>,
        /// The yes button's own words on an always-ask card ("Send it"); omitted when `None`.
        yes: Option<String>,
    },
    /// The model is asked again: drop the words and thinking this turn showed.
    Retry,
    /// Step `id` saved a PDF the person may read in Documents (Read it); `path` is for the panel,
    /// never the model.
    ReadIt {
        id: String,
        path: String,
    },
    /// The person said yes to step `id`: it runs now, nothing waits for them. For a card shown in
    /// the middle of a step (`<step>.<k>`), sent whatever the answer: that card no longer waits.
    Answered {
        id: String,
    },
    /// Call `index`'s argument text added since its last draft (the page appends); `cut`: the
    /// drafts stop here, though the call goes on.
    CallDraft {
        index: u64,
        name: String,
        args: String,
        cut: bool,
    },
    /// The workshop: model turn `n` of `of`, `secs` of `of_secs` gone, `used` percent of the context.
    Turn {
        n: usize,
        of: usize,
        secs: u64,
        of_secs: u64,
        used: u8,
    },
    Shop(crate::workshop::event::Event),
}

/// `{kind, text}` for most; `Done` is flat: `{kind:"Done", tokens?, per_second?}`.
impl Serialize for Piece {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(None)?;
        match self {
            Piece::Thinking(t) => {
                m.serialize_entry("kind", "Thinking")?;
                m.serialize_entry("text", t)?;
            }
            Piece::Words(t) => {
                m.serialize_entry("kind", "Words")?;
                m.serialize_entry("text", t)?;
            }
            Piece::Failed(t) => {
                m.serialize_entry("kind", "Failed")?;
                m.serialize_entry("text", t)?;
            }
            Piece::Retry => m.serialize_entry("kind", "Retry")?,
            Piece::ReadIt { id, path } => {
                m.serialize_entry("kind", "ReadIt")?;
                m.serialize_entry("id", id)?;
                m.serialize_entry("path", path)?;
            }
            Piece::Done(sp) => {
                m.serialize_entry("kind", "Done")?;
                if let Some(t) = sp.tokens {
                    m.serialize_entry("tokens", &t)?;
                }
                if let Some(t) = sp.per_second {
                    m.serialize_entry("per_second", &t)?;
                }
            }
            Piece::Step {
                id,
                tool,
                text,
                done_text,
            } => {
                m.serialize_entry("kind", "Step")?;
                m.serialize_entry("id", id)?;
                m.serialize_entry("tool", tool)?;
                m.serialize_entry("text", text)?;
                m.serialize_entry("done_text", done_text)?;
            }
            Piece::StepDone { id, note } => {
                m.serialize_entry("kind", "StepDone")?;
                m.serialize_entry("id", id)?;
                opt(&mut m, "note", note)?;
            }
            Piece::StepFailed { id, text, fix } => {
                m.serialize_entry("kind", "StepFailed")?;
                m.serialize_entry("id", id)?;
                m.serialize_entry("text", text)?;
                opt(&mut m, "fix", fix)?;
            }
            Piece::Approve {
                id,
                what,
                typed,
                note,
                picture,
                rule,
                group,
                tool,
                yes,
            } => {
                m.serialize_entry("kind", "Approve")?;
                m.serialize_entry("id", id)?;
                m.serialize_entry("what", what)?;
                opt(&mut m, "typed", typed)?;
                opt(&mut m, "note", note)?;
                opt(&mut m, "picture", picture)?;
                opt(&mut m, "rule", rule)?;
                opt(&mut m, "group", group)?;
                opt(&mut m, "tool", tool)?;
                opt(&mut m, "yes", yes)?;
            }
            Piece::Answered { id } => {
                m.serialize_entry("kind", "Answered")?;
                m.serialize_entry("id", id)?;
            }
            Piece::CallDraft {
                index,
                name,
                args,
                cut,
            } => {
                m.serialize_entry("kind", "CallDraft")?;
                m.serialize_entry("index", index)?;
                m.serialize_entry("name", name)?;
                m.serialize_entry("args", args)?;
                if *cut {
                    m.serialize_entry("cut", cut)?;
                }
            }
            Piece::Turn {
                n,
                of,
                secs,
                of_secs,
                used,
            } => {
                m.serialize_entry("kind", "Turn")?;
                m.serialize_entry("n", n)?;
                m.serialize_entry("of", of)?;
                m.serialize_entry("secs", secs)?;
                m.serialize_entry("of_secs", of_secs)?;
                m.serialize_entry("used", used)?;
            }
            Piece::Shop(e) => {
                m.serialize_entry("kind", "Shop")?;
                m.serialize_entry("e", e)?;
            }
        }
        m.end()
    }
}

fn opt<M: serde::ser::SerializeMap>(
    m: &mut M,
    k: &str,
    v: &Option<String>,
) -> Result<(), M::Error> {
    v.as_ref().map_or(Ok(()), |v| m.serialize_entry(k, v))
}

/// One line of an OpenAI-style event stream.
pub const FULL: &str = "The conversation is too long for this model. Start a new one.";

/// An engine error object (`{"message", "type"}`) in plain words.
pub(crate) fn engine_error(e: &serde_json::Value) -> Option<String> {
    let msg = e["message"].as_str()?;
    Some(
        if e["type"] == "exceed_context_size_error" || msg.contains("exceeds the available context")
        {
            FULL.into()
        } else {
            format!("The model stopped: {msg}")
        },
    )
}

pub fn parse_sse_line(line: &str) -> Option<Piece> {
    if let Some(e) = line.strip_prefix("error:") {
        let v = serde_json::from_str(e.trim()).unwrap_or_default();
        return Some(Piece::Failed(
            engine_error(&v).unwrap_or("The model stopped with an error.".into()),
        ));
    }
    let data = line.strip_prefix("data:")?.trim();
    if data == "[DONE]" {
        return Some(Piece::done());
    }
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    if let Some(e) = engine_error(&v["error"]) {
        return Some(Piece::Failed(e));
    }
    // llama-server's last chunk carries `timings`
    let t = &v["timings"];
    if t["predicted_n"].is_u64() {
        return Some(Piece::Done(Speed {
            tokens: t["predicted_n"].as_u64().map(|n| n as u32),
            per_second: t["predicted_per_second"].as_f64().map(|n| n as f32),
        }));
    }
    let delta = &v["choices"][0]["delta"];
    match (
        delta["content"].as_str(),
        delta["reasoning_content"].as_str(),
    ) {
        (Some(t), _) if !t.is_empty() => Some(Piece::Words(t.to_string())),
        (_, Some(t)) if !t.is_empty() => Some(Piece::Thinking(t.to_string())),
        _ => None,
    }
}

impl Piece {
    /// An answer's end with no speed to report.
    pub fn done() -> Piece {
        Piece::Done(Speed::default())
    }
}

pub struct Asking {
    stop: Arc<AtomicBool>,
    end: Box<dyn Fn() + Send + Sync>,
}

impl Asking {
    /// An answer made elsewhere, stopped by `stop`; it gives its own `Done`.
    pub fn new(stop: Arc<AtomicBool>) -> Asking {
        Asking {
            stop,
            end: Box::new(|| {}),
        }
    }

    /// The answer ends with `Done` now; the connection is dropped at the next
    /// piece, which makes the engine stop writing.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        (self.end)();
    }
}

/// Gives `p` to the receiver; after `Done` or `Failed` the receiver is gone,
/// so whichever comes first, Stop or the stream, ends the answer exactly once.
fn emit<F: FnMut(Piece)>(on: &Mutex<Option<F>>, p: Piece) {
    let mut on = on.lock().unwrap();
    let end = matches!(p, Piece::Done(_) | Piece::Failed(_));
    if let Some(f) = on.as_mut() {
        f(p);
    }
    if end {
        *on = None;
    }
}

/// What a spoken conversation is told first.
pub const SPOKEN: &str = "This is a spoken conversation: the person talks to you out loud and \
your answer is read aloud by a voice. Answer the way a person talks, in one to three short \
sentences unless they ask for more. Write only the words to be said: no emoji, no markdown, \
no lists, headings, tables, links or code. A picture you drew earlier is part of this \
conversation; when one comes with a question, you can see it.";

/// What kind of picture `b` is, by its first bytes: only those the engine can read
/// (llama.cpp's stb_image: PNG, JPEG, GIF, BMP; no WebP).
pub fn picture_kind(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'B', b'M', ..] => Some("image/bmp"),
        _ => None,
    }
}

/// A chat request: `messages` as (role, text) pairs, after `system` when given,
/// with `picture` (PNG, JPEG, GIF or BMP, labelled as what it is) beside the last question.
pub fn body(
    model: &str,
    messages: Vec<(String, String)>,
    system: Option<&str>,
    picture: Option<&[u8]>,
) -> serde_json::Value {
    use base64::Engine as _;
    use serde_json::json;
    let last = messages.len().saturating_sub(1);
    let system = system.map(|s| json!({"role": "system", "content": s}));
    let msgs: Vec<serde_json::Value> = system
        .into_iter()
        .chain(messages.into_iter().enumerate().map(|(i, (role, text))| {
            let content = match picture {
                Some(pic) if i == last => {
                    let kind = picture_kind(pic).unwrap_or("image/png");
                    let pic = base64::engine::general_purpose::STANDARD.encode(pic);
                    json!([
                        {"type": "text", "text": text},
                        {"type": "image_url", "image_url": {"url": format!("data:{kind};base64,{pic}")}}
                    ])
                }
                _ => json!(text),
            };
            json!({"role": role, "content": content})
        }))
        .collect();
    json!({"model": model, "stream": true, "messages": msgs})
}

/// Sends the conversation (role, text pairs) to the gateway and streams the
/// answer to `on`, which always gets exactly one `Done` or `Failed` last.
pub fn ask(
    port: u16,
    key: &str,
    model: &str,
    messages: Vec<(String, String)>,
    on: impl FnMut(Piece) + Send + 'static,
) -> Asking {
    send(port, key, body(model, messages, None, None), on)
}

/// Sends a chat request made by [`body`], the answer streamed to `on` as with [`ask`].
pub fn send(
    port: u16,
    key: &str,
    body: serde_json::Value,
    on: impl FnMut(Piece) + Send + 'static,
) -> Asking {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let sink = Arc::new(Mutex::new(Some(on)));
    let end = {
        let sink = sink.clone();
        Box::new(move || emit(&sink, Piece::done()))
    };
    let on = move |p| emit(&sink, p);
    let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
    let auth = format!("Bearer {key}");
    std::thread::spawn(move || {
        let res = ureq::post(&url).set("Authorization", &auth).send_json(body);
        let resp = match res {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let v: serde_json::Value = r.into_json().unwrap_or_default();
                let msg = engine_error(&v["error"])
                    .unwrap_or(format!("The engine answered with an error ({code})."));
                return on(Piece::Failed(msg));
            }
            Err(_) => return on(Piece::Failed("The engine is not running.".into())),
        };
        for line in std::io::BufReader::new(resp.into_reader()).lines() {
            if flag.load(Ordering::SeqCst) {
                return on(Piece::done());
            }
            let Ok(line) = line else {
                return on(Piece::Failed("The answer was cut off.".into()));
            };
            match parse_sse_line(&line) {
                Some(p @ (Piece::Done(_) | Piece::Failed(_))) => return on(p),
                Some(p) => on(p),
                None => {}
            }
        }
        on(Piece::done())
    });
    Asking { stop, end }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn parses_words() {
        let l = r#"data: {"choices":[{"delta":{"content":"Hi"}}]}"#;
        assert_eq!(parse_sse_line(l), Some(Piece::Words("Hi".into())));
    }
    #[test]
    fn parses_thinking() {
        let l = r#"data: {"choices":[{"delta":{"reasoning_content":"hmm"}}]}"#;
        assert_eq!(parse_sse_line(l), Some(Piece::Thinking("hmm".into())));
        let j = serde_json::to_value(Piece::Thinking("hmm".into())).unwrap();
        assert_eq!(j, serde_json::json!({"kind": "Thinking", "text": "hmm"}));
    }
    #[test]
    fn parses_done() {
        assert_eq!(parse_sse_line("data: [DONE]"), Some(Piece::done()));
    }
    #[test]
    fn ignores_role_only_chunk() {
        let l = r#"data: {"choices":[{"delta":{"role":"assistant","content":null}}]}"#;
        assert_eq!(parse_sse_line(l), None);
        assert_eq!(parse_sse_line(""), None);
    }

    #[test]
    fn an_error_in_the_middle_of_an_answer_is_a_failure() {
        let l = r#"error: {"code":500,"message":"Model crashed","type":"server_error"}"#;
        assert_eq!(
            parse_sse_line(l),
            Some(Piece::Failed("The model stopped: Model crashed".into()))
        );
        let l = r#"data: {"error":{"code":500,"message":"Model crashed"}}"#;
        assert_eq!(
            parse_sse_line(l),
            Some(Piece::Failed("The model stopped: Model crashed".into()))
        );
        let l = r#"error: {"code":400,"message":"the request exceeds the available context size, try increasing it","type":"exceed_context_size_error"}"#;
        assert_eq!(parse_sse_line(l), Some(Piece::Failed(FULL.into())));
    }

    /// A fake gateway: streams `n` word chunks 100 ms apart, then [DONE].
    /// Sends `true` on `broke` if a write failed (the client hung up).
    fn fake(n: usize) -> (u16, mpsc::Receiver<bool>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let mut ok = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").is_ok();
            for i in 0..n {
                let line =
                    format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"w{i} \"}}}}]}}\n\n");
                ok &= s.write_all(line.as_bytes()).and_then(|_| s.flush()).is_ok();
                if !ok {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if ok {
                let _ = s.write_all(b"data: [DONE]\n\n");
            }
            let _ = tx.send(!ok);
        });
        (port, rx)
    }

    fn collect(port: u16, stop_after: Option<usize>) -> Vec<Piece> {
        let (tx, rx) = mpsc::channel();
        let a = ask(
            port,
            "k",
            "talk",
            vec![("user".into(), "hi".into())],
            move |p| {
                let _ = tx.send(p);
            },
        );
        let mut got = vec![];
        while let Ok(p) = rx.recv_timeout(Duration::from_secs(10)) {
            let end = matches!(p, Piece::Done(_) | Piece::Failed(_));
            got.push(p);
            if Some(got.len()) == stop_after {
                a.stop();
            }
            if end {
                break;
            }
        }
        got
    }

    #[test]
    fn done_carries_llama_timings() {
        let l = r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}],"timings":{"predicted_n":42,"predicted_per_second":31.5,"prompt_n":9}}"#;
        let p = parse_sse_line(l).unwrap();
        assert_eq!(
            p,
            Piece::Done(Speed {
                tokens: Some(42),
                per_second: Some(31.5)
            })
        );
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({"kind": "Done", "tokens": 42, "per_second": 31.5})
        );
    }

    #[test]
    fn new_kinds_serialize_flat() {
        use serde_json::json;
        let j = |p: Piece| serde_json::to_value(p).unwrap();
        assert_eq!(
            j(Piece::Step {
                id: "s1".into(),
                tool: "doc".into(),
                text: "Reading".into(),
                done_text: "Read".into()
            }),
            json!({"kind":"Step","id":"s1","tool":"doc","text":"Reading","done_text":"Read"})
        );
        assert_eq!(
            j(Piece::StepDone {
                id: "s1".into(),
                note: None
            }),
            json!({"kind":"StepDone","id":"s1"})
        );
        assert_eq!(
            j(Piece::StepDone {
                id: "s1".into(),
                note: Some("2 pages".into())
            }),
            json!({"kind":"StepDone","id":"s1","note":"2 pages"})
        );
        assert_eq!(
            j(Piece::StepFailed {
                id: "s1".into(),
                text: "No".into(),
                fix: None
            }),
            json!({"kind":"StepFailed","id":"s1","text":"No"})
        );
        assert_eq!(
            j(Piece::StepFailed {
                id: "s1".into(),
                text: "No".into(),
                fix: Some("go_on".into())
            }),
            json!({"kind":"StepFailed","id":"s1","text":"No","fix":"go_on"})
        );
        assert_eq!(
            j(Piece::Approve {
                id: "s2".into(),
                what: "Click".into(),
                typed: None,
                note: None,
                picture: None,
                rule: None,
                group: None,
                tool: None,
                yes: None,
            }),
            json!({"kind":"Approve","id":"s2","what":"Click"})
        );
        assert_eq!(
            j(Piece::Approve {
                id: "s2".into(),
                what: "Write src/a.rs".into(),
                typed: None,
                note: None,
                picture: None,
                rule: None,
                group: None,
                tool: Some("write_file".into()),
                yes: None,
            }),
            json!({"kind":"Approve","id":"s2","what":"Write src/a.rs","tool":"write_file"})
        );
        assert_eq!(
            j(Piece::Approve {
                id: "s2".into(),
                what: "Type".into(),
                typed: Some("hi".into()),
                note: Some("n".into()),
                picture: Some("data:image/png;base64,AA".into()),
                rule: Some("Asked because deletes are on the risky list.".into()),
                group: Some("deletes".into()),
                tool: None,
                yes: None,
            }),
            json!({"kind":"Approve","id":"s2","what":"Type","typed":"hi","note":"n","picture":"data:image/png;base64,AA",
                "rule":"Asked because deletes are on the risky list.","group":"deletes"})
        );
    }

    #[test]
    fn approve_with_yes_serializes_flat() {
        use serde_json::json;
        let j = |p: Piece| serde_json::to_value(&p).unwrap();
        let a = |yes: Option<&str>| Piece::Approve {
            id: "step2.1".into(),
            what: "The page wants to go to other.test, which is not on this job's list.".into(),
            typed: None,
            note: None,
            picture: None,
            rule: None,
            group: Some("always".into()),
            tool: Some("browse".into()),
            yes: yes.map(Into::into),
        };
        assert_eq!(
            j(a(Some("Go there"))),
            json!({"kind":"Approve","id":"step2.1",
                "what":"The page wants to go to other.test, which is not on this job's list.",
                "group":"always","tool":"browse","yes":"Go there"})
        );
        assert!(j(a(None)).get("yes").is_none());
    }

    #[test]
    fn new_pieces_serialize_flat() {
        use crate::workshop::event::Event;
        use serde_json::json;
        let j = |p: Piece| serde_json::to_value(p).unwrap();
        assert_eq!(
            j(Piece::CallDraft {
                index: 0,
                name: "write_file".into(),
                args: "{\"path\":\"src/ma".into(),
                cut: false
            }),
            json!({"kind":"CallDraft","index":0,"name":"write_file","args":"{\"path\":\"src/ma"})
        );
        assert_eq!(
            j(Piece::CallDraft {
                index: 1,
                name: "write_file".into(),
                args: "x".into(),
                cut: true
            }),
            json!({"kind":"CallDraft","index":1,"name":"write_file","args":"x","cut":true})
        );
        assert_eq!(
            j(Piece::Turn {
                n: 3,
                of: 60,
                secs: 42,
                of_secs: 1800,
                used: 17
            }),
            json!({"kind":"Turn","n":3,"of":60,"secs":42,"of_secs":1800,"used":17})
        );
        assert_eq!(
            j(Piece::Shop(Event::Out {
                who: "model".into(),
                text: "ok\n".into()
            })),
            json!({"kind":"Shop","e":{"type":"out","who":"model","text":"ok\n"}})
        );
        assert_eq!(
            j(Piece::Shop(Event::CmdEnd {
                who: "you".into(),
                exit: Some(0),
                ms: 12,
                why: None
            })),
            json!({"kind":"Shop","e":{"type":"cmd_end","who":"you","exit":0,"ms":12,"why":null}})
        );
    }
    #[test]
    fn done_without_timings_omits_fields() {
        let p = parse_sse_line("data: [DONE]").unwrap();
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({"kind": "Done"})
        );
        assert_eq!(
            serde_json::to_value(Piece::Words("a".into())).unwrap(),
            serde_json::json!({"kind": "Words", "text": "a"})
        );
        assert_eq!(
            serde_json::to_value(Piece::Retry).unwrap(),
            serde_json::json!({"kind": "Retry"})
        );
    }

    #[test]
    fn ask_streams_words_in_order() {
        let (port, _) = fake(3);
        assert_eq!(
            collect(port, None),
            vec![
                Piece::Words("w0 ".into()),
                Piece::Words("w1 ".into()),
                Piece::Words("w2 ".into()),
                Piece::done()
            ]
        );
    }

    #[test]
    fn stop_ends_with_done_and_closes_the_connection() {
        let (port, broke) = fake(40);
        let got = collect(port, Some(2));
        assert_eq!(got.last(), Some(&Piece::done()));
        assert!(got.len() <= 4, "{got:?}");
        assert!(
            broke.recv_timeout(Duration::from_secs(5)).unwrap(),
            "the gateway never noticed the stop"
        );
    }

    #[test]
    fn stop_before_the_first_word_is_done_at_once_and_only_once() {
        // a gateway still reading the question: it accepts and says nothing for a while
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            std::thread::sleep(Duration::from_millis(800));
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n\n");
        });
        let (tx, rx) = mpsc::channel();
        let a = ask(
            port,
            "k",
            "talk",
            vec![("user".into(), "hi".into())],
            move |p| {
                let _ = tx.send(p);
            },
        );
        std::thread::sleep(Duration::from_millis(100));
        a.stop();
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(50)),
            Ok(Piece::done())
        );
        std::thread::sleep(Duration::from_millis(1200));
        assert!(rx.try_recv().is_err(), "nothing may follow Done");
    }

    #[test]
    fn a_spoken_conversation_starts_with_its_own_instructions() {
        let asked = vec![
            ("user".to_string(), "Hi".to_string()),
            ("assistant".to_string(), "Hello.".to_string()),
            ("user".to_string(), "And?".to_string()),
        ];
        let b = body("talk-spoken", asked.clone(), Some(SPOKEN), None);
        assert_eq!(b["model"], "talk-spoken");
        assert_eq!(b["stream"], true);
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m.len(), 4);
        assert_eq!(m[0]["role"], "system");
        assert_eq!(m[0]["content"], SPOKEN);
        assert_eq!(m[3], serde_json::json!({"role": "user", "content": "And?"}));
        for said in ["spoken", "emoji", "markdown", "picture", "sentences"] {
            assert!(SPOKEN.contains(said), "{said}");
        }
        // typed: the conversation as it is, nothing added
        let b = body("talk", asked, None, None);
        assert_eq!(b["messages"].as_array().unwrap().len(), 3);
        assert_eq!(b["messages"][0]["role"], "user");
    }

    #[test]
    fn a_question_about_the_picture_carries_it_as_an_image_part() {
        let asked = vec![
            ("user".to_string(), "Draw me a fox.".to_string()),
            ("assistant".to_string(), "I drew it.".to_string()),
            ("user".to_string(), "What is in it?".to_string()),
        ];
        let b = body("see", asked, None, Some(b"\x89PNG"));
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m[1]["content"], "I drew it.", "earlier turns stay text");
        let parts = m[2]["content"].as_array().unwrap();
        assert_eq!(
            parts[0],
            serde_json::json!({"type": "text", "text": "What is in it?"})
        );
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(
            parts[1]["image_url"]["url"],
            "data:image/png;base64,iVBORw=="
        );
    }

    #[test]
    fn a_picture_is_labelled_with_what_it_is() {
        let url = |pic: &[u8]| {
            body("see", vec![("user".into(), "?".into())], None, Some(pic))["messages"][0]
                ["content"][1]["image_url"]["url"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert!(url(b"\xff\xd8\xff\xe0").starts_with("data:image/jpeg;base64,"));
        assert!(url(b"GIF89a..").starts_with("data:image/gif;base64,"));
        assert!(url(b"BM......").starts_with("data:image/bmp;base64,"));
        assert!(url(b"\x89PNG\r\n\x1a\n").starts_with("data:image/png;base64,"));
        assert_eq!(picture_kind(b"hello, I am text"), None);
        assert_eq!(
            picture_kind(b"RIFF....WEBPVP8 "),
            None,
            "the engine reads no WebP"
        );
    }

    #[test]
    fn gateway_down_is_failed_in_plain_words() {
        let port = crate::router::free_port();
        assert_eq!(
            collect(port, None),
            vec![Piece::Failed("The engine is not running.".into())]
        );
    }
}
