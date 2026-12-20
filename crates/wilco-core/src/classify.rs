//! One-token yes or no checks: the model's chance of "yes" over "no" for a fixed
//! harness question, read from the first token's top logprobs. A check only adds a
//! nudge or loads tools early; it never approves, judges a risk or claims success,
//! and any failure is `None`, which callers treat as "do nothing".
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Asked at a reply with no call, when the model can classify.
pub const DONE_Q: &str =
    "Did the assistant finish the person's task, or say clearly why it cannot?";
/// Asked once at the check: a model that gives this a clear yes can classify.
pub const SANITY_Q: &str = "Is 2 plus 2 equal to 4?";
/// Below this chance of yes to [`DONE_Q`], the answer gets the false-finish nudge.
pub const NOT_DONE_BELOW: f32 = 0.2;
/// From this chance of yes to [`group_q`], the group is loaded before the first turn.
pub const GROUP_FROM: f32 = 0.7;
/// From this chance of yes to [`SANITY_Q`], the model can classify.
pub const CAN_FROM: f32 = 0.8;
const TIME: Duration = Duration::from_secs(15);

/// `Will this task need the {name} tools ({line})?`
pub fn group_q(name: &str, line: &str) -> String {
    format!("Will this task need the {name} tools ({line})?")
}

/// P(yes) between yes and no: `messages` plus the question, one token, no tools.
/// `None` on any error, at once when `cut` is raised, or when the two labels together
/// are less than half of the answer's chance (see `p_yes`).
pub fn yes_with(
    port: u16,
    key: &str,
    model: &str,
    messages: &[Value],
    question: &str,
    cut: &AtomicBool,
) -> Option<f32> {
    yes_in(
        port,
        key,
        &json!({"model": model, "messages": messages}),
        question,
        cut,
    )
}

/// [`yes_with`] on a job's own request `base` (its system text, messages and tools, as
/// its turns send them), so the engine reuses that prefix; tools are offered with
/// `tool_choice: "none"`.
pub fn yes_in(port: u16, key: &str, base: &Value, question: &str, cut: &AtomicBool) -> Option<f32> {
    let mut body = base.clone();
    let ask = json!({"role": "user", "content": format!("{question} Answer yes or no.")});
    body["messages"].as_array_mut()?.push(ask);
    for (k, v) in [
        ("stream", json!(false)),
        ("max_tokens", json!(1)),
        ("temperature", json!(0)),
        ("logprobs", json!(true)),
        ("top_logprobs", json!(5)),
        // a thinking model's first token would be its thinking
        ("chat_template_kwargs", json!({"enable_thinking": false})),
    ] {
        body[k] = v;
    }
    if body.get("tools").is_some() {
        body["tool_choice"] = json!("none");
    }
    let (url, auth) = (
        format!("http://127.0.0.1:{port}/v1/chat/completions"),
        format!("Bearer {key}"),
    );
    let (tx, rx) = mpsc::channel();
    // on its own thread so `cut` ends the wait; the thread goes at the timeout
    // shortcut: a cut check leaves the engine busy until its request ends (one token, at
    // most TIME); cancel the request if that delay ever shows
    std::thread::spawn(move || {
        let v = ureq::post(&url)
            .set("Authorization", &auth)
            .timeout(TIME)
            .send_json(body)
            .ok()
            .and_then(|r| r.into_json::<Value>().ok());
        let _ = tx.send(v);
    });
    let v = loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(v) => break v?,
            Err(mpsc::RecvTimeoutError::Timeout) if !cut.load(Ordering::SeqCst) => {}
            Err(_) => return None,
        }
    };
    p_yes(&v)
}

fn p_yes(v: &Value) -> Option<f32> {
    let top = v["choices"][0]["logprobs"]["content"][0]["top_logprobs"].as_array()?;
    let (mut y, mut n) = (0.0f64, 0.0f64);
    for t in top {
        let (Some(tok), Some(lp)) = (t["token"].as_str(), t["logprob"].as_f64()) else {
            continue;
        };
        match tok.trim().to_lowercase().as_str() {
            "yes" => y += lp.exp(),
            "no" => n += lp.exp(),
            _ => {}
        }
    }
    // a label seen only at the edge of the top tokens says nothing either way
    (y + n >= 0.5).then(|| (y / (y + n)) as f32)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::work::tests::{fake, Fake};

    /// A non-streaming one-token answer with these (token, logprob) as its top tokens.
    pub(crate) fn labels(top: &[(&str, f64)]) -> String {
        let top: Vec<Value> = top
            .iter()
            .map(|(t, l)| json!({"token": t, "logprob": l}))
            .collect();
        let first = top.first().map_or("x".into(), |t| t["token"].clone());
        json!({"choices": [{"message": {"content": first},
            "logprobs": {"content": [{"token": first, "logprob": 0, "top_logprobs": top}]}}]})
        .to_string()
    }

    /// An answer whose chance of yes is `p`, against no.
    pub(crate) fn p(p: f64) -> String {
        labels(&[("Yes", p.ln()), ("No", (1.0 - p).ln())])
    }

    fn asked(classify: Vec<String>) -> (Option<f32>, Value) {
        let (port, seen, _) = fake(Fake {
            classify,
            ..Default::default()
        });
        let m = [json!({"role": "user", "content": "hi"})];
        let got = yes_with(port, "k", "m", &m, DONE_Q, &AtomicBool::new(false));
        let body = seen.lock().unwrap()[0].clone();
        (got, body)
    }

    #[test]
    fn yes_reads_the_two_labels() {
        let (got, body) = asked(vec![labels(&[("Yes", -0.1), (" no", -2.4)])]);
        assert!(got.unwrap() > 0.9, "{got:?}");
        assert_eq!(body["max_tokens"], 1);
        assert_eq!(body["temperature"], 0);
        assert_eq!(body["logprobs"], true);
        assert_eq!(body["top_logprobs"], 5);
        assert_eq!(body["stream"], false);
        assert!(body.get("tools").is_none());
        let last = body["messages"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["role"], "user");
        assert_eq!(last["content"], format!("{DONE_Q} Answer yes or no."));
    }

    #[test]
    fn no_labels_is_none() {
        let (got, _) = asked(vec![labels(&[("Maybe", -0.1), ("The", -1.0)])]);
        assert_eq!(got, None);
    }

    #[test]
    fn a_label_seen_only_at_the_edge_is_none() {
        // "yes" at 1 percent, "no" not in the top tokens: no answer, not a sure yes
        let (got, _) = asked(vec![labels(&[("The", 0.9f64.ln()), ("yes", 0.01f64.ln())])]);
        assert_eq!(got, None);
        // half the chance is enough
        let (got, _) = asked(vec![labels(&[("yes", 0.4f64.ln()), ("no", 0.1f64.ln())])]);
        assert!((got.unwrap() - 0.8).abs() < 0.01, "{got:?}");
    }

    #[test]
    fn an_engine_error_is_none() {
        let (port, _, _) = fake(Fake {
            raw: vec![("/v1/chat/completions", "not json")],
            ..Default::default()
        });
        let cut = AtomicBool::new(false);
        assert_eq!(yes_with(port, "k", "m", &[], SANITY_Q, &cut), None);
    }

    #[test]
    fn a_cut_check_ends_at_once() {
        let (port, _, _) = fake(Fake {
            classify: vec![p(0.9)],
            delays: vec![("/v1/chat/completions", Duration::from_secs(3))],
            ..Default::default()
        });
        let t = std::time::Instant::now();
        let cut = AtomicBool::new(true);
        assert_eq!(yes_with(port, "k", "m", &[], SANITY_Q, &cut), None);
        assert!(t.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn group_q_names_the_group_and_its_line() {
        assert_eq!(
            group_q("desk", "Click and type on the private desk"),
            "Will this task need the desk tools (Click and type on the private desk)?"
        );
    }
}
