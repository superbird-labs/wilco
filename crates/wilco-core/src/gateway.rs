//! The one local address other apps use. OpenAI-style chat, friendly model
//! names (`talk`, `quick`...), a key, loopback only. Answers stream through.
use crate::anthropic;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, StatusCode};

/// Biggest request we accept (pictures arrive base64 inside the JSON).
const MAX_BODY: u64 = 64 << 20;

/// Friendly names meant for instant answers: sent without a thinking phase
/// unless the client says otherwise.
const NO_THINKING: &[&str] = &["quick"];

#[derive(Clone)]
pub struct Gateway {
    pub port: u16,
    pub key: String,
    /// Shared with the app, so a chosen model or a restarted engine counts at once.
    pub routes: Arc<RwLock<Routes>>,
    /// The app's handler for outside agents' Browse calls; none under `wilco serve`.
    pub browse: Arc<RwLock<Option<BrowseHook>>>,
}

/// An outside agent's Browse call: (verb, args, the name the caller gave) → the plain-text answer.
pub type BrowseHook = Arc<dyn Fn(&str, Value, &str) -> Result<String, String> + Send + Sync>;

/// The whole outside surface of Browse: `POST /wilco/browse/<verb>`.
pub const BROWSE_VERBS: [&str; 12] = [
    "open", "snapshot", "read", "click", "type", "press", "select", "scroll", "wait", "tabs",
    "look", "close",
];

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway")
            .field("port", &self.port)
            .field("key", &self.key)
            .field("routes", &self.routes)
            .field("browse", &self.browse.read().unwrap().is_some())
            .finish()
    }
}

/// Where requests go: friendly names, model ids, and the engine behind them.
#[derive(Debug, Clone, Default)]
pub struct Routes {
    pub aliases: BTreeMap<String, String>,
    pub ids: Vec<String>,
    pub upstream: u16,
    pub upstream_key: String,
    /// llama-tts, and where its voice lives; no tts means no speech here.
    pub tts: std::path::PathBuf,
    pub models_dir: std::path::PathBuf,
    /// Speak's chosen voice; Kokoro when none.
    pub voice: Option<crate::speak::Voice>,
}

pub fn new_key() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the system random source failed");
    format!(
        "wilco-{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    )
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k, v).expect("valid header")
}

fn json_reply(status: u16, v: &Value) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(v.to_string())
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json"))
}

fn error(status: u16, message: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    json_reply(
        status,
        &json!({"error": {"message": message, "type": "invalid_request_error"}}),
    )
}

/// Writes the reply to the socket ourselves, flushing every piece as it
/// arrives: tiny_http's own chunked writer holds pieces back in a buffer.
pub fn stream_reply(
    req: Request,
    status: u16,
    ctype: &str,
    mut body: impl Read,
) -> std::io::Result<()> {
    let mut w = req.into_writer();
    let reason = StatusCode(status).default_reason_phrase();
    write!(w, "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
    let mut buf = vec![0u8; 16 << 10];
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        write!(w, "{n:x}\r\n")?;
        w.write_all(&buf[..n])?;
        w.write_all(b"\r\n")?;
        w.flush()?;
    }
    w.write_all(b"0\r\n\r\n")?;
    w.flush()
}

/// A multipart form without its `name` field and without its closing line,
/// and that field's value if it had one.
fn without_field(body: &[u8], boundary: &str, name: &str) -> (Option<String>, Vec<u8>) {
    let delim = format!("--{boundary}").into_bytes();
    // `; name=`, so a file part with `filename="model"` is not taken for it
    let wanted = format!("; name=\"{name}\"");
    let mut parts = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.windows(delim.len()).position(|w| w == delim) {
        parts.push(&rest[..at]);
        rest = &rest[at + delim.len()..];
    }
    let mut value = None;
    let mut out = Vec::new();
    // parts[0] is what came before the first boundary; the closing `--` part is dropped
    for part in parts.iter().skip(1) {
        let (head, content) = match part.windows(4).position(|w| w == b"\r\n\r\n") {
            Some(i) => (&part[..i], &part[i + 4..]),
            None => (&part[..], &b""[..]),
        };
        if String::from_utf8_lossy(head).contains(&wanted) {
            let v = content.strip_suffix(b"\r\n").unwrap_or(content);
            value = Some(String::from_utf8_lossy(v).trim().to_string()).filter(|v| !v.is_empty());
        } else {
            out.extend_from_slice(&delim);
            out.extend_from_slice(part);
        }
    }
    (value, out)
}

/// The request body as a JSON object.
fn read_json(req: &mut Request) -> Result<Value, &'static str> {
    let mut body = String::new();
    req.as_reader()
        .take(MAX_BODY)
        .read_to_string(&mut body)
        .map_err(|_| "The request could not be read.")?;
    match serde_json::from_str(&body) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err("The request is not valid JSON."),
    }
}

impl Routes {
    /// Which model a request means: nothing means `talk`, an alias means its
    /// model, a model id means itself.
    pub fn resolve(&self, model: Option<&str>) -> Result<String, String> {
        let m = model.map(str::trim).unwrap_or("");
        let m = if m.is_empty() { "talk" } else { m };
        if let Some(id) = self.aliases.get(m) {
            return Ok(id.clone());
        }
        if self.ids.iter().any(|i| i == m) {
            return Ok(m.to_string());
        }
        let names: Vec<&str> = self
            .aliases
            .keys()
            .chain(self.ids.iter())
            .map(String::as_str)
            .collect();
        Err(format!(
            "There is no model called \"{m}\" here. Use one of: {}.",
            names.join(", ")
        ))
    }
}

impl Gateway {
    pub fn resolve(&self, model: Option<&str>) -> Result<String, String> {
        self.routes.read().unwrap().resolve(model)
    }

    fn authorized(&self, req: &Request) -> bool {
        req.headers().iter().any(|h| {
            let v = h.value.as_str();
            (h.field.equiv("Authorization")
                && v.strip_prefix("Bearer ")
                    .is_some_and(|k| same(k.trim(), &self.key)))
                || (h.field.equiv("x-api-key") && same(v.trim(), &self.key))
        })
    }

    fn models(&self) -> Value {
        let r = self.routes.read().unwrap();
        let data: Vec<Value> = r
            .aliases
            .keys()
            .chain(r.ids.iter())
            .map(|id| json!({"id": id, "object": "model", "owned_by": "wilco"}))
            .collect();
        json!({"object": "list", "data": data})
    }

    fn chat(&self, mut req: Request) {
        let mut v = match read_json(&mut req) {
            Ok(v) => v,
            Err(msg) => {
                let _ = req.respond(error(400, msg));
                return;
            }
        };
        if let Err(msg) = self.to_engine(&mut v) {
            let _ = req.respond(error(404, &msg));
            return;
        }
        self.forward(
            req,
            "/v1/chat/completions",
            "application/json",
            v.to_string().into_bytes(),
        );
    }

    /// The engine's token count for a text, which sets the work loop's budgets; only
    /// for a model the engine already holds.
    fn tokenize(&self, mut req: Request) {
        let mut v = match read_json(&mut req) {
            Ok(v) => v,
            Err(msg) => {
                let _ = req.respond(error(400, msg));
                return;
            }
        };
        let id = match self.resolve(v["model"].as_str()) {
            Ok(id) => id,
            Err(msg) => {
                let _ = req.respond(error(404, &msg));
                return;
            }
        };
        // never a load (nor the talk model's unload) for a count: busy until a chat loads it
        let (port, key) = {
            let r = self.routes.read().unwrap();
            (r.upstream, r.upstream_key.clone())
        };
        if !crate::fit::loaded(port, &key, &id) {
            let _ = req.respond(error(503, "That model is not loaded yet."));
            return;
        }
        v["model"] = json!(id);
        self.forward(
            req,
            "/tokenize",
            "application/json",
            v.to_string().into_bytes(),
        );
    }

    /// The context a model is served with, only for one the engine already holds:
    /// asking the engine about another could load it.
    fn props(&self, req: Request) {
        let query = req.url().split_once('?').map_or("", |(_, q)| q);
        let asked = url::form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| k == "model")
            .map(|(_, v)| v.into_owned());
        let (port, key) = {
            let r = self.routes.read().unwrap();
            (r.upstream, r.upstream_key.clone())
        };
        let n = self
            .resolve(asked.as_deref())
            .ok()
            .and_then(|id| crate::fit::loaded_ctx(port, &key, &id));
        let _ = req.respond(match n {
            Some(n) => json_reply(200, &json!({ "n_ctx": n })),
            None => error(404, "That model is not loaded."),
        });
    }

    /// A chat request as the engine needs it: the model id for the asked
    /// name, and no thinking phase for names meant for instant answers.
    fn to_engine(&self, v: &mut Value) -> Result<(), String> {
        let asked = v["model"].as_str().unwrap_or("").trim().to_string();
        if NO_THINKING.contains(&asked.as_str()) && v.get("chat_template_kwargs").is_none() {
            v["chat_template_kwargs"] = json!({"enable_thinking": false});
        }
        let id = self.resolve(Some(&asked))?;
        self.one_talk_model(&id);
        v["model"] = json!(id);
        Ok(())
    }

    /// The engine keeps two models so the speech model can stay beside the
    /// talk model; two talk models together would fill the memory, so the
    /// others step off first. Best effort: the engine still answers if this fails.
    fn one_talk_model(&self, id: &str) {
        let (port, key, listen) = {
            let r = self.routes.read().unwrap();
            (
                r.upstream,
                r.upstream_key.clone(),
                r.aliases.get("listen").cloned(),
            )
        };
        for m in crate::live::list(port, &key).unwrap_or_default() {
            let resident = m.state != crate::live::State::Unloaded;
            if resident && m.id != id && Some(&m.id) != listen.as_ref() {
                let _ = crate::live::unload(port, &key, &m.id);
            }
        }
    }

    /// Anthropic's Messages API, translated to the engine's chat and back.
    fn messages(&self, mut req: Request) {
        let fail = |req: Request, status, kind, msg: &str| {
            let _ = req.respond(json_reply(status, &anthropic::error(kind, msg)));
        };
        let v = match read_json(&mut req) {
            Ok(v) => v,
            Err(msg) => return fail(req, 400, "invalid_request_error", msg),
        };
        let mut body = match anthropic::to_openai(&v) {
            Ok(b) => b,
            Err(msg) => return fail(req, 400, "invalid_request_error", &msg),
        };
        let asked = match v["model"].as_str().map(str::trim) {
            Some(m) if !m.is_empty() => m.to_string(),
            _ => "talk".to_string(),
        };
        // tools send Claude model names; anything not known here means talk
        if self.resolve(Some(&asked)).is_err() {
            body["model"] = json!("talk");
        }
        if let Err(msg) = self.to_engine(&mut body) {
            return fail(req, 404, "not_found_error", &msg);
        }
        let up = match self.send(
            "/v1/chat/completions",
            "application/json",
            &body.to_string().into_bytes(),
        ) {
            Ok(r) => r,
            Err(msg) => return fail(req, 502, "api_error", &msg),
        };
        if up.status() >= 400 {
            let status = up.status();
            let text = up.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|e| e["error"]["message"].as_str().map(String::from))
                .unwrap_or(text);
            return fail(req, status, "api_error", &msg);
        }
        if v["stream"] == true {
            let events = anthropic::events(up.into_reader(), &asked);
            let _ = stream_reply(req, 200, "text/event-stream", events);
            return;
        }
        match up.into_json::<Value>() {
            Ok(res) => {
                let _ = req.respond(json_reply(200, &anthropic::from_openai(&res, &asked)));
            }
            Err(e) => fail(
                req,
                502,
                "api_error",
                &format!("The engine's answer was not readable: {e}"),
            ),
        }
    }

    /// Words to a WAV with the chosen voice, on the processor: from the voice
    /// running as a server (streamed while it is made when `stream_format` is
    /// "audio"), or made by llama-tts when the server cannot be had.
    /// shortcut: the chosen speaker and WAV, whatever `voice` and `response_format` ask.
    fn speech(&self, mut req: Request) {
        let v = match read_json(&mut req) {
            Ok(v) => v,
            Err(msg) => {
                let _ = req.respond(error(400, msg));
                return;
            }
        };
        let Some(text) = v["input"].as_str().map(str::trim).filter(|t| !t.is_empty()) else {
            let _ = req.respond(error(400, "Give the words to say in \"input\"."));
            return;
        };
        // OpenAI's own limit; longer text would hold the processor for minutes
        if text.chars().count() > 4096 {
            let _ = req.respond(error(
                413,
                "That is too much to say at once: 4096 characters at most.",
            ));
            return;
        }
        let (tts, models_dir, chosen) = {
            let r = self.routes.read().unwrap();
            (r.tts.clone(), r.models_dir.clone(), r.voice.clone())
        };
        if tts.as_os_str().is_empty() {
            let _ = req.respond(error(
                503,
                "Speech is not ready yet. Try again in a moment.",
            ));
            return;
        }
        // fetched on first use, like the panel's Speak
        // a chosen voice whose files were deleted gives way to Kokoro, like Speak
        let chosen = chosen.filter(|v| v.model.exists() && v.mmproj.exists());
        let voice = match chosen.map_or_else(
            || crate::speak::ensure_voice(&models_dir, &mut |_, _| {}),
            Ok,
        ) {
            Ok(v) => v,
            Err(msg) => {
                let _ = req.respond(error(500, &msg));
                return;
            }
        };
        let stream = v["stream_format"] == "audio";
        let served =
            crate::voices::resident(&tts.with_file_name("llama-server"), &voice).and_then(|r| {
                let res = crate::speak::from_server(
                    r.port,
                    &r.key,
                    voice.speaker.as_deref(),
                    text,
                    stream,
                )?;
                Ok((r, res))
            });
        if let Ok((_held, res)) = served {
            if res.status() == 200 {
                let _ = stream_reply(req, 200, "audio/wav", res.into_reader());
                return;
            }
        }
        // one at a time: each run takes the whole processor
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let made = crate::listen::Scratch::new().and_then(|scratch| {
            let wav = scratch.path().join("speech.wav");
            crate::speak::synthesize(&tts, &voice, text, &wav)?;
            std::fs::read(&wav).map_err(|e| e.to_string())
        });
        let _ = match made {
            Ok(wav) => req
                .respond(Response::from_data(wav).with_header(header("Content-Type", "audio/wav"))),
            Err(msg) => req.respond(error(500, &msg)),
        };
    }

    /// Sends a request to the engine with the engine's own key.
    fn send(&self, path: &str, ctype: &str, body: &[u8]) -> Result<ureq::Response, String> {
        let (upstream, upstream_key) = {
            let r = self.routes.read().unwrap();
            (r.upstream, r.upstream_key.clone())
        };
        let url = format!("http://127.0.0.1:{upstream}{path}");
        // No read timeout: a careful model can think for minutes before writing.
        let res = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .build()
            .post(&url)
            .set("Authorization", &format!("Bearer {upstream_key}"))
            .set("Content-Type", ctype)
            .send_bytes(body);
        match res {
            Ok(r) | Err(ureq::Error::Status(_, r)) => Ok(r),
            Err(e) => Err(format!("The engine did not answer: {e}")),
        }
    }

    /// Sends the request on to the engine, and the answer back as it comes.
    fn forward(&self, req: Request, path: &str, ctype: &str, body: Vec<u8>) {
        let upstream = match self.send(path, ctype, &body) {
            Ok(r) => r,
            Err(msg) => {
                let _ = req.respond(error(502, &msg));
                return;
            }
        };
        let status = upstream.status();
        let ctype = upstream
            .header("Content-Type")
            .unwrap_or("application/json")
            .to_string();
        let _ = stream_reply(req, status, &ctype, upstream.into_reader());
    }

    /// A sound file to turn into words: the form's model (`listen` when none)
    /// is swapped for the model id, everything else goes on untouched.
    fn transcribe(&self, mut req: Request) {
        let ctype = req
            .headers()
            .iter()
            .find(|h| h.field.equiv("Content-Type"))
            .map(|h| h.value.to_string())
            .unwrap_or_default();
        let Some(boundary) = ctype
            .split(';')
            .find_map(|p| p.trim().strip_prefix("boundary="))
            .map(|b| b.trim_matches('"').to_string())
        else {
            let _ = req.respond(error(400, "Send the sound as a multipart form."));
            return;
        };
        let mut body = Vec::new();
        if req
            .as_reader()
            .take(MAX_BODY + 1)
            .read_to_end(&mut body)
            .is_err()
        {
            let _ = req.respond(error(400, "The request could not be read."));
            return;
        }
        // cut short, the form would lose its file part and the engine would not say why
        if body.len() as u64 > MAX_BODY {
            let _ = req.respond(error(413, "The recording is too big to send in one piece. Use wilco listen for long recordings."));
            return;
        }
        let (asked, mut out) = without_field(&body, &boundary, "model");
        let id = match self.resolve(Some(asked.as_deref().unwrap_or("listen"))) {
            Ok(id) => id,
            Err(msg) => {
                let _ = req.respond(error(404, &msg));
                return;
            }
        };
        out.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{id}\r\n--{boundary}--\r\n")
                .as_bytes(),
        );
        self.forward(req, "/v1/audio/transcriptions", &ctype, out);
    }

    /// An outside agent's Browse call, answered in plain text on this request's thread (it may
    /// wait for the person's card).
    fn browse(&self, mut req: Request, path: &str) {
        let text = |status: u16, t: &str| {
            Response::from_string(t)
                .with_status_code(status)
                .with_header(header("Content-Type", "text/plain; charset=utf-8"))
        };
        let verb = &path["/wilco/browse/".len()..];
        if !BROWSE_VERBS.contains(&verb) {
            let _ = req.respond(text(404, &format!("wilco browse has no verb \"{verb}\".")));
            return;
        }
        let Some(hook) = self.browse.read().unwrap().clone() else {
            let _ = req.respond(text(503, "Browse needs the Wilco app running."));
            return;
        };
        let body = match read_json(&mut req) {
            Ok(v) => v,
            Err(msg) => {
                let _ = req.respond(text(400, msg));
                return;
            }
        };
        let args = match &body["args"] {
            Value::Null => json!({}),
            a => a.clone(),
        };
        let caller = body["as"].as_str().unwrap_or_default();
        let _ = req.respond(match hook(verb, args, caller) {
            Ok(t) => text(200, &t),
            Err(t) => text(409, &t),
        });
    }

    fn handle(&self, req: Request) {
        let path = req.url().split('?').next().unwrap_or("").to_string();
        if (req.method(), path.as_str()) == (&Method::Get, "/health") {
            let _ = req.respond(Response::from_string("ok"));
            return;
        }
        if !self.authorized(&req) {
            let msg = "This address needs the key shown by `wilco key`.";
            let _ = req.respond(if path == "/v1/messages" {
                json_reply(401, &anthropic::error("authentication_error", msg))
            } else {
                error(401, msg)
            });
            return;
        }
        match (req.method(), path.as_str()) {
            (Method::Get, "/v1/models") => {
                let _ = req.respond(json_reply(200, &self.models()));
            }
            (Method::Post, "/v1/chat/completions") => self.chat(req),
            (Method::Post, "/tokenize") => self.tokenize(req),
            (Method::Get, "/props") => self.props(req),
            (Method::Post, "/v1/audio/transcriptions") => self.transcribe(req),
            (Method::Post, "/v1/messages") => self.messages(req),
            (Method::Post, "/v1/audio/speech") => self.speech(req),
            (Method::Post, p) if p.starts_with("/wilco/browse/") => self.browse(req, &path),
            _ => {
                let _ = req.respond(error(404, "Nothing lives at this path."));
            }
        }
    }

    /// Claims the address on 127.0.0.1, so a busy port fails before anything else starts.
    pub fn listen(&self) -> std::io::Result<tiny_http::Server> {
        tiny_http::Server::http(("127.0.0.1", self.port)).map_err(std::io::Error::other)
    }

    /// Serves until the process ends; one thread per request.
    pub fn serve(self) -> std::io::Result<()> {
        let server = self.listen()?;
        self.serve_on(server);
        Ok(())
    }

    pub fn serve_on(self, server: tiny_http::Server) {
        let me = Arc::new(self);
        for req in server.incoming_requests() {
            let me = me.clone();
            std::thread::spawn(move || me.handle(req));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_called_model_is_not_the_model_name() {
        let body = b"--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"model\"\r\n\r\nRIFF\r\n--b\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nlisten\r\n--b--\r\n";
        let (asked, out) = without_field(body, "b", "model");
        assert_eq!(asked.as_deref(), Some("listen"));
        assert!(
            String::from_utf8_lossy(&out).contains("RIFF"),
            "the file stays"
        );
    }
    use std::io::Read;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const CHAT: &str = r#"{"model":"talk","messages":[]}"#;

    /// What the fake engine got, and what it answers: (status, body) when
    /// not streaming, the chunks when streaming.
    #[derive(Clone, Default)]
    struct Upstream {
        got: Arc<Mutex<Vec<serde_json::Value>>>,
        reply: Arc<Mutex<Option<(u16, String)>>>,
        chunks: Arc<Mutex<Option<Vec<String>>>>,
    }
    impl Upstream {
        fn last_body(&self) -> serde_json::Value {
            self.got.lock().unwrap().last().cloned().unwrap()
        }
        fn calls(&self) -> usize {
            self.got.lock().unwrap().len()
        }
        fn answers(&self, status: u16, body: serde_json::Value) {
            *self.reply.lock().unwrap() = Some((status, body.to_string()));
        }
        fn streams(&self, chunks: &[&str]) {
            *self.chunks.lock().unwrap() = Some(chunks.iter().map(|c| c.to_string()).collect());
        }
    }

    /// Sends its chunks 300 ms apart.
    struct Slow(Vec<String>, usize);
    impl Read for Slow {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(chunk) = self.0.get(self.1) else {
                return Ok(0);
            };
            if self.1 > 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
            self.1 += 1;
            buf[..chunk.len()].copy_from_slice(chunk.as_bytes());
            Ok(chunk.len())
        }
    }

    fn fake_upstream() -> (u16, Upstream) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let up = Upstream::default();
        let rec = up.clone();
        std::thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let mut body = String::new();
                req.as_reader().read_to_string(&mut body).unwrap();
                let mut v: serde_json::Value = serde_json::from_str(&body)
                    .unwrap_or_else(|_| serde_json::json!({ "_raw": body }));
                v["_path"] = serde_json::json!(req.url());
                v["_type"] = serde_json::json!(req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Content-Type"))
                    .map(|h| h.value.to_string()));
                let auth = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.to_string());
                v["_auth"] = serde_json::json!(auth);
                let stream = v["stream"] == true;
                rec.got.lock().unwrap().push(v);
                let chunks = rec.chunks.lock().unwrap().clone().unwrap_or_else(|| {
                    (1..=3)
                        .map(|n| format!("data: {{\"n\":{n}}}\n\n"))
                        .collect()
                });
                let (status, body) = rec
                    .reply
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or((200, r#"{"choices":[]}"#.into()));
                if stream && status == 200 {
                    let _ = stream_reply(req, 200, "text/event-stream", Slow(chunks, 0));
                } else {
                    let _ = req
                        .respond(tiny_http::Response::from_string(body).with_status_code(status));
                }
            }
        });
        (port, up)
    }

    fn start_pair() -> (Gateway, Upstream) {
        let (upstream, up) = fake_upstream();
        // claim a port and keep it: a port picked first and bound later can be
        // taken by a test running beside this one
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let g = Gateway {
            port: server.server_addr().to_ip().unwrap().port(),
            key: new_key(),
            routes: Arc::new(RwLock::new(Routes {
                aliases: BTreeMap::from([
                    ("talk".into(), "minicpm5-15b-a2.5b".into()),
                    ("quick".into(), "lfm3-1.7b".into()),
                    ("listen".into(), "cohere-transcribe-nano".into()),
                ]),
                ids: vec![
                    "minicpm5-15b-a2.5b".into(),
                    "lfm3-1.7b".into(),
                    "cohere-transcribe-nano".into(),
                ],
                upstream,
                upstream_key: "engine-secret".into(),
                ..Default::default()
            })),
            browse: Default::default(),
        };
        let run = g.clone();
        std::thread::spawn(move || run.serve_on(server));
        let t = Instant::now();
        while ureq::get(&format!("http://127.0.0.1:{}/health", g.port))
            .call()
            .is_err()
        {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "gateway never came up"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        (g, up)
    }

    struct Reply {
        status: u16,
        body: String,
    }
    fn send(r: ureq::Request, key: Option<&str>, body: Option<&str>) -> Reply {
        let r = match key {
            Some(k) => r.set("Authorization", &format!("Bearer {k}")),
            None => r,
        };
        let res = match body {
            Some(b) => r.set("Content-Type", "application/json").send_string(b),
            None => r.call(),
        };
        match res {
            Ok(x) | Err(ureq::Error::Status(_, x)) => Reply {
                status: x.status(),
                body: x.into_string().unwrap(),
            },
            Err(e) => panic!("{e}"),
        }
    }
    fn post(g: &Gateway, key: Option<&str>, body: &str) -> Reply {
        send(
            ureq::post(&format!("http://127.0.0.1:{}/v1/chat/completions", g.port)),
            key,
            Some(body),
        )
    }

    #[test]
    fn one_talk_model_at_a_time_the_speech_model_stays() {
        let (g, up) = start_pair();
        // the same reply serves the model list and the answer
        up.answers(
            200,
            serde_json::json!({"data": [
                {"id": "minicpm5-15b-a2.5b", "status": {"value": "loaded"}},
                {"id": "cohere-transcribe-nano", "status": {"value": "loaded"}},
                {"id": "lfm3-1.7b", "status": {"value": "unloaded"}},
            ]}),
        );
        post(&g, Some(&g.key), r#"{"model":"quick","messages":[]}"#);
        let got = up.got.lock().unwrap().clone();
        let unloaded: Vec<_> = got
            .iter()
            .filter(|v| v["_path"] == "/models/unload")
            .map(|v| v["model"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(unloaded, ["minicpm5-15b-a2.5b"]);
        assert_eq!(got.last().unwrap()["model"], "lfm3-1.7b");
    }

    #[test]
    fn tokenize_goes_to_the_engine_with_the_model_id() {
        let (g, up) = start_pair();
        up.answers(
            200,
            serde_json::json!({"data": [
                {"id": "minicpm5-15b-a2.5b", "status": {"value": "loaded"}},
            ], "tokens": [1, 2]}),
        );
        let r = send(
            ureq::post(&format!("http://127.0.0.1:{}/tokenize", g.port)),
            Some(&g.key),
            Some(r#"{"model":"talk","content":"hi there"}"#),
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let sent = up.last_body();
        assert_eq!(sent["_path"], "/tokenize");
        assert_eq!(sent["_auth"], "Bearer engine-secret");
        assert_eq!(sent["model"], "minicpm5-15b-a2.5b");
        assert_eq!(sent["content"], "hi there");
    }

    #[test]
    fn tokenize_for_a_model_not_loaded_is_busy_and_unloads_nothing() {
        let (g, up) = start_pair();
        up.answers(
            200,
            serde_json::json!({"data": [
                {"id": "minicpm5-15b-a2.5b", "status": {"value": "loaded"}},
                {"id": "lfm3-1.7b", "status": {"value": "unloaded"}},
            ], "tokens": [1, 2]}),
        );
        let r = send(
            ureq::post(&format!("http://127.0.0.1:{}/tokenize", g.port)),
            Some(&g.key),
            Some(r#"{"model":"quick","content":"hi"}"#),
        );
        assert_eq!(r.status, 503, "{}", r.body);
        let got = up.got.lock().unwrap().clone();
        let paths: Vec<&str> = got.iter().filter_map(|v| v["_path"].as_str()).collect();
        assert_eq!(paths, ["/models"], "no load, no unload");
    }

    fn props(g: &Gateway, model: &str) -> Reply {
        send(
            ureq::get(&format!("http://127.0.0.1:{}/props?model={model}", g.port)),
            Some(&g.key),
            None,
        )
    }

    #[test]
    fn props_answers_only_for_a_loaded_model_and_never_loads_one() {
        let (g, up) = start_pair();
        up.answers(
            200,
            serde_json::json!({"data": [
                {"id": "minicpm5-15b-a2.5b", "status": {"value": "loaded"}},
                {"id": "lfm3-1.7b", "status": {"value": "unloaded"}},
            ], "default_generation_settings": {"n_ctx": 8192}}),
        );
        let r = props(&g, "quick");
        assert_eq!(r.status, 404, "{}", r.body);
        let r = props(&g, "talk");
        assert_eq!(r.status, 200, "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["n_ctx"], 8192);
        let got = up.got.lock().unwrap().clone();
        let paths: Vec<&str> = got.iter().filter_map(|v| v["_path"].as_str()).collect();
        assert_eq!(
            paths,
            ["/models", "/models", "/props?model=minicpm5-15b-a2.5b"]
        );
    }

    #[test]
    fn the_engine_gets_its_own_key_not_the_clients() {
        let (g, up) = start_pair();
        post(&g, Some(&g.key), CHAT);
        assert_eq!(up.last_body()["_auth"], "Bearer engine-secret");
    }

    #[test]
    fn listen_on_a_busy_port_fails_at_once() {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let g = Gateway {
            port,
            key: new_key(),
            routes: Default::default(),
            browse: Default::default(),
        };
        assert!(g.listen().is_err());
    }

    #[test]
    fn quick_is_sent_without_thinking() {
        let (g, up) = start_pair();
        post(&g, Some(&g.key), r#"{"model":"quick","messages":[]}"#);
        assert_eq!(
            up.last_body()["chat_template_kwargs"]["enable_thinking"],
            false
        );
    }

    #[test]
    fn choosing_another_model_works_at_once_on_a_running_gateway() {
        let (g, up) = start_pair();
        g.routes
            .write()
            .unwrap()
            .aliases
            .insert("talk".into(), "lfm3-1.7b".into());
        post(&g, Some(&g.key), CHAT);
        assert_eq!(up.last_body()["model"], "lfm3-1.7b");
    }

    #[test]
    fn a_spoken_question_about_a_picture_reaches_the_seeing_model_intact() {
        let (g, up) = start_pair();
        {
            let mut r = g.routes.write().unwrap();
            r.aliases.insert("see".into(), "gemma-4-e2b".into());
            r.ids.push("gemma-4-e2b".into());
        }
        let asked = vec![
            ("user".to_string(), "Draw a fox.".to_string()),
            ("assistant".to_string(), "I drew it.".to_string()),
            ("user".to_string(), "What is in it?".to_string()),
        ];
        let body = crate::ask::body("see", asked, Some(crate::ask::SPOKEN), Some(b"png"));
        assert_eq!(post(&g, Some(&g.key), &body.to_string()).status, 200);
        let got = up.last_body();
        assert_eq!(got["model"], "gemma-4-e2b");
        assert_eq!(
            got["messages"], body["messages"],
            "system and picture as sent"
        );
        assert!(got.get("chat_template_kwargs").is_none());
    }

    #[test]
    fn tools_and_tool_calls_pass_through() {
        let (g, up) = start_pair();
        let sent = r#"{"model":"talk","stream":true,"parallel_tool_calls":false,"tool_choice":"auto","tools":[{"type":"function","function":{"name":"what_time_is_it","parameters":{"type":"object","properties":{}}}}],"messages":[{"role":"user","content":"t"},{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"what_time_is_it","arguments":"{}"}}]},{"role":"tool","tool_call_id":"c1","content":"09:00"}]}"#;
        let chunks = [
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c2\",\"function\":{\"name\":\"what_time_is_it\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        ];
        up.streams(&chunks);
        let reply = post(&g, Some(&g.key), sent);
        let sent: serde_json::Value = serde_json::from_str(sent).unwrap();
        let got = up.last_body();
        for k in ["tools", "tool_choice", "parallel_tool_calls", "messages"] {
            assert_eq!(got[k], sent[k], "{k} as sent");
        }
        for c in chunks {
            assert!(reply.body.contains(c), "chunk byte for byte: {c}");
        }
    }

    #[test]
    fn talk_keeps_thinking() {
        let (g, up) = start_pair();
        post(&g, Some(&g.key), CHAT);
        assert!(up.last_body().get("chat_template_kwargs").is_none());
    }

    #[test]
    fn client_choice_wins() {
        let (g, up) = start_pair();
        post(
            &g,
            Some(&g.key),
            r#"{"model":"quick","chat_template_kwargs":{"enable_thinking":true},"messages":[]}"#,
        );
        assert_eq!(
            up.last_body()["chat_template_kwargs"]["enable_thinking"],
            true
        );
    }

    #[test]
    fn missing_key_is_refused() {
        let (g, up) = start_pair();
        let r = post(&g, None, CHAT);
        assert_eq!(r.status, 401);
        assert!(r.body.contains("wilco key"));
        assert_eq!(up.calls(), 0);
    }
    #[test]
    fn wrong_key_is_refused() {
        let (g, _) = start_pair();
        assert_eq!(post(&g, Some("nope"), CHAT).status, 401);
    }
    #[test]
    fn x_api_key_header_works() {
        let (g, _) = start_pair();
        let r = ureq::post(&format!("http://127.0.0.1:{}/v1/chat/completions", g.port))
            .set("x-api-key", &g.key);
        assert_eq!(send(r, None, Some(CHAT)).status, 200);
    }
    #[test]
    fn alias_is_rewritten_to_the_model_id() {
        let (g, up) = start_pair();
        assert_eq!(
            post(&g, Some(&g.key), r#"{"model":"talk","messages":[]}"#).status,
            200
        );
        assert_eq!(up.last_body()["model"], "minicpm5-15b-a2.5b");
    }
    #[test]
    fn no_model_means_talk() {
        let (g, up) = start_pair();
        post(&g, Some(&g.key), r#"{"messages":[]}"#);
        assert_eq!(up.last_body()["model"], "minicpm5-15b-a2.5b");
    }
    #[test]
    fn unknown_model_is_404_and_lists_names() {
        let (g, up) = start_pair();
        let r = post(&g, Some(&g.key), r#"{"model":"gpt-9","messages":[]}"#);
        assert_eq!(r.status, 404);
        assert!(r.body.contains("talk") && r.body.contains("lfm3-1.7b"));
        assert_eq!(up.calls(), 0);
    }
    #[test]
    fn bad_json_is_400() {
        let (g, up) = start_pair();
        assert_eq!(post(&g, Some(&g.key), "{not json").status, 400);
        assert_eq!(up.calls(), 0);
    }
    #[test]
    fn models_list_has_aliases_and_ids() {
        let (g, _) = start_pair();
        let r = send(
            ureq::get(&format!("http://127.0.0.1:{}/v1/models", g.port)),
            Some(&g.key),
            None,
        );
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        let ids: Vec<&str> = v["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"talk") && ids.contains(&"lfm3-1.7b"));
        assert_eq!(v["data"][0]["owned_by"], "wilco");
    }
    #[test]
    fn stream_arrives_before_the_answer_ends() {
        let (g, _) = start_pair();
        let t = Instant::now();
        let res = ureq::post(&format!("http://127.0.0.1:{}/v1/chat/completions", g.port))
            .set("Authorization", &format!("Bearer {}", g.key))
            .send_string(r#"{"model":"talk","stream":true,"messages":[]}"#)
            .unwrap();
        let mut r = res.into_reader();
        let mut buf = [0u8; 64];
        let n = r.read(&mut buf).unwrap();
        assert!(
            n > 0 && t.elapsed() < Duration::from_millis(500),
            "first chunk after {:?}",
            t.elapsed()
        );
        let mut rest = String::new();
        r.read_to_string(&mut rest).unwrap();
        assert!(rest.contains("\"n\":3"));
    }
    /// A form with these fields (name, value) and a sound file.
    fn form(fields: &[(&str, &str)]) -> String {
        let mut b = String::new();
        for (k, v) in fields {
            b += &format!("--XyZ\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n");
        }
        b + "--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF-sound\r\n--XyZ--\r\n"
    }
    fn transcribe(g: &Gateway, body: &str) -> Reply {
        let r = ureq::post(&format!(
            "http://127.0.0.1:{}/v1/audio/transcriptions",
            g.port
        ))
        .set("Authorization", &format!("Bearer {}", g.key))
        .set("Content-Type", "multipart/form-data; boundary=XyZ");
        match r.send_string(body) {
            Ok(x) | Err(ureq::Error::Status(_, x)) => Reply {
                status: x.status(),
                body: x.into_string().unwrap(),
            },
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn listen_reaches_the_speech_model_with_the_sound_intact() {
        let (g, up) = start_pair();
        let r = transcribe(&g, &form(&[("model", "listen"), ("language", "en")]));
        assert_eq!(r.status, 200);
        let got = up.last_body();
        assert_eq!(got["_path"], "/v1/audio/transcriptions");
        assert_eq!(got["_auth"], "Bearer engine-secret");
        assert_eq!(got["_type"], "multipart/form-data; boundary=XyZ");
        let raw = got["_raw"].as_str().unwrap();
        assert!(
            raw.contains("name=\"model\"\r\n\r\ncohere-transcribe-nano\r\n"),
            "{raw}"
        );
        assert!(!raw.contains("\r\nlisten\r\n"), "{raw}");
        assert!(raw.contains("name=\"language\"\r\n\r\nen\r\n"));
        assert!(raw.contains("RIFF-sound\r\n--XyZ"));
        assert!(raw.ends_with("--XyZ--\r\n"), "{raw}");
    }

    #[test]
    fn no_model_in_the_form_means_listen() {
        let (g, up) = start_pair();
        assert_eq!(transcribe(&g, &form(&[])).status, 200);
        let raw = up.last_body()["_raw"].as_str().unwrap().to_string();
        assert!(raw.contains("cohere-transcribe-nano"), "{raw}");
    }

    #[test]
    fn unknown_speech_model_is_404() {
        let (g, up) = start_pair();
        let r = transcribe(&g, &form(&[("model", "whisper-9")]));
        assert_eq!(r.status, 404);
        assert_eq!(up.calls(), 0);
        let r = ureq::post(&format!(
            "http://127.0.0.1:{}/v1/audio/transcriptions",
            g.port
        ))
        .set("Authorization", &format!("Bearer {}", g.key))
        .send_string("not a form");
        assert!(matches!(r, Err(ureq::Error::Status(400, _))));
    }

    fn message(g: &Gateway, key: &str, body: &str) -> Reply {
        let r = ureq::post(&format!("http://127.0.0.1:{}/v1/messages", g.port))
            .set("x-api-key", key)
            .set("anthropic-version", "2023-06-01");
        send(r, None, Some(body))
    }
    const HELLO: &str = r#"{"model":"claude-sonnet-4-5","max_tokens":20,"system":"Be brief.","messages":[{"role":"user","content":"Hi"}]}"#;

    #[test]
    fn messages_answers_as_anthropic_from_the_talk_model() {
        let (g, up) = start_pair();
        up.answers(
            200,
            serde_json::json!({"choices": [{"message": {"role": "assistant", "content": "Hello!"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 9, "completion_tokens": 3}}),
        );
        let r = message(&g, &g.key, HELLO);
        assert_eq!(r.status, 200, "{}", r.body);
        let sent = up.last_body();
        assert_eq!(sent["_path"], "/v1/chat/completions");
        assert_eq!(sent["_auth"], "Bearer engine-secret");
        assert_eq!(sent["model"], "minicpm5-15b-a2.5b");
        assert_eq!(sent["max_tokens"], 20);
        assert_eq!(sent["messages"][0]["content"], "Be brief.");
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["type"], "message");
        assert_eq!(v["model"], "claude-sonnet-4-5");
        assert_eq!(v["content"][0]["text"], "Hello!");
        assert_eq!(v["stop_reason"], "end_turn");
        assert_eq!(v["usage"]["input_tokens"], 9);
    }

    #[test]
    fn messages_keeps_known_names_and_quick_skips_thinking() {
        let (g, up) = start_pair();
        message(&g, &g.key, &HELLO.replace("claude-sonnet-4-5", "quick"));
        assert_eq!(up.last_body()["model"], "lfm3-1.7b");
        assert_eq!(
            up.last_body()["chat_template_kwargs"]["enable_thinking"],
            false
        );
        message(&g, &g.key, &HELLO.replace("claude-sonnet-4-5", "lfm3-1.7b"));
        assert_eq!(up.last_body()["model"], "lfm3-1.7b");
    }

    #[test]
    fn messages_errors_are_in_anthropic_form() {
        let (g, up) = start_pair();
        let kind = |r: &Reply| {
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(v["type"], "error", "{}", r.body);
            v["error"]["type"].as_str().unwrap().to_string()
        };
        let r = message(&g, "nope", HELLO);
        assert_eq!((r.status, kind(&r).as_str()), (401, "authentication_error"));
        let r = message(&g, &g.key, "{not json");
        assert_eq!(
            (r.status, kind(&r).as_str()),
            (400, "invalid_request_error")
        );
        let r = message(
            &g,
            &g.key,
            r#"{"messages":[{"role":"user","content":[{"type":"document"}]}]}"#,
        );
        assert_eq!(
            (r.status, kind(&r).as_str()),
            (400, "invalid_request_error")
        );
        assert_eq!(up.calls(), 0);
        up.answers(
            500,
            serde_json::json!({"error": {"message": "out of memory"}}),
        );
        let r = message(&g, &g.key, HELLO);
        assert_eq!(r.status, 500);
        assert_eq!(kind(&r), "api_error");
        assert!(r.body.contains("out of memory"));
    }

    #[test]
    fn messages_stream_as_anthropic_events_as_they_come() {
        let (g, up) = start_pair();
        up.streams(&[
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2}}\n\n",
            "data: [DONE]\n\n",
        ]);
        let t = Instant::now();
        let res = ureq::post(&format!("http://127.0.0.1:{}/v1/messages", g.port))
            .set("Authorization", &format!("Bearer {}", g.key))
            .send_string(&HELLO.replace("\"max_tokens\"", "\"stream\":true,\"max_tokens\""))
            .unwrap();
        assert_eq!(res.content_type(), "text/event-stream");
        assert_eq!(up.last_body()["stream"], true);
        let mut r = std::io::BufReader::new(res.into_reader());
        let mut seen = String::new();
        while !seen.contains("text_delta") {
            assert!(std::io::BufRead::read_line(&mut r, &mut seen).unwrap() > 0);
        }
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "first words after {:?}",
            t.elapsed()
        );
        r.read_to_string(&mut seen).unwrap();
        let order = [
            "event: message_start",
            "event: content_block_start",
            "\"text\":\"Hel\"",
            "\"text\":\"lo\"",
            "event: content_block_stop",
            "\"stop_reason\":\"end_turn\"",
            "event: message_stop",
        ];
        let at: Vec<usize> = order.iter().map(|o| seen.find(o).expect(o)).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{seen}");
    }

    #[cfg(unix)]
    /// The voice server is one per process: speech tests take turns.
    static ONE_VOICE: Mutex<()> = Mutex::new(());

    #[cfg(unix)]
    #[test]
    fn speech_comes_back_as_a_wav_made_by_the_voice() {
        use std::os::unix::fs::PermissionsExt;
        let _turn = ONE_VOICE.lock().unwrap_or_else(|e| e.into_inner());
        let (g, _) = start_pair();
        let d = tempfile::tempdir().unwrap();
        let voices = d.path().join("voices/Kokoro-82M-GGUF");
        std::fs::create_dir_all(&voices).unwrap();
        for (name, size, _) in crate::speak::VOICE_FILES {
            std::fs::File::create(voices.join(name))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
        let tts = d.path().join("llama-tts");
        std::fs::write(
            &tts,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in -m) m=\"$2\"; shift;; -p) t=\"$2\"; shift;; -o) o=\"$2\"; shift;; esac; shift; done\n[ -e \"$m\" ] || exit 1\nprintf 'RIFF%s' \"$t\" > \"$o\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&tts, std::fs::Permissions::from_mode(0o755)).unwrap();
        let url = format!("http://127.0.0.1:{}/v1/audio/speech", g.port);
        let speech = |body: &str| send(ureq::post(&url), Some(&g.key), Some(body));
        assert_eq!(speech(r#"{"model":"speak","input":"Hi"}"#).status, 503);
        {
            let mut r = g.routes.write().unwrap();
            r.tts = tts;
            r.models_dir = d.path().to_path_buf();
        }
        let res = ureq::post(&url)
            .set("Authorization", &format!("Bearer {}", g.key))
            .send_string(r#"{"model":"tts-1","input":"Good morning","voice":"alloy"}"#)
            .unwrap();
        assert_eq!(res.content_type(), "audio/wav");
        assert_eq!(res.into_string().unwrap(), "RIFFGood morning");
        // a chosen voice whose files were deleted gives way to Kokoro
        g.routes.write().unwrap().voice = Some(crate::speak::Voice {
            model: d.path().join("gone.gguf"),
            mmproj: d.path().join("mmproj-gone.gguf"),
            speaker: None,
        });
        assert_eq!(speech(r#"{"input":"Hi"}"#).status, 200);
        assert_eq!(speech(r#"{"model":"speak"}"#).status, 400);
        let long = serde_json::json!({"input": "a".repeat(4097)}).to_string();
        assert_eq!(speech(&long).status, 413);
    }

    #[cfg(unix)]
    #[test]
    fn speech_uses_the_chosen_voice_running_as_a_server_and_a_new_choice_counts_at_once() {
        use std::os::unix::fs::PermissionsExt;
        let _turn = ONE_VOICE.lock().unwrap_or_else(|e| e.into_inner());
        let (g, _) = start_pair();
        let d = tempfile::tempdir().unwrap();
        // a llama-server stand-in that says which voice files and speaker made the sound
        let server = d.path().join("llama-server");
        std::fs::write(
            &server,
            r#"#!/bin/sh
exec python3 -I -c '
import sys, json, http.server
a = sys.argv
port, model, key = int(a[a.index("--port") + 1]), a[a.index("-m") + 1], a[a.index("--api-key") + 1]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s):
        ok = s.path == "/health" or s.headers.get("Authorization") == "Bearer " + key
        s.send_response(200 if ok else 401); s.end_headers(); s.wfile.write(b"ok")
    def do_POST(s):
        v = json.loads(s.rfile.read(int(s.headers["Content-Length"])))
        body = ("RIFF" + model.rsplit("/", 1)[-1] + ":" + str(v.get("voice")) + ":" + v["input"] + ":" + str(v.get("stream_format"))).encode()
        s.send_response(200); s.send_header("Content-Type", "audio/wav"); s.send_header("Content-Length", str(len(body))); s.end_headers(); s.wfile.write(body)
    def log_message(s, *a): pass
http.server.HTTPServer(("127.0.0.1", port), H).serve_forever()
' "$@"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
        let voice = |n: &str, speaker: Option<&str>| {
            let v = crate::speak::Voice {
                model: d.path().join(format!("{n}.gguf")),
                mmproj: d.path().join(format!("mmproj-{n}.gguf")),
                speaker: speaker.map(String::from),
            };
            std::fs::write(&v.model, "").unwrap();
            std::fs::write(&v.mmproj, "").unwrap();
            v
        };
        {
            let mut r = g.routes.write().unwrap();
            r.tts = d.path().join("llama-tts");
            r.voice = Some(voice("pocket-tts-en", Some("alba")));
        }
        let url = format!("http://127.0.0.1:{}/v1/audio/speech", g.port);
        let said = |body: &str| {
            let res = ureq::post(&url)
                .set("Authorization", &format!("Bearer {}", g.key))
                .send_string(body)
                .unwrap();
            assert_eq!(res.content_type(), "audio/wav");
            res.into_string().unwrap()
        };
        assert_eq!(
            said(r#"{"input":"Good morning"}"#),
            "RIFFpocket-tts-en.gguf:alba:Good morning:None"
        );
        assert_eq!(
            said(r#"{"input":"Hi","stream_format":"audio"}"#),
            "RIFFpocket-tts-en.gguf:alba:Hi:audio"
        );
        g.routes.write().unwrap().voice = Some(voice("ZONOS3-Mini-Q8_0", None));
        assert_eq!(
            said(r#"{"input":"Hi"}"#),
            "RIFFZONOS3-Mini-Q8_0.gguf:None:Hi:None"
        );
    }

    #[test]
    fn health_needs_no_key() {
        let (g, _) = start_pair();
        assert_eq!(
            send(
                ureq::get(&format!("http://127.0.0.1:{}/health", g.port)),
                None,
                None
            )
            .status,
            200
        );
    }

    fn browse(g: &Gateway, key: Option<&str>, verb: &str, body: &str) -> Reply {
        send(
            ureq::post(&format!("http://127.0.0.1:{}/wilco/browse/{verb}", g.port)),
            key,
            Some(body),
        )
    }

    /// A hook that says back what it was given.
    fn echo_hook(g: &Gateway) {
        let hook: BrowseHook = Arc::new(|verb, args, caller| Ok(format!("{caller} {verb} {args}")));
        *g.browse.write().unwrap() = Some(hook);
    }

    #[test]
    fn browse_route_needs_the_key() {
        let (g, _) = start_pair();
        echo_hook(&g);
        let body = r#"{"args": {"url": "http://linia.test/"}, "as": "Claude Code"}"#;
        assert_eq!(browse(&g, None, "open", body).status, 401);
        assert_eq!(browse(&g, Some("nope"), "open", body).status, 401);
        let r = browse(&g, Some(&g.key.clone()), "open", body);
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.body, r#"Claude Code open {"url":"http://linia.test/"}"#);
        // a GET is not a call
        let r = send(
            ureq::get(&format!("http://127.0.0.1:{}/wilco/browse/tabs", g.port)),
            Some(&g.key.clone()),
            None,
        );
        assert_eq!(r.status, 404);
        // a hook's refusal comes back as plain text, not as success
        let hook: BrowseHook =
            Arc::new(|_, _, _| Err("A job is running. Wait for it or stop it.".into()));
        *g.browse.write().unwrap() = Some(hook);
        let r = browse(&g, Some(&g.key.clone()), "tabs", "{}");
        assert_eq!(
            (r.status, r.body.as_str()),
            (409, "A job is running. Wait for it or stop it.")
        );
        assert_eq!(format!("{g:?}").matches("browse: true").count(), 1);
    }

    #[test]
    fn no_app_says_browse_needs_the_app() {
        let (g, _) = start_pair();
        let r = browse(&g, Some(&g.key.clone()), "snapshot", "{}");
        assert_eq!(
            (r.status, r.body.as_str()),
            (503, "Browse needs the Wilco app running.")
        );
        assert!(format!("{g:?}").contains("browse: false"));
    }

    #[test]
    fn unknown_verbs_are_refused() {
        let (g, _) = start_pair();
        echo_hook(&g);
        let key = g.key.clone();
        for verb in [
            "evaluate",
            "cookies",
            "approve",
            "go",
            "use_login",
            "",
            "open/x",
        ] {
            let r = browse(&g, Some(&key), verb, "{}");
            assert_eq!(r.status, 404, "{verb}");
            assert_eq!(r.body, format!("wilco browse has no verb \"{verb}\"."));
        }
        assert_eq!(browse(&g, Some(&key), "tabs", "not json").status, 400);
        for verb in BROWSE_VERBS {
            assert_eq!(browse(&g, Some(&key), verb, "{}").status, 200, "{verb}");
        }
    }
    #[test]
    fn keys_are_random_and_marked() {
        let (a, b) = (new_key(), new_key());
        assert!(a.starts_with("wilco-") && a.len() == 38 && a != b);
    }
}
