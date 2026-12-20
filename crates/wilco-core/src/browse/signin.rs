//! Signing in by hand (spec "Signing in"): a browser of its own on the desk with a brand-new
//! profile behind the fence, the site opened, and then nothing sent on the pipe while the person
//! signs in. Save this login reads the whole jar and the storage of every tab; the profile holds
//! only this sign-in, so everything in it belongs to it.
use super::cdp::{Cdp, Listen};
use super::launch::{self, Launched};
use super::page;
use super::proxy::{self, Fence};
use super::session::{self, Session};
use super::sites;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Signing in gives up after this long; nothing is kept.
pub const SIGN_IN_TIME: Duration = Duration::from_secs(15 * 60);
pub const NOT_A_SITE: &str = "Write the site to sign in to, such as linia.ro.";
const CLOSED: &str = "The sign-in browser closed, so nothing was kept. Add the login again.";
const CALL: Duration = Duration::from_secs(15);

/// The address a typed site opens at (`https://` unless it says `http://`) and its host,
/// lowercased and in ASCII: the login's home site.
pub fn address_of(site: &str) -> Option<(String, String)> {
    let t = site.trim();
    let url = match (
        t.starts_with("http://") || t.starts_with("https://"),
        t.contains("://"),
    ) {
        (true, _) => t.to_string(),
        (false, false) => format!("https://{t}"),
        // another scheme is not a site
        (false, true) => return None,
    };
    let host = sites::host_of(&url)?;
    Some((url::Url::parse(&url).ok()?.to_string(), host))
}

pub struct SignIn {
    /// The login's home site, as `address_of` gives it.
    pub host: String,
    launched: Launched,
    _fence: Fence,
    /// The browser's tabs, as it tells them: once it had one and has none, the window closed.
    tabs: Arc<Mutex<(bool, HashSet<String>)>>,
    _listens: Vec<Listen>,
}

/// Starts the sign-in browser on `site`. `home`: the site's host when it is in the home network,
/// which the fence then lets through.
pub fn start(
    cmd: Command,
    runtime: &Path,
    site: &str,
    home: Vec<String>,
) -> Result<SignIn, String> {
    start_with(cmd, runtime, site, home, HashMap::new())
}

/// `start` with the fixture sites a test serves by name.
#[cfg(feature = "real-browser-tests")]
pub fn start_for_tests(
    cmd: Command,
    runtime: &Path,
    site: &str,
    names: HashMap<String, SocketAddr>,
) -> Result<SignIn, String> {
    start_with(cmd, runtime, site, vec![], names)
}

fn start_with(
    cmd: Command,
    runtime: &Path,
    site: &str,
    home: Vec<String>,
    names: HashMap<String, SocketAddr>,
) -> Result<SignIn, String> {
    let (address, host) = address_of(site).ok_or(NOT_A_SITE)?;
    let fence = proxy::start(Arc::new(Mutex::new(home)), names)
        .map_err(|e| format!("Could not start the sign-in browser's network fence: {e}"))?;
    let launched = launch::launch_shown(cmd, runtime, fence.addr)?;
    let cdp = launched.cdp.clone();
    let say = |e: super::cdp::CdpError| e.to_string();
    let tabs: Arc<Mutex<(bool, HashSet<String>)>> = Arc::default();
    let (t1, t2) = (tabs.clone(), tabs.clone());
    let listens = vec![
        cdp.when("Target.targetCreated", None, move |p| {
            let info = &p["targetInfo"];
            if info["type"] == "page" {
                let mut t = t1.lock().unwrap();
                t.0 = true;
                t.1.insert(info["targetId"].as_str().unwrap_or_default().into());
            }
        }),
        cdp.when("Target.targetDestroyed", None, move |p| {
            if let Some(id) = p["targetId"].as_str() {
                t2.lock().unwrap().1.remove(id);
            }
        }),
    ];
    cdp.send(
        "Target.setDiscoverTargets",
        json!({"discover": true}),
        None,
        CALL,
    )
    .map_err(say)?;
    let all = cdp
        .send("Target.getTargets", json!({}), None, CALL)
        .map_err(say)?;
    let first = all["targetInfos"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t["type"] == "page")
        .and_then(|t| t["targetId"].as_str());
    fence.open_gate();
    // the last two calls: after them the pipe is quiet until Save, Cancel or the end
    match first {
        Some(t) => {
            let a = cdp
                .send(
                    "Target.attachToTarget",
                    json!({"targetId": t, "flatten": true}),
                    None,
                    CALL,
                )
                .map_err(say)?;
            let s = a["sessionId"].as_str().unwrap_or_default();
            cdp.send("Page.navigate", json!({ "url": address }), Some(s), CALL)
                .map_err(say)?;
        }
        None => {
            cdp.send("Target.createTarget", json!({ "url": address }), None, CALL)
                .map_err(say)?;
        }
    }
    Ok(SignIn {
        host,
        launched,
        _fence: fence,
        tabs,
        _listens: listens,
    })
}

impl SignIn {
    /// The person closed the window, or the browser ended.
    pub fn gone(&self) -> bool {
        let t = self.tabs.lock().unwrap();
        self.launched.cdp.closed() || (t.0 && t.1.is_empty())
    }

    pub fn profile(&self) -> &Path {
        &self.launched.profile
    }

    /// The person's hands in a test: the pipe to drive the page as they would.
    #[cfg(feature = "real-browser-tests")]
    pub fn cdp_for_tests(&self) -> Arc<Cdp> {
        self.launched.cdp.clone()
    }

    /// Save this login: every cookie of the browser and the storage of every tab's origins and
    /// frames, and of each cookie domain over `https://`.
    pub fn take(&self) -> Result<Session, String> {
        let cdp = &self.launched.cdp;
        if self.gone() {
            return Err(CLOSED.into());
        }
        let all = cdp
            .send("Target.getTargets", json!({}), None, CALL)
            .map_err(|_| CLOSED.to_string())?;
        let (mut sessions, mut origins) = (vec![], vec![]);
        for t in all["targetInfos"].as_array().into_iter().flatten() {
            if t["type"] != "page" {
                continue;
            }
            let Some(s) = attach(cdp, t) else { continue };
            let tree = cdp
                .send("Page.getFrameTree", json!({}), Some(&s), CALL)
                .unwrap_or(Value::Null);
            let urls = page::frames(&tree["frameTree"], usize::MAX)
                .into_iter()
                .filter_map(|f| f["url"].as_str().map(String::from))
                .chain(t["url"].as_str().map(String::from));
            for u in urls {
                let o = session::origin_of(&u);
                if !origins.contains(&o) {
                    origins.push(o);
                }
            }
            sessions.push(s);
        }
        let tabs: Vec<&str> = sessions.iter().map(String::as_str).collect();
        session::take_in(cdp, &tabs, &origins)
    }
}

fn attach(cdp: &Cdp, t: &Value) -> Option<String> {
    let a = cdp
        .send(
            "Target.attachToTarget",
            json!({"targetId": t["targetId"], "flatten": true}),
            None,
            CALL,
        )
        .ok()?;
    a["sessionId"].as_str().map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_site_opens_over_https_with_its_host_in_ascii() {
        assert_eq!(
            address_of(" Linia.RO "),
            Some(("https://linia.ro/".into(), "linia.ro".into()))
        );
        assert_eq!(
            address_of("http://linia.test/sign-in"),
            Some(("http://linia.test/sign-in".into(), "linia.test".into()))
        );
        let lookalike = address_of("lіnia.test").unwrap().1;
        assert!(
            lookalike.starts_with("xn--") && lookalike.ends_with(".test"),
            "{lookalike}"
        );
        assert_eq!(address_of(""), None);
        assert_eq!(address_of("file:///etc/passwd"), None);
    }
}
