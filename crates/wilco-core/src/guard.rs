//! The repeat guard: the same call with the same result is warned at [`WARN_AT`]
//! and stopped at [`STOP_AT`], counted over the last [`WINDOW`] calls.
use serde_json::Value;

pub const WINDOW: usize = 8;
pub const WARN_AT: usize = 3;
pub const STOP_AT: usize = 5;

#[derive(Debug, PartialEq)]
pub enum Repeat {
    Fine,
    Warn(usize),
    Stop,
    /// The same name and args [`STOP_AT`] times with changing results: told once
    /// per call, never stopped.
    Again(usize),
}

#[derive(Default)]
pub struct Repeats {
    /// (call and result, call alone) of the last [`WINDOW`] calls.
    keys: Vec<(u64, u64)>,
    /// The hash of the newest picture: a call with none is keyed on it, so a press
    /// after a new look is a new call.
    picture: u64,
    /// Calls the backstop has spoken about: it speaks once per call.
    spoke: Vec<u64>,
}

fn hash(v: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::hash::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

impl Repeats {
    /// Counts this call among the last [`WINDOW`]; a call is its name, args, answer and
    /// picture (or the newest picture seen). The same name and args with changing
    /// results is [`Repeat::Again`] once, when its count reaches [`STOP_AT`].
    pub fn see(
        &mut self,
        name: &str,
        args: &Value,
        answer: &str,
        picture: Option<&[u8]>,
    ) -> Repeat {
        if let Some(p) = picture {
            self.picture = hash(p);
        }
        let call = hash((name, args.to_string()));
        let key = hash((call, answer, self.picture));
        self.keys.push((key, call));
        if self.keys.len() > WINDOW {
            self.keys.remove(0);
        }
        let same = self.keys.iter().filter(|k| k.0 == key).count();
        let again = self.keys.iter().filter(|k| k.1 == call).count();
        match same {
            n if n >= STOP_AT => Repeat::Stop,
            n if n >= WARN_AT => Repeat::Warn(n),
            _ if again == STOP_AT && !self.spoke.contains(&call) => {
                self.spoke.push(call);
                Repeat::Again(again)
            }
            _ => Repeat::Fine,
        }
    }
}

pub fn again(n: usize) -> String {
    format!("You have made this same call {n} times. Try something else, or give your answer.")
}

pub fn warning(n: usize) -> String {
    format!("Same call, same result, {n} times. Try something else, or give your answer.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_same_call_and_result_warns_at_3_and_stops_at_5() {
        let mut r = Repeats::default();
        let got: Vec<Repeat> = (0..5)
            .map(|_| r.see("clock", &json!({"a": 1}), "09:00", None))
            .collect();
        use Repeat::*;
        assert_eq!(got, vec![Fine, Fine, Warn(3), Warn(4), Stop]);
    }

    #[test]
    fn a_new_result_is_a_new_call() {
        let mut r = Repeats::default();
        let got: Vec<Repeat> = ["a", "b", "a", "b", "a"]
            .iter()
            .enumerate()
            .map(|(i, a)| r.see("look", &json!({}), a, Some(&[i as u8])))
            .collect();
        // never the same result; only the backstop speaks, at the fifth
        use Repeat::*;
        assert_eq!(got, vec![Fine, Fine, Fine, Fine, Again(5)]);
    }

    #[test]
    fn back_and_forth_counts() {
        let mut r = Repeats::default();
        let mut last = Repeat::Fine;
        for name in ["a", "b", "a", "b", "a"] {
            last = r.see(name, &json!({}), "same", None);
        }
        assert_eq!(last, Repeat::Warn(3));
    }

    #[test]
    fn a_call_with_no_picture_takes_the_last_picture_seen() {
        let mut r = Repeats::default();
        for i in 0..3u8 {
            assert_eq!(
                r.see("look", &json!({}), "the screen", Some(&[i])),
                Repeat::Fine
            );
            assert_eq!(r.see("press", &json!({}), "pressed", None), Repeat::Fine);
        }
        // nothing new seen in between: the same press is the same call
        assert_eq!(r.see("press", &json!({}), "pressed", None), Repeat::Fine);
        assert_eq!(r.see("press", &json!({}), "pressed", None), Repeat::Warn(3));
    }

    #[test]
    fn the_same_call_with_new_answers_is_told_once_at_5_and_never_stops() {
        let mut r = Repeats::default();
        let got: Vec<Repeat> = (0..8)
            .map(|i| r.see("clock", &json!({}), &i.to_string(), None))
            .collect();
        use Repeat::*;
        assert_eq!(
            got,
            vec![Fine, Fine, Fine, Fine, Again(5), Fine, Fine, Fine]
        );
        assert!(r.keys.len() <= WINDOW, "kept to the window");
    }

    #[test]
    fn the_backstop_speaks_once_per_call() {
        let mut r = Repeats::default();
        for i in 0..5 {
            r.see("clock", &json!({}), &i.to_string(), None);
        }
        // three other calls, then a clock: the oldest clock leaves the window, the count is five again
        for i in 0..3 {
            r.see("look", &json!({ "i": i }), "x", None);
        }
        assert_eq!(r.see("clock", &json!({}), "9", None), Repeat::Fine);
    }

    #[test]
    fn calls_older_than_the_window_are_forgotten() {
        let run = |between: usize| {
            let mut r = Repeats::default();
            r.see("a", &json!({}), "same", None);
            r.see("a", &json!({}), "same", None);
            for i in 0..between {
                r.see("b", &json!({ "i": i }), "same", None);
            }
            r.see("a", &json!({}), "same", None)
        };
        // the window is this call and the 7 before it
        assert_eq!(run(WINDOW - 3), Repeat::Warn(3));
        assert_eq!(run(WINDOW - 2), Repeat::Fine);
    }
}
