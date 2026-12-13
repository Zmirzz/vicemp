//! Server scripts driving the real server, with simulated clients. Network and server results only:
//! nothing here involves the game.

use vicemp_client_core::{ClientConfig, Phase};
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_scripting::{Limits, ScriptHost};

const S: u64 = 1_000_000;

fn sim_with(name: &str, source: &str) -> Sim {
    let mut sim = Sim::new(Sim::test_config());
    let mut host = ScriptHost::new(Limits::default());
    host.start(name, source).unwrap();
    sim.server.set_scripts(host, None);
    sim
}

fn two_players(sim: &mut Sim) {
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
}

#[test]
fn a_script_sees_joins_and_sets_the_time_for_everyone() {
    // Every join sets the clock to 06:00 + the number of players: proof the handler ran and read
    // the world, seen by the clients.
    let mut sim = sim_with("dawn", r#"vicemp.on("playerJoin", function(id, name) vicemp.setTime(6, #vicemp.players()) end)"#);
    two_players(&mut sim);
    for c in &sim.clients {
        let (minutes, _) = c.session.world_time().unwrap();
        assert!((6 * 60 + 2..6 * 60 + 5).contains(&minutes), "{minutes}");
    }
}

#[test]
fn a_safe_zone_script_cancels_hits() {
    let mut sim = sim_with(
        "safe-zone",
        r#"vicemp.on("playerHit", function(attacker, victim, amount)
               local v = vicemp.player(victim)
               return v.x > 3   -- Bob, at x 5, can be hurt; Alice, at x 0, cannot
           end)"#,
    );
    two_players(&mut sim);
    let bob_in_alice = *sim.clients[0].game.entities.keys().next().unwrap();
    let alice_in_bob = *sim.clients[1].game.entities.keys().next().unwrap();
    sim.clients[0].game.hurt(bob_in_alice, 30);
    sim.clients[1].game.hurt(alice_in_bob, 30);
    sim.run_for(S);
    assert_eq!(sim.clients[1].game.vitals.health, 170, "Bob is outside the zone");
    assert_eq!(sim.clients[0].game.vitals.health, 200, "Alice is inside it");
    assert_eq!(sim.server.metrics.hits_rejected, 1);
}

#[test]
fn scripts_hear_deaths_and_can_kick() {
    // Whoever kills someone is kicked: the death event names the killer.
    let mut sim = sim_with(
        "no-killing",
        r#"vicemp.on("playerDeath", function(id, killer) if killer then vicemp.kick(killer, "no killing") end end)"#,
    );
    two_players(&mut sim);
    let bob_in_alice = *sim.clients[0].game.entities.keys().next().unwrap();
    sim.clients[0].game.hurt(bob_in_alice, 200);
    sim.run_for(2 * S);
    assert_eq!(sim.clients[1].game.vitals.health, 0);
    assert!(matches!(sim.clients[0].session.phase(), Phase::Disconnected { .. }), "{:?}", sim.clients[0].session.phase());
    assert_eq!(sim.server.player_count(), 1);
}

#[test]
fn console_commands_reach_scripts_and_built_ins() {
    let mut sim = sim_with(
        "admin",
        r#"vicemp.command("storm", function() vicemp.setWeather("THUNDERSTORM") end)
           vicemp.on("playerLeave", function(id, reason) if reason == "kicked" then vicemp.setTime(0, 0) end end)"#,
    );
    two_players(&mut sim);
    assert!(sim.console("storm").is_empty());
    sim.run_for(S);
    for c in &sim.clients {
        assert_eq!(c.session.weather(), Some(0x7C1C_4A13), "THUNDERSTORM's hash");
    }
    let players = sim.console("players");
    assert_eq!(players.len(), 2, "{players:?}");
    assert!(players[0].contains("Alice") && players[0].contains("health 200/200"), "{players:?}");
    assert_eq!(sim.console("kick 2 bye"), ["kicked 2"]);
    sim.run_for(S);
    assert!(matches!(sim.clients[1].session.phase(), Phase::Disconnected { .. }));
    assert_eq!(sim.clients[0].session.world_time().unwrap().0, 0, "the leave handler ran with reason kicked");
    assert_eq!(sim.console("resources"), ["running: admin"]);
    assert_eq!(sim.console("stop admin"), ["stopped admin"]);
    assert!(sim.console("storm")[0].starts_with("commands:"), "a stopped resource's command is gone");
    assert_eq!(sim.console("start admin"), ["no resource folder is set"], "this test loads from source, not a folder");
}

#[test]
fn a_broken_script_does_not_stop_the_server() {
    let mut sim = sim_with(
        "broken",
        r#"vicemp.on("playerJoin", function() error("boom") end)
           vicemp.on("playerHit", function() while true do end end)"#,
    );
    two_players(&mut sim);
    let bob_in_alice = *sim.clients[0].game.entities.keys().next().unwrap();
    sim.clients[0].game.hurt(bob_in_alice, 30);
    sim.run_for(S);
    assert_eq!(sim.server.player_count(), 2);
    assert_eq!(sim.clients[1].game.vitals.health, 170, "a handler that fails does not veto");
}
