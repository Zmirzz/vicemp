//! The session experiment (`VICEMP_EXPERIMENT=session`, `vodka-test.cmd -Server host:port`): ROADMAP
//! Phase 2, the first two-client test.
//!
//! [`ShviGame`] is a [`GameApi`] over ScriptHook VI calls made in a script fiber, so
//! `vicemp_client_core::ClientSession` can run in the game: it sends the local player's position and
//! shows other players as peds. What each call does, and why, from the in-game records
//! (COMPATIBILITY.md §5, RESEARCH.md §10):
//!
//! - **Local player**: `PLAYER_PED_ID` + `GET_ENTITY_COORDS` (seen in game). Rotation is not sent:
//!   its units and order are unverified, so the orientation is the identity and velocity is zero.
//! - **Create**: `ped_create` with [`crate::spawn::MODEL_NAME`] for every remote player (the protocol's
//!   32-bit model cannot carry a GTA VI 64-bit model key). "Not ready" is retried by the session; any
//!   other failure turns creation off for the rest of the run, because ScriptHook VI leaves a failed
//!   request pinned and a retry loop would pile them up.
//! - **Move**: `SET_ENTITY_COORDS` with the first flag true, at most every [`MOVE_EVERY_US`] per ped:
//!   two a second is the rate ScriptHook VI ran 90 teleports at without a fault (`docs/TRAINER.md`
//!   §3); with the first flag false it faulted within ten.
//! - **Height**: `GET_ENTITY_COORDS` returns a ped's centre, about 1 m above the base that
//!   `ped_create` and `SET_ENTITY_COORDS` place (ScriptHook VI `docs/TRAINER.md`; ViceMP's spawn-ped
//!   run created the ped 1.00 m above the point asked for). Positions are lowered by
//!   [`CENTRE_ABOVE_BASE`] before they are written.
//! - **Delete**: on an owner tick, `SET_ENTITY_AS_MISSION_ENTITY` then `DELETE_PED` (seen in game).

use std::collections::BTreeMap;

use vicemp_game_api::{
    Capability, CapabilitySet, GameApi, GameError, GameHandle, GameResult, LocalPlayer, Readiness, RemotePlayerSpec,
};
use vicemp_protocol::TransformState;

use crate::spawn::Ref;

/// Minimum time between two moves of the same ped.
pub const MOVE_EVERY_US: u64 = 500_000;
/// How far a ped's reported centre is above the base the game places (metres).
pub const CENTRE_ABOVE_BASE: f32 = 1.0;
/// Ticks to wait for an owner tick before a delete gives up.
pub const OWNER_TICK_TRIES: u32 = 600;
/// A move this small is not written (metres): a ped standing still is left alone.
pub const MOVE_MIN: f32 = 0.05;

/// The ScriptHook VI calls the adapter makes, all in the session's script fiber.
pub trait PedOps {
    fn wait(&mut self, ms: u32);
    fn blocked(&mut self) -> bool;
    fn owner_tick(&mut self) -> bool;
    fn player_pos(&mut self) -> Option<[f32; 3]>;
    /// `Err` holds a ScriptHook VI status code.
    fn ped_create(&mut self, base: [f32; 3], heading: f32) -> Result<Ref, i32>;
    /// `SET_ENTITY_COORDS(ped, base, true, false, false, false, -1.0)`.
    fn set_coords(&mut self, e: Ref, base: [f32; 3]);
    fn coords(&mut self, e: Ref) -> [f32; 3];
    fn exists(&mut self, e: Ref) -> bool;
    fn set_mission_entity(&mut self, e: Ref);
    fn delete_ped(&mut self, e: Ref) -> Ref;
}

struct Ped {
    r: Ref,
    last_move_us: Option<u64>,
    last_base: [f32; 3],
}

/// Counters for the log.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub created: u32,
    pub create_failed: u32,
    pub moves: u32,
    pub deleted: u32,
    pub delete_failed: u32,
}

/// [`GameApi`] over [`PedOps`].
pub struct ShviGame<P: PedOps> {
    pub ops: P,
    now_us: u64,
    next: u64,
    peds: BTreeMap<u64, Ped>,
    creation_off: bool,
    pub counts: Counts,
    log: Vec<String>,
}

const NOT_READY: i32 = -2;

impl<P: PedOps> ShviGame<P> {
    pub fn new(ops: P) -> Self {
        Self { ops, now_us: 0, next: 1, peds: BTreeMap::new(), creation_off: false, counts: Counts::default(), log: Vec::new() }
    }

    /// The session's clock for this poll (moves are rate-limited against it).
    pub fn set_now(&mut self, now_us: u64) {
        self.now_us = now_us;
    }

    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    pub fn peds(&self) -> usize {
        self.peds.len()
    }

    /// Deletes every ped this adapter made (end of the session).
    pub fn delete_all(&mut self) {
        let handles: Vec<u64> = self.peds.keys().copied().collect();
        for h in handles {
            let _ = self.destroy_entity(GameHandle(h));
        }
    }
}

fn base_of(t: &TransformState) -> [f32; 3] {
    [t.pos[0] as f32, t.pos[1] as f32, t.pos[2] as f32 - CENTRE_ABOVE_BASE]
}

fn finite(p: [f32; 3]) -> bool {
    p.iter().all(|v| v.is_finite() && v.abs() < 100_000.0)
}

impl<P: PedOps> GameApi for ShviGame<P> {
    fn capabilities(&self) -> CapabilitySet {
        CapabilitySet::of(&[
            Capability::ReadLocalPlayer,
            Capability::CreateRemotePlayer,
            Capability::WriteTransform,
            Capability::DestroyEntity,
        ])
    }

    fn readiness(&self) -> Readiness {
        Readiness::Unknown
    }

    /// Needs the fiber mutably: the session loop calls [`ShviGame::read_local`] and passes the
    /// result in through [`WithLocal`].
    fn local_player(&self) -> GameResult<LocalPlayer> {
        Err(GameError::NotReady)
    }

    fn create_remote_player(&mut self, spec: &RemotePlayerSpec) -> GameResult<GameHandle> {
        if self.creation_off {
            return Err(GameError::Unsupported(Capability::CreateRemotePlayer));
        }
        if self.ops.blocked() {
            return Err(GameError::NotReady);
        }
        let base = base_of(&spec.transform);
        if !finite(base) {
            return Err(GameError::Failed("position is not finite".into()));
        }
        match self.ops.ped_create(base, 0.0) {
            Ok(r) if r != (0, 0) => {
                let h = self.next;
                self.next += 1;
                self.peds.insert(h, Ped { r, last_move_us: Some(self.now_us), last_base: base });
                self.counts.created += 1;
                self.log.push(format!(
                    "remote player ped created at ({:.1}, {:.1}, {:.1}), reference {:016X}:{:016X}",
                    base[0], base[1], base[2], r.0, r.1
                ));
                Ok(GameHandle(h))
            }
            Err(NOT_READY) => Err(GameError::NotReady),
            other => {
                self.counts.create_failed += 1;
                self.creation_off = true;
                let why = match other {
                    Ok(_) => "a null reference".to_string(),
                    Err(rc) => format!("status {rc} ({})", vicemp_scripthook::status_text(rc)),
                };
                self.log.push(format!("ped_create failed ({why}); creating remote players is off for this run"));
                Err(GameError::Unsupported(Capability::CreateRemotePlayer))
            }
        }
    }

    fn destroy_entity(&mut self, handle: GameHandle) -> GameResult<()> {
        let Some(p) = self.peds.remove(&handle.0) else { return Err(GameError::InvalidHandle) };
        if !self.ops.exists(p.r) {
            self.log.push("remote player ped was already gone".into());
            return Ok(());
        }
        let mut waited = 0;
        while !self.ops.owner_tick() {
            waited += 1;
            if waited >= OWNER_TICK_TRIES {
                self.counts.delete_failed += 1;
                self.log.push(format!("no owner tick in {OWNER_TICK_TRIES} ticks; a remote player ped was left"));
                return Err(GameError::Failed("no owner tick".into()));
            }
            self.ops.wait(0);
        }
        self.ops.set_mission_entity(p.r);
        self.ops.delete_ped(p.r);
        if self.ops.exists(p.r) {
            self.counts.delete_failed += 1;
            self.log.push("DELETE_PED left a remote player ped".into());
            return Err(GameError::Failed("still exists".into()));
        }
        self.counts.deleted += 1;
        self.log.push("remote player ped deleted".into());
        Ok(())
    }

    fn read_transform(&self, handle: GameHandle) -> GameResult<TransformState> {
        if self.peds.contains_key(&handle.0) { Err(GameError::NotReady) } else { Err(GameError::InvalidHandle) }
    }

    fn write_transform(&mut self, handle: GameHandle, t: &TransformState) -> GameResult<()> {
        let now = self.now_us;
        let Some(p) = self.peds.get_mut(&handle.0) else { return Err(GameError::InvalidHandle) };
        if p.last_move_us.is_some_and(|at| now.saturating_sub(at) < MOVE_EVERY_US) {
            return Ok(());
        }
        let base = base_of(t);
        if !finite(base) {
            return Err(GameError::Failed("position is not finite".into()));
        }
        let d =
            ((base[0] - p.last_base[0]).powi(2) + (base[1] - p.last_base[1]).powi(2) + (base[2] - p.last_base[2]).powi(2)).sqrt();
        if d < MOVE_MIN {
            return Ok(());
        }
        let r = p.r;
        p.last_move_us = Some(now);
        p.last_base = base;
        self.ops.set_coords(r, base);
        self.counts.moves += 1;
        Ok(())
    }
}

impl<P: PedOps> ShviGame<P> {
    /// The local player, read through the fiber. `GameApi::local_player` takes `&self`, but a native
    /// call needs the fiber mutably, so the session loop reads it here and hands it in through
    /// [`WithLocal`].
    pub fn read_local(&mut self) -> GameResult<LocalPlayer> {
        if self.ops.blocked() {
            return Err(GameError::NotReady);
        }
        match self.ops.player_pos() {
            Some(p) if finite(p) => Ok(LocalPlayer {
                transform: TransformState { pos: [p[0] as f64, p[1] as f64, p[2] as f64], ..TransformState::default() },
                model: 0,
            }),
            _ => Err(GameError::NotReady),
        }
    }
}

/// The adapter plus the local player read at the start of this poll.
pub struct WithLocal<'a, P: PedOps> {
    pub game: &'a mut ShviGame<P>,
    pub local: GameResult<LocalPlayer>,
}

impl<P: PedOps> GameApi for WithLocal<'_, P> {
    fn capabilities(&self) -> CapabilitySet {
        self.game.capabilities()
    }
    fn local_player(&self) -> GameResult<LocalPlayer> {
        self.local.clone()
    }
    fn create_remote_player(&mut self, spec: &RemotePlayerSpec) -> GameResult<GameHandle> {
        self.game.create_remote_player(spec)
    }
    fn destroy_entity(&mut self, handle: GameHandle) -> GameResult<()> {
        self.game.destroy_entity(handle)
    }
    fn read_transform(&self, handle: GameHandle) -> GameResult<TransformState> {
        self.game.read_transform(handle)
    }
    fn write_transform(&mut self, handle: GameHandle, t: &TransformState) -> GameResult<()> {
        self.game.write_transform(handle, t)
    }
}

// ---- the link between the session fiber and the network thread ------------------------------

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use vicemp_client_core::{ClientConfig, ClientSession};

/// What the fiber hands the network thread: never I/O on the game thread (AGENTS.md rule 9).
pub enum ToNet {
    Send(Vec<u8>),
    Log(String),
}

/// Set by the plugin thread once the socket is open; the fiber starts when it is.
pub struct Link {
    pub to_net: Sender<ToNet>,
    pub from_net: Mutex<Receiver<Vec<u8>>>,
    pub cfg: ClientConfig,
    pub server: SocketAddr,
}

pub static LINK: OnceLock<Link> = OnceLock::new();

/// How often the fiber logs the session's state.
pub const STATUS_EVERY: Duration = Duration::from_secs(10);

/// Resolves `server` and opens a socket for it.
pub fn open(server: &str) -> Result<(SocketAddr, UdpSocket), String> {
    let addr = server
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {server}: {e}"))?
        .next()
        .ok_or_else(|| format!("{server} resolves to no address"))?;
    let bind: SocketAddr =
        if addr.is_ipv4() { "0.0.0.0:0".parse().expect("literal") } else { "[::]:0".parse().expect("literal") };
    let sock = UdpSocket::bind(bind).map_err(|e| format!("cannot open a UDP socket: {e}"))?;
    sock.set_read_timeout(Some(Duration::from_millis(5))).map_err(|e| e.to_string())?;
    Ok((addr, sock))
}

/// The network thread: datagrams from `server` go to `inbound`; what the fiber sends goes out, and
/// its log lines go to `log`. Returns when the fiber's side is gone.
pub fn run_network(
    sock: &UdpSocket,
    server: SocketAddr,
    outbound: &Receiver<ToNet>,
    inbound: &Sender<Vec<u8>>,
    log: &dyn Fn(&str),
) {
    let mut buf = [0u8; 2048];
    loop {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) if from == server => {
                if inbound.send(buf[..n].to_vec()).is_err() {
                    return;
                }
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            // Windows reports an ICMP "port unreachable" from an earlier send this way.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            Err(e) => log(&format!("session: receive failed: {e}")),
        }
        loop {
            match outbound.try_recv() {
                Ok(ToNet::Send(b)) => {
                    let _ = sock.send_to(&b, server);
                }
                Ok(ToNet::Log(l)) => log(&l),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
    }
}

/// One poll of the session, as the fiber runs it every tick.
pub struct Runner<P: PedOps> {
    pub session: ClientSession,
    pub game: ShviGame<P>,
    start: Instant,
    last_status: Instant,
}

impl<P: PedOps> Runner<P> {
    pub fn new(cfg: ClientConfig, ops: P) -> Self {
        let now = Instant::now();
        Self { session: ClientSession::new(cfg), game: ShviGame::new(ops), start: now, last_status: now }
    }

    fn now_us(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }

    /// Feeds what arrived, polls the session against the game, and queues what to send and log.
    pub fn step(&mut self, inbound: &mut dyn FnMut() -> Option<Vec<u8>>, out: &Sender<ToNet>) {
        let now = self.now_us();
        while let Some(b) = inbound() {
            self.session.handle(&b, now);
        }
        self.game.set_now(now);
        let local = self.game.read_local();
        for b in self.session.poll(now, &mut WithLocal { game: &mut self.game, local }) {
            let _ = out.send(ToNet::Send(b));
        }
        for l in self.session.take_log().into_iter().chain(self.game.take_log()) {
            let _ = out.send(ToNet::Log(format!("session: {l}")));
        }
        if self.last_status.elapsed() >= STATUS_EVERY {
            self.last_status = Instant::now();
            let c = self.game.counts;
            let _ = out.send(ToNet::Log(format!(
                "session: {:?}; rtt {} ms; remote peds {} (created {}, create failed {}, moves {}, deleted {}, delete failed {})",
                self.session.phase(),
                self.session.rtt_us().map_or("-".to_string(), |r| format!("{:.0}", r as f64 / 1000.0)),
                self.game.peds(),
                c.created,
                c.create_failed,
                c.moves,
                c.deleted,
                c.delete_failed
            )));
        }
    }

    /// Leaves the server and deletes every remote ped.
    pub fn stop(&mut self, out: &Sender<ToNet>) {
        if let Some(b) = self.session.bye() {
            let _ = out.send(ToNet::Send(b));
        }
        self.game.delete_all();
        for l in self.game.take_log() {
            let _ = out.send(ToNet::Log(format!("session: {l}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        create: Vec<Result<Ref, i32>>,
        alive: Vec<Ref>,
        owner_every: u32,
        ticks: u32,
        pos: Option<[f32; 3]>,
    }

    impl PedOps for Fake {
        fn wait(&mut self, _: u32) {
            self.ticks += 1;
        }
        fn blocked(&mut self) -> bool {
            false
        }
        fn owner_tick(&mut self) -> bool {
            self.owner_every != 0 && self.ticks % self.owner_every == 0
        }
        fn player_pos(&mut self) -> Option<[f32; 3]> {
            self.pos
        }
        fn ped_create(&mut self, base: [f32; 3], _: f32) -> Result<Ref, i32> {
            self.calls.push(format!("create {base:?}"));
            let r = if self.create.is_empty() { Ok((7, 8)) } else { self.create.remove(0) };
            if let Ok(x) = r {
                self.alive.push(x);
            }
            r
        }
        fn set_coords(&mut self, _: Ref, base: [f32; 3]) {
            self.calls.push(format!("move {base:?}"));
        }
        fn coords(&mut self, _: Ref) -> [f32; 3] {
            [0.0; 3]
        }
        fn exists(&mut self, e: Ref) -> bool {
            self.alive.contains(&e)
        }
        fn set_mission_entity(&mut self, _: Ref) {
            let owner = self.owner_tick();
            self.calls.push(format!("mission (owner {owner})"));
        }
        fn delete_ped(&mut self, e: Ref) -> Ref {
            self.calls.push("delete".into());
            self.alive.retain(|x| *x != e);
            (0, 0)
        }
    }

    fn at(x: f64, y: f64, z: f64) -> TransformState {
        TransformState { pos: [x, y, z], ..TransformState::default() }
    }

    fn spec(x: f64) -> RemotePlayerSpec {
        RemotePlayerSpec { model: 0, transform: at(x, 0.0, 5.0), name: String::new() }
    }

    #[test]
    fn creates_at_the_base_and_moves_at_most_twice_a_second() {
        let mut g = ShviGame::new(Fake { owner_every: 3, ..Fake::default() });
        g.set_now(1_000_000);
        let h = g.create_remote_player(&spec(10.0)).unwrap();
        assert_eq!(g.ops.calls, ["create [10.0, 0.0, 4.0]"], "a centre 1 m above the base");
        // Within 0.5 s of the last write nothing moves; after it, one move.
        g.set_now(1_400_000);
        g.write_transform(h, &at(11.0, 0.0, 5.0)).unwrap();
        g.set_now(1_500_000);
        g.write_transform(h, &at(12.0, 0.0, 5.0)).unwrap();
        g.set_now(1_600_000);
        g.write_transform(h, &at(13.0, 0.0, 5.0)).unwrap();
        assert_eq!(g.ops.calls[1..], ["move [12.0, 0.0, 4.0]"]);
        // Standing still: no write even when the time has come.
        g.set_now(2_100_000);
        g.write_transform(h, &at(12.01, 0.0, 5.0)).unwrap();
        assert_eq!(g.counts.moves, 1);
        // Never NaN or absurd positions.
        g.set_now(3_000_000);
        assert!(g.write_transform(h, &at(f64::NAN, 0.0, 0.0)).is_err());
        assert_eq!(g.counts.moves, 1);
    }

    #[test]
    fn deletes_only_on_an_owner_tick() {
        let mut g = ShviGame::new(Fake { owner_every: 4, ticks: 1, ..Fake::default() });
        let h = g.create_remote_player(&spec(0.0)).unwrap();
        g.destroy_entity(h).unwrap();
        assert_eq!(g.ops.calls[1..], ["mission (owner true)", "delete"]);
        assert_eq!(g.counts.deleted, 1);
        assert_eq!(g.destroy_entity(h), Err(GameError::InvalidHandle));

        let mut g = ShviGame::new(Fake { owner_every: 0, ..Fake::default() });
        let h = g.create_remote_player(&spec(0.0)).unwrap();
        assert!(g.destroy_entity(h).is_err());
        assert_eq!(g.ops.calls.len(), 1, "no delete without an owner tick");
        assert_eq!(g.counts.delete_failed, 1);
    }

    #[test]
    fn a_failed_creation_turns_creation_off() {
        let mut g = ShviGame::new(Fake { create: vec![Err(-2), Err(-6)], owner_every: 1, ..Fake::default() });
        assert_eq!(g.create_remote_player(&spec(0.0)), Err(GameError::NotReady), "not ready: the session retries");
        assert_eq!(g.create_remote_player(&spec(0.0)), Err(GameError::Unsupported(Capability::CreateRemotePlayer)));
        assert_eq!(g.create_remote_player(&spec(0.0)), Err(GameError::Unsupported(Capability::CreateRemotePlayer)));
        assert_eq!(g.ops.calls.len(), 2, "no call after the failure");
        assert!(g.take_log().iter().any(|l| l.contains("is off for this run")));
    }

    #[test]
    fn the_local_player_is_its_position_only() {
        let mut g = ShviGame::new(Fake { pos: Some([1.0, 2.0, 3.0]), ..Fake::default() });
        let p = g.read_local().unwrap();
        assert_eq!(p.transform.pos, [1.0, 2.0, 3.0]);
        assert_eq!(p.transform.rot, [0.0, 0.0, 0.0, 1.0]);
        g.ops.pos = None;
        assert_eq!(g.read_local(), Err(GameError::NotReady));
    }

    /// Two clients with fake games through the real server code: each shows the other as a ped
    /// where the other stands, and moves it when the other moves. Network only: this says nothing
    /// about the game (AGENTS.md rule 2).
    #[test]
    fn two_clients_see_each_other_through_the_server() {
        let mut server = vicemp_server::Server::new(vicemp_server::Config::default()).unwrap();
        let addrs: [SocketAddr; 2] = ["127.0.0.1:1001".parse().unwrap(), "127.0.0.1:1002".parse().unwrap()];
        let mut runners: Vec<Runner<Fake>> = [("alpha", [10.0, 0.0, 5.0]), ("bravo", [20.0, 0.0, 5.0])]
            .into_iter()
            .map(|(name, pos)| {
                let mut cfg = ClientConfig::new(name);
                cfg.game_build = vicemp_protocol::parse_build_id("b99f876b74d4a77f").unwrap();
                Runner::new(cfg, Fake { owner_every: 1, pos: Some(pos), ..Fake::default() })
            })
            .collect();
        let channels: Vec<_> = (0..2).map(|_| std::sync::mpsc::channel::<ToNet>()).collect();
        let mut inboxes: Vec<Vec<Vec<u8>>> = vec![Vec::new(), Vec::new()];
        let start = Instant::now();
        let mut logs: Vec<String> = Vec::new();
        while start.elapsed() < Duration::from_millis(3000) {
            let now = start.elapsed().as_micros() as u64;
            if start.elapsed() > Duration::from_millis(1500) {
                runners[1].game.ops.pos = Some([25.0, 0.0, 5.0]); // bravo walks 5 m
            }
            for i in 0..2 {
                let mut inbox = std::mem::take(&mut inboxes[i]).into_iter();
                runners[i].step(&mut || inbox.next(), &channels[i].0);
                while let Ok(m) = channels[i].1.try_recv() {
                    match m {
                        ToNet::Send(b) => {
                            for (to, bytes) in server.handle(addrs[i], &b, now) {
                                if let Some(j) = addrs.iter().position(|a| *a == to) {
                                    inboxes[j].push(bytes);
                                }
                            }
                        }
                        ToNet::Log(l) => logs.push(l),
                    }
                }
            }
            for (to, bytes) in server.tick(now) {
                if let Some(j) = addrs.iter().position(|a| *a == to) {
                    inboxes[j].push(bytes);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let a = &runners[0].game;
        let b = &runners[1].game;
        assert_eq!(a.counts.created, 1, "alpha shows bravo once: {logs:?}");
        assert_eq!(b.counts.created, 1, "bravo shows alpha once: {logs:?}");
        assert_eq!(a.ops.calls[0], "create [20.0, 0.0, 4.0]", "{:?}", a.ops.calls);
        assert_eq!(b.ops.calls[0], "create [10.0, 0.0, 4.0]", "{:?}", b.ops.calls);
        assert!(a.ops.calls.iter().any(|c| c.starts_with("move [2")), "alpha moves bravo: {:?}", a.ops.calls);
        assert!(a.ops.calls.last().unwrap().starts_with("move [25.0"), "and ends where bravo stands: {:?}", a.ops.calls);
        assert_eq!(b.counts.moves, 0, "alpha stood still, so bravo never moved its ped");
    }

    #[test]
    fn delete_all_removes_every_ped() {
        let mut g = ShviGame::new(Fake { owner_every: 1, ..Fake::default() });
        g.create_remote_player(&spec(0.0)).unwrap();
        g.ops.create.push(Ok((9, 9)));
        g.create_remote_player(&spec(1.0)).unwrap();
        g.delete_all();
        assert_eq!(g.peds(), 0);
        assert_eq!(g.counts.deleted, 2);
    }
}
