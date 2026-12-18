//! The tool loop: model turns read into words, thinking and tool calls, and the
//! calls run one at a time behind limits, guards and approvals.
use crate::ask::{self, Piece};
use std::sync::atomic::{AtomicBool, Ordering};

/// One tool call the model asked for; `args` is the raw argument text.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reply {
    pub words: String,
    pub calls: Vec<Call>,
    /// The last `finish_reason` seen.
    pub finish: Option<String>,
    pub speed: ask::Speed,
}

/// Reads a chat stream: Thinking/Words go to `on`; `delta.tool_calls` pieces are
/// joined by `index`. `Done` is not passed on; the loop decides the end.
pub fn collect(
    lines: impl Iterator<Item = std::io::Result<String>>,
    stop: &AtomicBool,
    on: &mut dyn FnMut(Piece),
) -> Result<Reply, String> {
    let mut r = Reply::default();
    let mut calls: Vec<(u64, Call)> = vec![];
    for line in lines {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let line = line.map_err(|_| "The answer was cut off.".to_string())?;
        match ask::parse_sse_line(&line) {
            Some(Piece::Failed(t)) => return Err(t),
            Some(Piece::Done(sp)) => {
                if sp != ask::Speed::default() {
                    r.speed = sp;
                }
            }
            Some(p) => {
                if let Piece::Words(t) = &p {
                    r.words.push_str(t);
                }
                on(p);
            }
            None => {}
        }
        let Some(v) = line
            .strip_prefix("data:")
            .and_then(|d| serde_json::from_str::<serde_json::Value>(d.trim()).ok())
        else {
            continue;
        };
        let choice = &v["choices"][0];
        if let Some(f) = choice["finish_reason"].as_str() {
            r.finish = Some(f.to_string());
        }
        for t in choice["delta"]["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let index = t["index"].as_u64().unwrap_or(0);
            let at = match calls.iter().position(|(i, _)| *i == index) {
                Some(at) => at,
                None => {
                    calls.push((
                        index,
                        Call {
                            id: String::new(),
                            name: String::new(),
                            args: String::new(),
                        },
                    ));
                    calls.len() - 1
                }
            };
            let c = &mut calls[at].1;
            if c.id.is_empty() {
                c.id = t["id"].as_str().unwrap_or("").to_string();
            }
            if c.name.is_empty() {
                c.name = t["function"]["name"].as_str().unwrap_or("").to_string();
            }
            c.args
                .push_str(t["function"]["arguments"].as_str().unwrap_or(""));
        }
    }
    r.calls = calls.into_iter().map(|(_, c)| c).collect();
    Ok(r)
}

// ---- the loop ----

use serde_json::{json, Value};
use std::io::BufRead;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub const MAX_TURNS: usize = 12;
pub const MAX_ACTIONS: usize = 20;
pub const MAX_TIME: Duration = Duration::from_secs(600);
/// Characters in one tool answer.
pub const CAP: usize = 6000;
/// Share of the context past which old tool answers become one line.
pub const SQUEEZE: f64 = 0.75;
/// Bad calls in a row before the turn ends.
pub const MAX_BAD: usize = 3;

pub const SAID_NO: &str = "The person said no to this step.";
pub const CIRCLES: &str = "Stopped: it was going round in circles";
pub const BAD: &str = "The model could not use the tool";
pub const STUCK: &str = "A step would not stop, so the job ended.";
/// What the model is told after writing a tool call as plain words.
const AS_WORDS: &str = "That tool call was written as words. Call the tool instead.";
/// shortcut: only these three markers, add more when the model check finds them.
pub(crate) const MARKUP: [&str; 3] = ["<tool_call>", "<|tool_call>", "<tool_sep>"];

pub fn stopped_after(n: usize) -> String {
    format!("Stopped after {n} steps")
}

pub struct Answer {
    pub text: String,
    /// The one line this answer becomes when the context fills, e.g. "read pages 4 to 6".
    pub short: String,
    /// A PNG the model should see.
    pub picture: Option<Vec<u8>>,
}

pub struct Approval {
    pub what: String,
    pub typed: Option<String>,
    pub note: Option<String>,
    pub picture: Option<Vec<u8>>,
}

pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    /// The whole `tools` entry: `{"type":"function","function":{…}}`.
    fn spec(&self) -> Value;
    fn icon(&self) -> &'static str;
    /// The step's (text, done_text).
    fn says(&self, args: &Value) -> (String, String);
    /// `None`: never asks. An acting tool that gives `None` does not run (see `why_not`).
    fn asks(&self, args: &Value) -> Option<Approval>;
    /// Why an acting step could not be asked about: told to the model and shown on the step.
    fn why_not(&self, _args: &Value) -> String {
        "This step could not be shown to you first, so it did not run.".into()
    }
    /// The person said no to the step it asked about (or it was stopped while it asked).
    fn said_no(&self) {}
    fn limit(&self) -> Duration;
    /// Changes things (counted against `max_actions`).
    fn acts(&self) -> bool;
    /// Must return soon (well under a second) after `stop` is raised, and kill any
    /// child process it started; a tool still running a second later ends the job.
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String>;
}

pub struct Job {
    pub model: String,
    pub system: String,
    pub messages: Vec<Value>,
    pub tools: Vec<Box<dyn Tool>>,
    pub ctx: u32,
    pub max_turns: usize,
    pub max_actions: usize,
    pub max_time: Duration,
}

/// Holds words back from the first `<` while they could still be tool markup.
#[derive(Default)]
struct Held {
    text: String,
    markup: bool,
}

impl Held {
    fn feed(&mut self, t: &str, on: &mut dyn FnMut(Piece)) {
        self.text.push_str(t);
        while !self.markup && !self.text.is_empty() {
            let t = &self.text;
            let cut = match t.find('<') {
                Some(0) if MARKUP.iter().any(|m| t.starts_with(m)) => {
                    self.markup = true;
                    break;
                }
                Some(0) if MARKUP.iter().any(|m| m.starts_with(t.as_str())) => return,
                Some(0) => t[1..].find('<').map_or(t.len(), |j| j + 1),
                Some(i) => i,
                None => t.len(),
            };
            on(Piece::Words(self.text.drain(..cut).collect()));
        }
    }

    /// Lets the rest out unless it was markup; true when it was.
    fn end(self, on: &mut dyn FnMut(Piece)) -> bool {
        if !self.markup && !self.text.is_empty() {
            on(Piece::Words(self.text));
        }
        self.markup
    }
}

/// Runs a job: model turns and tool calls, one at a time, until an answer or a limit.
/// `on` gets exactly one `Done` or `Failed` last; returns the messages after the job.
pub fn run(
    port: u16,
    key: &str,
    job: Job,
    stop: Arc<AtomicBool>,
    answers: mpsc::Receiver<(String, bool)>,
    mut on: impl FnMut(Piece),
) -> Vec<Value> {
    let Job {
        model,
        system,
        mut messages,
        tools,
        ctx,
        max_turns,
        max_actions,
        max_time,
    } = job;
    let tools: Vec<Arc<dyn Tool>> = tools.into_iter().map(Arc::from).collect();
    let specs: Vec<Value> = tools.iter().map(|t| t.spec()).collect();
    let end = Instant::now() + max_time;
    let room = (SQUEEZE * ctx as f64) as usize;
    // (index in messages, short) of every tool answer
    let mut shorts: Vec<(usize, String)> = vec![];
    let (mut turns, mut actions, mut bad) = (0, 0, 0);
    let mut last: Option<(String, Value)> = None;
    let limit = |on: &mut dyn FnMut(Piece), n: usize| {
        on(Piece::StepFailed {
            id: "limit".into(),
            text: stopped_after(n),
            fix: Some("go_on".into()),
        });
        on(Piece::done());
    };
    loop {
        if stop.load(Ordering::SeqCst) {
            on(Piece::done());
            return messages;
        }
        if turns >= max_turns || Instant::now() >= end {
            limit(&mut on, turns);
            return messages;
        }
        let mut b = body(&model, &system, &messages, &specs);
        if tokens(&b) > room {
            squeeze(&mut messages, &shorts);
            b = body(&model, &system, &messages, &specs);
            if tokens(&b) > room {
                on(Piece::Failed(ask::FULL.into()));
                return messages;
            }
        }
        turns += 1;
        let mut held = Held::default();
        // raised at Stop or when the job's time runs out, so a long reply is cut too
        let cut = Arc::new(AtomicBool::new(false));
        let over = Arc::new(AtomicBool::new(false));
        {
            let (cut, over, stop) = (cut.clone(), over.clone(), stop.clone());
            std::thread::spawn(move || {
                while !over.load(Ordering::SeqCst) {
                    if stop.load(Ordering::SeqCst) || Instant::now() >= end {
                        cut.store(true, Ordering::SeqCst);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
        }
        let reply = turn(port, key, &b, &cut, &mut |p| match p {
            Piece::Words(t) => held.feed(&t, &mut on),
            p => on(p),
        });
        over.store(true, Ordering::SeqCst);
        let markup = held.end(&mut on);
        let reply = match reply {
            Ok(r) => r,
            Err(e) => {
                on(Piece::Failed(e));
                return messages;
            }
        };
        let said = if markup { "" } else { reply.words.as_str() };
        // a cut reply may end mid-call: none of its calls run
        if cut.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst) {
            if !said.is_empty() {
                messages.push(json!({"role": "assistant", "content": said}));
            }
            if stop.load(Ordering::SeqCst) {
                on(Piece::done());
            } else {
                limit(&mut on, turns);
            }
            return messages;
        }
        let Some(call) = reply.calls.first() else {
            if !markup {
                messages.push(json!({"role": "assistant", "content": said}));
                on(Piece::Done(reply.speed));
                return messages;
            }
            messages.push(json!({"role": "assistant", "content": ""}));
            messages.push(json!({"role": "user", "content": AS_WORDS}));
            bad += 1;
            if bad >= MAX_BAD {
                on(Piece::Failed(BAD.into()));
                return messages;
            }
            continue;
        };
        if reply.calls.len() > 1 {
            eprintln!(
                "work: the model asked for {} calls; only the first runs",
                reply.calls.len()
            );
        }
        let id = if call.id.is_empty() {
            format!("call{turns}")
        } else {
            call.id.clone()
        };
        // Wilco's own id for the step, so an answer meant for one step never fits another
        let step = format!("step{turns}");
        let args = if call.args.trim().is_empty() {
            Some(json!({}))
        } else {
            serde_json::from_str::<Value>(&call.args)
                .ok()
                .filter(Value::is_object)
        };
        // bad arguments are not echoed back: some chat templates reject them
        let echo = args.as_ref().map_or("{}".into(), Value::to_string);
        messages.push(
            json!({"role": "assistant", "content": said, "tool_calls": [{
                "id": id, "type": "function",
                "function": {"name": call.name, "arguments": echo},
            }]}),
        );
        let tell = |messages: &mut Vec<Value>, text: &str| {
            messages.push(json!({"role": "tool", "tool_call_id": id, "content": text}));
        };
        let found = tools.iter().find(|t| t.name() == call.name).cloned();
        let (tool, args) = match (found, args) {
            (Some(t), Some(a)) => (t, a),
            (t, _) => {
                tell(
                    &mut messages,
                    &match t {
                        None if call.name.is_empty() => "The call named no tool.".into(),
                        None => format!("There is no tool called {}.", call.name),
                        Some(_) => "The arguments were not valid JSON.".into(),
                    },
                );
                bad += 1;
                if bad >= MAX_BAD {
                    on(Piece::Failed(BAD.into()));
                    return messages;
                }
                continue;
            }
        };
        bad = 0;
        let this = Some((call.name.clone(), args.clone()));
        if last == this {
            tell(&mut messages, CIRCLES);
            on(Piece::Failed(CIRCLES.into()));
            return messages;
        }
        last = this;
        if tool.acts() && actions >= max_actions {
            tell(&mut messages, &stopped_after(actions));
            limit(&mut on, actions);
            return messages;
        }
        let (text, done_text) = tool.says(&args);
        on(Piece::Step {
            id: step.clone(),
            tool: tool.icon().into(),
            text,
            done_text,
        });
        let asked = tool.asks(&args);
        // an action is never done unasked
        if tool.acts() && asked.is_none() {
            let why = tool.why_not(&args);
            tell(&mut messages, &why);
            on(Piece::StepFailed {
                id: step,
                text: why,
                fix: None,
            });
            continue;
        }
        if let Some(a) = asked {
            // answers that came before this step asked are not for it
            while answers.try_recv().is_ok() {}
            on(Piece::Approve {
                id: step.clone(),
                what: a.what,
                typed: a.typed,
                note: a.note,
                picture: a.picture.as_deref().map(data_url),
            });
            let yes = wait(&answers, &step, &stop, end);
            if yes != Some(true) {
                tool.said_no();
                tell(&mut messages, SAID_NO);
                let why = if yes.is_some() {
                    "Not done: you said no"
                } else {
                    "Stopped"
                };
                on(Piece::StepFailed {
                    id: step,
                    text: why.into(),
                    fix: None,
                });
                match yes {
                    Some(_) => continue,
                    None if stop.load(Ordering::SeqCst) => on(Piece::done()),
                    None => limit(&mut on, turns),
                }
                return messages;
            }
        }
        if tool.acts() {
            actions += 1;
        }
        if stop.load(Ordering::SeqCst) {
            tell(&mut messages, "Stopped");
            on(Piece::StepFailed {
                id: step,
                text: "Stopped".into(),
                fix: None,
            });
            on(Piece::done());
            return messages;
        }
        match exec(tool, args, &stop) {
            Ok(a) => {
                on(Piece::StepDone {
                    id: step,
                    note: None,
                });
                let mut text = a.text;
                if let Some((at, _)) = text.char_indices().nth(CAP) {
                    text.truncate(at);
                    text.push_str("\ncut here.");
                }
                shorts.push((messages.len(), a.short));
                tell(&mut messages, &text);
                if let Some(png) = a.picture {
                    let url = data_url(&png);
                    messages.push(json!({"role": "user", "content": [
                        {"type": "text", "text": "The picture from that step."},
                        {"type": "image_url", "image_url": {"url": url}},
                    ]}));
                }
            }
            Err((e, stuck)) => {
                tell(&mut messages, &e);
                on(Piece::StepFailed {
                    id: step,
                    text: e,
                    fix: None,
                });
                if stuck {
                    on(Piece::Failed(STUCK.into()));
                    return messages;
                }
                if stop.load(Ordering::SeqCst) {
                    on(Piece::done());
                    return messages;
                }
            }
        }
    }
}

fn data_url(png: &[u8]) -> String {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.encode(png);
    format!("data:image/png;base64,{png}")
}

pub(crate) fn body(model: &str, system: &str, messages: &[Value], specs: &[Value]) -> Value {
    let system = (!system.is_empty()).then(|| json!({"role": "system", "content": system}));
    let msgs: Vec<Value> = system.into_iter().chain(messages.iter().cloned()).collect();
    let mut b =
        json!({"model": model, "stream": true, "parallel_tool_calls": false, "messages": msgs});
    if !specs.is_empty() {
        b["tools"] = json!(specs);
    }
    b
}

/// shortcut: rough count (JSON chars / 4, a picture 1,500), replace with the
/// engine's `/tokenize` if answers get cut.
fn tokens(v: &Value) -> usize {
    fn chars(v: &Value) -> usize {
        match v {
            Value::Object(m) if m.get("type").and_then(Value::as_str) == Some("image_url") => 6000,
            Value::Object(m) => m.iter().map(|(k, v)| k.len() + 4 + chars(v)).sum(),
            Value::Array(a) => a.iter().map(|v| chars(v) + 1).sum(),
            v => v.to_string().len(),
        }
    }
    chars(v) / 4
}

/// Every tool answer but the newest becomes its short line; every picture but the newest goes.
fn squeeze(messages: &mut [Value], shorts: &[(usize, String)]) {
    for (i, short) in shorts.iter().rev().skip(1) {
        messages[*i]["content"] = json!(short);
    }
    let mut seen = false;
    for m in messages.iter_mut().rev() {
        if let Some(parts) = m["content"].as_array_mut() {
            for p in parts.iter_mut().rev() {
                if p["type"] == "image_url" {
                    if seen {
                        *p = json!({"type": "text", "text": "(an older picture)"});
                    }
                    seen = true;
                }
            }
        }
    }
}

/// One model turn over HTTP, read by [`collect`]. The request runs on its own
/// thread so `cut` ends the turn even while the engine is silent; that thread
/// goes at its next line or at the read timeout, dropping the connection.
pub(crate) fn turn(
    port: u16,
    key: &str,
    body: &Value,
    cut: &AtomicBool,
    on: &mut dyn FnMut(Piece),
) -> Result<Reply, String> {
    let (tx, rx) = mpsc::channel::<Result<String, String>>();
    let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
    let (auth, body) = (format!("Bearer {key}"), body.clone());
    std::thread::spawn(move || {
        // the prefill of a picture can take a while, so the read timeout is generous
        let resp = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout_read(Duration::from_secs(120))
            .build()
            .post(&url)
            .set("Authorization", &auth)
            .send_json(body);
        let resp = match resp {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let v: Value = r.into_json().unwrap_or_default();
                let _ = tx.send(Err(ask::engine_error(&v["error"])
                    .unwrap_or(format!("The engine answered with an error ({code})."))));
                return;
            }
            Err(_) => {
                let _ = tx.send(Err("The engine is not running.".into()));
                return;
            }
        };
        for line in std::io::BufReader::new(resp.into_reader()).lines() {
            let line = line.map_err(|_| "The answer was cut off.".to_string());
            let end = line.is_err();
            if tx.send(line).is_err() || end {
                return;
            }
        }
    });
    let mut failed = None;
    let lines = std::iter::from_fn(|| loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(Ok(l)) => return Some(Ok(l)),
            Ok(Err(e)) => {
                failed = Some(e);
                return None;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !cut.load(Ordering::SeqCst) => {}
            Err(_) => return None,
        }
    });
    let reply = collect(lines, cut, on)?;
    failed.map_or(Ok(reply), Err)
}

/// The person's answer for `id`: `None` when stopped or out of time; a closed channel is no.
fn wait(
    answers: &mpsc::Receiver<(String, bool)>,
    id: &str,
    stop: &AtomicBool,
    end: Instant,
) -> Option<bool> {
    while !stop.load(Ordering::SeqCst) && Instant::now() < end {
        match answers.recv_timeout(Duration::from_millis(50)) {
            Ok((got, yes)) if got == id => return Some(yes),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Some(false),
            _ => {}
        }
    }
    None
}

/// Runs the tool on its own thread; a watchdog raises its stop flag at its limit
/// or at Stop. `Err((text, stuck))`: stuck when it was still running a second later.
fn exec(tool: Arc<dyn Tool>, args: Value, stop: &AtomicBool) -> Result<Answer, (String, bool)> {
    let flag = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let until = Instant::now() + tool.limit();
    let secs = tool.limit().as_secs_f64();
    {
        let flag = flag.clone();
        std::thread::spawn(move || {
            let _ = tx.send(tool.run(&args, &flag));
        });
    }
    loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(r) => return r.map_err(|e| (e, false)),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(("The tool stopped without an answer.".into(), false))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let why = if stop.load(Ordering::SeqCst) {
            "Stopped".to_string()
        } else if Instant::now() >= until {
            format!("It took longer than {secs} s.")
        } else {
            continue;
        };
        flag.store(true, Ordering::SeqCst);
        let stuck = matches!(
            rx.recv_timeout(Duration::from_secs(1)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        return Err((why, stuck));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn lines(l: &[&str]) -> impl Iterator<Item = std::io::Result<String>> {
        l.iter()
            .map(|s| Ok(s.to_string()))
            .collect::<Vec<_>>()
            .into_iter()
    }
    pub(crate) fn tc(index: u32, id: &str, name: &str, args: &str) -> String {
        let mut f = serde_json::json!({ "arguments": args });
        if !name.is_empty() {
            f["name"] = name.into();
        }
        let mut t = serde_json::json!({ "index": index, "function": f });
        if !id.is_empty() {
            t["id"] = id.into();
        }
        format!(
            r#"data: {}"#,
            serde_json::json!({"choices":[{"delta":{"tool_calls":[t]}}]})
        )
    }

    #[test]
    fn tool_call_pieces_join_by_index() {
        let l = [
            tc(0, "a", "read_pages", "{\"file\":\"x\","),
            tc(1, "b", "read_pages", "{\"file\":"),
            tc(0, "", "", "\"from\":1}"),
            tc(1, "", "", "\"y\"}"),
            r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#.to_string(),
        ];
        let l: Vec<&str> = l.iter().map(|s| s.as_str()).collect();
        let r = collect(lines(&l), &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(
            r.calls,
            vec![
                Call {
                    id: "a".into(),
                    name: "read_pages".into(),
                    args: "{\"file\":\"x\",\"from\":1}".into()
                },
                Call {
                    id: "b".into(),
                    name: "read_pages".into(),
                    args: "{\"file\":\"y\"}".into()
                },
            ]
        );
        assert_eq!(r.finish.as_deref(), Some("tool_calls"));
    }

    #[test]
    fn words_and_thinking_still_stream() {
        let l = [
            r#"data: {"choices":[{"delta":{"reasoning_content":"hm"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"Hi"}}]}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}],"timings":{"predicted_n":3,"predicted_per_second":2.5}}"#,
            "data: [DONE]",
        ];
        let mut got = vec![];
        let r = collect(lines(&l), &AtomicBool::new(false), &mut |p| got.push(p)).unwrap();
        assert_eq!(
            got,
            vec![Piece::Thinking("hm".into()), Piece::Words("Hi".into())]
        );
        assert_eq!(r.words, "Hi");
        assert_eq!(r.finish.as_deref(), Some("stop"));
        assert_eq!(
            r.speed,
            ask::Speed {
                tokens: Some(3),
                per_second: Some(2.5)
            }
        );
    }

    #[test]
    fn engine_error_mid_stream_is_err() {
        let l = [
            r#"data: {"choices":[{"delta":{"content":"Hi"}}]}"#,
            r#"error: {"message":"Model crashed","type":"server_error"}"#,
        ];
        let e = collect(lines(&l), &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert_eq!(e, "The model stopped: Model crashed");
    }

    #[test]
    fn stop_ends_collect() {
        let l = [
            r#"data: {"choices":[{"delta":{"content":"a"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"b"}}]}"#,
        ];
        let stop = AtomicBool::new(false);
        let mut n = 0;
        let r = collect(lines(&l), &stop, &mut |_| {
            n += 1;
            stop.store(true, Ordering::SeqCst);
        })
        .unwrap();
        assert_eq!((n, r.words.as_str()), (1, "a"));
    }

    // ---- the loop, against a scripted engine ----

    use serde_json::{json, Value};
    use std::io::{Read, Write};
    use std::sync::atomic::AtomicUsize;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    pub(crate) type Seen = Arc<Mutex<Vec<Value>>>;

    /// A gateway that answers request n with `replies[n]` (SSE body), then "done".
    pub(crate) fn engine(replies: Vec<String>) -> (u16, Seen) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen: Seen = Default::default();
        let s2 = seen.clone();
        std::thread::spawn(move || {
            let mut replies = replies.into_iter();
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                s2.lock().unwrap().push(request(&mut s));
                let r = replies.next().unwrap_or_else(|| say("done"));
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                // "\0" in a reply is a one-second pause
                for (i, part) in r.split('\0').enumerate() {
                    if i > 0 {
                        std::thread::sleep(Duration::from_secs(1));
                    }
                    if s.write_all(part.as_bytes())
                        .and_then(|_| s.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            }
        });
        (port, seen)
    }
    fn request(s: &mut std::net::TcpStream) -> Value {
        let (mut buf, mut b) = (vec![], [0u8; 65536]);
        loop {
            let n = s.read(&mut b).unwrap();
            assert!(n > 0, "request cut off");
            buf.extend_from_slice(&b[..n]);
            let Some(h) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&buf[..h]).to_lowercase();
            let len: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map_or(0, |v| v.trim().parse().unwrap());
            if buf.len() >= h + 4 + len {
                return serde_json::from_slice(&buf[h + 4..h + 4 + len]).unwrap();
            }
        }
    }
    pub(crate) fn chunks(words: &[&str]) -> String {
        let mut s: String = words
            .iter()
            .map(|w| format!("data: {}\n\n", json!({"choices":[{"delta":{"content":w}}]})))
            .collect();
        s.push_str("data: [DONE]\n\n");
        s
    }
    pub(crate) fn say(t: &str) -> String {
        chunks(&[t])
    }
    pub(crate) fn calls(id: &str, name: &str, args: &str) -> String {
        format!(
            "{}\n\ndata: {}\n\ndata: [DONE]\n\n",
            tc(0, id, name, args),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})
        )
    }

    struct T {
        name: &'static str,
        ask: bool,
        acts: bool,
        limit: Duration,
        sleep: Duration,
        /// ignores its stop flag
        deaf: bool,
        out: Result<String, String>,
        runs: Arc<AtomicUsize>,
        noes: Arc<AtomicUsize>,
    }
    impl Tool for T {
        fn name(&self) -> &'static str {
            self.name
        }
        fn spec(&self) -> Value {
            json!({"type":"function","function":{"name":self.name,"parameters":{"type":"object"}}})
        }
        fn icon(&self) -> &'static str {
            "check"
        }
        fn says(&self, _: &Value) -> (String, String) {
            (format!("Doing {}", self.name), format!("Did {}", self.name))
        }
        fn asks(&self, _: &Value) -> Option<Approval> {
            self.ask.then(|| Approval {
                what: "Press the button".into(),
                typed: None,
                note: None,
                picture: None,
            })
        }
        fn limit(&self) -> Duration {
            self.limit
        }
        fn acts(&self) -> bool {
            self.acts
        }
        fn why_not(&self, _: &Value) -> String {
            "No reason here".into()
        }
        fn said_no(&self) {
            self.noes.fetch_add(1, Ordering::SeqCst);
        }
        fn run(&self, _: &Value, stop: &AtomicBool) -> Result<Answer, String> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            let t = Instant::now();
            while t.elapsed() < self.sleep && (self.deaf || !stop.load(Ordering::SeqCst)) {
                std::thread::sleep(Duration::from_millis(10));
            }
            self.out.clone().map(|text| Answer {
                text,
                short: "read pages".into(),
                picture: None,
            })
        }
    }
    fn clock() -> T {
        T {
            name: "what_time_is_it",
            ask: false,
            acts: false,
            limit: Duration::from_secs(5),
            sleep: Duration::ZERO,
            deaf: false,
            out: Ok("09:00".into()),
            runs: Default::default(),
            noes: Default::default(),
        }
    }
    fn press() -> T {
        T {
            name: "press",
            ask: true,
            acts: true,
            out: Ok("pressed".into()),
            ..clock()
        }
    }
    fn job(tools: Vec<T>) -> Job {
        Job {
            model: "work".into(),
            system: String::new(),
            messages: vec![json!({"role":"user","content":"hi"})],
            tools: tools
                .into_iter()
                .map(|t| Box::new(t) as Box<dyn Tool>)
                .collect(),
            ctx: 100_000,
            max_turns: MAX_TURNS,
            max_actions: MAX_ACTIONS,
            max_time: MAX_TIME,
        }
    }
    fn go(port: u16, job: Job) -> (Vec<Piece>, Vec<Value>) {
        let (_tx, rx) = mpsc::channel();
        go_with(port, job, Default::default(), rx)
    }
    fn go_with(
        port: u16,
        job: Job,
        stop: Arc<AtomicBool>,
        answers: mpsc::Receiver<(String, bool)>,
    ) -> (Vec<Piece>, Vec<Value>) {
        let mut got = vec![];
        let msgs = run(port, "k", job, stop, answers, |p| got.push(p));
        let ends = got
            .iter()
            .filter(|p| matches!(p, Piece::Done(_) | Piece::Failed(_)))
            .count();
        assert_eq!(ends, 1, "exactly one end: {got:?}");
        assert!(matches!(
            got.last(),
            Some(Piece::Done(_) | Piece::Failed(_))
        ));
        (got, msgs)
    }
    /// Answers each approval, in order, as it is asked.
    fn go_answering(port: u16, job: Job, mut yes: Vec<bool>) -> (Vec<Piece>, Vec<Value>) {
        yes.reverse();
        let (tx, rx) = mpsc::channel();
        let mut got = vec![];
        let msgs = run(port, "k", job, Default::default(), rx, |p| {
            if let Piece::Approve { id, .. } = &p {
                tx.send((id.clone(), yes.pop().unwrap())).unwrap();
            }
            got.push(p)
        });
        (got, msgs)
    }
    fn words(got: &[Piece]) -> String {
        got.iter()
            .filter_map(|p| match p {
                Piece::Words(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }
    fn tool_msgs(req: &Value) -> Vec<String> {
        req["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "tool")
            .map(|m| m["content"].as_str().unwrap().to_string())
            .collect()
    }
    fn failed(id: &str, text: &str) -> Piece {
        Piece::StepFailed {
            id: id.into(),
            text: text.into(),
            fix: None,
        }
    }
    fn limit(n: usize) -> Piece {
        Piece::StepFailed {
            id: "limit".into(),
            text: stopped_after(n),
            fix: Some("go_on".into()),
        }
    }

    #[test]
    fn a_reply_without_calls_is_the_answer() {
        let (port, seen) = engine(vec![chunks(&["It is ", "nine."])]);
        let (got, msgs) = go(port, job(vec![]));
        assert_eq!(
            got,
            vec![
                Piece::Words("It is ".into()),
                Piece::Words("nine.".into()),
                Piece::done()
            ]
        );
        let req = &seen.lock().unwrap()[0];
        assert_eq!(req["model"], "work");
        assert_eq!(req["stream"], true);
        assert!(req.get("tools").is_none(), "no tools key without tools");
        assert_eq!(
            msgs.last().unwrap(),
            &json!({"role":"assistant","content":"It is nine."})
        );
    }

    #[test]
    fn one_call_then_the_answer() {
        let (port, seen) = engine(vec![
            calls("c1", "what_time_is_it", "{}"),
            say("It is nine."),
        ]);
        let (got, _) = go(port, job(vec![clock()]));
        assert_eq!(
            got,
            vec![
                Piece::Step {
                    id: "step1".into(),
                    tool: "check".into(),
                    text: "Doing what_time_is_it".into(),
                    done_text: "Did what_time_is_it".into()
                },
                Piece::StepDone {
                    id: "step1".into(),
                    note: None
                },
                Piece::Words("It is nine.".into()),
                Piece::done()
            ]
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0]["parallel_tool_calls"], false);
        assert_eq!(seen[0]["tools"][0]["function"]["name"], "what_time_is_it");
        let m = seen[1]["messages"].as_array().unwrap();
        assert_eq!(m[1]["role"], "assistant");
        assert_eq!(m[1]["tool_calls"][0]["id"], "c1");
        assert_eq!(m[1]["tool_calls"][0]["function"]["name"], "what_time_is_it");
        assert_eq!(
            m[2],
            json!({"role":"tool","tool_call_id":"c1","content":"09:00"})
        );
    }

    #[test]
    fn three_bad_calls_end_the_turn() {
        let (port, seen) = engine(vec![
            calls("c1", "nope", "{}"),
            calls("c2", "what_time_is_it", "[1]"),
            calls("c3", "", "{}"),
        ]);
        let c = clock();
        let runs = c.runs.clone();
        let (got, _) = go(port, job(vec![c]));
        assert_eq!(got, vec![Piece::Failed(BAD.into())]);
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(
            tool_msgs(&seen[2]),
            vec![
                "There is no tool called nope.",
                "The arguments were not valid JSON."
            ]
        );
        let m = seen[2]["messages"].as_array().unwrap();
        assert_eq!(
            m[3]["tool_calls"][0]["function"]["arguments"], "{}",
            "bad arguments are not echoed back"
        );
    }

    #[test]
    fn raw_markup_is_a_bad_call_and_never_shown() {
        let (port, seen) = engine(vec![
            chunks(&["<tool", "_call>{\"name\":\"what_time_is_it\"}</tool_call>"]),
            chunks(&["Let me see. ", "<|tool_call>call:what_time_is_it{}"]),
            chunks(&["<tool_sep>"]),
        ]);
        let c = clock();
        let runs = c.runs.clone();
        let (got, _) = go(port, job(vec![c]));
        assert_eq!(words(&got), "Let me see. ");
        assert_eq!(got.last(), Some(&Piece::Failed(BAD.into())));
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        for req in seen.iter() {
            let req = req.to_string();
            assert!(
                !req.contains("tool_call>") && !req.contains("tool_sep"),
                "{req}"
            );
        }
        assert_eq!(seen[1]["messages"][1]["content"], "");
    }

    #[test]
    fn angle_brackets_in_a_plain_answer_still_show() {
        let (port, _) = engine(vec![chunks(&["a < b", " and <i", ">x</i>", " <tool"])]);
        let (got, _) = go(port, job(vec![clock()]));
        assert_eq!(words(&got), "a < b and <i>x</i> <tool");
        assert_eq!(got.last(), Some(&Piece::done()));
    }

    #[test]
    fn the_same_call_twice_is_going_in_circles() {
        let (port, _) = engine(vec![
            calls("c1", "what_time_is_it", "{\"a\":1}"),
            calls("c2", "what_time_is_it", "{ \"a\": 1 }"),
        ]);
        let c = clock();
        let runs = c.runs.clone();
        let (got, _) = go(port, job(vec![c]));
        assert_eq!(got.last(), Some(&Piece::Failed(CIRCLES.into())));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn twelve_turns_stop_with_go_on() {
        let replies = (0..20)
            .map(|i| {
                calls(
                    &format!("c{i}"),
                    "what_time_is_it",
                    &format!("{{\"n\":{i}}}"),
                )
            })
            .collect();
        let (port, seen) = engine(replies);
        let (got, msgs) = go(port, job(vec![clock()]));
        assert_eq!(seen.lock().unwrap().len(), 12);
        assert_eq!(got[got.len() - 2..], [limit(12), Piece::done()]);
        assert_eq!(msgs.last().unwrap()["role"], "tool", "history stays whole");
    }

    #[test]
    fn twenty_actions_stop_the_computer() {
        let replies = (0..25)
            .map(|i| calls(&format!("c{i}"), "press", &format!("{{\"n\":{i}}}")))
            .collect();
        let (port, _) = engine(replies);
        let p = press();
        let runs = p.runs.clone();
        let mut j = job(vec![p]);
        j.max_turns = 30;
        let (got, _) = go_answering(port, j, vec![true; 25]);
        assert_eq!(runs.load(Ordering::SeqCst), 20);
        assert_eq!(got[got.len() - 2..], [limit(20), Piece::done()]);
    }

    #[test]
    fn a_slow_tool_fails_in_plain_words_and_the_model_is_told() {
        let (port, seen) = engine(vec![calls("c1", "what_time_is_it", "{}"), say("ok")]);
        let mut c = clock();
        c.limit = Duration::from_millis(200);
        c.sleep = Duration::from_secs(2);
        let t = Instant::now();
        let (got, _) = go(port, job(vec![c]));
        assert!(t.elapsed() < Duration::from_millis(1500));
        let said = "It took longer than 0.2 s.";
        assert!(got.contains(&failed("step1", said)), "{got:?}");
        assert_eq!(got.last(), Some(&Piece::done()));
        assert_eq!(tool_msgs(&seen.lock().unwrap()[1]), vec![said]);
    }

    #[test]
    fn approval_yes_runs_no_tells_the_model() {
        let (port, seen) = engine(vec![
            calls("c1", "press", "{\"n\":1}"),
            calls("c2", "press", "{\"n\":2}"),
            say("ok"),
        ]);
        let p = press();
        let (runs, noes) = (p.runs.clone(), p.noes.clone());
        let (got, _) = go_answering(port, job(vec![p]), vec![true, false]);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(noes.load(Ordering::SeqCst), 1, "the tool hears the no");
        assert!(got.contains(&Piece::Approve {
            id: "step1".into(),
            what: "Press the button".into(),
            typed: None,
            note: None,
            picture: None
        }));
        assert!(got.contains(&failed("step2", "Not done: you said no")));
        assert_eq!(
            tool_msgs(&seen.lock().unwrap()[2]),
            vec!["pressed", SAID_NO]
        );
    }

    #[test]
    fn an_acting_step_that_cannot_ask_never_runs() {
        let (port, seen) = engine(vec![calls("c1", "press", "{}"), say("ok")]);
        let p = T {
            ask: false,
            ..press()
        };
        let runs = p.runs.clone();
        let (got, _) = go(port, job(vec![p]));
        assert_eq!(runs.load(Ordering::SeqCst), 0, "never ran unasked");
        assert!(got.contains(&failed("step1", "No reason here")), "{got:?}");
        assert_eq!(tool_msgs(&seen.lock().unwrap()[1]), vec!["No reason here"]);
    }

    #[test]
    fn a_stale_yes_never_approves_a_later_step() {
        // the model uses the same call id twice; the person's yes is sent twice
        let (port, _) = engine(vec![
            calls("c1", "press", "{\"n\":1}"),
            calls("c1", "press", "{\"n\":2}"),
        ]);
        let p = press();
        let runs = p.runs.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (flag, mut got) = (stop.clone(), vec![]);
        run(port, "k", job(vec![p]), stop, rx, |p| {
            match &p {
                Piece::Approve { id, .. } if id == "step1" => {
                    for a in [(id.clone(), true), (id.clone(), true), ("c1".into(), true)] {
                        tx.send(a).unwrap();
                    }
                }
                Piece::Approve { .. } => {
                    let flag = flag.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(300));
                        flag.store(true, Ordering::SeqCst);
                    });
                }
                _ => {}
            }
            got.push(p)
        });
        assert_eq!(runs.load(Ordering::SeqCst), 1, "{got:?}");
        assert!(got.contains(&failed("step2", "Stopped")), "{got:?}");
    }

    #[test]
    fn stop_during_approval_counts_as_no_and_ends() {
        let (port, seen) = engine(vec![calls("c1", "press", "{}")]);
        let p = press();
        let runs = p.runs.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (_tx, rx) = mpsc::channel();
        let flag = stop.clone();
        let mut got = vec![];
        let msgs = run(port, "k", job(vec![p]), stop, rx, |p| {
            if matches!(p, Piece::Approve { .. }) {
                flag.store(true, Ordering::SeqCst);
            }
            got.push(p)
        });
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        assert_eq!(
            got[got.len() - 2..],
            [failed("step1", "Stopped"), Piece::done()]
        );
        assert_eq!(msgs.last().unwrap()["content"], SAID_NO);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn after_stop_no_call_from_that_reply_runs() {
        // the call is whole before Stop; it still must not run
        let reply = format!(
            "{}\n\ndata: {}\n\ndata: [DONE]\n\n",
            tc(0, "c1", "what_time_is_it", "{}"),
            json!({"choices":[{"delta":{"reasoning_content":"hm"}}]})
        );
        let (port, _) = engine(vec![reply]);
        let c = clock();
        let runs = c.runs.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (_tx, rx) = mpsc::channel();
        let flag = stop.clone();
        let mut got = vec![];
        run(port, "k", job(vec![c]), stop, rx, |p| {
            if matches!(p, Piece::Thinking(_)) {
                flag.store(true, Ordering::SeqCst);
            }
            got.push(p)
        });
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        assert_eq!(got, vec![Piece::Thinking("hm".into()), Piece::done()]);
    }

    #[test]
    fn old_tool_answers_squeeze_when_context_fills() {
        let replies = (0..3)
            .map(|i| {
                calls(
                    &format!("c{i}"),
                    "what_time_is_it",
                    &format!("{{\"n\":{i}}}"),
                )
            })
            .collect();
        let (port, seen) = engine(replies);
        let mut c = clock();
        c.out = Ok("x".repeat(2000));
        let mut j = job(vec![c]);
        j.ctx = 2000;
        let (got, _) = go(port, j);
        assert_eq!(got.last(), Some(&Piece::done()));
        let seen = seen.lock().unwrap();
        let x = "x".repeat(2000);
        assert_eq!(tool_msgs(&seen[2]), vec![x.clone(), x.clone()]);
        assert_eq!(tool_msgs(&seen[3]), vec!["read pages", "read pages", &x]);
    }

    #[test]
    fn still_too_long_is_full() {
        let (port, seen) = engine(vec![]);
        let mut j = job(vec![clock()]);
        j.messages = vec![json!({"role":"user","content":"y".repeat(10_000)})];
        j.ctx = 1000;
        let (got, _) = go(port, j);
        assert_eq!(got, vec![Piece::Failed(ask::FULL.into())]);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_tool_error_goes_back_to_the_model() {
        let (port, seen) = engine(vec![calls("c1", "what_time_is_it", "{}"), say("ok")]);
        let mut c = clock();
        c.out = Err("The file is gone.".into());
        let (got, _) = go(port, job(vec![c]));
        assert!(got.contains(&failed("step1", "The file is gone.")));
        assert_eq!(got.last(), Some(&Piece::done()));
        assert_eq!(
            tool_msgs(&seen.lock().unwrap()[1]),
            vec!["The file is gone."]
        );
    }

    #[test]
    fn long_answers_are_cut_at_the_cap() {
        let (port, seen) = engine(vec![calls("c1", "what_time_is_it", "{}"), say("ok")]);
        let mut c = clock();
        c.out = Ok("é".repeat(CAP + 10));
        go(port, job(vec![c]));
        let t = &tool_msgs(&seen.lock().unwrap()[1])[0];
        assert_eq!(t, &format!("{}\ncut here.", "é".repeat(CAP)));
    }

    #[test]
    fn the_job_time_limit_holds_while_the_model_writes() {
        let slow = format!(
            "{}\0\0{}",
            chunks(&["a"]).replace("data: [DONE]\n\n", ""),
            say("b")
        );
        let (port, _) = engine(vec![slow]);
        let mut j = job(vec![clock()]);
        j.max_time = Duration::from_millis(300);
        let t = Instant::now();
        let (got, _) = go(port, j);
        assert!(
            t.elapsed() < Duration::from_millis(900),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(words(&got), "a");
        assert_eq!(got[got.len() - 2..], [limit(1), Piece::done()]);
    }

    #[test]
    fn a_tool_that_will_not_stop_ends_the_job() {
        let (port, seen) = engine(vec![calls("c1", "what_time_is_it", "{}"), say("ok")]);
        let mut c = clock();
        c.limit = Duration::from_millis(200);
        c.sleep = Duration::from_secs(4);
        c.deaf = true;
        let t = Instant::now();
        let (got, _) = go(port, job(vec![c]));
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert_eq!(got.last(), Some(&Piece::Failed(STUCK.into())));
        assert_eq!(seen.lock().unwrap().len(), 1, "no turn after it");
    }

    #[test]
    fn stop_at_the_step_starts_nothing() {
        let (port, _) = engine(vec![calls("c1", "what_time_is_it", "{}")]);
        let c = clock();
        let runs = c.runs.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (_tx, rx) = mpsc::channel();
        let flag = stop.clone();
        let mut got = vec![];
        run(port, "k", job(vec![c]), stop, rx, |p| {
            if matches!(p, Piece::Step { .. }) {
                flag.store(true, Ordering::SeqCst);
            }
            got.push(p)
        });
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        assert_eq!(
            got[got.len() - 2..],
            [failed("step1", "Stopped"), Piece::done()]
        );
    }
}
