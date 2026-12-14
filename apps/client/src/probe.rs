//! Network probe (ROADMAP Phase 2 step 2): can the plugin's own socket reach a ViceMP server?
//!
//! Vodka lets the title's Winsock imports reach only loopback (Vodka
//! `crates/larp-hle/src/modules/net.rs`); a plugin links the real `ws2_32.dll` itself, so its
//! sockets are assumed to be unfiltered (RESEARCH.md §3.3). Probing a server at a non-loopback
//! address of this PC tests exactly that, without a second machine.
//!
//! The probe makes the secure channel's handshake, joins (Hello), logs the server's answer
//! (Welcome, Challenge or Refuse), and leaves (Bye). It takes any server key (it only tests
//! reachability; nothing it sends is secret) and remembers none. It touches no game memory and
//! runs on the plugin's own thread, only when the test launcher asks for it (`VICEMP_PROBE`).

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use vicemp_protocol::{Message, Packet, decode_refuse_any_version};
use vicemp_secure::{ClientChannel, ClientRx};
use vicemp_transport::Connection;

/// How long to keep asking before giving up.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const RESEND: Duration = Duration::from_millis(500);

/// What the server answered.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Joined { player: u16, session: u32, max_players: u16 },
    PasswordRequired,
    Refused { reason: u8, text: String },
}

/// The client version sent in Hello: this crate's version, as `client-core` sends it.
pub fn client_version() -> [u16; 3] {
    let p = |s: &str| s.parse().unwrap_or(0);
    [p(env!("CARGO_PKG_VERSION_MAJOR")), p(env!("CARGO_PKG_VERSION_MINOR")), p(env!("CARGO_PKG_VERSION_PATCH"))]
}

/// Resolves `server` (`host:port`), then joins and leaves. `Err` says why nothing came back.
pub fn probe(server: &str, name: &str, game_build: [u8; 8], timeout: Duration) -> Result<(SocketAddr, Outcome), String> {
    let addr = server
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {server}: {e}"))?
        .next()
        .ok_or_else(|| format!("{server} resolves to no address"))?;
    let bind: SocketAddr = if addr.is_ipv4() { "0.0.0.0:0".parse().unwrap() } else { "[::]:0".parse().unwrap() };
    let sock = UdpSocket::bind(bind).map_err(|e| format!("cannot open a UDP socket: {e}"))?;
    sock.set_read_timeout(Some(Duration::from_millis(100))).map_err(|e| e.to_string())?;
    let hello =
        Packet::new(Message::Hello { client_version: client_version(), name: name.into(), game_build, password_proof: [0; 32] })
            .encode()
            .map_err(|e| format!("cannot encode Hello: {e:?}"))?;
    let mut channel = ClientChannel::new(None);

    let start = Instant::now();
    let mut last_send: Option<Instant> = None;
    let mut buf = [0u8; 2048];
    let mut send_errors = Vec::new();
    while start.elapsed() < timeout {
        if let Some(why) = channel.failure() {
            return Err(format!("secure channel: {why}"));
        }
        let now_us = start.elapsed().as_micros() as u64;
        // The handshake resends itself; once the channel is up, Hello is resent until answered.
        let due = if channel.is_established() {
            last_send.is_none_or(|t| t.elapsed() >= RESEND).then(|| channel.seal(&hello)).flatten()
        } else {
            channel.poll(now_us)
        };
        if let Some(d) = due {
            last_send = Some(Instant::now());
            if let Err(e) = sock.send_to(&d, addr) {
                send_errors.push(e.to_string());
            }
        }
        let (n, from) = match sock.recv_from(&mut buf) {
            Ok(v) => v,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            // Windows reports an ICMP "port unreachable" from an earlier send this way.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
            Err(e) => return Err(format!("receive failed: {e}")),
        };
        if from != addr {
            continue;
        }
        let data = match channel.receive(&buf[..n]) {
            ClientRx::Packet(p) => p,
            ClientRx::Refuse(p) => {
                if let Some((_, reason, text)) = decode_refuse_any_version(&p) {
                    return Ok((addr, Outcome::Refused { reason, text }));
                }
                continue;
            }
            ClientRx::Established => {
                last_send = None; // send Hello at once
                continue;
            }
            ClientRx::Failed | ClientRx::None => continue,
        };
        if let Ok(p) = Packet::decode(&data) {
            match p.msg {
                Message::Welcome { player, max_players, .. } => {
                    let session = p.header.session;
                    if let Some(bye) =
                        Connection::new(session).build(Message::Bye { reason: 1 }).encode().ok().and_then(|b| channel.seal(&b))
                    {
                        let _ = sock.send_to(&bye, addr);
                    }
                    return Ok((addr, Outcome::Joined { player: player.0, session, max_players }));
                }
                Message::Challenge { .. } => return Ok((addr, Outcome::PasswordRequired)),
                Message::Refuse { reason, text } => return Ok((addr, Outcome::Refused { reason: reason as u8, text })),
                _ => continue,
            }
        }
    }
    if send_errors.is_empty() {
        Err(format!("no answer from {addr} within {} s", timeout.as_secs()))
    } else {
        Err(format!("no answer from {addr}; sending failed: {}", send_errors[0]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A real server core on a loopback socket, driven by a thread.
    fn serve(cfg: vicemp_server::Config) -> (SocketAddr, Arc<AtomicBool>, std::thread::JoinHandle<u64>) {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        let addr = sock.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let t = std::thread::spawn(move || {
            let mut secure =
                vicemp_secure::ServerEndpoint::new(vicemp_secure::ServerKey::generate().unwrap(), cfg.secure_limits());
            let mut server = vicemp_server::Server::new(cfg).unwrap();
            let start = Instant::now();
            let mut buf = [0u8; 2048];
            while !s.load(Ordering::Relaxed) {
                let now = start.elapsed().as_micros() as u64;
                if let Ok((n, from)) = sock.recv_from(&mut buf) {
                    for (to, b) in secure.receive(from, &buf[..n], now, |p| server.handle(from, p, now)) {
                        let _ = sock.send_to(&b, to);
                    }
                }
                for (to, b) in secure.seal(server.tick(now)) {
                    let _ = sock.send_to(&b, to);
                }
            }
            server.metrics.leaves
        });
        (addr, stop, t)
    }

    #[test]
    fn joins_and_leaves_a_real_server() {
        let mut cfg = vicemp_server::Config::default();
        cfg.game.required_build = "b99f876b74d4a77f".into();
        let (addr, stop, t) = serve(cfg);
        let build = vicemp_protocol::parse_build_id("b99f876b74d4a77f").unwrap();
        let (_, outcome) = probe(&addr.to_string(), "probe", build, PROBE_TIMEOUT).unwrap();
        assert!(matches!(outcome, Outcome::Joined { player: 1, .. }), "{outcome:?}");
        std::thread::sleep(Duration::from_millis(200));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(t.join().unwrap(), 1, "the server saw the probe leave");
    }

    #[test]
    fn reports_a_refusal() {
        let mut cfg = vicemp_server::Config::default();
        cfg.game.required_build = "b99f876b74d4a77f".into();
        let (addr, stop, t) = serve(cfg);
        let (_, outcome) = probe(&addr.to_string(), "probe", [1; 8], PROBE_TIMEOUT).unwrap();
        assert!(matches!(outcome, Outcome::Refused { reason: 2, .. }), "{outcome:?}");
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
    }

    #[test]
    fn says_when_nobody_answers() {
        let quiet = UdpSocket::bind("127.0.0.1:0").unwrap();
        let err = probe(&quiet.local_addr().unwrap().to_string(), "probe", [0; 8], Duration::from_millis(600)).unwrap_err();
        assert!(err.contains("no answer"), "{err}");
    }
}
