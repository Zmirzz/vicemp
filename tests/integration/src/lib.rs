//! A deterministic simulated network for integration tests: one real [`Server`] and real
//! [`ClientSession`]s over links with latency and seeded packet loss, on a virtual clock.
//! Everything runs in one thread with no sockets, so a test of minutes of play runs in
//! milliseconds and fails the same way every time.
//!
//! Every datagram goes through the real secure channel, as in the server binary and the client:
//! the server core sits behind a [`ServerEndpoint`] and each client is a [`SecureSession`]. The
//! keys come from the operating system's randomness, so datagram bytes differ between runs; what
//! is lost, and when, does not (the loss generator is seeded and never looks at the bytes).

use std::collections::VecDeque;
use std::net::SocketAddr;

use vicemp_client_core::{ClientConfig, SecureSession};
use vicemp_game_api_mock::{MockGame, Path};
use vicemp_secure::{Out, ServerEndpoint, ServerKey};
use vicemp_server::{Config, Server};

pub struct SimClient {
    pub addr: SocketAddr,
    pub session: SecureSession,
    pub game: MockGame,
    pub connected: bool,
}

struct InFlight {
    at_us: u64,
    from: SocketAddr,
    to: Option<SocketAddr>, // None = to the server
    bytes: Vec<u8>,
}

/// One datagram on the simulated wire, as [`Sim::recorded`] keeps it.
#[derive(Clone, Debug)]
pub struct Datagram {
    pub from: SocketAddr,
    /// `None`: to the server.
    pub to: Option<SocketAddr>,
    pub bytes: Vec<u8>,
}

/// The address the server's datagrams come from in [`Sim::recorded`].
pub const SERVER_ADDR: &str = "10.0.0.254:7788";

fn server_addr() -> SocketAddr {
    SERVER_ADDR.parse().expect("literal")
}

pub struct Sim {
    pub server: Server,
    /// The secure channel in front of [`Self::server`].
    pub secure: ServerEndpoint,
    /// When set, every datagram put on the wire (before loss) is kept in [`Self::recorded`].
    pub record: bool,
    pub recorded: Vec<Datagram>,
    pub clients: Vec<SimClient>,
    pub now_us: u64,
    pub latency_us: u64,
    /// Probability (0..1) that a datagram is dropped, either way.
    pub loss: f64,
    pub tick_us: u64,
    pub poll_us: u64,
    /// When set, each plaintext server tick datagram is copied here before sealing,
    /// for tests that measure snapshot encoding.
    pub tap: Option<Vec<(SocketAddr, Vec<u8>)>>,
    rng: u64,
    wire: VecDeque<InFlight>,
    next_tick_us: u64,
}

impl Sim {
    pub fn new(cfg: Config) -> Self {
        let tick_us = 1_000_000 / cfg.server.tick_rate as u64;
        let secure = ServerEndpoint::new(ServerKey::generate().expect("OS randomness"), cfg.secure_limits());
        Self {
            server: Server::new(cfg).expect("valid config"),
            secure,
            record: false,
            recorded: Vec::new(),
            clients: Vec::new(),
            now_us: 1_000_000,
            latency_us: 30_000,
            loss: 0.0,
            tick_us,
            poll_us: 16_667,
            tap: None,
            rng: 0x9e37_79b9_7f4a_7c15,
            wire: VecDeque::new(),
            next_tick_us: 0,
        }
    }

    /// A config for tests: any build accepted.
    pub fn test_config() -> Config {
        let mut cfg = Config::default();
        cfg.game.required_build = String::new();
        cfg
    }

    /// The server's public key, as its clients pin it.
    pub fn server_key(&self) -> [u8; 32] {
        self.secure.public_key()
    }

    /// A client that pins the server's real key.
    pub fn add_client(&mut self, cfg: ClientConfig, path: Path) -> usize {
        let addr = self.next_client_address();
        self.add_client_at(addr, cfg, path)
    }

    /// A client at a chosen address, e.g. several behind one IP on different ports.
    pub fn add_client_at(&mut self, addr: SocketAddr, cfg: ClientConfig, path: Path) -> usize {
        self.add_client_at_with_key(addr, cfg, path, Some(self.server_key()))
    }

    /// A client that expects `server_key` (`None`: trusts whatever key the server shows).
    pub fn add_client_with_key(&mut self, cfg: ClientConfig, path: Path, server_key: Option<[u8; 32]>) -> usize {
        self.add_client_at_with_key(self.next_client_address(), cfg, path, server_key)
    }

    fn next_client_address(&self) -> SocketAddr {
        format!("10.0.0.{}:5000", self.clients.len() + 1).parse().expect("literal")
    }

    fn add_client_at_with_key(&mut self, addr: SocketAddr, cfg: ClientConfig, path: Path, server_key: Option<[u8; 32]>) -> usize {
        let i = self.clients.len();
        let session = SecureSession::new(cfg, server_key);
        self.clients.push(SimClient { addr, session, game: MockGame::new(path), connected: true });
        i
    }

    /// Hands one datagram from `from` to the server, through the secure channel, at the current
    /// time, and returns what the server sends (not put on the wire).
    pub fn deliver(&mut self, from: SocketAddr, bytes: &[u8]) -> Out {
        let now = self.now_us;
        let server = &mut self.server;
        self.secure.receive(from, bytes, now, |plain| server.handle(from, plain, now))
    }

    fn lose(&mut self) -> bool {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64 <= self.loss
    }

    fn send(&mut self, from: SocketAddr, to: Option<SocketAddr>, bytes: Vec<u8>) {
        if self.record {
            self.recorded.push(Datagram { from, to, bytes: bytes.clone() });
        }
        if !self.lose() {
            self.wire.push_back(InFlight { at_us: self.now_us + self.latency_us, from, to, bytes });
        }
    }

    /// Advances the virtual clock by `dt_us`, delivering datagrams, ticking the server and
    /// polling every connected client.
    pub fn run_for(&mut self, dt_us: u64) {
        let end = self.now_us + dt_us;
        while self.now_us < end {
            self.now_us = (self.now_us + self.poll_us.min(self.tick_us)).min(end);
            // Deliver everything due.
            let mut due = Vec::new();
            self.wire.retain(|f| {
                if f.at_us <= self.now_us {
                    due.push((f.from, f.to, f.bytes.clone()));
                    false
                } else {
                    true
                }
            });
            for (from, to, bytes) in due {
                match to {
                    None => {
                        let out = self.deliver(from, &bytes);
                        for (to, b) in out {
                            self.send(server_addr(), Some(to), b);
                        }
                    }
                    Some(to) => {
                        let now = self.now_us;
                        if let Some(c) = self.clients.iter_mut().find(|c| c.addr == to && c.connected) {
                            c.session.handle(&bytes, now);
                        }
                    }
                }
            }
            if self.now_us >= self.next_tick_us {
                self.next_tick_us = self.now_us + self.tick_us;
                let out = self.server.tick(self.now_us);
                if let Some(tap) = &mut self.tap {
                    tap.extend(out.iter().cloned());
                }
                let out = self.secure.seal(out);
                self.secure.expire(self.now_us);
                for (to, b) in out {
                    self.send(server_addr(), Some(to), b);
                }
            }
            let now = self.now_us;
            let mut outgoing = Vec::new();
            for c in self.clients.iter_mut().filter(|c| c.connected) {
                c.game.time_s = now as f64 / 1e6;
                for d in c.session.poll(now, &mut c.game) {
                    outgoing.push((c.addr, d));
                }
            }
            for (from, d) in outgoing {
                self.send(from, None, d);
            }
        }
    }

    /// Types a line at the server console; returns what it printed.
    pub fn console(&mut self, line: &str) -> Vec<String> {
        let (out, say) = self.server.console(line, self.now_us);
        for (to, b) in self.secure.seal(out) {
            self.send(server_addr(), Some(to), b);
        }
        say
    }

    /// Cuts a client off without a Bye (a crashed game).
    pub fn crash(&mut self, i: usize) {
        self.clients[i].connected = false;
    }

    /// Sends a client's parting Bye and disconnects it.
    pub fn quit(&mut self, i: usize) {
        if let Some(bye) = self.clients[i].session.bye() {
            let from = self.clients[i].addr;
            self.send(from, None, bye);
        }
        self.clients[i].connected = false;
    }
}
