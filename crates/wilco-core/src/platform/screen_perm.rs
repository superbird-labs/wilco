//! Your screen on a Mac needs two of the person's permissions: Screen Recording (to see it)
//! and Accessibility (to click and type). The first time Wilco explains before macOS asks.

pub const EXPLAIN: &str = "To use your screen, Wilco needs Screen Recording (to see it) and Accessibility (to click and type). macOS will ask for both. Every action still asks you first.";
pub const WAITING: &str = "Turn on Wilco in System Settings, Privacy and Security, Screen Recording and Accessibility, then try again.";

/// The two permissions: whether each is granted, and asking macOS for each.
pub trait Probe {
    fn screen(&self) -> bool;
    fn input(&self) -> bool;
    fn ask_screen(&self);
    fn ask_input(&self);
}

#[derive(Debug, PartialEq)]
pub enum Ready {
    Yes,
    /// Not asked yet: the line explains, and nothing asks macOS until the person goes on.
    Explain(&'static str),
    /// Asked: macOS was asked for what is missing, and the line says where to turn it on.
    Waiting(&'static str),
}

/// Whether Your screen can be used; `asked_before`: the person went on past [`EXPLAIN`].
pub fn ready(p: &dyn Probe, asked_before: bool) -> Ready {
    let (screen, input) = (p.screen(), p.input());
    if screen && input {
        return Ready::Yes;
    }
    if !asked_before {
        return Ready::Explain(EXPLAIN);
    }
    if !screen {
        p.ask_screen();
    }
    if !input {
        p.ask_input();
    }
    Ready::Waiting(WAITING)
}

/// Waits up to `within` for `shown()` to say no: Wilco's windows gone and another app in front.
pub fn gone_within(shown: impl Fn() -> bool, within: std::time::Duration) -> bool {
    let until = std::time::Instant::now() + within;
    loop {
        if !shown() {
            return true;
        }
        if std::time::Instant::now() >= until {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The line when another app holds the stop `keys`: no job on the screen starts without them.
pub fn stop_taken(keys: &str) -> String {
    format!("{keys} stops a job on your screen, and another app holds it. Free it, then try again.")
}

/// Wilco's own app windows, put away for a whole job on the person's screen and brought back
/// once when it ends: shown again after each action, one would take the front from the
/// person's app.
pub struct PutAway<W>(std::sync::Mutex<Vec<W>>);

impl<W> PutAway<W> {
    pub const fn new() -> Self {
        PutAway(std::sync::Mutex::new(Vec::new()))
    }

    /// Hides each of `shown` and keeps it; an error means Wilco could not step aside.
    pub fn away(
        &self,
        shown: impl IntoIterator<Item = W>,
        hide: impl Fn(&W) -> Result<(), String>,
    ) -> Result<(), String> {
        for w in shown {
            hide(&w)?;
            self.0.lock().unwrap().push(w);
        }
        Ok(())
    }

    /// Shows again what [`away`](Self::away) hid, once; true when anything came back (a Mac
    /// then unhides the app itself, which keeps its windows out of sight while hidden).
    pub fn back(&self, show: impl Fn(&W)) -> bool {
        let away: Vec<W> = self.0.lock().unwrap().drain(..).collect();
        away.iter().for_each(show);
        !away.is_empty()
    }
}

impl<W> Default for PutAway<W> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::is_secret_role;
    use std::cell::Cell;

    struct P(bool, bool, Cell<u8>);
    impl Probe for P {
        fn screen(&self) -> bool {
            self.0
        }
        fn input(&self) -> bool {
            self.1
        }
        fn ask_screen(&self) {
            self.2.set(self.2.get() + 1)
        }
        fn ask_input(&self) {
            self.2.set(self.2.get() + 10)
        }
    }

    #[test]
    fn both_granted_is_ready() {
        assert!(matches!(
            ready(&P(true, true, Cell::new(0)), false),
            Ready::Yes
        ));
        assert!(matches!(
            ready(&P(true, true, Cell::new(0)), true),
            Ready::Yes
        ));
    }

    #[test]
    fn the_first_time_explains_before_macos_asks() {
        let p = P(false, false, Cell::new(0));
        assert!(matches!(ready(&p, false), Ready::Explain(EXPLAIN)));
        assert_eq!(p.2.get(), 0);
    }

    #[test]
    fn after_asking_it_asks_macos_once_and_says_where_to_turn_it_on() {
        let p = P(false, true, Cell::new(0));
        assert!(matches!(ready(&p, true), Ready::Waiting(WAITING)));
        assert_eq!(p.2.get(), 1);
        let p = P(false, false, Cell::new(0));
        assert!(matches!(ready(&p, true), Ready::Waiting(WAITING)));
        assert_eq!(p.2.get(), 11, "both asked, each once");
    }

    #[test]
    fn hidden_only_once_wilco_is_seen_gone_within_the_wait() {
        use std::time::{Duration, Instant};
        // gone on the third look
        let looks = Cell::new(0);
        let shown = || {
            looks.set(looks.get() + 1);
            looks.get() < 3
        };
        assert!(gone_within(shown, Duration::from_secs(2)));
        assert_eq!(looks.get(), 3);
        // never gone: no, and no longer than the wait
        let t = Instant::now();
        assert!(!gone_within(|| true, Duration::from_millis(200)));
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_app_window_stays_away_between_actions_and_comes_back_once_at_the_end() {
        use std::cell::RefCell;
        // the app's window: shown, and every hide and show it got
        struct W(&'static str, Cell<bool>);
        let app = W("sheets", Cell::new(true));
        let said = RefCell::new(vec![]);
        let away: PutAway<&W> = PutAway::new();
        let hide = |w: &&W| {
            w.1.set(false);
            said.borrow_mut().push(format!("hide {}", w.0));
            Ok(())
        };
        let shown = || [&app].into_iter().filter(|w| w.1.get());
        // two actions: each steps aside, and between them the window stays hidden
        for _ in 0..2 {
            away.away(shown(), hide).unwrap();
            assert!(!app.1.get(), "hidden during the action");
            assert!(!app.1.get(), "and still after it");
        }
        // the job ends: back once, and said, so a Mac unhides the app too
        let back = |w: &&W| {
            w.1.set(true);
            said.borrow_mut().push(format!("show {}", w.0));
        };
        assert!(away.back(back));
        assert!(!away.back(back), "nothing left to bring back");
        assert!(app.1.get());
        assert_eq!(*said.borrow(), ["hide sheets", "show sheets"]);
        // a window that will not hide: nothing may act
        let stuck = W("sheets", Cell::new(true));
        let fails = |_: &&W| Err("no".to_string());
        assert_eq!(away.away([&stuck], fails), Err("no".into()));
    }

    #[test]
    fn a_stop_key_taken_says_so() {
        // neither macOS nor Windows says which app holds a key
        assert_eq!(
            stop_taken("Control+Alt+Escape"),
            "Control+Alt+Escape stops a job on your screen, and another app holds it. Free it, then try again."
        );
    }

    #[test]
    fn mac_secure_fields_are_secret() {
        assert!(is_secret_role("AXSecureTextField"));
    }
}
