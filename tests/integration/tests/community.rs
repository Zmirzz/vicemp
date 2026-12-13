//! Chat, player commands, bans, worlds and spawn points through the real server, with simulated
//! clients. Network and server results only: nothing here involves the game.

use vicemp_client_core::{ChatLine, ClientConfig, Phase};
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::{PlayerId, RefuseReason};
use vicemp_scripting::{Limits, ScriptHost};

const S: u64 = 1_000_000;

fn two_players(sim: &mut Sim) {
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
}

fn with_script(source: &str) -> Sim {
    let mut sim = Sim::new(Sim::test_config());
    let mut host = ScriptHost::new(Limits::default());
    host.start("test", source).unwrap();
    sim.server.set_scripts(host, None);
    sim
}

fn line(from: Option<&str>, text: &str) -> ChatLine {
    ChatLine { from: from.map(str::to_string), text: text.to_string() }
}

#[test]
fn chat_reaches_everyone_with_the_senders_name() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    assert!(sim.clients[0].session.say("  hello Vice City  "));
    assert!(!sim.clients[0].session.say("   "), "blank lines are not sent");
    sim.run_for(S);
    for c in &mut sim.clients {
        assert_eq!(c.session.take_chat(), [line(Some("Alice"), "hello Vice City")]);
    }
    assert_eq!(sim.server.metrics.chat_lines, 1);
    sim.console("say Restart in 5 minutes");
    sim.run_for(S);
    assert_eq!(sim.clients[1].session.take_chat(), [line(None, "Restart in 5 minutes")]);
}

#[test]
fn chat_is_rate_limited_per_player() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    for i in 0..8 {
        sim.clients[0].session.say(&format!("line {i}"));
    }
    sim.run_for(S);
    let bob: Vec<ChatLine> = sim.clients[1].session.take_chat();
    assert_eq!(bob.len(), 5, "the burst of 5 goes through: {bob:?}");
    let alice = sim.clients[0].session.take_chat();
    assert!(alice.contains(&line(None, "you are sending messages too fast")), "{alice:?}");
}

#[test]
fn slash_commands_go_to_resources_even_with_chat_off() {
    let mut cfg = Sim::test_config();
    cfg.chat.enabled = false;
    let mut sim = Sim::new(cfg);
    let mut host = ScriptHost::new(Limits::default());
    host.start(
        "cmds",
        r#"vicemp.playerCommand("me", function(id, ...) vicemp.sendMessage(nil, vicemp.player(id).name .. " " .. table.concat({...}, " ")) end)"#,
    )
    .unwrap();
    sim.server.set_scripts(host, None);
    two_players(&mut sim);
    sim.clients[0].session.say("/me waves");
    sim.clients[0].session.say("/nope");
    sim.clients[0].session.say("plain chat");
    sim.run_for(S);
    assert_eq!(sim.clients[1].session.take_chat(), [line(None, "Alice waves")], "the plain line is not shown");
    let alice = sim.clients[0].session.take_chat();
    assert_eq!(alice, [line(None, "Alice waves"), line(None, "unknown command /nope"), line(None, "chat is off on this server")]);
}

#[test]
fn a_script_can_filter_chat() {
    let mut sim = with_script(r#"vicemp.on("playerChat", function(id, text) return not text:lower():find("spam") end)"#);
    two_players(&mut sim);
    sim.clients[0].session.say("buy SPAM now");
    sim.clients[0].session.say("hi");
    sim.run_for(S);
    assert_eq!(sim.clients[1].session.take_chat(), [line(Some("Alice"), "hi")]);
}

#[test]
fn a_ban_holds_by_name_and_address_until_lifted() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    assert_eq!(sim.console("ban 2 griefing"), ["banned 2"]);
    sim.run_for(S);
    assert!(matches!(sim.clients[1].session.phase(), Phase::Disconnected { .. }));
    assert!(sim.server.take_bans_changed(), "main.rs is told to write the file");
    assert_eq!(sim.server.bans().len(), 1);
    assert_eq!(sim.console("bans"), ["Bob 10.0.0.2 griefing"]);

    // Same name from another address: refused.
    let again = sim.add_client(ClientConfig::new("bob"), Path::Stand { at: [0.0; 3] });
    sim.run_for(2 * S);
    match sim.clients[again].session.phase() {
        Phase::Refused { reason, text } => {
            assert_eq!(*reason, RefuseReason::Banned);
            assert_eq!(text, "you are banned: griefing");
        }
        p => panic!("{p:?}"),
    }
    assert_eq!(sim.console("unban 10.0.0.2"), ["removed 1 ban(s) on 10.0.0.2"]);
    assert_eq!(sim.console("unban Bob"), ["Bob is not banned"]);
    let back = sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [0.0; 3] });
    sim.run_for(2 * S);
    assert!(matches!(sim.clients[back].session.phase(), Phase::Joined { .. }));
}

#[test]
fn a_script_can_turn_players_away_and_ban() {
    let mut sim = with_script(
        r#"vicemp.on("playerConnecting", function(name) if name == "Mallory" then return "this server is invite-only" end end)
           vicemp.playerCommand("votekick", function(id, target) vicemp.ban(tonumber(target), "voted out") end)"#,
    );
    two_players(&mut sim);
    let m = sim.add_client(ClientConfig::new("Mallory"), Path::Stand { at: [0.0; 3] });
    sim.run_for(2 * S);
    match sim.clients[m].session.phase() {
        Phase::Refused { reason, text } => {
            assert_eq!(*reason, RefuseReason::Refused);
            assert_eq!(text, "this server is invite-only");
        }
        p => panic!("{p:?}"),
    }
    sim.clients[0].session.say("/votekick 2");
    sim.run_for(S);
    assert_eq!(sim.server.player_count(), 1);
    assert_eq!(sim.server.bans()[0].reason, "voted out");
}

#[test]
fn players_in_other_worlds_do_not_see_each_other() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    assert_eq!(sim.clients[0].game.entities.len(), 1, "Alice shows Bob");
    assert_eq!(sim.console("world 2 5"), ["moving 2 to world 5"]);
    sim.run_for(S);
    assert!(sim.clients[0].game.entities.is_empty(), "Bob left Alice's world");
    assert!(sim.clients[1].game.entities.is_empty());
    assert!(sim.console("players").iter().any(|l| l.starts_with("2 Bob") && l.ends_with("world 5")));
    sim.console("world 1 5");
    sim.run_for(S);
    assert_eq!(sim.clients[0].game.entities.len(), 1, "together again");
    // Hits across worlds were already refused (OtherWorld); chat is shared across worlds.
    sim.clients[1].session.say("still hear me?");
    sim.run_for(S);
    assert_eq!(sim.clients[0].session.take_chat().len(), 1);
}

#[test]
fn joining_players_are_sent_to_spawn_points_in_turn() {
    let mut cfg = Sim::test_config();
    cfg.spawn.points = vec![[100.0, 0.0, 5.0], [110.0, 0.0, 5.0]];
    let mut sim = Sim::new(cfg);
    for name in ["A", "B", "C"] {
        sim.add_client(ClientConfig::new(name), Path::Stand { at: [0.0; 3] });
    }
    sim.run_for(3 * S);
    let at: Vec<_> = sim.clients.iter().map(|c| c.game.teleported).collect();
    assert_eq!(at, [Some([100.0, 0.0, 5.0]), Some([110.0, 0.0, 5.0]), Some([100.0, 0.0, 5.0])]);
    assert_eq!(sim.server.position(PlayerId(2)), Some([110.0, 0.0, 5.0]));
}

#[test]
fn a_player_banned_by_a_script_mid_packet_does_not_break_the_server() {
    // The ban comes from the first event of a packet; the same packet then carries a hit.
    let mut sim = with_script(r#"vicemp.playerCommand("leave", function(id) vicemp.ban(id, "asked for it") end)"#);
    two_players(&mut sim);
    let bob_in_alice = *sim.clients[0].game.entities.keys().next().unwrap();
    sim.clients[0].session.say("/leave");
    sim.clients[0].game.hurt(bob_in_alice, 20);
    sim.run_for(2 * S);
    assert_eq!(sim.server.player_count(), 1);
    assert_eq!(sim.clients[1].game.vitals.health, 200, "the banned player's hit did nothing");
}
