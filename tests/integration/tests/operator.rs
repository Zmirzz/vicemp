//! Server operator tools through the real server, with simulated clients: the allowlist, the
//! per-address cap, the message of the day, `status`, `help` and resource commands. Network and
//! server results only: nothing here involves the game. File I/O (the allowlist file, the log
//! file) lives in `main.rs` and is not exercised here.

use std::path::Path as FsPath;

use vicemp_client_core::{ChatLine, ClientConfig, Phase};
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::RefuseReason;
use vicemp_scripting::{Limits, ScriptHost};
use vicemp_server::{CONSOLE_HELP, TickStats};

const S: u64 = 1_000_000;

fn stand() -> Path {
    Path::Stand { at: [0.0, 0.0, 10.0] }
}

fn refused(sim: &Sim, i: usize) -> (RefuseReason, String) {
    match sim.clients[i].session.phase() {
        Phase::Refused { reason, text } => (*reason, text.clone()),
        p => panic!("client {i} was not refused: {p:?}"),
    }
}

fn joined(sim: &Sim, i: usize) -> bool {
    matches!(sim.clients[i].session.phase(), Phase::Joined { .. })
}

#[test]
fn only_allowlisted_names_join_and_the_console_edits_the_list() {
    let mut cfg = Sim::test_config();
    cfg.server.allowlist = "allowlist.toml".into();
    let mut sim = Sim::new(cfg);
    sim.server.set_allowlist(vec!["Alice".into(), "alice".into()]).unwrap();
    assert_eq!(sim.server.allowlist(), ["Alice"], "duplicates ignoring case are dropped");
    assert!(sim.server.set_allowlist(vec!["bad<name>".into()]).is_err(), "invalid names are refused");
    assert_eq!(sim.server.allowlist(), ["Alice"], "a refused list changes nothing");

    let alice = sim.add_client(ClientConfig::new("ALICE"), stand());
    let bob = sim.add_client(ClientConfig::new("Bob"), stand());
    sim.run_for(2 * S);
    assert!(joined(&sim, alice), "names match ignoring case");
    assert_eq!(refused(&sim, bob), (RefuseReason::NotAllowed, "this server only lets in players on its allowlist".into()));
    assert_eq!(sim.server.metrics.refused, 1);

    assert_eq!(sim.console("allow Bob"), ["allowed Bob"]);
    assert_eq!(sim.console("allow bob"), ["bob is already allowed"]);
    assert_eq!(sim.console("allow bad<name>"), ["\"bad<name>\" is not a valid player name"]);
    assert!(sim.server.take_allowlist_changed(), "main.rs is told to write the file");
    assert!(!sim.server.take_allowlist_changed());
    assert_eq!(sim.console("allowlist"), ["allowed (2): Alice, Bob"]);
    let bob2 = sim.add_client(ClientConfig::new("Bob"), stand());
    sim.run_for(2 * S);
    assert!(joined(&sim, bob2));

    assert_eq!(
        sim.console("disallow alice"),
        ["removed alice from the allowlist; they stay joined until they leave or are kicked"]
    );
    assert_eq!(sim.console("disallow alice"), ["alice is not on the allowlist"]);
    assert!(sim.server.take_allowlist_changed());
    assert_eq!(sim.server.player_count(), 2, "disallowing does not kick");
    sim.quit(alice);
    sim.run_for(S);
    let again = sim.add_client(ClientConfig::new("Alice"), stand());
    sim.run_for(2 * S);
    assert_eq!(refused(&sim, again).0, RefuseReason::NotAllowed);

    assert_eq!(sim.console("disallow Bob"), ["removed Bob from the allowlist; they stay joined until they leave or are kicked"]);
    assert_eq!(sim.console("allowlist"), ["the allowlist is on and empty: nobody may join"]);
}

#[test]
fn the_allowlist_is_off_unless_configured() {
    let mut sim = Sim::new(Sim::test_config());
    sim.server.set_allowlist(vec!["Alice".into()]).unwrap();
    let bob = sim.add_client(ClientConfig::new("Bob"), stand());
    sim.run_for(2 * S);
    assert!(joined(&sim, bob), "a list without server.allowlist set lets anyone in");
    assert_eq!(sim.console("allowlist"), ["the allowlist is off; anyone not banned may join"]);
    assert_eq!(sim.console("allow Carol"), ["the allowlist is off; set server.allowlist in server.toml to use it"]);
    assert_eq!(sim.console("disallow Alice"), ["the allowlist is off; set server.allowlist in server.toml to use it"]);
    assert!(!sim.server.take_allowlist_changed());
}

#[test]
fn a_ban_is_checked_before_the_allowlist() {
    let mut cfg = Sim::test_config();
    cfg.server.allowlist = "allowlist.toml".into();
    let mut sim = Sim::new(cfg);
    sim.server.set_allowlist(vec!["Bob".into()]).unwrap();
    sim.server.set_bans(vec![vicemp_server::Ban { name: "Bob".into(), address: None, reason: String::new() }]);
    let bob = sim.add_client(ClientConfig::new("Bob"), stand());
    sim.run_for(2 * S);
    assert_eq!(refused(&sim, bob).0, RefuseReason::Banned);
}

#[test]
fn players_from_one_address_are_capped() {
    let mut cfg = Sim::test_config();
    cfg.network.max_players_per_address = 2;
    let mut sim = Sim::new(cfg);
    let at = |port: u16| format!("10.0.9.1:{port}").parse().unwrap();
    let a = sim.add_client_at(at(5001), ClientConfig::new("A"), stand());
    let b = sim.add_client_at(at(5002), ClientConfig::new("B"), stand());
    sim.run_for(2 * S);
    let c = sim.add_client_at(at(5003), ClientConfig::new("C"), stand());
    let other = sim.add_client_at("10.0.9.2:5001".parse().unwrap(), ClientConfig::new("D"), stand());
    sim.run_for(2 * S);
    assert!(joined(&sim, a) && joined(&sim, b) && joined(&sim, other));
    assert_eq!(refused(&sim, c), (RefuseReason::TooManyFromAddress, "this server allows 2 player(s) from one address".into()));

    // A name already in use is reported as such even from a full address (check order).
    let dup = sim.add_client_at(at(5004), ClientConfig::new("a"), stand());
    sim.run_for(2 * S);
    assert_eq!(refused(&sim, dup).0, RefuseReason::NameTaken);

    sim.quit(a);
    sim.run_for(S);
    let e = sim.add_client_at(at(5005), ClientConfig::new("E"), stand());
    sim.run_for(2 * S);
    assert!(joined(&sim, e), "a slot frees when a player from that address leaves");
    assert_eq!(sim.server.player_count(), 3);
}

#[test]
fn no_cap_per_address_when_zero() {
    let mut cfg = Sim::test_config();
    cfg.network.max_players_per_address = 0;
    let mut sim = Sim::new(cfg);
    for i in 0..6u16 {
        sim.add_client_at(format!("10.0.9.1:{}", 6000 + i).parse().unwrap(), ClientConfig::new(&format!("P{i}")), stand());
    }
    sim.run_for(3 * S);
    assert_eq!(sim.server.player_count(), 6);
}

#[test]
fn the_message_of_the_day_greets_each_joining_player() {
    let mut cfg = Sim::test_config();
    cfg.server.motd = "Welcome to the test server!\n\n   Be nice.   \n".into();
    let mut sim = Sim::new(cfg);
    sim.add_client(ClientConfig::new("Alice"), stand());
    sim.run_for(2 * S);
    let server = |t: &str| ChatLine { from: None, text: t.into() };
    assert_eq!(sim.clients[0].session.take_chat(), [server("Welcome to the test server!"), server("Be nice.")]);
    sim.add_client(ClientConfig::new("Bob"), stand());
    sim.run_for(2 * S);
    assert!(sim.clients[0].session.take_chat().is_empty(), "only the joining player gets it");
    assert_eq!(sim.clients[1].session.take_chat().len(), 2);
}

#[test]
fn status_reports_players_worlds_traffic_and_tick_times() {
    let mut sim = Sim::new(Sim::test_config());
    sim.add_client(ClientConfig::new("Alice"), stand());
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
    let before = sim.console("status");
    assert!(before[0].starts_with("uptime 0h 00m 0"), "{before:?}");
    assert_eq!(before[1], "players 2/32, entities 2, worlds in use 1 (0)");
    assert_eq!(before[2], "no metrics window has finished yet");
    assert_eq!(before[3], "scripting is off");

    sim.console("world 2 5");
    sim.run_for(2 * S);
    let rates = sim.server.end_metrics_window(sim.now_us, TickStats { ticks: 100, mean_us: 120, max_us: 1300 });
    assert!(rates.seconds > 4.0 && rates.packets_in > 0.0 && rates.packets_out > 0.0 && rates.bytes_out > 0.0, "{rates:?}");
    let after = sim.console("status");
    assert_eq!(after[1], "players 2/32, entities 2, worlds in use 2 (0, 5)");
    assert!(after[2].starts_with(&format!("last {:.0} s: in ", rates.seconds)), "{after:?}");
    assert_eq!(after[3], "ticks in that window: 100, mean 0.12 ms, max 1.30 ms (budget 50.00 ms)");

    // The next window counts only its own traffic.
    sim.run_for(S);
    let next = sim.server.end_metrics_window(sim.now_us, TickStats::default());
    assert!((next.seconds - 1.0).abs() < 0.05, "{next:?}");
    sim.run_for(3600 * S);
    assert!(sim.console("status")[0].starts_with("uptime 1h 00m"));
}

#[test]
fn help_and_resource_commands() {
    let mut sim = Sim::new(Sim::test_config());
    assert_eq!(sim.console("help"), [CONSOLE_HELP]);
    assert_eq!(sim.console("status")[1], "players 0/32, entities 0, worlds in use 0");
    assert_eq!(sim.console("no-such-command"), [CONSOLE_HELP]);
    assert!(CONSOLE_HELP.contains("status") && CONSOLE_HELP.contains("allow <name>"));
    assert_eq!(sim.console("resources"), ["scripting is off"]);

    let dir = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../server/resources");
    sim.server.set_scripts(ScriptHost::new(Limits::default()), Some(dir));
    assert_eq!(sim.console("resources"), ["no resources running"]);
    assert_eq!(sim.console("start example"), ["started example"]);
    assert_eq!(sim.console("restart example"), ["restarted example"]);
    assert_eq!(sim.console("resources"), ["running: example"]);
    assert_eq!(sim.console("status")[3], "resources running: 1");
    assert_eq!(sim.console("stop example"), ["stopped example"]);
    assert_eq!(sim.console("resources"), ["no resources running"]);
    assert!(sim.console("restart missing")[0].starts_with("start failed: "));
}
