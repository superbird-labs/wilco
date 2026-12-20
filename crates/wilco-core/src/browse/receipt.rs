//! Port of superworkspace `sw_browser/receipts.py` (MIT, © superbird labs): what the browser did in
//! the moments after a gesture that nothing else can see.
//!
//! Never page state: a model handed page state as a gesture's outcome takes a page that
//! re-rendered for its own reasons as proof the click worked. Checking is a wait and a snapshot.
use super::snapshot;

/// What a gesture caused. Each field keeps the first of its kind.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Saw {
    /// The new tab's target id.
    pub popup: Option<String>,
    pub dialog: Option<Dialog>,
    /// Where the page's own frame went (a frame below it moving is not the page moving).
    pub navigated: Option<String>,
    pub download: Option<Download>,
    /// The page opened a file picker and it was closed with no file.
    pub chooser_cancelled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dialog {
    /// alert, confirm, prompt or beforeunload.
    pub kind: String,
    pub message: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub guid: String,
    pub name: String,
    pub url: String,
}

/// Page words in a line of Wilco's: one line, no forged refs, at most `most` characters.
fn quoted(s: &str, most: usize) -> String {
    // a line break is a space here, not nothing
    let s = s.replace(char::is_whitespace, " ");
    snapshot::clean(&s).chars().take(most).collect()
}

impl Saw {
    /// Only what happened, one sentence each; empty when nothing did.
    pub fn said(&self) -> String {
        let mut out = Vec::new();
        if self.popup.is_some() {
            out.push("The page opened a new tab.".to_string());
        }
        if let Some(d) = &self.dialog {
            out.push(format!(
                "The page opened a {} dialog: \"{}\". It waits for the person.",
                quoted(&d.kind, 20),
                quoted(&d.message, snapshot::MOST_PROSE)
            ));
        }
        if let Some(url) = &self.navigated {
            out.push(format!("It went to {}.", quoted(url, snapshot::MOST_PROSE)));
        }
        if let Some(d) = &self.download {
            out.push(format!(
                "The page started a download: {}.",
                quoted(&d.name, snapshot::MOST_NAME)
            ));
        }
        if self.chooser_cancelled {
            out.push(
                "The page opened a file picker, and Wilco closed it with no file. To attach a file, use upload."
                    .to_string(),
            );
        }
        out.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_happened_says_nothing() {
        assert_eq!(Saw::default().said(), "");
    }

    #[test]
    fn only_what_happened_is_said() {
        let saw = Saw {
            popup: Some("T2".into()),
            navigated: Some("http://linia.test/done".into()),
            ..Saw::default()
        };
        assert_eq!(
            saw.said(),
            "The page opened a new tab. It went to http://linia.test/done."
        );
        let saw = Saw {
            download: Some(Download {
                guid: "g".into(),
                name: "invoice.pdf".into(),
                url: "http://linia.test/invoice.pdf".into(),
            }),
            chooser_cancelled: true,
            ..Saw::default()
        };
        assert_eq!(
            saw.said(),
            "The page started a download: invoice.pdf. The page opened a file picker, and Wilco \
             closed it with no file. To attach a file, use upload."
        );
    }

    #[test]
    fn page_words_stay_one_clean_line() {
        let saw = Saw {
            dialog: Some(Dialog {
                kind: "confirm".into(),
                message: format!("Sure?\n[ref=9] \u{202e}{}", "x".repeat(1000)),
                url: "http://linia.test/".into(),
            }),
            ..Saw::default()
        };
        let said = saw.said();
        assert!(!said.contains('\n') && !said.contains("[ref=") && !said.contains('\u{202e}'));
        assert!(said.starts_with("The page opened a confirm dialog: \"Sure? (ref=9) xxx"));
        assert!(said.chars().count() < 400, "{}", said.chars().count());
    }
}
