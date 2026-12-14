//! The secure channel end to end: the real server behind its real `ServerEndpoint`, real client
//! sessions over it, on the simulated network. Network results only.

use std::net::SocketAddr;

use vicemp_client_core::{ClientConfig, Phase};
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::secure::{INIT_LEN, K_HANDSHAKE_INIT, K_HANDSHAKE_REPLY, K_SEALED, REPLY_LEN, frame_kind};
use vicemp_protocol::{Message, Packet, PlayerId, TransformState, state_flags};

const S: u64 = 1_000_000;

fn alice_and_bob(sim: &mut Sim) {
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [20.0, 0.0, 10.0] });
}

fn joined(sim: &Sim, i: usize) -> bool {
    matches!(sim.clients[i].session.phase(), Phase::Joined { .. })
}

/// The next datagrams client `i` would send, made by its real session but not put on the wire.
fn next_datagrams(sim: &mut Sim, i: usize) -> Vec<Vec<u8>> {
    let now = sim.now_us + 1;
    let c = &mut sim.clients[i];
    c.session.say("a line to make sure something is sent");
    c.session.poll(now, &mut c.game)
}

#[test]
fn everything_but_the_handshake_is_sealed() {
    let mut cfg = Sim::test_config();
    cfg.server.password = "hunter2".into();
    let mut sim = Sim::new(cfg);
    sim.record = true;
    let mut alice = ClientConfig::new("Alice");
    alice.password = "hunter2".into();
    sim.add_client(alice, Path::Stand { at: [0.0; 3] });
    sim.run_for(3 * S);
    assert!(joined(&sim, 0), "{:?}", sim.clients[0].session.phase());
    assert_eq!(sim.secure.metrics.handshakes, 1);
    assert_eq!(sim.secure.metrics.confirmed, 1);
    assert_eq!(sim.clients[0].session.server_key(), Some(sim.server_key()));

    let (mut inits, mut replies, mut sealed) = (0, 0, 0);
    for d in &sim.recorded {
        assert!(Packet::decode(&d.bytes).is_err(), "a plaintext packet went over the wire: {d:?}");
        assert!(!d.bytes.windows(5).any(|w| w == b"Alice"), "the player's name is never in the clear");
        assert!(!d.bytes.windows(7).any(|w| w == b"hunter2"));
        match frame_kind(&d.bytes) {
            Some((_, K_HANDSHAKE_INIT)) => {
                assert_eq!(d.bytes.len(), INIT_LEN);
                inits += 1;
            }
            Some((_, K_HANDSHAKE_REPLY)) => {
                assert_eq!(d.bytes.len(), REPLY_LEN);
                replies += 1;
            }
            Some((_, K_SEALED)) => sealed += 1,
            other => panic!("unexpected frame {other:?}"),
        }
    }
    assert_eq!((inits, replies), (1, 1));
    assert!(sealed > 50, "{sealed}");
}

#[test]
fn trust_on_first_use_reports_the_key_and_a_wrong_pin_is_refused() {
    let mut sim = Sim::new(Sim::test_config());
    let key = sim.server_key();
    sim.add_client_with_key(ClientConfig::new("Newcomer"), Path::Stand { at: [0.0; 3] }, None);
    sim.add_client_with_key(ClientConfig::new("Pinned"), Path::Stand { at: [0.0; 3] }, Some(key));
    let mut wrong = key;
    wrong[0] ^= 1;
    sim.add_client_with_key(ClientConfig::new("Fooled"), Path::Stand { at: [0.0; 3] }, Some(wrong));
    sim.run_for(3 * S);

    assert!(joined(&sim, 0));
    assert_eq!(sim.clients[0].session.server_key(), Some(key), "for the caller to remember");
    assert!(joined(&sim, 1));
    match sim.clients[2].session.phase() {
        Phase::Disconnected { why } => assert!(why.contains("key"), "{why}"),
        other => panic!("a wrong key must refuse the server: {other:?}"),
    }
    assert_eq!(sim.server.player_count(), 2, "the client with the wrong pin sent no Hello");
    let log = sim.clients[2].session.take_log();
    assert!(log.iter().any(|l| l.contains("not the expected")), "{log:?}");
}

#[test]
fn a_tampered_datagram_is_dropped_and_the_original_still_counts_once() {
    let mut sim = Sim::new(Sim::test_config());
    alice_and_bob(&mut sim);
    sim.run_for(3 * S);
    let alice = sim.clients[0].addr;
    let ds = next_datagrams(&mut sim, 0);
    assert!(!ds.is_empty());
    let before = sim.server.metrics.packets_in;
    for d in &ds {
        for i in (0..d.len()).step_by(3) {
            let mut t = d.clone();
            t[i] ^= 0x10;
            assert!(sim.deliver(alice, &t).is_empty());
        }
    }
    assert_eq!(sim.server.metrics.packets_in, before, "nothing tampered reached the server core");
    assert!(sim.secure.metrics.rejected + sim.secure.metrics.malformed > 0);

    // The originals were not spoiled by the forgeries; each is taken once, and a replay is not.
    for d in &ds {
        sim.deliver(alice, d);
    }
    assert_eq!(sim.server.metrics.packets_in, before + ds.len() as u64);
    let replayed = sim.secure.metrics.replayed;
    for d in &ds {
        assert!(sim.deliver(alice, d).is_empty());
    }
    assert_eq!(sim.server.metrics.packets_in, before + ds.len() as u64, "a replay is not taken again");
    assert_eq!(sim.secure.metrics.replayed, replayed + ds.len() as u64);
    sim.run_for(2 * S);
    assert!(joined(&sim, 0) && joined(&sim, 1));
}

#[test]
fn a_recorded_session_replayed_later_does_nothing() {
    let mut sim = Sim::new(Sim::test_config());
    sim.record = true;
    alice_and_bob(&mut sim);
    sim.run_for(3 * S);
    let alice = sim.clients[0].addr;
    let to_server: Vec<Vec<u8>> =
        sim.recorded.iter().filter(|d| d.to.is_none() && d.from == alice).map(|d| d.bytes.clone()).collect();
    sim.record = false;
    let before = sim.server.metrics.packets_in;
    for d in &to_server {
        let _ = sim.deliver(alice, d);
    }
    assert_eq!(sim.server.metrics.packets_in, before, "every replayed datagram was dropped");
    assert_eq!(sim.server.metrics.joins, 2, "no second join from a replayed handshake");
    sim.run_for(2 * S);
    assert!(joined(&sim, 0));
}

#[test]
fn a_spoofed_address_cannot_inject_or_take_over_a_session() {
    let mut sim = Sim::new(Sim::test_config());
    alice_and_bob(&mut sim);
    sim.run_for(3 * S);
    let (alice, bob) = (sim.clients[0].addr, sim.clients[1].addr);
    let attacker: SocketAddr = "198.51.100.7:4444".parse().unwrap();
    let before = sim.server.metrics.packets_in;

    // 1. Alice's own sealed datagram, sent from the attacker's address.
    let ds = next_datagrams(&mut sim, 0);
    for d in &ds {
        assert!(sim.deliver(attacker, d).is_empty());
    }
    // 2. Plaintext packets with Alice's source address and session id, as before encryption: a
    // teleport through a forged state update, a forged Bye, a forged Hello to replace her.
    let session = {
        // The server's session id for Alice is only ever sent sealed; an attacker would guess.
        0xDEAD_BEEF
    };
    let mut forged_state = TransformState { pos: [5000.0, 5000.0, 0.0], ..Default::default() };
    forged_state.flags = state_flags::DEAD;
    let mut p = Packet::new(Message::StateUpdate { client_time_us: 1, entries: vec![(vicemp_protocol::NetId(1), forged_state)] });
    p.header.session = session;
    let hello = Packet::new(Message::Hello {
        client_version: vicemp_client_core::version(),
        name: "Alice".into(),
        game_build: [0; 8],
        password_proof: [0; 32],
    });
    let mut bye = Packet::new(Message::Bye { reason: 1 });
    bye.header.session = session;
    for p in [p, hello, bye] {
        let b = p.encode().unwrap();
        assert!(sim.deliver(alice, &b).is_empty());
        assert!(sim.deliver(bob, &b).is_empty());
    }
    // 3. A new handshake from Alice's address: answered (the server cannot tell), but the reply
    // goes to Alice, so the attacker can never confirm it, and Alice's session is untouched.
    let mut fake = vicemp_secure::ClientChannel::new(None);
    let reply = sim.deliver(alice, &fake.poll(0).unwrap());
    assert_eq!(reply.len(), 1);
    assert_eq!(reply[0].0, alice, "the reply goes to the real address");

    assert_eq!(sim.server.metrics.packets_in, before, "nothing reached the server core");
    sim.run_for(6 * S);
    assert!(joined(&sim, 0) && joined(&sim, 1));
    assert_eq!(sim.server.player_count(), 2);
    assert_eq!(sim.server.metrics.leaves, 0);
    let pos = sim.server.position(PlayerId(1)).unwrap();
    assert!(pos[0].abs() < 1.0, "Alice is where her game put her, not where the forgery said: {pos:?}");
    assert_eq!(sim.secure.session_counts(), (2, 0), "the spoofed handshake expired");
}

#[test]
fn a_restarted_client_on_the_same_address_gets_a_new_session() {
    let mut sim = Sim::new(Sim::test_config());
    alice_and_bob(&mut sim);
    sim.run_for(3 * S);
    // Alice's game restarts and joins again from the same address and port.
    let key = sim.server_key();
    sim.clients[0].session = vicemp_client_core::SecureSession::new(ClientConfig::new("Alice"), Some(key));
    sim.run_for(3 * S);
    assert!(joined(&sim, 0), "{:?}", sim.clients[0].session.phase());
    assert_eq!(sim.server.player_count(), 2);
    assert_eq!(sim.secure.session_counts(), (2, 0));
    assert_eq!(sim.secure.metrics.confirmed, 3);
}

/// A quarter of all datagrams lost both ways: a lost reply is resent from the server's cache, so
/// the client and the server still agree on one set of keys, and everyone joins.
#[test]
fn the_handshake_survives_heavy_loss() {
    let mut sim = Sim::new(Sim::test_config());
    sim.loss = 0.25;
    sim.latency_us = 80_000;
    for i in 0..6 {
        sim.add_client(ClientConfig::new(&format!("P{i}")), Path::Stand { at: [i as f64, 0.0, 0.0] });
    }
    sim.run_for(10 * S);
    for i in 0..6 {
        assert!(joined(&sim, i), "{i}: {:?} {:?}", sim.clients[i].session.phase(), sim.secure.metrics);
    }
    assert_eq!(sim.secure.session_counts(), (6, 0));
    assert_eq!(sim.secure.metrics.handshakes, 6, "resends never made a second set of keys");
}
