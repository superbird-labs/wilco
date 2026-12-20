//! Port of superworkspace `service/walls.py` (MIT, © superbird labs): whether a page is a wall, a
//! check only a person can pass, a page turning the browser away, or a sign-in form.
//!
//! Seen, said, and never answered. Nothing here clicks, types, waits out or works around a
//! CAPTCHA, a proof of work or a sign-in; a job that meets one pauses for the person.
use super::page::{Page, PageError};
use super::session;

/// What a page turning a browser away is titled, lowercased.
pub const BLOCKED: [&str; 7] = [
    "attention required",
    "you have been blocked",
    "access denied",
    "403 forbidden",
    "request blocked",
    "error 1020",
    "error 1015",
];
/// What a page asking whether a person is there is titled, lowercased. "not a bot" is Anubis,
/// a proof of work in the page, titled "Making sure you're not a bot!".
pub const CHALLENGE: [&str; 12] = [
    "just a moment",
    "verify you are human",
    "are you a robot",
    "captcha",
    "security check",
    "checking your browser",
    "one more step",
    "human verification",
    "ddos-guard",
    "please verify",
    "not a bot",
    "unusual activity",
];
/// What a challenge widget leaves in the page, whatever the title says.
pub const MARKERS: &str = "iframe[src*=\"recaptcha\"], iframe[src*=\"hcaptcha\"], \
iframe[src*=\"challenges.cloudflare.com\"], iframe[src*=\"arkoselabs\"], iframe[src*=\"funcaptcha\"], \
.g-recaptcha, .h-captcha, .cf-turnstile, #challenge-form, #cf-challenge-running, \
#anubis_challenge, script[src*=\"anubis\"]";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wall {
    Blocked,
    Challenge,
    SignedOut,
}

impl Wall {
    /// Why the job paused, in words the person acts on.
    pub fn said(self) -> &'static str {
        match self {
            Wall::Blocked | Wall::Challenge => {
                "This page wants a check only you can do. Take over to do it."
            }
            Wall::SignedOut => "This page asks you to sign in. Take over to do it.",
        }
    }
}

pub fn wall_of(title: &str) -> Option<Wall> {
    let words = title.to_lowercase();
    if BLOCKED.iter().any(|w| words.contains(w)) {
        return Some(Wall::Blocked);
    }
    if CHALLENGE.iter().any(|w| words.contains(w)) {
        return Some(Wall::Challenge);
    }
    None
}

/// The wall this page is, if any. Reads only, in Wilco's world: no input goes out.
pub fn wall_on(page: &Page) -> Result<Option<Wall>, PageError> {
    if let Some(w) = wall_of(&page.title()?) {
        return Ok(Some(w));
    }
    let markers = format!(
        "window.__sw.all({}).length > 0",
        serde_json::Value::from(MARKERS)
    );
    if page.evaluate(&markers)? == true {
        return Ok(Some(Wall::Challenge));
    }
    Ok(session::looks_signed_out(page)?.map(|_| Wall::SignedOut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walls_by_title() {
        for (title, wall) in [
            ("Attention Required! | Cloudflare", Some(Wall::Blocked)),
            ("You have been blocked", Some(Wall::Blocked)),
            ("Access Denied", Some(Wall::Blocked)),
            ("403 Forbidden", Some(Wall::Blocked)),
            ("Error 1020", Some(Wall::Blocked)),
            ("Just a moment...", Some(Wall::Challenge)),
            ("Verify you are human", Some(Wall::Challenge)),
            ("Making sure you're not a bot!", Some(Wall::Challenge)),
            ("DDoS-Guard", Some(Wall::Challenge)),
            ("One more step", Some(Wall::Challenge)),
            // a page turning the browser away is that, whatever else it says
            ("Captcha: access denied", Some(Wall::Blocked)),
            ("Linia · Ana", None),
            ("Invoices", None),
            ("", None),
        ] {
            assert_eq!(wall_of(title), wall, "{title}");
        }
    }

    #[test]
    fn walls_say_take_over() {
        assert_eq!(
            Wall::Challenge.said(),
            "This page wants a check only you can do. Take over to do it."
        );
        assert_eq!(Wall::Blocked.said(), Wall::Challenge.said());
        assert_eq!(
            Wall::SignedOut.said(),
            "This page asks you to sign in. Take over to do it."
        );
    }
}
