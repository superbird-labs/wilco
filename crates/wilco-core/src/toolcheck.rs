//! The tool check: one harmless tool call and its answer, to learn whether a
//! model can use tools through this engine. Remembered per model file and engine.
use crate::models::LocalModel;
use crate::work;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const TOOL: &str = "what_time_is_it";
/// The models that do jobs with tools, best first (as the work role's default).
const PREFER: [&str; 3] = ["qwen3.6-35b-a3b-fast", "qwen3.6-35b-a3b", "gemma-4-26b-a4b"];
const EYES: &str = "gemma-4-26b-a4b";

/// Asks `model` the time with one tool, then carries "09:00" back.
/// `Ok(true)` when it called the tool properly and then answered in words.
pub fn check(port: u16, key: &str, model: &str) -> Result<bool, String> {
    check_with(port, key, model, &AtomicBool::new(false))
}

/// [`check`] that ends at once with `Err("Stopped.")` when `cut` is raised.
pub fn check_with(port: u16, key: &str, model: &str, cut: &AtomicBool) -> Result<bool, String> {
    let spec = json!({"type": "function", "function": {
        "name": TOOL,
        "description": "Says the time now.",
        "parameters": {"type": "object", "properties": {}},
    }});
    let specs = [spec];
    let mut messages = vec![json!({"role": "user", "content": "What time is it? Use the tool."})];
    let ask = |messages: &[Value]| {
        let b = work::body(model, "", messages, &specs);
        let r = work::turn(port, key, &b, cut, &mut |_| {});
        // a cut reply says nothing about the model
        if cut.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("Stopped.".to_string());
        }
        r
    };
    let r = ask(&messages)?;
    let Some(c) = r.calls.first() else {
        return Ok(false);
    };
    let args = if c.args.trim().is_empty() {
        "{}"
    } else {
        &c.args
    };
    if r.finish.as_deref() != Some("tool_calls")
        || c.name != TOOL
        || serde_json::from_str::<Value>(args).is_err()
    {
        return Ok(false);
    }
    let id = if c.id.is_empty() { "call1" } else { &c.id };
    messages.push(
        json!({"role": "assistant", "content": r.words, "tool_calls": [{
            "id": id, "type": "function", "function": {"name": TOOL, "arguments": args},
        }]}),
    );
    messages.push(json!({"role": "tool", "tool_call_id": id, "content": "09:00"}));
    let r = ask(&messages)?;
    Ok(r.calls.is_empty()
        && !r.words.trim().is_empty()
        && !work::MARKUP.iter().any(|m| r.words.contains(m)))
}

fn file() -> PathBuf {
    crate::engines::data_root().join("tool-check.json")
}

/// What the check said about `id`, while its model file and the engine are unchanged.
pub fn known(id: &str, model: &Path, engine: &Path) -> Option<bool> {
    known_in(&file(), id, model, engine)
}

pub fn remember(id: &str, model: &Path, engine: &Path, uses_tools: bool) {
    remember_in(&file(), id, model, engine, uses_tools)
}

/// Nanoseconds since 1970 of a file's last change.
fn modified(p: &Path) -> Option<u64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as u64)
}

/// What a check is stored with; a different stamp makes it unknown again.
fn stamp(model: &Path, engine: &Path) -> Option<Value> {
    Some(json!({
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

fn known_in(file: &Path, id: &str, model: &Path, engine: &Path) -> Option<bool> {
    let mut e = read(file).remove(id)?;
    let uses = e.as_object_mut()?.remove("uses_tools")?.as_bool();
    (Some(e) == stamp(model, engine)).then_some(uses).flatten()
}

fn remember_in(file: &Path, id: &str, model: &Path, engine: &Path, uses_tools: bool) {
    let Some(mut e) = stamp(model, engine) else {
        return;
    };
    e["uses_tools"] = uses_tools.into();
    let mut all = read(file);
    all.insert(id.into(), e);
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
    fn a_model_that_calls_and_answers_passes() {
        let (port, seen) = engine(vec![calls("c1", TOOL, "{}"), say("It is nine.")]);
        assert_eq!(check(port, "k", "m"), Ok(true));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0]["tools"][0]["function"]["name"], TOOL);
        assert_eq!(seen[0]["parallel_tool_calls"], false);
        let m = seen[1]["messages"].as_array().unwrap();
        let back = m.iter().find(|m| m["role"] == "tool").unwrap();
        assert_eq!(back["content"], "09:00");
        assert_eq!(back["tool_call_id"], "c1");
    }

    #[test]
    fn a_stopped_check_ends_at_once() {
        let (port, _) = engine(vec![format!("\0\0{}", calls("c1", TOOL, "{}"))]);
        let cut = std::sync::Arc::new(AtomicBool::new(false));
        let c2 = cut.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            c2.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let t = std::time::Instant::now();
        assert_eq!(check_with(port, "k", "m", &cut), Err("Stopped.".into()));
        assert!(t.elapsed() < std::time::Duration::from_millis(1000));
    }

    #[test]
    fn raw_markup_fails() {
        // the call written as words: no tool_calls finish
        let (port, _) = engine(vec![say(
            "<tool_call>{\"name\":\"what_time_is_it\"}</tool_call>",
        )]);
        assert_eq!(check(port, "k", "m"), Ok(false));
        // a proper call, then markup instead of an answer
        let (port, _) = engine(vec![
            calls("c1", TOOL, "{}"),
            say("<tool_call>again</tool_call>"),
        ]);
        assert_eq!(check(port, "k", "m"), Ok(false));
    }

    #[test]
    fn bad_json_args_fail() {
        let (port, seen) = engine(vec![calls("c1", TOOL, "{bad")]);
        assert_eq!(check(port, "k", "m"), Ok(false));
        assert_eq!(seen.lock().unwrap().len(), 1, "no second request");
        let (port, _) = engine(vec![calls("c1", "what_day_is_it", "{}")]);
        assert_eq!(check(port, "k", "m"), Ok(false));
    }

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
        assert_eq!(known_in(&f, "m", &model, &eng), None);
        remember_in(&f, "m", &model, &eng, true);
        assert_eq!(known_in(&f, "m", &model, &eng), Some(true));
        remember_in(&f, "other", &model, &eng, false);
        assert_eq!(known_in(&f, "other", &model, &eng), Some(false));
        assert_eq!(known_in(&f, "m", &model, &eng), Some(true));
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
        assert_eq!(known_in(&f, "m", &model, &eng), None);
        remember_in(&f, "m", &model, &eng, true);
        later(&eng);
        assert_eq!(known_in(&f, "m", &model, &eng), None);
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
