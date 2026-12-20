//! Which addresses Wilco may connect to for the person: never this computer or the network
//! itself, the home network only when the person typed it. Browse's fence asks before every
//! connection.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::mpsc;
use std::time::Instant;

const LOOPBACK: &str = "Wilco never opens addresses on this computer.";
const LINK_LOCAL: &str =
    "This address belongs to the network itself, not to a website. Wilco never opens it.";
const PRIVATE: &str =
    "The model suggested an address on your home network. Type it yourself if you want it.";
const HOME_NAME: &str =
    "This site's name leads into your home network. Type the home address itself if you want it.";

/// `netloc` looked up within the time left; the lookup runs on its own thread so a stuck
/// resolver cannot hold the connection past its deadline.
pub(crate) fn lookup(netloc: &str, deadline: Instant) -> io::Result<Vec<SocketAddr>> {
    let (tx, rx) = mpsc::channel();
    let n = netloc.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(n.to_socket_addrs().map(|a| a.collect()));
    });
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// The IPv4 address inside an IPv6 one that carries it (mapped, compatible, NAT64, 6to4).
fn inner_v4(a: Ipv6Addr) -> Option<Ipv4Addr> {
    let o = a.octets();
    let v4 = |i: usize| Ipv4Addr::new(o[i], o[i + 1], o[i + 2], o[i + 3]);
    match a.segments() {
        [0, 0, 0, 0, 0, 0xffff, _, _] | [0, 0, 0, 0, 0, 0, _, _] => Some(v4(12)),
        [0x64, 0xff9b, 0, 0, 0, 0, _, _] => Some(v4(12)),
        [0x2002, ..] => Some(v4(2)),
        _ => None,
    }
}

/// Why Wilco will not connect to `ip`, if it will not. `home`: the home network is allowed;
/// `typed`: the person typed the address (the line says so when not).
pub(crate) fn refused(ip: IpAddr, home: bool, typed: bool) -> Option<&'static str> {
    let ip = match ip {
        IpAddr::V6(v6) => inner_v4(v6).map_or(ip, IpAddr::V4),
        ip => ip,
    };
    let (here, link, inside) = match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            (
                a.is_loopback() || a.is_unspecified() || o[0] == 0,
                a.is_link_local(),
                // 100.64.0.0/10: carrier and Tailscale addresses
                a.is_private() || (o[0] == 100 && o[1] & 0xc0 == 64),
            )
        }
        IpAddr::V6(a) => (
            a.is_loopback() || a.is_unspecified(),
            a.is_unicast_link_local(),
            a.is_unique_local(),
        ),
    };
    match (here, link, inside && !home) {
        (true, _, _) => Some(LOOPBACK),
        (_, true, _) => Some(LINK_LOCAL),
        (_, _, true) if typed => Some(HOME_NAME),
        (_, _, true) => Some(PRIVATE),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no(a: &str, home: bool, typed: bool) -> Option<&'static str> {
        refused(a.parse().unwrap(), home, typed)
    }

    #[test]
    fn this_computer_in_any_spelling_is_refused() {
        for a in [
            "127.0.0.1",
            "0.0.0.0",
            "::1",
            "::ffff:127.0.0.1",
            "::7f00:1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
        ] {
            // typed and home allowed or not
            assert_eq!(no(a, true, true), Some(LOOPBACK), "{a}");
        }
        assert_eq!(no("169.254.169.254", true, true), Some(LINK_LOCAL));
    }

    #[test]
    fn the_home_network_only_when_typed() {
        for a in [
            "192.168.1.10",
            "10.0.0.2",
            "fd00::5",
            "100.64.1.1",
            "64:ff9b::c0a8:10a",
        ] {
            assert_eq!(no(a, true, true), None, "{a}");
            assert_eq!(no(a, false, false), Some(PRIVATE), "{a}");
            assert_eq!(no(a, false, true), Some(HOME_NAME), "{a}");
        }
        // Tailscale and carrier addresses are home too; the rest of 100/8 is not
        assert_eq!(no("100.127.255.1", false, false), Some(PRIVATE));
        assert_eq!(no("100.128.0.1", false, false), None);
        assert_eq!(no("93.184.216.34", false, false), None);
    }
}
