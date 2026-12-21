//! A model from a link or from this computer. A link is probed first (https
//! only, every redirect hop checked, nothing private) so the person sees its
//! size and fit before anything is fetched; a file from this computer is
//! copied or linked, never moved, never over another file.
use crate::hub;
use serde::Serialize;
use std::io::{Read, Write};
use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Redirects followed before the link is refused.
pub const HOPS: usize = 5;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LinkFile {
    /// The https address after the redirects.
    pub url: String,
    pub name: String,
    pub size: u64,
    /// None: the host published no checksum, so the bytes cannot be checked.
    pub sha256: Option<String>,
    pub fit: hub::Fit,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalFile {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub fit: hub::Fit,
}

/// A file name that stays in its folder and holds nothing odd.
fn named(n: &str) -> Result<(), String> {
    if n.is_empty()
        || n.len() > 250 // room for ".part"
        || n.starts_with('.')
        || n.contains(['/', '\\'])
        || crate::config::unsafe_text(n)
    {
        return Err(format!("\"{n}\" is not a model name."));
    }
    Ok(())
}

fn unescape(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The file name a link ends in, which must be a `.gguf`.
fn name_of(url: &url::Url) -> Result<String, String> {
    let last = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .unwrap_or("");
    let name = unescape(last).ok_or("That link is not a .gguf model file.")?;
    if !name.ends_with(".gguf") {
        return Err("That link is not a .gguf model file.".into());
    }
    named(&name)?;
    split_refusal(&name)?;
    Ok(name)
}

/// The file name of an https link to a `.gguf`, before anything is asked of the host.
pub fn check(url: &str) -> Result<String, String> {
    let u = url::Url::parse(url.trim()).map_err(|_| "That is not a link.".to_string())?;
    if u.scheme() != "https" {
        return Err("Only https:// links can be added.".into());
    }
    name_of(&u)
}

/// An address on the public internet: not this computer, not the local network.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_multicast()
                || a.is_documentation()
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 198 && (18..20).contains(&o[1]))
                || (o[..3] == [192, 0, 0])
                || o[0] >= 240)
        }
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => is_public(IpAddr::V4(v4)),
            None if a.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0] => {
                let g = a.segments();
                let v4 = std::net::Ipv4Addr::new(
                    (g[6] >> 8) as u8,
                    g[6] as u8,
                    (g[7] >> 8) as u8,
                    g[7] as u8,
                );
                is_public(IpAddr::V4(v4))
            }
            None => {
                let g = a.segments();
                let s = g[0];
                !(a.is_loopback()
                    || (s == 0x2001 && g[1] == 0x0db8)
                    || s & 0xffc0 == 0xfec0
                    || a.is_unspecified()
                    || a.is_multicast()
                    || s & 0xfe00 == 0xfc00
                    || s & 0xffc0 == 0xfe80)
            }
        },
    }
}

/// Every address the host name stands for must be public; those are returned,
/// to be the only ones the connection may use.
fn check_host(u: &url::Url) -> Result<Vec<std::net::SocketAddr>, String> {
    let port = u.port_or_known_default().unwrap_or(443);
    let ips: Vec<IpAddr> = match u.host() {
        Some(url::Host::Ipv4(a)) => vec![IpAddr::V4(a)],
        Some(url::Host::Ipv6(a)) => vec![IpAddr::V6(a)],
        Some(url::Host::Domain(d)) => (d, port)
            .to_socket_addrs()
            .map_err(|_| "The link's host could not be found.".to_string())?
            .map(|s| s.ip())
            .collect(),
        None => vec![],
    };
    if ips.is_empty() {
        return Err("The link's host could not be found.".into());
    }
    if !ips.iter().all(|ip| is_public(*ip)) {
        return Err(
            "The link points to a private address on this network, so Wilco will not use it."
                .into(),
        );
    }
    Ok(ips.into_iter().map(|ip| (ip, port).into()).collect())
}

/// An agent that follows no redirects and connects only to the addresses
/// `check_host` accepted for this link. Tests (any scheme but https) skip both.
fn agent_for(u: &url::Url, scheme: &str) -> Result<ureq::Agent, String> {
    let mut b = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(hub::STALL)
        .user_agent("wilco");
    if scheme == "https://" {
        let pinned = check_host(u)?;
        b = b.resolver(move |_: &str| Ok(pinned.clone()));
    }
    Ok(b.build())
}

fn hex64(s: &str) -> Option<String> {
    let s = s
        .trim()
        .trim_start_matches("W/")
        .trim_matches('"')
        .to_lowercase();
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

pub fn probe(url: &str, vram: u64, ram: u64) -> Result<LinkFile, String> {
    check(url)?;
    probe_at(url.trim(), "https://", vram, ram)
}

/// Asks the host about the file with HEAD, following each redirect by hand.
/// `scheme` is "https://" for real; tests give a 127.0.0.1 address, which
/// also skips the private-address check.
fn probe_at(url: &str, scheme: &str, vram: u64, ram: u64) -> Result<LinkFile, String> {
    let mut cur = url::Url::parse(url).map_err(|_| "That is not a link.".to_string())?;
    let name = name_of(&cur)?;
    let mut sha256 = None;
    for hop in 0..=HOPS {
        if !cur.as_str().starts_with(scheme) {
            return Err("The link leads away from https, so Wilco will not follow it.".into());
        }
        let resp = match agent_for(&cur, scheme)?.head(cur.as_str()).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(c, _)) => {
                return Err(format!("The link did not lead to a file ({c})."))
            }
            Err(e) => return Err(format!("The link did not answer: {e}")),
        };
        if sha256.is_none() {
            sha256 = resp.header("X-Linked-Etag").and_then(hex64);
        }
        if (300..400).contains(&resp.status()) {
            if hop == HOPS {
                return Err("The link goes through too many redirects.".into());
            }
            let to = resp
                .header("Location")
                .ok_or("The link did not lead to a file.")?;
            cur = cur
                .join(to)
                .map_err(|_| "The link leads somewhere Wilco cannot read.".to_string())?;
            continue;
        }
        let size = resp
            .header("Content-Length")
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .ok_or("The host does not say how big the file is, so Wilco cannot check it fits.")?;
        return Ok(LinkFile {
            url: cur.to_string(),
            name,
            size,
            sha256,
            fit: hub::fit(size, vram, ram),
        });
    }
    Err("The link goes through too many redirects.".into())
}

/// Where a model's own folder goes: its name without the part numbers.
fn folder_of(models_dir: &Path, name: &str) -> PathBuf {
    let stem = name.trim_end_matches(".gguf");
    models_dir.join(crate::scanner::part_of(stem).0)
}

/// Fetches the link's file into its own folder under the models folder. A
/// file of that name that is not this one is never replaced.
pub fn download(
    file: &LinkFile,
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    download_at(file, "https://", models_dir, on, stop)
}

fn download_at(
    file: &LinkFile,
    scheme: &str,
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    hub::check_dir(models_dir)?;
    if !file.url.starts_with(scheme) {
        return Err("Only https:// links can be added.".into());
    }
    named(&file.name)?;
    split_refusal(&file.name)?;
    let dir = folder_of(models_dir, &file.name);
    let dest = dir.join(&file.name);
    if dest.symlink_metadata().is_ok()
        && std::fs::metadata(&dest).map_or(true, |m| m.len() != file.size)
    {
        return Err(format!(
            "{} is already in {} and is a different file. Nothing was changed.",
            file.name,
            dir.display()
        ));
    }
    let url = url::Url::parse(&file.url).map_err(|_| "That is not a link.".to_string())?;
    let agent = agent_for(&url, scheme)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    let mut done = 0;
    let was_there = dest.symlink_metadata().is_ok();
    hub::fetch_with(
        Some(&agent),
        &file.url,
        file.size,
        file.sha256.as_deref(),
        &dest,
        &mut done,
        file.size,
        on,
        stop,
    )?;
    // with no published checksum, at least the file must say it is a model
    if file.sha256.is_none() && !was_there && !starts_gguf(&dest) {
        let _ = std::fs::remove_file(&dest);
        return Err("That link is not a model file (it is something else, such as a web page), so nothing was kept.".into());
    }
    Ok(dest)
}

fn starts_gguf(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"GGUF"
}

fn split_refusal(name: &str) -> Result<(), String> {
    let stem = name.trim_end_matches(".gguf");
    if crate::scanner::part_of(stem).0 != stem {
        return Err(
            "This model is split into parts. Put all its parts in the models folder yourself."
                .into(),
        );
    }
    Ok(())
}

fn gguf_name(path: &Path) -> Result<String, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if !path.is_file() || !name.ends_with(".gguf") {
        return Err("Choose a .gguf file.".into());
    }
    named(&name)?;
    split_refusal(&name)?;
    Ok(name)
}

/// What a file on this computer is, before it is added.
pub fn local_file(path: &Path, vram: u64, ram: u64) -> Result<LocalFile, String> {
    let name = gguf_name(path)?;
    if crate::gguf::read_info(path).is_none() {
        return Err("That file is not a model Wilco can run.".into());
    }
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    Ok(LocalFile {
        path: path.display().to_string(),
        name,
        size,
        fit: hub::fit(size, vram, ram),
    })
}

/// Puts a file from this computer into the models folder: a copy, or with
/// `link` a symlink to it. The original is never moved or changed, and a
/// name already in the folder is never replaced.
pub fn add_file(
    src: &Path,
    models_dir: &Path,
    link: bool,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    hub::check_dir(models_dir)?;
    let name = gguf_name(src)?;
    std::fs::create_dir_all(models_dir)
        .map_err(|e| format!("Could not make {}: {e}", models_dir.display()))?;
    let real = src.canonicalize().map_err(|e| e.to_string())?;
    let folder = models_dir.canonicalize().map_err(|e| e.to_string())?;
    if real.starts_with(&folder) {
        return Err("That file is already in your models folder.".into());
    }
    let dest = models_dir.join(&name);
    let there = || {
        format!(
            "{name} is already in {}. Nothing was changed.",
            models_dir.display()
        )
    };
    if dest.symlink_metadata().is_ok() {
        return Err(there());
    }
    let size = std::fs::metadata(&real).map_err(|e| e.to_string())?.len();
    if link {
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&real, &dest);
        // needs Developer Mode or admin rights; without them the error says so
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&real, &dest);
        linked.map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                there()
            } else {
                format!("Could not link {name}: {e}")
            }
        })?;
        on(size, size);
        return Ok(dest);
    }
    let part = models_dir.join(format!("{name}.part"));
    if part.symlink_metadata().is_ok() {
        return Err(format!(
            "{name}.part is already in {}. Nothing was changed.",
            models_dir.display()
        ));
    }
    let copied = copy_to(&real, &part, size, on, stop);
    if let Err((e, made)) = copied {
        // only a part file this call made is this call's to remove
        if made {
            let _ = std::fs::remove_file(&part);
        }
        return Err(e);
    }
    // a link fails if a file appeared at dest meanwhile, where rename would replace it
    match std::fs::hard_link(&part, &dest) {
        Ok(()) => {
            let _ = std::fs::remove_file(&part);
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&part);
            return Err(there());
        }
        // a disk that cannot link (FAT, some network mounts)
        Err(_) => std::fs::rename(&part, &dest).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            e.to_string()
        })?,
    }
    Ok(dest)
}

fn copy_to(
    src: &Path,
    part: &Path,
    size: u64,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<(), (String, bool)> {
    let mut from =
        std::fs::File::open(src).map_err(|e| (format!("Could not read the file: {e}"), false))?;
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(part)
        .map_err(|e| (format!("Could not write {}: {e}", part.display()), false))?;
    copy_loop(&mut from, &mut to, size, on, stop).map_err(|e| (e, true))
}

fn copy_loop(
    from: &mut std::fs::File,
    to: &mut std::fs::File,
    size: u64,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<(), String> {
    let (mut buf, mut done) = (vec![0u8; 1 << 20], 0u64);
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err("Stopped.".into());
        }
        let n = from
            .read(&mut buf)
            .map_err(|e| format!("Could not read the file: {e}"))?;
        if n == 0 {
            break;
        }
        to.write_all(&buf[..n])
            .map_err(|e| format!("Could not write the model: {e}"))?;
        done += n as u64;
        on(done, size);
    }
    if done != size {
        return Err("The file changed while it was copied. Nothing was kept.".into());
    }
    to.sync_all().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{fake, Fit};
    use std::io::{Read, Write};

    const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// A fake host: `route(method, path)` gives the whole reply.
    fn host(route: impl Fn(&str, &str) -> String + Send + 'static) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut head = vec![];
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let mut it = head.split(' ');
                let (m, p) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
                let _ = s.write_all(route(m, p).as_bytes());
            }
        });
        base
    }

    fn redirect(to: &str, extra: &str) -> String {
        format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n")
    }

    fn ok(len: Option<u64>) -> String {
        let cl = len.map_or(String::new(), |n| format!("Content-Length: {n}\r\n"));
        format!("HTTP/1.1 200 OK\r\n{cl}Connection: close\r\n\r\n")
    }

    #[test]
    fn check_takes_only_https_gguf_links() {
        assert_eq!(
            check("https://h/x/m-Q4_K_M.gguf?download=1"),
            Ok("m-Q4_K_M.gguf".to_string())
        );
        assert_eq!(
            check("http://h/m.gguf"),
            Err("Only https:// links can be added.".to_string())
        );
        for u in ["https://h/m.bin", "https://h/"] {
            assert_eq!(
                check(u),
                Err("That link is not a .gguf model file.".to_string())
            );
        }
        assert_eq!(
            check("https://h/.gguf"),
            Err("\".gguf\" is not a model name.".to_string())
        );
        assert!(check("https://h/a%2Fb.gguf").is_err());
    }

    #[test]
    fn private_addresses_are_not_public() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        for u in [
            "https://127.0.0.1/m.gguf",
            "https://[::1]/m.gguf",
            "https://localhost/m.gguf",
        ] {
            let e = probe(u, 0, 0).unwrap_err();
            assert!(e.contains("private"), "{u}: {e}");
        }
    }

    #[test]
    fn probe_follows_redirects_and_reads_size_and_checksum() {
        let base = host(|m, p| match (m, p) {
            (_, "/a/m.gguf") => redirect(
                "/b",
                &format!("X-Linked-Etag: \"{HEX}\"\r\nX-Linked-Size: 4096\r\n"),
            ),
            ("HEAD", "/b") => ok(Some(4096)),
            _ => "HTTP/1.1 500 No\r\nContent-Length: 0\r\n\r\n".into(),
        });
        let f = probe_at(&format!("{base}/a/m.gguf"), "http://127.0.0.1", 8 << 30, 0).unwrap();
        assert!(f.url.ends_with("/b"));
        assert_eq!((f.size, f.name.as_str()), (4096, "m.gguf"));
        assert_eq!(f.sha256.as_deref(), Some(HEX));
        assert_eq!(f.fit, hub::fit(4096, 8 << 30, 0));
    }

    #[test]
    fn probe_refuses_six_redirects() {
        let base = host(|_, p| {
            let n: usize = p.trim_start_matches("/r").parse().unwrap_or(0);
            redirect(&format!("/r{}", n + 1), "")
        });
        assert_eq!(
            probe_at(&format!("{base}/m.gguf"), "http://127.0.0.1", 0, 0),
            Err("The link goes through too many redirects.".to_string())
        );
    }

    #[test]
    fn probe_follows_five_redirects() {
        let base = host(|m, p| {
            let n: usize = p.trim_start_matches("/r").parse().unwrap_or(0);
            if n < 5 && p != "/m.gguf" || p == "/m.gguf" {
                redirect(&format!("/r{}", if p == "/m.gguf" { 1 } else { n + 1 }), "")
            } else {
                assert_eq!(m, "HEAD");
                ok(Some(10))
            }
        });
        let f = probe_at(&format!("{base}/m.gguf"), "http://127.0.0.1", 0, 0).unwrap();
        assert!(f.url.ends_with("/r5"));
    }

    #[test]
    fn probe_refuses_a_hop_to_another_scheme() {
        let base = host(|_, _| redirect("ftp://x/m.gguf", ""));
        assert_eq!(
            probe_at(&format!("{base}/m.gguf"), "http://127.0.0.1", 0, 0),
            Err("The link leads away from https, so Wilco will not follow it.".to_string())
        );
    }

    #[test]
    fn probe_refuses_a_missing_size_and_a_failed_answer() {
        let base = host(|_, p| match p {
            "/nosize/m.gguf" => ok(None),
            _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        });
        assert_eq!(
            probe_at(&format!("{base}/nosize/m.gguf"), "http://127.0.0.1", 0, 0),
            Err(
                "The host does not say how big the file is, so Wilco cannot check it fits."
                    .to_string()
            )
        );
        assert_eq!(
            probe_at(&format!("{base}/gone/m.gguf"), "http://127.0.0.1", 0, 0),
            Err("The link did not lead to a file (404).".to_string())
        );
    }

    #[test]
    fn a_hugging_face_style_link_keeps_its_typed_name_and_checks_the_published_sha() {
        use sha2::{Digest, Sha256};
        let body = "abcd".repeat(1024);
        let sha: String = Sha256::digest(body.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let (b2, s2) = (body.clone(), sha.clone());
        let cdn = host(move |m, p| match (m, p.split('?').next().unwrap_or("")) {
            ("HEAD", "/xet/9f8e7d") => ok(Some(4096)),
            ("GET", "/xet/9f8e7d") => {
                format!("HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n{b2}")
            }
            _ => "HTTP/1.1 404 No\r\nContent-Length: 0\r\n\r\n".into(),
        });
        let to = format!("{cdn}/xet/9f8e7d?sig=1");
        let front = host(move |_, _| {
            redirect(
                &to,
                &format!("X-Linked-Etag: \"{s2}\"\r\nX-Linked-Size: 4096\r\n"),
            )
        });
        let typed = format!("{front}/unsloth/Q/resolve/main/Q-Q4_K_M.gguf");
        let f = probe_at(&typed, "http://127.0.0.1", 8 << 30, 0).unwrap();
        assert_eq!(
            f.name, "Q-Q4_K_M.gguf",
            "the name comes from the typed link"
        );
        assert_eq!(f.sha256.as_deref(), Some(sha.as_str()));
        assert!(f.url.contains("/xet/9f8e7d"));
        let d = tempfile::tempdir().unwrap();
        let out = download_at(&f, "http://127.0.0.1", d.path(), &mut |_, _| {}, &no()).unwrap();
        assert_eq!(out, d.path().join("Q-Q4_K_M/Q-Q4_K_M.gguf"));
        assert_eq!(std::fs::read(&out).unwrap(), body.as_bytes());
        // a wrong published checksum is caught
        let bad = LinkFile {
            sha256: Some("0".repeat(64)),
            ..f
        };
        let d2 = tempfile::tempdir().unwrap();
        let e =
            download_at(&bad, "http://127.0.0.1", d2.path(), &mut |_, _| {}, &no()).unwrap_err();
        assert!(e.contains("damaged"), "{e}");
    }

    fn linkfile(base: &str, size: u64, sha: Option<String>) -> LinkFile {
        LinkFile {
            url: format!("{base}/m-Q4_K_M.gguf"),
            name: "m-Q4_K_M.gguf".into(),
            size,
            sha256: sha,
            fit: Fit::Fast,
        }
    }

    fn gguf_body(len: usize) -> &'static [u8] {
        let mut v = b"GGUF".to_vec();
        v.extend_from_slice(fake::body(len - 4));
        Box::leak(v.into_boxed_slice())
    }

    #[test]
    fn an_unchecked_page_that_is_not_a_model_is_refused_and_removed() {
        let page = "<html>not found</html>".repeat(100);
        let n = page.len() as u64;
        let host = host(move |m, _| {
            if m == "HEAD" {
                ok(Some(n))
            } else {
                format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{page}")
            }
        });
        let f = probe_at(&format!("{host}/m.gguf"), "http://127.0.0.1", 0, 0).unwrap();
        assert!(f.sha256.is_none());
        let d = tempfile::tempdir().unwrap();
        let e = download_at(&f, "http://127.0.0.1", d.path(), &mut |_, _| {}, &no()).unwrap_err();
        assert!(e.contains("not a model file"), "{e}");
        let left: Vec<_> = walk(d.path());
        assert!(left.is_empty(), "nothing kept: {left:?}");
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(walk(&e.path()));
            } else {
                out.push(e.path());
            }
        }
        out
    }

    #[test]
    fn upper_case_gguf_is_refused_the_same_way_everywhere() {
        assert!(check("https://h/M.GGUF").is_err());
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("M.GGUF");
        std::fs::write(&f, b"GGUF").unwrap();
        assert_eq!(local_file(&f, 0, 0).unwrap_err(), "Choose a .gguf file.");
    }

    #[test]
    fn download_without_checksum_keeps_the_file_in_its_own_folder() {
        let b = gguf_body(4096);
        let hub = fake::Hub::start(b, None, true);
        let d = tempfile::tempdir().unwrap();
        let out = download_at(
            &linkfile(&hub.base, 4096, None),
            "http://127.0.0.1",
            d.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(out, d.path().join("m-Q4_K_M/m-Q4_K_M.gguf"));
        assert_eq!(std::fs::read(&out).unwrap(), b);
    }

    #[test]
    fn download_never_overwrites() {
        let hub = fake::Hub::start(fake::body(4096), None, true);
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("m-Q4_K_M");
        std::fs::create_dir(&dir).unwrap();
        let mine = dir.join("m-Q4_K_M.gguf");
        std::fs::write(&mine, b"mine").unwrap();
        let err = download_at(
            &linkfile(&hub.base, 4096, None),
            "http://127.0.0.1",
            d.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.contains("already"), "{err}");
        assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
        assert!(hub.ranges().is_empty());
    }

    #[test]
    fn a_get_redirect_is_never_followed() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        let target = host(move |_, _| {
            h.fetch_add(1, Ordering::SeqCst);
            ok(Some(4096))
        });
        let to = format!("{target}/x");
        let base = host(move |m, _| match m {
            "HEAD" => ok(Some(4096)),
            _ => redirect(&to, ""),
        });
        let d = tempfile::tempdir().unwrap();
        let err = download_at(
            &linkfile(&base, 4096, None),
            "http://127.0.0.1",
            d.path(),
            &mut |_, _| {},
            &no(),
        )
        .unwrap_err();
        assert!(err.contains("somewhere else"), "{err}");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(!d.path().join("m-Q4_K_M/m-Q4_K_M.gguf").exists());
    }

    #[test]
    fn a_download_must_be_https() {
        let d = tempfile::tempdir().unwrap();
        let f = LinkFile {
            url: "http://example.com/m.gguf".into(),
            name: "m.gguf".into(),
            size: 5,
            sha256: None,
            fit: Fit::Fast,
        };
        assert_eq!(
            download(&f, d.path(), &mut |_, _| {}, &no()),
            Err("Only https:// links can be added.".to_string())
        );
    }

    #[test]
    fn a_users_part_file_is_never_removed() {
        let d = tempfile::tempdir().unwrap();
        let (src_dir, models) = (d.path().join("src"), d.path().join("models"));
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        let src = src_dir.join("x.gguf");
        std::fs::write(&src, b"model").unwrap();
        std::fs::write(models.join("x.gguf.part"), b"theirs").unwrap();
        let e = add_file(&src, &models, false, &mut |_, _| {}, &no()).unwrap_err();
        assert!(e.contains("already"), "{e}");
        assert_eq!(
            std::fs::read(models.join("x.gguf.part")).unwrap(),
            b"theirs"
        );
        assert!(!models.join("x.gguf").exists());
    }

    #[test]
    fn more_unroutable_addresses_are_not_public() {
        for ip in [
            "198.18.0.1",
            "198.19.255.1",
            "192.0.0.8",
            "240.0.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b::a00:1",
            "fec0::1",
            "2001:db8::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_public("64:ff9b::808:808".parse().unwrap()));
    }

    #[test]
    fn long_and_split_links_are_refused() {
        let long = format!("https://h/{}.gguf", "a".repeat(260));
        assert!(check(&long).unwrap_err().contains("not a model name"));
        let fits = format!("https://h/{}.gguf", "a".repeat(245));
        assert!(check(&fits).is_ok());
        assert_eq!(
            check("https://h/x-00001-of-00003.gguf"),
            Err(
                "This model is split into parts. Put all its parts in the models folder yourself."
                    .to_string()
            )
        );
    }

    #[test]
    fn a_copy_of_the_wrong_size_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("a.gguf");
        std::fs::write(&src, b"12345").unwrap();
        let r = copy_to(&src, &d.path().join("a.part"), 6, &mut |_, _| {}, &no());
        assert!(r.is_err());
    }

    fn write_gguf(path: &Path) {
        std::fs::write(path, crate::gguf::tests::synthetic_gguf()).unwrap();
    }

    #[test]
    fn local_file_must_be_a_runnable_single_gguf() {
        let d = tempfile::tempdir().unwrap();
        let bad = d.path().join("bad.gguf");
        std::fs::write(&bad, b"not a model").unwrap();
        assert_eq!(
            local_file(&bad, 0, 0),
            Err("That file is not a model Wilco can run.".to_string())
        );
        let split = d.path().join("x-00001-of-00003.gguf");
        write_gguf(&split);
        assert_eq!(
            local_file(&split, 0, 0),
            Err(
                "This model is split into parts. Put all its parts in the models folder yourself."
                    .to_string()
            )
        );
        assert_eq!(
            local_file(d.path(), 0, 0),
            Err("Choose a .gguf file.".to_string())
        );
        let good = d.path().join("good.gguf");
        write_gguf(&good);
        let f = local_file(&good, 8 << 30, 0).unwrap();
        assert_eq!(f.name, "good.gguf");
        assert_eq!(f.size, std::fs::metadata(&good).unwrap().len());
        assert_eq!(f.fit, Fit::Fast);
    }

    fn no() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[cfg(unix)]
    #[test]
    fn add_file_never_overwrites_and_never_moves() {
        let d = tempfile::tempdir().unwrap();
        let (src_dir, models) = (d.path().join("src"), d.path().join("models"));
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        let src = src_dir.join("m.gguf");
        std::fs::write(&src, vec![7u8; 3_000_000]).unwrap();
        let out = add_file(&src, &models, false, &mut |_, _| {}, &no()).unwrap();
        assert_eq!(out, models.join("m.gguf"));
        assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&src).unwrap());
        assert!(src.exists());
        assert!(!models.join("m.gguf.part").exists());
        // linking
        let src2 = src_dir.join("l.gguf");
        std::fs::write(&src2, b"link me").unwrap();
        let out = add_file(&src2, &models, true, &mut |_, _| {}, &no()).unwrap();
        assert_eq!(
            std::fs::read_link(&out).unwrap(),
            src2.canonicalize().unwrap()
        );
        // a name already there: a different file, then a dangling symlink
        let msg = format!(
            "m.gguf is already in {}. Nothing was changed.",
            models.display()
        );
        std::fs::write(&src, b"other").unwrap();
        assert_eq!(
            add_file(&src, &models, false, &mut |_, _| {}, &no()),
            Err(msg)
        );
        assert_eq!(
            std::fs::read(models.join("m.gguf")).unwrap().len(),
            3_000_000
        );
        std::os::unix::fs::symlink("/nowhere/x.gguf", models.join("d.gguf")).unwrap();
        let src3 = src_dir.join("d.gguf");
        std::fs::write(&src3, b"d").unwrap();
        for link in [false, true] {
            let e = add_file(&src3, &models, link, &mut |_, _| {}, &no()).unwrap_err();
            assert!(e.starts_with("d.gguf is already in"), "{e}");
        }
        assert_eq!(
            std::fs::read_link(models.join("d.gguf")).unwrap(),
            Path::new("/nowhere/x.gguf")
        );
        assert_eq!(std::fs::read(&src3).unwrap(), b"d");
        // a source already inside the folder
        assert_eq!(
            add_file(
                &models.join("m.gguf"),
                &models,
                false,
                &mut |_, _| {},
                &no()
            ),
            Err("That file is already in your models folder.".to_string())
        );
        // a split model
        let split = src_dir.join("x-00001-of-00003.gguf");
        std::fs::write(&split, b"x").unwrap();
        assert!(add_file(&split, &models, false, &mut |_, _| {}, &no()).is_err());
    }

    #[test]
    fn a_stopped_copy_leaves_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (src_dir, models) = (d.path().join("src"), d.path().join("models"));
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        let src = src_dir.join("m.gguf");
        std::fs::write(&src, vec![1u8; 3_000_000]).unwrap();
        let out = add_file(&src, &models, false, &mut |_, _| {}, &AtomicBool::new(true));
        assert_eq!(out, Err("Stopped.".to_string()));
        assert!(!models.join("m.gguf").exists());
        assert!(!models.join("m.gguf.part").exists());
        assert_eq!(std::fs::read(&src).unwrap().len(), 3_000_000);
    }
}
