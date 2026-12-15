//! Server weapon orders (protocol 5 event 17) through the real server, with simulated clients:
//! from scripts (`vicemp.giveWeapon`, permission `weapons`) and the console (`weapon`). Network and
//! server results only: nothing here involves the game.

use vicemp_client_core::ClientConfig;
use vicemp_game_api::Capability;
use vicemp_game_api_mock::{MockGame, Path};
use vicemp_integration_tests::Sim;
use vicemp_scripting::{Limits, ScriptHost};

const S: u64 = 1_000_000;

fn two_players(sim: &mut Sim) {
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
}

#[test]
fn the_console_gives_one_player_a_weapon() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    assert_eq!(sim.console("weapon 2 0x9B877501"), ["giving 2 weapon 0x9B877501 (amount 1)"]);
    assert_eq!(sim.console("weapon 2 0x5595784F 3"), ["giving 2 weapon 0x5595784F (amount 3)"]);
    sim.run_for(S);
    assert_eq!(sim.clients[1].game.weapons, [(0x9B87_7501, 1), (0x5595_784F, 3)], "in order");
    assert!(sim.clients[0].game.weapons.is_empty(), "only Bob");
    assert_eq!(sim.clients[1].session.combat.weapons_given, 2);

    assert_eq!(sim.console("weapon 2 0x9B877501 11"), ["amount 11 is above 10"]);
    assert!(sim.console("weapon 2 pistol")[0].contains("is not a weapon"));
    assert!(sim.console("weapon 2 0")[0].contains("is not a weapon"));
    assert_eq!(sim.console("weapon 9 0x1"), ["no player 9"]);
    sim.run_for(S);
    assert_eq!(sim.clients[1].game.weapons.len(), 2, "refused orders send nothing");
}

#[test]
fn scripts_give_weapons_only_with_the_weapons_permission() {
    let dir = std::env::temp_dir().join(format!("vicemp-weapons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, permissions) in [("armoury", "[\"weapons\", \"chat\"]"), ("thief", "[\"chat\"]")] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("resource.toml"), format!("permissions = {permissions}\n")).unwrap();
        std::fs::write(
            dir.join(name).join("server.lua"),
            format!(
                r#"vicemp.playerCommand("{name}", function(id, weapon, amount)
                       local ok, err = pcall(vicemp.giveWeapon, id, weapon, tonumber(amount))
                       vicemp.sendMessage(id, ok and "given" or tostring(err))
                   end)"#
            ),
        )
        .unwrap();
    }
    let mut sim = Sim::new(Sim::test_config());
    let mut host = ScriptHost::new(Limits::default());
    host.load_dir(&dir, "armoury").unwrap();
    host.load_dir(&dir, "thief").unwrap();
    sim.server.set_scripts(host, Some(dir.clone()));
    two_players(&mut sim);

    let ask = |sim: &mut Sim, line: &str| {
        sim.clients[0].session.take_chat();
        assert!(sim.clients[0].session.say(line));
        sim.run_for(S);
        sim.clients[0].session.take_chat().into_iter().map(|l| l.text).collect::<Vec<_>>()
    };
    assert_eq!(ask(&mut sim, "/armoury 0x9B877501"), ["given"]);
    assert_eq!(ask(&mut sim, "/armoury 1435859023 2"), ["given"], "a decimal hash (0x5595784F)");
    assert_eq!(sim.clients[0].game.weapons, [(0x9B87_7501, 1), (0x5595_784F, 2)]);

    let refused = ask(&mut sim, "/armoury pistol");
    assert!(refused[0].contains("weapon is a hash"), "{refused:?}");
    let refused = ask(&mut sim, "/thief 0x9B877501");
    assert!(refused[0].contains("weapons"), "names the missing permission: {refused:?}");
    // Accepted by the script API, refused by the server: the client gets nothing.
    assert_eq!(ask(&mut sim, "/armoury 0x9B877501 50"), ["given"]);
    assert_eq!(sim.clients[0].game.weapons.len(), 2);
}

#[test]
fn a_game_that_cannot_give_weapons_says_so_once_and_carries_on() {
    let mut sim = Sim::new(Sim::test_config());
    two_players(&mut sim);
    sim.clients[0].game = std::mem::replace(&mut sim.clients[0].game, MockGame::new(Path::Stand { at: [0.0; 3] }))
        .without(&[Capability::GiveWeapon]);
    sim.clients[0].session.take_log();
    sim.console("weapon 1 0x9B877501");
    sim.console("weapon 1 0x5595784F");
    sim.run_for(S);
    let log = sim.clients[0].session.take_log();
    assert_eq!(log.iter().filter(|l| l.contains("cannot give this player weapons")).count(), 1, "{log:?}");
    assert_eq!(sim.clients[0].session.combat.weapons_given, 0);
    assert!(sim.clients[0].session.say("still here"), "the session carries on");
}
