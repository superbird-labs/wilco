//! A long tool answer keeps its start and end; the middle stays in memory for the
//! job, and the model reads it with `read_more`. Never written to disk: tool output
//! can hold secrets, and memory leaves nothing to clean up.

use serde_json::{json, Value};

/// The loop-owned tool that reads a cut answer.
pub const READ_MORE: &str = "read_more";
/// Words in one left-out marker: it counts against the notes on that answer.
pub const MARK_WORDS: usize = 13;
/// The most bytes of cut answers one job keeps; the oldest go first, the newest stays.
const MAX_KEPT: usize = 8 << 20;
/// A longer line counts as several lines (minified JSON is one line).
const WIDE: usize = 500;

/// Characters one tool answer may take in the context.
pub fn answer_cap(ctx: u32) -> usize {
    (ctx as usize * 6 / 10).clamp(2_000, 24_000)
}

pub fn read_more_spec() -> Value {
    json!({"type": "function", "function": {
        "name": READ_MORE,
        "description": "Reads more of a long tool answer that was cut.",
        "parameters": {"type": "object", "properties": {
            "id": {"type": "integer"},
            "from_line": {"type": "integer"},
        }, "required": ["id", "from_line"]},
    }})
}

/// The lines of `text`, a line wider than [`WIDE`] cut on chars into several.
fn rows(text: &str) -> impl Iterator<Item = &str> {
    text.lines().flat_map(|l| {
        let mut rest = Some(l);
        std::iter::from_fn(move || {
            let r = rest?;
            let at = r.char_indices().nth(WIDE).map_or(r.len(), |(i, _)| i);
            rest = (at < r.len()).then(|| &r[at..]);
            Some(&r[..at])
        })
    })
}

fn mark(a: usize, b: usize, total: usize, id: usize) -> String {
    format!("[Lines {a} to {b} of {total} left out: read_more id {id} from_line {a}.]")
}

/// The full text of cut answers, by id, for one job.
#[derive(Default)]
pub struct Spill {
    /// (id, text, whole): `whole` is false when the text was cut to [`MAX_KEPT`].
    kept: Vec<(usize, String, bool)>,
    next: usize,
}

impl Spill {
    /// For a job that starts with earlier steps: ids go on after the last cut id they name.
    /// Any message is read (a summary or the model may repeat a marker); a higher id only skips ids.
    pub fn after(messages: &[serde_json::Value]) -> Self {
        const AT: &str = "read_more id ";
        let named = messages
            .iter()
            .filter_map(|m| m["content"].as_str())
            .flat_map(|t| t.match_indices(AT).map(move |(i, _)| &t[i + AT.len()..]))
            .filter_map(|r| r.split(' ').next()?.parse::<u32>().ok());
        Spill {
            next: named.map(|n| n as usize + 1).max().unwrap_or(0),
            ..Default::default()
        }
    }

    /// Over `cap` characters: whole lines, two thirds of `cap` from the head and one
    /// third from the tail, the middle replaced by a marker naming how to read it.
    pub fn cut(&mut self, text: String, cap: usize) -> String {
        if text.chars().count() <= cap {
            return text;
        }
        let total = rows(&text).count();
        let (mut head, mut used) = (vec![], 0);
        for r in rows(&text) {
            used += r.chars().count() + 1;
            if used > cap * 2 / 3 {
                break;
            }
            head.push(r);
        }
        // the last rows within a third of `cap`, after the head
        let (mut tail, mut used) = (std::collections::VecDeque::new(), 0);
        for r in rows(&text).skip(head.len()) {
            used += r.chars().count() + 1;
            tail.push_back(r);
            while used > cap / 3 {
                used -= tail.pop_front().map_or(0, |r| r.chars().count() + 1);
            }
        }
        let (a, b) = (head.len() + 1, total - tail.len());
        // every row fits: the rows alone, as `\r` or a wide line may have made it long
        if a > b {
            return head.into_iter().chain(tail).collect::<Vec<_>>().join("\n");
        }
        let id = self.next;
        let mut out: String = head.iter().map(|r| format!("{r}\n")).collect();
        out.push_str(&mark(a, b, total, id));
        for r in tail {
            out.push('\n');
            out.push_str(r);
        }
        self.next += 1;
        let mut text = text;
        let whole = text.len() <= MAX_KEPT;
        if !whole {
            let mut at = MAX_KEPT;
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            text.truncate(at);
        }
        self.kept.push((id, text, whole));
        while self.kept.len() > 1 && self.kept.iter().map(|k| k.1.len()).sum::<usize>() > MAX_KEPT {
            self.kept.remove(0);
        }
        out
    }

    /// Whole lines of answer `id` from line `from_line` (1 is the first), up to `cap`
    /// characters but at least one line, with the marker when more remains.
    pub fn read(&self, id: usize, from_line: usize, cap: usize) -> Result<String, String> {
        let Some((_, text, whole)) = self.kept.iter().find(|k| k.0 == id) else {
            return Err(match id < self.next {
                true => format!("Answer {id} is no longer kept."),
                false => format!("There is no cut answer {id}."),
            });
        };
        let from = from_line.max(1);
        let (mut out, mut used, mut more, mut total) = (vec![], 0, None, 0);
        for (i, r) in rows(text).enumerate() {
            total = i + 1;
            if i + 1 < from || more.is_some() {
                continue;
            }
            used += r.chars().count() + 1;
            if used > cap && !out.is_empty() {
                more = Some(i + 1);
            } else {
                out.push(r);
            }
        }
        if from > total {
            return Err(match whole {
                true => format!("Answer {id} has {total} lines."),
                false => format!(
                    "Answer {id} was too long to keep whole: only its first {total} lines are kept."
                ),
            });
        }
        let mut out = out.join("\n");
        if let Some(c) = more {
            out.push('\n');
            out.push_str(&mark(c, total, total, id));
        }
        Ok(out)
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    /// Some answer was cut, in this run or one before it: its marker names read_more.
    pub fn named(&self) -> bool {
        self.next > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    /// The `from_line` a cut answer's marker names.
    fn from_line(cut: &str) -> usize {
        let at = cut.find("from_line ").unwrap() + "from_line ".len();
        let n: String = cut[at..].chars().take_while(char::is_ascii_digit).collect();
        n.parse().unwrap()
    }

    #[test]
    fn ids_go_on_after_a_marker_in_any_message() {
        let m = [
            serde_json::json!({"role":"user","content":"hi"}),
            serde_json::json!({"role":"assistant","content":"see read_more id 4 from_line 2."}),
        ];
        let mut s = Spill::after(&m);
        assert!(s.cut(numbered(500), 600).contains("read_more id 5 "));
    }

    #[test]
    fn cap_follows_the_context() {
        assert_eq!(answer_cap(4096), 2457);
        assert_eq!(answer_cap(1_000), 2_000);
        assert_eq!(answer_cap(1_000_000), 24_000);
    }

    #[test]
    fn a_short_answer_is_unchanged() {
        let mut s = Spill::default();
        assert_eq!(s.cut("09:00".into(), 600), "09:00");
        assert!(s.is_empty());
    }

    #[test]
    fn the_tail_is_kept() {
        let mut s = Spill::default();
        let got = s.cut(numbered(500), 600);
        assert!(got.starts_with("line 1\n"), "{got}");
        assert!(got.trim_end().ends_with("line 500"), "{got}");
        assert!(got.contains(": read_more id 0 from_line "), "{got}");
        assert!(!s.is_empty());
        let a = from_line(&got);
        let marker = format!("[Lines {a} to ");
        assert!(got.contains(&marker), "{got}");
        assert!(got.contains(&format!(" left out: read_more id 0 from_line {a}.]")));
        assert!(got.contains(&format!("line {}\n", a - 1)));
        assert!(!got.contains(&format!("line {a}\n")));
        // two thirds head, one third tail, give or take a line
        let (head, tail) = got.split_once('[').unwrap();
        assert!(head.len() <= 400 && head.len() > 380, "{}", head.len());
        let tail = tail.split_once("]\n").unwrap().1;
        assert!(tail.len() <= 200 && tail.len() > 180, "{}", tail.len());
        let words = got.lines().find(|l| l.starts_with('[')).unwrap();
        assert_eq!(words.split_whitespace().count(), MARK_WORDS, "{words}");
        // a second cut gets the next id
        assert!(s.cut(numbered(500), 600).contains("read_more id 1 "));
    }

    #[test]
    fn read_more_pages_through() {
        let mut s = Spill::default();
        let got = s.cut(numbered(500), 600);
        let a = from_line(&got);
        let page = s.read(0, a, 600).unwrap();
        assert!(page.starts_with(&format!("line {a}\n")), "{page}");
        // more remains: the same marker, to the end
        let b = from_line(&page);
        assert!(page.contains(&format!(
            "[Lines {b} to 500 of 500 left out: read_more id 0 from_line {b}.]"
        )));
        assert!(page.len() < 700);
        let last = s.read(0, 495, 600).unwrap();
        assert_eq!(
            last,
            "line 495\nline 496\nline 497\nline 498\nline 499\nline 500"
        );
        assert_eq!(s.read(7, 1, 600), Err("There is no cut answer 7.".into()));
        assert!(s.read(0, 501, 600).is_err());
        // line 0 is read as line 1
        assert!(s.read(0, 0, 600).unwrap().starts_with("line 1\n"));
    }

    #[test]
    fn spill_cuts_on_char_and_line_bounds() {
        let line = "αβγ é 🙂";
        let text = format!("{line}\n").repeat(400);
        for cap in [1, 7, 100, 601, 2000] {
            let mut s = Spill::default();
            let got = s.cut(text.clone(), cap);
            for l in got.lines().filter(|l| !l.starts_with('[')) {
                assert_eq!(l, line);
            }
            let page = s.read(0, from_line(&got), cap).unwrap();
            for l in page.lines().filter(|l| !l.starts_with('[')) {
                assert_eq!(l, line);
            }
        }
        // a line wider than WIDE is read in pieces, each cut on a char
        let mut s = Spill::default();
        let wide = "é🙂".repeat(5_000);
        let got = s.cut(wide.clone(), 2_000);
        let mut all: String = String::new();
        let mut from = 1;
        loop {
            let page = s.read(0, from, 2_000).unwrap();
            let (body, more) = match page.find("\n[Lines ") {
                Some(i) => (&page[..i], Some(from_line(&page[i..]))),
                None => (&page[..], None),
            };
            all.push_str(&body.replace('\n', ""));
            match more {
                Some(n) => from = n,
                None => break,
            }
        }
        assert_eq!(all, wide);
        assert!(got.chars().count() < 2_200);
    }

    #[test]
    fn memory_is_bounded() {
        let mut s = Spill::default();
        let big = "x\n".repeat(MAX_KEPT / 2 + 10);
        s.cut(big.clone(), 2_000);
        s.cut(big.clone(), 2_000);
        // the oldest went, the newest stays
        assert_eq!(
            s.read(0, 1, 2_000),
            Err("Answer 0 is no longer kept.".into())
        );
        assert!(s.read(1, 1, 2_000).is_ok());
        s.cut("y\n".repeat(MAX_KEPT), 2_000);
        assert!(s.read(2, 1, 2_000).is_ok());
    }

    #[test]
    fn crlf_lines_never_go_over_the_cap() {
        // head and tail hold every row, but the \r make the text itself too long
        let text = "abcdefgh\r\n".repeat(10);
        let mut s = Spill::default();
        let got = s.cut(text, 95);
        assert!(got.chars().count() <= 95, "{got:?}");
        assert_eq!(got, ["abcdefgh"; 10].join("\n"));
        assert!(s.is_empty());
    }

    #[test]
    fn one_answer_over_the_memory_cap_is_kept_only_to_it() {
        // 3 bytes a line, so MAX_KEPT falls inside a character
        let text = "é\n".repeat(MAX_KEPT / 3 + 100);
        let mut s = Spill::default();
        let got = s.cut(text, 2_000);
        assert!(got.contains("read_more id 0 "));
        assert!(s.kept[0].1.len() <= MAX_KEPT);
        let lines = s.kept[0].1.lines().count();
        assert!(s.read(0, lines, 2_000).unwrap().starts_with('é'));
        assert_eq!(
            s.read(0, lines + 1, 2_000),
            Err(format!(
                "Answer 0 was too long to keep whole: only its first {lines} lines are kept."
            ))
        );
        let mut s = Spill::default();
        s.cut(numbered(500), 600);
        assert_eq!(s.read(0, 501, 600), Err("Answer 0 has 500 lines.".into()));
    }

    #[test]
    fn the_spec_is_short_and_strict() {
        let v = read_more_spec();
        assert_eq!(v["function"]["name"], READ_MORE);
        let d = v["function"]["description"].as_str().unwrap();
        assert_eq!(d, "Reads more of a long tool answer that was cut.");
        assert!(d.split_whitespace().count() <= 15);
        let p = &v["function"]["parameters"];
        assert_eq!(p["properties"]["id"]["type"], "integer");
        assert_eq!(p["properties"]["from_line"]["type"], "integer");
        assert_eq!(p["required"], json!(["id", "from_line"]));
    }
}
