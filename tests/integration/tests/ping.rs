//! Player latency and the scoreboard: the server measures each player's round trip from its acks,
//! reports it on the console, to scripts and to every client (event 16). Network and server results
//! only: the clients run the mock game, so nothing here says anything about the game.

use vicemp_client_core::{ClientConfig, ScoreRow};
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::PlayerId;
use vicemp_scripting::{Limits, ScriptHost};

const S: u64 = 1_000_000;

fn two_players(sim: &mut Sim) {
    sim.add_client(ClientConfig::new("Alice"), Path::Circle { center: [0.0, 0.0, 10.0], radius: 20.0, speed: 5.0 });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [30.0, 0.0, 10.0] });
}

/// The server's ping for every player is the link's round trip (twice the one-way latency), plus at
/// most what the simulation's step adds: a datagram is delivered on the first step at or after it
/// is due, once each way.
fn pings_match_latency(latency_us: u64) {
    let mut sim = Sim::new(Sim::test_config());
    sim.latency_us = latency_us;
    two_players(&mut sim);
    sim.run_for(20 * S);
    let step_ms = sim.poll_us.min(sim.tick_us) / 1000;
    let rtt_ms = (2 * latency_us / 1000) as u16;
    for id in [PlayerId(1), PlayerId(2)] {
        let ping = sim.server.ping(id).expect("measured");
        assert!(
            (rtt_ms..=rtt_ms + 2 * step_ms as u16 + 1).contains(&ping),
            "player {}: ping {ping} ms on a {rtt_ms} ms round trip (step {step_ms} ms)",
            id.0
        );
    }
}

#[test]
fn server_pings_are_the_round_trip_at_30_ms() {
    pings_match_latency(30_000);
}

#[test]
fn server_pings_are_the_round_trip_at_120_ms() {
    pings_match_latency(120_000);
}

#[test]
fn pings_follow_a_latency_change() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.run_for(10 * S);
    let before = sim.server.ping(PlayerId(1)).unwrap();
    assert!(before < 100, "{before}");
    sim.latency_us = 150_000;
    sim.run_for(30 * S);
    let after = sim.server.ping(PlayerId(1)).unwrap();
    assert!((280..=340).contains(&after), "smoothed toward 300 ms: {after}");
}

#[test]
fn the_scoreboard_reaches_every_client() {
    let mut sim = Sim::new(Sim::test_config());
    sim.latency_us = 50_000;
    two_players(&mut sim);
    sim.run_for(10 * S);
    let server: Vec<u16> = [1, 2].map(|i| sim.server.ping(PlayerId(i)).unwrap()).to_vec();
    for (i, c) in sim.clients.iter().enumerate() {
        let rows = c.session.scoreboard();
        let names: Vec<(u16, &str, bool)> = rows.iter().map(|r| (r.id.0, r.name.as_str(), r.me)).collect();
        assert_eq!(names, [(1, "Alice", i == 0), (2, "Bob", i == 1)]);
        // The other player's ping is the server's report (sent every 2 s, so up to 2 s old); this
        // client's own comes from its own Ping/Pong clock sync.
        let other: &ScoreRow = &rows[1 - i];
        let reported = other.ping_ms.expect("reported by the server");
        assert!(reported.abs_diff(server[1 - i]) <= 10, "reported {reported}, server now {}", server[1 - i]);
        let own = rows[i].ping_ms.expect("own ping");
        assert_eq!(Some(own as u64), c.session.rtt_us().map(|us| (us + 500) / 1000));
        assert!((100..=140).contains(&own), "own clock-sync round trip {own}");
        assert_eq!(c.session.pings.len(), 2, "the server reports every player, this one included");
    }
}

#[test]
fn players_who_leave_drop_off_the_scoreboard() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.run_for(6 * S);
    assert_eq!(sim.clients[1].session.pings.len(), 2);
    sim.quit(0);
    sim.run_for(3 * S);
    let rows = sim.clients[1].session.scoreboard();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].me);
    assert_eq!(sim.clients[1].session.pings.keys().copied().collect::<Vec<_>>(), [PlayerId(2)]);
}

#[test]
fn ping_lists_can_be_turned_off() {
    let mut cfg = Sim::test_config();
    cfg.network.pings_every_ms = 0;
    let mut sim = Sim::new(cfg);
    two_players(&mut sim);
    sim.run_for(6 * S);
    assert!(sim.server.ping(PlayerId(1)).is_some(), "still measured");
    for c in &sim.clients {
        assert!(c.session.pings.is_empty());
        let rows = c.session.scoreboard();
        assert!(rows.iter().filter(|r| !r.me).all(|r| r.ping_ms.is_none()));
        assert!(rows.iter().filter(|r| r.me).all(|r| r.ping_ms.is_some()), "own ping needs no server report");
    }
}

#[test]
fn the_console_and_scripts_see_pings() {
    let mut sim = Sim::new(Sim::test_config());
    let mut host = ScriptHost::new(Limits::default());
    host.start(
        "pings",
        r#"vicemp.playerCommand("ping", function(id)
               local all = {}
               for _, p in ipairs(vicemp.players()) do all[#all + 1] = p.name .. "=" .. tostring(p.ping) end
               vicemp.sendMessage(id, tostring(vicemp.player(id).ping) .. " " .. table.concat(all, ","))
           end)"#,
    )
    .unwrap();
    sim.server.set_scripts(host, None);
    two_players(&mut sim);
    sim.run_for(5 * S);
    let lines = sim.console("players");
    assert_eq!(lines.len(), 2);
    for (line, id) in lines.iter().zip([1, 2]) {
        let ping = sim.server.ping(PlayerId(id)).unwrap();
        assert!(line.contains(&format!(" ping {ping} ms ")), "{line}");
    }
    sim.clients[0].session.take_chat();
    assert!(sim.clients[0].session.say("/ping"));
    sim.run_for(S / 2);
    let chat = sim.clients[0].session.take_chat();
    assert_eq!(chat.len(), 1, "{chat:?}");
    let words: Vec<&str> = chat[0].text.split(' ').collect();
    let own: u16 = words[0].parse().unwrap_or_else(|_| panic!("a number: {chat:?}"));
    assert!((60..=100).contains(&own), "{own}");
    assert!(words[1].starts_with("Alice=") && words[1].contains(",Bob="), "{chat:?}");
    assert!(!words[1].contains("nil"), "both measured: {chat:?}");
}
