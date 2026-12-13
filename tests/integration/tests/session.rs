//! End-to-end tests with the real server and real client sessions on a simulated network.
//! These prove the server, protocol and session logic. They prove nothing about the game:
//! the clients run the mock GameApi (see ROADMAP.md Phase 2 for the in-game criteria).

use vicemp_client_core::{ClientConfig, Phase};
use vicemp_game_api::{GameApi, GameHandle};
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::{EntityKind, Message, Owner, Packet, RefuseReason, TransformState, WorldId};

const S: u64 = 1_000_000;

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn two_players(sim: &mut Sim) {
    sim.add_client(ClientConfig::new("Alice"), Path::Circle { center: [0.0, 0.0, 10.0], radius: 20.0, speed: 5.0 });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [30.0, 0.0, 10.0] });
}

fn only_entity(sim: &Sim, client: usize) -> (GameHandle, TransformState) {
    let ents = &sim.clients[client].game.entities;
    assert_eq!(ents.len(), 1, "client {client} game entities: {ents:?}");
    let (h, e) = ents.iter().next().unwrap();
    (*h, e.transform)
}

#[test]
fn two_players_join_and_see_each_other_move() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.run_for(3 * S);
    for c in &sim.clients {
        assert!(matches!(c.session.phase(), Phase::Joined { .. }), "{:?}", c.session.phase());
        assert_eq!(c.session.players.len(), 2);
    }
    assert_eq!(sim.server.player_count(), 2);

    for _ in 0..10 {
        sim.run_for(S / 2);
        let alice_now = sim.clients[0].game.local_player().unwrap().transform;
        let (_, alice_seen_by_bob) = only_entity(&sim, 1);
        // Bob draws Alice 100 ms behind the server clock, plus one-way latency and tick spacing:
        // at 5 m/s that is well under 2 m.
        let err = dist(alice_now.pos, alice_seen_by_bob.pos);
        assert!(err < 2.0, "Alice is {err:.2} m from where Bob sees her");
        let (_, bob_seen_by_alice) = only_entity(&sim, 0);
        assert!(dist(bob_seen_by_alice.pos, [30.0, 0.0, 10.0]) < 0.01);
    }
}

#[test]
fn quitting_removes_the_remote_player() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.run_for(3 * S);
    only_entity(&sim, 1);
    sim.quit(0);
    sim.run_for(S);
    assert!(sim.clients[1].game.entities.is_empty(), "Alice's body is gone from Bob's game");
    assert_eq!(sim.clients[1].session.players.len(), 1);
    assert_eq!(sim.server.player_count(), 1);
}

#[test]
fn crashed_client_times_out() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.run_for(3 * S);
    sim.crash(0);
    sim.run_for(5 * S);
    assert_eq!(sim.server.player_count(), 2, "not before the timeout");
    sim.run_for(6 * S);
    assert_eq!(sim.server.player_count(), 1);
    assert!(sim.clients[1].game.entities.is_empty());
}

#[test]
fn other_protocol_version_is_refused_readably() {
    let mut sim = Sim::new(Sim::test_config());
    let hello = Message::Hello { client_version: [0, 1, 0], name: "Old".into(), game_build: [0; 8], password_proof: [0; 32] };
    let mut bytes = Packet::new(hello).encode().unwrap();
    bytes[4] = 0; // protocol 0
    let out = sim.server.handle("10.9.9.9:1".parse().unwrap(), &bytes, 1);
    assert_eq!(out.len(), 1);
    let (proto, reason, _) = vicemp_protocol::decode_refuse_any_version(&out[0].1).unwrap();
    assert_eq!((proto, reason), (vicemp_protocol::PROTOCOL_VERSION, RefuseReason::ProtocolMismatch as u8));

    // And a client sees a refusal from a server on another protocol as ProtocolMismatch.
    let mut refuse = Packet::new(Message::Refuse { reason: RefuseReason::ProtocolMismatch, text: "x".into() }).encode().unwrap();
    refuse[4] = 9;
    let i = sim.add_client(ClientConfig::new("New"), Path::Stand { at: [0.0; 3] });
    sim.clients[i].session.handle(&refuse, 1);
    assert!(matches!(sim.clients[i].session.phase(), Phase::Refused { reason: RefuseReason::ProtocolMismatch, .. }));
}

#[test]
fn wrong_game_build_and_client_version_are_refused() {
    let mut cfg = Sim::test_config();
    cfg.game.required_build = "b99f876b74d4a77f".into();
    let mut sim = Sim::new(cfg);
    sim.add_client(ClientConfig::new("NoBuild"), Path::Stand { at: [0.0; 3] });
    let mut good = ClientConfig::new("Good");
    good.game_build = vicemp_protocol::parse_build_id("b99f876b74d4a77f").unwrap();
    sim.add_client(good, Path::Stand { at: [0.0; 3] });
    let mut old = ClientConfig::new("Old");
    old.client_version = [9, 0, 0];
    old.game_build = vicemp_protocol::parse_build_id("b99f876b74d4a77f").unwrap();
    sim.add_client(old, Path::Stand { at: [0.0; 3] });
    sim.run_for(2 * S);
    assert!(matches!(sim.clients[0].session.phase(), Phase::Refused { reason: RefuseReason::GameBuildMismatch, .. }));
    assert!(matches!(sim.clients[1].session.phase(), Phase::Joined { .. }));
    assert!(matches!(sim.clients[2].session.phase(), Phase::Refused { reason: RefuseReason::ClientVersion, .. }));
}

#[test]
fn password_full_and_name_rules() {
    let mut cfg = Sim::test_config();
    cfg.server.password = "hunter2".into();
    cfg.server.max_players = 2;
    let mut sim = Sim::new(cfg);
    let with_pw = |name: &str, pw: &str| {
        let mut c = ClientConfig::new(name);
        c.password = pw.into();
        c
    };
    sim.add_client(with_pw("Right", "hunter2"), Path::Stand { at: [0.0; 3] });
    sim.add_client(with_pw("Wrong", "letmein"), Path::Stand { at: [0.0; 3] });
    sim.add_client(with_pw("right", "hunter2"), Path::Stand { at: [0.0; 3] });
    sim.add_client(with_pw("Bad<Name>", "hunter2"), Path::Stand { at: [0.0; 3] });
    sim.run_for(2 * S);
    assert!(matches!(sim.clients[0].session.phase(), Phase::Joined { .. }));
    assert!(matches!(sim.clients[1].session.phase(), Phase::Refused { reason: RefuseReason::BadPassword, .. }));
    assert!(matches!(sim.clients[2].session.phase(), Phase::Refused { reason: RefuseReason::NameTaken, .. }));
    assert!(matches!(sim.clients[3].session.phase(), Phase::Refused { reason: RefuseReason::BadName, .. }));
    sim.add_client(with_pw("Second", "hunter2"), Path::Stand { at: [0.0; 3] });
    sim.add_client(with_pw("Third", "hunter2"), Path::Stand { at: [0.0; 3] });
    sim.run_for(2 * S);
    assert!(matches!(sim.clients[4].session.phase(), Phase::Joined { .. }));
    assert!(matches!(sim.clients[5].session.phase(), Phase::Refused { reason: RefuseReason::ServerFull, .. }));
}

#[test]
fn survives_ten_percent_loss() {
    let mut sim = Sim::new(Sim::test_config());
    sim.loss = 0.10;
    sim.latency_us = 60_000;
    two_players(&mut sim);
    sim.run_for(10 * S);
    for c in &sim.clients {
        assert!(matches!(c.session.phase(), Phase::Joined { .. }));
    }
    let alice_now = sim.clients[0].game.local_player().unwrap().transform;
    let (_, seen) = only_entity(&sim, 1);
    assert!(dist(alice_now.pos, seen.pos) < 3.0);
}

#[test]
fn interest_radius_and_worlds_limit_what_is_replicated() {
    let mut cfg = Sim::test_config();
    cfg.network.interest_radius = 100.0;
    let mut sim = Sim::new(cfg);
    sim.add_client(ClientConfig::new("Near1"), Path::Stand { at: [0.0, 0.0, 0.0] });
    sim.add_client(ClientConfig::new("Near2"), Path::Stand { at: [50.0, 0.0, 0.0] });
    sim.add_client(ClientConfig::new("Far"), Path::Stand { at: [5000.0, 0.0, 0.0] });
    sim.run_for(3 * S);
    assert_eq!(sim.clients[0].game.entities.len(), 1);
    assert_eq!(sim.clients[1].game.entities.len(), 1);
    assert_eq!(sim.clients[2].game.entities.len(), 0, "nobody within 100 m");
    assert_eq!(sim.clients[2].session.players.len(), 3, "but the player list is complete");
}

#[test]
fn server_entities_migrate_to_the_nearest_player_and_follow_its_game() {
    let mut sim = Sim::new(Sim::test_config());
    sim.add_client(ClientConfig::new("Driver"), Path::Stand { at: [0.0, 0.0, 0.0] });
    sim.add_client(ClientConfig::new("Watcher"), Path::Stand { at: [60.0, 0.0, 0.0] });
    sim.run_for(2 * S);
    let now = sim.now_us;
    let car = sim
        .server
        .spawn_entity(EntityKind::Vehicle, 0xabcd, WorldId(0), TransformState { pos: [5.0, 0.0, 0.0], ..Default::default() }, now)
        .unwrap();
    sim.run_for(3 * S);
    assert_eq!(sim.server.registry().get(car).unwrap().owner, Owner::Player(vicemp_protocol::PlayerId(1)), "Driver is nearest");

    // The owner's game moves the car; the server and the watcher follow.
    let driver_car = *sim.clients[0].game.entities.iter().find(|(_, e)| e.model == 0xabcd).unwrap().0;
    sim.clients[0].game.entities.get_mut(&driver_car).unwrap().transform.pos = [20.0, 0.0, 0.0];
    sim.run_for(2 * S);
    assert_eq!(sim.server.registry().get(car).unwrap().state.pos[0], 20.0);
    let watcher_car = sim.clients[1].game.entities.values().find(|e| e.model == 0xabcd).unwrap();
    assert!((watcher_car.transform.pos[0] - 20.0).abs() < 0.01);

    // The owner leaves: the car passes to the watcher.
    sim.quit(0);
    sim.run_for(3 * S);
    assert_eq!(sim.server.registry().get(car).unwrap().owner, Owner::Player(vicemp_protocol::PlayerId(2)));
}

#[test]
fn garbage_never_breaks_the_server() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.run_for(2 * S);
    let mut seed = 7u64;
    let known = sim.clients[0].addr;
    for i in 0..5000u64 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let len = (seed >> 40) as usize % 1400;
        let mut bytes: Vec<u8> = (0..len).map(|j| (seed.rotate_left(j as u32 % 64) >> 7) as u8).collect();
        if i % 2 == 0 && bytes.len() >= 6 {
            bytes[..4].copy_from_slice(b"VMP1");
            bytes[4..6].copy_from_slice(&1u16.to_le_bytes());
        }
        let from = if i % 3 == 0 { known } else { format!("10.1.{}.{}:9", i % 200, i % 250).parse().unwrap() };
        let _ = sim.server.handle(from, &bytes, sim.now_us);
    }
    sim.run_for(2 * S);
    assert_eq!(sim.server.player_count(), 2);
    assert!(sim.server.metrics.malformed > 0);
}

/// Phase 2's 15-minute stability criterion, run here against simulated clients on a lossy
/// network. Passing this is necessary, not sufficient: the real criterion is in-game.
#[test]
fn fifteen_simulated_minutes_stay_stable() {
    let mut sim = Sim::new(Sim::test_config());
    sim.loss = 0.05;
    two_players(&mut sim);
    sim.run_for(15 * 60 * S);
    for c in &sim.clients {
        assert!(matches!(c.session.phase(), Phase::Joined { .. }), "{:?}", c.session.phase());
    }
    assert_eq!(sim.server.player_count(), 2);
    assert_eq!(sim.clients[1].game.entities.len(), 1, "no duplicate or lost bodies");
    let alice_now = sim.clients[0].game.local_player().unwrap().transform;
    let (_, seen) = only_entity(&sim, 1);
    assert!(dist(alice_now.pos, seen.pos) < 3.0);
}
