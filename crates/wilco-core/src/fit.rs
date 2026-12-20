//! The engine's real context size and token count, which set the loop's budgets.
//! Both fall back to the old guesses when the engine does not answer.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::Duration;

/// How the loop asks a model for calls: native tool calls, constrained (a call is
/// required every turn and the answer comes through [`crate::work::ANSWER`]), or tiny.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Native,
    Constrained,
    Tiny,
}

/// The model's family, for its own call format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Qwen,
    Gemma,
    Mistral,
    Llama,
    #[default]
    Other,
}

/// The family of a model, from its id (cheap, no file read; the tool check measures
/// whether the family's block helps).
pub fn family_of(id: &str) -> Family {
    let id = id.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| id.contains(w));
    match () {
        _ if has(&["qwen"]) => Family::Qwen,
        _ if has(&["gemma"]) => Family::Gemma,
        _ if has(&["mistral", "ministral", "devstral", "magistral"]) => Family::Mistral,
        _ if has(&["llama"]) => Family::Llama,
        _ => Family::Other,
    }
}

/// One call example in the family's own format, added to the system text only when the
/// check showed it helps ([`Fit::hint`]). Fixed text: never from the model.
pub fn family_block(f: Family) -> Option<&'static str> {
    Some(match f {
        Family::Qwen => "Call a tool by writing <tool_call>{\"name\": \"tool_name\", \"arguments\": {...}}</tool_call> and nothing after it. Never describe a call in words.",
        Family::Gemma => "Call a tool by writing <|tool_call>call:tool_name{\"key\": \"value\"}<tool_call|> and nothing after it. Never describe a call in words.",
        Family::Mistral => "Call a tool by writing [TOOL_CALLS][{\"name\": \"tool_name\", \"arguments\": {...}}] and nothing after it. Never describe a call in words.",
        Family::Llama => "Call a tool by writing {\"name\": \"tool_name\", \"parameters\": {...}} alone on its reply. Never describe a call in words.",
        Family::Other => return None,
    })
}

/// A model's fit in a job: its mode and family, whether a family hint helps, and
/// whether it can classify with one token.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fit {
    pub mode: Mode,
    pub family: Family,
    pub hint: bool,
    pub classify: bool,
}

/// The context assumed when neither the setting nor the engine says.
pub const UNKNOWN_CTX: u32 = 4096;
/// Tokens one picture costs, and the overhead of one message.
const PICTURE: usize = 1500;
const PER_MESSAGE: usize = 8;
const WAIT: Duration = Duration::from_secs(5);
/// A count slower than this costs more than it saves: the job goes on the estimate.
const COUNT_WAIT: Duration = Duration::from_secs(1);

/// The context `model` is served with: `GET /props?model=` (the router routes GETs by
/// that parameter). `None` on any error, on garbage, or on 0.
pub fn served_ctx(port: u16, key: &str, model: &str) -> Option<u32> {
    let v: Value = ureq::get(&format!("http://127.0.0.1:{port}/props"))
        .query("model", model)
        .set("Authorization", &format!("Bearer {key}"))
        .timeout(WAIT)
        .call()
        .ok()?
        .into_json()
        .ok()?;
    v["default_generation_settings"]["n_ctx"]
        .as_u64()
        .or_else(|| v["n_ctx"].as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0)
}

/// [`served_ctx`] for a model the engine already holds, never for another: on the
/// router a request about a model can load it.
pub fn loaded_ctx(port: u16, key: &str, model: &str) -> Option<u32> {
    loaded(port, key, model).then(|| served_ctx(port, key, model))?
}

/// The engine lists `model` as loaded (one `/models` request).
pub fn loaded(port: u16, key: &str, model: &str) -> bool {
    crate::live::list(port, key).is_ok_and(|l| {
        l.iter()
            .any(|m| m.id == model && m.state == crate::live::State::Loaded)
    })
}

/// Tokens always kept for the reply: the floor of its `max_tokens`.
pub fn reserve(ctx: u32) -> u32 {
    (ctx / 6).clamp(1024, 8192)
}

/// Counts a request's tokens with the engine's `/tokenize`, each text asked once.
/// After the first failure it uses the old estimate for the rest of the job.
pub struct Counter {
    port: u16,
    key: String,
    model: String,
    known: HashMap<u64, usize>,
    off: bool,
}

impl Counter {
    pub fn new(port: u16, key: &str, model: &str) -> Counter {
        Counter {
            port,
            key: key.into(),
            model: model.into(),
            known: HashMap::new(),
            off: false,
        }
    }

    pub fn count(&mut self, body: &Value) -> usize {
        if !self.off {
            match self.exact(body) {
                Ok(n) => return n,
                Err(Miss::Busy) => {}
                Err(Miss::Off) => self.off = true,
            }
        }
        crate::work::tokens(body)
    }

    fn exact(&mut self, body: &Value) -> Result<usize, Miss> {
        let mut n = match body.get("tools") {
            Some(t) => self.text(&t.to_string())?,
            None => 0,
        };
        for m in body["messages"].as_array().into_iter().flatten() {
            n += PER_MESSAGE;
            match &m["content"] {
                Value::String(s) => n += self.text(s)?,
                Value::Array(parts) => {
                    for p in parts {
                        n += match p["text"].as_str() {
                            Some(t) => self.text(t)?,
                            None if p["type"] == "image_url" => PICTURE,
                            None => 0,
                        };
                    }
                }
                _ => {}
            }
            if let Some(calls) = m.get("tool_calls") {
                n += self.text(&calls.to_string())?;
            }
        }
        Ok(n)
    }

    fn text(&mut self, t: &str) -> Result<usize, Miss> {
        if t.is_empty() {
            return Ok(0);
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        t.hash(&mut h);
        let h = h.finish();
        if let Some(&n) = self.known.get(&h) {
            return Ok(n);
        }
        let v: Value = match ureq::post(&format!("http://127.0.0.1:{}/tokenize", self.port))
            .set("Authorization", &format!("Bearer {}", self.key))
            .timeout(COUNT_WAIT)
            .send_json(json!({"model": self.model, "content": t}))
        {
            Ok(r) => r.into_json().map_err(|_| Miss::Off)?,
            Err(ureq::Error::Status(503, _)) => return Err(Miss::Busy),
            Err(_) => return Err(Miss::Off),
        };
        let n = v["tokens"].as_array().ok_or(Miss::Off)?.len();
        self.known.insert(h, n);
        Ok(n)
    }
}

/// Why a count failed: the model is not loaded yet (503, try next turn), or anything
/// else (the estimate for the rest of the job).
enum Miss {
    Busy,
    Off,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::tests::{fake, Fake};

    #[test]
    fn modes_and_families_are_lowercase_words() {
        assert_eq!(json!(Mode::Constrained), "constrained");
        assert_eq!(json!(Family::Qwen), "qwen");
        let m: Mode = serde_json::from_value(json!("tiny")).unwrap();
        assert_eq!(m, Mode::Tiny);
        assert_eq!(Fit::default().mode, Mode::Native);
        assert_eq!(Fit::default().family, Family::Other);
    }

    #[test]
    fn families_come_from_the_id() {
        assert_eq!(family_of("qwen3.6-35b-a3b-fast"), Family::Qwen);
        assert_eq!(family_of("gemma-4-26b-a4b"), Family::Gemma);
        assert_eq!(family_of("devstral-small"), Family::Mistral);
        assert_eq!(family_of("Ministral-8B"), Family::Mistral);
        assert_eq!(family_of("Llama-3.3-8B"), Family::Llama);
        assert_eq!(family_of("phi-5"), Family::Other);
    }

    #[test]
    fn each_family_but_other_has_a_block() {
        for f in [Family::Qwen, Family::Gemma, Family::Mistral, Family::Llama] {
            let b = family_block(f).unwrap();
            assert!(b.ends_with("Never describe a call in words."), "{b}");
        }
        assert_eq!(family_block(Family::Other), None);
        assert!(family_block(Family::Gemma)
            .unwrap()
            .contains("<|tool_call>call:tool_name"));
    }

    #[test]
    fn reserve_is_a_sixth_within_bounds() {
        assert_eq!(reserve(4096), 1024);
        assert_eq!(reserve(32768), 5461);
        assert_eq!(reserve(131072), 8192);
    }

    #[test]
    fn served_ctx_reads_props() {
        let (port, _, paths) = fake(Fake {
            props: Some(16384),
            ..Default::default()
        });
        assert_eq!(served_ctx(port, "k", "work"), Some(16384));
        assert!(paths.lock().unwrap()[0].contains("/props?model=work"));
        let (port, _, _) = fake(Fake::default());
        assert_eq!(served_ctx(port, "k", "work"), None);
    }

    #[test]
    fn served_ctx_takes_garbage_and_negative_as_unknown() {
        for raw in [
            "not json",
            r#"{"default_generation_settings":{"n_ctx":-5}}"#,
            r#"{"n_ctx":"big"}"#,
        ] {
            let (port, _, _) = fake(Fake {
                raw: vec![("/props", raw)],
                ..Default::default()
            });
            assert_eq!(served_ctx(port, "k", "work"), None, "{raw}");
        }
    }

    const LIST: &str = r#"{"data":[{"id":"work","status":{"value":"loaded"}},{"id":"other","status":{"value":"unloaded"}}]}"#;

    #[test]
    fn loaded_ctx_never_asks_about_a_model_not_loaded() {
        let (port, _, paths) = fake(Fake {
            props: Some(16384),
            raw: vec![("/models", LIST)],
            ..Default::default()
        });
        assert_eq!(loaded_ctx(port, "k", "other"), None);
        assert_eq!(loaded_ctx(port, "k", "gone"), None);
        assert!(!paths
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.starts_with("/props")));
        assert_eq!(loaded_ctx(port, "k", "work"), Some(16384));
    }

    #[test]
    fn served_ctx_takes_garbage_and_zero_as_unknown() {
        let (port, _, _) = fake(Fake {
            props: Some(0),
            ..Default::default()
        });
        assert_eq!(served_ctx(port, "k", "work"), None);
        // nothing listens on a port just let go
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(served_ctx(port, "k", "work"), None);
    }

    fn body() -> Value {
        json!({
            "model": "work",
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": [
                    {"type": "text", "text": "12345678"},
                    {"type": "image_url", "image_url": {"url": "data:"}}
                ]},
            ],
            "tools": [{"type": "function"}],
        })
    }

    #[test]
    fn counter_asks_tokenize_once_per_text() {
        let (port, _, paths) = fake(Fake {
            tokenize: true,
            ..Default::default()
        });
        let mut c = Counter::new(port, "k", "work");
        let b = body();
        let tools = b["tools"].to_string().chars().count() / 4;
        let want = tools + 8 + 2 + 8 + 2 + PICTURE;
        assert_eq!(c.count(&b), want);
        let asked = paths.lock().unwrap().len();
        assert_eq!(asked, 3, "tools, system and one text part");
        assert_eq!(c.count(&b), want);
        assert_eq!(paths.lock().unwrap().len(), asked, "no new /tokenize");
    }

    #[test]
    fn counter_falls_back_on_garbage_or_a_slow_tokenize() {
        let slow = Fake {
            tokenize: true,
            delays: vec![("/tokenize", Duration::from_millis(1500))],
            ..Default::default()
        };
        let garbage = Fake {
            raw: vec![("/tokenize", r#"{"tokens":"many"}"#)],
            ..Default::default()
        };
        for f in [slow, garbage] {
            let (port, _, paths) = fake(f);
            let mut c = Counter::new(port, "k", "work");
            let b = body();
            let t = std::time::Instant::now();
            assert_eq!(c.count(&b), crate::work::tokens(&b));
            assert_eq!(c.count(&b), crate::work::tokens(&b));
            assert!(
                t.elapsed() < Duration::from_millis(1400),
                "{:?}",
                t.elapsed()
            );
            assert_eq!(
                paths.lock().unwrap().len(),
                1,
                "off for the rest of the job"
            );
        }
    }

    #[test]
    fn counter_waits_out_a_model_not_loaded_yet() {
        let (port, _, paths) = fake(Fake {
            tokenize: true,
            busy: 1,
            ..Default::default()
        });
        let mut c = Counter::new(port, "k", "work");
        let b = body();
        assert_eq!(
            c.count(&b),
            crate::work::tokens(&b),
            "the estimate this turn"
        );
        let tools = b["tools"].to_string().chars().count() / 4;
        assert_eq!(
            c.count(&b),
            tools + 8 + 2 + 8 + 2 + PICTURE,
            "counted once loaded"
        );
        assert_eq!(paths.lock().unwrap().len(), 4, "one busy, then three texts");
    }

    #[test]
    fn counter_falls_back_after_one_failure() {
        let (port, _, paths) = fake(Fake::default());
        let mut c = Counter::new(port, "k", "work");
        let b = body();
        assert_eq!(c.count(&b), crate::work::tokens(&b));
        assert_eq!(c.count(&b), crate::work::tokens(&b));
        assert_eq!(
            paths.lock().unwrap().len(),
            1,
            "asked once, then the estimate"
        );
    }
}
