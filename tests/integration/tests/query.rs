//! Server-browser queries (wire spec: Query and Info) against the real server, with simulated
//! clients joined. Network and server results only.

use std::net::SocketAddr;

use vicemp_client_core::ClientConfig;
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::{Message, Packet, QUERY_LEN, ServerInfo, decode_info_any_version};

const S: u64 = 1_000_000;

fn browser() -> SocketAddr {
    "203.0.113.9:50000".parse().unwrap()
}

fn ask(sim: &mut Sim, token: u32) -> Option<(u16, ServerInfo)> {
    let q = Packet::new(Message::Query { token }).encode().unwrap();
    let now = sim.now_us;
    let out = sim.server.handle(browser(), &q, now);
    assert!(out.len() <= 1);
    out.into_iter().next().map(|(to, bytes)| {
        assert_eq!(to, browser());
        assert!(bytes.len() <= q.len(), "an answer is never bigger than the question");
        decode_info_any_version(&bytes).expect("an Info")
    })
}

#[test]
fn a_query_tells_name_players_and_rules_without_joining() {
    let mut cfg = Sim::test_config();
    cfg.server.name = "Ocean Drive".into();
    cfg.server.password = "pw".into();
    let mut sim = Sim::new(cfg);
    let mut cfg = ClientConfig::new("Alice");
    cfg.password = "pw".into();
    sim.add_client(cfg, Path::Stand { at: [0.0; 3] });
    sim.run_for(3 * S);
    let players = sim.server.player_count();
    assert_eq!(players, 1);

    let (proto, info) = ask(&mut sim, 77).unwrap();
    assert_eq!(proto, vicemp_protocol::PROTOCOL_VERSION);
    assert_eq!(info.token, 77);
    assert_eq!(info.name, "Ocean Drive");
    assert!(info.password);
    assert_eq!((info.players, info.max_players), (1, sim.server.config().server.max_players));
    assert_eq!(info.names, ["Alice"]);
    assert_eq!(info.version, vicemp_server::VERSION);
    assert_eq!(sim.server.player_count(), players, "asking joins nobody");
    assert_eq!(sim.server.metrics.queries, 1);
}

#[test]
fn a_query_from_another_protocol_version_is_answered() {
    let mut sim = Sim::new(Sim::test_config());
    let mut q = Packet::new(Message::Query { token: 3 }).encode().unwrap();
    q[4] = 200; // protocol 200
    let now = sim.now_us;
    let out = sim.server.handle(browser(), &q, now);
    let (proto, info) = decode_info_any_version(&out[0].1).unwrap();
    assert_eq!((proto, info.token), (vicemp_protocol::PROTOCOL_VERSION, 3));
}

#[test]
fn queries_are_rate_limited_and_can_be_turned_off() {
    let mut cfg = Sim::test_config();
    cfg.query.per_second = 2;
    let mut sim = Sim::new(cfg);
    let answered = (0..5).filter(|t| ask(&mut sim, *t).is_some()).count();
    assert_eq!(answered, 2);
    sim.run_for(S);
    assert!(ask(&mut sim, 9).is_some(), "the rate refills");

    let mut cfg = Sim::test_config();
    cfg.query.enabled = false;
    let mut sim = Sim::new(cfg);
    assert!(ask(&mut sim, 1).is_none());
}

#[test]
fn player_names_can_be_kept_private_and_long_lists_are_cut() {
    let mut cfg = Sim::test_config();
    cfg.query.player_names = false;
    let mut sim = Sim::new(cfg);
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0; 3] });
    sim.run_for(3 * S);
    let (_, info) = ask(&mut sim, 1).unwrap();
    assert_eq!(info.players, 1);
    assert!(info.names.is_empty());

    let mut sim = Sim::new(Sim::test_config());
    for i in 0..20 {
        sim.add_client(ClientConfig::new(&format!("Player_with_a_long_name_{i:02}")), Path::Stand { at: [i as f64, 0.0, 0.0] });
    }
    sim.run_for(3 * S);
    let (_, info) = ask(&mut sim, 1).unwrap();
    assert_eq!(info.players, 20);
    assert!(!info.names.is_empty() && info.names.len() < 20, "{} names", info.names.len());
}

#[test]
fn a_short_or_dirty_query_gets_nothing() {
    let mut sim = Sim::new(Sim::test_config());
    let q = Packet::new(Message::Query { token: 1 }).encode().unwrap();
    let now = sim.now_us;
    assert!(sim.server.handle(browser(), &q[..QUERY_LEN - 4], now).is_empty());
    let mut dirty = q.clone();
    dirty[100] = 0xFF;
    assert!(sim.server.handle(browser(), &dirty, now).is_empty());
}
