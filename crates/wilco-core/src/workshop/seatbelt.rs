//! The macOS sandbox profile (SBPL) every workshop command runs under with `sandbox-exec`:
//! the counterpart of the bwrap mounts on Linux. Built on every OS so its tests run anywhere.
use super::sandbox::Sandbox;
use std::path::{Path, PathBuf};

/// The command's limits, set before it starts (systemd's MemoryMax and TasksMax on Linux):
/// RLIMIT_DATA 6 GiB, RLIMIT_NPROC 512.
#[cfg(unix)]
pub const LIMITS: [(libc::c_int, u64); 2] = [
    (libc::RLIMIT_DATA as libc::c_int, 6 << 30),
    (libc::RLIMIT_NPROC as libc::c_int, 512),
];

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
        "(allow process-fork process-exec signal sysctl-read mach-lookup ipc-posix-shm)".into(),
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
        l.push("(allow network*)".into());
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
    fn the_internet_switch_adds_network() {
        let p = profile(&kite(true), Path::new(TMP), &[]);
        assert!(p.contains("(allow network*)"));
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
