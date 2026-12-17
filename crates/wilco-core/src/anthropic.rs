//! The Anthropic Messages API on top of the engine's OpenAI chat, so tools
//! that use `ANTHROPIC_BASE_URL` can talk to the local models.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};

pub fn error(kind: &str, message: &str) -> Value {
    json!({"type": "error", "error": {"type": kind, "message": message}})
}

/// The text of a string or of a list of blocks (images and the like left out).
fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// An Anthropic request as an OpenAI chat request; `model` is left as asked.
pub fn to_openai(req: &Value) -> Result<Value, String> {
    let mut messages = vec![];
    if !req["system"].is_null() {
        messages.push(json!({"role": "system", "content": text_of(&req["system"])}));
    }
    let asked = req["messages"]
        .as_array()
        .ok_or("The request needs a list of messages.")?;
    for m in asked {
        let role = m["role"].as_str().unwrap_or("user");
        let Some(blocks) = m["content"].as_array() else {
            messages.push(json!({"role": role, "content": text_of(&m["content"])}));
            continue;
        };
        let (mut parts, mut calls) = (vec![], vec![]);
        for b in blocks {
            match b["type"].as_str().unwrap_or("") {
                "text" => parts.push(json!({"type": "text", "text": b["text"]})),
                "image" => {
                    let s = &b["source"];
                    let url = match s["type"].as_str() {
                        Some("base64") => format!(
                            "data:{};base64,{}",
                            s["media_type"].as_str().unwrap_or("image/png"),
                            s["data"].as_str().unwrap_or("")
                        ),
                        Some("url") => s["url"].as_str().unwrap_or("").to_string(),
                        _ => return Err("Send pictures as base64 or as a link.".into()),
                    };
                    parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
                }
                "tool_use" => calls.push(json!({"id": b["id"], "type": "function",
                    "function": {"name": b["name"], "arguments": b["input"].to_string()}})),
                // OpenAI wants a tool's answer as its own message, right after the call
                "tool_result" => messages.push(json!({"role": "tool",
                    "tool_call_id": b["tool_use_id"], "content": text_of(&b["content"])})),
                "thinking" | "redacted_thinking" => {}
                other => {
                    return Err(format!(
                        "Content of type \"{other}\" is not supported here."
                    ))
                }
            }
        }
        if parts.is_empty() && calls.is_empty() {
            continue;
        }
        let content = if parts.is_empty() {
            Value::Null
        } else if parts.iter().all(|p| p["type"] == "text") {
            json!(text_of(&json!(parts)))
        } else {
            json!(parts)
        };
        let mut msg = json!({"role": role, "content": content});
        if !calls.is_empty() {
            msg["tool_calls"] = json!(calls);
        }
        messages.push(msg);
    }
    let mut out = json!({"model": req["model"], "messages": messages});
    for (from, to) in [
        ("max_tokens", "max_tokens"),
        ("temperature", "temperature"),
        ("top_p", "top_p"),
        ("top_k", "top_k"),
        ("stop_sequences", "stop"),
        ("stream", "stream"),
    ] {
        if !req[from].is_null() {
            out[to] = req[from].clone();
        }
    }
    if req["stream"] == true {
        out["stream_options"] = json!({"include_usage": true});
    }
    if let Some(tools) = req["tools"].as_array() {
        out["tools"] = tools
            .iter()
            .map(|t| {
                let schema = match &t["input_schema"] {
                    Value::Null => json!({"type": "object"}),
                    s => s.clone(),
                };
                json!({"type": "function", "function": {"name": t["name"],
                    "description": t["description"].as_str().unwrap_or(""), "parameters": schema}})
            })
            .collect();
    }
    match req["tool_choice"]["type"].as_str() {
        Some("any") => out["tool_choice"] = json!("required"),
        Some("none") => out["tool_choice"] = json!("none"),
        Some("tool") => {
            out["tool_choice"] =
                json!({"type": "function", "function": {"name": req["tool_choice"]["name"]}})
        }
        _ => {}
    }
    Ok(out)
}

/// shortcut: the engine says "stop" for a stop sequence too, so it is reported
/// as end_turn; tell them apart if llama-server ever says which.
fn stop_reason(finish: Option<&str>) -> &'static str {
    match finish {
        Some("length") => "max_tokens",
        Some("tool_calls") => "tool_use",
        _ => "end_turn",
    }
}

fn message_id() -> String {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).expect("the system random source failed");
    format!(
        "msg_{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    )
}

fn usage(u: &Value) -> Value {
    json!({"input_tokens": u["prompt_tokens"].as_u64().unwrap_or(0),
        "output_tokens": u["completion_tokens"].as_u64().unwrap_or(0)})
}

/// An OpenAI chat answer as an Anthropic message.
pub fn from_openai(res: &Value, model: &str) -> Value {
    let choice = &res["choices"][0];
    let msg = &choice["message"];
    let mut content = vec![];
    if let Some(t) = msg["content"].as_str().filter(|t| !t.is_empty()) {
        content.push(json!({"type": "text", "text": t}));
    }
    for c in msg["tool_calls"].as_array().into_iter().flatten() {
        let args = c["function"]["arguments"].as_str().unwrap_or("{}");
        content.push(
            json!({"type": "tool_use", "id": c["id"], "name": c["function"]["name"],
            "input": serde_json::from_str::<Value>(args).unwrap_or(json!({}))}),
        );
    }
    json!({"id": message_id(), "type": "message", "role": "assistant", "model": model,
        "content": content, "stop_reason": stop_reason(choice["finish_reason"].as_str()),
        "stop_sequence": null, "usage": usage(&res["usage"])})
}

#[derive(PartialEq)]
enum Block {
    Text,
    /// A tool call, by its index in the OpenAI stream.
    Tool(u64),
}

struct Events<R> {
    up: R,
    out: Vec<u8>,
    at: usize,
    open: Option<Block>,
    /// Index of the next block.
    next: usize,
    finish: Option<String>,
    usage: Value,
    done: bool,
}

/// The engine's OpenAI event stream as Anthropic's, each event sent on as
/// soon as the piece behind it arrives.
pub fn events(upstream: impl Read, model: &str) -> impl Read {
    let mut e = Events {
        up: BufReader::new(upstream),
        out: vec![],
        at: 0,
        open: None,
        next: 0,
        finish: None,
        usage: Value::Null,
        done: false,
    };
    e.emit(
        "message_start",
        json!({"type": "message_start", "message": {
        "id": message_id(), "type": "message", "role": "assistant", "model": model,
        "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": {"input_tokens": 0, "output_tokens": 0}}}),
    );
    e
}

impl<R: BufRead> Events<R> {
    fn emit(&mut self, event: &str, data: Value) {
        self.out
            .extend_from_slice(format!("event: {event}\ndata: {data}\n\n").as_bytes());
    }

    fn close(&mut self) {
        if self.open.take().is_some() {
            let index = self.next - 1;
            self.emit(
                "content_block_stop",
                json!({"type": "content_block_stop", "index": index}),
            );
        }
    }

    fn start(&mut self, block: Block, content: Value) {
        self.close();
        self.open = Some(block);
        let index = self.next;
        self.next += 1;
        self.emit(
            "content_block_start",
            json!({"type": "content_block_start", "index": index, "content_block": content}),
        );
    }

    fn delta(&mut self, delta: Value) {
        let index = self.next - 1;
        self.emit(
            "content_block_delta",
            json!({"type": "content_block_delta", "index": index, "delta": delta}),
        );
    }

    fn chunk(&mut self, v: &Value) {
        if !v["error"].is_null() {
            let msg = v["error"]["message"]
                .as_str()
                .unwrap_or("The engine failed.");
            self.emit("error", error("api_error", msg));
            self.done = true;
            return;
        }
        if v["usage"].is_object() {
            self.usage = usage(&v["usage"]);
        }
        let choice = &v["choices"][0];
        if let Some(t) = choice["delta"]["content"]
            .as_str()
            .filter(|t| !t.is_empty())
        {
            if self.open != Some(Block::Text) {
                self.start(Block::Text, json!({"type": "text", "text": ""}));
            }
            self.delta(json!({"type": "text_delta", "text": t}));
        }
        for c in choice["delta"]["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let i = c["index"].as_u64().unwrap_or(0);
            if self.open != Some(Block::Tool(i)) {
                self.start(
                    Block::Tool(i),
                    json!({"type": "tool_use", "id": c["id"],
                    "name": c["function"]["name"], "input": {}}),
                );
            }
            if let Some(a) = c["function"]["arguments"]
                .as_str()
                .filter(|a| !a.is_empty())
            {
                self.delta(json!({"type": "input_json_delta", "partial_json": a}));
            }
        }
        if let Some(f) = choice["finish_reason"].as_str() {
            self.finish = Some(f.to_string());
        }
    }

    fn end(&mut self) {
        self.close();
        let mut usage = self.usage.clone();
        if usage.is_null() {
            usage = json!({"input_tokens": 0, "output_tokens": 0});
        }
        let reason = stop_reason(self.finish.as_deref());
        self.emit(
            "message_delta",
            json!({"type": "message_delta",
            "delta": {"stop_reason": reason, "stop_sequence": null}, "usage": usage}),
        );
        self.emit("message_stop", json!({"type": "message_stop"}));
        self.done = true;
    }
}

impl<R: BufRead> Read for Events<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.out.len() {
            self.out.clear();
            self.at = 0;
            if self.done {
                return Ok(0);
            }
            let mut line = String::new();
            if self.up.read_line(&mut line)? == 0 {
                self.end();
                continue;
            }
            match line.trim().strip_prefix("data:").map(str::trim) {
                Some("[DONE]") => self.end(),
                Some(d) => {
                    if let Ok(v) = serde_json::from_str::<Value>(d) {
                        self.chunk(&v);
                    }
                }
                None => {}
            }
        }
        let n = buf.len().min(self.out.len() - self.at);
        buf[..n].copy_from_slice(&self.out[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_text_and_pictures_become_openai_messages() {
        let req = json!({
            "model": "claude-x", "max_tokens": 50, "temperature": 0.2, "top_p": 0.9,
            "stop_sequences": ["END"], "stream": true,
            "system": [{"type": "text", "text": "Be brief."}, {"type": "text", "text": "Be kind."}],
            "messages": [
                {"role": "user", "content": "Hi"},
                {"role": "assistant", "content": [{"type": "thinking", "thinking": "hm"}, {"type": "text", "text": "Hello"}]},
                {"role": "user", "content": [
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}},
                    {"type": "text", "text": "What is this?"}
                ]}
            ]
        });
        let o = to_openai(&req).unwrap();
        assert_eq!(o["model"], "claude-x");
        assert_eq!(o["max_tokens"], 50);
        assert_eq!(o["temperature"], 0.2);
        assert_eq!(o["top_p"], 0.9);
        assert_eq!(o["stop"], json!(["END"]));
        assert_eq!(o["stream"], true);
        assert_eq!(o["stream_options"]["include_usage"], true);
        let m = &o["messages"];
        assert_eq!(
            m[0],
            json!({"role": "system", "content": "Be brief.\nBe kind."})
        );
        assert_eq!(m[1], json!({"role": "user", "content": "Hi"}));
        assert_eq!(m[2], json!({"role": "assistant", "content": "Hello"}));
        assert_eq!(
            m[3]["content"][0],
            json!({"type": "image_url", "image_url": {"url": "data:image/png;base64,QUJD"}})
        );
        assert_eq!(
            m[3]["content"][1],
            json!({"type": "text", "text": "What is this?"})
        );
    }

    #[test]
    fn tools_and_their_results_become_openai_tools() {
        let req = json!({
            "model": "talk", "max_tokens": 50,
            "tools": [{"name": "weather", "description": "Weather now", "input_schema": {"type": "object"}}],
            "tool_choice": {"type": "any"},
            "messages": [
                {"role": "user", "content": "Weather in Oslo?"},
                {"role": "assistant", "content": [
                    {"type": "text", "text": "Looking."},
                    {"type": "tool_use", "id": "t1", "name": "weather", "input": {"city": "Oslo"}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "-3 C"}]},
                    {"type": "text", "text": "Thanks"}
                ]}
            ]
        });
        let o = to_openai(&req).unwrap();
        assert_eq!(
            o["tools"][0],
            json!({"type": "function", "function": {"name": "weather", "description": "Weather now", "parameters": {"type": "object"}}})
        );
        assert_eq!(o["tool_choice"], "required");
        let m = &o["messages"];
        assert_eq!(m[1]["content"], "Looking.");
        assert_eq!(m[1]["tool_calls"][0]["id"], "t1");
        assert_eq!(m[1]["tool_calls"][0]["function"]["name"], "weather");
        let args: Value = serde_json::from_str(
            m[1]["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(args, json!({"city": "Oslo"}));
        assert_eq!(
            m[2],
            json!({"role": "tool", "tool_call_id": "t1", "content": "-3 C"})
        );
        assert_eq!(m[3], json!({"role": "user", "content": "Thanks"}));
    }

    #[test]
    fn unknown_content_is_refused_plainly() {
        let req = json!({"messages": [{"role": "user", "content": [{"type": "document"}]}]});
        assert!(to_openai(&req).unwrap_err().contains("document"));
        assert!(to_openai(&json!({})).is_err());
    }

    #[test]
    fn an_openai_answer_becomes_an_anthropic_message() {
        let res = json!({
            "choices": [{"message": {"role": "assistant", "content": "Hi there", "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "weather", "arguments": "{\"city\":\"Oslo\"}"}}
            ]}, "finish_reason": "tool_calls"}],
            "usage": {"prompt_tokens": 5, "completion_tokens": 2}
        });
        let m = from_openai(&res, "claude-x");
        assert!(m["id"].as_str().unwrap().starts_with("msg_"));
        assert_eq!(m["type"], "message");
        assert_eq!(m["role"], "assistant");
        assert_eq!(m["model"], "claude-x");
        assert_eq!(m["content"][0], json!({"type": "text", "text": "Hi there"}));
        assert_eq!(
            m["content"][1],
            json!({"type": "tool_use", "id": "c1", "name": "weather", "input": {"city": "Oslo"}})
        );
        assert_eq!(m["stop_reason"], "tool_use");
        assert_eq!(m["usage"], json!({"input_tokens": 5, "output_tokens": 2}));
        let len = json!({"choices": [{"message": {"content": "a"}, "finish_reason": "length"}]});
        assert_eq!(from_openai(&len, "m")["stop_reason"], "max_tokens");
        let stop = json!({"choices": [{"message": {"content": "a"}, "finish_reason": "stop"}]});
        assert_eq!(from_openai(&stop, "m")["stop_reason"], "end_turn");
    }

    /// (event name, data) pairs of an Anthropic event stream.
    fn parse(s: &str) -> Vec<(String, Value)> {
        s.split("\n\n")
            .filter(|e| !e.trim().is_empty())
            .map(|e| {
                let (ev, data) = e.split_once('\n').unwrap();
                let data = data.strip_prefix("data: ").unwrap();
                (
                    ev.strip_prefix("event: ").unwrap().to_string(),
                    serde_json::from_str(data).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn a_text_stream_becomes_anthropic_events() {
        let up = concat!(
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":2}}\n\n",
            "data: [DONE]\n\n"
        );
        let mut out = String::new();
        events(up.as_bytes(), "claude-x")
            .read_to_string(&mut out)
            .unwrap();
        let ev = parse(&out);
        let names: Vec<&str> = ev.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "message_start",
                "content_block_start",
                "content_block_delta",
                "content_block_delta",
                "content_block_stop",
                "message_delta",
                "message_stop"
            ]
        );
        assert_eq!(ev[0].1["message"]["model"], "claude-x");
        assert_eq!(ev[0].1["message"]["role"], "assistant");
        assert_eq!(
            ev[1].1["content_block"],
            json!({"type": "text", "text": ""})
        );
        assert_eq!(
            ev[2].1["delta"],
            json!({"type": "text_delta", "text": "Hel"})
        );
        assert_eq!(ev[3].1["index"], 0);
        assert_eq!(ev[5].1["delta"]["stop_reason"], "max_tokens");
        assert_eq!(ev[5].1["usage"]["output_tokens"], 2);
        assert_eq!(ev[5].1["usage"]["input_tokens"], 7);
    }

    #[test]
    fn a_tool_call_stream_becomes_tool_use_blocks() {
        let up = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Looking.\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"weather\",\"arguments\":\"\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"Oslo\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        );
        let mut out = String::new();
        events(up.as_bytes(), "m").read_to_string(&mut out).unwrap();
        let ev = parse(&out);
        assert_eq!(ev[3].0, "content_block_stop");
        assert_eq!(ev[3].1["index"], 0);
        assert_eq!(ev[4].0, "content_block_start");
        assert_eq!(ev[4].1["index"], 1);
        assert_eq!(
            ev[4].1["content_block"],
            json!({"type": "tool_use", "id": "c1", "name": "weather", "input": {}})
        );
        let json: String = ev
            .iter()
            .filter(|(_, d)| d["delta"]["type"] == "input_json_delta")
            .map(|(_, d)| d["delta"]["partial_json"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(json, "{\"city\":\"Oslo\"}");
        let end: Vec<&str> = ev.iter().rev().take(3).map(|(n, _)| n.as_str()).collect();
        assert_eq!(end, ["message_stop", "message_delta", "content_block_stop"]);
        assert_eq!(ev[ev.len() - 2].1["delta"]["stop_reason"], "tool_use");
    }
}
