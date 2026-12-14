//! The richer scripting API (exports, JSON, server info, `[config]`, resource events) through the
//! real server, with resources loaded from a folder and simulated clients. Network and server
//! results only: nothing here involves the game.

use std::path::{Path as FsPath, PathBuf};

use vicemp_client_core::{ChatLine, ClientConfig};
use vicemp_game_api_mock::Path;
use vicemp_integration_tests::Sim;
use vicemp_scripting::{Limits, ScriptHost};

const S: u64 = 1_000_000;

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vicemp-script-api-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn resource(dir: &FsPath, name: &str, manifest: &str, source: &str) {
    std::fs::create_dir_all(dir.join(name)).unwrap();
    std::fs::write(dir.join(name).join("resource.toml"), manifest).unwrap();
    std::fs::write(dir.join(name).join("server.lua"), source).unwrap();
}

/// A server named "Script API test" running `names` from `dir`, with Alice and Bob joined.
fn sim_with(dir: &FsPath, names: &[&str]) -> Sim {
    let mut cfg = Sim::test_config();
    cfg.server.name = "Script API test".into();
    let mut sim = Sim::new(cfg);
    let mut host = ScriptHost::new(Limits::default());
    for n in names {
        host.load_dir(dir, n).unwrap();
    }
    sim.server.set_scripts(host, Some(dir.to_path_buf()));
    sim.add_client(ClientConfig::new("Alice"), Path::Stand { at: [0.0, 0.0, 10.0] });
    sim.add_client(ClientConfig::new("Bob"), Path::Stand { at: [5.0, 0.0, 10.0] });
    sim.run_for(3 * S);
    for c in &mut sim.clients {
        c.session.take_chat();
    }
    sim
}

/// What player `i` sees after saying `line` (a `/command`).
fn ask(sim: &mut Sim, i: usize, line: &str) -> Vec<String> {
    assert!(sim.clients[i].session.say(line));
    sim.run_for(S);
    sim.clients[i].session.take_chat().into_iter().map(|ChatLine { text, .. }| text).collect()
}

const BANK: &str = r#"
    local balances = {}
    vicemp.export("balance", function(id)
        return balances[id] or vicemp.config.starting, vicemp.config.currency
    end)
    vicemp.export("pay", function(from, to, amount)
        if type(amount) ~= "number" or amount <= 0 then error("bad amount") end
        balances[from] = (balances[from] or vicemp.config.starting) - amount
        balances[to] = (balances[to] or vicemp.config.starting) + amount
        return { from = balances[from], to = balances[to] }
    end)"#;

const WALLET: &str = r#"
    vicemp.playerCommand("money", function(id)
        local amount, currency = vicemp.call("bank", "balance", id)
        if amount then vicemp.sendMessage(id, amount .. " " .. currency) else vicemp.sendMessage(id, "error: " .. currency) end
    end)
    vicemp.playerCommand("pay", function(id, to, amount)
        local result, err = vicemp.call("bank", "pay", id, tonumber(to), tonumber(amount))
        if result then vicemp.sendMessage(id, vicemp.json.encode(result)) else vicemp.sendMessage(id, "error: " .. err) end
    end)"#;

#[test]
fn one_resource_calls_anothers_exports_with_its_config() {
    let dir = temp_dir("exports");
    resource(&dir, "bank", "[config]\nstarting = 100\ncurrency = \"coins\"\n", BANK);
    resource(&dir, "wallet", "permissions = [\"chat\"]", WALLET);
    let mut sim = sim_with(&dir, &["bank", "wallet"]);

    assert_eq!(ask(&mut sim, 0, "/money"), ["100 coins"], "the bank's [config] sets the start");
    assert_eq!(ask(&mut sim, 0, "/pay 2 30"), [r#"{"from":70,"to":130}"#]);
    assert_eq!(ask(&mut sim, 1, "/money"), ["130 coins"]);
    let bad = ask(&mut sim, 0, "/pay 2 x");
    assert_eq!(bad.len(), 1);
    assert!(bad[0].starts_with("error: bank.pay:") && bad[0].contains("bad amount"), "{bad:?}");
    assert_eq!(ask(&mut sim, 0, "/money"), ["70 coins"], "a failed call changed nothing");

    // Once the bank stops, its exports are gone and the caller is told so.
    assert_eq!(sim.console("stop bank"), ["stopped bank"]);
    assert_eq!(ask(&mut sim, 0, "/money"), ["error: no running resource \"bank\""]);
    // A restarted bank starts from its config again (no state is kept but `vicemp.store`).
    assert_eq!(sim.console("start bank"), ["started bank"]);
    assert_eq!(ask(&mut sim, 0, "/money"), ["100 coins"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn resources_hear_each_other_start_and_stop() {
    let dir = temp_dir("events");
    resource(
        &dir,
        "watcher",
        "permissions = [\"chat\"]",
        r#"vicemp.on("resourceStart", function(name) vicemp.sendMessage(nil, name .. " started; running: " .. table.concat(vicemp.resources(), " ")) end)
           vicemp.on("resourceStop", function(name) vicemp.sendMessage(nil, name .. " stopped") end)"#,
    );
    resource(&dir, "bank", "[config]\nstarting = 1\ncurrency = \"c\"\n", BANK);
    let mut sim = sim_with(&dir, &["watcher"]);

    assert_eq!(sim.console("start bank"), ["started bank"]);
    sim.run_for(S);
    for c in &mut sim.clients {
        assert_eq!(c.session.take_chat(), [ChatLine { from: None, text: "bank started; running: watcher bank".into() }]);
    }
    assert_eq!(sim.console("restart bank"), ["restarted bank"]);
    sim.run_for(S);
    let texts: Vec<String> = sim.clients[1].session.take_chat().into_iter().map(|l| l.text).collect();
    assert_eq!(texts, ["bank stopped", "bank started; running: watcher bank"]);
    assert_eq!(sim.console("stop bank"), ["stopped bank"]);
    sim.run_for(S);
    let texts: Vec<String> = sim.clients[1].session.take_chat().into_iter().map(|l| l.text).collect();
    assert_eq!(texts, ["bank stopped"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn scripts_read_server_info_and_json_stays_within_limits() {
    let dir = temp_dir("info");
    resource(
        &dir,
        "info",
        "permissions = [\"chat\"]",
        r#"vicemp.playerCommand("server", function(id)
               local s = vicemp.server()
               vicemp.sendMessage(id, s.name .. " " .. s.playerCount .. "/" .. s.maxPlayers .. " at " .. s.tickRate .. " Hz, I am " .. vicemp.resource())
           end)
           vicemp.playerCommand("json", function(id, n)
               local text = "[" .. string.rep("[", tonumber(n)) .. string.rep("]", tonumber(n)) .. "]"
               local value, err = vicemp.json.decode(text)
               vicemp.sendMessage(id, value and "ok" or err)
           end)"#,
    );
    let mut sim = sim_with(&dir, &["info"]);
    assert_eq!(ask(&mut sim, 1, "/server"), ["Script API test 2/32 at 20 Hz, I am info"]);
    assert_eq!(ask(&mut sim, 0, "/json 10"), ["ok"]);
    assert_eq!(ask(&mut sim, 0, "/json 40"), ["JSON too large: nested more than 16 deep"]);
    let _ = std::fs::remove_dir_all(dir);
}
