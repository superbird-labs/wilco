//! The macOS sandbox profile (SBPL) every workshop command runs under with `sandbox-exec`:
//! the counterpart of the bwrap mounts on Linux. Built on every OS so its tests run anywhere.
use super::sandbox::Sandbox;
use std::path::{Path, PathBuf};

/// `p` as an SBPL string.
pub fn quote(p: &Path) -> String {
    let s = p.to_string_lossy();
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The profile for `s`: `tmp` is the command's own temp folder, `read` the toolchains it may use.
pub fn profile(s: &Sandbox, tmp: &Path, read: &[PathBuf]) -> String {
    let sub = |p: &Path| format!("(subpath {})", quote(p));
    let mut l = vec![
        "(version 1)".to_string(),
        "(deny default)".into(),
        "(allow process-fork process-exec sysctl-read mach-lookup ipc-posix-shm)".into(),
        // its own processes only: never the person's apps or Wilco
        "(allow signal (target same-sandbox))".into(),
    ];
    // the system and its tools, read only
    let system = [
        "/usr",
        "/bin",
        "/sbin",
        "/System",
        "/Library",
        "/opt/homebrew",
        "/private/etc",
        "/private/var/db/timezone",
        "/dev",
    ];
    for p in system
        .iter()
        .map(Path::new)
        .chain(read.iter().map(PathBuf::as_path))
    {
        l.push(format!("(allow file-read* {})", sub(p)));
    }
    // the path to each folder is read to find it (getattrlist on every parent), never listed
    l.push("(allow file-read-metadata)".into());
    // the names at the top of the disk (/Users, /System…), not what is in them: every process
    // reads them as it starts (libignition), and aborts with no word when refused
    l.push(r#"(allow file-read-data (literal "/"))"#.into());
    l.push(format!("(allow file-read* {})", sub(&s.data)));
    for p in [s.root.as_path(), tmp] {
        l.push(format!("(allow file-read* file-write* {})", sub(p)));
    }
    l.push(format!("(allow file-write* {})", sub(&s.data.join("home"))));
    l.push(r#"(allow file-write* (literal "/dev/null") (literal "/dev/tty"))"#.into());
    // the project's history and Wilco's own folder stay as they are; only the fake home is written
    l.push(format!(
        "(deny file-write* {} {})",
        sub(&s.root.join(".git")),
        sub(&s.root.join(".wilco"))
    ));
    l.push(format!(
        "(allow file-write* {})",
        sub(&s.root.join(".wilco/home"))
    ));
    if s.net {
        // the internet, but never this computer itself, as pasta's namespace keeps Linux's out:
        // no loopback address (SBPL's "localhost" is every one of them), no socket of another
        // program (a Docker socket) but the system's name lookup. Later rules win.
        l.push("(allow network*)".into());
        l.push(r#"(deny network-outbound (remote ip "localhost:*"))"#.into());
        l.push("(deny network-outbound (remote unix-socket))".into());
        // and nothing listens on this computer's own addresses or takes a connection in
        l.push(r#"(deny network-bind (local ip "localhost:*"))"#.into());
        l.push("(deny network-inbound)".into());
        l.push(format!(
            "(allow network-outbound (remote unix-socket {}) (remote unix-socket {}))",
            sub(&s.root),
            sub(tmp)
        ));
        // name lookup, in the form Apple's own profiles use (inside remote unix-socket it
        // was denied)
        l.push(r#"(allow network-outbound (literal "/private/var/run/mDNSResponder"))"#.into());
    }
    l.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kite(net: bool) -> Sandbox {
        Sandbox {
            root: "/Users/ana/code/kite".into(),
            real_home: "/Users/ana".into(),
            data: "/Users/ana/Library/Application Support/wilco/shop/kite".into(),
            net,
        }
    }

    const TMP: &str = "/private/var/folders/x/wilco-tmp";

    #[test]
    fn the_profile_denies_by_default_and_writes_only_the_project_and_its_temp() {
        let p = profile(&kite(false), Path::new(TMP), &[]);
        assert!(p.starts_with("(version 1)\n(deny default)"), "{p}");
        assert!(p.contains(r#"(allow file-read* file-write* (subpath "/Users/ana/code/kite"))"#));
        assert!(p.contains(&format!(
            r#"(allow file-read* file-write* (subpath "{TMP}"))"#
        )));
        assert!(p.contains(r#"(deny file-write* (subpath "/Users/ana/code/kite/.git") (subpath "/Users/ana/code/kite/.wilco"))"#));
        assert!(!p.contains("network"));
        assert!(
            !p.contains(r#"(subpath "/Users/ana")"#),
            "never the whole home"
        );
        // what a command may write: nothing else
        let writes: Vec<&str> = p.lines().filter(|l| l.contains("file-write")).collect();
        for w in &writes {
            assert!(
                w.starts_with("(deny")
                    || w.contains(r#""/Users/ana/code/kite"#)
                    || w.contains(TMP)
                    || w.contains(r#"/wilco/shop/kite/home""#)
                    || w.contains(r#""/dev/null""#)
                    || w.contains(r#""/dev/tty""#),
                "{w}"
            );
        }
    }

    #[test]
    fn the_top_of_the_disk_is_listed_but_nothing_under_it_is_read() {
        let p = profile(&kite(false), Path::new(TMP), &[]);
        assert!(p.contains(r#"(allow file-read-data (literal "/"))"#), "{p}");
        // the literal only: never a subpath of /
        assert!(!p.contains(r#"(subpath "/")"#), "{p}");
    }

    #[test]
    fn a_command_signals_only_what_runs_in_its_own_sandbox() {
        let p = profile(&kite(false), Path::new(TMP), &[]);
        assert!(p.contains("(allow signal (target same-sandbox))"), "{p}");
        assert!(
            !p.lines()
                .any(|l| l.contains("signal") && !l.contains("same-sandbox")),
            "{p}"
        );
    }

    #[test]
    fn the_internet_switch_adds_network() {
        let p = profile(&kite(true), Path::new(TMP), &[]);
        assert!(p.contains("(allow network*)"));
    }

    #[test]
    fn the_internet_never_reaches_this_computer_itself() {
        let p = profile(&kite(true), Path::new(TMP), &[]);
        let allow = p.find("(allow network*)").unwrap();
        // later rules win: each deny comes after the allow
        for deny in [
            r#"(deny network-outbound (remote ip "localhost:*"))"#,
            "(deny network-outbound (remote unix-socket))",
        ] {
            assert!(p.find(deny).is_some_and(|d| d > allow), "{deny}\n{p}");
        }
        // sockets in the project and its temp folder, and the system's name lookup, stay open
        let sockets = p
            .find(
                r#"(allow network-outbound (remote unix-socket (subpath "/Users/ana/code/kite"))"#,
            )
            .unwrap();
        assert!(
            sockets
                > p.find("(deny network-outbound (remote unix-socket))")
                    .unwrap()
        );
        assert!(p.contains(&format!(r#"(remote unix-socket (subpath "{TMP}"))"#)));
        // in the form Apple's own profiles use: inside (remote unix-socket …) it never matched
        let dns = r#"(allow network-outbound (literal "/private/var/run/mDNSResponder"))"#;
        assert!(p.find(dns).is_some_and(|d| d > sockets), "{p}");
        assert!(!p.contains(r#"(remote unix-socket (literal"#), "{p}");
        // nothing listens on this computer's own addresses, nothing comes in
        for deny in [
            r#"(deny network-bind (local ip "localhost:*"))"#,
            "(deny network-inbound)",
        ] {
            assert!(p.find(deny).is_some_and(|d| d > allow), "{deny}\n{p}");
        }
        // and with the internet off there is no network at all
        assert!(!profile(&kite(false), Path::new(TMP), &[]).contains("network"));
    }

    #[test]
    fn a_quote_in_a_path_cannot_end_the_string() {
        assert_eq!(quote(Path::new(r#"/a"b\c"#)), r#""/a\"b\\c""#);
        // a profile with one stays one string per path
        let mut s = kite(false);
        s.root = r#"/Users/ana/x") (allow file-write* (subpath "/"#.into();
        let p = profile(&s, Path::new(TMP), &[]);
        assert!(!p.contains(r#"(subpath "/")"#), "{p}");
    }

    #[test]
    fn the_writable_home_is_allowed_after_the_deny() {
        let p = profile(&kite(false), Path::new(TMP), &[]);
        let deny = p.find(r#"(deny file-write* (subpath "/Users/ana/code/kite/.git")"#);
        let home = p.find(r#"(allow file-write* (subpath "/Users/ana/code/kite/.wilco/home"))"#);
        assert!(deny.is_some() && home.is_some() && home > deny, "{p}");
    }

    #[test]
    fn toolchains_and_the_data_folder_are_read_only_and_its_home_writable() {
        let tools = [PathBuf::from("/Users/ana/.rustup")];
        let p = profile(&kite(false), Path::new(TMP), &tools);
        assert!(p.contains(r#"(allow file-read* (subpath "/Users/ana/.rustup"))"#));
        assert!(!p.contains(r#"file-write* (subpath "/Users/ana/.rustup")"#));
        assert!(p.contains(
            r#"(allow file-read* (subpath "/Users/ana/Library/Application Support/wilco/shop/kite"))"#
        ));
        assert!(p.contains(
            r#"(allow file-write* (subpath "/Users/ana/Library/Application Support/wilco/shop/kite/home"))"#
        ));
    }
}
