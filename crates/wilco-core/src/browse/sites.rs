//! The job's allowed sites (spec call 4): a host is on the list when it equals an entry or ends
//! with "." plus one, compared lowercase after IDNA to ASCII; a leading "www." is dropped from
//! entries; port and http/https do not matter. No public-suffix list, so `app.linia.ro` does not
//! cover `linia.ro`.
use std::collections::BTreeSet;

#[derive(Clone, Default, Debug)]
pub struct Sites(BTreeSet<String>);

/// The host of an `http(s)` address, lowercase ASCII after IDNA (punycode), without its port.
pub fn host_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    // the url crate lowercases and punycodes the host of an http(s) address itself
    let host = u.host_str()?.trim_end_matches('.');
    (!host.is_empty()).then(|| host.to_string())
}

/// A bare host (with or without a port) as `host_of` gives it.
fn host(host_or_url: &str) -> Option<String> {
    host_of(host_or_url).or_else(|| host_of(&format!("http://{}", host_or_url.trim())))
}

/// The registrable domain of `host`: its last two labels, or three under a two-letter country
/// ending whose second level is a common one ("linia.co.uk").
/// shortcut: no public-suffix list; upgrade if a site's sign-in spans an ending this misses.
fn registrable(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    let second = [
        "co", "com", "net", "org", "gov", "edu", "ac", "ne", "or", "go",
    ];
    let three = n >= 3 && labels[n - 1].len() == 2 && second.contains(&labels[n - 2]);
    labels[n.saturating_sub(if three { 3 } else { 2 })..].join(".")
}

/// Whether two hosts belong to one site (the same registrable domain); an address only to itself.
pub fn same_site(a: &str, b: &str) -> bool {
    let (Some(a), Some(b)) = (host(a), host(b)) else {
        return false;
    };
    let ip = |h: &str| {
        h.trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok()
    };
    match ip(&a) || ip(&b) {
        true => a == b,
        false => registrable(&a) == registrable(&b),
    }
}

impl Sites {
    pub fn add(&mut self, host_or_url: &str) {
        if let Some(h) = host(host_or_url) {
            let h = h
                .strip_prefix("www.")
                .filter(|r| !r.is_empty())
                .unwrap_or(&h);
            self.0.insert(h.to_string());
        }
    }

    pub fn allows(&self, host_name: &str) -> bool {
        let Some(h) = host(host_name) else {
            return false;
        };
        self.0
            .iter()
            .any(|e| h == *e || h.strip_suffix(e.as_str()).is_some_and(|r| r.ends_with('.')))
    }

    pub fn list(&self) -> Vec<String> {
        self.0.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sites(entries: &[&str]) -> Sites {
        let mut s = Sites::default();
        for e in entries {
            s.add(e);
        }
        s
    }

    #[test]
    fn a_login_s_own_site_is_its_registrable_domain() {
        for (a, b, same) in [
            ("linia.ro", "auth.linia.ro", true),
            ("app.linia.ro", "linia.ro", true),
            ("app.linia.ro", "auth.linia.ro", true),
            ("linia.co.uk", "id.linia.co.uk", true),
            ("linia.co.uk", "other.co.uk", false),
            ("linia.ro", "accounts.google.com", false),
            ("linia.ro", "linia.ro.evil.test", false),
            ("192.168.1.5", "192.168.1.6", false),
        ] {
            assert_eq!(same_site(a, b), same, "{a} {b}");
        }
    }

    #[test]
    fn sites_match_by_dot_suffix() {
        let s = sites(&["linia.test"]);
        for h in [
            "linia.test",
            "app.linia.test",
            "a.b.linia.test",
            "LINIA.test",
        ] {
            assert!(s.allows(h), "{h}");
        }
        for h in ["alinia.test", "linia.test.evil", "test", "other.test", ""] {
            assert!(!s.allows(h), "{h}");
        }
    }

    #[test]
    fn www_is_dropped_from_entries_only() {
        let s = sites(&["www.linia.test"]);
        assert_eq!(s.list(), ["linia.test"]);
        assert!(s.allows("linia.test") && s.allows("www.linia.test"));
        // a host is compared as it is: www.other.test is not other.test's entry
        assert!(!sites(&["other.test"]).allows("wwwother.test"));
        assert!(!sites(&["linia.test"]).allows("www.other.test"));
    }

    #[test]
    fn ports_and_schemes_do_not_matter() {
        let s = sites(&["https://Linia.test:8443/account?x=1"]);
        assert_eq!(s.list(), ["linia.test"]);
        assert_eq!(
            host_of("http://linia.test:8080/a").as_deref(),
            Some("linia.test")
        );
        assert_eq!(
            host_of("HTTPS://LINIA.TEST./").as_deref(),
            Some("linia.test")
        );
        assert!(s.allows(&host_of("http://linia.test/").unwrap()));
        assert!(sites(&["linia.test:81"]).allows("linia.test"));
        for no in [
            "ftp://linia.test/",
            "javascript:alert(1)",
            "mailto:a@linia.test",
            "linia",
        ] {
            assert_eq!(host_of(no), None, "{no}");
        }
    }

    #[test]
    fn a_subdomain_entry_does_not_cover_its_parent() {
        let s = sites(&["app.linia.ro"]);
        assert!(s.allows("app.linia.ro") && s.allows("x.app.linia.ro"));
        assert!(!s.allows("linia.ro"));
        assert!(!s.allows("other.linia.ro"));
    }

    #[test]
    fn unicode_hosts_compare_and_show_as_ascii() {
        // a Cyrillic і in place of the Latin i
        let lookalike = host_of("http://l\u{0456}nia.test/").unwrap();
        assert!(lookalike.starts_with("xn--"), "{lookalike}");
        assert!(lookalike.is_ascii());
        assert!(!sites(&["linia.test"]).allows(&lookalike));
        let s = sites(&["l\u{0456}nia.test"]);
        assert_eq!(s.list(), [lookalike.as_str()]);
        assert!(s.allows(&lookalike));
        assert!(s.allows("l\u{0456}nia.test"));
        assert!(!s.allows("linia.test"));
        assert_eq!(
            host_of("http://B\u{00DC}CHER.test/").as_deref(),
            Some("xn--bcher-kva.test")
        );
    }
}
