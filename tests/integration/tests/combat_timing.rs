//! Combat policy over the simulated network, with the real server and mock clients.

use vicemp_client_core::ClientConfig;
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::PlayerId;
use vicemp_scripting::{Limits, ScriptHost};
use vicemp_server::Config;

const SECOND: u64 = 1_000_000;

fn join_players(cfg: Config, names: &[&str]) -> Sim {
    let mut sim = Sim::new(cfg);
    for (index, name) in names.iter().enumerate() {
        sim.add_client(ClientConfig::new(name), Path::Stand { at: [index as f64 * 5.0, 0.0, 0.0] });
    }
    sim.run_for(3 * SECOND);
    assert_eq!(sim.server.player_count(), names.len());
    sim
}

fn report_health(sim: &mut Sim, client: usize, health: u16) {
    sim.clients[client].game.vitals.health = health;
    sim.run_for(150_000);
    assert_eq!(sim.server.vitals(PlayerId(client as u16 + 1)).unwrap().health, health);
}

#[test]
fn health_gain_allowance_refills_and_observations_keep_the_report() {
    let mut cfg = Sim::test_config();
    cfg.combat.max_health_gain_per_second = 10;
    let mut sim = join_players(cfg, &["Alice"]);

    report_health(&mut sim, 0, 100);
    report_health(&mut sim, 0, 108);
    assert_eq!(sim.server.metrics.rapid_health_gains, 0);
    report_health(&mut sim, 0, 116);
    assert_eq!(sim.server.metrics.rapid_health_gains, 1, "consecutive gains share one allowance");
    sim.run_for(SECOND);
    report_health(&mut sim, 0, 126);
    assert_eq!(sim.server.metrics.rapid_health_gains, 1, "the allowance refills");
}

#[test]
fn respawns_and_a_matching_server_health_order_are_exempt() {
    let mut cfg = Sim::test_config();
    cfg.combat.max_health_gain_per_second = 1;
    let mut sim = join_players(cfg, &["Alice"]);

    report_health(&mut sim, 0, 0);
    report_health(&mut sim, 0, 120);
    assert_eq!(sim.console("health 1 200"), ["setting 1's health to 200"]);
    sim.run_for(SECOND);
    assert_eq!(sim.server.vitals(PlayerId(1)).unwrap().health, 200);
    assert_eq!(sim.server.metrics.rapid_health_gains, 0);
    report_health(&mut sim, 0, 120);
    report_health(&mut sim, 0, 200);
    assert_eq!(sim.server.metrics.rapid_health_gains, 1, "an applied order is consumed once");
}

#[test]
fn batched_hits_share_the_attackers_burst_across_targets() {
    let mut cfg = Sim::test_config();
    cfg.combat.max_hits_per_second = 2;
    cfg.combat.hit_burst = 1;
    let mut sim = join_players(cfg, &["Alice", "Bob", "Cara"]);
    let game = &mut sim.clients[0].game;
    let handles: Vec<_> = game.entities.keys().copied().collect();
    assert_eq!(handles.len(), 2);
    for &handle in &handles {
        game.hurt(handle, 10);
    }
    sim.run_for(200_000);
    assert_eq!(sim.server.metrics.hits_forwarded, 1);
    assert_eq!(sim.server.metrics.hits_rejected, 1);
    assert_eq!(sim.server.metrics.hits_rate_limited, 1);
    assert_eq!(sim.clients[1..].iter().map(|c| c.game.vitals.health).sum::<u16>(), 390);

    sim.run_for(500_000);
    sim.clients[0].game.hurt(handles[0], 10);
    sim.run_for(200_000);
    assert_eq!(sim.server.metrics.hits_forwarded, 2, "one hit allowance refilled");
    assert_eq!(sim.server.metrics.hits_rate_limited, 1);
}

#[test]
fn death_credits_a_recent_hit_but_an_expired_hit_or_server_order_does_not() {
    let mut cfg = Sim::test_config();
    cfg.combat.hit_credit_ms = 1000;
    let mut sim = join_players(cfg, &["Alice", "Bob"]);
    let mut host = ScriptHost::new(Limits::default());
    host.start(
        "deaths",
        r#"vicemp.on("playerDeath", function(id, killer)
               vicemp.sendMessage(nil, tostring(killer))
           end)"#,
    )
    .unwrap();
    sim.server.set_scripts(host, None);

    let bob = *sim.clients[0].game.entities.keys().next().unwrap();
    sim.clients[0].game.hurt(bob, 20);
    sim.run_for(200_000);
    assert_eq!(sim.server.metrics.hits_forwarded, 1);
    report_health(&mut sim, 1, 0);
    assert_eq!(sim.clients[0].session.take_chat()[0].text, "1");

    report_health(&mut sim, 1, 200);
    sim.run_for(SECOND);
    let bob = *sim.clients[0].game.entities.keys().next().unwrap();
    sim.clients[0].game.hurt(bob, 20);
    sim.run_for(2 * SECOND);
    assert_eq!(sim.server.metrics.hits_forwarded, 2);
    report_health(&mut sim, 1, 0);
    assert_eq!(sim.clients[0].session.take_chat()[0].text, "nil");

    report_health(&mut sim, 1, 200);
    sim.run_for(SECOND);
    let bob = *sim.clients[0].game.entities.keys().next().unwrap();
    sim.clients[0].game.hurt(bob, 20);
    sim.run_for(200_000);
    assert_eq!(sim.server.metrics.hits_forwarded, 3);
    assert_eq!(sim.console("health 2 0"), ["setting 2's health to 0"]);
    sim.run_for(200_000);
    assert_eq!(sim.server.vitals(PlayerId(2)).unwrap().health, 0);
    assert_eq!(sim.clients[0].session.take_chat()[0].text, "nil");
}
