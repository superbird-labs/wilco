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
    fn mac_secure_fields_are_secret() {
        assert!(is_secret_role("AXSecureTextField"));
    }
}
