//! Search and replace for a model's file edits: exact first, then forgiving of
//! whitespace and indentation, never guessing between two places, and a short
//! teaching error with the closest lines when the text is not there. No line numbers.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// How the text to replace was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matched {
    Exact,
    Trimmed,
    Whitespace,
    Indent,
    Anchors,
}

/// Why an edit was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditMiss {
    Empty,
    NoChange,
    NotFound { closest: Vec<String> },
    Many { count: usize },
}

impl EditMiss {
    /// The one-line lesson for the model.
    pub fn teach(&self, path: &str) -> String {
        match self {
            EditMiss::Empty => format!(
                "The text to replace in {path} is empty. Copy the lines to change from the file."
            ),
            EditMiss::NoChange => {
                format!("The new text is the same as the old. Nothing changed in {path}.")
            }
            EditMiss::NotFound { closest } => format!(
                "That text is not in {path}. The closest lines are:\n{}\nCopy them exactly, then try again.",
                closest.join("\n")
            ),
            EditMiss::Many { count } => format!(
                "That text is in {path} {count} times. Add lines around it so it matches once."
            ),
        }
    }
}

/// The forgiving stages run on files up to this size; a bigger file needs the exact text.
// shortcut: bigger files get the exact and trimmed stages only, raise it if real files need more
const FORGIVE_MAX: usize = 2 << 20;
/// Line comparisons the indentation stage may make before it gives up (no match).
const MAX_STEPS: usize = 5_000_000;
/// Closest lines shown on a miss, and the characters kept of each.
const SHOWN: usize = 5;
const LINE_CHARS: usize = 200;

/// Replaces `old` in `text` with `new` where it is found exactly once, trying in order:
/// exact; `old` trimmed; runs of spaces and tabs as one (one line only); each line's
/// indentation ignored, `new` put at the found indentation; and for 3 or more lines the
/// first and last lines alone, the span within 25 percent of `old`'s length. More than
/// one place at any stage is [`EditMiss::Many`], never a guess or a later stage.
pub fn replace_once(text: &str, old: &str, new: &str) -> Result<(String, Matched), EditMiss> {
    if old.trim().is_empty() {
        return Err(EditMiss::Empty);
    }
    if old == new {
        return Err(EditMiss::NoChange);
    }
    let done = |at: std::ops::Range<usize>, put: &str, m| {
        let out = format!("{}{put}{}", &text[..at.start], &text[at.end..]);
        if out == text {
            Err(EditMiss::NoChange)
        } else {
            Ok((out, m))
        }
    };
    if let Some(at) = once(text, old)? {
        return done(at, new, Matched::Exact);
    }
    let (o, n) = (old.trim(), new.trim());
    if o != old {
        if let Some(at) = once(text, o)? {
            return done(at, n, Matched::Trimmed);
        }
    }
    if text.len() <= FORGIVE_MAX {
        if !o.contains('\n') {
            if let Some(at) = spaced(text, o)? {
                return done(at, n, Matched::Whitespace);
            }
        }
        let lines = lines_of(text);
        let want = trimmed_lines(old);
        let found = match indented(&lines, &want)? {
            Some(i) => Some((i, i + want.len() - 1, Matched::Indent)),
            None if want.len() >= 3 => {
                anchored(&lines, &want)?.map(|(i, j)| (i, j, Matched::Anchors))
            }
            None => None,
        };
        if let Some((i, j, m)) = found {
            let (first, last) = (&lines[i], &lines[j]);
            let indent = indent_of(&text[first.0..first.1]);
            let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
            return done(first.0..last.1, &reindent(new, old, indent, eol), m);
        }
    }
    Err(EditMiss::NotFound {
        closest: closest(text, o),
    })
}

/// Where `pat` is in `text` when it is there once; overlapping places count.
fn once(text: &str, pat: &str) -> Result<Option<std::ops::Range<usize>>, EditMiss> {
    let Some(at) = text.find(pat) else {
        return Ok(None);
    };
    let next = at + text[at..].chars().next().map_or(1, char::len_utf8);
    match text[next..].find(pat) {
        None => Ok(Some(at..at + pat.len())),
        Some(_) => Err(EditMiss::Many {
            count: text.matches(pat).count().max(2),
        }),
    }
}

/// Runs of whitespace but line ends as one space.
fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run = false;
    for c in s.chars() {
        let ws = c.is_whitespace() && c != '\n';
        if !(ws && run) {
            out.push(if ws { ' ' } else { c });
        }
        run = ws;
    }
    out
}

/// One line `pat` (trimmed) in `text` with runs of spaces and tabs as one, mapped back
/// to `text`'s own bytes.
fn spaced(text: &str, pat: &str) -> Result<Option<std::ops::Range<usize>>, EditMiss> {
    let (norm, p) = (collapse(text), collapse(pat));
    let Some(r) = once(&norm, &p)? else {
        return Ok(None);
    };
    // walk `text` as `collapse` does, to find the bytes of norm's r.start and r.end
    let (mut n, mut run, mut start, mut end) = (0, false, 0, text.len());
    for (i, c) in text.char_indices() {
        let ws = c.is_whitespace() && c != '\n';
        if ws && run {
            continue;
        }
        run = ws;
        if n == r.start {
            start = i;
        }
        n += if ws { 1 } else { c.len_utf8() };
        if n == r.end {
            end = i + c.len_utf8();
            break;
        }
    }
    Ok(Some(start..end))
}

/// Each line of `text`: (start, end before any `\r`, the line trimmed with runs collapsed).
fn lines_of(text: &str) -> Vec<(usize, usize, String)> {
    let mut at = 0;
    text.split('\n')
        .map(|l| {
            let start = at;
            at += l.len() + 1;
            let l = l.strip_suffix('\r').unwrap_or(l);
            (start, start + l.len(), collapse(l.trim()))
        })
        .collect()
}

/// `s`'s lines trimmed with runs collapsed, blank lines at either end left out.
fn trimmed_lines(s: &str) -> Vec<String> {
    let mut v: Vec<String> = s.split('\n').map(|l| collapse(l.trim())).collect();
    while v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    let lead = v.iter().take_while(|l| l.is_empty()).count();
    v.drain(..lead);
    v
}

/// The first line where all of `want` follows, line for line, when that is once.
fn indented(lines: &[(usize, usize, String)], want: &[String]) -> Result<Option<usize>, EditMiss> {
    let (mut steps, mut found) = (0, vec![]);
    for i in 0..lines.len().saturating_sub(want.len() - 1) {
        let mut all = true;
        for (k, w) in want.iter().enumerate() {
            steps += 1;
            if lines[i + k].2 != *w {
                all = false;
                break;
            }
        }
        if all {
            found.push(i);
        }
        // shortcut: past the budget a partial scan proves nothing, so it is no match
        if steps > MAX_STEPS {
            return Ok(None);
        }
    }
    match found[..] {
        [] => Ok(None),
        [i] => Ok(Some(i)),
        _ => Err(EditMiss::Many { count: found.len() }),
    }
}

/// The lines of `want`'s first and last lines, in order and once each, with the span's
/// length within 25 percent of `want`'s and at least half the quoted middle lines in it,
/// in order.
fn anchored(
    lines: &[(usize, usize, String)],
    want: &[String],
) -> Result<Option<(usize, usize)>, EditMiss> {
    let at =
        |w: &String| -> Vec<usize> { (0..lines.len()).filter(|&i| lines[i].2 == *w).collect() };
    let (firsts, lasts) = (at(&want[0]), at(&want[want.len() - 1]));
    match (&firsts[..], &lasts[..]) {
        ([], _) | (_, []) => Ok(None),
        ([i], [j]) if i < j => {
            let (span, m) = (j - i + 1, want.len());
            let middle = &want[1..m - 1];
            // in order: a quoted line that is not there moves nothing on
            let (mut at, mut kept, mut steps) = (i + 1, 0, 0);
            for w in middle {
                steps += j - at;
                if steps > MAX_STEPS {
                    return Ok(None);
                }
                if let Some(k) = (at..*j).find(|&k| lines[k].2 == *w) {
                    (at, kept) = (k + 1, kept + 1);
                }
            }
            Ok((span.abs_diff(m) * 4 <= m && kept * 2 >= middle.len()).then_some((*i, *j)))
        }
        ([_], [_]) => Ok(None),
        _ => Err(EditMiss::Many {
            count: firsts.len().max(lasts.len()),
        }),
    }
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// `new`'s lines moved from `old`'s indentation to `indent`, blank end lines left out.
fn reindent(new: &str, old: &str, indent: &str, eol: &str) -> String {
    let from = old
        .split('\n')
        .find(|l| !l.trim().is_empty())
        .map_or("", indent_of);
    let lines: Vec<&str> = new
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let a = lines.iter().take_while(|l| l.trim().is_empty()).count();
    let b = lines.len()
        - lines
            .iter()
            .rev()
            .take_while(|l| l.trim().is_empty())
            .count();
    lines[a..b.max(a)]
        .iter()
        .map(|l| match l.trim().is_empty() {
            true => String::new(),
            false => format!("{indent}{}", l.strip_prefix(from).unwrap_or(l.trim_start())),
        })
        .collect::<Vec<_>>()
        .join(eol)
}

/// Up to [`SHOWN`] lines of `text` nearest `old`'s first line by shared characters,
/// as written, each cut to [`LINE_CHARS`].
fn closest(text: &str, old: &str) -> Vec<String> {
    let key: String = old
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(LINE_CHARS)
        .collect();
    // the key's distinct characters, sorted, and how often each comes
    let mut chars: Vec<char> = key.chars().collect();
    chars.sort_unstable();
    let mut base: Vec<(char, usize)> = vec![];
    for c in chars {
        match base.last_mut() {
            Some((l, n)) if *l == c => *n += 1,
            _ => base.push((c, 1)),
        }
    }
    let key_len = key.chars().count();
    let mut left = vec![0; base.len()];
    // only the start of a huge file is ranked
    let mut end = text.len().min(FORGIVE_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut scored: Vec<(usize, &str)> = text[..end]
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            left.iter_mut().zip(&base).for_each(|(k, b)| *k = b.1);
            let (mut len, mut shared) = (0, 0);
            for c in l.trim().chars().take(LINE_CHARS) {
                len += 1;
                if let Ok(k) = base.binary_search_by_key(&c, |b| b.0) {
                    if left[k] > 0 {
                        left[k] -= 1;
                        shared += 1;
                    }
                }
            }
            (shared * 2000 / (len + key_len).max(1), l)
        })
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored
        .into_iter()
        .take(SHOWN)
        .map(|(_, l)| l.trim_end().chars().take(LINE_CHARS).collect())
        .collect()
}

/// What this job has read, per path: an edit needs a read of the file as it is now.
/// The tool that reads or writes a file says so with [`Reads::saw`]; the model's word
/// never counts. Paths are compared as given (the caller resolves them first).
#[derive(Debug, Default)]
pub struct Reads {
    seen: HashMap<PathBuf, u64>,
}

fn hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl Reads {
    /// `path` was read (or written) and now holds `text`.
    pub fn saw(&mut self, path: &Path, text: &str) {
        self.seen.insert(path.to_path_buf(), hash(text));
    }

    /// Ok when `path` was read and still holds what was read; else the lesson.
    pub fn check(&self, path: &Path, now: &str) -> Result<(), String> {
        match self.seen.get(path) {
            None => Err(format!("Read {} before you edit it.", path.display())),
            Some(h) if *h != hash(now) => Err(format!(
                "{} changed since you read it. Read it again.",
                path.display()
            )),
            Some(_) => Ok(()),
        }
    }
}

/// A read-only check after a write: JSON must parse, and code brackets must balance
/// outside strings and comments. `None`: fine, or a kind of file it does not know.
pub fn quick_check(path: &Path, text: &str) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let p = path.display();
    match ext.as_str() {
        "json" => serde_json::from_str::<serde::de::IgnoredAny>(text)
            .err()
            .map(|e| format!("{p} is no longer valid JSON: {e}")),
        "rs" | "js" | "ts" | "c" | "h" | "cpp" | "go" | "java" | "css" => {
            brackets(text.as_bytes(), &ext).map(|(extra, b)| match extra {
                true => format!("{p} now has an extra \"{}\"", b as char),
                false => format!("{p} now has an unclosed \"{}\"", b as char),
            })
        }
        _ => None,
    }
}

/// The first unbalanced bracket: (true, closer) for one too many, (false, opener) for one
/// left open. Strings, chars and comments are skipped.
// shortcut: no raw strings or regex literals, so a bracket in one can be miscounted
fn brackets(b: &[u8], ext: &str) -> Option<(bool, u8)> {
    let (rust, css) = (ext == "rs", ext == "css");
    let find = |from: usize, pat: &[u8]| {
        b.get(from..)
            .and_then(|s| s.windows(pat.len()).position(|w| w == pat))
            .map(|k| from + k)
    };
    // past a quote at `i`: an escape skips a byte; outside Rust and backticks a line end ends it
    let quoted = |i: usize, q: u8| {
        let mut j = i + 1;
        while j < b.len() {
            match b[j] {
                b'\\' => j += 1,
                c if c == q => return j + 1,
                b'\n' if !rust && q != b'`' => return j,
                _ => {}
            }
            j += 1;
        }
        b.len()
    };
    let mut open = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if !css && b.get(i + 1) == Some(&b'/') => {
                i = find(i, b"\n").unwrap_or(b.len());
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = find(i + 2, b"*/").map_or(b.len(), |k| k + 2);
                continue;
            }
            b'\'' if rust => {
                // a char literal, else a lifetime
                let len = match b.get(i + 1) {
                    Some(b'\\') => find(i + 3, b"'").map(|k| k + 1 - i),
                    Some(&c) => {
                        let n = match c {
                            0..0x80 => 1,
                            0x80..0xE0 => 2,
                            0xE0..0xF0 => 3,
                            _ => 4,
                        };
                        (b.get(i + 1 + n) == Some(&b'\'')).then_some(n + 2)
                    }
                    None => None,
                };
                i += len.unwrap_or(1);
                continue;
            }
            q @ (b'"' | b'\'' | b'`') => {
                i = quoted(i, q);
                continue;
            }
            c @ (b'(' | b'[' | b'{') => open.push(c),
            c @ (b')' | b']' | b'}') => {
                let want = match c {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                match open.pop() {
                    Some(o) if o == want => {}
                    Some(o) => return Some((false, o)),
                    None => return Some((true, c)),
                }
            }
            _ => {}
        }
        i += 1;
    }
    open.pop().map(|o| (false, o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_then_forgiving_stages() {
        let t = "fn a() {\n    let x = 1;\n}\n";
        let (out, m) = replace_once(t, "let x = 1;", "let x = 2;").unwrap();
        assert_eq!(
            (out.as_str(), m),
            ("fn a() {\n    let x = 2;\n}\n", Matched::Exact)
        );
        let (out, m) = replace_once(t, "  let x = 1;  \n", "let x = 2;").unwrap();
        assert_eq!(
            (out.as_str(), m),
            ("fn a() {\n    let x = 2;\n}\n", Matched::Trimmed)
        );
        // the trimmed stage trims the new text too
        let (out, m) = replace_once(t, "  let x = 1;  \n", "  let x = 2;  \n").unwrap();
        assert_eq!(
            (out.as_str(), m),
            ("fn a() {\n    let x = 2;\n}\n", Matched::Trimmed)
        );
        let (out, m) = replace_once(t, "let  x =  1;", "let x = 2;").unwrap();
        assert_eq!(
            (out.as_str(), m),
            ("fn a() {\n    let x = 2;\n}\n", Matched::Whitespace)
        );
    }

    #[test]
    fn indent_is_put_back() {
        let t = "fn a() {\n    if b {\n        c();\n    }\n}\n";
        let (out, m) =
            replace_once(t, "if b {\n    c();\n}", "if b {\n    d();\n    e();\n}\n").unwrap();
        assert_eq!(m, Matched::Indent);
        assert_eq!(
            out,
            "fn a() {\n    if b {\n        d();\n        e();\n    }\n}\n"
        );
        // a CRLF file keeps its line ends
        let t = "fn a() {\r\n    b();\r\n    c();\r\n}\r\n";
        let (out, m) = replace_once(t, "b();\nc();", "b();\nd();").unwrap();
        assert_eq!(m, Matched::Indent);
        assert_eq!(out, "fn a() {\r\n    b();\r\n    d();\r\n}\r\n");
    }

    #[test]
    fn anchors_match_a_drifted_middle() {
        let t = "fn a() {\n    one();\n    a();\n    b(1);\n    c();\n    three();\n}\n";
        let old = "one();\na();\nb(2);\nc();\nthree();";
        let (out, m) = replace_once(t, old, "one();\nthree();").unwrap();
        assert_eq!(m, Matched::Anchors);
        assert_eq!(out, "fn a() {\n    one();\n    three();\n}\n");
        // the span must be near the quoted length: a far last line is no match
        let far = format!("one();\n{}three();\n", "x();\n".repeat(5));
        assert!(matches!(
            replace_once(&far, old, "y"),
            Err(EditMiss::NotFound { .. })
        ));
        // an invented middle is no match: half the quoted middle lines must be there
        assert!(matches!(
            replace_once(t, "one();\nq();\nr(2);\ns();\nthree();", "y"),
            Err(EditMiss::NotFound { .. })
        ));
        // two lines are never matched by their ends alone
        assert!(replace_once(t, "one();\nthree();", "z").is_err());
        // an anchor twice is never guessed
        let twice = format!("{t}{t}");
        assert_eq!(
            replace_once(&twice, old, "y"),
            Err(EditMiss::Many { count: 2 })
        );
    }

    #[test]
    fn twice_is_never_guessed() {
        assert_eq!(
            replace_once("x x", "x", "y"),
            Err(EditMiss::Many { count: 2 })
        );
        // overlapping places count too
        assert_eq!(
            replace_once("aaa", "aa", "b"),
            Err(EditMiss::Many { count: 2 })
        );
        // more than once at a forgiving stage is no fall-through to a later one
        let t = "    a();\n    b();\n\n    a();\n    b();\n";
        assert_eq!(
            replace_once(t, "a();\nb();", "c();"),
            Err(EditMiss::Many { count: 2 })
        );
        assert_eq!(
            replace_once("a  b\na\tb\n", "a b", "c"),
            Err(EditMiss::Many { count: 2 })
        );
    }

    #[test]
    fn empty_and_unchanged_are_told() {
        assert_eq!(replace_once("abc", " \n", "x"), Err(EditMiss::Empty));
        assert_eq!(replace_once("abc", "b", "b"), Err(EditMiss::NoChange));
        assert_eq!(
            EditMiss::Empty.teach("a.rs"),
            "The text to replace in a.rs is empty. Copy the lines to change from the file."
        );
        assert_eq!(
            EditMiss::NoChange.teach("a.rs"),
            "The new text is the same as the old. Nothing changed in a.rs."
        );
        assert_eq!(
            EditMiss::Many { count: 3 }.teach("a.rs"),
            "That text is in a.rs 3 times. Add lines around it so it matches once."
        );
    }

    #[test]
    fn not_found_shows_the_closest_lines() {
        let t = "fn alpha() {\n    let total = 10;\n}\n\nfn beta() {}\n";
        let miss = replace_once(t, "let totl = 10;\nmore();", "x").unwrap_err();
        let EditMiss::NotFound { closest } = &miss else {
            panic!("{miss:?}")
        };
        assert!(closest.len() <= 5);
        assert_eq!(closest[0], "    let total = 10;");
        let said = miss.teach("a.rs");
        assert!(
            said.starts_with(
                "That text is not in a.rs. The closest lines are:\n    let total = 10;\n"
            ),
            "{said}"
        );
        assert!(
            said.ends_with("\nCopy them exactly, then try again."),
            "{said}"
        );
        // no line numbers added: the only digits are the file's own
        let digits: String = said.chars().filter(|c| c.is_ascii_digit()).collect();
        assert_eq!(digits, "10", "{said}");
        // a huge line is shown cut
        let long = format!("let total = {};\n", "9".repeat(5000));
        let EditMiss::NotFound { closest } = replace_once(&long, "let totl = 1;", "x").unwrap_err()
        else {
            panic!()
        };
        assert!(closest[0].len() <= 200, "{}", closest[0].len());
    }

    #[test]
    fn huge_and_hostile_texts_stay_quick() {
        let t = "a\n".repeat(300_000);
        let old = format!("{}b", "a\n".repeat(2_000));
        let start = std::time::Instant::now();
        assert!(replace_once(&t, &old, "c").is_err());
        let one_line = "a ".repeat(500_000);
        let old = format!("{}b", "a  ".repeat(5_000));
        assert!(replace_once(&one_line, &old, "c").is_err());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        // Greek and emoji never split a character
        let g = "αβγ  δ 😀\n";
        assert_eq!(replace_once(g, "γ δ", "x").unwrap().0, "αβx 😀\n");
    }

    #[test]
    fn past_the_budget_nothing_is_guessed() {
        // two indented copies far apart: the scan runs out between them
        let block = format!("{}    b\n", "    a\n".repeat(2_000));
        let t = format!("{block}{}{block}", "  a\n".repeat(3_000));
        let old = format!("{}b", "a\n".repeat(2_000));
        assert!(replace_once(&t, &old, "c").is_err());
        // anchors around a long invented middle stay quick too
        let t = format!("start\n{}end\n", "  a\n".repeat(200_000));
        let old = format!("start\n{}end", "b\n".repeat(200_000));
        let at = std::time::Instant::now();
        assert!(replace_once(&t, &old, "c").is_err());
        assert!(
            at.elapsed() < std::time::Duration::from_secs(3),
            "{:?}",
            at.elapsed()
        );
    }

    #[test]
    fn edit_needs_a_fresh_read() {
        let p = Path::new("a.rs");
        let mut r = Reads::default();
        assert_eq!(r.check(p, "x"), Err("Read a.rs before you edit it.".into()));
        r.saw(p, "x");
        assert_eq!(r.check(p, "x"), Ok(()));
        assert_eq!(
            r.check(p, "y"),
            Err("a.rs changed since you read it. Read it again.".into())
        );
        assert_eq!(
            r.check(Path::new("b.rs"), "x"),
            Err("Read b.rs before you edit it.".into())
        );
        // the loop's own write counts as a read of the new text
        r.saw(p, "y");
        assert_eq!(r.check(p, "y"), Ok(()));
    }

    #[test]
    fn quick_check_finds_an_open_brace() {
        let rs = Path::new("a.rs");
        assert_eq!(
            quick_check(rs, "fn a() {"),
            Some("a.rs now has an unclosed \"{\"".into())
        );
        assert_eq!(quick_check(Path::new("a.json"), "{\"a\":1}"), None);
        assert!(quick_check(Path::new("a.json"), "{\"a\":1").is_some());
        // brackets in strings, comments, chars and lifetimes do not count
        let ok = "fn a<'a>(x: &'a str) -> char {\n    // }\n    /* { */\n    let s = \"{\\\"\";\n    '{'\n}\n";
        assert_eq!(quick_check(rs, ok), None);
        assert_eq!(
            quick_check(Path::new("a.js"), "let s = '{'; f(`}`); g(a]"),
            Some("a.js now has an unclosed \"(\"".into())
        );
        assert_eq!(
            quick_check(Path::new("a.c"), "int a() { }}"),
            Some("a.c now has an extra \"}\"".into())
        );
        // a css url is no comment
        assert_eq!(
            quick_check(Path::new("a.css"), "a { background: url(http://x/y.png); }"),
            None
        );
        assert_eq!(quick_check(Path::new("a.txt"), "{{{"), None);
        assert_eq!(quick_check(Path::new("Makefile"), "{"), None);
    }
}
