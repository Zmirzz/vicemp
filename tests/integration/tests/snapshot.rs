//! Snapshot compression (quantised states, deltas from acknowledged baselines): how many bytes
//! an entry takes in a realistic run, and that clients still converge on a lossy network.
//! Network and server results only; nothing here ran in the game.

use vicemp_client_core::{ClientConfig, ClientSession};
use vicemp_game_api_mock::{MockGame, Path};
use vicemp_integration_tests::Sim;
use vicemp_protocol::{EntryBody, Message, Packet, TransformState, UNCOMPRESSED_ENTRY_LEN};

const S: u64 = 1_000_000;
const PLAYERS: usize = 20;

/// Twenty players running circles (6 m/s) around points within 100 m of each other, so each sees
/// the other nineteen.
fn twenty_runners(loss: f64) -> Sim {
    let mut cfg = Sim::test_config();
    cfg.server.max_players = 64;
    let mut sim = Sim::new(cfg);
    sim.loss = loss;
    for i in 0..PLAYERS {
        let a = i as f64;
        let center = [a * 37.0 % 100.0, a * 23.0 % 80.0, 10.0 + a % 3.0];
        sim.add_client(ClientConfig::new(&format!("Runner{i}")), Path::Circle { center, radius: 10.0 + a, speed: 6.0 });
    }
    sim
}

fn angle(a: [f32; 4], b: [f32; 4]) -> f64 {
    let dot: f64 = (0..4).map(|i| a[i] as f64 * b[i] as f64).sum::<f64>().abs().min(1.0);
    2.0 * dot.acos()
}

/// What a client shows for each remote character, against the server's state for it.
fn worst_error(session: &ClientSession, game: &MockGame, sim: &Sim) -> (usize, f64, f64) {
    let (mut n, mut pos, mut rot) = (0, 0.0f64, 0.0f64);
    for (id, remote) in &session.entities {
        let shown: TransformState = game.entities[&remote.handle.expect("spawned in the mock")].transform;
        let truth = sim.server.registry().get(*id).expect("still exists").state;
        let d = (0..3).map(|i| (shown.pos[i] - truth.pos[i]).powi(2)).sum::<f64>().sqrt();
        pos = pos.max(d);
        rot = rot.max(angle(shown.rot, truth.rot));
        n += 1;
    }
    (n, pos, rot)
}

#[test]
fn delta_entries_are_a_fraction_of_full_states() {
    let mut sim = twenty_runners(0.0);
    sim.run_for(5 * S);
    assert_eq!(sim.server.player_count(), PLAYERS);
    sim.tap = Some(Vec::new());
    sim.run_for(10 * S);

    let (mut entries, mut deltas, mut entry_bytes, mut packet_bytes, mut packet_bytes_before) = (0usize, 0, 0, 0, 0);
    for (_, bytes) in sim.tap.take().unwrap() {
        let Ok(Packet { msg: Message::Snapshot { entries: es, .. }, .. }) = Packet::decode(&bytes) else { continue };
        let these: usize = es.iter().map(|e| e.wire_len()).sum();
        entries += es.len();
        deltas += es.iter().filter(|e| matches!(e.body, EntryBody::Delta { .. })).count();
        entry_bytes += these;
        packet_bytes += bytes.len();
        // The same packet with every entry as it was before compression.
        packet_bytes_before += bytes.len() - these + es.len() * UNCOMPRESSED_ENTRY_LEN;
    }
    let per_entry = entry_bytes as f64 / entries as f64;
    let ratio = packet_bytes_before as f64 / packet_bytes as f64;
    println!(
        "{entries} entries, {:.1}% deltas: {per_entry:.1} bytes an entry (was {UNCOMPRESSED_ENTRY_LEN}); \
         snapshot packets {packet_bytes} bytes (were {packet_bytes_before}, {ratio:.2}x)",
        100.0 * deltas as f64 / entries as f64
    );
    // 20 players at the 20 Hz tick, each seeing 19 others, for 10 s: about 76 000 entries.
    assert!(entries > 60_000, "{entries}");
    assert!(deltas * 100 >= entries * 95, "nearly all entries are deltas: {deltas} of {entries}");
    assert!(per_entry * 3.0 <= UNCOMPRESSED_ENTRY_LEN as f64, "{per_entry:.1} bytes an entry");
    assert!(ratio >= 2.5, "snapshot packets shrank {ratio:.2}x");
    for c in &sim.clients {
        let st = c.session.snapshot_stats();
        assert_eq!(st.missing, 0, "{st:?}");
    }
}

#[test]
fn clients_converge_on_a_lossy_network() {
    let mut sim = twenty_runners(0.2);
    sim.latency_us = 60_000;
    sim.run_for(30 * S);
    assert_eq!(sim.server.player_count(), PLAYERS);

    // While running: every client shows every other runner close to where the server has it
    // now (the gap is the 100 ms interpolation delay and lost packets at 6 m/s; measured 0.4 m).
    for c in &sim.clients {
        let (n, pos, _) = worst_error(&c.session, &c.game, &sim);
        println!(
            "{} running: worst {pos:.2} m behind, {:?}",
            c.session.my_entity().map_or(0, |e| e.0),
            c.session.snapshot_stats()
        );
        assert_eq!(n, PLAYERS - 1);
        assert!(pos < 1.5, "{} trails by {pos:.2} m", c.session.my_entity().map_or(0, |e| e.0));
    }

    // Everyone stops where they are; within two seconds every client shows every other one at
    // the server's state, within the quantisation step (0.5 mm a axis, 0.3 degrees).
    let t = sim.now_us as f64 / 1e6;
    for c in sim.clients.iter_mut() {
        let at = c.game.path.at(t);
        c.game.path = Path::Stand { at: at.pos };
    }
    sim.run_for(2 * S);
    for c in &sim.clients {
        let (n, pos, rot) = worst_error(&c.session, &c.game, &sim);
        assert_eq!(n, PLAYERS - 1);
        assert!(pos <= 0.001, "{pos} m off");
        assert!(rot <= 0.3f64.to_radians(), "{} degrees off", rot.to_degrees());
        let st = c.session.snapshot_stats();
        assert_eq!(st.missing, 0, "no delta ever missed its baseline: {st:?}");
        assert!(st.delta > st.full, "{st:?}");
    }
}
