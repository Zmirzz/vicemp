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
| ScriptHook VI | `013488cf5df54dd37fa4eea86fb6bb32750ad223` | see repo | Native-call host used by 4PlayersCoop |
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
  That makes it a candidate tick site, **[open]** until shown to run once per frame on the game
  thread under Vodka.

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
- **[open]** Whether a native-call host can be loaded as a Vodka plugin without a host patch.
  That would give ViceMP a name-based, checkable game API. It is the most promising route to
  verified capabilities and is the first Phase 2 investigation.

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
- **Scripting [open]**: Lua 5.4 (mlua) vs Luau (sandboxing and resource limits built in, typed).
  Luau's interrupt callback and sandbox are a better fit for "scripts run with resource limits",
  but the decision waits for Phase 3 when there is an API to expose.

## 8. Feasibility

| Requirement | Status |
|-------------|--------|
| Plugin loads under Vodka | **[fact]** mechanism exists (§3.1); ViceMP's `vicemp.dll` not yet run under it |
| Identify build without game access | **[fact]** implemented from image name + PE header |
| Plugin networking | **[assumption]** §3.3 |
| Game-thread tick | **[open]** §3.2; `look_pull` conflicts, pad-input site unproven |
| Read local player position | **[open]** needs a verified accessor (native host or address table) |
| Create/move a remote ped | **[open]**; ReVIvedMP's records show it is hard (A107, A126) |
| Server, protocol, sync logic | **[fact]** built and tested with simulated clients (not proof of the game side) |

Conclusion: the network platform is feasible and built. The game side is not yet shown to be
feasible by this project; Phase 2 exists to show it, step by step, on real hardware.
