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

#[test]
fn the_console_moves_heals_and_kills_players() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    let (alice, bob) = (vicemp_protocol::PlayerId(1), vicemp_protocol::PlayerId(2));
    assert_eq!(sim.server.position(bob), Some([5.0, 0.0, 10.0]), "player ids are join order");

    let said = sim.console("tp 1 100 -50 20");
    assert_eq!(said, ["moving 1 to 100.0 -50.0 20.0"]);
    sim.run_for(S);
    assert_eq!(sim.clients[0].game.teleported, Some([100.0, -50.0, 20.0]), "Alice's game moved her");
    assert_eq!(sim.server.position(alice), Some([100.0, -50.0, 20.0]), "and she reported the new place");
    assert_eq!(sim.clients[0].session.combat.teleports, 1);

    sim.console("tp 1 2"); // to Bob
    sim.run_for(S);
    assert_eq!(sim.server.position(alice), Some([5.0, 0.0, 10.0]));

    sim.console("health 2 120");
    sim.run_for(S);
    assert_eq!(sim.clients[1].game.vitals.health, 120);
    assert_eq!(sim.server.vitals(bob).map(|v| v.health), Some(120), "Bob's game reported it back");
    sim.console("health 2 9000");
    sim.run_for(S);
    assert_eq!(sim.clients[1].game.vitals.health, 200, "capped at Bob's maximum by his game");
    sim.console("health 2 0");
    sim.run_for(S);
    assert_eq!(sim.clients[1].game.vitals.health, 0);
    assert_eq!(sim.server.metrics.deaths, 1, "a kill from the console is a death like any other");

    for bad in ["tp 9 1 2 3", "tp 1 x 2 3", "tp 1 9", "tp 1 0 0 2000000", "health 2 10001", "health 9 10", "tp 1"] {
        let said = sim.console(bad);
        assert_eq!(said.len(), 1, "{bad}: {said:?}");
        assert!(!said[0].starts_with("moving") && !said[0].starts_with("setting"), "{bad}: {said:?}");
    }
}

#[test]
fn a_script_can_send_everyone_to_a_spawn_point() {
    let mut sim = sim_with(
        "spawn",
        r#"vicemp.command("spawn", function()
               for _, p in ipairs(vicemp.players()) do vicemp.setPosition(p.id, -10, 20 + p.id, 5) end
           end)"#,
    );
    two_players(&mut sim);
    sim.console("spawn");
    sim.run_for(S);
    assert_eq!(sim.clients[0].game.teleported, Some([-10.0, 21.0, 5.0]));
    assert_eq!(sim.clients[1].game.teleported, Some([-10.0, 22.0, 5.0]));
}

#[test]
fn a_game_that_cannot_teleport_says_so_and_carries_on() {
    use vicemp_game_api::Capability;
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.clients[0].game =
        std::mem::replace(&mut sim.clients[0].game, vicemp_game_api_mock::MockGame::new(Path::Stand { at: [0.0; 3] }))
            .without(&[Capability::TeleportLocalPlayer]);
    sim.clients[0].session.take_log();
    sim.console("tp 1 50 50 5");
    sim.run_for(S);
    assert_eq!(sim.clients[0].game.teleported, None);
    let log = sim.clients[0].session.take_log();
    assert!(log.iter().any(|l| l.contains("TeleportLocalPlayer")), "{log:?}");
    assert!(matches!(sim.clients[0].session.phase(), Phase::Joined { .. }));
}

#[test]
fn a_dead_player_that_cannot_be_healed_is_logged_not_stuck() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.console("health 2 0");
    sim.run_for(S);
    sim.clients[1].session.take_log();
    sim.console("health 2 200"); // the mock, like a game we do not know yet, will not revive
    sim.run_for(S);
    let log = sim.clients[1].session.take_log();
    assert!(log.iter().any(|l| l.contains("health change was not applied")), "{log:?}");
    sim.console("tp 2 1 2 3"); // the next order still goes through
    sim.run_for(S);
    assert_eq!(sim.clients[1].game.teleported, Some([1.0, 2.0, 3.0]));
}
