# Phase 0 research: source audit and feasibility

Audit date: 2026-12-13. All repositories were cloned into `.refs/` (git-ignored, never
redistributed) and read at the commits below. Paths are relative to each repository.

Every statement is tagged:

- **[fact]**: read in source at the stated commit (or reproduced here).
- **[assumption]**: believed, not verified; the plan depends on it and must test it.
- **[open]**: unknown; needs an experiment or a decision.

## 1. Sources

| Repository | Commit | Licence | Role for ViceMP |
|------------|--------|---------|-----------------|
| [Vodka](https://github.com/skuza-oss/vodka) (fork of larp) | `ad61e45734ef790fe2de3f16e425eb566e48fc2d` (tag v0.7.0, 2026-12-12) | GPL-3.0-or-later | The host: runs the Xbox Series title on Windows and loads our plugin |
| [ReVIvedMP](https://github.com/ReVIvedMP/ReVIved-MP) | `60ea182faa435df8e221008595c40b3746dcb779` (v0.0.91, 2026-12-09) | GPL-3.0-or-later | Prior art: co-op client/server; transport ported |
| [VIper](https://github.com/viper-community/viper) | `b871b44ae27c0c0a2e2ed24bb65849f8659314b4` | GPL-3.0 | Patch/mod framework; address tables for 1.0.2.1 |
| [4PlayersCoop](https://github.com/vyksav/4PlayersCoop) | `2c2bd7859545a77c7e98bce680e3b4d2c3814ff0` | GPL-3.0 | Prior art: local split-screen co-op |
| larpcity/larp | `302350cd7dea845752222380a78b88a216c17ff6` | GPL-3.0-or-later | Vodka's upstream |
| [ScriptHook VI](https://github.com/modpapi/scripthook-vi) | `013488cf5df54dd37fa4eea86fb6bb32750ad223` | GPL-3.0 (`LICENSE`) | Native-call host used by 4PlayersCoop; candidate tick and native host (§9) |
| open.mp | `2b4a69dd606dc2f93e98b0f1ffe8801cc01633f5` | MPL-2.0 | Architecture reference only (no code taken) |
| mtasa-blue | `c68c079a951994ef12bd9a5cbed20f010805a15a` | GPL-3.0 | Architecture reference only |
| FiveM | `385332334a38ad3e912d4f445cf2b16f31ef8958` | custom (FiveM licence) | Architecture reference only; no code may be taken |

Not used: any leaked source, game files, SDK binaries or keys.

## 2. The game build

- **[fact]** Supported build: Xbox Series **1.0.2.1**. Identity of the original executable:
  BLAKE3 `b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93`, PE
  `TimeDateStamp` 0x6AF783D4 (1794606036), `SizeOfImage` 0x0B06D000.
  Sources: VIper `crates/viper-layout/src/game.rs`; Vodka `crates/larp-hle/src/mouselook.rs`
  (`BUILD`); 4PlayersCoop `patches/larp-v1.2.4-coop.patch` (`SUPPORTED_TIMESTAMP 1_794_606_036`).
- **[fact]** Every address any of these projects uses is an RVA for this one build. ViceMP's
  `crates/game-api/src/builds.rs` lists it with these sources; any other build is refused.
- **[fact]** The title's own engine networking is not usable: ReVIvedMP records it as stubbed in
  1.0.2.1 (its finding A104), and Vodka keeps the title offline (§3.3). ViceMP never tries to
  revive it and never contacts official services.

## 3. Vodka (the host)

### 3.1 Plugin loading

- **[fact]** `apps/larp/src/mods.rs`: every `*.dll` and `*.asi` in `mods\` beside `vodka.exe`
  (and in `LARP_MODS_DIR` when set) is loaded with `LoadLibraryW` **before the title runs**.
  `LARP_NO_MODS=1` disables it. A plugin therefore starts before the title image is usable.
- **[fact]** `crates/larp-loader/src/prepare.rs`: the title is mapped as
  `larp-image-<first 16 hex of BLAKE3 of the original exe>.dll`, keeping the original
  `TimeDateStamp` and `SizeOfImage`. A plugin finds the image by enumerating process modules and
  identifies the build from the name and PE header without reading game memory beyond the header.
  This is what `crates/vodka-adapter` implements.
- **[fact]** Binary `vodka.exe`; toolchain pinned to Rust 1.98.1 (`rust-toolchain.toml`).

### 3.2 Hooks Vodka installs (conflict risk)

- **[fact]** `apps/larp/src/run.rs:277-279` installs, before the title runs, at least
  `mouselook`, `vehicle` and `native_actions` hooks (plus others in `larp-hle`).
- **[fact]** `crates/larp-hle/src/mouselook.rs` `install_for` hooks **`look_pull`**
  (`0x140e4e3d0`, RVA 0xE4E3D0) whenever `NativeAim` is on, and **`NativeAim = 1` is the default**
  (`crates/larp-hle/src/modules/gameinput/mnk.rs:438`).
- **[fact]** ReVIvedMP's game-thread tick hooks the **same site**: `client/src/core/frame.rs:26-27`
  (`LOOK_PULL = 0x00e4_e3d0`, prologue `41 57 41 56 56 57 55 53`), and checks that prologue
  before patching. Its comment (line 2) says larp hooked it only with `LARP_MOUSE_CAMERA`, which
  is no longer true in Vodka.
- **Consequence [assumption]**: under default Vodka settings the prologue check fails and
  ReVIvedMP's frame mode does not install (or, if ordering differs, Vodka's does not). ViceMP
  must not use `look_pull` without coordinating with Vodka.
- **[fact]** Vodka contains no reference to VIper's `CHEAT_PROCESS_PAD_INPUT`
  (RVA 0x01BAE8B0, `viper-layout/src/game.rs:38`), the site ReVIvedMP's `dedicated.rs` hooks.
  It runs once per frame but **not on one thread**: ReVIvedMP's `client/src/game/dedicated.rs:325`
  records it running on whichever worker is free, so world changes from it are unsafe. Not
  used (§9).

### 3.3 Networking

- **[fact]** `crates/larp-hle/src/modules/net.rs`: the title's Winsock/WinHTTP imports reach
  loopback only; connects and sends elsewhere fail with `WSAENETUNREACH`; binds to all interfaces
  are narrowed to loopback; "the rest of both DLLs is the host's own".
- **[fact, 2026-12-13]** A plugin's own sockets (it links the real `ws2_32.dll` itself, not
  through the title's import table) are not filtered: under Vodka 0.7.0, `vicemp.dll` joined a
  ViceMP server at this PC's network address (192.168.0.31, not loopback), which Vodka's filter
  refuses to the title (COMPATIBILITY.md §5). Not yet shown: reaching another machine (firewall,
  NAT); that waits for a second player.

### 3.4 Saves and settings

- **[fact]** Game saves live in `<data>\<title id>\saves`, Vodka's settings in
  `<data>\<title id>\settings.ini` beside them (`apps/larp/src/run.rs:69`,
  `crates/larp-hle/src/runtime.rs:120-127`). Saves are written all-or-nothing, a new version
  per update (`crates/larp-hle/src/modules/xgamesave.rs`).
- **[fact]** `<data>` is `LARP_DATA_DIR` when set; otherwise `data\` beside `vodka.exe` if that
  folder exists, else `%LOCALAPPDATA%\larp\data` (`crates/larp-core/src/config.rs`).
- **[fact]** The Vodka launcher (`vodka-launcher.exe`) keeps its own settings in
  `%APPDATA%\app.skuza.vodka\launcher-config.json` (`larpExe`, `gameDir`, `dataDir`,
  `cacheDir`) and passes `dataDir` to `vodka.exe` as `LARP_DATA_DIR`; on the machine examined,
  saves were in `%APPDATA%\app.skuza.vodka\data\<title id>\saves`. Found by reading that file
  and the strings in the installed binaries, not in the Vodka source above.
- **[fact]** The Vodka launcher does not just run `vodka.exe`: its Play builds
  `vodka.exe run <game>\game_scarlett_master.exe --execute --console <c> [--stream-budget N]
  [--card-budget N] -- [-skipToIIS]` and about 30 `LARP_*` variables from its settings
  (`launcher/src-tauri/src/process.rs` `prepare_command`), including `LARP_SHADER_REPLACE`, the
  upscaler DLL folders, `LARP_RESOLUTION`, `LARP_OWNED` (DLC) and `LARP_XESS_FG` (read from the
  data folder's `settings.ini`). Keybinds: `paths.bindings`, else `<gameDir>\bindings.ini`,
  which the launcher creates when missing.
- **[fact]** Vodka reads keybinds from `LARP_MNK_BINDINGS`; when unset it uses a `bindings.ini`
  beside `vodka.exe` (or its package root) or `%LOCALAPPDATA%\larp`, **creates defaults** where
  none exists and **saves in-game rebinds** to that file (`crates/larp-hle/src/modules/gameinput/mnk.rs`
  `resolve_bindings_path`, `store`, `save_edit`). A run that must not touch a player's setup
  therefore has to set it.
- **[fact]** Vodka ignores, with a log line, unknown keys and invalid values in `settings.ini`
  (`crates/larp-hle/src/settings.rs`).
- **[fact]** LarpCity (larpcity/larp `3c9c2d91832adafb3d9b4cf4d9862a4641aec44b`, newer than the
  commit in §1): data in `LARP_DATA_DIR`, else `%LOCALAPPDATA%\larp\data`
  (`crates/larp-core/src/config.rs`); its launcher scripts set `LARP_DATA_DIR=<Larp root>\data`
  (`docs/launchers`); settings in `<data>\7952987A\settings.ini`; keybinds in its own
  `controls.ini` format (`docs/controls-and-input.md`), not Vodka's `bindings.ini`.
- **Consequence**: setting `LARP_DATA_DIR`, `LARP_CACHE_DIR`, `LARP_MODS_DIR` and
  `LARP_MNK_BINDINGS` to ViceMP's own
  portable folders gives a run its own saves, settings, keybinds and cache without touching
  the player's; their settings can be imported by copying (`scripts/import-settings.ps1`). ViceMP tests always run that way
  (`scripts/vodka-test.cmd`), and the plugin refuses multiplayer otherwise.

## 4. ReVIvedMP (prior art, partly ported)

- **[fact]** ~1100 commits since 2026-12-06, most authored by AI agents; version 0.0.91.
- **[fact]** Client `revived.dll` is a larp mod: it waits for `larp-image-*` and hashes
  `larp.exe` (the host), not the title, for its build check.
- **[fact]** Game access: a thin `GameApi` trait (`client/src/game/mod.rs`), but most calls go
  through global `Mutex` mailboxes, and `client/src/game/dedicated.rs` (~8000 lines) calls game
  command handlers directly through `viper-rt` (git `viper-community/viper` rev
  `e05638128b3624caecafd74a8b3d2145ba6bb59a`, 116 commits behind VIper HEAD).
- **[fact]** Protocol `RVV0`: 20-byte header with seq/ack/ack-bits, ≤1200-byte datagrams,
  8 reliable events in flight, **u8 player ids, at most 16 players**, and gameplay-specific
  events (robberies, wanted level, ambient population).
- **[fact]** Server: sans-IO, std-only (plus `sha2`). Clean, small, well tested.
- **[fact]** Known roadblocks it records: a crash at image+0x735A3E (A126), image+0x50B42E7 (A107),
  firing animations on puppets, and others. ViceMP inherits these as open risks for any similar
  approach, not as solved problems.

**Decision**: do not fork. Port the transport (`Connection`, sequence arithmetic, clock sync,
interpolation) with attribution (UPSTREAM.md), and write a general protocol, registry and
server. Reasons: the protocol's limits and events are gameplay-shaped; the client is coupled to
one unverified access path; the hook conflict in §3.2 must be solved anyway; ViceMP's rule of
verified capabilities only is incompatible with importing 8000 lines of unverified game calls.

## 5. 4PlayersCoop

- **[fact]** Local split-screen co-op, not networked.
- **[fact]** Needs a patched LarpCity 1.2.4 host (`patches/larp-v1.2.4-coop.patch` adds
  `scripthook_host.rs`), ScriptHook VI (`modpapi/scripthook-vi`) and a NativeDB JSON
  (CC BY 4.0). Natives are called by name with runtime `has()` checks.
- **[fact]** Not drop-in under Vodka: the host patch targets LarpCity, not Vodka.
- ScriptHook VI itself loads under Vodka without a host patch, by its own account (§9).

## 6. VIper

- **[fact]** Patches a copy of the executable and supports no_std mods; `docs/larp-mods.md`
  documents running alongside larp. Its `viper-layout` tables are the best public source of
  addresses for 1.0.2.1, each with prologue bytes, which allows checking before patching.

## 7. Architecture references (no code taken)

- **open.mp / SA-MP**: server-authoritative entity pools, explicit streaming, resources as
  scripts with permissioned natives. ViceMP takes the model: the server owns ids and streaming.
- **MTA:SA**: Lua resources with ACL permissions, element tree, sync by "syncer" ownership with
  migration. ViceMP's owner/orphan-migration model follows this.
- **FiveM**: OneSync entity ownership and migration, state bags, resource manifests. Its licence
  forbids reuse; only ideas.
- **Scripting [decided 2026-12-13: Luau]**: Lua 5.4 (mlua) vs Luau (sandboxing and resource limits
  built in, typed). Luau's interrupt callback and sandbox fit "scripts run with resource limits";
  ARCHITECTURE.md D8. Found while testing: mlua's Luau state has a `require` that loads files, so
  ViceMP removes it before sandboxing.

## 8. Feasibility

| Requirement | Status |
|-------------|--------|
| Plugin loads under Vodka | **[fact]** run in the game (COMPATIBILITY.md §5) |
| Identify build without game access | **[fact]** implemented from image name + PE header |
| Plugin networking | **[assumption]** §3.3 |
| Game-thread tick | **[open]** candidate found (§9): ScriptHook VI's tick; not yet run under Vodka |
| Read local player position | **[open]** needs a verified accessor (native host or address table) |
| Create/move a remote ped | **[open]**; ReVIvedMP's records show it is hard (A107, A126) |
| Server, protocol, sync logic | **[fact]** built and tested with simulated clients (not proof of the game side) |

Conclusion: the network platform is feasible and built. The game side is not yet shown to be
feasible by this project; Phase 2 exists to show it, step by step, on real hardware.

## 9. Game-thread tick (Phase 2 step 3)

Read 2026-12-13 in ScriptHook VI at `013488cf5df54dd37fa4eea86fb6bb32750ad223` and Vodka at
`ad61e45734ef790fe2de3f16e425eb566e48fc2d`. Nothing here has run under Vodka yet.

- **[fact]** Vodka offers no mod API and no hook chaining: its hooks check the prologue and
  refuse when it differs (`larp_loader::callhook::hook_entry`). A ViceMP hook on any site Vodka
  patches would make Vodka silently drop one of its own features. So ViceMP must hook nothing
  Vodka hooks, and the sites already examined fail: `look_pull` is Vodka's (§3.2), and the
  pad-input site runs on worker threads (§3.2).
- **[fact]** ScriptHook VI's tick is **after the outermost `script_call`** (`0x143DE1F10`,
  vtable slot 17; `src/games/gta6/gta6_profile.cpp:1421-1427`, `vi_script.h:565-597`). Its own
  note: `script_mgr_update` (`0x1429DFAF0`, still named as the tick in its docs) is a skeleton
  init function that never runs per frame (`gta6_profile.cpp:1422`).
- **[fact]** Scripts call `script_call` from **several worker threads**, many times a frame.
  ScriptHook VI makes one tick of it with `TickGate` (`gta6_mode.h:58-95`): at least 15 ms apart,
  pinned to one thread, moving to another only after the pinned one has been quiet for 250 ms. It
  then enters the script thread's context (`ScopedScriptThread`) before plugins run
  (`gta6_profile.cpp:1817-1845`). Its README records the tick, worker pinning and native calls
  as verified in game under the VIctory-based layer, not under Vodka.
- **[fact]** It hooks with MinHook: `script_call`, a job-wait function, script program link,
  HUD text functions, DXGI present (overlay), and a `WndProc` subclass. A static cross-check of
  all 115 title addresses named in `src/games/gta6/` against every hex constant in Vodka's
  `crates/` and `apps/` found none within 0x40 bytes of a Vodka hook or patch, and no Vodka
  constant at all in `0x3DE0000..0x3DE4000` (around `script_call`). The one shared address,
  `0x4DD7540`, is a function both only call (Vodka `larp-loader/src/vehicle_notch.rs:31`).
  **[assumption]** This is a static check: signature-resolved targets without a named address,
  and the DXGI and window hooks, can still meet Vodka at run time.
- **[fact]** Plugin ABI (`sdk/include/shvi/shvi.h`, `docs/ARCHITECTURE.md` §D): plain C,
  append-only, versioned. A plugin is an `.asi` in `<mods>\shvi\plugins\` exporting
  `shvi_plugin_load(const shvi_api*)`. ABI 1.1 adds `tick_register`; natives are called by name
  only inside ticks or script fibers on the game thread, and the host refuses (and logs) calls
  from anywhere else. Tick callbacks run under an SEH guard that drops a faulting callback.
- **[fact]** Its README says it loads under Vodka with no host patch, from the `mods` folder
  (`<mods>\ScriptHookVI.dll` plus `<mods>\shvi\`). Under `scripts/vodka-test.cmd` that folder
  is `portable\mods`, so it stays inside ViceMP's own setup.
- **[fact]** It has an online guard: natives are refused once the game mode is not story mode
  (`joaat("Story000")`). ViceMP runs inside story mode, so this is a constraint, not a blocker.
- **[fact]** Build: ScriptHook VI's profile is for TimeDateStamp 1794606036 (0x6AF783D4), the
  build ViceMP supports (§2).
- **Decision**: ViceMP does not hook the tick itself. Its game side
  becomes a ScriptHook VI plugin: `tick_register` for the frame tick, natives by name, bound
  through ScriptHook VI's handler-id check, for capabilities (step 4). This avoids a second hook on
  `script_call` (which would conflict with any player who also runs ScriptHook VI), reuses an
  in-game-verified thread pinning, and is GPL-compatible (ViceMP is GPL-3.0-or-later).
  ViceMP bundles ScriptHook VI, built unmodified from the pinned commit
  (`scripts/build-scripthook.ps1`, UPSTREAM.md), in its portable `mods` folder, so every
  player runs the version ViceMP was tested with. **Decided 2026-12-13.**
- **Result 2026-12-13 [fact]** (COMPATIBILITY.md §5): in the world, ScriptHook VI's tick runs under
  Vodka, 25-36 a second at a 19-30 fps frame rate, pinned to one worker thread that moves now and
  then; on the main menu `script_call` never runs, so there is no tick there. Consequences for
  ViceMP: the tick is not one per frame, so sync code must use elapsed time, not tick counts; and
  nothing ticks before a save is loaded. Its frame cost under Vodka is not measured.
- **Experiment plan (done up to the plugin)**: under `scripts/vodka-test.cmd`, with
  ScriptHook VI (no plugins) in `portable\mods`, check `shvi.log` for `(mods-folder start)`,
  `first tick` and the `script_call ... per tick` line, and check Vodka's own features (mouse aim,
  vehicles, frame generation) still work. Then a counting-only ViceMP plugin logs ticks per second
  and its thread id for 60 s.

### 9.1 VISE in place of ScriptHook VI (2026-12-15)

- **[fact]** On 2026-12-15 `github.com/modpapi/scripthook-vi` and the `modpapi` account answered
  404 (anonymous and authenticated `gh`); ViceMP's CI could no longer clone the pinned commit, and
  a GPL bundle needs its source offered. ViceMP switched to VISE (MIT, `letilav0/VISE`, pinned at
  `e3be05ee3bf494edc08623b4a35f9392225013b2`).
- **[fact]** VISE hosts ScriptHook VI plugins: an `.asi` in `<root>\plugins\` that exports
  `shvi_plugin_load` gets an ABI 1.14 `shvi_api` table (`core/src/offline_plugin_manager.cpp:327`,
  `compat/scripthookvi/`). Its header (`sdk/compat/shvi/shvi.h`) has every slot ViceMP reads at the
  offset `crates/scripthook` expects: `native_exists` 152, pin and unpin 168 and 176,
  `script_native_task` 232, `script_owner_tick` 248, `input_block` 256, `notify` 264, `ped_create`
  288. Engine-hash ids use the same tag and resolve by the joaat of the bare or namespaced name
  (`resolve_shvi_hash`; `core/src/native_registry.cpp:735-746`); every native the session calls is
  in `profiles/natives.1.0.2.1.json` except `VI_GIVE_ITEM_TO_PED_ASYNC`.
- **[fact]** Not everything is implemented: `script_native_task`, `script_task_is_completed`,
  `script_object_pin` / `_unpin`, `script_function_call` and the two context calls return
  `SHVI_E_UNSUPPORTED`; `world_get_all` too (`shvi_bridge.cpp:796-876, 980-1010`). ViceMP's
  weapon gifts need the first four, so the capability is off under VISE. `ped_create` calls a
  spawn native directly and ignores `timeout_ms` (`shvi_bridge.cpp:1070-1104`), unlike ScriptHook
  VI, which loads the model and waits.
- **[fact]** VISE's own installer puts `xinput1_4.dll` (a proxy) beside the runner. ViceMP does
  not: `vise_core.dll` does nothing when loaded (`core_dll.cpp:6217`) until
  `vise_core_bootstrap(root)` is called (`core/include/vise/core_runtime.h`), so ViceMP's loader
  `vicemp_vise.dll`, loaded by Vodka from `portable\mods`, calls it with `portable\mods\vise`.
  Outside the game (2026-12-15) VISE then read only that folder (`vise.ini`, profiles, 6,829
  natives) and wrote only `vise.log` there.
- **[fact]** By default VISE hooks `xgameruntime.dll` story-save blobs (`enable_save_blob`,
  `core/include/vise/core_config.hpp`); ViceMP's `vise.ini` turns it off. No VISE source names
  `look_pull` (RVA 0xE4E3D0) other than one document (`docs/architecture/gta6-scarlett-ecs-reference.md`).
- **[assumption]** VISE's `docs/live-verification.md` lists Vodka as verified (through its proxy).
  That is VISE's own record, not ViceMP's; nothing has run under VISE here yet. The first run must
  repeat the §9 checks: `vise.log` shows the game image matched and a tick, `vicemp.log` shows the
  plugin loaded and ticking, and Vodka's own features still work.

## 10. Remote players through ScriptHook VI (Phase 2 step 5, read only)

Read 2026-12-13 in ScriptHook VI `013488cf5df54dd37fa4eea86fb6bb32750ad223`: `sdk/include/shvi/shvi.h`
(ABI 1.10-1.14) and `docs/TRAINER.md` §3 ("Checked in the running game", 2026-11-25 and
2026-12-06) and §5. Its runs were under another layer ("under the emulator at 17 to 28 frames a
second"), not Vodka. Nothing here has been tried by ViceMP.

- **[fact] Creating a ped**: `ped_create` (ABI 1.12) takes the 64-bit model key (low 64 bits of
  MurmurHash3 x64_128, seed 0, of the lowercase model name), a position and a heading in
  **radians**, and waits until the ped exists. It works **only in a script fiber**
  (`script_register`), not in a tick callback. `SHVI_E_NOT_READY` means no owner tick came within
  the timeout. A timed-out request stays pinned on purpose. ScriptHook VI records ped creation as
  solved in game after fixing a weakly held task and truncated 32-bit models (§5, 2026-11-26).
- **[fact] Ownership**: some natives act for "the running script". `DELETE_PED` deletes only what
  the calling script owns; ScriptHook VI's trainer runs it on an owner tick (`script_owner_tick`,
  ABI 1.10) after `SET_ENTITY_AS_MISSION_ENTITY` ("19 of 19 vehicles gone"). A remote player's ped
  must therefore be created and deleted on owner ticks, and marked as a mission entity.
- **[fact] Moving with `SET_ENTITY_COORDS`** has two recorded hazards: (1) it waits without limit
  for the entity's update jobs, which on a plugin tick stalled the thread until the game's watchdog
  ended the game (about one teleport in fifty; ScriptHook VI's core now bounds that wait, its log
  line `entity update job wait bounded on plugin ticks: yes` appeared in our runs); (2) with its
  first flag false it ends the ped's tasks on each call, and repeated quickly it faulted in the
  game's task teardown. Every move must pass the first flag true. Moving a remote ped at network
  rate is exactly "repeated `SET_ENTITY_COORDS`", so it needs its own experiment (rate, duration,
  watchdog) before anything relies on it.
- **[fact] Faults**: a native that faults holds the game's native lock, after which every native
  hangs; ScriptHook VI releases it when it has found the lock. **In both our Vodka runs it logged
  `native lock not identified ... a native that faults can hang the game`.** So under Vodka a faulting
  native would hang, not recover. ViceMP's experiments therefore use only natives ScriptHook VI
  records as working in game, one new native at a time.
- **[fact] Entity lists**: `world_get_all` created a new script reference per entity until the pool
  of 1,850 ran out and the game stopped; the core now reuses references and keeps a quarter free.
  ViceMP should not walk entity lists every tick.
- **Plan [open]**, one experiment each, recorded before the next: (a) read the local player
  (`-ReadPlayer`, built); (b) create one ped near the player from a script fiber on an owner tick,
  log its reference, leave it; (c) delete it on an owner tick; (d) move it with
  `SET_ENTITY_COORDS` (first flag true) at a low rate, then at the network rate, watching for the
  watchdog and task faults; (e) only then drive it from a second client.



## 11. AmericasM (another multiplayer project for this build; read only)

Read 2026-12-13 in [Vonsek/AmericasM](https://github.com/Vonsek/AmericasM) at `b48d94df286860b95490c675bc740f18f02b40ed`
(AGPL-3.0; ViceMP is GPL-3.0, so nothing is copied). It is a Rust client plugin (`americasm.asi`), a server
and Lua/JS/WASM scripting, with gameplay resources ViceMP does not add (economy, jobs, inventory). Its client
does **not** use ScriptHook VI: it finds engine functions by byte pattern (`americasm-signatures.toml`, 56
patterns) and calls them directly. Its `docs/game/engine-facts.md` marks each fact "game test" or "static".
Nothing below has been tried by ViceMP.

- **[claimed, game test] Two games on one PC.** Its remote-avatar facts were found with "two games on one PC"
  (`docs/game/engine-facts.md`, "Peds: drawn or not"), and its 1.0.0 notes say multiplayer was tested with
  "several players on one PC" with added lag (`docs/PATCH_NOTES_1.0.0.md`). If that holds under ViceMP's
  launcher, the two-client test (Phase 2 acceptance) can start on one machine, each copy with its own
  portable data folder; it is not a substitute for a test between two machines.
- **[claimed, game test] Model keys.** The same formula as ScriptHook VI (low 64 bits of MurmurHash3_x64_128,
  seed 0, of the lowercase name), matched against a live model pool; it lists `sultan` =
  `0x17E47FD641C94862`, `tempesta` = `0xC5DFEB180225A12A`, `coquette4` = `0x96F79E5E3405B7E9`.
- **[claimed, game test] Invisible peds.** A ped created before the world around it has streamed in, or with a
  model the game never draws, can stay invisible; one of the two player models on this build is never drawn.
  Their fix is to create it again. Relevant when ViceMP creates peds at join time.
- **[claimed] Moving remote peds** goes through engine functions it resolves by pattern (`entity_set_position`,
  `ped_teleport`, `ped_set_heading` in `americasm-signatures.toml`), with interpolation and a hard snap only
  beyond 15 m (`crates/americasm-client-asi/src/world_sync.rs`). This is an alternative to
  `SET_ENTITY_COORDS` (§10 hazards), but it needs pattern scanning and direct engine calls (ScriptHook VI
  ABI 1.14 `game_find`/`game_call` offer both). ViceMP would have to find and check each function itself
  before relying on it (AGENTS.md rule 1).