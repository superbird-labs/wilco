//! Short notes that keep a small model on track: how many steps are used, a nudge
//! after a promise with no call, and the summary request when a limit hits.
use std::time::Duration;

/// Told once per job, only when the job has tools, after a reply that promises a
/// next step but calls no tool.
pub const FALSE_FINISH: &str =
    "You said what you would do next but called no tool. Call the tool now, or give your answer.";
/// The last request when turns, actions or time run out: tools off, a short summary.
pub const WRAP_UP: &str = "Stop here: no more tools. In a few sentences, say what you found, what you did, and what is left to do.";
/// The wrap-up turn's own time, apart from the job's.
pub const WRAP_TIME: Duration = Duration::from_secs(60);
/// The most words the harness adds to one tool answer.
pub const NOTE_WORDS: usize = 40;

/// From half of either budget, the one nearer its limit.
pub fn steps_note(
    turns: usize,
    max_turns: usize,
    actions: usize,
    max_actions: usize,
) -> Option<String> {
    let half = |n: usize, max: usize| max > 0 && n * 2 >= max;
    if !half(turns, max_turns) && !half(actions, max_actions) {
        return None;
    }
    // the larger share used, compared without division
    if max_actions > 0 && (max_turns == 0 || actions * max_turns > turns * max_actions) {
        Some(format!("Actions used: {actions} of {max_actions}."))
    } else {
        Some(format!("Steps used: {turns} of {max_turns}."))
    }
}

/// Words that, right after a promise, name a step a tool would take.
const ACTS: [&str; 36] = [
    "check",
    "open",
    "read",
    "look",
    "search",
    "call",
    "use",
    "run",
    "find",
    "fetch",
    "get",
    "try",
    "click",
    "press",
    "type",
    "take",
    "scroll",
    "go",
    "visit",
    "load",
    "write",
    "edit",
    "create",
    "save",
    "move",
    "list",
    "review",
    "examine",
    "verify",
    "inspect",
    "browse",
    "download",
    "start",
    "compute",
    "calculate",
    "query",
];
/// Words skipped between a promise and its step ("I will now first open...").
const FILLER: [&str; 7] = ["now", "first", "then", "next", "just", "quickly", "also"];

/// A short reply (at most three lines) whose last line promises a tool step
/// ("I will now open...", "Let me check..."): the promise must be followed by a
/// step word, so "I'll leave it there." is an answer.
pub fn false_finish(words: &str) -> bool {
    const PROMISES: [&str; 7] = [
        "i will now",
        "i'll now",
        "now i will",
        "next, i will",
        "next i will",
        "i am going to",
        "i'm going to",
    ];
    let lines: Vec<&str> = words.lines().filter(|l| !l.trim().is_empty()).collect();
    let Some(last) = lines.last().filter(|_| lines.len() <= 3) else {
        return false;
    };
    let l = last.trim().to_lowercase().replace('\u{2019}', "'");
    let acts_next = |rest: &str| {
        rest.split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .find(|w| !FILLER.contains(w))
            .is_some_and(|w| ACTS.contains(&w))
    };
    let after = PROMISES
        .iter()
        .filter_map(|p| l.find(p).map(|i| &l[i + p.len()..]))
        .chain(
            ["let me ", "i'll "]
                .iter()
                .filter_map(|p| l.strip_prefix(p)),
        );
    let promise = after.into_iter().any(acts_next);
    promise
        && !["let me know", "if you", "would you"]
            .iter()
            .any(|p| l.contains(p))
}

/// The notes after one tool answer, in this order, within [`NOTE_WORDS`]: when they
/// do not fit, ran-as drops its args (`ran_short`), then the steps note goes.
pub fn notes(
    ran: Option<&str>,
    ran_short: Option<&str>,
    one_call: Option<&str>,
    steps: Option<&str>,
    repeat: Option<&str>,
) -> Option<String> {
    notes_within(NOTE_WORDS, ran, ran_short, one_call, steps, repeat)
}

/// [`notes`] within `budget` words (less when the answer holds a left-out marker):
/// after the steps note, the one-call note goes, then ran-as; the repeat note stays.
pub fn notes_within(
    budget: usize,
    ran: Option<&str>,
    ran_short: Option<&str>,
    one_call: Option<&str>,
    steps: Option<&str>,
    repeat: Option<&str>,
) -> Option<String> {
    let tries = [
        [ran, one_call, steps, repeat],
        [ran_short, one_call, steps, repeat],
        [ran_short, one_call, None, repeat],
        [ran_short, None, None, repeat],
        [None, None, None, repeat],
    ];
    let words = |t: &[Option<&str>; 4]| -> usize {
        t.iter()
            .flatten()
            .map(|s| s.split_whitespace().count())
            .sum()
    };
    // the last try always fits: harness_texts_stay_short checks the longest notes
    let pick = tries
        .iter()
        .find(|t| words(t) <= budget)
        .unwrap_or(&tries[4]);
    debug_assert!(words(pick) <= budget, "notes over {budget} words");
    let n: Vec<&str> = pick.iter().flatten().copied().collect();
    (!n.is_empty()).then(|| n.join(" "))
}

/// [`notes_within`] with the plan line right after the steps note; when they do not
/// all fit, the plan line goes first.
pub fn notes_with_plan(
    budget: usize,
    ran: Option<&str>,
    ran_short: Option<&str>,
    one_call: Option<&str>,
    steps: Option<&str>,
    plan: Option<&str>,
    repeat: Option<&str>,
) -> Option<String> {
    let with = match (steps, plan) {
        (Some(s), Some(p)) => Some(format!("{s} {p}")),
        (s, p) => s.or(p).map(String::from),
    };
    let n = notes_within(budget, ran, ran_short, one_call, with.as_deref(), repeat);
    match plan {
        Some(p) if !n.as_deref().is_some_and(|n| n.contains(p)) => {
            notes_within(budget, ran, ran_short, one_call, steps, repeat)
        }
        _ => n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fit::Family;
    use crate::repair::{ran_as, ran_as_name, Fixed};
    use serde_json::json;

    fn words(s: &str) -> usize {
        s.split_whitespace().count()
    }

    #[test]
    fn a_load_note_beside_a_teaching_error_fits_forty_words() {
        use crate::repair::{teach_as, Miss};
        let load = crate::work::loaded_note("desk", &["a"; 40]);
        let specs = [
            json!({"type":"function","function":{"name":"press","parameters":{
            "type":"object","required":["x","y","z"],"properties":{
            "x":{"type":"string"},"y":{"type":"string"},"z":{"type":"string"}}}}}),
        ];
        let err = serde_json::from_str::<serde_json::Value>("{\"x\": \"never closed")
            .unwrap_err()
            .to_string();
        let s = |t: &str| t.to_string();
        let misses = [
            Miss::Missing {
                field: s("x"),
                ty: s("string"),
            },
            Miss::WrongType {
                field: s("x"),
                ty: s("string"),
                got: s("a number"),
            },
            // the model's own words are quoted as one word here: they are its text, not a note
            Miss::BadJson { err, sent: s("{x") },
        ];
        for m in &misses {
            for tiny in [false, true] {
                let teach = teach_as(m, "press", &specs, tiny);
                let all = format!("{load}\n\n{teach}");
                assert!(words(&all) <= NOTE_WORDS, "{} words: {all}", words(&all));
            }
        }
    }

    #[test]
    fn steps_show_from_half_the_budget() {
        assert_eq!(steps_note(5, 12, 0, 20), None);
        assert_eq!(
            steps_note(6, 12, 0, 20).as_deref(),
            Some("Steps used: 6 of 12.")
        );
        assert_eq!(
            steps_note(8, 40, 15, 20).as_deref(),
            Some("Actions used: 15 of 20.")
        );
        assert_eq!(
            steps_note(3, 40, 10, 20).as_deref(),
            Some("Actions used: 10 of 20.")
        );
        // a job with no actions allowed never counts them
        assert_eq!(steps_note(1, 12, 0, 0), None);
    }

    #[test]
    fn false_finish_is_a_promise_without_a_call() {
        assert!(false_finish("I found it.\nI will now open the file."));
        assert!(false_finish("Let me check the second page."));
        assert!(false_finish("I\u{2019}ll open it.\n\n"));
        assert!(false_finish("Next, I will read the totals."));
        assert!(!false_finish("Let me know if you want more."));
        assert!(!false_finish(
            "I'm going to need the file, if you can share it."
        ));
        assert!(!false_finish("The total is 42."));
        assert!(!false_finish("I will now open it.\nThe total is 42."));
        assert!(!false_finish(""));
        assert!(!false_finish("I'll leave it there."));
        assert!(!false_finish("I'm going to keep this short: 42."));
        // a long reply is an answer, whatever its last line says
        assert!(!false_finish(
            "One.\nTwo.\nThree.\nLet me check the second page."
        ));
        assert!(false_finish("One.\nTwo.\nLet me check the second page."));
    }

    #[test]
    fn notes_drop_args_then_steps_to_fit() {
        let (ran, short) = ("Ran as a with {}. Call it that way next time.", "Ran as a.");
        let steps = "Steps used: 6 of 12.";
        // all fit: args kept
        assert_eq!(
            notes(Some(ran), Some(short), None, Some(steps), None).as_deref(),
            Some("Ran as a with {}. Call it that way next time. Steps used: 6 of 12.")
        );
        let long = format!("{} words", "w ".repeat(36));
        let got = notes(Some(&long), Some(short), None, Some(steps), None).unwrap();
        assert_eq!(got, "Ran as a. Steps used: 6 of 12.");
        let got = notes(Some(&long), Some(short), None, Some(steps), Some(&long)).unwrap();
        assert_eq!(
            got,
            format!("Ran as a. {long}"),
            "the steps note goes before the repeat"
        );
        assert_eq!(notes(None, None, None, None, None), None);
        // a smaller budget: the one-call note goes before ran-as, the repeat stays
        let one = crate::work::ONE_CALL;
        let got = notes_within(12, Some(ran), Some(short), Some(one), Some(steps), None);
        assert_eq!(got.as_deref(), Some("Ran as a."));
        let got = notes_within(
            3,
            Some(ran),
            Some(short),
            Some(one),
            None,
            Some("Try else."),
        );
        assert_eq!(got.as_deref(), Some("Try else."));
    }

    #[test]
    fn the_plan_line_goes_first_when_notes_do_not_fit() {
        let (steps, plan) = ("Steps used: 6 of 12.", "Your plan: 0 of 2 done. Next: a.");
        assert_eq!(
            notes_with_plan(NOTE_WORDS, None, None, None, Some(steps), Some(plan), None).as_deref(),
            Some("Steps used: 6 of 12. Your plan: 0 of 2 done. Next: a.")
        );
        assert_eq!(
            notes_with_plan(NOTE_WORDS, None, None, None, None, Some(plan), None).as_deref(),
            Some(plan)
        );
        assert_eq!(
            notes_with_plan(6, None, None, None, Some(steps), Some(plan), None).as_deref(),
            Some(steps)
        );
    }

    #[test]
    fn harness_texts_stay_short() {
        assert!(words(FALSE_FINISH) <= 60);
        assert!(words(WRAP_UP) <= 60);
        assert!(words(crate::prune::SUMMARY_ASK) <= 60);
        for f in [Family::Qwen, Family::Gemma, Family::Mistral, Family::Llama] {
            assert!(words(crate::fit::family_block(f).unwrap()) <= 40);
        }
        // each is a message of its own, never beside a tool answer's notes
        assert!(words(crate::work::LONG) <= NOTE_WORDS);
        assert!(words(crate::work::DROPPED) <= NOTE_WORDS);
        // the worst notes one tool answer can get: a repaired call with long args, two
        // calls in the reply, the steps note, and any repeat note
        let f = Fixed {
            name: "what_time_is_it".into(),
            args: json!({ "q": "a ".repeat(200), "r": "b ".repeat(200) }),
            notes: vec!["fixed".into()],
        };
        let (ran, short) = (ran_as(&f).unwrap(), ran_as_name(&f).unwrap());
        let steps = steps_note(12, 12, 20, 20).unwrap();
        let one = crate::work::ONE_CALL;
        let repeats = [
            crate::guard::warning(crate::guard::STOP_AT - 1),
            crate::guard::again(crate::guard::STOP_AT),
            crate::work::CIRCLES.into(),
            crate::work::FAILING.into(),
        ];
        let alone = notes(Some(&ran), Some(&short), Some(one), Some(&steps), None).unwrap();
        assert!(words(&alone) <= NOTE_WORDS, "{alone}");
        assert!(
            alone.ends_with(&steps),
            "no repeat: the steps note stays: {alone}"
        );
        for r in &repeats {
            let got = notes(Some(&ran), Some(&short), Some(one), Some(&steps), Some(r)).unwrap();
            assert!(words(&got) <= NOTE_WORDS, "{} words: {got}", words(&got));
            assert!(got.starts_with(&short) && got.contains(one) && got.ends_with(r.as_str()));
        }
        // beside a left-out marker, the worst notes still fit
        let mark = crate::spill::MARK_WORDS;
        for r in &repeats {
            let got = notes_within(
                NOTE_WORDS - mark,
                Some(&ran),
                Some(&short),
                Some(one),
                Some(&steps),
                Some(r),
            )
            .unwrap();
            assert!(words(&got) + mark <= NOTE_WORDS, "{got}");
            assert!(got.ends_with(r.as_str()), "the repeat note stays: {got}");
        }
        // beside a marker, the one-call note fits with every repeat note
        for r in &repeats {
            let got = notes_within(NOTE_WORDS - mark, None, None, Some(one), None, Some(r));
            assert_eq!(got, Some(format!("{one} {r}")));
        }
        let alone = notes_within(
            NOTE_WORDS - mark,
            Some(&ran),
            Some(&short),
            Some(one),
            Some(&steps),
            None,
        )
        .unwrap();
        assert!(words(&alone) + mark <= NOTE_WORDS, "{alone}");
        let spec = crate::spill::read_more_spec();
        assert!(words(spec["function"]["description"].as_str().unwrap()) <= 15);
        let spec = crate::plan::plan_spec();
        assert!(words(spec["function"]["description"].as_str().unwrap()) <= 15);
        let spec = crate::work::answer_spec();
        assert!(words(spec["function"]["description"].as_str().unwrap()) <= 15);
        // the longest plan line, after the steps note, fits with room to spare
        let mut plan = crate::plan::Plan::default();
        plan.set(vec!["a ".repeat(100); 7]);
        let line = plan.line().unwrap();
        assert!(words(&line) <= 21, "{line}");
        assert!(words(&steps) + words(&line) <= NOTE_WORDS - mark);
        // the tiny-mode block: at most 120 words, then at most 20 per tool line
        let long = |name: &str, n: usize| {
            let props: serde_json::Map<String, serde_json::Value> = (0..n)
                .map(|i| (format!("arg{i}"), serde_json::json!({"type": "string"})))
                .collect();
            serde_json::json!({"type": "function", "function": {"name": name,
                "description": "word ".repeat(60),
                "parameters": {"type": "object", "properties": props}}})
        };
        let specs = [long("a", 0), long("b", 3), long("c", 30)];
        let fenced: Vec<(String, String)> = (0..9)
            .map(|i| (format!("tool_number_{i}"), "text".to_string()))
            .collect();
        let block = crate::calls::tiny_block(&specs, &fenced);
        let mut lines = block.lines();
        let head = lines.next().unwrap();
        assert!(head.starts_with(crate::calls::TINY));
        assert!(words(head) <= 120, "{} words: {head}", words(head));
        let tools: Vec<&str> = lines.collect();
        assert_eq!(tools.len(), 3);
        for l in &tools {
            assert!(words(l) <= 20, "{} words: {l}", words(l));
        }
        assert!(tools[1].ends_with("Args: arg0 (string), arg1 (string), arg2 (string)."));
        // load_tools: the fixed words within 15, each group one name and at most 12 words
        let line = "w ".repeat(12);
        let spec = crate::work::load_tools_spec(&[("desk", line.trim()), ("web", line.trim())]);
        let desc = spec["function"]["description"].as_str().unwrap();
        assert!(words(desc) <= 15 + 2 * 13, "{desc}");
        // a load note before a cut answer leaves room for every repeat note
        let names = ["a"; 40];
        let load = crate::work::loaded_note("desk", &names);
        assert!(words(&load) <= 11, "{load}");
        for r in &repeats {
            let budget = NOTE_WORDS - mark - words(&load);
            let got = notes_within(
                budget,
                Some(&ran),
                Some(&short),
                Some(one),
                Some(&steps),
                Some(r),
            )
            .unwrap();
            assert!(words(&load) + words(&got) + mark <= NOTE_WORDS, "{got}");
            assert!(got.ends_with(r.as_str()), "the repeat note stays: {got}");
        }
        // later tasks add their texts here
    }
}
