//! Quiet repair of a tool call: the name spelled another way, broken JSON, and
//! loose argument types, fixed only toward the same tool and its schema.
use crate::work::Call;
use serde_json::{Map, Value};

/// Argument text longer than this is only parsed as it is, never repaired.
const MAX_ARGS: usize = 64 * 1024;
/// Longer names are never a spelling of an offered one, and are cut to this when shown.
pub const MAX_NAME: usize = 64;
/// Nesting deeper than this is refused (serde_json stops at 128 anyway).
const MAX_DEPTH: usize = 64;

/// A call as it will run; `notes` say what was fixed and are empty when nothing was.
#[derive(Debug, Clone, PartialEq)]
pub struct Fixed {
    pub name: String,
    pub args: Value,
    pub notes: Vec<String>,
}

/// Why a call cannot run.
#[derive(Debug, Clone, PartialEq)]
pub enum Miss {
    NoName,
    Unknown {
        name: String,
        near: Option<String>,
    },
    BadJson {
        err: String,
        sent: String,
    },
    Missing {
        field: String,
        ty: String,
    },
    WrongType {
        field: String,
        ty: String,
        got: String,
    },
}

/// The call as one of `specs` (`{"type":"function","function":{"name","parameters"}}`)
/// will run it: its name spelled as offered, its arguments repaired and typed.
pub fn fix(call: &Call, specs: &[Value]) -> Result<Fixed, Miss> {
    if call.name.trim().is_empty() {
        return Err(Miss::NoName);
    }
    let names: Vec<&str> = specs
        .iter()
        .filter_map(|s| s["function"]["name"].as_str())
        .collect();
    let name = tool_name(&call.name, &names).ok_or_else(|| Miss::Unknown {
        name: call.name.chars().take(MAX_NAME).collect(),
        near: near(&call.name, &names),
    })?;
    let params = specs
        .iter()
        .find(|s| s["function"]["name"] == name.as_str())
        .map_or(Value::Null, |s| s["function"]["parameters"].clone());
    let mut notes = vec![];
    if name != call.name {
        notes.push("name".to_string());
    }
    let text = call.args.trim();
    let mut args = if text.is_empty() {
        Value::Object(Map::new())
    } else {
        match serde_json::from_str::<Value>(text) {
            Ok(v) if v.is_object() => v,
            strict => {
                let v = repair_json(text).ok_or_else(|| Miss::BadJson {
                    err: strict.map_or_else(|e| e.to_string(), |_| "it is not an object".into()),
                    sent: text.chars().take(200).collect(),
                })?;
                notes.push("JSON".to_string());
                v
            }
        }
    };
    // {"name": this tool, "arguments": {...}}: the call wrapped in itself
    let takes_name = params["properties"].get("name").is_some();
    if let Some(inner) = unwrap(&args, &name, &names, takes_name) {
        args = inner;
        notes.push("wrapped".to_string());
    }
    notes.extend(coerce(&mut args, &params)?);
    Ok(Fixed { name, args, notes })
}

/// The arguments of `{"name": name, "arguments": {...}}` (also `parameters`), when
/// the inner name spells `name` among all offered `names`.
fn unwrap(args: &Value, name: &str, names: &[&str], takes_name: bool) -> Option<Value> {
    let o = args.as_object().filter(|o| o.len() == 2 && !takes_name)?;
    if tool_name(o.get("name")?.as_str()?, names).as_deref() != Some(name) {
        return None;
    }
    match o.get("arguments").or_else(|| o.get("parameters"))? {
        Value::String(s) => serde_json::from_str::<Value>(s)
            .ok()
            .filter(Value::is_object),
        v => Some(v.clone()).filter(Value::is_object),
    }
}

/// The one offered name `name` spells: the same after lowercasing, `-` and spaces as
/// `_`, and dropping `functions.`, `tools.` or a trailing `_tool`; else, for names of
/// 4 or more characters, the one name a single added or dropped letter away when no
/// other is within 2 edits. A changed letter is another word and never matches.
pub fn tool_name(name: &str, names: &[&str]) -> Option<String> {
    if name.len() > MAX_NAME {
        return None;
    }
    if names.contains(&name) {
        return Some(name.to_string());
    }
    let norm = |s: &str| {
        let s = s.trim().to_lowercase().replace(['-', ' '], "_");
        let s = s
            .strip_prefix("functions.")
            .or_else(|| s.strip_prefix("tools."))
            .unwrap_or(&s);
        s.strip_suffix("_tool").unwrap_or(s).to_string()
    };
    let want = norm(name);
    let offered: Vec<(String, &str)> = names
        .iter()
        .filter(|n| n.len() <= MAX_NAME)
        .map(|n| (norm(n), *n))
        .collect();
    let one = |hits: Vec<&str>| (hits.len() == 1).then(|| hits[0].to_string());
    let same: Vec<&str> = offered
        .iter()
        .filter(|(n, _)| *n == want)
        .map(|o| o.1)
        .collect();
    if !same.is_empty() {
        return one(same);
    }
    if want.chars().count() < 4 {
        return None;
    }
    let near: Vec<&(String, &str)> = offered
        .iter()
        .filter(|(n, _)| edits(n, &want) <= 2)
        .collect();
    match near[..] {
        [(n, o)] if n.chars().count() >= 4 && one_letter(n, &want) => Some(o.to_string()),
        _ => None,
    }
}

/// The offered name closest to `name`, within 3 edits and half its length: a hint
/// for the model, never run.
fn near(name: &str, names: &[&str]) -> Option<String> {
    if name.len() > MAX_NAME {
        return None;
    }
    let name = name.to_lowercase();
    let most = 3.min(name.chars().count() / 2);
    names
        .iter()
        .filter(|n| n.len() <= MAX_NAME)
        .map(|n| (edits(&n.to_lowercase(), &name), *n))
        .filter(|(d, _)| *d <= most)
        .min_by_key(|(d, _)| *d)
        .map(|(_, n)| n.to_string())
}

/// `a` and `b` differ by one added or dropped character.
fn one_letter(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (long, short) = if a.len() > b.len() { (a, b) } else { (b, a) };
    long.len() == short.len() + 1
        && (0..long.len()).any(|i| long[..i] == short[..i] && long[i + 1..] == short[i..])
}

/// Levenshtein distance (inputs are at most `MAX_NAME` bytes).
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let here = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(here + 1);
            prev = here;
        }
    }
    row[b.len()]
}

/// A JSON object from argument text a model got slightly wrong: a code fence around
/// it, Python `True`/`False`/`None`, trailing commas, raw control characters in
/// strings, bare keys, Gemma's `<|"|>` quotes, and missing closing `}`, `]` or `"`.
/// Anything else, or a result that is not an object, is `None`.
pub fn repair_json(text: &str) -> Option<Value> {
    let obj = |s: &str| {
        serde_json::from_str::<Value>(s)
            .ok()
            .filter(Value::is_object)
    };
    if let Some(v) = obj(text) {
        return Some(v);
    }
    if text.len() > MAX_ARGS {
        return None;
    }
    let mut t = text.trim();
    if let Some(r) = t.strip_prefix("```") {
        let r = r.split_once('\n')?.1.trim_end();
        t = r.strip_suffix("```").unwrap_or(r).trim();
        if let Some(v) = obj(t) {
            return Some(v);
        }
    }
    obj(&mend(t)?)
}

/// One pass outside and inside strings; `None` for anything it cannot mend.
fn mend(t: &str) -> Option<String> {
    const GEMMA: &str = "<|\"|>";
    let mut out = String::with_capacity(t.len() + 8);
    let mut open: Vec<char> = vec![];
    let mut rest = t;
    // inside a string: Some(gemma-quoted)
    let mut quoted: Option<bool> = None;
    while let Some(c) = rest.chars().next() {
        if let Some(gemma) = quoted {
            if gemma && rest.starts_with(GEMMA) {
                rest = &rest[GEMMA.len()..];
                out.push('"');
                quoted = None;
                continue;
            }
            rest = &rest[c.len_utf8()..];
            match c {
                '"' if !gemma => {
                    out.push('"');
                    quoted = None;
                }
                '"' | '\\' if gemma => {
                    out.push('\\');
                    out.push(c);
                }
                '\\' => {
                    out.push('\\');
                    match rest.chars().next() {
                        Some(n) => {
                            rest = &rest[n.len_utf8()..];
                            out.push(n);
                        }
                        None => out.push('\\'),
                    }
                }
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
            continue;
        }
        if rest.starts_with(GEMMA) {
            rest = &rest[GEMMA.len()..];
            out.push('"');
            quoted = Some(true);
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let n = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let (word, after) = rest.split_at(n);
            rest = after;
            match word {
                "true" | "True" => out.push_str("true"),
                "false" | "False" => out.push_str("false"),
                "null" | "None" => out.push_str("null"),
                // a bare key
                _ if rest.trim_start().starts_with(':') => {
                    out.push('"');
                    out.push_str(word);
                    out.push('"');
                }
                _ => return None,
            }
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '"' => {
                out.push('"');
                quoted = Some(false);
            }
            '{' | '[' => {
                if open.len() >= MAX_DEPTH {
                    return None;
                }
                open.push(if c == '{' { '}' } else { ']' });
                out.push(c);
            }
            '}' | ']' => {
                if open.pop() != Some(c) {
                    return None;
                }
                drop_comma(&mut out);
                out.push(c);
            }
            c => out.push(c),
        }
    }
    if quoted.is_some() {
        out.push('"');
    }
    while let Some(c) = open.pop() {
        drop_comma(&mut out);
        out.push(c);
    }
    Some(out)
}

/// Drops a trailing comma (and the spaces after it) before a closing bracket.
fn drop_comma(out: &mut String) {
    let kept = out.trim_end().len();
    if out[..kept].ends_with(',') {
        out.truncate(kept - 1);
    }
}

/// Moves each argument toward its property's declared type: `"42"` to a number,
/// `"true"`/`"false"` to a boolean, a number to a string, a JSON string to an array
/// or object, a lone value to a one-item array. A value that cannot be its type is
/// `WrongType`; a `required` field absent or null is `Missing`. Returns what changed.
pub fn coerce(args: &mut Value, params: &Value) -> Result<Vec<String>, Miss> {
    let mut notes = vec![];
    let props = params["properties"].as_object();
    if let (Some(args), Some(props)) = (args.as_object_mut(), props) {
        for (field, v) in args.iter_mut() {
            let Some(ty) = props.get(field).and_then(|p| p["type"].as_str()) else {
                continue;
            };
            if v.is_null() || fits(ty, v) {
                continue;
            }
            match typed(ty, v) {
                Some(new) => {
                    *v = new;
                    notes.push(format!("{field} as {ty}"));
                }
                None => {
                    return Err(Miss::WrongType {
                        field: field.clone(),
                        ty: ty.into(),
                        got: v.to_string().chars().take(200).collect(),
                    })
                }
            }
        }
    }
    for field in params["required"].as_array().into_iter().flatten() {
        let Some(field) = field.as_str() else {
            continue;
        };
        if args.get(field).is_none_or(Value::is_null) {
            let ty = params["properties"][field]["type"]
                .as_str()
                .unwrap_or("value");
            return Err(Miss::Missing {
                field: field.into(),
                ty: ty.into(),
            });
        }
    }
    Ok(notes)
}

fn fits(ty: &str, v: &Value) -> bool {
    match ty {
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => true,
    }
}

/// `v` as type `ty`, only when that keeps its meaning.
fn typed(ty: &str, v: &Value) -> Option<Value> {
    let s = v.as_str().map(str::trim);
    match ty {
        "integer" => s?.parse::<i64>().ok().map(Value::from),
        "number" => {
            let s = s?;
            s.parse::<i64>().ok().map(Value::from).or_else(|| {
                s.parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
            })
        }
        "boolean" => match s? {
            "true" | "True" => Some(Value::Bool(true)),
            "false" | "False" => Some(Value::Bool(false)),
            _ => None,
        },
        "string" => v.is_number().then(|| Value::String(v.to_string())),
        "object" => serde_json::from_str::<Value>(s?)
            .ok()
            .filter(Value::is_object),
        "array" => match s {
            Some(s) if s.starts_with('[') => serde_json::from_str::<Value>(s)
                .ok()
                .filter(Value::is_array),
            _ => Some(Value::Array(vec![v.clone()])),
        },
        _ => None,
    }
}

/// One JSON object with each required property of a tool `spec`, to copy: `"…"` for
/// a string, `1`, `1.5`, `true`, `["…"]`, `{}`, or an enum's first value.
pub fn example(spec: &Value) -> String {
    example_args(spec).to_string()
}

/// The required fields of `spec` with a sample value each.
fn example_args(spec: &Value) -> Value {
    let params = &spec["function"]["parameters"];
    let mut out = Map::new();
    for field in params["required"].as_array().into_iter().flatten() {
        let Some(field) = field.as_str() else {
            continue;
        };
        let p = &params["properties"][field];
        let v = match (p["enum"].get(0), p["type"].as_str()) {
            (Some(first), _) => first.clone(),
            (_, Some("integer")) => Value::from(1),
            (_, Some("number")) => Value::from(1.5),
            (_, Some("boolean")) => Value::Bool(true),
            (_, Some("array")) => serde_json::json!(["…"]),
            (_, Some("object")) => Value::Object(Map::new()),
            _ => Value::from("…"),
        };
        out.insert(field.to_string(), v);
    }
    Value::Object(out)
}

/// `The tools are: a, b.`, naming at most 12 and then how many more.
pub fn tools_line(names: &[&str]) -> String {
    let shown = names.len().min(12);
    let more = match names.len() - shown {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!("The tools are: {}{more}.", names[..shown].join(", "))
}

/// The tool answer for a call that cannot run: what was wrong, and what to send.
/// `call` is the tool's name as it was understood.
pub fn teach(miss: &Miss, call: &str, specs: &[Value]) -> String {
    teach_as(miss, call, specs, false)
}

/// [`teach`]; for a tiny model (`dollar`) the example is a `$` line, written last with no
/// full stop after it, so it can be copied as it is.
pub fn teach_as(miss: &Miss, call: &str, specs: &[Value], dollar: bool) -> String {
    let names: Vec<&str> = specs
        .iter()
        .filter_map(|s| s["function"]["name"].as_str())
        .collect();
    let tools = tools_line(&names);
    let spec = specs.iter().find(|s| s["function"]["name"] == call);
    let args = spec.map_or_else(|| Value::Object(Map::new()), example_args);
    let line = crate::calls::dollar_line(call, &args);
    let like = || args.to_string();
    let (one, it) = (
        format!("Write one line like this: {line}"),
        format!("Write it like this: {line}"),
    );
    if dollar {
        return match miss {
            Miss::BadJson { err, sent } => format!(
                "The arguments did not read ({err}). You sent: {}. {one}",
                Value::from(sent.as_str())
            ),
            Miss::Missing { field, ty } => {
                format!("The call to {call} is missing \"{field}\" ({ty}). {it}")
            }
            Miss::WrongType { field, ty, got } => {
                format!("\"{field}\" must be {} {ty}, not {got}. {it}", article(ty))
            }
            m => teach_as(m, call, specs, false),
        };
    }
    match miss {
        Miss::NoName => format!("The call named no tool. {tools}"),
        Miss::Unknown { name, near } => {
            let mean = near
                .as_ref()
                .map_or(String::new(), |n| format!(" Did you mean {n}?"));
            format!("There is no tool called {name}. {tools}{mean}")
        }
        Miss::BadJson { err, sent } => format!(
            "The arguments were not valid JSON ({err}). You sent: {}. Send one JSON object, like {}.",
            Value::from(sent.as_str()),
            like()
        ),
        Miss::Missing { field, ty } => format!(
            "The call to {call} is missing \"{field}\" ({ty}). Send it like {}.",
            like()
        ),
        Miss::WrongType { field, ty, got } => {
            format!(
                "\"{field}\" must be {} {ty}, not {got}. Send it like {}.",
                article(ty),
                like()
            )
        }
    }
}

fn article(ty: &str) -> &'static str {
    match ty.starts_with(['a', 'e', 'i', 'o', 'u']) {
        true => "an",
        false => "a",
    }
}

/// The one-line note for the model after a repaired call's answer.
pub fn ran_as(f: &Fixed) -> Option<String> {
    if f.notes.is_empty() {
        return None;
    }
    Some(format!(
        "Ran as {} with {}. Call it that way next time.",
        f.name,
        cut(&f.args.to_string(), 100)
    ))
}

/// [`ran_as`] without the args, for when another note must fit beside it.
pub fn ran_as_name(f: &Fixed) -> Option<String> {
    (!f.notes.is_empty()).then(|| format!("Ran as {}. Call it that way next time.", f.name))
}

/// `text` to at most `max` characters and 15 words, cut after a space or JSON mark,
/// and `…` when cut.
fn cut(text: &str, max: usize) -> String {
    let head: String = text.chars().take(max).collect();
    let mut words = 0;
    let fifteen = head
        .char_indices()
        .zip(head.chars().skip(1))
        .find_map(|((i, c), next)| {
            words += usize::from(!c.is_whitespace() && next.is_whitespace());
            (words == 15).then(|| i + c.len_utf8() + next.len_utf8())
        });
    if let Some(end) = fifteen {
        return format!("{}…", &head[..end]);
    }
    if head.len() == text.len() {
        return text.to_string();
    }
    let end = head
        .char_indices()
        .rfind(|&(_, c)| c.is_whitespace() || ",:{}[]".contains(c))
        .map_or(head.len(), |(i, c)| i + c.len_utf8());
    format!("{}…", &head[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::Call;
    use serde_json::json;

    fn spec(name: &str, params: Value) -> Value {
        json!({"type":"function","function":{"name":name,"parameters":params}})
    }
    fn call(name: &str, args: &str) -> Call {
        Call {
            id: String::new(),
            name: name.into(),
            args: args.into(),
        }
    }

    #[test]
    fn names_repair_only_to_the_same_tool() {
        let n = ["open_link", "read_pages"];
        assert_eq!(tool_name("Open-Link", &n).as_deref(), Some("open_link"));
        assert_eq!(
            tool_name("functions.read_pages", &n).as_deref(),
            Some("read_pages")
        );
        assert_eq!(tool_name("open_links", &n).as_deref(), Some("open_link"));
        assert_eq!(
            tool_name("open_page", &n),
            None,
            "a similar other name is never guessed"
        );
        assert_eq!(
            tool_name("dres", &["press", "dress"]),
            None,
            "two names near: no repair"
        );
        assert_eq!(
            tool_name("read pages tool", &n).as_deref(),
            Some("read_pages")
        );
        assert_eq!(
            tool_name("tools.Open_Link", &n).as_deref(),
            Some("open_link")
        );
        // a changed letter is another word, never a typo: clock is not click
        assert_eq!(tool_name("clock", &["click"]), None);
        assert_eq!(tool_name("lock", &["look"]), None);
        // short names are only matched by spelling
        assert_eq!(tool_name("key", &["keys"]), None);
        assert_eq!(tool_name("Keys", &["keys"]).as_deref(), Some("keys"));
        assert_eq!(tool_name(&"a".repeat(10_000), &n), None);
    }

    #[test]
    fn json_slips_are_repaired() {
        assert_eq!(repair_json("{\"a\": 1,}"), Some(json!({"a":1})));
        assert_eq!(
            repair_json("```json\n{\"a\": True}\n```"),
            Some(json!({"a":true}))
        );
        assert_eq!(repair_json("{\"a\": \"x\""), Some(json!({"a":"x"})));
        assert_eq!(repair_json("[1]"), None);
        assert_eq!(
            repair_json("{\"a\": None, \"b\": [1, 2,], \"c\": False}"),
            Some(json!({"a":null,"b":[1,2],"c":false}))
        );
        assert_eq!(
            repair_json("{\"a\": \"line one\nline\ttwo\"}"),
            Some(json!({"a":"line one\nline\ttwo"}))
        );
        assert_eq!(
            repair_json("{\"a\": {\"b\": [1"),
            Some(json!({"a":{"b":[1]}}))
        );
        // words inside strings are never touched
        assert_eq!(
            repair_json("{\"a\": \"True, None,}\",}"),
            Some(json!({"a":"True, None,}"}))
        );
        assert_eq!(repair_json("nope"), None);
        assert_eq!(repair_json("{\"a\": nope}"), None);
        assert_eq!(repair_json("{\"a\": 1]"), None);
        assert_eq!(repair_json(""), None);
    }

    #[test]
    fn gemma_quotes_become_json_strings() {
        assert_eq!(
            repair_json("{query:<|\"|>cats and \\dogs<|\"|>,limit:3}"),
            Some(json!({"query":"cats and \\dogs","limit":3}))
        );
        let f = fix(
            &call("search_documents", "{query:<|\"|>a \"b\"<|\"|>}"),
            &[spec("search_documents", json!({"type":"object"}))],
        )
        .unwrap();
        assert_eq!(f.args, json!({"query":"a \"b\""}));
    }

    #[test]
    fn hostile_input_is_bounded() {
        // under the size cap, so the mender itself runs
        let t = std::time::Instant::now();
        let deep = "[".repeat(60_000);
        assert_eq!(repair_json(&format!("{{\"a\":{deep}")), None);
        let long = format!("{{\"a\":\"{}\"", "\n".repeat(60_000));
        assert_eq!(
            repair_json(&long).unwrap()["a"].as_str().unwrap().len(),
            60_000
        );
        let commas = format!("{{\"a\":[{}]", "1,".repeat(30_000));
        assert!(repair_json(&commas).is_some());
        // it returns; the bound is loose so a busy, niced machine never flakes it
        assert!(t.elapsed() < std::time::Duration::from_secs(60));
        // over it: only a strict parse
        assert_eq!(
            repair_json(&format!("{{\"a\":\"{}\"", "x".repeat(70_000))),
            None
        );
    }

    #[test]
    fn types_follow_the_schema() {
        let params = json!({"type":"object","properties":{
            "from":{"type":"integer"},"all":{"type":"boolean"},"files":{"type":"array"},
            "at":{"type":"number"},"name":{"type":"string"},"opts":{"type":"object"},
            "ids":{"type":"array"}}});
        let mut a = json!({"from":"4","all":"true","files":"a.pdf","at":"1.5",
            "name":7,"opts":"{\"x\":1}","ids":"[1,2]"});
        let notes = coerce(&mut a, &params).unwrap();
        assert_eq!(
            a,
            json!({"from":4,"all":true,"files":["a.pdf"],"at":1.5,"name":"7",
                "opts":{"x":1},"ids":[1,2]})
        );
        assert_eq!(notes.len(), 7);
        // nothing to fix: no notes
        assert_eq!(coerce(&mut a, &params).unwrap(), Vec::<String>::new());
        // a value that cannot be the type is refused, never guessed
        let mut a = json!({"from":"four"});
        assert_eq!(
            coerce(&mut a, &params),
            Err(Miss::WrongType {
                field: "from".into(),
                ty: "integer".into(),
                got: "\"four\"".into()
            })
        );
        let mut a = json!({"from":"4.5"});
        assert!(coerce(&mut a, &params).is_err(), "4.5 is never cut to 4");
        let mut a = json!({"files":"[broken"});
        assert!(
            coerce(&mut a, &params).is_err(),
            "broken JSON is not wrapped"
        );
        // a property the schema does not name is left alone
        let mut a = json!({"other":"4"});
        assert!(coerce(&mut a, &params).unwrap().is_empty());
        assert_eq!(a, json!({"other":"4"}));
    }

    #[test]
    fn missing_required_is_a_miss() {
        let params = json!({"type":"object","properties":{"file":{"type":"string"}},
            "required":["file"]});
        assert_eq!(
            coerce(&mut json!({}), &params),
            Err(Miss::Missing {
                field: "file".into(),
                ty: "string".into()
            })
        );
        assert_eq!(
            fix(&call("t", "{\"file\":null}"), &[spec("t", params)]).err(),
            Some(Miss::Missing {
                field: "file".into(),
                ty: "string".into()
            })
        );
    }

    #[test]
    fn fix_names_what_ran() {
        let specs = [spec(
            "open_link",
            json!({"type":"object","properties":{"n":{"type":"integer"}}}),
        )];
        let f = fix(&call("open_link", "{\"n\":1}"), &specs).unwrap();
        assert!(f.notes.is_empty());
        assert_eq!(ran_as(&f), None);
        let f = fix(&call("Open-Link", "{\"n\":\"1\",}"), &specs).unwrap();
        assert_eq!((f.name.as_str(), &f.args), ("open_link", &json!({"n":1})));
        assert_eq!(
            ran_as(&f).as_deref(),
            Some("Ran as open_link with {\"n\":1}. Call it that way next time.")
        );
        // the call wrapped in itself
        let f = fix(
            &call(
                "open_link",
                "{\"name\":\"open_link\",\"arguments\":{\"n\":2}}",
            ),
            &specs,
        )
        .unwrap();
        assert_eq!(f.args, json!({"n":2}));
        // args shown to at most 100 characters, cut at a word or JSON boundary
        let f = Fixed {
            name: "x".into(),
            args: json!({"a":"é".repeat(300)}),
            notes: vec!["JSON".into()],
        };
        assert_eq!(
            ran_as(&f).as_deref(),
            Some("Ran as x with {\"a\":…. Call it that way next time.")
        );
        let f = Fixed {
            args: json!({"q":"one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen"}),
            ..f
        };
        let r = ran_as(&f).unwrap();
        let shown = r
            .strip_prefix("Ran as x with ")
            .and_then(|r| r.strip_suffix("…. Call it that way next time."))
            .unwrap();
        assert!(shown.chars().count() <= 100, "{shown}");
        assert!(shown.ends_with(' '), "cut after a word: {shown:?}");
        // one-letter words: at most 15 of them
        let f = Fixed {
            args: json!({"q":"a ".repeat(60)}),
            ..f
        };
        let r = ran_as(&f).unwrap();
        assert_eq!(r.split_whitespace().count(), 26, "{r}");
        assert_eq!(fix(&call(" ", "{}"), &specs).err(), Some(Miss::NoName));
        assert_eq!(
            fix(&call("open_page", "{}"), &specs).err(),
            Some(Miss::Unknown {
                name: "open_page".into(),
                near: None
            })
        );
        assert!(matches!(
            fix(&call("open_link", "[1]"), &specs),
            Err(Miss::BadJson { .. })
        ));
    }

    #[test]
    fn a_wrapper_naming_another_tool_is_not_unwrapped() {
        let specs = [
            spec("look", json!({"type":"object"})),
            spec("click", json!({"type":"object"})),
        ];
        let f = fix(
            &call("look", "{\"name\":\"click\",\"arguments\":{\"x\":1}}"),
            &specs,
        )
        .unwrap();
        assert_eq!(f.name, "look");
        assert_eq!(f.args, json!({"name":"click","arguments":{"x":1}}));
        // a tool that takes a name keeps it
        let specs = [spec(
            "look",
            json!({"type":"object","properties":{"name":{"type":"string"}}}),
        )];
        let f = fix(
            &call("look", "{\"name\":\"look\",\"arguments\":{}}"),
            &specs,
        )
        .unwrap();
        assert_eq!(f.args, json!({"name":"look","arguments":{}}));
        // an inner name that is another offered tool, one letter off this one
        let specs = [
            spec("read_page", json!({"type":"object"})),
            spec("read_pages", json!({"type":"object"})),
        ];
        let f = fix(
            &call(
                "read_page",
                "{\"name\":\"read_pages\",\"arguments\":{\"n\":1}}",
            ),
            &specs,
        )
        .unwrap();
        assert_eq!(f.args, json!({"name":"read_pages","arguments":{"n":1}}));
    }

    fn specs<const N: usize>(names: [&str; N]) -> Vec<Value> {
        names
            .iter()
            .map(|n| spec(n, json!({"type":"object"})))
            .collect()
    }

    #[test]
    fn example_shows_required_fields() {
        let s = spec(
            "read_pages",
            json!({"type":"object","properties":{"file":{"type":"string"},
                "from":{"type":"integer"},"to":{"type":"integer"}},"required":["file","from"]}),
        );
        assert_eq!(example(&s), "{\"file\":\"…\",\"from\":1}");
        let s = spec(
            "t",
            json!({"type":"object","properties":{"a":{"type":"number"},"b":{"type":"boolean"},
                "c":{"type":"array"},"d":{"type":"object"},"e":{"type":"string","enum":["up","down"]},
                "f":{}},"required":["a","b","c","d","e","f"]}),
        );
        assert_eq!(
            example(&s),
            "{\"a\":1.5,\"b\":true,\"c\":[\"…\"],\"d\":{},\"e\":\"up\",\"f\":\"…\"}"
        );
        assert_eq!(example(&spec("t", json!({"type":"object"}))), "{}");
    }

    #[test]
    fn unknown_tool_lists_the_tools_and_a_near_one() {
        assert_eq!(
            teach(
                &Miss::Unknown {
                    name: "read_page_text".into(),
                    near: None
                },
                "read_page_text",
                &specs(["read_pages", "search"])
            ),
            "There is no tool called read_page_text. The tools are: read_pages, search."
        );
        // a near name is a hint in words, never run
        let s = specs(["click", "search"]);
        let miss = fix(&call("clock", "{}"), &s).unwrap_err();
        assert_eq!(
            miss,
            Miss::Unknown {
                name: "clock".into(),
                near: Some("click".into())
            }
        );
        assert_eq!(
            teach(&miss, "clock", &s),
            "There is no tool called clock. The tools are: click, search. Did you mean click?"
        );
        assert_eq!(
            teach(&Miss::NoName, "", &s),
            "The call named no tool. The tools are: click, search."
        );
        // a short name is near only within half its length
        assert_eq!(near("ab", &["xy"]), None);
        assert_eq!(near("abcd", &["abxy"]), Some("abxy".into()));
        assert_eq!(near("abcd", &["axyz"]), None);
        // a huge name is cut, in the miss and so in the text
        let miss = fix(&call(&"z".repeat(5000), "{}"), &s).unwrap_err();
        let Miss::Unknown { name, .. } = &miss else {
            panic!("{miss:?}")
        };
        assert_eq!(name.chars().count(), MAX_NAME);
        assert!(teach(&miss, "", &s).chars().count() < 200);
        // many tools: twelve named, then how many more
        let many: Vec<String> = (1..=15).map(|i| format!("t{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            tools_line(&many),
            "The tools are: t1, t2, t3, t4, t5, t6, t7, t8, t9, t10, t11, t12 and 3 more."
        );
    }

    #[test]
    fn bad_args_are_taught_with_the_field_and_an_example() {
        let s = [spec(
            "read_pages",
            json!({"type":"object","properties":{"file":{"type":"string"},
                "from":{"type":"integer"}},"required":["file"]}),
        )];
        let miss = fix(&call("read_pages", "{\"from\":2}"), &s).unwrap_err();
        assert_eq!(
            teach(&miss, "read_pages", &s),
            "The call to read_pages is missing \"file\" (string). Send it like {\"file\":\"…\"}."
        );
        let miss = fix(&call("read_pages", "{\"file\":\"a\",\"from\":\"two\"}"), &s).unwrap_err();
        assert_eq!(
            teach(&miss, "read_pages", &s),
            "\"from\" must be an integer, not \"two\". Send it like {\"file\":\"…\"}."
        );
        let miss = fix(&call("read_pages", "[1]"), &s).unwrap_err();
        assert_eq!(
            teach(&miss, "read_pages", &s),
            "The arguments were not valid JSON (it is not an object). You sent: \"[1]\". Send one JSON object, like {\"file\":\"…\"}."
        );
        // the model's text is quoted to at most 200 characters
        let miss = fix(
            &call("read_pages", &format!("nope {}", "x".repeat(5000))),
            &s,
        )
        .unwrap_err();
        let t = teach(&miss, "read_pages", &s);
        assert!(
            t.starts_with("The arguments were not valid JSON (expected"),
            "{t}"
        );
        assert!(t.chars().count() < 400, "{t}");
        // quoted as one JSON string: line breaks stay on one line
        let miss = fix(&call("read_pages", "nope\nmore"), &s).unwrap_err();
        assert!(
            teach(&miss, "read_pages", &s).contains("You sent: \"nope\\nmore\"."),
            "{miss:?}"
        );
        // a tiny model is taught with a $ line, the example last
        let miss = fix(&call("read_pages", "{\"from\":2}"), &s).unwrap_err();
        assert_eq!(
            teach_as(&miss, "read_pages", &s, true),
            "The call to read_pages is missing \"file\" (string). Write it like this: $ read_pages file=\"…\""
        );
        let miss = fix(&call("read_pages", "[1]"), &s).unwrap_err();
        assert!(teach_as(&miss, "read_pages", &s, true)
            .ends_with("Write one line like this: $ read_pages file=\"…\""));
        let w = Miss::WrongType {
            field: "n".into(),
            ty: "string".into(),
            got: "[]".into(),
        };
        assert!(teach_as(&w, "gone", &s, true).ends_with("Write it like this: $ gone"));
        assert_eq!(
            teach(&w, "gone", &s),
            "\"n\" must be a string, not []. Send it like {}."
        );
    }
}
