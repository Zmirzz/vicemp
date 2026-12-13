//! Movement checked over time (`[movement]`): jumps faster than `max_speed` are counted and, by
//! the configured action, kept, ignored or kicked; server teleports and respawns are not jumps.
//! Network and server results only: the game's own speeds and teleports are not measured yet.

use vicemp_client_core::ClientConfig;
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::PlayerId;
use vicemp_scripting::{Limits, ScriptHost};
use vicemp_server::MoveAction;

const S: u64 = 1_000_000;
const FAR: [f64; 3] = [4000.0, 0.0, 10.0];

fn two(action: MoveAction) -> Sim {
    let mut cfg = Sim::test_config();
    cfg.movement.action = action;
    let mut sim = Sim::new(cfg);
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
    sim
}

fn alice_at(sim: &Sim) -> [f64; 3] {
    sim.server.position(PlayerId(1)).unwrap()
}

#[test]
fn walking_and_driving_speeds_pass() {
    let mut cfg = Sim::test_config();
    cfg.movement.action = MoveAction::Kick;
    let mut sim = Sim::new(cfg);
    sim.add_client(ClientConfig::new("Runner"), Path::Circle { center: [0.0; 3], radius: 50.0, speed: 8.0 });
    sim.add_client(ClientConfig::new("Driver"), Path::Circle { center: [0.0; 3], radius: 200.0, speed: 60.0 });
    sim.run_for(60 * S);
    assert_eq!(sim.server.player_count(), 2);
    assert_eq!(sim.server.metrics.too_fast, 0);
}

#[test]
fn a_jump_is_logged_and_kept_by_default() {
    let mut sim = two(MoveAction::Log);
    sim.clients[0].game.path = Path::Stand { at: FAR };
    sim.run_for(S);
    assert!(sim.server.metrics.too_fast >= 1);
    assert_eq!(alice_at(&sim), FAR, "log keeps the move");
    assert_eq!(sim.server.player_count(), 2);
}

#[test]
fn ignore_keeps_the_old_position_and_kick_removes_the_player() {
    let mut sim = two(MoveAction::Ignore);
    sim.clients[0].game.path = Path::Stand { at: FAR };
    sim.run_for(S);
    assert!(sim.server.metrics.too_fast >= 1);
    assert_eq!(alice_at(&sim), [0.0, 0.0, 10.0], "others never see the jump");
    assert_eq!(sim.server.player_count(), 2);

    let mut sim = two(MoveAction::Kick);
    sim.clients[0].game.path = Path::Stand { at: FAR };
    sim.run_for(S);
    assert_eq!(sim.server.player_count(), 1);
    assert_eq!(sim.server.metrics.too_fast, 1);
}

#[test]
fn a_server_teleport_is_not_a_jump() {
    let mut sim = two(MoveAction::Kick);
    sim.console("tp 1 4000 0 10");
    sim.run_for(2 * S);
    assert_eq!(sim.server.metrics.too_fast, 0);
    assert_eq!(sim.server.player_count(), 2);
    assert_eq!(alice_at(&sim), FAR);
}

#[test]
fn a_respawn_may_move_the_character_anywhere() {
    let mut sim = two(MoveAction::Kick);
    sim.clients[0].game.vitals.health = 0;
    sim.run_for(S);
    // The game brings Alice back somewhere else (a hospital), as respawns do.
    sim.clients[0].game.vitals.health = 200;
    sim.clients[0].game.path = Path::Stand { at: FAR };
    sim.run_for(2 * S);
    assert_eq!(sim.server.metrics.too_fast, 0);
    assert_eq!(sim.server.player_count(), 2);
}

#[test]
fn scripts_hear_of_jumps_and_can_decide() {
    let mut sim = two(MoveAction::Log);
    let mut host = ScriptHost::new(Limits::default());
    host.start(
        "anticheat",
        r#"vicemp.on("playerTooFast", function(id, metres, seconds)
             if metres > 1000 then vicemp.kick(id, "teleport hack") end
           end)"#,
    )
    .unwrap();
    sim.server.set_scripts(host, None);
    sim.clients[0].game.path = Path::Stand { at: FAR };
    sim.run_for(S);
    assert_eq!(sim.server.player_count(), 1, "the script kicked Alice");
}

#[test]
fn zero_turns_the_check_off() {
    let mut cfg = Sim::test_config();
    cfg.movement.max_speed = 0.0;
    cfg.movement.action = MoveAction::Kick;
    let mut sim = Sim::new(cfg);
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.run_for(3 * S);
    sim.clients[0].game.path = Path::Stand { at: FAR };
    sim.run_for(S);
    assert_eq!(sim.server.metrics.too_fast, 0);
    assert_eq!(sim.server.player_count(), 1);
}
