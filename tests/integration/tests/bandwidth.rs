//! Snapshot bandwidth: with a budget too small for every entity every tick, near entities are
//! sent most often and far ones still get through. Network and server results only.

use std::collections::HashMap;

use vicemp_client_core::ClientConfig;
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::{Message, NetId, Packet};

const S: u64 = 1_000_000;

#[test]
fn far_entities_are_not_starved_by_near_ones() {
    let mut cfg = Sim::test_config();
    cfg.server.max_players = 64;
    cfg.network.max_send_bytes_per_second = 2400; // about two full snapshot packets a second
    let mut sim = Sim::new(cfg);
    sim.add_client(ClientConfig::new("Observer"), Path::Stand { at: [0.0, 0.0, 0.0] });
    for i in 0..39 {
        let x = 5.0 + i as f64 * 7.0; // 5 m to 271 m away, all inside the 300 m interest radius
        sim.add_client(ClientConfig::new(&format!("P{i}")), Path::Stand { at: [x, 0.0, 0.0] });
    }
    sim.run_for(3 * S);
    assert_eq!(sim.server.player_count(), 40);

    // Tick the server by hand for 8 seconds and read what it sends the observer.
    let observer = sim.clients[0].addr;
    let mut sent: HashMap<NetId, u32> = HashMap::new();
    let start = sim.now_us;
    for k in 1..=160 {
        let out = sim.server.tick(start + k * 50_000);
        for (to, bytes) in out {
            if to != observer {
                continue;
            }
            if let Ok(Packet { msg: Message::Snapshot { entries, .. }, .. }) = Packet::decode(&bytes) {
                for e in entries {
                    *sent.entry(e.id).or_default() += 1;
                }
            }
        }
    }
    assert_eq!(sent.len(), 39, "every entity in view was sent at least once: {sent:?}");

    // Near entities are sent more often than far ones.
    let by_x = |x: f64| -> u32 {
        let id = sim.server.registry().iter().find(|e| (e.state.pos[0] - x).abs() < 0.5).map(|e| e.id).expect("an entity there");
        sent[&id]
    };
    let (near, far) = (by_x(5.0), by_x(271.0));
    assert!(near > far, "near sent {near} times, far {far}");
    assert!(far >= 2, "far entities keep getting updates: {far}");
}
