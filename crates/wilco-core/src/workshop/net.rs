//! The internet for one job: pasta gives the command a network namespace of
//! its own, IPv4 only, with no way to the host's loopback or the LAN.
use crate::platform::process::HeldStart;
use std::net::Ipv4Addr;
use std::path::Path;
use std::process::Command;

pub const DNS: &str = "198.18.0.53";
const NO_PASTA: &str =
    "Internet for workshop jobs needs pasta (the passt package). It stays off until then.";
pub const TOO_OLD: &str = "Internet for workshop jobs needs a newer pasta (the passt package): this one cannot keep a job away from this computer's own network services. It stays off until then.";
pub const APPARMOR_STOPS_PASTA: &str = "This system's AppArmor stops pasta, so internet for jobs is off. To allow it, follow Troubleshooting in the Wilco README (github.com/superbird-labs/wilco); it works for every kind of install.";
const NO_ROUTE: &str = "The internet cannot go on: this computer has no default route. Connect to a network, then turn the internet on again.";
const NO_ADDRESSES: &str =
    "Wilco could not read this computer's addresses, so the internet stays off.";
const NO_GATEWAY: &str = "The internet cannot go on: this computer's default route has no gateway (a VPN often does this), and workshop jobs need one. Turn the VPN off, then turn the internet on again.";

/// Runs in pasta's namespace, before bwrap drops every capability: only the
/// default route stays (onlink, so it needs no link route), the LAN, link-local
/// and multicast ranges are refused, IPv6 has no route at all, and the host's
/// own addresses (the first argument) are refused before the local table.
pub const LOCKDOWN: &str = r#"set -e
hosts=$1
shift
r=$(ip -4 route show default)
gw=$(echo "$r" | sed -n 's/.* via \([^ ]*\).*/\1/p' | head -n 1)
dev=$(echo "$r" | sed -n 's/.* dev \([^ ]*\).*/\1/p' | head -n 1)
ip -4 route flush table main
ip -4 route flush table local type broadcast
ip -6 route flush table main 2>/dev/null || true
if [ -n "$gw" ]; then ip -4 route add default via "$gw" dev "$dev" onlink; fi
for n in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10 224.0.0.0/4; do
  ip -4 route add prohibit "$n"
done
ip -4 rule del pref 0 lookup local
ip -4 rule add pref 100 lookup local
for a in $hosts; do ip -4 rule add pref 50 iif lo to "$a" prohibit; done
exec "$@""#;

pub fn available() -> Result<(), String> {
    available_on(&std::env::var("PATH").unwrap_or_default())?;
    fence_args(pasta_help()).map(|_| ())
}

/// [`available`], and pasta really starts here. Asked when the internet is turned on, not for
/// anything that runs without it: a refusal switches the internet off and nothing else.
pub fn usable() -> Result<(), String> {
    usable_with(available, pasta_starts)
}

fn usable_with(
    available: impl FnOnce() -> Result<(), String>,
    starts: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    available()?;
    starts()
}

/// Whether pasta can start at all here, asked with a command that does nothing. Ubuntu's
/// AppArmor refuses the user namespace pasta makes, as it does bwrap's.
fn pasta_starts() -> Result<(), String> {
    // only a success is remembered: an offline start or a fixed profile gets another try
    static OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if OK.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    let o = crate::platform::process::command("pasta")
        .args(["--quiet", "-4", "--", "true"])
        .output_held()
        .map_err(|e| format!("pasta did not start: {e}"))?;
    probe_result(o.status.success(), &String::from_utf8_lossy(&o.stderr))?;
    OK.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

/// The AppArmor profile files (not wilco's own) that attach to `prog` (`/usr/bin/bwrap`): a second
/// profile on one path can leave the program refused even though wilco's own allows it.
pub fn other_profiles(dir: &std::path::Path, prog: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut found: Vec<String> = rd
        .filter_map(Result::ok)
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            !n.starts_with("wilco-")
                && !n.contains(".dpkg-")
                && !n.ends_with('~')
                && !n.ends_with(".bak")
                && std::fs::read_to_string(e.path()).is_ok_and(|t| {
                    t.lines()
                        .filter(|l| !l.trim_start().starts_with('#'))
                        .any(|l| l.contains(prog))
                })
        })
        .map(|e| e.path().display().to_string())
        .collect();
    found.sort();
    found
}

/// `msg` plus, when another profile covers `prog`, which file it is and where the fix is.
pub fn name_other_profiles(msg: &str, prog: &str) -> String {
    let files = other_profiles(std::path::Path::new("/etc/apparmor.d"), prog);
    if files.is_empty() {
        return msg.into();
    }
    format!(
        "{msg} Another AppArmor profile also covers {prog}: {}. Two profiles on one path can refuse it; the README's Troubleshooting says what to remove.",
        files.join(", ")
    )
}

fn probe_result(ok: bool, stderr: &str) -> Result<(), String> {
    if ok {
        return Ok(());
    }
    if stderr.contains("uid_map") || stderr.contains("clone: Operation not permitted") {
        return Err(name_other_profiles(APPARMOR_STOPS_PASTA, "/usr/bin/pasta"));
    }
    Err(format!("pasta did not start: {}", stderr.trim()))
}

/// What `pasta --help` says, asked once. Empty when it cannot be run.
fn pasta_help() -> &'static str {
    static HELP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HELP.get_or_init(|| {
        crate::platform::process::command("pasta")
            .arg("--help")
            .output_held()
            .map(|o| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
            })
            .unwrap_or_default()
    })
}

/// The options that keep the host's own loopback and gateway away from the job, as this pasta
/// spells them: newer ones have `--map-host-loopback` (set to none) beside `--no-map-gw`, 2023-24
/// ones (Ubuntu 24.04) only `--no-map-gw`. A pasta with neither cannot, so the internet stays off.
fn fence_args(help: &str) -> Result<Vec<&'static str>, String> {
    let has = |o: &str| {
        help.lines()
            .any(|l| l.split_whitespace().any(|w| w.trim_end_matches(',') == o))
    };
    let mut v = vec![];
    if has("--map-host-loopback") {
        v.extend(["--map-host-loopback", "none"]);
    }
    if has("--no-map-gw") {
        v.push("--no-map-gw");
    }
    if v.is_empty() {
        return Err(TOO_OLD.into());
    }
    Ok(v)
}

fn available_on(path: &str) -> Result<(), String> {
    let found = |name: &str| {
        path.split(':')
            .filter(|d| !d.is_empty())
            .any(|d| Path::new(d).join(name).is_file())
    };
    if !(found("pasta") && found("ip")) {
        return Err(NO_PASTA.into());
    }
    let out = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output_held()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if let Some(e) = route_problem(&out) {
        return Err(e.into());
    }
    host_addresses().map(|_| ())
}

/// Why the host's default route (as `ip -4 route show default` prints it)
/// gives a job no internet: LOCKDOWN needs a gateway to route through.
fn route_problem(default: &str) -> Option<&'static str> {
    let first = default.lines().next().unwrap_or("");
    if first.trim().is_empty() {
        return Some(NO_ROUTE);
    }
    (!first.split_whitespace().any(|w| w == "via")).then_some(NO_GATEWAY)
}

/// Every IPv4 address of the host but loopback ones, for LOCKDOWN to refuse.
/// None read (ip missing or failing) is an error: the internet stays off.
/// Read when a command or the person's shell starts: a shell already running keeps
/// the list it started with until it restarts (Ctrl C, or the internet switched).
pub fn host_addresses() -> Result<Vec<String>, String> {
    let out = Command::new("ip")
        .args(["-4", "-o", "addr", "show"])
        .output_held()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    host_list(out.as_deref())
}

fn host_list(ip_o_addr: Option<&str>) -> Result<Vec<String>, String> {
    match addresses(ip_o_addr.unwrap_or_default()) {
        v if v.is_empty() => Err(NO_ADDRESSES.into()),
        v => Ok(v),
    }
}

/// The addresses LOCKDOWN refuses; when they can't be read, all of them.
pub fn hosts_or_all(read: Result<Vec<String>, String>) -> Vec<String> {
    read.unwrap_or_else(|_| vec!["0.0.0.0/0".into()])
}

fn addresses(ip_o_addr: &str) -> Vec<String> {
    ip_o_addr
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace().skip_while(|w| *w != "inet").skip(1);
            w.next()?.split('/').next()?.parse::<Ipv4Addr>().ok()
        })
        .filter(|a| !a.is_loopback())
        .map(|a| a.to_string())
        .collect()
}

pub fn resolv_conf() -> String {
    format!("nameserver {}\n", job_dns_here(pasta_help()).nameserver())
}

pub fn wrap(hosts: &[String], inner: Vec<String>) -> Vec<String> {
    wrap_with(pasta_help(), job_dns_here(pasta_help()), hosts, inner)
}

/// The nameservers a resolv.conf lists that a job's queries can be forwarded to: IPv4, not loopback.
fn real_nameservers(resolv: &str) -> Vec<String> {
    resolv
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("nameserver")?
                .trim()
                .parse::<Ipv4Addr>()
                .ok()
        })
        .filter(|a| !a.is_loopback() && !a.is_unspecified())
        .map(|a| a.to_string())
        .collect()
}

/// How pasta is given the host's resolver. The job only ever asks the forward address, which its
/// routes allow; pasta's host side makes the hop to the real resolver (a router on the LAN too).
#[derive(Debug, PartialEq)]
enum JobDns {
    /// A newer pasta, one with `--dns-host`: `--dns-forward` goes to the host's resolver, the
    /// first of /etc/resolv.conf, or `host` when that is only a local stub.
    Forward { host: Option<String> },
    /// An older pasta (passt 2024_02, Ubuntu 24.04). It forwards `--dns-forward` to the first
    /// nameserver it read from /etc/resolv.conf itself (a local stub too: its host side runs
    /// where the stub is). `--dns ADDR` would stop it reading that file and leave the target
    /// unset (`dns_host` is only filled from resolv.conf), so it must not be given.
    OldForward,
}

impl JobDns {
    fn nameserver(&self) -> &str {
        DNS
    }

    fn args(&self) -> Vec<&str> {
        match self {
            // without a resolver of its own a newer pasta prints "Couldn't get any nameserver
            // address" into the job's output whenever the host's is a local stub
            JobDns::Forward { host } => ["--dns-forward", DNS, "--dns", DNS]
                .into_iter()
                .chain(host.iter().flat_map(|h| ["--dns-host", h.as_str()]))
                .collect(),
            JobDns::OldForward => vec!["--dns-forward", DNS],
        }
    }
}

/// What the old pasta prints at start, before the job, when the host's resolver is a local stub
/// (it still forwards to it). `--quiet` and `--log-file` do not hold it back: it is printed before
/// logging is set up.
pub const PASTA_NOISE: &str = "Couldn't get any nameserver address\n";

/// Takes pasta's start-up line off the front of a job's output, even when the read splits it.
pub struct NoiseFilter {
    held: Vec<u8>,
    done: bool,
}

impl NoiseFilter {
    /// `net`: whether pasta is in front of the job (else nothing is taken off).
    pub fn new(net: bool) -> Self {
        NoiseFilter {
            held: vec![],
            done: !net,
        }
    }

    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        if self.done {
            return data.to_vec();
        }
        self.held.extend_from_slice(data);
        let noise = PASTA_NOISE.as_bytes();
        if self.held.len() < noise.len() && noise.starts_with(&self.held) {
            return vec![]; // maybe the line, so far
        }
        self.done = true;
        let held = std::mem::take(&mut self.held);
        held.strip_prefix(noise).unwrap_or(&held).to_vec()
    }

    /// What is still held when the output ends.
    pub fn end(&mut self) -> Vec<u8> {
        self.done = true;
        std::mem::take(&mut self.held)
    }
}

/// Which way this pasta is given the host's resolver.
fn job_dns(help: &str, etc: &str, upstream: &str) -> JobDns {
    let has = help.lines().any(|l| {
        l.split_whitespace()
            .any(|w| w.trim_end_matches(',') == "--dns-host")
    });
    if !has {
        return JobDns::OldForward;
    }
    JobDns::Forward {
        host: real_nameservers(etc)
            .is_empty()
            .then(|| real_nameservers(upstream).into_iter().next())
            .flatten(),
    }
}

fn job_dns_here(help: &str) -> JobDns {
    let read = |p| std::fs::read_to_string(p).unwrap_or_default();
    job_dns(
        help,
        &read("/etc/resolv.conf"),
        &read("/run/systemd/resolve/resolv.conf"),
    )
}

/// [`wrap`] for a pasta whose `--help` said `help`. One that cannot be asked gets every fence option.
fn wrap_with(help: &str, dns: JobDns, hosts: &[String], inner: Vec<String>) -> Vec<String> {
    let fence =
        fence_args(help).unwrap_or_else(|_| vec!["--map-host-loopback", "none", "--no-map-gw"]);
    let mut v: Vec<String> = ["pasta", "--quiet", "--config-net", "-4"]
        .into_iter()
        .chain(fence)
        .chain(["-t", "none", "-u", "none", "-T", "none", "-U", "none"])
        .chain(dns.args())
        .chain(["--", "/usr/bin/sh", "-c", LOCKDOWN, "sh"])
        .map(String::from)
        .collect();
    v.push(hosts.join(" "));
    v.extend(inner);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_puts_pasta_and_the_lockdown_first() {
        let hosts = ["192.168.1.134".to_string(), "172.17.0.1".into()];
        let w = wrap_with(
            NEW,
            JobDns::Forward { host: None },
            &hosts,
            vec!["bwrap".into(), "x".into()],
        );
        assert_eq!(
            w.join(" "),
            format!(
                "pasta --quiet --config-net -4 --map-host-loopback none --no-map-gw -t none -u none -T none -U none --dns-forward 198.18.0.53 --dns 198.18.0.53 -- /usr/bin/sh -c {LOCKDOWN} sh 192.168.1.134 172.17.0.1 bwrap x"
            )
        );
        assert_eq!(w[w.len() - 3], "192.168.1.134 172.17.0.1");
        assert_eq!(resolv_conf(), "nameserver 198.18.0.53\n");
    }

    const OLD: &str = include_str!("../../tests/fixtures/passt/pasta-ubuntu-24.04-usage.txt");
    const NEW: &str = include_str!("../../tests/fixtures/passt/pasta-2026.10-usage.txt");

    #[test]
    fn the_fence_options_follow_what_this_pasta_offers() {
        // Ubuntu 24.04's pasta has only --no-map-gw: that is what keeps the host's loopback away
        assert_eq!(fence_args(OLD), Ok(vec!["--no-map-gw"]));
        assert_eq!(
            fence_args(NEW),
            Ok(vec!["--map-host-loopback", "none", "--no-map-gw"])
        );
        // a pasta that dropped --no-map-gw for the newer option keeps that one alone
        assert_eq!(
            fence_args("  --map-host-loopback ADDR\tTranslate ADDR\n"),
            Ok(vec!["--map-host-loopback", "none"])
        );
        // one with neither cannot keep the host out: the internet stays off and says why
        assert_eq!(
            fence_args("Usage: pasta\n  --quiet\n"),
            Err(TOO_OLD.to_string())
        );
        assert_eq!(fence_args(""), Err(TOO_OLD.to_string()));
    }

    #[test]
    fn a_refused_pasta_only_fails_the_internet_check() {
        let refused = || Err(APPARMOR_STOPS_PASTA.to_string());
        assert_eq!(usable_with(|| Ok(()), refused), refused());
        // a missing pasta is said before it is started
        assert_eq!(
            usable_with(|| Err("no".into()), || panic!("not asked")),
            Err("no".to_string())
        );
        assert_eq!(usable_with(|| Ok(()), || Ok(())), Ok(()));
    }

    fn after(w: &[String], opt: &str) -> Option<String> {
        let i = w.iter().position(|a| a == opt)?;
        w.get(i + 1).cloned()
    }

    #[test]
    fn a_new_pasta_behind_a_stub_is_told_the_upstream_with_dns_host() {
        let stub = "nameserver 127.0.0.53\noptions edns0 trust-ad\n";
        let up = "# resolved\nnameserver 127.0.0.1\nnameserver 2a02:2f0c::1\nnameserver 192.168.1.1\nnameserver 8.8.8.8\n";
        let d = job_dns(NEW, stub, up);
        assert_eq!(
            d,
            JobDns::Forward {
                host: Some("192.168.1.1".into())
            }
        );
        let w = wrap_with(NEW, d, &[], vec![]);
        assert_eq!(after(&w, "--dns-host").as_deref(), Some("192.168.1.1"));
        assert_eq!(after(&w, "--dns-forward").as_deref(), Some(DNS));
        // a real resolver in /etc/resolv.conf needs no help
        assert_eq!(
            job_dns(NEW, "nameserver 192.168.1.1\n", up),
            JobDns::Forward { host: None }
        );
    }

    #[test]
    fn an_old_pasta_reads_its_own_resolver_and_is_never_given_dns() {
        // passt 2024_02 (Ubuntu 24.04), conf.c: dns_host is set only while reading /etc/resolv.conf,
        // and -D/--dns stops that read, so --dns-forward would go to 0.0.0.0
        let stub = "nameserver 127.0.0.53\n";
        for (what, etc, up) in [
            ("a stub and a LAN router", stub, "nameserver 192.168.1.1\n"),
            (
                "a stub and a public one",
                stub,
                "nameserver 168.63.129.16\n",
            ),
            ("a stub and nothing known", stub, ""),
            ("a real resolver", "nameserver 192.168.1.1\n", ""),
            ("nothing", "", ""),
        ] {
            let d = job_dns(OLD, etc, up);
            assert_eq!(d, JobDns::OldForward, "{what}");
            let w = wrap_with(OLD, d, &[], vec![]);
            assert_eq!(after(&w, "--dns-forward").as_deref(), Some(DNS), "{what}");
            for no in ["--dns", "-D", "--dns-host"] {
                assert!(!w.iter().any(|a| a == no), "{what}: {no}");
            }
            // the job itself only ever asks the forward address, which its routes allow
            assert_eq!(JobDns::OldForward.nameserver(), DNS);
        }
    }

    #[test]
    fn another_profile_on_the_path_is_named() {
        let d = tempfile::tempdir().unwrap();
        let w = |n: &str, t: &str| std::fs::write(d.path().join(n), t).unwrap();
        w(
            "bwrap-userns-restrict",
            "profile x /usr/bin/bwrap flags=(unconfined) {\n}\n",
        );
        w("wilco-bwrap", "profile wilco-bwrap /usr/bin/bwrap {\n}\n");
        w("old", "# /usr/bin/bwrap in a comment\n");
        w("usr.bin.bwrap.dpkg-old", "profile y /usr/bin/bwrap {\n}\n");
        w("other", "profile z /usr/bin/pasta {\n}\n");
        let got = other_profiles(d.path(), "/usr/bin/bwrap");
        assert_eq!(got.len(), 1);
        assert!(got[0].ends_with("bwrap-userns-restrict"));
        assert_eq!(other_profiles(d.path(), "/usr/bin/pasta").len(), 1);
        assert!(other_profiles(&d.path().join("none"), "/usr/bin/bwrap").is_empty());
    }

    #[test]
    fn pastas_start_up_line_is_taken_off_the_front_of_the_output_only() {
        let run = |parts: &[&[u8]]| {
            let mut f = NoiseFilter::new(true);
            let mut out: Vec<u8> = parts.iter().flat_map(|p| f.feed(p)).collect();
            out.extend(f.end());
            out
        };
        let line = PASTA_NOISE.as_bytes();
        // the whole line alone, with the job's own output on another stream: it is gone at once
        let mut whole = NoiseFilter::new(true);
        assert!(whole.feed(line).is_empty() && whole.end().is_empty());
        assert_eq!(
            run(&[b"Couldn't get any nameserver address\nhi\n"]),
            b"hi\n"
        );
        assert_eq!(run(&[b"hi\n"]), b"hi\n");
        assert_eq!(
            run(&[b"hi\nCouldn't get any nameserver address\n"]),
            b"hi\nCouldn't get any nameserver address\n"
        );
        assert_eq!(run(&[b""]), b"");
        // split reads: in two, and a byte at a time
        assert_eq!(run(&[&line[..10], &line[10..], b"hi\n"]), b"hi\n");
        let bytes: Vec<&[u8]> = line.chunks(1).chain([b"hi\n".as_slice()]).collect();
        assert_eq!(run(&bytes), b"hi\n");
        // a start that is not the line is passed on whole, and so is a short output that ends early
        assert_eq!(run(&[b"Cou", b"ld you?\n"]), b"Could you?\n");
        assert_eq!(run(&[b"Couldn"]), b"Couldn");
        let mut off = NoiseFilter::new(false);
        assert_eq!(off.feed(line), line);
    }

    #[test]
    fn a_pasta_apparmor_stops_says_so_plainly() {
        let seen = "Couldn't write to /proc/self/uid_map: Operation not permitted\nclone: Operation not permitted\n";
        assert_eq!(
            probe_result(false, seen),
            Err(APPARMOR_STOPS_PASTA.to_string())
        );
        assert!(APPARMOR_STOPS_PASTA.contains("AppArmor stops pasta"));
        assert_eq!(probe_result(true, ""), Ok(()));
        // any other failure is shown as it is, never taken for the AppArmor one
        let e = probe_result(false, "No external interface\n").unwrap_err();
        assert!(e.contains("No external interface") && e != APPARMOR_STOPS_PASTA);
    }

    #[test]
    fn the_old_pasta_gets_no_option_it_does_not_know() {
        let hosts = ["192.168.1.134".to_string()];
        let w = wrap_with(OLD, JobDns::OldForward, &hosts, vec!["bwrap".into()]);
        assert!(!w.iter().any(|a| a == "--map-host-loopback"));
        assert!(w.iter().any(|a| a == "--no-map-gw"));
        // everything else pasta is given is in its usage text
        for a in w
            .iter()
            .take_while(|a| *a != "--")
            .filter(|a| a.starts_with("--"))
        {
            assert!(OLD.contains(a.as_str()), "{a}");
        }
    }

    #[test]
    fn host_addresses_leave_out_loopback() {
        let out = r"1: lo    inet 127.0.0.1/8 scope host lo\       valid_lft forever preferred_lft forever
3: wlp0s20f3    inet 192.168.1.134/24 brd 192.168.1.255 scope global dynamic noprefixroute wlp0s20f3\       valid_lft 80000sec
4: docker0    inet 172.17.0.1/16 brd 172.17.255.255 scope global docker0\       valid_lft forever
5: tun0    inet 81.2.69.160 peer 81.2.69.161/32 scope global tun0
6: odd    inet 127.0.1.1/8 scope host odd
";
        assert_eq!(
            addresses(out),
            ["192.168.1.134", "172.17.0.1", "81.2.69.160"]
        );
        assert!(!host_addresses()
            .unwrap_or_default()
            .iter()
            .any(|a| a.starts_with("127.")));
    }

    #[test]
    fn unreadable_addresses_keep_the_internet_off() {
        assert_eq!(host_list(None), Err(NO_ADDRESSES.to_string()));
        let lo = "1: lo    inet 127.0.0.1/8 scope host lo\n";
        assert_eq!(host_list(Some(lo)), Err(NO_ADDRESSES.to_string()));
        let lan = "3: wlp0s20f3    inet 192.168.1.134/24 scope global wlp0s20f3\n";
        assert_eq!(host_list(Some(lan)), Ok(vec!["192.168.1.134".to_string()]));
        // no list at launch: every address is refused, not none
        assert_eq!(hosts_or_all(Err(NO_ADDRESSES.into())), ["0.0.0.0/0"]);
    }

    #[test]
    fn a_default_route_without_a_gateway_says_why() {
        let via = "default via 192.168.1.1 dev wlp0s20f3 proto dhcp src 192.168.1.134 metric 600\n";
        assert_eq!(route_problem(via), None);
        assert_eq!(
            route_problem("default dev wg0 scope link\n"),
            Some(NO_GATEWAY)
        );
        assert_eq!(route_problem(""), Some(NO_ROUTE));
        assert_eq!(route_problem("\n"), Some(NO_ROUTE));
    }

    #[test]
    fn missing_pasta_says_why() {
        assert_eq!(available_on(""), Err(NO_PASTA.to_string()));
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().display().to_string();
        std::fs::write(t.path().join("ip"), "").unwrap();
        assert_eq!(available_on(&dir), Err(NO_PASTA.to_string()), "ip alone");
        std::fs::write(t.path().join("pasta"), "").unwrap();
        assert_eq!(available_on(&format!(":{dir}")), Ok(()));
    }
}
