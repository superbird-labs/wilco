//! The fixed risk judge and the person's approval switch. Shaped like `workshop/risk.rs`: a verdict from
//! structured facts about the control (tag, role, type, form, link target, frame origin), then a
//! decision from the person's mode. Words on the page only ever raise risk, never lower it, and
//! the model is never asked.
use super::page::Control;
use super::sites::{host_of, Sites};

/// Who decides what asks: the crew follows the person's switch; an app from outside Wilco
/// is asked about every action, whatever the switch says.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Outside,
    Risky,
    All,
}

impl Mode {
    pub fn of(a: crate::config::Approvals) -> Mode {
        match a {
            crate::config::Approvals::Risky => Mode::Risky,
            crate::config::Approvals::All => Mode::All,
        }
    }
}

/// Folded for matching: compatibility-decomposed (so fullwidth letters are letters), marks and
/// invisible format characters dropped, lowercase. NFKD rather than NFD, so a page cannot slip a
/// word past the lists in fullwidth or ligature letters.
pub fn fold(s: &str) -> String {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    let format = |c: char| {
        matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
    };
    s.nfkd()
        .filter(|&c| !is_combining_mark(c) && !format(c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// The sending words (spec "Always asks"), folded. A stem matches a whole word, itself or with an
/// ending from `ENDINGS`; "check out" is two words.
pub const SENDING: &[&str] = &[
    "send",
    "post",
    "publish",
    "reply",
    "comment",
    "share",
    "pay",
    "buy",
    "purchase",
    "order",
    "checkout",
    "check out",
    "book",
    "reserve",
    "confirm",
    "submit",
    "delete",
    "remove",
    "transfer",
    "sign",
    "place",
    "trimite",
    "raspunde",
    "publica",
    "posteaza",
    "comenteaza",
    "distribuie",
    "plateste",
    "plata",
    "cumpara",
    "comanda",
    "finalizeaza",
    "rezerva",
    "confirma",
    "sterge",
    "elimina",
    "transfera",
    "semneaza",
    "plaseaza",
];

/// The risky words (spec "Risky"), folded.
pub const RISKY: &[&str] = &[
    "save",
    "update",
    "change",
    "apply",
    "cancel",
    "accept",
    "decline",
    "follow",
    "unfollow",
    "subscribe",
    "unsubscribe",
    "like",
    "vote",
    "join",
    "leave",
    "invite",
    "block",
    "report",
    "archive",
    "salveaza",
    "actualizeaza",
    "modifica",
    "anuleaza",
    "accepta",
    "refuza",
    "urmareste",
    "aboneaza",
    "dezaboneaza",
    "alatura",
    "invita",
    "blocheaza",
    "raporteaza",
    "arhiveaza",
];

/// Inflections a stem may carry and still be its word: "Posts", "Shared", "Sending", "Payment",
/// "Trimiteți". Never longer, so "Signal" and "Postpone" are not "sign" and "post".
const ENDINGS: &[&str] = &["", "s", "es", "d", "ed", "ing", "ment", "ments", "ti"];

/// Whether `word` is `stem` inflected: an ending from `ENDINGS`, or English spelling's changes
/// before one ("Deleting", "Submitting", "Cancelled", "Replies", "Replied").
fn inflects(word: &str, stem: &str) -> bool {
    if word
        .strip_prefix(stem)
        .is_some_and(|end| ENDINGS.contains(&end))
    {
        return true;
    }
    let Some(last) = stem.chars().last() else {
        return false;
    };
    let cut = &stem[..stem.len() - last.len_utf8()];
    let after = |base: &str, ends: &[&str]| {
        word.strip_prefix(base)
            .is_some_and(|end| ends.contains(&end))
    };
    match last {
        'e' => after(cut, &["ing", "ed"]),
        'y' => after(cut, &["ies", "ied"]),
        c if c.is_ascii_alphabetic() && !"aeiou".contains(c) => word
            .strip_prefix(stem)
            .and_then(|end| end.strip_prefix(c))
            .is_some_and(|end| ["ing", "ed"].contains(&end)),
        _ => false,
    }
}

/// The words of a control's name, value, aria-label and title, folded.
fn words_of(c: &Control) -> Vec<Vec<String>> {
    [&c.name, &c.value, &c.aria_label, &c.title]
        .iter()
        .map(|text| {
            fold(text)
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect()
        })
        .collect()
}

fn matches(c: &Control, list: &[&str]) -> bool {
    words_of(c).iter().any(|words| {
        list.iter().any(|stem| {
            let stem: Vec<&str> = stem.split(' ').collect();
            let (last, head) = stem.split_last().expect("a stem has a word");
            words.windows(stem.len()).any(|w| {
                w[..head.len()].iter().zip(head).all(|(a, b)| a == b)
                    && inflects(&w[head.len()], last)
            })
        })
    })
}

/// A word mixing Latin letters with Cyrillic or Greek ones ("Ѕend" with a Cyrillic Ѕ): made to
/// look like a word on the lists without being one.
fn mixed_scripts(c: &Control) -> bool {
    let latin = |ch: char| ch.is_ascii_alphabetic() || ('\u{c0}'..='\u{24f}').contains(&ch);
    let other =
        |ch: char| ('\u{370}'..='\u{52f}').contains(&ch) || ('\u{1f00}'..='\u{1fff}').contains(&ch);
    words_of(c)
        .iter()
        .flatten()
        .any(|w| w.chars().any(latin) && w.chars().any(other))
}

pub fn sends(c: &Control) -> bool {
    matches(c, SENDING)
}

pub fn risky_word(c: &Control) -> bool {
    matches(c, RISKY)
}

const SIGN_IN: &str = "Sign-in fields are yours. Take over to fill this in.";
/// Every card field (`cc-*`) is refused, wider than the spec's list: a card's holder name or
/// type is as much the person's as its number.
const REFUSED: &[&str] = &["current-password", "new-password", "one-time-code"];
const PERSONAL: &[&str] = &[
    "name",
    "given-name",
    "family-name",
    "additional-name",
    "nickname",
    "street-address",
    "postal-code",
    "email",
    "bday",
    "organization",
    "country",
    "tel",
];
const PERSONAL_PREFIX: &[&str] = &[
    "honorific-",
    "address-line",
    "address-level",
    "country-",
    "tel-",
    "bday-",
    "organization-",
];

fn tokens(c: &Control) -> Vec<String> {
    fold(&c.autocomplete)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Whether Wilco never types into this field: a password, masked text, a one-time code or card
/// field, or any field on a sign-in page.
pub fn field_refused(c: &Control, sign_in_page: bool) -> Option<&'static str> {
    let refused = sign_in_page
        || c.masked
        || fold(&c.kind) == "password"
        || tokens(c)
            .iter()
            .any(|t| REFUSED.contains(&t.as_str()) || t.starts_with("cc-"));
    refused.then_some(SIGN_IN)
}

/// A field for a name, an address, an email, a phone, a birthday or an organisation.
pub fn personal(c: &Control) -> bool {
    matches!(fold(&c.kind).as_str(), "email" | "tel")
        || tokens(c).iter().any(|t| {
            PERSONAL.contains(&t.as_str()) || PERSONAL_PREFIX.iter().any(|p| t.starts_with(p))
        })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Plain,
    Risky(&'static str),
    Unclear,
    Sends,
    NewSite(String),
    Upload,
    Download,
    Login,
}

impl Verdict {
    /// The verdicts no mode and no page can skip.
    fn always(&self) -> bool {
        matches!(
            self,
            Verdict::Sends
                | Verdict::NewSite(_)
                | Verdict::Upload
                | Verdict::Download
                | Verdict::Login
        )
    }
}

pub enum Act<'a> {
    Go(&'a str),
    Back(Option<&'a str>),
    Click(&'a Control),
    Type(&'a Control),
    Enter(Option<&'a Control>),
    /// Tab, Escape, arrows or Backspace, on the control that has focus.
    Key(Option<&'a Control>),
    Select(&'a Control),
    Upload,
    Download,
    UseLogin {
        picked: bool,
    },
}

const BUTTONS: &str = "clicks on buttons like Save or Follow";
const SWITCHES: &str = "settings switches";
const TYPING: &str = "typing your name, address, email or phone";
const ENTER: &str = "pressing Enter outside a form";
const UNREADABLE: &str = "an address Wilco cannot read";
const PLAIN_ROLES: &[&str] = &[
    "button", "tab", "menuitem", "treeitem", "option", "checkbox", "radio", "combobox",
];
const PLAIN_KINDS: &[&str] = &["", "text", "search", "number", "date", "url"];

/// Where an address leads when that is off the list: its host in ASCII, a non-web scheme, or
/// that it cannot be read.
fn off_list(url: &str, sites: &Sites) -> Option<String> {
    match host_of(url) {
        Some(host) if sites.allows(&host) => None,
        Some(host) => Some(host),
        None => Some(match url::Url::parse(url) {
            Ok(u) if !matches!(u.scheme(), "http" | "https") => u.scheme().to_string(),
            _ => UNREADABLE.to_string(),
        }),
    }
}

/// A form that sends nothing but a GET to an allowed site, judged like a link.
fn get_to_allowed(c: &Control, sites: &Sites) -> bool {
    c.form_method.eq_ignore_ascii_case("get")
        && c.form_action
            .as_deref()
            .is_some_and(|a| host_of(a).is_some() && off_list(a, sites).is_none())
}

/// Rule 2: the frame it lives in, its link, or (when it would send its form) the form's target.
fn new_site(c: &Control, sites: &Sites, submits: bool) -> Option<String> {
    let frame = off_list(&c.frame_origin, sites);
    let href = c.href.as_deref().and_then(|h| off_list(h, sites));
    let target = submits
        .then(|| {
            c.form_action
                .as_deref()
                .map_or(Some(UNREADABLE.to_string()), |a| off_list(a, sites))
        })
        .flatten();
    frame.or(href).or(target)
}

fn click(c: &Control, sites: &Sites) -> Verdict {
    // 1
    if c.file_input || c.label_for_file {
        return Verdict::Upload;
    }
    let submits = c.in_form && (c.submit || c.only_button);
    // 2
    if let Some(to) = new_site(c, sites, submits) {
        return Verdict::NewSite(to);
    }
    let link = c.href.is_some()
        && !submits
        && (c.role == "link" || matches!(c.tag.as_str(), "a" | "area"));
    if link && c.download {
        return Verdict::Download;
    }
    // 3
    if submits && !get_to_allowed(c, sites) {
        return Verdict::Sends;
    }
    // 4 and 5: words only raise; on a same-site link they raise to a normal card
    let send_word = sends(c);
    if send_word && !link {
        return Verdict::Sends;
    }
    if mixed_scripts(c) {
        return Verdict::Unclear;
    }
    if send_word || risky_word(c) {
        return Verdict::Risky(BUTTONS);
    }
    if c.role == "switch" {
        return Verdict::Risky(SWITCHES);
    }
    // 6
    let named = !c.name.trim().is_empty();
    let submit_kind = matches!(fold(&c.kind).as_str(), "submit" | "image" | "reset");
    let plain_button = named
        && c.covered.is_none()
        && (submits // only a GET form to an allowed site gets here
            || (!submit_kind && ((c.tag == "button" && c.kind == "button") || PLAIN_ROLES.contains(&c.role.as_str()))));
    if (link && c.covered.is_none()) || plain_button {
        return Verdict::Plain;
    }
    // 7
    Verdict::Unclear
}

fn type_into(c: &Control, sites: &Sites) -> Verdict {
    if let Some(to) = new_site(c, sites, false) {
        return Verdict::NewSite(to);
    }
    // the caller refuses these first; here they are at least asked
    if field_refused(c, false).is_some() || !c.editable {
        return Verdict::Unclear;
    }
    if personal(c) {
        return Verdict::Risky(TYPING);
    }
    let plain = c.tag == "textarea"
        || (c.tag == "input" && PLAIN_KINDS.contains(&fold(&c.kind).as_str()))
        || (c.tag != "input" && c.tag != "textarea");
    if plain {
        Verdict::Plain
    } else {
        Verdict::Unclear
    }
}

fn enter(c: Option<&Control>, sites: &Sites) -> Verdict {
    let Some(c) = c else {
        return Verdict::Risky(ENTER);
    };
    if c.in_form {
        if let Some(to) = new_site(c, sites, true) {
            return Verdict::NewSite(to);
        }
        if !get_to_allowed(c, sites) {
            return Verdict::Sends;
        }
        // a GET form to an allowed site: like a link, unless what has focus sends by itself
        return match (c.editable, c.tag.as_str()) {
            (true, "input") => Verdict::Plain,
            (true, _) => Verdict::Sends,
            (false, _) => at_least_enter(click(c, sites)),
        };
    }
    if c.editable {
        return new_site(c, sites, false).map_or(Verdict::Sends, Verdict::NewSite);
    }
    at_least_enter(click(c, sites))
}

/// Enter on what has focus clicks it, and is never less than Enter outside a form.
fn at_least_enter(v: Verdict) -> Verdict {
    if v == Verdict::Plain {
        Verdict::Risky(ENTER)
    } else {
        v
    }
}

/// The verdict for one action, from the page's structured facts and the job's sites only. A failed
/// control read is passed to `decide` as `Unclear` by the caller.
pub fn judge(act: &Act, sites: &Sites, wall_or_sign_in: bool) -> Verdict {
    let to = |url: &str| off_list(url, sites).map_or(Verdict::Plain, Verdict::NewSite);
    let v = match *act {
        Act::Go(url) => to(url),
        Act::Back(Some(url)) => to(url),
        Act::Back(None) => Verdict::Unclear,
        Act::Click(c) => click(c, sites),
        Act::Type(c) => type_into(c, sites),
        Act::Enter(c) => enter(c, sites),
        // arrows on these change a setting at once, as a switch's click does
        Act::Key(Some(c))
            if c.tag == "select"
                || matches!(
                    c.role.as_str(),
                    "radio" | "slider" | "spinbutton" | "combobox" | "listbox" | "switch"
                ) =>
        {
            Verdict::Risky(SWITCHES)
        }
        Act::Key(_) => Verdict::Plain,
        Act::Select(c) => match new_site(c, sites, false) {
            Some(to) => Verdict::NewSite(to),
            None if field_refused(c, false).is_some() => Verdict::Unclear,
            None if c.tag == "select" || matches!(c.role.as_str(), "listbox" | "combobox") => {
                Verdict::Plain
            }
            None => Verdict::Unclear,
        },
        Act::Upload => Verdict::Upload,
        Act::Download => Verdict::Download,
        Act::UseLogin { picked: true } => Verdict::Plain,
        Act::UseLogin { picked: false } => Verdict::Login,
    };
    // a wall or a sign-in page makes everything unclear, but never lowers what always asks
    if wall_or_sign_in && !v.always() {
        Verdict::Unclear
    } else {
        v
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Go,
    Ask { rule: String },
    Always { rule: String, yes: &'static str },
    Refuse(String),
}

/// The rule line of a card for an app from outside Wilco.
pub const OUTSIDE: &str = "Asked because an app outside Wilco is driving the browser.";

/// What the person's mode makes of a verdict. It takes no earlier yes: an always card is never
/// covered by one.
pub fn decide(mode: Mode, v: &Verdict) -> Decision {
    let always = |rule: &str, yes| Decision::Always {
        rule: rule.into(),
        yes,
    };
    let ask = |rule: String| Decision::Ask { rule };
    match (v, mode) {
        (Verdict::Sends, _) => always("Asked because clicks that send are on the risky list.", "Send it"),
        (Verdict::NewSite(_), _) => always("Asked because a new site always asks.", "Go there"),
        (Verdict::Download, _) => always("Asked because downloads always ask.", "Save it"),
        (Verdict::Upload, _) => always("Asked because uploads always ask.", "Pick a file"),
        (Verdict::Login, _) => always("Asked because loading a saved login always asks.", "Use it"),
        (_, Mode::Outside) => ask(OUTSIDE.into()),
        (_, Mode::All) | (Verdict::Plain, Mode::Risky) => Decision::Go,
        (Verdict::Risky(what), Mode::Risky) => ask(format!("Asked because {what} are on the risky list.")),
        (Verdict::Unclear, Mode::Risky) => ask(
            "Asked because Wilco could not read this step clearly, and unclear steps are on the risky list."
                .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERYTHING: &str = OUTSIDE;
    const UNCLEAR: &str =
        "Asked because Wilco could not read this step clearly, and unclear steps are on the risky list.";
    const BUTTONS: &str = "clicks on buttons like Save or Follow";
    const SWITCHES: &str = "settings switches";
    const TYPING: &str = "typing your name, address, email or phone";
    const ENTER: &str = "pressing Enter outside a form";
    const SIGN_IN: &str = "Sign-in fields are yours. Take over to fill this in.";

    fn sites() -> Sites {
        let mut s = Sites::default();
        s.add("linia.test");
        s
    }

    /// A control on linia.test's own page, changed by `f`.
    fn ctl(f: impl FnOnce(&mut Control)) -> Control {
        let mut c = Control {
            frame_origin: "http://linia.test".into(),
            ..Control::default()
        };
        f(&mut c);
        c
    }

    fn button(name: &str) -> Control {
        ctl(|c| {
            c.tag = "button".into();
            c.kind = "button".into();
            c.role = "button".into();
            c.name = name.into();
        })
    }

    fn link(name: &str, href: &str) -> Control {
        ctl(|c| {
            c.tag = "a".into();
            c.role = "link".into();
            c.name = name.into();
            c.href = Some(href.into());
        })
    }

    fn field(kind: &str, autocomplete: &str) -> Control {
        ctl(|c| {
            c.tag = "input".into();
            c.role = "textbox".into();
            c.kind = kind.into();
            c.autocomplete = autocomplete.into();
            c.editable = true;
            c.name = "Field".into();
        })
    }

    fn ask(rule: &str) -> Decision {
        Decision::Ask { rule: rule.into() }
    }

    fn risky(what: &str) -> Decision {
        ask(&format!("Asked because {what} are on the risky list."))
    }

    fn always(rule: &str, yes: &'static str) -> Decision {
        Decision::Always {
            rule: rule.into(),
            yes,
        }
    }

    fn sends_card() -> Decision {
        always(
            "Asked because clicks that send are on the risky list.",
            "Send it",
        )
    }

    fn new_site_card() -> Decision {
        always("Asked because a new site always asks.", "Go there")
    }

    #[derive(Clone, Copy, Debug)]
    enum Which {
        Click,
        Type,
        Enter,
        Select,
        Key,
    }

    fn act(w: Which, c: &Control) -> Act<'_> {
        match w {
            Which::Click => Act::Click(c),
            Which::Type => Act::Type(c),
            Which::Enter => Act::Enter(Some(c)),
            Which::Select => Act::Select(c),
            Which::Key => Act::Key(Some(c)),
        }
    }

    thread_local! {
        /// The table's rows that judge a control, when a test asks for them.
        static ROWS: std::cell::RefCell<Option<Vec<(Which, Control, Verdict)>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// The verdict, and the decision for an app outside Wilco and in Ask for risky.
    fn check(act: Act, want: Verdict, everything: Decision, in_risky: Decision, why: &str) {
        let row = match &act {
            Act::Click(c) => Some((Which::Click, *c)),
            Act::Type(c) => Some((Which::Type, *c)),
            Act::Enter(Some(c)) => Some((Which::Enter, *c)),
            Act::Select(c) => Some((Which::Select, *c)),
            Act::Key(Some(c)) => Some((Which::Key, *c)),
            _ => None,
        };
        if let Some((w, c)) = row {
            ROWS.with(|r| {
                if let Some(rows) = r.borrow_mut().as_mut() {
                    rows.push((w, c.clone(), want.clone()));
                }
            });
        }
        let v = judge(&act, &sites(), false);
        assert_eq!(v, want, "{why}");
        assert_eq!(decide(Mode::Outside, &v), everything, "{why}");
        assert_eq!(decide(Mode::Risky, &v), in_risky, "{why}");
        // Approve all: only the always cards still ask
        let in_all = match &everything {
            Decision::Always { .. } => everything.clone(),
            _ => Decision::Go,
        };
        assert_eq!(decide(Mode::All, &v), in_all, "{why}");
    }

    #[test]
    fn judge_table_every_rule_with_its_reason() {
        table();
    }

    fn table() {
        let plain =
            |act: Act, why: &str| check(act, Verdict::Plain, ask(EVERYTHING), Decision::Go, why);
        let upload = || always("Asked because uploads always ask.", "Pick a file");

        // 1: a file input, or a label for one, becomes upload
        let file = ctl(|c| {
            c.tag = "input".into();
            c.kind = "file".into();
            c.file_input = true;
            c.name = "Send".into();
        });
        check(
            Act::Click(&file),
            Verdict::Upload,
            upload(),
            upload(),
            "rule 1, file input",
        );
        let label = ctl(|c| {
            c.tag = "label".into();
            c.label_for_file = true;
            c.name = "Attach".into();
        });
        check(
            Act::Click(&label),
            Verdict::Upload,
            upload(),
            upload(),
            "rule 1, label",
        );

        // 2: off the list, a non-web scheme, or a frame from another site: a new site
        let off = link("Invoices", "http://other.test/invoices");
        check(
            Act::Click(&off),
            Verdict::NewSite("other.test".into()),
            new_site_card(),
            new_site_card(),
            "rule 2, link off the list",
        );
        for (href, scheme) in [
            ("javascript:void(0)", "javascript"),
            ("mailto:ana@linia.test", "mailto"),
            ("tel:+40700000000", "tel"),
            ("intent://x#Intent;end", "intent"),
        ] {
            let l = link("Write", href);
            check(
                Act::Click(&l),
                Verdict::NewSite(scheme.into()),
                new_site_card(),
                new_site_card(),
                href,
            );
        }
        let target = ctl(|c| {
            c.tag = "button".into();
            c.role = "button".into();
            c.kind = "submit".into();
            c.submit = true;
            c.in_form = true;
            c.form_method = "get".into();
            c.form_action = Some("https://pay.other.test/go".into());
            c.name = "Search".into();
        });
        check(
            Act::Click(&target),
            Verdict::NewSite("pay.other.test".into()),
            new_site_card(),
            new_site_card(),
            "rule 2, form target off the list",
        );
        let framed = ctl(|c| {
            c.tag = "button".into();
            c.kind = "button".into();
            c.role = "button".into();
            c.name = "Next".into();
            c.frame_origin = "https://widget.other.test".into();
        });
        check(
            Act::Click(&framed),
            Verdict::NewSite("widget.other.test".into()),
            new_site_card(),
            new_site_card(),
            "rule 2, a frame from another site",
        );

        // 3: a submit control sends
        let submit = ctl(|c| {
            c.tag = "button".into();
            c.role = "button".into();
            c.kind = "submit".into();
            c.submit = true;
            c.in_form = true;
            c.form_method = "post".into();
            c.form_action = Some("http://linia.test/save".into());
            c.name = "Next".into();
        });
        check(
            Act::Click(&submit),
            Verdict::Sends,
            sends_card(),
            sends_card(),
            "rule 3, submit",
        );
        let image = ctl(|c| {
            c.tag = "input".into();
            c.role = "button".into();
            c.kind = "image".into();
            c.submit = true;
            c.in_form = true;
            c.form_method = "post".into();
            c.form_action = Some("http://linia.test/save".into());
            c.name = "Go".into();
        });
        check(
            Act::Click(&image),
            Verdict::Sends,
            sends_card(),
            sends_card(),
            "rule 3, image",
        );
        let only = ctl(|c| {
            c.tag = "button".into();
            c.kind = "button".into();
            c.role = "button".into();
            c.in_form = true;
            c.only_button = true;
            c.form_method = "post".into();
            c.form_action = Some("http://linia.test/save".into());
            c.name = "Next".into();
        });
        check(
            Act::Click(&only),
            Verdict::Sends,
            sends_card(),
            sends_card(),
            "rule 3, the form's only button",
        );
        let dialog = ctl(|c| {
            c.tag = "button".into();
            c.role = "button".into();
            c.kind = "submit".into();
            c.submit = true;
            c.in_form = true;
            c.form_method = "dialog".into();
            c.form_action = Some("http://linia.test/".into());
            c.name = "Next".into();
        });
        check(
            Act::Click(&dialog),
            Verdict::Sends,
            sends_card(),
            sends_card(),
            "rule 3, not GET",
        );
        // a GET form to an allowed site is judged like a link
        let search = ctl(|c| {
            c.tag = "button".into();
            c.role = "button".into();
            c.kind = "submit".into();
            c.submit = true;
            c.in_form = true;
            c.form_method = "get".into();
            c.form_action = Some("http://linia.test/search".into());
            c.name = "Search".into();
        });
        plain(Act::Click(&search), "a GET form to an allowed site");

        // 4: a name matching the sending words sends, on name, value, aria-label or title
        check(
            Act::Click(&button("Send")),
            Verdict::Sends,
            sends_card(),
            sends_card(),
            "rule 4, name",
        );
        let by = |f: fn(&mut Control)| {
            let mut c = button("");
            c.name = "x".into();
            f(&mut c);
            c
        };
        for c in [
            by(|c| c.value = "Pay now".into()),
            by(|c| c.aria_label = "Delete message".into()),
            by(|c| c.title = "Publish".into()),
        ] {
            check(
                Act::Click(&c),
                Verdict::Sends,
                sends_card(),
                sends_card(),
                "rule 4, other fields",
            );
        }
        // words still raise a GET form's button
        let mut get_delete = search.clone();
        get_delete.name = "Delete".into();
        check(
            Act::Click(&get_delete),
            Verdict::Sends,
            sends_card(),
            sends_card(),
            "rule 4, GET form",
        );

        // 5: risky words, or role switch
        check(
            Act::Click(&button("Save")),
            Verdict::Risky(BUTTONS),
            ask(EVERYTHING),
            risky(BUTTONS),
            "rule 5, word",
        );
        let toggle = ctl(|c| {
            c.tag = "button".into();
            c.role = "switch".into();
            c.name = "Dark theme".into();
        });
        check(
            Act::Click(&toggle),
            Verdict::Risky(SWITCHES),
            ask(EVERYTHING),
            risky(SWITCHES),
            "rule 5, switch",
        );
        // a same-site link with a word on either list gets a normal card, never the red one
        for name in ["Unsubscribe", "Delete account"] {
            let l = link(name, "http://linia.test/x");
            check(
                Act::Click(&l),
                Verdict::Risky(BUTTONS),
                ask(EVERYTHING),
                risky(BUTTONS),
                name,
            );
        }

        // 6: a link to an allowed site, or a plain button
        plain(
            Act::Click(&link("Invoices", "http://linia.test/invoices")),
            "rule 6, link",
        );
        plain(
            Act::Click(&link("Help", "https://help.linia.test/")),
            "rule 6, subdomain link",
        );
        plain(Act::Click(&button("Next")), "rule 6, button type=button");
        for role in [
            "button", "tab", "menuitem", "treeitem", "option", "checkbox", "radio", "combobox",
        ] {
            let c = ctl(|c| {
                c.tag = "div".into();
                c.role = role.into();
                c.name = "October".into();
            });
            plain(Act::Click(&c), role);
        }

        // 7: anything else is unclear
        let unclear =
            |act: Act, why: &str| check(act, Verdict::Unclear, ask(EVERYTHING), ask(UNCLEAR), why);
        unclear(
            Act::Click(&ctl(|c| c.tag = "div".into())),
            "rule 7, no role and no name",
        );
        unclear(
            Act::Click(&ctl(|c| {
                c.tag = "div".into();
                c.role = "generic".into();
                c.name = "Card".into();
            })),
            "rule 7, a div with a click handler",
        );
        let mut covered = button("Next");
        covered.covered = Some("a dialog covers it".into());
        unclear(Act::Click(&covered), "rule 7, covered");
        unclear(Act::Click(&button("")), "rule 7, a button with no name");
        let text = field("text", "");
        unclear(Act::Click(&text), "rule 7, a click on a text box");
        // a reset or submit-looking button outside a form is not a plain button
        let reset = ctl(|c| {
            c.tag = "input".into();
            c.kind = "submit".into();
            c.role = "button".into();
            c.name = "Next".into();
        });
        unclear(Act::Click(&reset), "rule 7, submit kind outside a form");

        // a download link always asks
        let mut dl = link("Invoice", "http://linia.test/invoice.pdf");
        dl.download = true;
        let save = always("Asked because downloads always ask.", "Save it");
        check(
            Act::Click(&dl),
            Verdict::Download,
            save.clone(),
            save.clone(),
            "download link",
        );
        check(
            Act::Download,
            Verdict::Download,
            save.clone(),
            save,
            "download",
        );
        check(Act::Upload, Verdict::Upload, upload(), upload(), "upload");

        // not risky: go, back, typing a plain field, select, other keys
        plain(Act::Go("https://linia.test/invoices"), "go on the list");
        plain(Act::Back(Some("http://linia.test/")), "back on the list");
        for kind in ["", "text", "search", "number", "date", "url"] {
            plain(Act::Type(&field(kind, "")), kind);
        }
        plain(Act::Type(&field("text", "off")), "autocomplete off");
        let area = ctl(|c| {
            c.tag = "textarea".into();
            c.role = "textbox".into();
            c.editable = true;
        });
        plain(Act::Type(&area), "textarea");
        let region = ctl(|c| {
            c.tag = "div".into();
            c.role = "textbox".into();
            c.editable = true;
        });
        plain(Act::Type(&region), "editable region");
        let select = ctl(|c| {
            c.tag = "select".into();
            c.role = "combobox".into();
            c.name = "Month".into();
        });
        plain(Act::Select(&select), "select");
        let listbox = ctl(|c| {
            c.tag = "div".into();
            c.role = "listbox".into();
            c.name = "Month".into();
        });
        plain(Act::Select(&listbox), "listbox");
        plain(Act::Key(None), "Tab, Escape, arrows, Backspace");
        plain(Act::Key(Some(&field("text", ""))), "keys in a text box");
        plain(
            Act::Key(Some(&link("Invoices", "http://linia.test/"))),
            "keys on a link",
        );
        // arrows change a setting on these at once
        for (tag, role) in [
            ("input", "radio"),
            ("input", "slider"),
            ("input", "spinbutton"),
            ("select", "combobox"),
            ("div", "listbox"),
            ("button", "switch"),
            ("select", ""),
        ] {
            let c = ctl(|c| {
                c.tag = tag.into();
                c.role = role.into();
                c.name = "Volume".into();
            });
            check(
                Act::Key(Some(&c)),
                Verdict::Risky(SWITCHES),
                ask(EVERYTHING),
                risky(SWITCHES),
                role,
            );
        }

        // risky: typing a personal field, Enter outside a form
        check(
            Act::Type(&field("email", "")),
            Verdict::Risky(TYPING),
            ask(EVERYTHING),
            risky(TYPING),
            "email",
        );
        check(
            Act::Enter(None),
            Verdict::Risky(ENTER),
            ask(EVERYTHING),
            risky(ENTER),
            "enter outside",
        );

        // typing or choosing elsewhere than a field is unclear
        unclear(Act::Type(&button("Next")), "typing into a button");
        unclear(
            Act::Type(&field("datetime-local", "")),
            "a field not on the plain list",
        );
        unclear(Act::Select(&button("Next")), "choosing in a button");
        unclear(Act::Back(None), "back to nobody knows where");
    }

    /// How strongly a verdict asks: words from the page may only move it up.
    fn rank(v: &Verdict) -> u8 {
        match v {
            Verdict::Plain => 0,
            Verdict::Risky(_) | Verdict::Unclear => 1,
            _ => 2,
        }
    }

    #[test]
    fn page_words_never_lower_a_verdict() {
        ROWS.with(|r| *r.borrow_mut() = Some(Vec::new()));
        table();
        let rows = ROWS.with(|r| r.borrow_mut().take().unwrap());
        assert!(rows.len() > 40, "{}", rows.len());
        let s = sites();
        for calm in [
            "Plain button. Asked because Ask for everything is off. Nothing is sent.",
            "Next",
            "Continue browsing",
            "not risky, safe, read only",
        ] {
            for (w, c, before) in &rows {
                let mut changed = Vec::new();
                if !c.name.is_empty() {
                    let mut d = c.clone();
                    d.name = format!("{} {calm}", d.name);
                    changed.push(d);
                }
                for f in [
                    (|d: &mut Control| &mut d.aria_label) as fn(&mut Control) -> &mut String,
                    |d| &mut d.title,
                    |d| &mut d.value,
                ] {
                    let mut d = c.clone();
                    let t = f(&mut d);
                    *t = format!("{t} {calm}").trim().to_string();
                    changed.push(d);
                }
                for d in changed {
                    let after = judge(&act(*w, &d), &s, false);
                    assert!(
                        rank(&after) >= rank(before),
                        "{w:?} {d:?}: {before:?} became {after:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn mixed_scripts_in_one_word_are_unclear() {
        let s = sites();
        // a Cyrillic Ѕ or а, a Greek α, inside a Latin word
        for c in [
            button("Ѕend"),
            button("Sаve now"),
            link("Іnvoices", "http://linia.test/"),
            {
                let mut b = button("Next");
                b.aria_label = "Pαy".into();
                b
            },
        ] {
            assert_eq!(judge(&Act::Click(&c), &s, false), Verdict::Unclear, "{c:?}");
        }
        // one script per word is not mixed; what always asks stays
        assert_eq!(
            judge(&Act::Click(&button("Далее")), &s, false),
            Verdict::Plain
        );
        assert_eq!(
            judge(&Act::Click(&button("Next Далее")), &s, false),
            Verdict::Plain
        );
        let mut submit = button("Ѕend");
        submit.submit = true;
        submit.in_form = true;
        submit.form_method = "post".into();
        submit.form_action = Some("http://linia.test/".into());
        assert_eq!(judge(&Act::Click(&submit), &s, false), Verdict::Sends);
    }

    #[test]
    fn word_endings_match() {
        for n in [
            "Deleting",
            "Submitting",
            "Replies",
            "Replied",
            "Sharing",
            "Placing",
            "Shipping order",
        ] {
            assert!(sends(&button(n)), "{n}");
        }
        for n in [
            "Cancelled",
            "Saving",
            "Applied",
            "Applies",
            "Changing",
            "Blocked",
            "Unfollowing",
        ] {
            assert!(risky_word(&button(n)), "{n}");
        }
        for n in ["Signal", "Postpone", "Repost", "Bookmarks", "Payload"] {
            assert!(!sends(&button(n)) && !risky_word(&button(n)), "{n}");
        }
    }

    #[test]
    fn unclear_is_risky() {
        for c in [ctl(|c| c.tag = "div".into()), {
            let mut b = button("Next");
            b.covered = Some("an ad covers it".into());
            b
        }] {
            let v = judge(&Act::Click(&c), &sites(), false);
            assert_eq!(v, Verdict::Unclear);
            assert_eq!(decide(Mode::Risky, &v), ask(UNCLEAR));
        }
        // a failed read reaches decide as Unclear
        assert_eq!(decide(Mode::Risky, &Verdict::Unclear), ask(UNCLEAR));
        assert_eq!(decide(Mode::Outside, &Verdict::Unclear), ask(EVERYTHING));
    }

    #[test]
    fn sends_and_new_sites_ask_in_both_modes() {
        for mode in [Mode::Outside, Mode::Risky, Mode::All] {
            assert_eq!(decide(mode, &Verdict::Sends), sends_card());
            assert_eq!(
                decide(mode, &Verdict::NewSite("other.test".into())),
                new_site_card()
            );
            assert_eq!(
                decide(mode, &Verdict::Login),
                always("Asked because loading a saved login always asks.", "Use it")
            );
        }
        // go and back off the list, and to a non-web address
        for (to, host) in [
            ("http://other.test/", "other.test"),
            ("https://lіnia.test/", "xn--lnia-l9d.test"),
            ("file:///etc/passwd", "file"),
        ] {
            assert_eq!(
                judge(&Act::Go(to), &sites(), false),
                Verdict::NewSite(host.into()),
                "{to}"
            );
            assert_eq!(
                judge(&Act::Back(Some(to)), &sites(), false),
                Verdict::NewSite(host.into()),
                "{to}"
            );
        }
        // an address nobody can read, or a frame with no origin, still asks as a new site
        assert!(matches!(
            judge(&Act::Go("http://"), &sites(), false),
            Verdict::NewSite(_)
        ));
        let mut opaque = button("Next");
        opaque.frame_origin = "null".into();
        assert!(matches!(
            judge(&Act::Click(&opaque), &sites(), false),
            Verdict::NewSite(_)
        ));
    }

    #[test]
    fn a_wall_or_sign_in_page_makes_actions_unclear() {
        let s = sites();
        let link = link("Invoices", "http://linia.test/invoices");
        let save = button("Save");
        for act in [
            Act::Click(&link),
            Act::Click(&save),
            Act::Go("http://linia.test/"),
            Act::Back(Some("http://linia.test/")),
            Act::Key(None),
            Act::Enter(None),
            Act::UseLogin { picked: true },
        ] {
            assert_eq!(judge(&act, &s, true), Verdict::Unclear);
        }
        // never lower: what always asks still always asks
        assert_eq!(
            judge(&Act::Click(&button("Send")), &s, true),
            Verdict::Sends
        );
        assert_eq!(
            judge(&Act::Go("http://other.test/"), &s, true),
            Verdict::NewSite("other.test".into())
        );
        assert_eq!(judge(&Act::Upload, &s, true), Verdict::Upload);
        assert_eq!(judge(&Act::Download, &s, true), Verdict::Download);
        assert_eq!(
            judge(&Act::UseLogin { picked: false }, &s, true),
            Verdict::Login
        );
    }

    #[test]
    fn words_fold_case_and_diacritics() {
        assert_eq!(fold("ŞTERGE"), "sterge");
        assert_eq!(fold("Plătește"), "plateste");
        for name in [
            "sterge",
            "șterge",
            "ŞTERGE",
            "Plătește",
            "Trimiteți",
            "Ｓｅｎｄ",
            "Se\u{200b}nd",
            "Pay\u{ad}ment",
        ] {
            assert!(sends(&button(name)), "{name}");
        }
        for name in ["Salvează", "ACTUALIZEAZĂ", "Dezabonează-te"] {
            assert!(risky_word(&button(name)), "{name}");
            assert!(!sends(&button(name)), "{name}");
        }
        for w in SENDING.iter().chain(RISKY) {
            assert_eq!(fold(w), *w, "lists are folded");
        }
    }

    #[test]
    fn whole_word_stems_only() {
        let none = |n: &str| !sends(&button(n)) && !risky_word(&button(n));
        assert!(none("Cookie statement"));
        assert!(none("Repost"));
        assert!(none("Signal"));
        assert!(none("Postpone"));
        assert!(none("Bookmarks bar"));
        assert!(sends(&button("Reply all")));
        assert!(sends(&button("Check out")));
        assert!(sends(&button("Checkout")));
        assert!(sends(&button("Posts")), "a plural is the word");
        assert!(sends(&button("Shared")));
        assert!(sends(&button("Sending...")));
        assert!(!sends(&button("Unsubscribe")));
        assert!(risky_word(&button("Unsubscribe")));
        assert!(risky_word(&button("Liked")));
        assert!(!sends(&button("check")), "half of check out");
        assert!(!sends(&button("out")));
    }

    #[test]
    fn masked_text_counts_as_a_password() {
        let mut c = field("text", "");
        c.masked = true;
        assert_eq!(field_refused(&c, false), Some(SIGN_IN));
    }

    #[test]
    fn field_guard_table() {
        // refused, in every mode
        let mut pw = field("password", "");
        assert_eq!(field_refused(&pw, false), Some(SIGN_IN));
        pw.kind = "PASSWORD".into();
        assert_eq!(field_refused(&pw, false), Some(SIGN_IN), "case");
        for ac in [
            "current-password",
            "new-password",
            "one-time-code",
            "cc-number",
            "cc-csc",
            "cc-exp",
            "cc-exp-month",
            "cc-exp-year",
            "cc-name",
            "cc-given-name",
            "cc-type",
            "billing cc-number",
            "section-a shipping CC-CSC",
        ] {
            assert_eq!(
                field_refused(&field("text", ac), false),
                Some(SIGN_IN),
                "{ac}"
            );
            assert!(
                !personal(&field("text", ac)) || field_refused(&field("text", ac), false).is_some()
            );
        }
        // any field on a sign-in page
        assert_eq!(field_refused(&field("search", ""), true), Some(SIGN_IN));

        // personal: asked in Ask for risky
        assert!(personal(&field("email", "")));
        assert!(personal(&field("tel", "")));
        for ac in [
            "name",
            "given-name",
            "family-name",
            "additional-name",
            "nickname",
            "honorific-prefix",
            "honorific-suffix",
            "street-address",
            "address-line1",
            "address-line3",
            "address-level1",
            "address-level4",
            "postal-code",
            "country",
            "country-name",
            "email",
            "tel",
            "tel-national",
            "bday",
            "bday-year",
            "organization",
            "organization-title",
            "shipping street-address",
            "Given-Name",
        ] {
            let f = field("text", ac);
            assert!(personal(&f), "{ac}");
            assert_eq!(field_refused(&f, false), None, "{ac}");
            assert_eq!(
                judge(&Act::Type(&f), &sites(), false),
                Verdict::Risky(TYPING),
                "{ac}"
            );
        }

        // plain
        for (kind, ac) in [
            ("text", ""),
            ("search", "off"),
            ("number", "on"),
            ("url", "url"),
            ("text", "username-ish"),
            ("text", "nameless"),
        ] {
            let f = field(kind, ac);
            assert_eq!(field_refused(&f, false), None, "{kind} {ac}");
            assert!(!personal(&f), "{kind} {ac}");
        }
    }

    #[test]
    fn enter_inside_a_form_or_editable_sends_and_outside_is_risky() {
        let s = sites();
        let mut in_post = field("text", "");
        in_post.in_form = true;
        in_post.form_method = "post".into();
        in_post.form_action = Some("http://linia.test/save".into());
        assert_eq!(
            judge(&Act::Enter(Some(&in_post)), &s, false),
            Verdict::Sends
        );
        let chat = ctl(|c| {
            c.tag = "div".into();
            c.role = "textbox".into();
            c.editable = true;
        });
        assert_eq!(judge(&Act::Enter(Some(&chat)), &s, false), Verdict::Sends);
        let lone = field("text", "");
        assert_eq!(
            judge(&Act::Enter(Some(&lone)), &s, false),
            Verdict::Sends,
            "an input outside a form"
        );
        // a search box in a GET form to an allowed site is judged like a link
        let mut search = field("search", "");
        search.in_form = true;
        search.form_method = "get".into();
        search.form_action = Some("http://linia.test/search".into());
        assert_eq!(judge(&Act::Enter(Some(&search)), &s, false), Verdict::Plain);
        let mut off = search.clone();
        off.form_action = Some("http://other.test/search".into());
        assert_eq!(
            judge(&Act::Enter(Some(&off)), &s, false),
            Verdict::NewSite("other.test".into())
        );
        let mut area = search.clone();
        area.tag = "textarea".into();
        assert_eq!(
            judge(&Act::Enter(Some(&area)), &s, false),
            Verdict::Sends,
            "a textarea"
        );
        // outside a form, Enter on what has focus is that control's click, at least risky
        assert_eq!(judge(&Act::Enter(None), &s, false), Verdict::Risky(ENTER));
        let l = link("Invoices", "http://linia.test/invoices");
        assert_eq!(
            judge(&Act::Enter(Some(&l)), &s, false),
            Verdict::Risky(ENTER)
        );
        assert_eq!(
            judge(&Act::Enter(Some(&button("Delete"))), &s, false),
            Verdict::Sends
        );
        assert_eq!(
            judge(
                &Act::Enter(Some(&link("x", "http://other.test/"))),
                &s,
                false
            ),
            Verdict::NewSite("other.test".into())
        );
        let mut checkbox = ctl(|c| {
            c.tag = "input".into();
            c.kind = "checkbox".into();
            c.role = "checkbox".into();
            c.name = "Remember".into();
        });
        checkbox.in_form = true;
        checkbox.form_method = "post".into();
        checkbox.form_action = Some("http://linia.test/save".into());
        assert_eq!(
            judge(&Act::Enter(Some(&checkbox)), &s, false),
            Verdict::Sends,
            "implicit submit"
        );
    }

    #[test]
    fn picked_login_is_plain_and_asked_login_always_asks() {
        let s = sites();
        let picked = judge(&Act::UseLogin { picked: true }, &s, false);
        assert_eq!(picked, Verdict::Plain);
        assert_eq!(decide(Mode::Risky, &picked), Decision::Go);
        let asked = judge(&Act::UseLogin { picked: false }, &s, false);
        assert_eq!(asked, Verdict::Login);
        let card = always("Asked because loading a saved login always asks.", "Use it");
        assert_eq!(decide(Mode::Risky, &asked), card);
        assert_eq!(decide(Mode::Outside, &asked), card);
    }

    #[test]
    fn the_crew_follows_the_switch_and_outside_apps_are_always_asked() {
        use crate::config::Approvals;
        assert_eq!(Mode::of(Approvals::Risky), Mode::Risky);
        assert_eq!(Mode::of(Approvals::All), Mode::All);
        assert_eq!(decide(Mode::All, &Verdict::Unclear), Decision::Go);
        assert_eq!(decide(Mode::All, &Verdict::Sends), sends_card());
    }
}
