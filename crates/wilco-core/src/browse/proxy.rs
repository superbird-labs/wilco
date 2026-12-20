//! The network fence: every request of the crew's browser goes through this proxy on 127.0.0.1.
//! It looks names up itself, refuses this computer, the network's own addresses and the home
//! network (unless the person typed that host for this job) with `net.rs`'s rules and words, and
//! connects to the very address it checked. It sees host names and bytes, never reads a body.
use crate::net;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::{Host, Url};

/// Connections open at once; one more is turned away.
const MOST: usize = 256;
/// A connection with no byte either way for this long is closed.
const IDLE: Duration = Duration::from_secs(60);
/// How often a waiting connection looks at the stop flag and the idle clock.
const TICK: Duration = Duration::from_secs(1);
/// A request's head (request line and headers) larger than this is not a browser's.
const MOST_HEAD: usize = 64 << 10;
const LOOKUP: Duration = Duration::from_secs(15);
const CONNECT: Duration = Duration::from_secs(15);
const ONLY_WEB: &str = "Wilco's fence takes only web addresses.";
const NOT_FOUND: &str = "Wilco could not find this site. Check the address.";
const UNREACHABLE: &str = "Wilco could not reach the site. Check the address and your connection.";
const BUSY: &str = "The crew's browser has too many connections open.";
const CALLS_HOME: &str = "Wilco keeps the crew's browser from calling home.";
/// Where Chromium calls its maker on its own (updates, time, safe browsing lists, push, variations,
/// component downloads, reports), which the launch flags mostly stop; never a site a person visits.
const CALLED_HOME: [&str; 13] = [
    "clients1.google.com",
    "clients2.google.com",
    "clients4.google.com",
    "clients2.googleusercontent.com",
    "update.googleapis.com",
    "safebrowsing.googleapis.com",
    "safebrowsing.google.com",
    "clientservices.googleapis.com",
    "optimizationguide-pa.googleapis.com",
    "content-autofill.googleapis.com",
    "mtalk.google.com",
    "gvt1.com",
    "gvt2.com",
];

pub struct Fence {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    /// Shut until `open_gate`.
    gate: Arc<AtomicBool>,
    /// Each host:port asked for, in order, the first `MOST_ASKED`: names only, never a path.
    asked: Arc<Mutex<Vec<String>>>,
}

const MOST_ASKED: usize = 1000;

const QUIET: &str = "The crew's browser has not been given a page yet, so nothing goes out.";

impl Fence {
    /// Lets requests through from now on. Until then every one is refused: the browser's own
    /// calls as it starts never leave. Call it right before Wilco's first navigation.
    pub fn open_gate(&self) {
        self.gate.store(true, Ordering::SeqCst);
    }

    /// The hosts the browser asked the fence for, in order (the first 1,000).
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

/// Starts the fence. `home`: hosts the person typed for this job (as `sites::host_of` gives
/// them), whose home-network addresses are let through. `names`: for tests only, names answered
/// here, whose addresses skip the rules.
pub fn start(
    home: Arc<Mutex<Vec<String>>>,
    names: HashMap<String, SocketAddr>,
) -> io::Result<Fence> {
    start_with(home, names, Arc::new(net::lookup))
}

type Lookup = Arc<dyn Fn(&str, Instant) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

struct Rules {
    home: Arc<Mutex<Vec<String>>>,
    names: HashMap<String, SocketAddr>,
    lookup: Lookup,
}

/// A refusal: the status and the sentence that is its body.
type No = (u16, &'static str);

impl Rules {
    /// The addresses of `host` the fence may connect to, looked up once here: the connection
    /// goes to these, so a name cannot point elsewhere after the check (DNS rebinding).
    fn check(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, No> {
        let parsed = Host::parse(host.trim_matches(['[', ']']))
            .or_else(|_| Host::parse(host))
            .map_err(|_| (405, ONLY_WEB))?;
        let name = host.trim_end_matches('.').to_ascii_lowercase();
        let all = match parsed {
            Host::Ipv4(ip) => vec![SocketAddr::new(IpAddr::V4(ip), port)],
            Host::Ipv6(ip) => vec![SocketAddr::new(IpAddr::V6(ip), port)],
            Host::Domain(_) => {
                if let Some(a) = self.names.get(&name) {
                    return Ok(vec![*a]);
                }
                // RFC 6761: these are this computer, whatever a resolver says
                if name == "localhost" || name.ends_with(".localhost") {
                    return Err((403, here()));
                }
                if CALLED_HOME
                    .iter()
                    .any(|h| name == *h || name.ends_with(&format!(".{h}")))
                {
                    return Err((403, CALLS_HOME));
                }
                (self.lookup)(&format!("{name}:{port}"), Instant::now() + LOOKUP)
                    .map_err(|_| (502, NOT_FOUND))?
            }
        };
        let home = self.home.lock().unwrap().iter().any(|h| {
            h.trim_end_matches('.').eq_ignore_ascii_case(&name)
                || h.trim_matches(['[', ']']) == name.trim_matches(['[', ']'])
        });
        // a name the page used, not the person: its home address is "this site's name leads
        // into your home network"
        let named = matches!(parsed, Host::Domain(_));
        let mut no = None;
        let ok: Vec<SocketAddr> = all
            .into_iter()
            .filter(|a| match net::refused(a.ip(), home, named) {
                Some(w) => {
                    no = no.or(Some(w));
                    false
                }
                None => true,
            })
            .collect();
        match (ok.is_empty(), no) {
            (false, _) => Ok(ok),
            (true, Some(w)) => Err((403, w)),
            (true, None) => Err((502, NOT_FOUND)),
        }
    }
}

/// net.rs's sentence for this computer.
fn here() -> &'static str {
    net::refused(IpAddr::V4(Ipv4Addr::LOCALHOST), false, false).unwrap_or(ONLY_WEB)
}

fn start_with(
    home: Arc<Mutex<Vec<String>>>,
    names: HashMap<String, SocketAddr>,
    lookup: Lookup,
) -> io::Result<Fence> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let stop = Arc::new(AtomicBool::new(false));
    let rules = Arc::new(Rules {
        home,
        names,
        lookup,
    });
    let open = Arc::new(AtomicUsize::new(0));
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let gate = Arc::new(AtomicBool::new(false));
    let (s, a, g) = (stop.clone(), asked.clone(), gate.clone());
    std::thread::Builder::new()
        .name("browse-fence".into())
        .spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(mut c) = conn else { continue };
                if open.fetch_add(1, Ordering::SeqCst) >= MOST {
                    open.fetch_sub(1, Ordering::SeqCst);
                    say(&mut c, (503, BUSY));
                    continue;
                }
                let (rules, stop, ends, asked, gate) =
                    (rules.clone(), s.clone(), open.clone(), a.clone(), g.clone());
                let spawned = std::thread::Builder::new()
                    .name("browse-fence-conn".into())
                    .spawn(move || {
                        serve(c, &rules, &stop, &asked, &gate);
                        ends.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    open.fetch_sub(1, Ordering::SeqCst);
                }
            }
        })?;
    Ok(Fence {
        addr,
        stop,
        gate,
        asked,
    })
}

impl Drop for Fence {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // wakes the accept, which then sees the flag; open connections see it within a tick
        let _ = TcpStream::connect_timeout(&self.addr, TICK);
    }
}

fn say(c: &mut TcpStream, (code, words): No) {
    let reason = match code {
        403 => "Forbidden",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "Bad Gateway",
    };
    let _ = write!(
        c,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{words}",
        words.len()
    );
}

/// The request's head, up to its blank line, and whatever came after it in the same read.
fn head(c: &mut TcpStream, stop: &AtomicBool) -> Option<(Vec<u8>, Vec<u8>)> {
    let started = Instant::now();
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(i + 4);
            return Some((buf, rest));
        }
        if buf.len() > MOST_HEAD {
            return None;
        }
        match c.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if waited(&e) && !stop.load(Ordering::SeqCst) && started.elapsed() < IDLE => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

fn waited(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// What the browser asked for: a tunnel, or one plain-http request rewritten for the site.
enum Asked {
    Tunnel,
    Plain(Vec<u8>),
}

/// The host, port and kind of one request head, or None when it is not a web address.
fn parse(head: &[u8]) -> Option<(String, u16, Asked)> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !version.starts_with("HTTP/1.") || method.is_empty() {
        return None;
    }
    if method == "CONNECT" {
        // host:port and nothing else; the port is always written
        let (host, port) = target.rsplit_once(':')?;
        let port: u16 = port
            .parse()
            .ok()
            .filter(|_| port.bytes().all(|b| b.is_ascii_digit()))?;
        let u = Url::parse(&format!("https://{host}/")).ok()?;
        if u.host_str()?.is_empty() || u.username() != "" || u.password().is_some() {
            return None;
        }
        return Some((u.host_str()?.to_string(), port, Asked::Tunnel));
    }
    target
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("http://"))?;
    let u = Url::parse(target).ok()?;
    // the path as the url crate read it, the same reading that gave the host checked
    let path = &u[url::Position::BeforePath..url::Position::AfterQuery];
    let (host, port) = (u.host_str()?.to_string(), u.port_or_known_default()?);
    // the site's own form of the request; the proxy's headers stay here, and one request per
    // connection, so a reused connection can never carry a request for another site
    let mut out = format!("{method} {path} {version}\r\n");
    for line in lines.filter(|l| !l.is_empty()) {
        let name = line
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            // no Expect: a 100 Continue would count as the answer beginning
            "proxy-connection" | "proxy-authorization" | "connection" | "keep-alive" | "expect"
        ) {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    Some((host, port, Asked::Plain(out.into_bytes())))
}

fn serve(
    mut c: TcpStream,
    rules: &Rules,
    stop: &AtomicBool,
    log: &Mutex<Vec<String>>,
    gate: &AtomicBool,
) {
    let _ = c.set_read_timeout(Some(TICK));
    let Some((head, rest)) = head(&mut c, stop) else {
        return;
    };
    let Some((host, port, asked)) = parse(&head) else {
        return say(&mut c, (405, ONLY_WEB));
    };
    {
        let mut a = log.lock().unwrap();
        if a.len() < MOST_ASKED {
            a.push(format!("{host}:{port}"));
        }
    }
    if !gate.load(Ordering::SeqCst) {
        return say(&mut c, (403, QUIET));
    }
    let addrs = match rules.check(&host, port) {
        Ok(a) => a,
        Err(no) => return say(&mut c, no),
    };
    let Some(mut site) = addrs
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, CONNECT).ok())
    else {
        return say(&mut c, (502, UNREACHABLE));
    };
    match asked {
        Asked::Tunnel => {
            if c.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .is_err()
                || site.write_all(&rest).is_err()
            {
                return;
            }
            splice(c, site, stop);
        }
        Asked::Plain(mut h) => {
            h.extend_from_slice(&rest);
            if site.write_all(&h).is_err() {
                return;
            }
            exchange(c, site, stop);
        }
    }
}

/// The answer's head with the connection closing: the browser must not send another request,
/// perhaps for another site with its cookies, down a connection that goes to this one.
fn closing(head: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(head);
    let mut out = String::new();
    for (i, line) in text.split("\r\n").filter(|l| !l.is_empty()).enumerate() {
        let name = line
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if i == 0
            || !matches!(
                name.as_str(),
                "connection" | "proxy-connection" | "keep-alive"
            )
        {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\nProxy-Connection: close\r\n\r\n");
    out.into_bytes()
}

/// One plain-http request and its answer. The browser's bytes go to the site only until the
/// answer begins, so a request sent after it never reaches this site, whatever it says.
fn exchange(c: TcpStream, site: TcpStream, stop: &AtomicBool) {
    let (Ok(c2), Ok(site2)) = (c.try_clone(), site.try_clone()) else {
        return;
    };
    for s in [&c, &site] {
        let _ = s.set_read_timeout(Some(TICK));
    }
    let (started, last, answered) = (Instant::now(), AtomicU64::new(0), AtomicBool::new(false));
    let moved = || last.store(started.elapsed().as_secs(), Ordering::Relaxed);
    let quiet = || {
        stop.load(Ordering::SeqCst)
            || started.elapsed().as_secs() - last.load(Ordering::Relaxed) >= IDLE.as_secs()
    };
    std::thread::scope(|scope| {
        // the request's body, if any, until the answer begins
        scope.spawn(|| {
            let (mut from, mut to) = (&c2, &site2);
            let mut buf = vec![0u8; 32 << 10];
            loop {
                match from.read(&mut buf) {
                    Ok(0) => {
                        let _ = to.shutdown(Shutdown::Write);
                        return;
                    }
                    Ok(n) => {
                        if answered.load(Ordering::SeqCst) || to.write_all(&buf[..n]).is_err() {
                            return;
                        }
                        moved();
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) if waited(&e) && !answered.load(Ordering::SeqCst) && !quiet() => {}
                    Err(_) => return,
                }
            }
        });
        let (mut from, mut to) = (&site, &c);
        let (mut head, mut buf) = (Some(Vec::new()), vec![0u8; 32 << 10]);
        loop {
            match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    answered.store(true, Ordering::SeqCst);
                    moved();
                    let out = match head.as_mut() {
                        None => buf[..n].to_vec(),
                        Some(h) => {
                            h.extend_from_slice(&buf[..n]);
                            match h.windows(4).position(|w| w == b"\r\n\r\n") {
                                Some(i) => {
                                    let mut out = closing(&h[..i + 4]);
                                    out.extend_from_slice(&h[i + 4..]);
                                    head = None;
                                    out
                                }
                                // not an answer a browser would take: passed on as it is
                                None if h.len() > MOST_HEAD => head.take().unwrap_or_default(),
                                None => continue,
                            }
                        }
                    };
                    if to.write_all(&out).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if waited(&e) && !quiet() => {}
                Err(_) => break,
            }
        }
        // the answer is over: the browser's side ends, and the site's
        let _ = c.shutdown(Shutdown::Both);
        let _ = site.shutdown(Shutdown::Both);
    });
}

/// Copies bytes both ways until either side ends, the fence stops, or nothing moves for `IDLE`.
fn splice(a: TcpStream, b: TcpStream, stop: &AtomicBool) {
    let started = Instant::now();
    let last = AtomicU64::new(0);
    let (Ok(a2), Ok(b2)) = (a.try_clone(), b.try_clone()) else {
        return;
    };
    for s in [&a, &b] {
        let _ = s.set_read_timeout(Some(TICK));
    }
    let pump = |mut from: &TcpStream, mut to: &TcpStream| {
        let mut buf = vec![0u8; 32 << 10];
        loop {
            match from.read(&mut buf) {
                Ok(0) => {
                    let _ = to.shutdown(Shutdown::Write);
                    return;
                }
                Ok(n) => {
                    if to.write_all(&buf[..n]).is_err() {
                        break;
                    }
                    last.store(started.elapsed().as_secs(), Ordering::Relaxed);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if waited(&e) => {
                    let quiet = started.elapsed().as_secs() - last.load(Ordering::Relaxed);
                    if stop.load(Ordering::SeqCst) || quiet >= IDLE.as_secs() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        // the connection is over both ways
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
    };
    std::thread::scope(|s| {
        s.spawn(|| pump(&a2, &b2));
        pump(&b, &a);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixture site on 127.0.0.1 that says "hello from <path>" and records each request line.
    fn origin() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        std::thread::spawn(move || {
            for req in server.incoming_requests() {
                let line = format!("{} {}", req.method(), req.url());
                s.lock().unwrap().push(line);
                let body = format!("hello from {}", req.url());
                let _ = req.respond(tiny_http::Response::from_string(body));
            }
        });
        (addr, seen)
    }

    /// The fence with linia.test named to a fixture site.
    fn fenced(home: &[&str]) -> (Fence, SocketAddr, Arc<Mutex<Vec<String>>>) {
        let (site, seen) = origin();
        let home = Arc::new(Mutex::new(home.iter().map(|h| h.to_string()).collect()));
        let fence = start(home, HashMap::from([("linia.test".to_string(), site)])).unwrap();
        fence.open_gate();
        (fence, site, seen)
    }

    /// Sends `raw` to the fence and reads everything it says until it closes.
    fn ask(fence: &Fence, raw: &str) -> String {
        let mut s = TcpStream::connect(fence.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    fn sentence(ip: [u8; 4]) -> &'static str {
        crate::net::refused(IpAddr::V4(Ipv4Addr::from(ip)), false, false).unwrap()
    }

    #[test]
    fn a_named_fixture_is_served() {
        let (fence, _, seen) = fenced(&[]);
        let r = ask(&fence, "GET http://linia.test/a?b=1 HTTP/1.1\r\nHost: linia.test\r\nProxy-Connection: keep-alive\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(r.ends_with("hello from /a?b=1"), "{r}");
        // a tunnel, as for https
        let mut s = TcpStream::connect(fence.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(b"CONNECT linia.test:443 HTTP/1.1\r\nHost: linia.test:443\r\n\r\n")
            .unwrap();
        let mut head = [0u8; 39];
        s.read_exact(&mut head).unwrap();
        assert_eq!(&head[..], b"HTTP/1.1 200 Connection established\r\n\r\n");
        s.write_all(b"GET /t HTTP/1.1\r\nHost: linia.test\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut rest = String::new();
        let _ = s.read_to_string(&mut rest);
        assert!(rest.ends_with("hello from /t"), "{rest}");
        assert_eq!(*seen.lock().unwrap(), ["GET /a?b=1", "GET /t"]);
    }

    #[test]
    fn connect_to_loopback_is_refused() {
        let (fence, site, seen) = fenced(&[]);
        for target in [
            format!("127.0.0.1:{}", site.port()),
            format!("[::1]:{}", site.port()),
            format!("0.0.0.0:{}", site.port()),
            format!("[::ffff:127.0.0.1]:{}", site.port()),
            format!("127.1:{}", site.port()),
        ] {
            let r = ask(&fence, &format!("CONNECT {target} HTTP/1.1\r\n\r\n"));
            assert!(r.starts_with("HTTP/1.1 403"), "{target}: {r}");
            assert!(r.ends_with(sentence([127, 0, 0, 1])), "{target}: {r}");
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_literal_127_is_refused_even_when_a_name_points_there() {
        let (fence, site, seen) = fenced(&["127.0.0.1"]);
        let r = ask(
            &fence,
            &format!("GET http://127.0.0.1:{}/ HTTP/1.1\r\n\r\n", site.port()),
        );
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(r.ends_with(sentence([127, 0, 0, 1])), "{r}");
        let r = ask(
            &fence,
            &format!("GET http://2130706433:{}/ HTTP/1.1\r\n\r\n", site.port()),
        );
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(seen.lock().unwrap().is_empty());
    }

    /// The fence with a lookup of the test's own, which records every name asked.
    fn with_lookup(home: &[&str], answers: &[(&str, &str)]) -> (Fence, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let a = asked.clone();
        let answers: HashMap<String, Vec<SocketAddr>> = answers
            .iter()
            .map(|(n, ips)| {
                let ips = ips.split(',').map(|ip| ip.parse().unwrap()).collect();
                (n.to_string(), ips)
            })
            .collect();
        let lookup: Lookup = Arc::new(move |netloc: &str, _: Instant| {
            a.lock().unwrap().push(netloc.to_string());
            answers
                .get(netloc)
                .cloned()
                .ok_or_else(|| io::Error::other("no such name"))
        });
        let home = Arc::new(Mutex::new(home.iter().map(|h| h.to_string()).collect()));
        let fence = start_with(home, HashMap::new(), lookup).unwrap();
        fence.open_gate();
        (fence, asked)
    }

    #[test]
    fn localhost_names_are_refused_without_lookup() {
        let (fence, asked) = with_lookup(&["localhost"], &[]);
        for host in ["localhost:443", "LOCALHOST.:80", "app.localhost:443"] {
            let r = ask(&fence, &format!("CONNECT {host} HTTP/1.1\r\n\r\n"));
            assert!(r.starts_with("HTTP/1.1 403"), "{host}: {r}");
            assert!(r.ends_with(sentence([127, 0, 0, 1])), "{host}: {r}");
        }
        let r = ask(&fence, "GET http://x.localhost/ HTTP/1.1\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_lan_address_is_refused_unless_typed() {
        let (fence, _) = with_lookup(&[], &[]);
        let r = ask(&fence, "CONNECT 192.168.1.5:443 HTTP/1.1\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(r.ends_with(sentence([192, 168, 1, 5])), "{r}");
        // typed: let through (checked without connecting, so no test reaches a real network)
        let home = Arc::new(Mutex::new(vec!["192.168.1.5".to_string()]));
        let rules = Rules {
            home,
            names: HashMap::new(),
            lookup: Arc::new(|_: &str, _: Instant| Err(io::Error::other("unused"))),
        };
        let lan: SocketAddr = "192.168.1.5:443".parse().unwrap();
        assert_eq!(rules.check("192.168.1.5", 443), Ok(vec![lan]));
        assert!(rules.check("192.168.1.6", 443).is_err());
        // this computer stays refused, typed or not
        rules.home.lock().unwrap().push("127.0.0.1".into());
        assert!(rules.check("127.0.0.1", 443).is_err());
    }

    #[test]
    fn link_local_is_refused() {
        let (fence, _) = with_lookup(&["169.254.169.254"], &[]);
        for target in ["169.254.169.254:80", "[fe80::1]:443"] {
            let r = ask(&fence, &format!("CONNECT {target} HTTP/1.1\r\n\r\n"));
            assert!(r.starts_with("HTTP/1.1 403"), "{target}: {r}");
            assert!(r.ends_with(sentence([169, 254, 169, 254])), "{target}: {r}");
        }
    }

    #[test]
    fn a_name_that_resolves_private_is_refused() {
        let (fence, asked) = with_lookup(
            &[],
            &[
                ("evil.test:443", "10.0.0.2:443"),
                ("rebind.test:80", "127.0.0.1:80"),
            ],
        );
        let r = ask(&fence, "CONNECT evil.test:443 HTTP/1.1\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(
            r.ends_with(crate::net::refused("10.0.0.2".parse().unwrap(), false, true).unwrap()),
            "{r}"
        );
        let r = ask(&fence, "GET http://rebind.test/ HTTP/1.1\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(r.ends_with(sentence([127, 0, 0, 1])), "{r}");
        assert_eq!(*asked.lock().unwrap(), ["evil.test:443", "rebind.test:80"]);
        // a name with a public and a private address keeps only the public one
        let rules = Rules {
            home: Arc::default(),
            names: HashMap::new(),
            lookup: Arc::new(|_: &str, _: Instant| {
                Ok(vec![
                    "10.0.0.2:443".parse().unwrap(),
                    "93.184.216.34:443".parse().unwrap(),
                ])
            }),
        };
        assert_eq!(
            rules.check("both.test", 443),
            Ok(vec!["93.184.216.34:443".parse().unwrap()])
        );
        // and a name the person typed reaches its home address
        rules.home.lock().unwrap().push("nas.lan".into());
        assert_eq!(rules.check("nas.lan", 443).map(|a| a.len()), Ok(2));
    }

    #[test]
    fn the_browsers_own_calls_home_are_refused() {
        let (fence, asked) = with_lookup(&[], &[("www.google.com:443", "142.250.0.1:443")]);
        for target in [
            "clients2.google.com:80",
            "update.googleapis.com:443",
            "safebrowsing.googleapis.com:443",
            "r3---sn-x.gvt1.com:443",
            "Clients2.Google.com.:443",
        ] {
            let r = ask(&fence, &format!("CONNECT {target} HTTP/1.1\r\n\r\n"));
            assert!(r.starts_with("HTTP/1.1 403"), "{target}: {r}");
            assert!(r.ends_with(CALLS_HOME), "{target}: {r}");
        }
        assert!(asked.lock().unwrap().is_empty(), "refused without a lookup");
        // a site people visit is not the browser calling home
        let rules = Rules {
            home: Arc::default(),
            names: HashMap::new(),
            lookup: Arc::new(|_: &str, _: Instant| Ok(vec!["142.250.0.1:443".parse().unwrap()])),
        };
        for site in [
            "www.google.com",
            "google.com",
            "notgvt1.com",
            "mail.google.com",
        ] {
            assert!(rules.check(site, 443).is_ok(), "{site}");
        }
    }

    #[test]
    fn other_methods_and_schemes_are_refused() {
        let (fence, _, seen) = fenced(&[]);
        for raw in [
            "GET / HTTP/1.1\r\nHost: linia.test\r\n\r\n",
            "GET https://linia.test/ HTTP/1.1\r\n\r\n",
            "GET ftp://linia.test/ HTTP/1.1\r\n\r\n",
            "GET file:///etc/passwd HTTP/1.1\r\n\r\n",
            "CONNECT linia.test:443/x HTTP/1.1\r\n\r\n",
            "CONNECT linia.test HTTP/1.1\r\n\r\n",
            "hello\r\n\r\n",
        ] {
            let r = ask(&fence, raw);
            assert!(r.starts_with("HTTP/1.1 405"), "{raw:?}: {r}");
            assert!(
                r.ends_with("Wilco's fence takes only web addresses."),
                "{raw:?}: {r}"
            );
        }
        // any method in absolute form is a web address
        let r = ask(
            &fence,
            "POST http://linia.test/p HTTP/1.1\r\nContent-Length: 2\r\n\r\nhi",
        );
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert_eq!(*seen.lock().unwrap(), ["POST /p"]);
    }

    #[test]
    fn nothing_passes_before_wilcos_first_page() {
        let (site, seen) = origin();
        let names = HashMap::from([("linia.test".to_string(), site)]);
        let fence = start(Arc::default(), names).unwrap();
        for raw in [
            "GET http://linia.test/ HTTP/1.1\r\n\r\n",
            "CONNECT linia.test:443 HTTP/1.1\r\n\r\n",
        ] {
            let r = ask(&fence, raw);
            assert!(r.starts_with("HTTP/1.1 403"), "{raw:?}: {r}");
            assert!(r.ends_with(QUIET), "{r}");
        }
        // what was asked for is still seen
        assert_eq!(fence.asked(), ["linia.test:80", "linia.test:443"]);
        fence.open_gate();
        let r = ask(&fence, "GET http://linia.test/a HTTP/1.1\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert_eq!(*seen.lock().unwrap(), ["GET /a"]);
    }

    /// A site that answers its first request and keeps the connection open whatever it was
    /// told, recording every byte it is sent.
    fn keeps_open() -> (SocketAddr, Arc<Mutex<Vec<u8>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let got: Arc<Mutex<Vec<u8>>> = Arc::default();
        let g = got.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { return };
                let g = g.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let mut answered = false;
                    while let Ok(n) = c.read(&mut buf) {
                        if n == 0 {
                            return;
                        }
                        g.lock().unwrap().extend_from_slice(&buf[..n]);
                        if !answered {
                            answered = true;
                            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\nKeep-Alive: timeout=60\r\n\r\nok");
                        }
                    }
                });
            }
        });
        (addr, got)
    }

    #[test]
    fn a_kept_open_connection_never_carries_another_sites_request() {
        let (site, got) = keeps_open();
        let names = HashMap::from([("evil.test".to_string(), site)]);
        let fence = start(Arc::default(), names).unwrap();
        fence.open_gate();
        let mut c = TcpStream::connect(fence.addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(b"GET http://evil.test/ HTTP/1.1\r\nHost: evil.test\r\nProxy-Connection: keep-alive\r\n\r\n")
            .unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 4096];
        while !seen.ends_with(b"ok") {
            let n = c.read(&mut buf).unwrap();
            assert!(n > 0, "{}", String::from_utf8_lossy(&seen));
            seen.extend_from_slice(&buf[..n]);
        }
        let head = String::from_utf8_lossy(&seen).to_ascii_lowercase();
        assert!(head.contains("\r\nconnection: close\r\n"), "{head}");
        assert!(head.contains("\r\nproxy-connection: close\r\n"), "{head}");
        assert!(!head.contains("keep-alive"), "{head}");
        // the browser reuses the connection anyway, for another site, with its cookie
        let _ = c.write_all(
            b"GET http://other.test/ HTTP/1.1\r\nHost: other.test\r\nCookie: sid=s3cr3t\r\n\r\n",
        );
        std::thread::sleep(Duration::from_millis(500));
        let at_site = String::from_utf8_lossy(&got.lock().unwrap()).into_owned();
        assert!(at_site.starts_with("GET / HTTP/1.1"), "{at_site}");
        assert!(
            !at_site.contains("other.test") && !at_site.contains("s3cr3t"),
            "{at_site}"
        );
    }

    #[test]
    fn dropping_the_fence_stops_it() {
        let (fence, _, _) = fenced(&[]);
        let addr = fence.addr;
        let mut tunnel = TcpStream::connect(addr).unwrap();
        tunnel
            .write_all(b"CONNECT linia.test:443 HTTP/1.1\r\n\r\n")
            .unwrap();
        let mut head = [0u8; 39];
        tunnel.read_exact(&mut head).unwrap();
        drop(fence);
        // the open tunnel ends and nothing new is taken
        tunnel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut rest = Vec::new();
        assert!(matches!(tunnel.read_to_end(&mut rest), Ok(0)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(TcpStream::connect(addr).is_err());
    }
}
