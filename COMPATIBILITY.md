# Compatibility

What runs where, and what has been verified, with how. A capability is listed as verified only
with a reproducible test and a recorded result. Nothing game-side is verified yet.

## 1. Game builds

| Build | Identity | Status |
|-------|----------|--------|
| Xbox Series 1.0.2.1 | BLAKE3 `b99f876b74d4a77f…`, PE timestamp 0x6AF783D4, SizeOfImage 0x0B06D000 | Recognised by `vodka-adapter`; no capability beyond detection |
| Anything else | — | Refused (`UnsupportedBuild`); the server refuses mismatched clients by default |

## 2. Hosts

| Host | Version | Status |
|------|---------|--------|
| Vodka | v0.7.0 (`ad61e457`) | Target. `vicemp.dll` loads and identifies the build (§5, 2026-12-13) |
| larp / LarpCity / VIper | — | Not targeted |

## 3. Game capabilities (`crates/game-api`, `Capability`)

| Capability | Vodka adapter | Evidence |
|------------|---------------|----------|
| DetectBuild | **yes** | Unit tests on PE parsing (`crates/vodka-adapter/src/pe.rs`); run under Vodka 0.7.0 with build 1.0.2.1 on 2026-12-13 (§5) |
| GameThreadTick | no | `look_pull` (RVA 0xE4E3D0) is hooked by Vodka by default (RESEARCH.md §3.2); pad-input site 0x01BAE8B0 unverified |
| ReadLocalPlayer, CreateRemotePlayer, WriteTransform, DestroyEntity, ReadHealth, WriteHealth, DamageLocalPlayer | in the ScriptHook VI session experiment only (`apps/client/src/session.rs`) | Two-player session with combat, 2026-12-13 (§5): position, create, move, health and damage seen working; facing set but not checked |
| SetWorldTime, SetWeather | in the session experiment, when bound | Natives run in game by ScriptHook VI's trainer; not yet seen through ViceMP |
| everything else (vehicles, objects, animations, weapons, …) | no | Nothing verified |

`VodkaAdapter` itself still reports only DetectBuild; the rest is the opt-in session experiment's
adapter over ScriptHook VI. Missing capabilities return `Unsupported`; the client logs each once and continues.

## 4. Platform

| Component | Windows x64 | Linux x64 |
|-----------|-------------|-----------|
| Server, bot, tests | built and tested locally | expected to work (no platform code); CI job configured, not yet run |
| Client plugin `vicemp.dll` | builds | not applicable (`vodka-adapter` reports UnsupportedPlatform) |

Toolchain: stable Rust ≥ 1.85 (edition 2024).

## 5. Verification record

| Date | What | How | Result |
|------|------|-----|--------|
| 2026-12-13 | Workspace tests | `cargo test --workspace` on Windows 11 | all pass |
| 2026-12-13 | Two clients over real UDP | release server on 127.0.0.1:7788, `vicemp-bot --count 2 --seconds 12` (mock game) | both joined, each saw the other, both left with reason QUIT |
| 2026-12-13 | Test launcher isolates saves | `scripts/vodka-test.cmd` with a stand-in `vodka.exe` that prints its arguments and environment | `LARP_DATA_DIR`/`LARP_CACHE_DIR`/`LARP_MODS_DIR` set to `portable\` (overriding the environment), launcher settings read only for `vodka.exe` and the game, marker written, arguments passed unchanged, refuses when `vicemp.dll` is in Vodka's `mods\`. Not yet run with the real Vodka |
| 2026-12-13 | Test launcher matches the Vodka launcher's Play | `vodka-test.cmd -DryRun` on a real Vodka 0.7.0 launcher setup, compared with `prepare_command` | same command and options; data, cache, mods, keybinds in `portable\`. Not yet started for real |
| 2026-12-13 | Settings import | `import-settings.ps1` in a sandbox (Vodka with cache, re-run, `-Force`, LarpCity, refusal) and on a real Vodka setup | copies verified by hash; source files unchanged; LarpCity path tested with a synthetic folder only |
| 2026-12-13 | **Plugin under Vodka** (ROADMAP Phase 2 step 1) | `scripts\vodka-test.cmd` on Windows 11, Vodka 0.7.0 runtime, build 1.0.2.1, portable data/cache/mods/keybinds | Vodka loaded `vicemp.dll` from `portable\mods`; the plugin found `larp-image-b99f876b74d4a77f.dll` after 1.6 s, identified Xbox Series 1.0.2.1 (PE timestamp 0x6af783d4, size 0xb06d000), reported only DetectBuild and stopped as designed. Vodka used only the portable folders; the player's real saves and settings were byte-identical afterwards. Ran ~50 s at a steady 60 fps (XeSS frame generation on), closed by the player, exit code 0, no errors logged. Vodka's own features not yet confirmed by the player |
| 2026-12-13 | **Plugin socket past Vodka's network filter** (ROADMAP Phase 2 step 2, one PC) | release server bound to 192.168.0.31:7788 (this PC's Wi-Fi address); bot control run, then `vodka-test.cmd -Probe 192.168.0.31:7788` | bot joined and left; then the plugin inside the game joined as player 1 of 32 in 2 ms and left (server logged join and leave, reason QUIT). Another machine not tested yet |
| 2026-12-13 | **ScriptHook VI under Vodka** (ROADMAP Phase 2 step 3, first run) | bundle from `scripts\build-scripthook.cmd` (commit `013488cf`, no plugins) via `scripts\vodka-test.cmd`, Vodka 0.7.0, build 1.0.2.1 | Loaded from `portable\mods` (mods-folder start), found the title image after 1.2 s, resolved its signatures (41 natives bound, 0 id mismatches), DXGI overlay attached, `script_call` hooked at image+0x3DE1F10. **No `script_call` was seen in ~2.5 min** (no script-thread lines, no first tick), so no tick ran. The player stayed on the main menu the whole time (did not enter the game), so this does not show whether scripts reach `script_call` in the world. Ran at 60 fps, exit code 0; real saves, settings, keybinds and Vodka folder unchanged. Not yet a verified tick |
| 2026-12-13 | **ScriptHook VI tick in the world under Vodka** (ROADMAP Phase 2 step 3) | same bundle and launcher; a story save the player supplied, copied only into `portable\data`; player loaded it and played ~2 min | On load the game's scripts reached the hooked `script_call` (script heaps 0, 1, 2) and ScriptHook VI's tick started and kept running until the player closed the game: 25-36 ticks/s over five 600-tick windows (100-290 `script_call`s per tick), on one pinned worker thread that moved 10 times (none in the last ~80 s). Online guard: offline. No faults, no crash reports, exit code 0; real saves unchanged. The game ran ~19-30 fps in the world (XeSS frame generation 2x, ~38-58 shown), with frequent 65-80 ms frames; the player says that is about normal for this machine. No run without ScriptHook VI was made, so its frame cost is not measured. The tick is not exactly once per frame (more ticks than frames at ~19 fps) |
| 2026-12-13 | **ViceMP plugin under ScriptHook VI, with `-ReadPlayer`** (ROADMAP Phase 2 steps 3 and 5) | release `vicemp.dll` as `portable\mods\shvi\plugins\vicemp.asi`, same ShVI bundle, `scripts\vodka-test.cmd -ReadPlayer`; the player loaded the test save, stood still, then moved and turned for ~2 min | ShVI loaded the plugin (`load returned 0`, "ABI 1.14, Xbox Series 1.0.2.1"). First ViceMP tick 52.8 s after load (when the save was in), then 27-38 ticks/s for ~110 s; the tick thread moved 4 times in the first 20 s, then stayed. `PLAYER_PED_ID`, `GET_ENTITY_COORDS` and `GET_ENTITY_ROTATION` were called every 30th tick from tick 600: 107 reads, never a null player. Logged positions changed with play, e.g. (-2268.54, -5699.61, 4.54) at rest, up to ~250 m apart 10 s later (the player moved fast; whether on foot or in a vehicle was not recorded). Rotation x and y stayed within ±0.05; z took values from -2.69 to 2.72 across 9 samples, all within ±π, so it looks like a heading in radians, not degrees as in GTA V, but this was not checked against the facing the player saw. No faults, no crash reports, online guard offline, exit code 0; real saves, launcher settings and keybinds hash-identical before and after (20 files). Verified: the plugin's tick and the player position read. Not verified: rotation units, axis order and sign |
| 2026-12-13 | **Create and delete one ped through ScriptHook VI** (ROADMAP Phase 2 step 5, RESEARCH.md §10 (b) and (c)) | `scripts\vodka-test.cmd -SpawnPed` (commit 4882765); ShVI bundle with three entries added from its full native table; the player loaded the test save and stood still | First run (commit e622664's bundle): the default table does not bind `DOES_ENTITY_EXIST`, `SET_ENTITY_AS_MISSION_ENTITY`, `DELETE_PED`; ViceMP refused the experiment at load and called nothing. Second run: the table bound 44 names (41 + 3, 0 id mismatches). ViceMP's script fiber registered; once the save was in, `ped_create` with `cs_mandy` (key `0x95460BFDB3907738`) 2 m from the player returned ok after 25 frames (~0.7 s; ShVI logged its owner and model gates passing). The ped was 1.00 m above the requested point, then settled at ground height, `DOES_ENTITY_EXIST` true every second for 10 s, and it moved ~0.5 m on its own in the last 2 s. `SET_ENTITY_AS_MISSION_ENTITY` and `DELETE_PED` on an owner tick (2 ticks of waiting): the reference came back cleared, and 1 s later `DOES_ENTITY_EXIST` was false. **The player saw her appear beside them and then disappear.** No faults, no crash reports, online guard offline, exit code 0; real saves, launcher settings and keybinds hash-identical (20 files). Verified: creating one ped and deleting it. Not verified: moving it, more than one ped, peds over longer times |
| 2026-12-13 | **Two copies of the game on one PC** (ROADMAP Phase 2 acceptance, groundwork; idea from AmericasM, RESEARCH.md §11) | `scripts\new-portable.cmd -To portable2` (a full copy of ViceMP's portable folder, 18.7 GB of cache), then `vodka-test.cmd -ReadPlayer` and `vodka-test.cmd -ReadPlayer -Portable portable2` started ~20 s apart; the player loaded the same test save in each | Both ran at once under Vodka and ScriptHook VI, each with its own data, cache, mods and logs; ViceMP loaded in both (`load returned 0`). The second copy rebuilt ~95,000 pipelines from its copied cache over several minutes while the first ran (the first, alone, cleared ~45,000 in ~20 s). In the world together each ticked ~8-10/s (25-38/s with one copy) and read its own player every 30 ticks without a miss; together they used ~15 GB of memory. No faults, no crash reports, both exit code 0; real saves, launcher settings and keybinds hash-identical (20 files). Not a multiplayer test: the plugin joins no session yet, so neither copy showed the other player |
| 2026-12-13 | **First two-player session with combat** (ROADMAP Phase 2 step 5; ViceMP 0.2.0, protocol 2, commits 492615e and e710929) | `vicemp-server --config server\server.toml` (pvp on, defaults), then `vodka-test.cmd -Server 127.0.0.1:7788 -Name alpha` and `vodka-test.cmd -Portable portable2 -Server 127.0.0.1:7788 -Name bravo`; the player loaded the test save in both, walked and turned in one, then attacked the other player's ped from alpha until bravo died, and closed both | Both joined (bravo as player 1, alpha as player 2 once its ~5-8 ticks/s reached 600 ticks); rtt 15-21 ms. All six optional natives bound in both. Each created the other's `cs_mandy` ped with `ped_create` (26 frames in bravo); alpha made 14 moves and 2 turns of bravo's ped, bravo 38 moves and 44 turns of alpha's. Combat: alpha's game saw 6 drops in bravo's ped's health and sent 6 hits; the server forwarded 6, refused 0; bravo's game applied them (32, 6, 3, 4, 4, 53: 102 in all) and bravo died after the sixth (`the local player died`); server log `bravo was killed by alpha`, deaths 1. ScriptHook VI put off 3 `SET_ENTITY_COORDS` calls in alpha while an entity job was pending and made them later; alpha's ScriptHook VI log has 121 lines `native task: no wrapper page` right after its ped was created, then none. No faults, no crash reports, both exit code 0; the server saw both leave by timeout at once (closing a game sends no Bye). Real saves, launcher settings and keybinds hash-identical (20 files). The player reported that it worked: the other player followed, and attacks hurt the other player; but **the attacker's actions are not shown** (the victim's game shows the attacker's ped standing or walking, not punching or shooting, so the damage has no visible cause). Not checked one by one: the facing, whether `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS` kept the ped from fleeing, the death on alpha's copy of bravo, and a respawn (both closed before) |
| — | Two real game clients | Phase 2 | not done |

Simulated and mock-backed results show the network platform works. They are **not** evidence
that anything works in the game.
