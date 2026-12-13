use super::*;

fn host() -> ScriptHost {
    ScriptHost::new(Limits { memory_bytes: 8 << 20, call_budget: Duration::from_millis(200) })
}

fn alice() -> PlayerView {
    PlayerView { id: 1, name: "Alice".into(), pos: [1.0, 2.0, 3.0], health: Some((150, 200)), world: 0 }
}

#[test]
fn events_reach_handlers_and_scripts_read_the_world() {
    let mut h = host();
    h.start(
        "greeter",
        r#"
        vicemp.on("playerJoin", function(id, name)
            local p = vicemp.player(id)
            vicemp.log("welcome", name, p.health, p.maxHealth, #vicemp.players())
        end)
        vicemp.on("playerDeath", function(id, killer) print("death", id, killer) end)
        "#,
    )
    .unwrap();
    h.set_players([alice()]);
    h.player_joined(1, "Alice");
    h.player_died(1, None);
    h.player_died(1, Some(2));
    assert_eq!(h.take_log(), ["[greeter] welcome Alice 150 200 1", "[greeter] death 1 nil", "[greeter] death 1 2"]);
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
    assert!(h.start("x", r#"vicemp.on("explode", function() end)"#).unwrap_err().contains("unknown event"));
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
