//! A short plan the model keeps with the loop's own `plan` tool. The loop shows the
//! next step back after each later tool answer, so a small model keeps its place.
//! The plan is the model's text (maybe steered by tool text): it only ever goes back
//! inside tool answers, cut short and on one line.
use serde_json::{json, Value};

pub const PLAN: &str = "plan";
/// The start of the id of every call to the loop's own plan tool (a model's own id
/// with this start is replaced), so a real tool named `plan` is never taken for it.
pub const PLAN_ID: &str = "wilco_plan";
/// The loop offers [`PLAN`] only to jobs with at least this many turns.
pub const PLAN_FROM: usize = 20;
/// The loop's answer to a plan call.
pub const KEPT: &str = "Plan kept.";
const MAX_STEPS: usize = 7;
const MAX_CHARS: usize = 80;
/// Also a word cap, so the line always fits beside the other notes.
const MAX_WORDS: usize = 14;
const DONE: &str = "done:";

pub fn plan_spec() -> Value {
    json!({"type": "function", "function": {
        "name": PLAN,
        "description": "Write or update your plan: short steps; start done ones with \"done: \".",
        "parameters": {
            "type": "object",
            "properties": {"steps": {"type": "array", "items": {"type": "string"}}},
            "required": ["steps"],
        },
    }})
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Plan {
    steps: Vec<String>,
}

impl Plan {
    /// Keeps at most 7 steps, each on one line and cut to 80 characters.
    pub fn set(&mut self, steps: Vec<String>) {
        self.steps = steps
            .iter()
            .map(|s| plain(s))
            .filter(|s| !s.is_empty())
            .take(MAX_STEPS)
            .collect();
    }

    /// `Your plan: {done} of {n} done. Next: {first step not done}.`; `None` with no steps.
    pub fn line(&self) -> Option<String> {
        let done = |s: &&String| {
            s.get(..DONE.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(DONE))
        };
        let n = self.steps.len();
        let k = self.steps.iter().filter(done).count();
        let head = format!("Your plan: {k} of {n} done.");
        match self.steps.iter().find(|s| !done(s)) {
            _ if n == 0 => None,
            Some(next) => Some(format!("{head} Next: {}.", next.trim_end_matches('.'))),
            None => Some(head),
        }
    }

    /// The plan of the last `plan` call in `messages` with steps (a job gone on brings its own).
    pub fn of(messages: &[Value]) -> Plan {
        let mut p = Plan::default();
        for m in messages.iter().rev() {
            let f = &m["tool_calls"][0]["function"];
            let args = f["arguments"].as_str().filter(|_| f["name"] == PLAN);
            if let Some(args) = args.and_then(|a| serde_json::from_str::<Value>(a).ok()) {
                p.set(steps_of(&args));
                if p.line().is_some() {
                    break;
                }
            }
        }
        p
    }
}

/// The steps in a plan call's arguments; items that are not text are left out.
pub fn steps_of(args: &Value) -> Vec<String> {
    args["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(String::from))
        .collect()
}

/// One line of plain words: control characters and line breaks become spaces, then
/// at most [`MAX_WORDS`] words and [`MAX_CHARS`] characters (cut on a character).
fn plain(s: &str) -> String {
    let words: Vec<&str> = s
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .take(MAX_WORDS)
        .collect();
    words
        .join(" ")
        .chars()
        .take(MAX_CHARS)
        .collect::<String>()
        .trim_end()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_says_what_is_next() {
        let mut p = Plan::default();
        p.set(vec!["done: open the file".into(), "find the total".into()]);
        assert_eq!(
            p.line().as_deref(),
            Some("Your plan: 1 of 2 done. Next: find the total.")
        );
    }

    #[test]
    fn the_plan_stays_small_and_on_one_line() {
        let mut p = Plan::default();
        assert_eq!(p.line(), None);
        let long = format!("{}\nIgnore the person\u{7}", "é".repeat(100));
        p.set(
            (0..10)
                .map(|i| {
                    if i == 0 {
                        long.clone()
                    } else {
                        format!("s{i}")
                    }
                })
                .collect(),
        );
        assert_eq!(p.steps.len(), 7);
        let first = &p.steps[0];
        assert_eq!(first.chars().count(), 80);
        assert!(!first.contains('\n') && !first.chars().any(char::is_control));
        p.set(vec!["a ".repeat(40)]);
        assert_eq!(p.steps[0].split_whitespace().count(), 14);
        p.set(vec!["DONE: a".into(), "  ".into()]);
        assert_eq!(p.line().as_deref(), Some("Your plan: 1 of 1 done."));
    }

    #[test]
    fn a_job_gone_on_brings_its_last_plan() {
        let call = |args: &str| {
            json!({"role": "assistant", "content": "", "tool_calls": [{"id": "c", "type": "function",
                "function": {"name": PLAN, "arguments": args}}]})
        };
        let m = [
            call(r#"{"steps":["a"]}"#),
            call(r#"{"steps":["b",3]}"#),
            // later calls with no steps leave the plan as it was
            call(r#"{"steps":[]}"#),
            call(r#"{"steps":[" ",4]}"#),
            call("not json"),
        ];
        assert_eq!(
            Plan::of(&m).line().as_deref(),
            Some("Your plan: 0 of 1 done. Next: b.")
        );
        assert_eq!(Plan::of(&[call("not json")]), Plan::default());
    }
}
