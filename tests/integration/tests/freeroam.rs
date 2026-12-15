//! The shipped example gamemode (`server/resources/freeroam`) through the real server, loaded from
//! the repository's resource folder, with simulated clients. Network and server results only:
//! nothing here involves the game.

use std::path::PathBuf;

use vicemp_client_core::ClientConfig;
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_protocol::PlayerId;
use vicemp_scripting::{Limits, ScriptHost};

const S: u64 = 1_000_000;

fn resources() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../server/resources")
}

fn store_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vicemp-freeroam-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn host(store: &std::path::Path) -> ScriptHost {
    // The default 50 ms call budget is wall-clock time. Starting freeroam takes about 8 ms in a
    // debug build (4-6 ms in release, most of it creating the Luau state), but with every test of
    // the workspace running at once a start was seen past 50 ms. These tests are about behaviour,
    // not speed, so they give each call more room; the shipped default is unchanged.
    let limits = Limits { call_budget: std::time::Duration::from_millis(500), ..Limits::default() };
    let mut host = ScriptHost::new(limits).with_store(store.to_path_buf());
    host.load_dir(&resources(), "freeroam").expect("freeroam starts");
    host
}

/// Freeroam with Alice (player 1, at 0,0,10) and Bob (player 2, at 5,0,10) joined. Returns the
/// chat each saw while joining.
fn freeroam(tag: &str) -> (Sim, Vec<Vec<String>>) {
    let store = store_dir(tag);
    let mut sim = Sim::new(Sim::test_config());
    sim.server.set_scripts(host(&store), Some(resources()));
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
    let seen = (0..2).map(|i| chat(&mut sim, i)).collect();
    (sim, seen)
}

fn chat(sim: &mut Sim, i: usize) -> Vec<String> {
    sim.clients[i].session.take_chat().into_iter().map(|l| l.text).collect()
}

/// What player `i` sees after typing `line`.
fn ask(sim: &mut Sim, i: usize, line: &str) -> Vec<String> {
    assert!(sim.clients[i].session.say(line));
    sim.run_for(S);
    chat(sim, i)
}

/// Alice's game hurts Bob's character; returns whether the server let the hit through.
fn alice_hits_bob(sim: &mut Sim) -> bool {
    let before = sim.server.metrics.hits_forwarded;
    let bob = *sim.clients[0].game.entities.keys().next().expect("Alice sees Bob");
    sim.clients[0].game.hurt(bob, 10);
    sim.run_for(S / 2);
    sim.server.metrics.hits_forwarded > before
}

#[test]
fn joining_players_are_welcomed_and_announced() {
    let (mut sim, seen) = freeroam("join");
    assert!(seen[0].contains(&"Welcome to freeroam. Type /help for the commands.".to_string()));
    assert!(seen[0].contains(&"Bob joined".to_string()), "Alice heard Bob join: {:?}", seen[0]);
    let help = ask(&mut sim, 1, "/help");
    assert_eq!(help.len(), 6);
    assert!(help[0].starts_with("/go <place>"));
    sim.quit(1);
    sim.run_for(S);
    assert_eq!(chat(&mut sim, 0), ["Bob left (quit)"]);
}

#[test]
fn places_added_at_the_console_are_kept_across_restarts() {
    let store = store_dir("places");
    let mut sim = Sim::new(Sim::test_config());
    sim.server.set_scripts(host(&store), Some(resources()));
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
    chat(&mut sim, 1);

    assert_eq!(ask(&mut sim, 1, "/places"), ["No places yet (the server operator adds them)"]);
    assert_eq!(ask(&mut sim, 1, "/go pier"), ["No place called pier (see /places)"]);
    sim.console("loc add Pier 1"); // where Alice stands
    sim.run_for(S / 2);
    assert_eq!(ask(&mut sim, 1, "/places"), ["Places: pier"]);
    assert_eq!(ask(&mut sim, 1, "/go PIER"), ["Welcome to pier"]);
    assert_eq!(sim.clients[1].game.teleported, Some([0.0, 0.0, 10.0]));

    // A new server on the same store: the place is still there.
    sim.server.scripts().unwrap().save_all();
    let mut again = Sim::new(Sim::test_config());
    again.server.set_scripts(host(&store), Some(resources()));
    again.add_client(ClientConfig::new("Carol"), Path::Stand { at: [0.0; 3] });
    again.run_for(3 * S);
    chat(&mut again, 0);
    assert_eq!(ask(&mut again, 0, "/places"), ["Places: pier"]);
}

#[test]
fn goto_moves_beside_a_player_and_teleports_have_a_cooldown() {
    let (mut sim, _) = freeroam("goto");
    assert_eq!(ask(&mut sim, 1, "/goto al"), ["Teleported to Alice"]);
    assert_eq!(sim.clients[1].game.teleported, Some([2.0, 0.0, 10.0]));
    assert_eq!(chat(&mut sim, 0), ["Bob teleported to you"]);
    // Within the cooldown (3 s by default; the next command reaches the server well within it).
    assert_eq!(ask(&mut sim, 1, "/goto 1"), ["Wait 3 s before teleporting again"]);
    assert_eq!(ask(&mut sim, 1, "/goto nobody"), ["nobody called nobody"]);
    assert_eq!(ask(&mut sim, 1, "/goto 2"), ["That is you"]);
    assert_eq!(ask(&mut sim, 1, "/goto 1"), ["Teleported to Alice"]);
}

#[test]
fn savepos_and_loadpos_bring_a_player_back() {
    let (mut sim, _) = freeroam("savepos");
    assert_eq!(ask(&mut sim, 0, "/loadpos"), ["Nothing saved yet: /savepos first"]);
    assert_eq!(ask(&mut sim, 0, "/savepos"), ["Saved 0.0, 0.0, 10.0: /loadpos to come back"]);
    assert_eq!(ask(&mut sim, 0, "/loadpos"), ["Back at your saved spot"]);
    assert_eq!(sim.clients[0].game.teleported, Some([0.0, 0.0, 10.0]));
}

#[test]
fn spawn_protection_passive_mode_and_the_combat_lock() {
    let (mut sim, _) = freeroam("combat");
    assert!(!alice_hits_bob(&mut sim), "Bob is protected for 10 s after joining");
    sim.run_for(8 * S);
    assert!(alice_hits_bob(&mut sim), "protection is over");

    // Both are in a fight now: no escaping by command.
    assert_eq!(ask(&mut sim, 1, "/goto 1"), ["You are in a fight: wait a few seconds"]);
    assert_eq!(ask(&mut sim, 1, "/passive"), ["You are in a fight: wait a few seconds"]);
    assert_eq!(ask(&mut sim, 0, "/heal"), ["You are in a fight: wait a few seconds"]);

    sim.run_for(10 * S);
    assert_eq!(ask(&mut sim, 1, "/passive"), ["Passive: nobody can hurt you, and you cannot hurt anyone"]);
    assert!(!alice_hits_bob(&mut sim), "Bob is passive");
    assert!(sim.server.metrics.hits_rejected >= 2);
    assert_eq!(ask(&mut sim, 1, "/passive"), ["Passive off: you can fight again"]);
    assert!(alice_hits_bob(&mut sim));
}

#[test]
fn heal_and_kill_set_the_players_health() {
    let (mut sim, _) = freeroam("health");
    sim.run_for(8 * S);
    assert!(alice_hits_bob(&mut sim));
    sim.run_for(11 * S); // past the combat lock
    let hurt = sim.server.vitals(PlayerId(2)).unwrap();
    assert!(hurt.health < hurt.max, "Bob was hurt: {hurt:?}");
    assert_eq!(ask(&mut sim, 1, "/heal"), ["Healed"]);
    assert_eq!(sim.server.vitals(PlayerId(2)).unwrap().health, hurt.max);

    ask(&mut sim, 1, "/kill");
    assert_eq!(sim.server.vitals(PlayerId(2)).unwrap().health, 0);
    assert!(chat(&mut sim, 0).contains(&"Bob died".to_string()));
    assert_eq!(ask(&mut sim, 1, "/heal"), ["You are dead"]);
}

#[test]
fn solo_puts_a_player_in_a_world_of_their_own() {
    let (mut sim, _) = freeroam("solo");
    assert_eq!(sim.clients[0].game.entities.len(), 1, "Alice sees Bob");
    assert_eq!(ask(&mut sim, 1, "/solo"), ["You are alone in your own world. /solo again to come back"]);
    assert!(sim.clients[0].game.entities.is_empty(), "Bob left Alice's world");
    assert_eq!(ask(&mut sim, 0, "/goto bob"), ["Bob is in another world"]);
    assert_eq!(ask(&mut sim, 1, "/pos"), ["5.0, 0.0, 10.0 in world 1002"]);
    assert_eq!(ask(&mut sim, 1, "/solo"), ["Back in the shared world"]);
    assert_eq!(sim.clients[0].game.entities.len(), 1, "together again");
}

#[test]
fn players_change_the_time_and_weather_with_a_shared_cooldown() {
    let (mut sim, _) = freeroam("time");
    assert_eq!(ask(&mut sim, 0, "/time 25"), ["Usage: /time <hour 0-23> [minute 0-59]"]);
    assert_eq!(ask(&mut sim, 0, "/time 21 30"), ["Alice set the time to 21:30"]);
    assert_eq!(chat(&mut sim, 1), ["Alice set the time to 21:30"]);
    let minutes = sim.clients[1].game.world_time.expect("Bob's game got the time");
    assert!((21 * 60 + 30..21 * 60 + 32).contains(&minutes), "{minutes}");

    let refused = ask(&mut sim, 1, "/weather rain");
    assert_eq!(refused.len(), 1);
    assert!(refused[0].starts_with("Wait "), "{refused:?}");
    assert_eq!(ask(&mut sim, 1, "/weather 0x1234"), ["Usage: /weather <name>, e.g. SUNNY, RAIN, FOG"]);
    sim.run_for(30 * S);
    assert_eq!(ask(&mut sim, 1, "/weather rain"), ["Bob set the weather to RAIN"]);
    assert!(sim.clients[0].game.weather.is_some());
}

#[test]
fn players_take_weapons_by_number_with_a_cooldown() {
    let (mut sim, _) = freeroam("weapons");
    let list = ask(&mut sim, 0, "/weapons");
    assert!(list[0].starts_with("Weapons: 1 2 3 4 5"), "{list:?}");
    assert!(list.iter().all(|l| l.len() <= 200));
    assert!(list.concat().contains(" 46"), "all 46 listed: {list:?}");

    assert_eq!(ask(&mut sim, 0, "/weapon 5"), ["Weapon 5 (0x9B877501) on its way"]);
    assert_eq!(sim.clients[0].game.weapons, [(0x9B87_7501, 1)]);
    assert_eq!(ask(&mut sim, 0, "/weapon 1 3"), ["Wait 1 s"]);
    sim.run_for(S);
    assert_eq!(ask(&mut sim, 0, "/weapon 1 3"), ["Weapon 1 (0x5595784F) on its way"]);
    assert_eq!(sim.clients[0].game.weapons, [(0x9B87_7501, 1), (0x5595_784F, 3)]);

    assert_eq!(ask(&mut sim, 0, "/weapon 47"), ["No weapon 47 (see /weapons)"]);
    assert_eq!(ask(&mut sim, 0, "/weapon pistol"), ["No weapon pistol (see /weapons)"], "no names are shipped");
    assert_eq!(ask(&mut sim, 0, "/weapon 2 11"), ["The amount is 1 to 10"]);
    assert_eq!(ask(&mut sim, 0, "/weapon"), ["Usage: /weapon <number or name> [amount 1-10] (see /weapons)"]);
    assert!(sim.clients[1].game.weapons.is_empty(), "only the player who asked");
}

#[test]
fn the_console_weapon_test_gives_every_listed_weapon_in_turn() {
    let (mut sim, _) = freeroam("weapon-test");
    sim.console("weapons test 2");
    sim.run_for(6 * S + S / 2);
    assert_eq!(sim.clients[1].game.weapons, [(0x5595_784F, 1)], "the first after 6 s");
    sim.run_for(45 * 6 * S);
    let given: Vec<u32> = sim.clients[1].game.weapons.iter().map(|w| w.0).collect();
    assert_eq!(given.len(), 46, "every listed weapon once");
    assert_eq!(given[4], 0x9B87_7501);
    assert_eq!(*given.last().unwrap(), 0xF2FB_85F4, "in list order");
    sim.run_for(12 * S);
    assert_eq!(sim.clients[1].game.weapons.len(), 46, "and then it stops");
    assert!(sim.clients[0].game.weapons.is_empty(), "only the player under test");

    // Stopped at the console, and by the player leaving.
    sim.console("weapons test 1");
    sim.run_for(13 * S);
    sim.console("weapons stop");
    sim.run_for(12 * S);
    assert_eq!(sim.clients[0].game.weapons.len(), 2);
    sim.console("weapons test 2");
    sim.quit(1);
    sim.run_for(12 * S);
    assert_eq!(sim.server.player_count(), 1, "the test ended with the player; the server carries on");
}

#[test]
fn private_messages_and_the_player_list() {
    let (mut sim, _) = freeroam("pm");
    assert_eq!(ask(&mut sim, 0, "/pm bob see you at the pier"), ["(pm to Bob) see you at the pier"]);
    assert_eq!(chat(&mut sim, 1), ["(pm from Alice) see you at the pier"]);
    assert_eq!(ask(&mut sim, 0, "/pm bob"), ["Usage: /pm <player> <text>"]);
    let list = ask(&mut sim, 0, "/players");
    assert_eq!(list.len(), 1);
    assert!(list[0].starts_with("2 online: 1 Alice"), "{list:?}");
}

#[test]
fn other_resources_can_read_freeroam_through_its_exports() {
    let store = store_dir("exports");
    let mut host = host(&store);
    host.start(
        "race",
        r#"vicemp.playerCommand("race", function(id)
               local passive = vicemp.call("freeroam", "isPassive", id)
               vicemp.sendMessage(id, passive and "no racing while passive" or "go!")
           end)
           vicemp.on("freeroam:teleported", function(id, why) vicemp.sendMessage(id, "teleported: " .. why) end)"#,
    )
    .unwrap();
    let mut sim = Sim::new(Sim::test_config());
    sim.server.set_scripts(host, Some(resources()));
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
    chat(&mut sim, 0);
    assert_eq!(ask(&mut sim, 0, "/race"), ["go!"]);
    ask(&mut sim, 0, "/passive");
    assert_eq!(ask(&mut sim, 0, "/race"), ["no racing while passive"]);
    let lines = ask(&mut sim, 0, "/goto bob");
    assert!(lines.contains(&"teleported: player".to_string()), "{lines:?}");
}
