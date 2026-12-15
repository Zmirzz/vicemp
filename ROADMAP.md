# Roadmap

Each phase ends with acceptance criteria checked on real hardware and recorded in
COMPATIBILITY.md §5. A phase is not done because tests with simulated clients pass.

## Phase 0: audit — done (2026-12-13)

RESEARCH.md, ARCHITECTURE.md, UPSTREAM.md, COMPATIBILITY.md, SECURITY.md, CONTRIBUTING.md,
AGENTS.md. Decision: separate workspace, transport ported from ReVIvedMP.

## Phase 1: foundation — done (2026-12-13)

- [x] Cargo workspace, GPL-3.0-or-later, attribution
- [x] Protocol v1 with validation and fuzz-style tests; spec now in `docs/protocol/wire.md`
- [x] Transport (acks, reliable ordered events, clock sync, interpolation)
- [x] Entity registry, ownership, orphan migration, interest grid
- [x] Sans-IO dedicated server with TOML config, rate limits, timeouts, metrics
- [x] `GameApi` boundary with capabilities; test-only mock
- [x] Vodka adapter: image detection and build identification (unit-tested; not yet run under Vodka)
- [x] Client session core; client plugin skeleton (`vicemp.dll`)
- [x] Simulated-client integration tests; UDP bot; real-UDP smoke test
- [x] CI: fmt, clippy, tests on Windows and Linux; mock kept out of the plugin

## Phase 2: first real session (next)

Steps, in order, each recorded before the next. **Every game run uses `scripts/vodka-test.cmd`**,
so tests never touch the player's own saves (RESEARCH.md §3.4); the plugin refuses
multiplayer without an isolated data folder.

1. Run `vicemp.dll` under Vodka v0.7.0 with build 1.0.2.1; confirm it loads, finds the image and
   logs the build. Confirm Vodka's own features still work.
2. Confirm a plugin socket reaches a server on another machine (RESEARCH.md §3.3). **Done on one
   PC** (a non-loopback address of the same machine, 2026-12-13); another machine still to do.
3. Find a game-thread tick that does not conflict with Vodka (§3.2): either a site Vodka does
   not hook, verified once-per-frame, or a hook-chaining agreement with Vodka upstream.
   **Researched 2026-12-13** (RESEARCH.md §9): Vodka has no chaining; the candidate is ScriptHook
   VI's tick after the outermost `script_call`, used as a ScriptHook VI plugin (bundled, D10).
   **Seen running in the world under Vodka 2026-12-13** (COMPATIBILITY.md §5), not once per
   frame and not on the menu. Built: `vicemp.dll` as a ScriptHook VI plugin whose tick only
   counts (`crates/scripthook`); **seen running in the game 2026-12-13** (COMPATIBILITY.md §5).
4. Investigate a native-call host as a Vodka plugin (RESEARCH.md §5). Prefer named, checkable
   natives over raw addresses. **Chosen**: ScriptHook VI (D10); natives by name, each checked
   with `native_exists` at load (`crates/scripthook/src/natives.rs`). **2026-12-15**: its
   repository went offline; VISE, an MIT host of the same plugin ABI, is bundled in its place
   (RESEARCH.md §9.1), started from the portable folder by `vicemp_vise.dll`. Not yet run in game.
5. Verify, one at a time: read local player position/rotation; create a remote ped; move it;
   delete it. Each becomes a `Capability` only with a reproducible test. **Position read seen in
   the game 2026-12-13** (COMPATIBILITY.md §5): the opt-in experiment `vodka-test.cmd -ReadPlayer`
   reads `PLAYER_PED_ID`, `GET_ENTITY_COORDS` and `GET_ENTITY_ROTATION` every 30th tick (after
   the first 600) and logs them raw; 107 reads, positions follow play. Rotation z stayed within
   ±π (looks like radians), but units, axis order and sign are not checked against the facing,
   so no quaternion and no `ReadLocalPlayer` yet (the facing check was skipped for now).
   **Create and delete seen in the game 2026-12-13** (COMPATIBILITY.md §5): `vodka-test.cmd -SpawnPed` (RESEARCH.md §10 (b) and (c)) creates one
   `cs_mandy` ped 2 m from the player with `ped_create` in a script fiber, watches it for 10 s,
   then deletes it on an owner tick (`SET_ENTITY_AS_MISSION_ENTITY`, `DELETE_PED`) and checks it
   is gone (`apps/client/src/spawn.rs`); the player saw the ped appear and disappear.
   **Two real clients on one PC (2026-12-13)**: both joined the protocol 2 session and
   saw the other move. The server forwarded six hits, and the receiving client's player died.
   The test left facing accuracy, remote death rendering, respawns and the event blocker
   unverified. Protocol 4 has since passed simulated-client and loopback tests. Its in-game
   session and cross-machine multiplayer remain pending. See the verification record in
   COMPATIBILITY.md §5 and the game integration notes in RESEARCH.md §10.
   **Built, not run (2026-12-13)**: protocol 3 lets the server move a player and set its health
   (events 12-13), from scripts (`vicemp.setPosition`, `vicemp.setHealth`) or the console
   (`tp`, `health`). The game side uses the player teleport and health write ScriptHook VI's
   trainer ran in game. Tested with the real server and fake games only.

Acceptance: the plugin loads under Vodka; two real clients on two machines see each other;
position and rotation sync; disconnecting removes the remote player; a client on another
protocol version is refused with a readable reason; 15 minutes without crash or leak; results
recorded with versions, settings and logs.

## Phase 3: resources and scripting

Server resources (manifest, start/stop, events), scripting runtime chosen between Lua 5.4 and
Luau (RESEARCH.md §7), permissions and per-resource CPU/memory limits, server-side first.
Client scripts only sandboxed, never native.

- [x] Runtime chosen: Luau (ARCHITECTURE.md D8); `crates/scripting`
- [x] Resources with a manifest, started from `server.toml`, started and stopped from the console
- [x] Per-resource memory cap and per-call time budget; sandbox with no file, process or network
- [x] Events (join, leave, death, hit with veto), world reads, kick, time, weather, timers, console
      commands; `docs/scripting.md`; tested with the real server and simulated players
- [x] Cross-resource events (`vicemp.emit`), permissions per resource (`resource.toml`)
- [x] Chat (protocol 3 events 14-15): rate-limited, `/commands` for resources, `playerChat` filter,
      server messages; bans (`bans.toml`), `playerConnecting` refusals, worlds (`setWorld`),
      spawn points, `vicemp.store` key-value storage. Tested with the real server and simulated
      players
- [x] Resource exports (`vicemp.export` / `vicemp.call`, plain data, depth and time limits),
      `vicemp.json`, `vicemp.server` / `vicemp.resource` / `vicemp.resources`, per-resource
      `[config]`, `resourceStart` / `resourceStop` events, a 50 ms floor on `setInterval`. Tested
      with the real server and simulated players; no wire change
- [ ] Chat box in the game: built on ScriptHook VI's `UI_DRAW_TEXT` / `UI_DRAW_RECT` draw list,
      keyboard callback and `input_block` (with `notify` as a fallback); not run yet
- [x] Player pings (protocol 4 event 16; server Ping/Pong, smoothed): console `players`, scripts'
      `ping`, sent to every client every `network.pings_every_ms`. Tested with the real server and
      simulated players
- [ ] Scoreboard in the game (hold Tab): names, ids and pings on the same draw list as the chat
      box; layout unit-tested, not run yet
- [x] Weapons from the server (protocol 5 event 17): `vicemp.giveWeapon` (permission `weapons`),
      console `weapon`; the client gives them as ScriptHook VI's trainer does in game and reads
      `HAS_PED_GOT_WEAPON` back. Tested with the real server, simulated players and a fake host;
      not run in the game yet, and weapons have hashes, not names
- [x] Example gamemode `freeroam` (`server/resources/freeroam`): teleports, saved spots, weapons,
      passive mode, solo worlds, time and weather. Tested with simulated players; vehicle spawning
      waits for vehicle sync
- [ ] Run ViceMP under VISE in the game (check 0 of `docs/testing/in-game-session.md`)
- [ ] Weapon gifts under VISE: VISE lacks the native task and pins they use; needs another,
      cited way to give an item, then a run in the game
- [ ] Run `freeroam` in the game; name the weapon hashes that work
- [x] Opt-in client scripts from local portable source. Sandboxed Luau on a separate worker reads
      bounded, read-only session snapshots. Tested without the game.
- [ ] Verify the client script worker under Vodka during a portable session.

## Phase 4: hardening

Encryption and authenticated sessions (Noise or similar); plausibility checks over time;
snapshot priority accumulation so far entities do not starve; delta compression; server query
protocol; Ctrl+C handling; long-run soak tests.

- [x] Server query (wire Query/Info, frozen across versions, no amplification, rate-limited;
      `vicemp-server --query host:port`)
- [x] Ctrl+C / SIGTERM: the same clean shutdown as `quit` (Bye to players, store and bans saved)
- [x] Snapshot priority accumulation: far entities get through a short budget
- [x] Simulated soak: players joining, quitting and crashing with chat and a script on a lossy
      network leave no server state behind
- [x] Movement over time (`[movement]`: speed allowance per player, log / ignore / kick,
      `playerTooFast` for scripts); the game's real top speeds are not measured yet
- [x] Operator tools: allowlist (`server.allowlist`, refuse reason 10), players per address
      (`network.max_players_per_address`, refuse reason 11), message of the day, `status` (uptime,
      players, entities, worlds, traffic and tick times over the last metrics window), `help`,
      `restart <resource>`, an optional log file (`server.log_file`). Tested with the real server
      and simulated players; the log file and allowlist file are unit-tested, not run as a service
- [x] Combat timing (`[combat]`): a configurable per-attacker hit burst, expiring death
      credit, and opt-in logging for rapid health gains. Thresholds have no in-game calibration.
- [x] Delta compression: snapshot entries quantised (1 mm, 1/32 m/s, 32-bit "smallest three"
      rotation) and sent as deltas from the newest state the player acknowledged, full state
      when there is none (protocol 4, kind 6). In a simulated run of 20 moving players an entry
      averages 15.9 bytes instead of 60; clients converge with 20% loss. Simulated network only
- [x] Encryption and authenticated sessions: `Noise_NX_25519_ChaChaPoly_BLAKE2s` (`crates/secure`,
      wire kinds 13-15), server key made on first start, clients pin it or trust on first use
      (remembered in `portable\known_servers.txt`), replay window, bounded and rate-limited
      handshakes. Tested with the real server, real client sessions, the bot and the plugin's
      session code over loopback and the simulated network; the plugin's channel has not run in
      the game yet

## Current parallel track: portable Tauri launcher

The Windows prototype may ship independently of in-game acceptance. Start with saved servers,
live queries, local Vodka and LarpCity build installation, PortWatch metadata and isolated
launch through the test wrapper. The preview also includes LAN discovery, Quick join,
passwords, key pinning, local hosting and launch history. Loopback and dry runs are tested.
Tauri 2 and Rust now host the React UI, with portable WebView2 storage, a local host console,
profile appearance, partial Romanian translation, runtime switching and a standalone EXE.
LAN discovery across machines and game compatibility still require verification.

The launcher may read a configured HTTPS directory and update only its own verified,
same-signer executable. Runner installation remains local. The preview includes first-run
setup, graphics profiles, native hardware checks, session monitoring and cache recovery.
Remaining checks include live signed release and rollback, directory interoperability,
translation review and measured performance. Server-side work includes metadata, queues,
permissions, scheduler and recovery tests. Chat, scoreboard, voice and additional sync
require their own game-boundary evidence. Friends, join codes and community listings
depend on the later service milestone.

## Later, only when the above holds

Optional master server (direct connect stays first-class), vehicles and more entity kinds as
capabilities are verified. The launcher is portable like the rest of ViceMP:
its own settings beside it, never editing the Vodka launcher's settings or folders (D9), and
an import of a player's Vodka / LarpCity settings by copying, as `scripts/import-settings.ps1` does. Not planned: gameplay systems in the platform
itself (roleplay, economy, jobs, inventory, progression), official-service integration.
