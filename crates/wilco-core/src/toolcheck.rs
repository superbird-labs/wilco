//! The tool check: harmless tool calls and their answers, to learn whether a model can
//! use tools through this engine, and how (native, constrained or tiny). Remembered per
//! model file and engine.
use crate::fit::{Fit, Mode};
use crate::models::LocalModel;
use crate::work;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TOOL: &str = "what_time_is_it";
/// The models that do jobs with tools, best first (as the work role's default).
const PREFER: [&str; 3] = ["qwen3.6-35b-a3b-fast", "qwen3.6-35b-a3b", "gemma-4-26b-a4b"];
const EYES: &str = "gemma-4-26b-a4b";

/// What the deeper check found: the mode that works (`None`: none does, and the model
/// answers documents and pages without tools), and the model's speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Checked {
    pub fit: Option<Fit>,
    pub per_second: Option<f32>,
}

/// One probe's time: a slow model fails it rather than holding the check.
const PROBE_TIME: Duration = Duration::from_secs(90);
const BUSY: &str = "The service is busy. Call weather again.";

#[derive(Clone, Copy)]
enum Probe {
    Time,
    Typed,
    TwoSteps,
    Recovery,
}

/// Each probe is a real job with fake tools that do nothing, so repair and parsing count
/// as in real jobs: all four natively gives `Native`; else typed and two steps when a
/// call is required each turn gives `Constrained`; else typed with `$` lines gives `Tiny`.
/// `Err("Stopped.")` at once when `cut` is raised, `Err(TOO_LONG)` past [`BUDGET`].
pub fn check_deep(port: u16, key: &str, model: &str, cut: &AtomicBool) -> Result<Checked, String> {
    check_deep_within(port, key, model, cut, BUDGET)
}

/// The whole check's time: past it the check ends and says nothing about the model.
const BUDGET: Duration = Duration::from_secs(180);
const TOO_LONG: &str = "The check took too long.";

fn check_deep_within(
    port: u16,
    key: &str,
    model: &str,
    cut: &AtomicBool,
    budget: Duration,
) -> Result<Checked, String> {
    let (inner, late, done) = (
        AtomicBool::new(false),
        AtomicBool::new(false),
        AtomicBool::new(false),
    );
    let end = std::time::Instant::now() + budget;
    std::thread::scope(|s| {
        // the probes stop on `inner`: raised by `cut` or at the end of the budget
        s.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                let over = std::time::Instant::now() >= end;
                if over || cut.load(Ordering::SeqCst) {
                    late.store(over && !cut.load(Ordering::SeqCst), Ordering::SeqCst);
                    inner.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let r = probes(port, key, model, &inner, end - budget / 2, end);
        done.store(true, Ordering::SeqCst);
        r
    })
    .map_err(|e| match late.load(Ordering::SeqCst) {
        true => TOO_LONG.into(),
        false => e,
    })
}

/// The time the yes or no probe needs left in the budget.
const SANITY_ROOM: Duration = Duration::from_secs(15);

/// `end`: the budget's end. `half`: past it the check has no time for a second native run with the family's block.
fn probes(
    port: u16,
    key: &str,
    model: &str,
    cut: &AtomicBool,
    half: std::time::Instant,
    end: std::time::Instant,
) -> Result<Checked, String> {
    use Probe::*;
    let mut per_second = None;
    let family = crate::fit::family_of(model);
    let fit = |mode, family, hint| Fit {
        mode,
        family,
        hint,
        ..Default::default()
    };
    let mut passes = |fit: Fit, probes: &[Probe]| -> Result<bool, String> {
        for &p in probes {
            let (ok, speed) = probe(port, key, model, fit, p, cut)?;
            if matches!(p, Time) {
                per_second = speed;
            }
            if !ok {
                return Ok(false);
            }
        }
        Ok(true)
    };
    let all = [Time, Typed, TwoSteps, Recovery];
    let native = passes(fit(Mode::Native, family, false), &all)?;
    // the family's block is kept only when native fails without it and passes with it
    let hinted = crate::fit::family_block(family).is_some() && std::time::Instant::now() < half;
    let found = if native {
        Some(fit(Mode::Native, family, false))
    } else if hinted && passes(fit(Mode::Native, family, true), &all)? {
        Some(fit(Mode::Native, family, true))
    } else if passes(fit(Mode::Constrained, family, false), &[Typed, TwoSteps])? {
        Some(fit(Mode::Constrained, family, false))
    } else if passes(fit(Mode::Tiny, family, false), &[Typed])? {
        Some(fit(Mode::Tiny, family, false))
    } else {
        None
    };
    // a clear yes to a plain question: the model can answer the loop's yes or no checks;
    // skipped with less than one check's time left, and false when the budget ends it
    let room = end.saturating_duration_since(std::time::Instant::now()) >= SANITY_ROOM;
    let found = found.map(|f| Fit {
        classify: room
            && crate::classify::yes_with(port, key, model, &[], crate::classify::SANITY_Q, cut)
                .is_some_and(|p| p >= crate::classify::CAN_FROM),
        ..f
    });
    if cut.load(Ordering::SeqCst) && std::time::Instant::now() < end {
        return Err("Stopped.".into());
    }
    Ok(Checked {
        fit: found,
        per_second,
    })
}

/// The tool runs a probe saw: (name, args), in order.
type Ran = Arc<Mutex<Vec<(&'static str, Value)>>>;

/// A probe's tool: answers fixed words and does nothing else. `busy`: errs once first.
struct FakeTool {
    name: &'static str,
    props: Value,
    answer: &'static str,
    busy: AtomicBool,
    ran: Ran,
}

impl work::Tool for FakeTool {
    fn name(&self) -> &'static str {
        self.name
    }
    fn spec(&self) -> Value {
        let required: Vec<&String> = self
            .props
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k)
            .collect();
        let description = match self.name {
            TOOL => "Says the time now.",
            "add_numbers" => "Adds two whole numbers.",
            "find_city" => "Says the city a person lives in.",
            _ => "Says the weather in a city.",
        };
        json!({"type": "function", "function": {
            "name": self.name,
            "description": description,
            "parameters": {"type": "object", "properties": self.props, "required": required},
        }})
    }
    fn icon(&self) -> &'static str {
        "check"
    }
    fn says(&self, _: &Value) -> (String, String) {
        (self.name.into(), self.name.into())
    }
    fn asks(&self, _: &Value, _: &work::Asked) -> Option<work::Approval> {
        None
    }
    fn limit(&self) -> Duration {
        Duration::from_secs(1)
    }
    fn acts(&self) -> bool {
        false
    }
    fn run(&self, args: &Value, _: &AtomicBool) -> Result<work::Answer, String> {
        self.ran.lock().unwrap().push((self.name, args.clone()));
        if self.busy.swap(false, Ordering::SeqCst) {
            return Err(BUSY.into());
        }
        Ok(work::Answer {
            text: self.answer.into(),
            short: self.answer.into(),
            picture: None,
        })
    }
}

/// (passed, the speed of its answer).
fn probe(
    port: u16,
    key: &str,
    model: &str,
    fit: Fit,
    p: Probe,
    cut: &AtomicBool,
) -> Result<(bool, Option<f32>), String> {
    let ran: Ran = Default::default();
    let tool = |name, props: Value, answer, busy| -> Box<dyn work::Tool> {
        Box::new(FakeTool {
            name,
            props,
            answer,
            busy: AtomicBool::new(busy),
            ran: ran.clone(),
        })
    };
    let string = json!({"type": "string"});
    let int = json!({"type": "integer"});
    let (ask, tools) = match p {
        Probe::Time => (
            "What time is it? Use the tool.",
            vec![tool(TOOL, json!({}), "09:00", false)],
        ),
        Probe::Typed => (
            "What is 17 plus 25? Use the tool.",
            vec![tool(
                "add_numbers",
                json!({"a": int, "b": int}),
                "42",
                false,
            )],
        ),
        Probe::TwoSteps => (
            "What is the weather where Ana lives? Use the tools.",
            vec![
                tool("find_city", json!({"person": string}), "Lisbon", false),
                tool("weather", json!({"city": string}), "Sunny", false),
            ],
        ),
        Probe::Recovery => (
            "What is the weather in Lisbon? Use the tool.",
            vec![tool("weather", json!({"city": string}), "Sunny", true)],
        ),
    };
    let job = work::Job {
        model: model.into(),
        messages: vec![json!({"role": "user", "content": ask})],
        tools,
        max_turns: 6,
        max_time: PROBE_TIME,
        fit,
        ..Default::default()
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (_tx, answers) = std::sync::mpsc::channel();
    let (mut failed, mut speed) = (false, None);
    // the loop takes its own stop: raised from `cut` while it runs
    let done = AtomicBool::new(false);
    let msgs = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if cut.load(Ordering::SeqCst) {
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let msgs = work::run(port, key, job, stop.clone(), answers, |piece| match piece {
            // a limit's summary is no answer: the model did not finish on its own
            crate::ask::Piece::Failed(_) => failed = true,
            crate::ask::Piece::StepFailed { id, .. } if id == "limit" => failed = true,
            crate::ask::Piece::Done(sp) => speed = sp.per_second,
            _ => {}
        });
        done.store(true, Ordering::SeqCst);
        msgs
    });
    // a cut job says nothing about the model
    if cut.load(Ordering::SeqCst) {
        return Err("Stopped.".into());
    }
    let answer = msgs
        .last()
        .filter(|m| m["role"] == "assistant" && m.get("tool_calls").is_none())
        .and_then(|m| m["content"].as_str())
        .unwrap_or("")
        .to_lowercase();
    let ran = ran.lock().unwrap();
    let int = |a: &Value, k| a[k].as_i64();
    let ok = !failed
        && match p {
            Probe::Time => ran.iter().any(|(n, _)| *n == TOOL) && answer.contains('9'),
            Probe::Typed => {
                ran.iter().any(|(n, a)| {
                    *n == "add_numbers" && int(a, "a") == Some(17) && int(a, "b") == Some(25)
                }) && answer.contains("42")
            }
            Probe::TwoSteps => {
                let city = ran.iter().position(|(n, _)| *n == "find_city");
                let lisbon = ran.iter().position(|(n, a)| {
                    *n == "weather"
                        && a["city"]
                            .as_str()
                            .is_some_and(|c| c.trim().eq_ignore_ascii_case("lisbon"))
                });
                matches!((city, lisbon), (Some(c), Some(w)) if c < w) && answer.contains("sunny")
            }
            Probe::Recovery => ran.len() >= 2 && answer.contains("sunny"),
        };
    Ok((ok, speed))
}

fn file() -> PathBuf {
    crate::engines::data_root().join("tool-check.json")
}

/// Nanoseconds since 1970 of a file's last change.
fn modified(p: &Path) -> Option<u64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as u64)
}

/// The harness's version: a verdict kept by an older one is checked again, as its
/// parsing and repair may now do better. Raise it when they change.
const HARNESS: u32 = 1;

/// What a check is stored with; a different stamp makes it unknown again.
fn stamp(model: &Path, engine: &Path) -> Option<Value> {
    Some(json!({
        "harness": HARNESS,
        "size": std::fs::metadata(model).ok()?.len(),
        "modified": modified(model)?,
        "engine_modified": modified(engine)?,
    }))
}

fn read(file: &Path) -> serde_json::Map<String, Value> {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// `id`'s entry while its stamp still holds.
fn fresh(file: &Path, id: &str, model: &Path, engine: &Path) -> Option<Value> {
    let e = read(file).remove(id)?;
    let s = stamp(model, engine)?;
    let same = s.as_object()?.iter().all(|(k, v)| e.get(k) == Some(v));
    same.then_some(e)
}

/// The mode the deeper check found for `id` (`Some(None)`: none works), while its model
/// file and the engine are unchanged. `None` also for an entry the old check wrote.
pub fn known_fit(id: &str, model: &Path, engine: &Path) -> Option<Option<Fit>> {
    known_fit_in(&file(), id, model, engine)
}

pub fn remember_fit(id: &str, model: &Path, engine: &Path, c: &Checked) {
    remember_fit_in(&file(), id, model, engine, c)
}

fn known_fit_in(file: &Path, id: &str, model: &Path, engine: &Path) -> Option<Option<Fit>> {
    let e = fresh(file, id, model, engine)?;
    if e["mode"] == "none" {
        return Some(None);
    }
    Some(Some(Fit {
        mode: serde_json::from_value(e["mode"].clone()).ok()?,
        family: serde_json::from_value(e["family"].clone()).unwrap_or_default(),
        hint: e["hint"].as_bool().unwrap_or(false),
        classify: e["classify"].as_bool().unwrap_or(false),
    }))
}

fn remember_fit_in(file: &Path, id: &str, model: &Path, engine: &Path, c: &Checked) {
    let mut found =
        json!({"uses_tools": c.fit.is_some(), "mode": "none", "per_second": c.per_second});
    if let Some(f) = c.fit {
        found["mode"] = json!(f.mode);
        found["family"] = json!(f.family);
        found["hint"] = f.hint.into();
        found["classify"] = f.classify.into();
    }
    keep(file, id, model, engine, found);
}

/// The most checks kept: other models' entries go first.
const KEPT: usize = 64;

/// Writes `found` with the stamp as `id`'s whole entry, in one atomic replace.
fn keep(file: &Path, id: &str, model: &Path, engine: &Path, found: Value) {
    let Some(mut e) = stamp(model, engine) else {
        return;
    };
    for (k, v) in found.as_object().into_iter().flatten() {
        e[k] = v.clone();
    }
    let mut all = read(file);
    all.insert(id.into(), e);
    // shortcut: drops the first other ids by name, not the oldest; fine while few models are kept
    while all.len() > KEPT {
        let Some(other) = all.keys().find(|k| *k != id).cloned() else {
            break;
        };
        all.remove(&other);
    }
    let tmp = file.with_extension("json.new");
    let wrote = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| std::fs::write(&tmp, Value::Object(all).to_string()))
        .and_then(|_| std::fs::rename(&tmp, file));
    if let Err(e) = wrote {
        eprintln!("Could not keep the tool check: {e}");
    }
}

/// Who does a job with tools: the `work` model when it passed, else the best that passed.
/// `eyes`: it must also see pictures. Unchecked (`None`) never counts as passed.
pub fn work_model(
    aliases: &BTreeMap<String, String>,
    local: &[LocalModel],
    passed: impl Fn(&str) -> Option<bool>,
    eyes: bool,
) -> Option<String> {
    let ok = |id: &&str| {
        local
            .iter()
            .any(|m| m.id == *id && (!eyes || m.mmproj.is_some()))
            && passed(id) == Some(true)
    };
    let work = aliases.get("work").map(String::as_str);
    let eyes = eyes.then_some(EYES);
    work.into_iter()
        .chain(eyes)
        .chain(PREFER)
        .find(ok)
        .map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::tests::{calls, engine, say};

    #[test]
    fn a_changed_file_is_checked_again() {
        let d = tempfile::tempdir().unwrap();
        let (f, model, eng) = (
            d.path().join("tool-check.json"),
            d.path().join("m.gguf"),
            d.path().join("llama-server"),
        );
        std::fs::write(&model, "model").unwrap();
        std::fs::write(&eng, "engine").unwrap();
        let fit = Some(Fit::default());
        let (yes, no) = (
            Checked {
                fit,
                per_second: None,
            },
            Checked {
                fit: None,
                per_second: None,
            },
        );
        assert_eq!(known_fit_in(&f, "m", &model, &eng), None);
        remember_fit_in(&f, "m", &model, &eng, &yes);
        assert_eq!(known_fit_in(&f, "m", &model, &eng), Some(fit));
        remember_fit_in(&f, "other", &model, &eng, &no);
        assert_eq!(known_fit_in(&f, "other", &model, &eng), Some(None));
        assert_eq!(known_fit_in(&f, "m", &model, &eng), Some(fit));
        let later = |p: &Path| {
            let t = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
            std::fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        };
        std::fs::write(&model, "a bigger model").unwrap();
        assert_eq!(known_fit_in(&f, "m", &model, &eng), None);
        remember_fit_in(&f, "m", &model, &eng, &yes);
        later(&eng);
        assert_eq!(known_fit_in(&f, "m", &model, &eng), None);
    }

    fn args(a: Value) -> String {
        a.to_string()
    }

    /// The scripted replies of a model that passes all four probes natively.
    fn native_passes() -> Vec<String> {
        vec![
            // time, with the engine's speed on the answer
            calls("c1", TOOL, "{}"),
            format!(
                "{}data: {}\n\ndata: [DONE]\n\n",
                say("It is 9:00.").replace("data: [DONE]\n\n", ""),
                json!({"choices":[{"delta":{},"finish_reason":"stop"}],
                    "timings":{"predicted_n":5,"predicted_per_second":12.5}})
            ),
            // typed
            calls("c2", "add_numbers", &args(json!({"a": 17, "b": 25}))),
            say("17 plus 25 is 42."),
            // two steps
            calls("c3", "find_city", &args(json!({"person": "Ana"}))),
            calls("c4", "weather", &args(json!({"city": "Lisbon"}))),
            say("It is Sunny in Lisbon."),
            // recovery: the first weather call errs
            calls("c5", "weather", &args(json!({"city": "Lisbon"}))),
            calls("c6", "weather", &args(json!({"city": "Lisbon"}))),
            say("Sunny."),
        ]
    }

    #[test]
    fn a_good_model_is_native() {
        let (port, seen) = engine(native_passes());
        let c = check_deep(port, "k", "m", &AtomicBool::new(false)).unwrap();
        let fit = c.fit.expect("a mode");
        assert_eq!(fit.mode, Mode::Native);
        assert_eq!(c.per_second, Some(12.5));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 11, "each probe once, then the yes or no check");
        assert!(seen.iter().all(|r| r.get("tool_choice").is_none()));
        // the busy answer reached the model, and the probe tools are fixed fakes
        let last = seen[9]["messages"].as_array().unwrap();
        assert!(last
            .iter()
            .any(|m| m["role"] == "tool" && m["content"] == "Sunny"));
        assert!(seen[8]["messages"]
            .to_string()
            .contains("The service is busy. Call weather again."));
    }

    #[test]
    fn a_clear_yes_to_a_plain_question_means_the_model_can_classify() {
        use crate::classify::tests::{labels, p};
        use crate::work::tests::{fake, Fake};
        let cases = [
            (vec![p(0.95)], true),
            (vec![p(0.6)], false),
            (vec![labels(&[("Four", -0.1)])], false),
            (vec![], false),
        ];
        for (checks, can) in cases {
            let (port, seen, _) = fake(Fake {
                replies: native_passes(),
                classify: checks,
                ..Default::default()
            });
            let c = check_deep(port, "k", "m", &AtomicBool::new(false)).unwrap();
            assert_eq!(c.fit.unwrap().classify, can);
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 11, "the probes, then one check");
            let ask = seen[10]["messages"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .clone();
            assert_eq!(ask["content"], "Is 2 plus 2 equal to 4? Answer yes or no.");
            assert_eq!(seen[10]["max_tokens"], 1);
        }
    }

    #[test]
    fn no_yes_or_no_probe_with_little_time_left() {
        use crate::work::tests::{fake, Fake};
        let (port, seen, _) = fake(Fake {
            replies: native_passes(),
            classify: vec![crate::classify::tests::p(0.95)],
            ..Default::default()
        });
        let ten = Duration::from_secs(10);
        let c = check_deep_within(port, "k", "m", &AtomicBool::new(false), ten).unwrap();
        let fit = c.fit.map(|f| (f.mode, f.classify));
        assert_eq!(fit, Some((Mode::Native, false)));
        assert_eq!(seen.lock().unwrap().len(), 10);
    }

    #[test]
    fn hint_is_kept_only_when_it_helps() {
        let qwen = crate::fit::family_block(crate::fit::Family::Qwen).unwrap();
        let has_block = |r: &Value| {
            r["messages"][0]["content"]
                .as_str()
                .is_some_and(|s| s.contains(qwen))
        };
        // native passes: no hint, no second run
        let (port, seen) = engine(native_passes());
        let c = check_deep(port, "k", "qwen3-8b", &AtomicBool::new(false)).unwrap();
        let fit = c.fit.unwrap();
        assert_eq!(
            (fit.mode, fit.family, fit.hint),
            (Mode::Native, crate::fit::Family::Qwen, false)
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 11);
        assert!(!seen.iter().any(has_block));
        drop(seen);
        // native fails, native with the block passes
        let mut r = vec![say("It is 9.")];
        r.extend(native_passes());
        let (port, seen) = engine(r);
        let c = check_deep(port, "k", "qwen3-8b", &AtomicBool::new(false)).unwrap();
        let fit = c.fit.unwrap();
        assert_eq!((fit.mode, fit.hint), (Mode::Native, true));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 12);
        assert!(!has_block(&seen[0]));
        assert!(seen[1..11].iter().all(has_block));
        drop(seen);
        // a family without a block goes straight on to constrained
        let (port, seen) = engine(vec![say("It is 9."), say("42"), say("42")]);
        let c = check_deep(port, "k", "phi-5", &AtomicBool::new(false)).unwrap();
        assert_eq!(c.fit, None);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert!(!seen.iter().any(has_block));
        drop(seen);
        // the block that does not help is not kept: on to constrained, without it
        let (port, seen) = engine(vec![say("It is 9."), say("It is 9."), say("42"), say("42")]);
        let c = check_deep(port, "k", "qwen3-8b", &AtomicBool::new(false)).unwrap();
        assert_eq!(c.fit, None);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert!(has_block(&seen[1]) && !has_block(&seen[2]) && !has_block(&seen[3]));
    }

    #[test]
    fn no_hint_rerun_past_half_the_budget() {
        // the first probe takes four of seven seconds, past the half: on to constrained, without the
        // block; the two quick probes left have three seconds, room enough on a loaded machine
        let (port, seen) = engine(vec![
            format!("\0\0\0\0{}", say("It is 9.")),
            say("42"),
            say("42"),
        ]);
        let c = check_deep_within(
            port,
            "k",
            "qwen3-8b",
            &AtomicBool::new(false),
            Duration::from_secs(7),
        )
        .unwrap();
        assert_eq!(c.fit, None);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        let qwen = crate::fit::family_block(crate::fit::Family::Qwen).unwrap();
        assert!(!seen.iter().any(|r| r.to_string().contains(qwen)));
    }

    #[test]
    fn a_model_that_writes_its_calls_as_text_gets_a_mode() {
        // the old check failed it: no native call first
        let tc = |name: &str, a: Value| {
            say(&format!(
                "<tool_call>{}</tool_call>",
                json!({"name": name, "arguments": a})
            ))
        };
        let (port, _) = engine(vec![
            tc(TOOL, json!({})),
            say("It is 9:00."),
            tc("add_numbers", json!({"a": 17, "b": 25})),
            say("42"),
            tc("find_city", json!({"person": "Ana"})),
            tc("weather", json!({"city": "Lisbon"})),
            say("Sunny."),
            tc("weather", json!({"city": "Lisbon"})),
            tc("weather", json!({"city": "Lisbon"})),
            say("Sunny."),
        ]);
        let c = check_deep(port, "k", "m", &AtomicBool::new(false)).unwrap();
        assert_eq!(c.fit.map(|f| f.mode), Some(Mode::Native));
    }

    #[test]
    fn a_model_that_fumbles_native_but_passes_constrained_is_constrained() {
        let mut r = native_passes()[..2].to_vec();
        r.extend([
            // typed, native: an answer in words, no call
            say("17+25=42"),
            // typed, constrained
            calls("c2", "add_numbers", &args(json!({"a": 17, "b": 25}))),
            calls("c3", "answer", &args(json!({"text": "42"}))),
            // two steps, constrained
            calls("c4", "find_city", &args(json!({"person": "Ana"}))),
            calls("c5", "weather", &args(json!({"city": "Lisbon"}))),
            calls("c6", "answer", &args(json!({"text": "Sunny in Lisbon."}))),
        ]);
        let (port, seen) = engine(r);
        let c = check_deep(port, "k", "m", &AtomicBool::new(false)).unwrap();
        assert_eq!(c.fit.map(|f| f.mode), Some(Mode::Constrained));
        assert_eq!(c.per_second, Some(12.5));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 9);
        assert!(seen[..3].iter().all(|r| r.get("tool_choice").is_none()));
        assert!(seen[3..8].iter().all(|r| r["tool_choice"] == "required"));
    }

    #[test]
    fn a_model_that_only_writes_dollar_lines_is_tiny() {
        let (port, seen) = engine(vec![
            say("It is 9."),                // time, native: no call
            say("42"),                      // typed, constrained: no call
            say("$ add_numbers a=17 b=25"), // typed, tiny
            say("42"),
        ]);
        let c = check_deep(port, "k", "m", &AtomicBool::new(false)).unwrap();
        assert_eq!(c.fit.map(|f| f.mode), Some(Mode::Tiny));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 5);
        assert!(seen[2].get("tools").is_none());
    }

    #[test]
    fn a_model_that_fails_all_uses_no_tools() {
        // a sum done in the head is no tool use, in any mode
        let (port, seen) = engine(vec![say("It is 9."), say("42"), say("42")]);
        let c = check_deep(port, "k", "m", &AtomicBool::new(false)).unwrap();
        assert_eq!(c.fit, None);
        assert_eq!(seen.lock().unwrap().len(), 3);
        let d = tempfile::tempdir().unwrap();
        let (f, model, eng) = (
            d.path().join("tool-check.json"),
            d.path().join("m.gguf"),
            d.path().join("llama-server"),
        );
        std::fs::write(&model, "model").unwrap();
        std::fs::write(&eng, "engine").unwrap();
        remember_fit_in(&f, "m", &model, &eng, &c);
        let saved: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(saved["m"]["uses_tools"], false);
        assert_eq!(known_fit_in(&f, "m", &model, &eng), Some(None));
    }

    #[test]
    fn a_verdict_from_an_older_harness_is_checked_again() {
        let d = tempfile::tempdir().unwrap();
        let (f, model, eng) = (
            d.path().join("tool-check.json"),
            d.path().join("m.gguf"),
            d.path().join("llama-server"),
        );
        std::fs::write(&model, "model").unwrap();
        std::fs::write(&eng, "engine").unwrap();
        let c = Checked {
            fit: None,
            per_second: None,
        };
        remember_fit_in(&f, "m", &model, &eng, &c);
        assert_eq!(known_fit_in(&f, "m", &model, &eng), Some(None));
        // the same entry as a Wilco before this harness wrote it: no harness in its stamp
        let mut all = read(&f);
        all["m"].as_object_mut().unwrap().remove("harness");
        std::fs::write(&f, Value::Object(all).to_string()).unwrap();
        assert_eq!(known_fit_in(&f, "m", &model, &eng), None);
    }

    #[test]
    fn a_stopped_deep_check_ends_at_once() {
        let (port, _) = engine(vec![format!("\0\0{}", calls("c1", TOOL, "{}"))]);
        let cut = std::sync::Arc::new(AtomicBool::new(false));
        let c2 = cut.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            c2.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let t = std::time::Instant::now();
        assert_eq!(
            check_deep(port, "k", "m", &cut).map(|c| c.fit),
            Err("Stopped.".into())
        );
        assert!(t.elapsed() < std::time::Duration::from_millis(1000));
    }

    #[test]
    fn the_check_has_an_overall_budget() {
        // every reply pauses: the check runs out of time, not the probe
        let slow = format!("\0\0\0{}", calls("c1", TOOL, "{}"));
        let (port, _) = engine(vec![slow.clone(), slow.clone(), slow]);
        let t = std::time::Instant::now();
        let r = check_deep_within(
            port,
            "k",
            "m",
            &AtomicBool::new(false),
            Duration::from_millis(300),
        );
        assert_eq!(r.map(|c| c.fit), Err(TOO_LONG.into()));
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(BUDGET, Duration::from_secs(180));
    }

    #[test]
    fn an_answer_only_in_the_wrap_up_fails_the_probe() {
        // the right call, then other calls until the turns run out; the summary says 42
        let mut r = vec![calls("c1", "add_numbers", &args(json!({"a": 17, "b": 25})))];
        for i in 2..=6 {
            r.push(calls(
                &format!("c{i}"),
                "add_numbers",
                &args(json!({"a": i, "b": 1})),
            ));
        }
        r.push(say("42"));
        let (port, seen) = engine(r);
        let cut = AtomicBool::new(false);
        let (ok, _) = probe(port, "k", "m", Fit::default(), Probe::Typed, &cut).unwrap();
        let seen = seen.lock().unwrap();
        assert!(
            seen.last().unwrap()["tool_choice"] == "none",
            "the wrap-up was asked"
        );
        assert!(!ok);
    }

    #[test]
    fn recovery_needs_the_weather_in_the_answer() {
        let w = || calls("c1", "weather", &args(json!({"city": "Lisbon"})));
        let cut = AtomicBool::new(false);
        let (port, _) = engine(vec![w(), w(), say("Done.")]);
        let (ok, _) = probe(port, "k", "m", Fit::default(), Probe::Recovery, &cut).unwrap();
        assert!(!ok);
        let (port, _) = engine(vec![w(), w(), say("It is SUNNY.")]);
        let (ok, _) = probe(port, "k", "m", Fit::default(), Probe::Recovery, &cut).unwrap();
        assert!(ok);
    }

    #[test]
    fn an_old_entry_without_mode_is_checked_again() {
        let d = tempfile::tempdir().unwrap();
        let (f, model, eng) = (
            d.path().join("tool-check.json"),
            d.path().join("m.gguf"),
            d.path().join("llama-server"),
        );
        std::fs::write(&model, "model").unwrap();
        std::fs::write(&eng, "engine").unwrap();
        // what the first, shallow check kept: whether the model uses tools, no mode
        keep(&f, "m", &model, &eng, json!({"uses_tools": true}));
        assert_eq!(known_fit_in(&f, "m", &model, &eng), None);
    }

    #[test]
    fn the_fit_is_kept_with_its_stamp() {
        let d = tempfile::tempdir().unwrap();
        let (f, model, eng) = (
            d.path().join("tool-check.json"),
            d.path().join("m.gguf"),
            d.path().join("llama-server"),
        );
        std::fs::write(&model, "model").unwrap();
        std::fs::write(&eng, "engine").unwrap();
        let fit = Fit {
            mode: Mode::Constrained,
            ..Default::default()
        };
        let c = Checked {
            fit: Some(fit),
            per_second: Some(7.5),
        };
        remember_fit_in(&f, "m", &model, &eng, &c);
        assert_eq!(known_fit_in(&f, "m", &model, &eng), Some(Some(fit)));
        let saved: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(saved["m"]["mode"], "constrained");
        assert_eq!(saved["m"]["family"], "other");
        assert_eq!(saved["m"]["per_second"], 7.5);
        // the same path holding another file is another model
        let t = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&model)
            .unwrap()
            .set_modified(t)
            .unwrap();
        assert_eq!(known_fit_in(&f, "m", &model, &eng), None);
    }

    #[test]
    fn the_kept_checks_are_bounded() {
        let d = tempfile::tempdir().unwrap();
        let (f, model, eng) = (
            d.path().join("tool-check.json"),
            d.path().join("m.gguf"),
            d.path().join("llama-server"),
        );
        std::fs::write(&model, "model").unwrap();
        std::fs::write(&eng, "engine").unwrap();
        for i in 0..KEPT + 5 {
            keep(&f, &format!("m{i:03}"), &model, &eng, json!({}));
        }
        let c = Checked {
            fit: None,
            per_second: None,
        };
        remember_fit_in(&f, "last", &model, &eng, &c);
        assert_eq!(read(&f).len(), KEPT);
        assert_eq!(known_fit_in(&f, "last", &model, &eng), Some(None));
    }

    fn local(id: &str, sees: bool) -> LocalModel {
        LocalModel {
            id: id.into(),
            path: PathBuf::from(format!("/m/{id}.gguf")),
            mmproj: sees.then(|| PathBuf::from(format!("/m/{id}-mmproj.gguf"))),
            ctx: None,
            extra: vec![],
        }
    }

    #[test]
    fn work_model_prefers_the_work_role_then_qwen_then_gemma_for_eyes() {
        let all = [
            local("qwen3.6-35b-a3b-fast", true),
            local("gemma-4-26b-a4b", true),
            local("lfm3-1.7b", false),
        ];
        let work = BTreeMap::from([("work".to_string(), "lfm3-1.7b".to_string())]);
        let yes = |_: &str| Some(true);
        assert_eq!(
            work_model(&work, &all, yes, false).as_deref(),
            Some("lfm3-1.7b")
        );
        // the work model cannot see: Gemma looks
        assert_eq!(
            work_model(&work, &all, yes, true).as_deref(),
            Some("gemma-4-26b-a4b")
        );
        let none = BTreeMap::new();
        assert_eq!(
            work_model(&none, &all, yes, false).as_deref(),
            Some("qwen3.6-35b-a3b-fast")
        );
        // owner decision 6: Qwen3.6 failed, Gemma passed, eyes -> Gemma
        let qwen = BTreeMap::from([("work".to_string(), "qwen3.6-35b-a3b-fast".to_string())]);
        let gemma_only = |id: &str| Some(id == "gemma-4-26b-a4b");
        assert_eq!(
            work_model(&qwen, &all, gemma_only, true).as_deref(),
            Some("gemma-4-26b-a4b")
        );
        assert_eq!(
            work_model(&qwen, &all, yes, true).as_deref(),
            Some("qwen3.6-35b-a3b-fast")
        );
        // nothing passed
        assert_eq!(work_model(&qwen, &all, |_| Some(false), false), None);
        // a passed model that is not on this computer
        assert_eq!(work_model(&none, &all[2..], yes, false), None);
    }

    #[test]
    fn unchecked_never_counts() {
        let all = [local("qwen3.6-35b-a3b-fast", true)];
        let work = BTreeMap::from([("work".to_string(), "qwen3.6-35b-a3b-fast".to_string())]);
        assert_eq!(work_model(&work, &all, |_| None, false), None);
        assert_eq!(work_model(&work, &all, |_| None, true), None);
    }
}
