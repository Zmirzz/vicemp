//! A long run with players joining, quitting and crashing, chatting and moving on a lossy
//! network, with a script running: the server's tables must end the size the players left make
//! them. Network and server results only; the in-game criterion is separate (ROADMAP Phase 2).

use vicemp_client_core::{ClientConfig, Phase};
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_scripting::{Limits, ScriptHost};

const S: u64 = 1_000_000;

#[test]
fn churn_for_six_simulated_minutes_leaks_nothing() {
    let mut cfg = Sim::test_config();
    cfg.server.max_players = 64;
    let mut sim = Sim::new(cfg);
    sim.loss = 0.05;
    let mut host = ScriptHost::new(Limits::default());
    host.start(
        "counter",
        r#"
        local joins = 0
        vicemp.on("playerJoin", function(id) joins = joins + 1; vicemp.store.set("joins", joins) end)
        vicemp.playerCommand("joins", function(id) vicemp.sendMessage(id, tostring(joins)) end)
        "#,
    )
    .unwrap();
    sim.server.set_scripts(host, None);

    let mut joined = 0;
    let mut add = |sim: &mut Sim, n: usize| {
        for _ in 0..n {
            let a = joined as f64;
            let path = Path::Circle { center: [a * 13.0 % 200.0, a * 7.0 % 150.0, 10.0], radius: 15.0, speed: 6.0 };
            sim.add_client(ClientConfig::new(&format!("Player{joined}")), path);
            joined += 1;
        }
    };
    add(&mut sim, 12);
    sim.run_for(5 * S);
    for minute in 0..6 {
        for step in 0..6 {
            // Every 10 s: someone leaves (quit or crash), someone joins, someone chats.
            let live: Vec<usize> = (0..sim.clients.len()).filter(|i| sim.clients[*i].connected).collect();
            let pick = live[(minute * 6 + step) * 7 % live.len()];
            if step % 2 == 0 {
                sim.quit(pick)
            } else {
                sim.crash(pick)
            }
            add(&mut sim, 1);
            let talker = live[(minute * 6 + step) * 3 % live.len()];
            if sim.clients[talker].connected {
                sim.clients[talker].session.say(if step == 5 { "/joins" } else { "hello" });
            }
            sim.run_for(10 * S);
        }
    }
    // Crashed players time out after 10 s; give the last one time.
    sim.run_for(15 * S);

    let live: Vec<usize> = (0..sim.clients.len()).filter(|i| sim.clients[*i].connected).collect();
    assert_eq!(live.len(), 12);
    for &i in &live {
        assert!(matches!(sim.clients[i].session.phase(), Phase::Joined { .. }), "{i}: {:?}", sim.clients[i].session.phase());
    }
    let sizes = sim.server.sizes();
    assert_eq!(sizes.players, 12, "{sizes:?}");
    assert_eq!(sizes.addresses, 12, "{sizes:?}");
    assert_eq!(sizes.pending, 0, "{sizes:?}");
    assert_eq!(sizes.entities, 12, "one character per player, none left behind: {sizes:?}");
    assert!(sizes.visible <= 12 * 11, "{sizes:?}");
    assert!(sizes.priorities <= sizes.visible, "{sizes:?}");
    assert!(sizes.baselines <= sizes.visible, "snapshot baselines only for entities in view: {sizes:?}");
    assert!(sizes.baselines > 0, "players acknowledge snapshots, so deltas are in use: {sizes:?}");
    for &i in &live {
        let st = sim.clients[i].session.snapshot_stats();
        assert_eq!(st.missing, 0, "client {i}: {st:?}");
    }
    // The secure channel forgets the sessions of players who left: one each for those still here,
    // no handshakes half done.
    assert_eq!(sim.secure.session_counts(), (12, 0));
    assert_eq!(sim.secure.metrics.confirmed, 12 + 36);
    // All players stay within 300 m of each other, so every live game holds exactly the 11
    // others: no ghosts of players who left, none missing.
    for &i in &live {
        let n = sim.clients[i].game.entities.len();
        assert_eq!(n, 11, "client {i} holds {n} remote characters");
    }
    assert_eq!(sim.server.metrics.joins, 12 + 36);
    assert_eq!(sim.server.metrics.leaves, 36);
    assert!(sim.server.metrics.chat_lines > 0);
}
