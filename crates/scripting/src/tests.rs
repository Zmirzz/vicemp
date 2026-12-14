use super::*;
use std::path::{Path, PathBuf};

fn host() -> ScriptHost {
    ScriptHost::new(Limits { memory_bytes: 8 << 20, call_budget: Duration::from_millis(200) })
}

fn alice() -> PlayerView {
    PlayerView { id: 1, name: "Alice".into(), pos: [1.0, 2.0, 3.0], health: Some((150, 200)), world: 0, ping: Some(48) }
}

#[test]
fn events_reach_handlers_and_scripts_read_the_world() {
    let mut h = host();
    h.start(
        "greeter",
        r#"
        vicemp.on("playerJoin", function(id, name)
            local p = vicemp.player(id)
            vicemp.log("welcome", name, p.health, p.maxHealth, p.ping, #vicemp.players())
        end)
        vicemp.on("playerDeath", function(id, killer) print("death", id, killer) end)
        "#,
    )
    .unwrap();
    h.set_players([alice()]);
    h.player_joined(1, "Alice");
    h.player_died(1, None);
    h.player_died(1, Some(2));
    assert_eq!(h.take_log(), ["[greeter] welcome Alice 150 200 48 1", "[greeter] death 1 nil", "[greeter] death 1 2"]);
}

#[test]
fn a_hit_stands_unless_a_handler_returns_false() {
    let mut h = host();
    h.start("open", r#"vicemp.on("playerHit", function() end)"#).unwrap();
    assert!(h.allow_hit(1, 2, 30));
    h.start("safe-zone", r#"vicemp.on("playerHit", function(a, v, amount) return amount < 50 end)"#).unwrap();
    assert!(h.allow_hit(1, 2, 30));
    assert!(!h.allow_hit(1, 2, 80));
}

#[test]
fn teleport_and_health_actions() {
    let mut h = host();
    h.start(
        "admin",
        r#"
        vicemp.command("tp", function(id, x, y, z) vicemp.setPosition(tonumber(id), tonumber(x), tonumber(y), tonumber(z)) end)
        vicemp.command("slay", function(id) vicemp.setHealth(tonumber(id), 0) end)
        vicemp.command("nan", function() vicemp.setPosition(1, 0/0, 0, 0) end)
        vicemp.command("huge", function() vicemp.setHealth(1, 70000) end)
        "#,
    )
    .unwrap();
    let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(h.command("tp", &words(&["2", "10.5", "-20", "30"])));
    assert!(h.command("slay", &words(&["2"])));
    assert!(h.command("nan", &[]));
    assert!(h.command("huge", &[]));
    assert_eq!(h.take_actions(), [Action::Teleport { id: 2, pos: [10.5, -20.0, 30.0] }, Action::SetHealth { id: 2, health: 0 }]);
    let log = h.take_log();
    assert_eq!(log.len(), 2, "both bad calls are script errors: {log:?}");
    assert!(log[0].contains("finite"), "{log:?}");
}

#[test]
fn actions_are_queued_and_checked() {
    let mut h = host();
    h.start(
        "admin",
        r#"
        vicemp.command("night", function() vicemp.setTime(22, 30) vicemp.setWeather("THUNDERSTORM") end)
        vicemp.command("kick", function(id, ...) vicemp.kick(tonumber(id), table.concat({...}, " ")) end)
        vicemp.command("bad", function() vicemp.setTime(25) end)
        "#,
    )
    .unwrap();
    assert!(h.command("night", &[]));
    assert!(h.command("kick", &["3".into(), "too".into(), "fast".into()]));
    assert!(!h.command("nope", &[]));
    assert!(h.command("bad", &[]));
    assert_eq!(
        h.take_actions(),
        [
            Action::SetTime { minutes: 22 * 60 + 30 },
            Action::SetWeather { weather: "THUNDERSTORM".into() },
            Action::Kick { id: 3, reason: "too fast".into() },
        ]
    );
    let log = h.take_log();
    assert!(log[0].starts_with("[admin] error in command bad:") && log[0].contains("setTime"), "{log:?}");
}

#[test]
fn timers_run_on_time_and_can_be_cleared() {
    let mut h = host();
    h.start(
        "clock",
        r#"
        vicemp.setTimeout(100, function() print("once") end)
        local every = vicemp.setInterval(50, function() print("tick") end)
        vicemp.setTimeout(160, function() vicemp.clearTimer(every) end)
        "#,
    )
    .unwrap();
    for ms in [40, 60, 110, 170, 300] {
        h.tick(ms * 1000);
    }
    // 60: tick (due 50, next due 110). 110: once (due 100), then tick (due 110, next 160). 170: tick
    // (due 160), then the clear (also due 160, set later). 300: nothing.
    assert_eq!(h.take_log(), ["[clock] tick", "[clock] once", "[clock] tick", "[clock] tick"]);
}

#[test]
fn a_runaway_script_is_stopped_and_the_host_carries_on() {
    let mut h = ScriptHost::new(Limits { memory_bytes: 8 << 20, call_budget: Duration::from_millis(30) });
    let e = h.start("spin", "while true do end").unwrap_err();
    assert!(e.contains("time budget"), "{e}");
    assert_eq!(h.resources().count(), 0, "a resource that fails to start is not kept");

    h.start("hang", r#"vicemp.on("playerJoin", function() while true do end end)"#).unwrap();
    h.start("fine", r#"vicemp.on("playerJoin", function() print("still here") end)"#).unwrap();
    h.player_joined(1, "Alice");
    let log = h.take_log();
    assert!(log[0].contains("[hang] error in a playerJoin handler") && log[0].contains("time budget"), "{log:?}");
    assert_eq!(log[1], "[fine] still here");
}

#[test]
fn memory_is_capped() {
    let mut h = ScriptHost::new(Limits { memory_bytes: 2 << 20, call_budget: Duration::from_secs(5) });
    let e = h.start("hog", "local t = {} for i = 1, 1e8 do t[i] = string.rep('x', 100) .. i end").unwrap_err();
    assert!(e.to_lowercase().contains("memory"), "{e}");
}

#[test]
fn the_sandbox_keeps_resources_apart_and_away_from_the_system() {
    let mut h = host();
    h.start("a", "shared = 1 vicemp.command('show', function() print(shared) end)").unwrap();
    h.start("b", "vicemp.command('peek', function() print(shared, os.execute, io, require) end)").unwrap();
    h.command("show", &[]);
    h.command("peek", &[]);
    assert_eq!(h.take_log(), ["[a] 1", "[b] nil nil nil nil"]);
    // The standard library is read-only.
    h.start("c", "vicemp.command('patch', function() string.rep = nil end)").unwrap();
    h.command("patch", &[]);
    assert!(h.take_log()[0].contains("error in command patch"));
    // Scripts cannot replace the API.
    let e = h.start("d", "vicemp.kick = nil").unwrap_err();
    assert!(e.contains("readonly") || e.contains("read-only"), "{e}");
}

#[test]
fn unknown_events_and_bad_names_are_refused() {
    let mut h = host();
    // Any other valid name is an event between resources; a built-in in the wrong case is a typo.
    assert!(h.start("x", r#"vicemp.on("playerjoin", function() end)"#).unwrap_err().contains("did you mean \"playerJoin\""));
    assert!(h.start("x", r#"vicemp.on("has space", function() end)"#).unwrap_err().contains("not an event name"));
    assert!(h.start("x", r#"vicemp.on("", function() end)"#).is_err());
    h.start("x", r#"vicemp.on("race:finished", function() end)"#).unwrap();
    assert!(h.start("../evil", "").is_err());
    assert!(!valid_resource_name("a b"));
    assert!(valid_resource_name("free-roam_2"));
}

#[test]
fn restarting_replaces_and_stopping_removes() {
    let mut h = host();
    h.start("r", r#"vicemp.on("playerJoin", function() print("v1") end)"#).unwrap();
    h.start("r", r#"vicemp.on("playerJoin", function() print("v2") end)"#).unwrap();
    h.player_joined(1, "A");
    assert_eq!(h.take_log(), ["[r] v2"]);
    assert!(h.stop("r"));
    h.player_joined(1, "A");
    assert!(h.take_log().is_empty());
}

#[test]
fn script_text_is_cleaned_and_bounded() {
    let mut h = host();
    h.start("t", "vicemp.log('a\\nb\\27[31m') vicemp.kick(1, string.rep('x', 2000))").unwrap();
    assert_eq!(h.take_log(), ["[t] ab[31m"]);
    let Action::Kick { reason, .. } = &h.take_actions()[0] else { panic!() };
    assert_eq!(reason.len(), MAX_TEXT);
}

#[test]
fn resources_load_from_a_folder() {
    let dir = std::env::temp_dir().join(format!("vicemp-scripting-test-{}", std::process::id()));
    let res = dir.join("hello");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("resource.toml"), "description = \"says hello\"\n").unwrap();
    std::fs::write(res.join("server.lua"), "print('hello from disk')").unwrap();
    let mut h = host();
    h.load_dir(&dir, "hello").unwrap();
    assert_eq!(h.take_log(), ["[hello] hello from disk"]);
    std::fs::write(res.join("resource.toml"), "main = \"../x.lua\"\n").unwrap();
    assert!(h.load_dir(&dir, "hello").unwrap_err().contains("inside the resource folder"));
    std::fs::write(res.join("resource.toml"), "mian = \"x.lua\"\n").unwrap();
    assert!(h.load_dir(&dir, "hello").is_err(), "unknown keys are refused");
    assert!(h.load_dir(&dir, "missing").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_shipped_example_resource_starts_and_protects_new_players() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server/resources");
    let mut h = host();
    h.set_players([alice()]);
    h.tick(1_000_000);
    h.load_dir(&dir, "example").unwrap();
    h.player_joined(1, "Alice");
    assert!(!h.allow_hit(2, 1, 10), "protected just after joining");
    h.tick(12_000_000);
    assert!(h.allow_hit(2, 1, 10), "not after 10 s");
    assert!(h.command("time", &["21".into(), "30".into()]));
    assert_eq!(h.take_actions(), [Action::SetTime { minutes: 21 * 60 + 30 }]);
    assert_eq!(h.take_log(), ["[example] Alice joined (1 online)"]);
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vicemp-scripting-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn resource(dir: &Path, name: &str, manifest: &str, source: &str) {
    std::fs::create_dir_all(dir.join(name)).unwrap();
    std::fs::write(dir.join(name).join("resource.toml"), manifest).unwrap();
    std::fs::write(dir.join(name).join("server.lua"), source).unwrap();
}

#[test]
fn a_resource_from_a_folder_gets_only_the_permissions_it_lists() {
    let dir = temp_dir("perms");
    let src = r#"
        vicemp.command("go", function()
            vicemp.log("world", vicemp.hasPermission("world"), "admin", vicemp.hasPermission("admin"))
            vicemp.setTime(1, 0)
            vicemp.kick(1, "no")
        end)"#;
    resource(&dir, "timekeeper", "permissions = [\"world\"]", src);
    resource(&dir, "nobody", "", src);
    resource(&dir, "typo", "permissions = [\"wrold\"]", src);
    let mut h = host();
    h.load_dir(&dir, "timekeeper").unwrap();
    assert!(h.command("go", &[]));
    assert_eq!(h.take_actions(), [Action::SetTime { minutes: 60 }], "the kick is refused");
    let log = h.take_log();
    assert_eq!(log[0], "[timekeeper] world true admin false");
    assert!(log[1].contains("lacks the \"admin\" permission"), "{log:?}");

    h.stop("timekeeper");
    h.load_dir(&dir, "nobody").unwrap();
    h.command("go", &[]);
    assert!(h.take_actions().is_empty(), "no permissions listed: none held");

    let e = h.load_dir(&dir, "typo").unwrap_err();
    assert!(e.contains("unknown permission \"wrold\""), "{e}");

    // Resources started from code (the server's own) hold every permission.
    h.start("inline", r#"vicemp.command("k", function() vicemp.kick(2) end)"#).unwrap();
    h.command("k", &[]);
    assert_eq!(h.take_actions(), [Action::Kick { id: 2, reason: String::new() }]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn resources_talk_through_emitted_events() {
    let mut h = host();
    h.start(
        "bank",
        r#"vicemp.on("shop:buy", function(who, item) vicemp.log(who.name .. " bought " .. item.name .. " x" .. item.count) vicemp.emit("bank:done", true) end)"#,
    )
    .unwrap();
    h.start(
        "shop",
        r#"vicemp.on("bank:done", function(ok) vicemp.log("done", ok) end)
           vicemp.command("buy", function() vicemp.emit("shop:buy", { name = "Alice" }, { name = "hat", count = 2 }) end)
           vicemp.command("bad", function() vicemp.emit("shop:buy", function() end) end)
           vicemp.command("builtin", function() vicemp.emit("playerJoin", 1, "fake") end)"#,
    )
    .unwrap();
    h.command("buy", &[]);
    assert_eq!(h.take_log(), ["[bank] Alice bought hat x2", "[shop] done true"]);
    h.command("bad", &[]);
    h.command("builtin", &[]);
    let log = h.take_log();
    assert!(log[0].contains("cannot be emitted: plain data only"), "{log:?}");
    assert!(log[1].contains("use a name of your own"), "a resource cannot fake the server's events: {log:?}");
}

#[test]
fn a_loop_of_emitted_events_is_cut_off() {
    let mut h = host();
    h.start("ping", r#"vicemp.on("ping", function() vicemp.emit("ping") end) vicemp.emit("ping")"#).unwrap();
    let log = h.take_log();
    assert!(log.iter().any(|l| l.contains("dropped the rest")), "{log:?}");
    h.tick(1); // nothing left over
    assert!(h.take_log().is_empty());
}

#[test]
fn stored_values_survive_a_restart() {
    let dir = temp_dir("store");
    let src = r#"
        vicemp.command("count", function()
            vicemp.store.set("visits", (vicemp.store.get("visits") or 0) + 1)
            vicemp.store.set("last", "Alice")
            vicemp.store.set("gone", nil)
            vicemp.log(vicemp.store.get("visits"), #vicemp.store.keys())
        end)
        vicemp.command("bad", function() vicemp.store.set("t", {}) end)"#;
    let mut h = host().with_store(dir.clone());
    h.start("counter", src).unwrap();
    h.command("count", &[]);
    h.command("count", &[]);
    h.command("bad", &[]);
    assert!(!dir.join("counter.toml").exists(), "saved on tick or stop, not on every set");
    h.tick(1);
    assert!(dir.join("counter.toml").exists());
    h.stop("counter");
    h.start("counter", src).unwrap();
    h.command("count", &[]);
    let log = h.take_log();
    assert_eq!(log[0], "[counter] 1 2");
    assert!(log[2].contains("cannot be stored"), "{log:?}");
    assert_eq!(log[3], "[counter] 3 2", "the count went on after the restart");
    // A broken file stops the resource from starting rather than losing its data.
    std::fs::write(dir.join("broken.toml"), "visits = [").unwrap();
    assert!(h.start("broken", src).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn connecting_chat_and_player_commands() {
    let mut h = host();
    h.start(
        "gate",
        r#"vicemp.on("playerConnecting", function(name, address)
               if name == "Mallory" then return "Mallory is not welcome" end
               if address == "10.0.0.9" then return false end
           end)
           vicemp.on("playerChat", function(id, text) return not text:find("badword") end)
           vicemp.playerCommand("me", function(id, ...) vicemp.sendMessage(nil, "* player " .. id .. " " .. table.concat({...}, " ")) end)
           vicemp.playerCommand("hub", function(id) vicemp.setWorld(id, 7) vicemp.ban(9, "x") end)"#,
    )
    .unwrap();
    assert_eq!(h.allow_connect("Alice", "10.0.0.1"), Ok(()));
    assert_eq!(h.allow_connect("Mallory", "10.0.0.1"), Err("Mallory is not welcome".into()));
    assert_eq!(h.allow_connect("Bob", "10.0.0.9"), Err("refused by the server".into()));
    assert!(h.allow_chat(1, "hello"));
    assert!(!h.allow_chat(1, "a badword here"));
    assert!(h.player_command(3, "me", &["waves".into()]));
    assert!(!h.player_command(3, "nope", &[]));
    assert!(!h.command("me", &[]), "player commands are not console commands");
    assert!(h.player_command(3, "hub", &[]));
    assert_eq!(
        h.take_actions(),
        [
            Action::Message { to: None, text: "* player 3 waves".into() },
            Action::SetWorld { id: 3, world: 7 },
            Action::Ban { id: 9, reason: "x".into() },
        ]
    );
}

#[test]
fn exports_return_plain_copies_and_report_errors_as_nil_and_a_message() {
    let mut h = host();
    h.start(
        "bank",
        r#"
        local balances = { Alice = 10 }
        vicemp.export("balance", function(name) return balances[name], "coins" end)
        vicemp.export("deposit", function(who, amount) balances[who.name] = (balances[who.name] or 0) + amount return balances[who.name] end)
        vicemp.export("leak", function() return function() end end)
        vicemp.export("cycle", function() local t = {} t.self = t return t end)
        vicemp.export("fail", function() error("no such account") end)
        vicemp.export("spin", function() while true do end end)
        vicemp.export("me", function() return vicemp.resource() end)
        "#,
    )
    .unwrap();
    h.start(
        "shop",
        r#"
        vicemp.command("go", function()
            print(vicemp.call("bank", "balance", "Alice"))
            local who = { name = "Bob" }
            print(vicemp.call("bank", "deposit", who, 5), who.name)
            print(vicemp.call("bank", "leak"))
            print(vicemp.call("bank", "cycle"))
            print(vicemp.call("bank", "fail"))
            print(vicemp.call("bank", "nope"))
            print(vicemp.call("nobody", "x"))
            print(vicemp.call("bank", "deposit", { name = function() end }, 1))
            print(vicemp.call("bank", "me"), vicemp.resource())
        end)
        vicemp.command("spin", function()
            local ok, err = vicemp.call("bank", "spin")
            print("after spin", ok, err ~= nil)
        end)
        "#,
    )
    .unwrap();
    h.take_log();
    assert!(h.command("go", &[]));
    let log = h.take_log();
    let shop: Vec<&String> = log.iter().filter(|l| l.starts_with("[shop]")).collect();
    assert_eq!(shop[0], "[shop] 10 coins");
    assert_eq!(shop[1], "[shop] 5 Bob");
    assert!(shop[2].starts_with("[shop] nil bank.leak:") && shop[2].contains("plain data only"), "{shop:?}");
    assert!(shop[3].starts_with("[shop] nil bank.cycle:") && shop[3].contains("holds itself"), "{shop:?}");
    assert!(shop[4].starts_with("[shop] nil bank.fail:") && shop[4].contains("no such account"), "{shop:?}");
    assert_eq!(shop[5], "[shop] nil resource \"bank\" has no export \"nope\"");
    assert_eq!(shop[6], "[shop] nil no running resource \"nobody\"");
    assert!(shop[7].starts_with("[shop] nil a function cannot be passed"), "{shop:?}");
    assert_eq!(shop[8], "[shop] bank shop");
    assert!(
        log.iter().any(|l| l.starts_with("[bank] error in export fail (called by shop)")),
        "the callee's error is logged under its own name: {log:?}"
    );

    // A callee that never returns is stopped by the time budget. Its budget ends with the caller's
    // (the call that started the chain), so the caller is stopped too, and the server goes on.
    assert!(h.command("spin", &[]));
    let log = h.take_log();
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log[0].starts_with("[bank] error in export spin (called by shop)") && log[0].contains("time budget"), "{log:?}");
    assert!(log[1].starts_with("[shop] error in command spin") && log[1].contains("time budget"), "{log:?}");
    assert!(h.command("go", &[]), "both still run");
    assert_eq!(h.take_log().iter().filter(|l| l.starts_with("[shop]")).count(), 9);
}

#[test]
fn export_calls_are_limited_in_depth_and_run_with_the_callees_permissions() {
    let dir = temp_dir("exports");
    resource(
        &dir,
        "admin",
        "permissions = [\"admin\"]",
        r#"vicemp.export("kick", function(id) vicemp.kick(id, "by export") return true end)
           vicemp.export("down", function(n) if n == 0 then return 0 end local r, e = vicemp.call("admin", "down", n - 1) return r or e end)"#,
    );
    resource(
        &dir,
        "plain",
        "",
        r#"vicemp.command("k", function() print(vicemp.call("admin", "kick", 4)) print(pcall(vicemp.kick, 4)) end)"#,
    );
    let mut h = host();
    h.load_dir(&dir, "admin").unwrap();
    h.load_dir(&dir, "plain").unwrap();
    h.command("k", &[]);
    assert_eq!(h.take_actions(), [Action::Kick { id: 4, reason: "by export".into() }], "only the export's kick");
    let log = h.take_log();
    assert_eq!(log[0], "[plain] true");
    assert!(log[1].starts_with("[plain] false") && log[1].contains("lacks the \"admin\" permission"), "{log:?}");

    h.start("deep", r#"vicemp.command("d", function(n) print(vicemp.call("admin", "down", tonumber(n))) end)"#).unwrap();
    h.command("d", &["3".into()]);
    h.command("d", &["20".into()]);
    let log = h.take_log();
    assert_eq!(log[0], "[deep] 0");
    assert!(log[1].contains("more than 8 deep"), "{log:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_chain_of_exports_cannot_outlast_the_first_calls_budget() {
    let mut h = ScriptHost::new(Limits { memory_bytes: 8 << 20, call_budget: Duration::from_millis(100) });
    // Each export spins 60 ms, under its own budget; two in a row would pass the caller's 100 ms.
    h.start(
        "slow",
        r#"vicemp.export("wait", function()
               local t = os.clock() while os.clock() - t < 0.06 do end return "done"
           end)"#,
    )
    .unwrap();
    h.start(
        "caller",
        r#"vicemp.command("go", function() print(vicemp.call("slow", "wait")) print(vicemp.call("slow", "wait")) end)"#,
    )
    .unwrap();
    let started = Instant::now();
    h.command("go", &[]);
    assert!(started.elapsed() < Duration::from_millis(400), "{:?}", started.elapsed());
    let log = h.take_log();
    assert_eq!(log[0], "[caller] done", "{log:?}");
    assert!(log.iter().any(|l| l.contains("time budget")), "the second call (or the caller) is stopped: {log:?}");
}

#[test]
fn json_encodes_and_decodes_plain_data_within_limits() {
    let mut h = host();
    h.start(
        "j",
        r#"
        local text = vicemp.json.encode({ name = "Alice", score = 12, ratio = 0.5, tags = { "a", "b" }, ok = true, empty = {} })
        print(text)
        local back = vicemp.json.decode(text)
        print(back.name, back.score, back.ratio, back.tags[2], back.ok, #back.tags)
        print(vicemp.json.decode('[1, null, 3]')[3], vicemp.json.decode('"x"'), vicemp.json.decode('null'))
        print(vicemp.json.decode('{bad'))
        print(vicemp.json.encode(function() end))
        print(vicemp.json.encode({ 1, 2, x = 3 }))
        print(vicemp.json.encode(0/0))
        local t = {} t.t = t
        print(vicemp.json.encode(t))
        print(vicemp.json.decode(string.rep("[", 40) .. string.rep("]", 40)))
        print(vicemp.json.decode(string.rep(" ", 300 * 1024)))
        print(vicemp.json.encode(string.rep("x", 300 * 1024)))
        local many = {} for i = 1, 20000 do many[i] = i end
        print(vicemp.json.encode(many))
        print(vicemp.json.decode("[" .. string.rep("1,", 20000) .. "1]"))
        print(pcall(function() vicemp.json.encode = nil end))
        "#,
    )
    .unwrap();
    let log = h.take_log();
    assert_eq!(log[0], r#"[j] {"empty":{},"name":"Alice","ok":true,"ratio":0.5,"score":12,"tags":["a","b"]}"#);
    assert_eq!(log[1], "[j] Alice 12 0.5 b true 2");
    assert_eq!(log[2], "[j] 3 x nil");
    assert!(log[3].starts_with("[j] nil not JSON:"), "{log:?}");
    assert!(log[4].starts_with("[j] nil a function cannot be encoded as JSON"), "{log:?}");
    assert!(log[5].contains("JSON form"), "{log:?}");
    assert!(log[6].contains("NaN"), "{log:?}");
    assert!(log[7].contains("holds itself"), "{log:?}");
    assert!(log[8].starts_with("[j] nil JSON too large: nested more than 16 deep"), "{log:?}");
    assert!(log[9].contains("at most 262144 bytes"), "{log:?}");
    assert!(log[10].contains("at most 262144 bytes"), "{log:?}");
    assert!(log[11].contains("too many values"), "{log:?}");
    assert!(log[12].contains("more than 10000 values"), "{log:?}");
    assert!(log[13].starts_with("[j] false") && log[13].contains("readonly"), "{log:?}");
}

#[test]
fn server_info_and_the_list_of_resources() {
    let mut h = host();
    h.set_server_info(ServerInfo { name: "Test server".into(), max_players: 32, tick_rate: 20 });
    h.set_players([alice()]);
    h.start("first", "").unwrap();
    h.start(
        "second",
        r#"local s = vicemp.server()
           print(s.name, s.maxPlayers, s.tickRate, s.playerCount, vicemp.resource(), table.concat(vicemp.resources(), ","))"#,
    )
    .unwrap();
    assert_eq!(h.take_log(), ["[second] Test server 32 20 1 second first,second"]);
    h.stop("first");
    h.start("third", "print(table.concat(vicemp.resources(), ','))").unwrap();
    assert_eq!(h.take_log(), ["[third] second,third"]);
}

#[test]
fn resource_config_is_read_only_plain_data_and_bounded() {
    let dir = temp_dir("config");
    let src = r#"
        local c = vicemp.config
        print(c.greeting, c.max, c.ratio, c.on, #c.spawns, c.spawns[2][3], c.colours.red, c.list[2])
        print(pcall(function() c.max = 1 end))
        print(pcall(function() c.colours.red = 1 end))
        print(pcall(function() rawset(c.list, 1, "z") end))"#;
    resource(
        &dir,
        "configured",
        r##"[config]
greeting = "hi"
max = 4
ratio = 0.25
on = true
spawns = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.5]]
list = ["a", "b"]
[config.colours]
red = "#ff0000"
"##,
        src,
    );
    resource(&dir, "none", "", "print(type(vicemp.config), next(vicemp.config))");
    resource(&dir, "dated", "[config]\nwhen = 1979-05-27\n", "");
    let big: String = (0..1100).map(|i| format!("k{i} = {i}\n")).collect();
    resource(&dir, "big", &format!("[config]\n{big}"), "");
    let long = "x".repeat(70 * 1024);
    resource(&dir, "long", &format!("[config]\ntext = \"{long}\"\n"), "");
    let mut h = host();
    h.load_dir(&dir, "configured").unwrap();
    let log = h.take_log();
    assert_eq!(log[0], "[configured] hi 4 0.25 true 2 6.5 #ff0000 b");
    for l in &log[1..] {
        assert!(l.starts_with("[configured] false") && l.contains("readonly"), "{log:?}");
    }
    h.load_dir(&dir, "none").unwrap();
    assert_eq!(h.take_log(), ["[none] table nil"]);
    assert!(h.load_dir(&dir, "dated").unwrap_err().contains("date"));
    assert!(h.load_dir(&dir, "big").unwrap_err().contains("more than 1000 values"));
    assert!(h.load_dir(&dir, "long").unwrap_err().contains("bytes of text"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn other_resources_hear_starts_and_stops() {
    let mut h = host();
    h.start(
        "watcher",
        r#"vicemp.on("resourceStart", function(name) print("start", name) end)
           vicemp.on("resourceStop", function(name) print("stop", name) end)"#,
    )
    .unwrap();
    h.start("other", r#"vicemp.on("resourceStart", function(name) print("self?", name) end)"#).unwrap();
    h.start("other", "").unwrap(); // a restart
    h.stop("other");
    assert!(h.start("broken", "error('no')").is_err());
    assert_eq!(h.take_log(), ["[watcher] start other", "[watcher] stop other", "[watcher] start other", "[watcher] stop other"]);
    h.start("x", r#"vicemp.command("fake", function() vicemp.emit("resourceStop", "watcher") end)"#).unwrap();
    h.take_log();
    h.command("fake", &[]);
    assert!(h.take_log()[0].contains("use a name of your own"), "scripts cannot fake them");
}

#[test]
fn intervals_have_a_minimum_period() {
    let mut h = host();
    h.start("fast", r#"vicemp.setInterval(1, function() print("tick", vicemp.time()) end)"#).unwrap();
    for ms in [10, 20, 49, 50, 60, 99, 100] {
        h.tick(ms * 1000);
    }
    assert_eq!(h.take_log(), ["[fast] tick 50", "[fast] tick 100"]);
}
