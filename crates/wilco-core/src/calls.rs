//! Tool calls a model wrote as text, and thinking it wrote in words.
//! Only ever given the model's own reply, never tool, page or document text.
use crate::work::Call;
use serde_json::Value;

/// Where text-written calls and thinking start. The first four are call markup.
pub const MARKERS: [&str; 5] = [
    "<tool_call>",
    "<|tool_call>",
    "<tool_sep>",
    "<function=",
    "<think>",
];
/// Longer text is not searched for calls: it reads as words.
const MAX_TEXT: usize = 64 * 1024;
/// Calls read from one reply at most (only the first runs).
const MAX_CALLS: usize = 4;

/// (thinking, the rest), read as the loop streams it: `<think>` opens only before any
/// words (later it is a mention), and an unclosed one makes everything after it
/// thinking. A lone `</think>` with no code before it ends thinking the chat template opened.
pub fn split_think(text: &str) -> (String, String) {
    const END: &str = "</think>";
    let (thinking, rest) = match text.trim_start().strip_prefix("<think>") {
        Some(r) => r.split_once(END).unwrap_or((r, "")),
        None => match text.split_once(END) {
            Some((t, r)) if !t.contains('`') && !t.contains("<think>") => (t, r),
            _ => ("", text),
        },
    };
    (thinking.to_string(), rest.to_string())
}

/// Mistral's call markup: `[TOOL_CALLS][{json}, ...]`.
pub const MISTRAL: &str = "[TOOL_CALLS]";

/// Whether `t` holds call markup of any family.
pub fn has_markup(t: &str) -> bool {
    MARKERS[..4].iter().chain(&[MISTRAL]).any(|m| t.contains(m))
}

/// (words left over, calls) from a reply that has no native calls. Tagged forms
/// (`<tool_call>{json}`, `<function=..>`, Gemma's `<|tool_call>call:..{json}`,
/// Mistral's `[TOOL_CALLS][{json}]`, its first item) keep
/// any name; a bare JSON object counts only as the whole reply and naming one of
/// `names`. Ids are empty. Reading stops at the first broken call; the rest stays words.
pub fn text_calls(words: &str, names: &[&str]) -> (String, Vec<Call>) {
    if words.len() > MAX_TEXT {
        return (words.to_string(), vec![]);
    }
    let (mut left, mut calls, mut t) = (String::new(), vec![], words);
    let (mut tagged, mut more) = (false, None);
    while calls.len() < MAX_CALLS {
        let Some((at, m)) = ["<tool_call>", "<|tool_call>", "<function=", MISTRAL]
            .iter()
            .filter_map(|m| t.find(m).map(|at| (at, *m)))
            .min()
        else {
            break;
        };
        tagged = true;
        let after = &t[at + m.len()..];
        let read = match m {
            "<tool_call>" if after.trim_start().starts_with("<function=") => {
                let a = after.trim_start();
                function(&a["<function=".len()..]).map(|(c, r)| (c, close(r, "</tool_call>")))
            }
            "<tool_call>" => hermes(after).map(|(c, r)| (c, close(r, "</tool_call>"))),
            "<|tool_call>" => gemma(after).map(|(c, r)| (c, close(r, "<tool_call|>"))),
            MISTRAL => mistral(after).map(|(c, second, r)| {
                more = second;
                (c, r)
            }),
            _ => function(after),
        };
        let Some((call, rest)) = read else { break };
        left.push_str(&t[..at]);
        calls.push(call);
        // a list's second call: the one-call note says it did not run
        calls.extend(more.take());
        t = rest;
    }
    left.push_str(t);
    if tagged {
        return (left, calls);
    }
    match bare(words, names) {
        Some(c) => (String::new(), vec![c]),
        None => (left, calls),
    }
}

fn call(name: &str, args: String) -> Call {
    Call {
        id: String::new(),
        name: name.trim().to_string(),
        args,
    }
}

/// Skips spaces and one closing `tag` after a call.
fn close<'a>(t: &'a str, tag: &str) -> &'a str {
    let t = t.trim_start();
    t.strip_prefix(tag).unwrap_or(t)
}

/// The byte length of the JSON object `t` starts with: braces counted outside strings.
fn object_len(t: &str) -> Option<usize> {
    if !t.starts_with('{') {
        return None;
    }
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for (i, b) in t.bytes().enumerate() {
        match b {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'{' if !quoted => depth += 1,
            b'}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// `{"name":..,"arguments":..}` (or `parameters`) as a call; `want_args` needs one of them.
fn json_call(t: &str, want_args: bool) -> Option<Call> {
    let v: Value = serde_json::from_str(t).ok()?;
    let name = v.get("name")?.as_str()?;
    let args = match v.get("arguments").or_else(|| v.get("parameters")) {
        None if want_args => return None,
        None => "{}".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(a) => a.to_string(),
    };
    Some(call(name, args))
}

/// After `<tool_call>`: a JSON object, maybe slightly broken (see [`loose`]).
fn hermes(t: &str) -> Option<(Call, &str)> {
    let t = t.trim_start();
    let n = object_len(t)?;
    let o = &t[..n];
    Some((json_call(o, false).or_else(|| loose(o))?, &t[n..]))
}

/// A call object `repair_json` can mend: the name from the mended copy, the arguments
/// object as written, so the loop's repair fixes it and tells the model.
fn loose(o: &str) -> Option<Call> {
    let mended = crate::repair::repair_json(o)?;
    let mut c = json_call(&mended.to_string(), false)?;
    let top = mended.get("arguments").or_else(|| mended.get("parameters"));
    // the written object that mends to the call's own arguments, not one nested deeper
    let written = ["\"arguments\"", "\"parameters\""].iter().find_map(|k| {
        o.match_indices(k).find_map(|(i, _)| {
            let r = o[i + k.len()..]
                .trim_start()
                .strip_prefix(':')?
                .trim_start();
            let a = &r[..object_len(r)?];
            (crate::repair::repair_json(a).as_ref() == top).then_some(a)
        })
    });
    if let Some(a) = written {
        c.args = a.to_string();
    }
    Some(c)
}

/// After `<function=`: `NAME><parameter=K>V</parameter>...</function>`, values as
/// strings; the closing tag may be missing at the end.
fn function(t: &str) -> Option<(Call, &str)> {
    let (name, mut t) = t.split_once('>')?;
    if name.trim().is_empty() || name.contains(['<', '\n']) {
        return None;
    }
    let mut args = serde_json::Map::new();
    loop {
        t = t.trim_start();
        if t.is_empty() {
            break;
        }
        if let Some(r) = t.strip_prefix("</function>") {
            t = r;
            break;
        }
        let (key, r) = t.strip_prefix("<parameter=")?.split_once('>')?;
        let (value, r) = r.split_once("</parameter>")?;
        let value = value.strip_prefix('\n').unwrap_or(value);
        let value = value.strip_suffix('\n').unwrap_or(value);
        args.insert(key.trim().to_string(), Value::String(value.to_string()));
        t = r;
    }
    Some((call(name, Value::Object(args).to_string()), t))
}

/// After `[TOOL_CALLS]`: a JSON list of call objects; (the first, the second, the text
/// after the list). Later items are skipped; a broken item stops the read there.
fn mistral(t: &str) -> Option<(Call, Option<Call>, &str)> {
    let (c, mut t) = hermes(t.trim_start().strip_prefix('[')?)?;
    let mut second = None;
    while let Some(r) = t.trim_start().strip_prefix(',') {
        let Some((c, r)) = hermes(r) else {
            // a broken item: the rest of the list goes, so none of it shows as words
            let rest = t.find(']').map_or(t, |i| &t[i + 1..]);
            return Some((c, second, rest));
        };
        second = second.or(Some(c));
        t = r;
    }
    Some((c, second, close(t, "]")))
}

/// After `<|tool_call>`: `call:NAME{json}`; the arguments stay as written.
fn gemma(t: &str) -> Option<(Call, &str)> {
    let t = t.trim_start().strip_prefix("call:")?;
    let at = t.find('{')?;
    let name = t[..at].trim();
    if name.is_empty() || name.contains(|c: char| c.is_whitespace() || c == '<') {
        return None;
    }
    let n = object_len(&t[at..])?;
    Some((call(name, t[at..at + n].to_string()), &t[at + n..]))
}

/// The whole reply as one JSON call, maybe in a ```json fence, naming one of `names`.
fn bare(words: &str, names: &[&str]) -> Option<Call> {
    let mut t = words.trim();
    if let Some(r) = t.strip_prefix("```") {
        let (line, r) = r.split_once('\n')?;
        if !matches!(line.trim(), "" | "json") {
            return None;
        }
        t = r.trim_end().strip_suffix("```")?.trim();
    }
    if object_len(t)? != t.len() {
        return None;
    }
    json_call(t, true).filter(|c| names.contains(&c.name.as_str()))
}

/// The opening of [`tiny_block`].
pub const TINY: &str = "To use a tool, write one line that starts with $, then stop and wait for its result. Example: $ read_pages file=\"notes.pdf\" from=4. Use one tool at a time. When you are done, answer in plain words with no $ line.";
/// Words in one tool line of [`tiny_block`] at most.
pub const TOOL_LINE_WORDS: usize = 20;

/// What a tiny model is told instead of tool schemas: [`TINY`], a line per fenced arg,
/// then one line per tool, `name: description. Args: a (string), b (integer).`, cut to
/// [`TOOL_LINE_WORDS`] (the description gives way first).
pub fn tiny_block(specs: &[Value], fenced: &[(String, String)]) -> String {
    let mut out = TINY.to_string();
    // five lines keep the block within 120 words
    for (tool, arg) in fenced.iter().take(5) {
        out += &format!(" For {tool}, put the {arg} in a fenced block right after the $ line.");
    }
    for s in specs {
        let f = &s["function"];
        let name = f["name"].as_str().unwrap_or("");
        let props = f["parameters"]["properties"].as_object();
        let args: Vec<String> = props
            .into_iter()
            .flatten()
            .map(|(k, v)| match v["enum"].as_array() {
                // a choice shows its values, so a cut description never hides them
                Some(e) => {
                    let e: Vec<&str> = e.iter().filter_map(|x| x.as_str()).collect();
                    format!("{k} (one of: {})", e.join(", "))
                }
                None => format!("{k} ({})", v["type"].as_str().unwrap_or("text")),
            })
            .collect();
        let args = match args.is_empty() {
            true => String::new(),
            false => format!(" Args: {}.", args.join(", ")),
        };
        let desc = f["description"].as_str().unwrap_or("");
        let room = TOOL_LINE_WORDS.saturating_sub(1 + args.split_whitespace().count());
        let desc: Vec<&str> = desc.split_whitespace().take(room).collect();
        let desc = desc.join(" ");
        let desc = desc.trim_end_matches('.');
        let line = match desc.is_empty() {
            true => format!("{name}:{args}"),
            false => format!("{name}: {desc}.{args}"),
        };
        let line: Vec<&str> = line.split_whitespace().take(TOOL_LINE_WORDS).collect();
        out += "\n";
        out += &line.join(" ");
    }
    out
}

/// A tiny model's call: the first line that starts with `$ ` (outside a code block) and
/// names one of `names` (as repair would read it), `$ name key=value ...`; a fenced block
/// right after it fills the tool's arg in `fenced` (tool, arg). Any other `$` line (a shell
/// command, a price) is words. What follows the call goes: the model was told to stop and
/// wait. The byte range of its line and block, and the call; its id is empty.
pub(crate) fn dollar_call(
    words: &str,
    names: &[&str],
    fenced: &[(String, String)],
) -> Option<(std::ops::Range<usize>, Call)> {
    if words.len() > MAX_TEXT {
        return None;
    }
    let mut fences = 0;
    let mut at = 0;
    for line in words.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let t = line.trim_start_matches([' ', '\t']);
        if t.starts_with("```") {
            fences += 1;
        }
        let Some(rest) = t.strip_prefix("$ ").filter(|_| fences % 2 == 0) else {
            continue;
        };
        let rest = rest.trim_end_matches(['\n', '\r']);
        let (name, pairs) = rest.split_once([' ', '\t']).unwrap_or((rest, ""));
        let first = name.chars().next().unwrap_or(' ');
        if !(first.is_ascii_alphabetic() || first == '_')
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
            || crate::repair::tool_name(name, names).is_none()
        {
            continue;
        }
        let mut args = pairs_of(pairs);
        let mut end = start + line.trim_end_matches(['\n', '\r']).len();
        let arg = fenced.iter().find(|(t, _)| t == name).map(|(_, a)| a);
        if let Some((block, to)) = arg.and_then(|_| block_after(&words[at..])) {
            args.insert(arg?.clone(), Value::String(block));
            end = at + to;
        }
        let at = start + (line.len() - t.len());
        return Some((at..end, call(name, Value::Object(args).to_string())));
    }
    None
}

/// `$ name key=value ...` from a call's JSON arguments, on one line: strings are quoted
/// (`\"`, `\\`), numbers and true/false bare, anything else as quoted JSON.
// shortcut: a line break inside a value becomes a space; the view of a call made without
// a `$` line only, the args the tool got stay as they were
pub fn dollar_line(name: &str, args: &Value) -> String {
    let mut out = format!("$ {name}");
    for (k, v) in args.as_object().into_iter().flatten() {
        let v = match v {
            Value::Number(_) | Value::Bool(_) => v.to_string(),
            Value::String(s) => quoted(s),
            v => quoted(&v.to_string()),
        };
        out += &format!(" {k}={v}");
    }
    out
}

fn quoted(s: &str) -> String {
    let s = s.replace('\\', "\\\\").replace('"', "\\\"");
    let s: Vec<&str> = s.split_whitespace().collect();
    format!("\"{}\"", s.join(" "))
}

/// `key=value` pairs: a double-quoted value may hold spaces and `\"` or `\\`; a value
/// that reads as a JSON number is one, else a string. Words without `=` are skipped.
fn pairs_of(t: &str) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let mut cs = t.chars().peekable();
    loop {
        while cs.next_if(|c| c.is_whitespace()).is_some() {}
        let key: String =
            std::iter::from_fn(|| cs.next_if(|c| !c.is_whitespace() && *c != '=')).collect();
        if key.is_empty() && cs.peek().is_none() {
            return out;
        }
        if cs.next_if_eq(&'=').is_none() {
            continue;
        }
        let value = if cs.next_if_eq(&'"').is_some() {
            let mut v = String::new();
            while let Some(c) = cs.next() {
                match c {
                    '"' => break,
                    '\\' if matches!(cs.peek(), Some('"' | '\\')) => v.extend(cs.next()),
                    c => v.push(c),
                }
            }
            Value::String(v)
        } else {
            let v: String = std::iter::from_fn(|| cs.next_if(|c| !c.is_whitespace())).collect();
            serde_json::from_str::<serde_json::Number>(&v).map_or(Value::String(v), Value::Number)
        };
        if !key.is_empty() {
            out.insert(key, value);
        }
    }
}

/// A fenced block that starts `t` after blank lines: its text and the byte end of its
/// closing line (or of `t` when it is not closed).
fn block_after(t: &str) -> Option<(String, usize)> {
    let mut lines = t.split_inclusive('\n');
    let mut at = 0;
    let open = lines.find(|l| {
        at += l.len();
        !l.trim().is_empty()
    })?;
    // as in CommonMark: only a fence at least as long as the opening one closes the block
    let ticks = open.trim_start().bytes().take_while(|&b| b == b'`').count();
    if ticks < 3 {
        return None;
    }
    let mut body = String::new();
    for l in lines {
        let close = l.trim();
        if close.len() >= ticks && close.bytes().all(|b| b == b'`') {
            return Some((
                body.trim_end_matches(['\n', '\r']).to_string(),
                at + l.trim_end().len(),
            ));
        }
        at += l.len();
        body.push_str(l);
    }
    Some((body.trim_end_matches(['\n', '\r']).to_string(), t.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn one(words: &str) -> (String, String, String) {
        let (w, c) = text_calls(words, &[]);
        assert_eq!(c.len(), 1, "{words}");
        (w, c[0].name.clone(), c[0].args.clone())
    }

    #[test]
    fn hermes_call_is_read() {
        let (w, c) = text_calls(
            "<tool_call>{\"name\":\"open_link\",\"arguments\":{\"url\":\"a\"}}</tool_call>",
            &[],
        );
        assert_eq!(
            (w.as_str(), c[0].name.as_str(), c[0].args.as_str()),
            ("", "open_link", "{\"url\":\"a\"}")
        );
        assert_eq!(c[0].id, "");
        // the closing tag may be missing at the end; braces inside strings do not count
        assert_eq!(
            one("<tool_call>\n{\"name\": \"a\", \"arguments\": {\"t\": \"}{\\\"\"}}"),
            ("".into(), "a".into(), "{\"t\":\"}{\\\"\"}".into())
        );
        // arguments given as a string stay as they are; none is {}
        assert_eq!(
            one("<tool_call>{\"name\":\"a\",\"arguments\":\"{\\\"x\\\":1}\"}</tool_call>").2,
            "{\"x\":1}"
        );
        assert_eq!(one("<tool_call>{\"name\":\"a\"}</tool_call>").2, "{}");
    }

    #[test]
    fn a_hermes_call_with_broken_json_is_read_for_repair() {
        // the arguments stay as written, so repair fixes them and says so
        assert_eq!(
            one("<tool_call>{\"name\":\"a\",\"arguments\":{\"n\":1,}}</tool_call>"),
            ("".into(), "a".into(), "{\"n\":1,}".into())
        );
        // the break outside the arguments: they are whole
        assert_eq!(
            one("<tool_call>{name: \"a\", \"parameters\": {\"n\": 1}}</tool_call>").2,
            "{\"n\": 1}"
        );
        assert_eq!(one("<tool_call>{\"name\":\"a\",}</tool_call>").2, "{}");
        // only the call's own arguments key counts, not one nested inside
        assert_eq!(
            one("<tool_call>{\"name\":\"a\",\"m\":{\"arguments\":{\"z\":0}},\"arguments\":{\"n\":1,}}</tool_call>").2,
            "{\"n\":1,}"
        );
    }

    #[test]
    fn function_tag_call_is_read() {
        let (w, n, a) = one("<function=read_pages><parameter=file>a.pdf</parameter><parameter=from>4</parameter></function>");
        assert_eq!((w.as_str(), n.as_str()), ("", "read_pages"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&a).unwrap(),
            serde_json::json!({"file": "a.pdf", "from": "4"})
        );
        // Qwen coder: inside <tool_call>, values on their own lines
        let (w, n, a) = one("Sure. <tool_call>\n<function=look>\n<parameter=q>\nx < y\n</parameter>\n</function>\n</tool_call> ok");
        assert_eq!((w.as_str(), n.as_str()), ("Sure.  ok", "look"));
        assert_eq!(a, "{\"q\":\"x < y\"}");
    }

    #[test]
    fn gemma_call_is_read() {
        assert_eq!(
            one("<|tool_call>call:what_time_is_it{}<tool_call|>"),
            ("".into(), "what_time_is_it".into(), "{}".into())
        );
        assert_eq!(one("<|tool_call>call:a{\"b\":1}").2, "{\"b\":1}");
    }

    #[test]
    fn mistral_call_is_read() {
        assert_eq!(
            one("[TOOL_CALLS][{\"name\":\"look\",\"arguments\":{}}]"),
            ("".into(), "look".into(), "{}".into())
        );
        // the second item comes too, so the one-call note says it did not run; a third
        // is skipped, and the rest of the list is not left as words
        let (w, c) = text_calls(
            "[TOOL_CALLS] [{\"name\":\"a\",\"arguments\":{\"x\":\"]\"}}, {\"name\":\"b\"}, {\"name\":\"c\"}] ok",
            &[],
        );
        assert_eq!((w.as_str(), c.len()), (" ok", 2));
        assert_eq!(
            (c[0].name.as_str(), c[0].args.as_str()),
            ("a", "{\"x\":\"]\"}")
        );
        assert_eq!(c[1].name, "b");
        // a broken later item stops the read there; the first call stays
        let (w, c) = text_calls("[TOOL_CALLS][{\"name\":\"a\"}, {\"name\": ] ok", &[]);
        assert_eq!(c.len(), 1);
        // and no piece of the broken item is left as words
        assert_eq!(w, " ok");
        assert_eq!(c[0].name, "a");
        // the family's own example reads as a call
        let ex = crate::fit::family_block(crate::fit::Family::Mistral).unwrap();
        assert!(ex.contains("[TOOL_CALLS][{\"name\": \"tool_name\""));
    }

    #[test]
    fn bare_json_call_needs_an_offered_name() {
        let j = "```json\n{\"name\":\"look\",\"arguments\":{}}\n```";
        let (w, c) = text_calls(j, &["look"]);
        assert_eq!((w.as_str(), c.len(), c[0].name.as_str()), ("", 1, "look"));
        assert_eq!(text_calls(j, &["click"]), (j.to_string(), vec![]));
        let j = " {\"name\":\"look\",\"parameters\":{\"a\":1}} ";
        assert_eq!(text_calls(j, &["look"]).1[0].args, "{\"a\":1}");
        // no arguments, or more than the object: an answer, not a call
        for j in [
            "{\"name\":\"look\"}",
            "{\"name\":\"look\",\"arguments\":{}} and more",
        ] {
            assert_eq!(text_calls(j, &["look"]), (j.to_string(), vec![]));
        }
    }

    #[test]
    fn tool_sep_alone_and_broken_markup_parse_to_nothing() {
        for t in [
            "<tool_sep>",
            "<tool_call>not json",
            "<tool_call>{\"name\":",
            "<|tool_call>call:{}",
        ] {
            assert_eq!(text_calls(t, &["a"]), (t.to_string(), vec![]), "{t}");
        }
    }

    #[test]
    fn huge_or_hostile_text_is_quick_and_reads_as_words() {
        let t = std::time::Instant::now();
        let deep = format!("<tool_call>{}", "{".repeat(60_000));
        assert_eq!(text_calls(&deep, &["a"]), (deep.clone(), vec![]));
        let bare = "{".repeat(60_000);
        assert_eq!(text_calls(&bare, &["a"]).1, vec![]);
        let many = "<tool_call>{".repeat(5_000);
        assert!(many.len() < MAX_TEXT);
        assert_eq!(text_calls(&many, &["a"]).1, vec![]);
        let params = format!("<function=a>{}", "<parameter=k>".repeat(4_000));
        assert_eq!(text_calls(&params, &["a"]).1, vec![]);
        let calls = "<tool_call>{\"name\":\"a\"}</tool_call>".repeat(1_500);
        assert!(calls.len() < MAX_TEXT);
        assert_eq!(text_calls(&calls, &["a"]).1.len(), MAX_CALLS);
        assert!(
            t.elapsed() < std::time::Duration::from_millis(500),
            "{:?}",
            t.elapsed()
        );
        let big = format!("<tool_call>{{\"name\":\"a\"}}{}", " ".repeat(MAX_TEXT));
        assert_eq!(text_calls(&big, &["a"]).1, vec![]);
    }

    #[test]
    fn think_is_split_off() {
        assert_eq!(
            split_think("<think>hm</think>Hi"),
            ("hm".into(), "Hi".into())
        );
        assert_eq!(split_think("Hi"), ("".into(), "Hi".into()));
        // a lone end tag: the template opened the thinking
        assert_eq!(split_think("hm</think>Hi"), ("hm".into(), "Hi".into()));
        assert_eq!(
            split_think("a</think>b</think>c"),
            ("a".into(), "b</think>c".into())
        );
        // after words, or after code, the tags are a mention
        for t in [
            "The <think> tag.",
            "Use `</think>` here",
            "x <think>y</think>",
        ] {
            assert_eq!(split_think(t), ("".into(), t.into()), "{t}");
        }
    }

    #[test]
    fn unclosed_think_is_all_thinking() {
        assert_eq!(split_think("<think>hm"), ("hm".into(), "".into()));
    }

    fn args(c: &Call) -> Value {
        serde_json::from_str(&c.args).unwrap()
    }

    /// The tools these tests offer.
    const OFFERED: [&str; 7] = [
        "read_pages",
        "say",
        "what_time_is_it",
        "edit_file",
        "a",
        "b",
        "e",
    ];

    /// (words before the call, calls) as the loop reads a tiny reply.
    fn dollar_calls(words: &str, fenced: &[(String, String)]) -> (String, Vec<Call>) {
        match dollar_call(words, &OFFERED, fenced) {
            Some((at, c)) => (words[..at.start].to_string(), vec![c]),
            None => (words.to_string(), vec![]),
        }
    }

    #[test]
    fn a_dollar_line_is_a_call() {
        let (w, c) = dollar_calls(
            "I'll read it.\n$ read_pages file=\"my notes.pdf\" from=4",
            &[],
        );
        assert_eq!(w, "I'll read it.\n");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "read_pages");
        assert_eq!(c[0].id, "");
        assert_eq!(args(&c[0]), json!({"file": "my notes.pdf", "from": 4}));
        // escapes, unquoted words, a bare name, spaces before the $
        let (_, c) = dollar_calls("  $ say text=\"a \\\"b\\\" \\\\ c\" mood=calm n=-1.5", &[]);
        assert_eq!(
            args(&c[0]),
            json!({"text": "a \"b\" \\ c", "mood": "calm", "n": -1.5})
        );
        let (w, c) = dollar_calls("$ what_time_is_it", &[]);
        assert_eq!((w.as_str(), args(&c[0])), ("", json!({})));
    }

    #[test]
    fn a_fenced_block_fills_its_arg() {
        let fenced = [("edit_file".to_string(), "new".to_string())];
        let t = "$ edit_file path=\"a.rs\" old=\"x\"\n```rust\nfn b() {}\n```\nNow it builds.";
        let (_, c) = dollar_calls(t, &fenced);
        assert_eq!(
            args(&c[0]),
            json!({"path": "a.rs", "old": "x", "new": "fn b() {}"})
        );
        // a tool with no fenced arg leaves the block alone
        let (_, c) = dollar_calls(t, &[]);
        assert_eq!(args(&c[0]), json!({"path": "a.rs", "old": "x"}));
        // an unclosed block runs to the end, blank lines kept inside
        let (_, c) = dollar_calls("$ edit_file\n\n```\na\n\nb", &fenced);
        assert_eq!(args(&c[0]), json!({"new": "a\n\nb"}));
    }

    #[test]
    fn a_longer_fence_holds_a_shorter_one() {
        let fenced = [("edit_file".to_string(), "new".to_string())];
        let t = "$ edit_file\n````md\na\n```\ninner\n```\n````\nafter";
        let (_, c) = dollar_calls(t, &fenced);
        assert_eq!(args(&c[0]), json!({"new": "a\n```\ninner\n```"}));
        let (at, _) = dollar_call(t, &OFFERED, &fenced).unwrap();
        assert!(t[at].ends_with("````"));
    }

    #[test]
    fn a_dollar_line_is_written_from_args_and_reads_back() {
        let a = json!({"file": "my \"n\" \\ x.pdf", "from": 4, "all": true, "tags": ["a b"]});
        let line = dollar_line("read_pages", &a);
        assert_eq!(
            line,
            "$ read_pages all=true file=\"my \\\"n\\\" \\\\ x.pdf\" from=4 tags=\"[\\\"a b\\\"]\""
        );
        let (_, c) = dollar_calls(&line, &[]);
        let back = args(&c[0]);
        assert_eq!((&back["file"], &back["from"]), (&a["file"], &a["from"]));
        // one line, always
        assert_eq!(dollar_line("w", &json!({"t": "a\nb"})), "$ w t=\"a b\"");
        assert_eq!(dollar_line("w", &json!({})), "$ w");
    }

    #[test]
    fn only_the_first_dollar_line_is_read_and_what_follows_goes() {
        let t = "$ a x=1\nResult of a: done\n$ b";
        let (w, c) = dollar_calls(t, &[]);
        assert_eq!((w.as_str(), c.len(), c[0].name.as_str()), ("", 1, "a"));
        let (at, call) = dollar_call(t, &OFFERED, &[]).unwrap();
        assert_eq!((&t[at.clone()], call.name.as_str()), ("$ a x=1", "a"));
    }

    #[test]
    fn a_bad_dollar_line_is_skipped_for_a_later_call() {
        let (w, c) = dollar_calls("It costs\n$ 5 a month.\n$ ls\n$ say text=hi", &[]);
        assert_eq!(w, "It costs\n$ 5 a month.\n$ ls\n");
        assert_eq!(c[0].name, "say");
        // a name repair can read is a call, written as the model wrote it
        let (_, c) = dollar_calls("$ Read-Pages file=a", &[]);
        assert_eq!(c[0].name, "Read-Pages");
    }

    #[test]
    fn dollar_text_that_is_no_call_is_words() {
        for t in [
            "It costs\n$ 20 a month.",
            "$5 is the price.",
            "Plain words.",
            "```\n$ press\n```",
            "$ ",
            "Use `$ press` to press.",
            "Run this:\n$ ls -la\nIt lists files.",
            "$ 5 a month",
        ] {
            assert_eq!(dollar_calls(t, &[]), (t.to_string(), vec![]), "{t}");
        }
    }

    #[test]
    fn hostile_dollar_text_is_quick() {
        let t = std::time::Instant::now();
        let quotes = format!("$ a k=\"{}", "\\\"".repeat(20_000));
        assert_eq!(dollar_calls(&quotes, &[]).1.len(), 1);
        let pairs = format!("$ a {}", "k=v ".repeat(10_000));
        assert_eq!(dollar_calls(&pairs, &[]).1.len(), 1);
        let fences = format!("$ e\n{}", "```\n".repeat(10_000));
        let f = [("e".to_string(), "t".to_string())];
        assert_eq!(dollar_calls(&fences, &f).1.len(), 1);
        let big = format!("$ a k=\"{}\"", "x".repeat(MAX_TEXT));
        assert_eq!(dollar_calls(&big, &[]).1, vec![]);
        assert!(
            t.elapsed() < std::time::Duration::from_millis(500),
            "{:?}",
            t.elapsed()
        );
    }
}
