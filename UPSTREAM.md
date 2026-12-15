# Upstream code and attribution

ViceMP is GPL-3.0-or-later (`LICENSE`). This file lists every piece of code adapted from
another project, and every project used as a reference without taking code.

## Launcher design references (no code copied)

See [the feature inventory](docs/launcher.md) for ReVIved-MP, AmericasLauncher, FiveM,
SA-MP, PortWatch and the LarpCity runtime source references.

## Code adapted into ViceMP

The launcher's `apps/launcher/src/settings.json` contains runner UI metadata only
(INI keys, sections, labels, selectable strings and legacy key aliases). Sources are
`crates/larp-game/src/settings.rs` in both GPL-3.0 projects below.

- [Vodka](https://github.com/skuza-oss/vodka/blob/ad61e45734ef790fe2de3f16e425eb566e48fc2d/crates/larp-game/src/settings.rs)
  at `ad61e45734ef790fe2de3f16e425eb566e48fc2d`. As in `launcher/src-tauri/src/settings.rs`,
  the INI editor excludes launch-only and hidden entries.
- [LarpCity](https://github.com/larpcity/larp/blob/3c9c2d91832adafb3d9b4cf4d9862a4641aec44b/crates/larp-game/src/settings.rs)
  at `3c9c2d91832adafb3d9b4cf4d9862a4641aec44b`. Section names and comment syntax
  follow `crates/larp-hle/src/settings/file.rs` at that revision.

From **ReVIvedMP** (GPL-3.0-or-later), commit `60ea182faa435df8e221008595c40b3746dcb779`.
Each file below names its origin in its module comment.

| ViceMP file | Origin | What changed |
|-------------|--------|--------------|
| `crates/transport/src/connection.rs` | `crates/revived-net/src/conn.rs` | Events are opaque bytes, plain FIFO (upstream's gameplay priority list removed); receive window and out-of-order buffer bounded; send queue capped at 1024 (`QueueFull`); `build_detached` |
| `crates/transport/src/seq.rs` | `crates/revived-net/src/seq.rs` | Unchanged algorithm (wrapping `u16` comparison) |
| `crates/transport/src/clock.rs` | `crates/revived-net/src/clock.rs` | Same estimator (lowest round trip of the last 8 Ping/Pong samples) |
| `crates/transport/src/interp.rs` | `crates/revived-net/src/interp.rs` | One generic `TransformState` instead of separate player and vehicle states; rotation by quaternion nlerp instead of per-angle lerp |
| `crates/protocol/src/codec.rs` | `crates/revived-proto/src/codec.rs` | Rejects non-finite floats and control characters; `u16` blobs |
| `crates/protocol/src/packet.rs` | `crates/revived-proto/src/packet.rs` | Framing idea (header seq/ack/ack-bits + reliable part) only; new magic `VMP1`, session field, new messages |

The test helpers in those files that came across are adapted the same way.

From **Vodka** (GPL-3.0-or-later), commit `ad61e45734ef790fe2de3f16e425eb566e48fc2d`:

| ViceMP file | Origin | What changed |
|-------------|--------|--------------|
| `scripts/vodka-test.ps1` | `launcher/src-tauri/src/process.rs` `prepare_command` | Re-expressed in PowerShell: same command and `LARP_*` variables for Play, with data, cache, mods and keybinds pointed at ViceMP's portable folder; MFG unlocker left out |

From **ScriptHook VI** (GPL-3.0-or-later), commit `013488cf5df54dd37fa4eea86fb6bb32750ad223`:

| ViceMP file | Origin | What changed |
|-------------|--------|--------------|
| `crates/scripthook/src/lib.rs` | `sdk/include/shvi/shvi.h` | The `shvi_api` prefix through ABI 1.5 (`native_exists`), status codes and the `SHVI_API_HAS` size rule re-expressed in Rust, with checks before use |
| `crates/scripthook/src/natives.rs` | `sdk/include/shvi/shvi.h` `shvi_engine_hash`; `sdk/include/shvi/natives_vi.hpp` | The engine hash, and the cell layout of three natives (`PLAYER_PED_ID`, `GET_ENTITY_COORDS`, `GET_ENTITY_ROTATION`) re-expressed in Rust; the cells of `DOES_ENTITY_EXIST`, `SET_ENTITY_AS_MISSION_ENTITY` and `DELETE_PED` from `nativedb/db/1794606036/natives.json`, and the delete order from `samples/trainer/trainer.hpp`; the call forms of the session's health, heading, clock, weather and event-blocking natives from `natives_vi.hpp`, `natives_full.hpp` and `samples/trainer/trainer.hpp`; the `UI_DRAW_TEXT` / `UI_DRAW_RECT` contract from `sdk/include/shvi/vi_ui.hpp`; the `HAS_PED_GOT_WEAPON` cells from `natives_full.hpp` and its call form from `samples/trainer/trainer.hpp` |
| `crates/scripthook/src/script.rs` | `sdk/include/shvi/shvi.h` (ABI 1.6-1.12 field order, `script_owner_tick`, `input_block`, `notify`, `ped_create`); `docs/SDK.md`; `docs/TRAINER.md` (model keys) | The table layout through `ped_create` re-expressed in Rust; `script_native_task` and `script_object_pin` / `_unpin` (ABI 1.7, 1.9), and the item block, count modes, reason hash, flag, Task type hash and 5 s pin of `GiveItem` in `samples/trainer/trainer.hpp` (`docs/TRAINER.md` §5). The MurmurHash3 x64_128 code follows Austin Appleby's public-domain reference, checked against three model keys ScriptHook VI cites |

From **VISE** (MIT), commit `e3be05ee3bf494edc08623b4a35f9392225013b2`:

| ViceMP file | Origin | What changed |
|-------------|--------|--------------|
| `apps/vise-loader/src/lib.rs` | `core/include/vise/core_runtime.h` (`vise_core_bootstrap`); `adapters/xinput1_4/proxy.cpp` (load beside, bootstrap from a thread) | The same start sequence re-expressed in Rust, from ViceMP's portable `mods` folder instead of a proxy beside the runner |
| `crates/scripthook/src/natives.rs` (notes) | `compat/scripthookvi/src/shvi_bridge.cpp` (`resolve_shvi_hash`, stubbed `script_native_task` and pins); `core/src/native_registry.cpp` (joaat name index) | Facts only: how VISE resolves ScriptHook VI ids, and why weapon gifts are off under it |
| `scripts/build-vise.ps1` (`vise.ini`) | `core/include/vise/core_config.hpp`, `core/src/core_config.cpp` | ViceMP's own settings file, keys and syntax from there |

## Bundled components (built from source; code unmodified)

| Component | Licence | Source | How |
|-----------|---------|--------|-----|
| VISE core (`vise\vise_core.dll`) | MIT | [letilav0/VISE](https://github.com/letilav0/VISE) @ `e3be05ee3bf494edc08623b4a35f9392225013b2` | `scripts/build-vise.ps1`; its proxy, installer, menu and other plugins are not bundled. It credits ViceHook research (MIT, `docs/licenses/vicehook.txt`); licences shipped in `vise\licenses\` |
| VISE build profile and native map (`vise\profiles\1.0.2.1.json`, `natives.1.0.2.1.json`) | MIT (VISE) | same commit, `profiles/` | Copied unchanged. The map's own `source` field names where its names come from (rage.tools vi-natives, SparkIV, openrage, VISE's RVA checks); `vise\SOURCE.txt` repeats it. The native names are strings from the game |
| Dear ImGui (linked into VISE) | MIT | v1.91.6, pinned by SHA-256 in VISE's `core/CMakeLists.txt` | Fetched by its build; licence shipped in `vise\licenses\` |
| mlua (`crates/scripting`) | MIT | crates.io `mlua` 0.11 | Rust bindings to Luau; a normal dependency, unmodified |
| snow (`crates/secure`) | Apache-2.0 OR MIT | crates.io `snow` 0.10 | The Noise Protocol Framework (`Noise_NX_25519_ChaChaPoly_BLAKE2s`); a normal dependency, unmodified, built with only its ChaCha20-Poly1305, BLAKE2, Curve25519 and getrandom backends (RustCrypto `chacha20poly1305`, `blake2`, dalek `curve25519-dalek`) |
| curve25519-dalek (`crates/secure`) | BSD-3-Clause | crates.io `curve25519-dalek` 4 | Derives a server's public key from its key file, as snow does; unmodified |
| getrandom (`crates/secure`) | MIT OR Apache-2.0 | crates.io `getrandom` 0.3 | OS randomness for server keys, session indices and handshake tokens; unmodified |
| Luau (built by mlua) | MIT | `luau-src`, through mlua | The scripting language and VM, compiled from source by mlua's build; unmodified |
| serde_json (`crates/scripting`) | MIT OR Apache-2.0 | crates.io `serde_json` 1 | `vicemp.json` for scripts; a normal dependency, unmodified (it brings `itoa`, MIT OR Apache-2.0; `memchr`, Unlicense OR MIT; `zmij`, MIT) |

Not in git: the build output lives in `target\vise\` and is copied into the portable folder;
`vise\SOURCE.txt` names the source and commit. ScriptHook VI (GPL-3.0-or-later,
`modpapi/scripthook-vi` @ `013488cf`) was bundled until 2026-12-15, when its repository and
account went offline; ViceMP no longer builds or ships it. The `crates/scripthook` code above,
re-expressed from its SDK, stays: VISE serves the same ABI.

## Facts taken from other projects (no code)

| Fact | Source |
|------|--------|
| Build 1.0.2.1 identity (BLAKE3, PE timestamp, image size) | VIper `crates/viper-layout/src/game.rs` @ `b871b44a`; Vodka `crates/larp-hle/src/mouselook.rs` @ `ad61e457` |
| Image naming `larp-image-<16 hex>.dll` | Vodka `crates/larp-loader/src/prepare.rs` @ `ad61e457` |
| Plugin loading from `mods\` | Vodka `apps/larp/src/mods.rs` @ `ad61e457` |

These are recorded in `crates/game-api/src/builds.rs` and `RESEARCH.md`.

## References only (no code, no data)

open.mp `2b4a69dd`, mtasa-blue `c68c079a`, FiveM `38533233` (whose licence forbids reuse),
4PlayersCoop `2c2bd785`, larpcity/larp `302350cd`, AmericasM `b48d94df` (AGPL-3.0: read for
facts only, cited in RESEARCH.md §11; none of its code, patterns or offsets are used).
The replay window in `crates/secure/src/replay.rs` follows the algorithm of RFC 6479 ("IPsec
Anti-Replay Algorithm without Bit Shifting"); the code is ViceMP's own.

## Rules for adding upstream code

1. Only from licences compatible with GPL-3.0-or-later.
2. Name the origin (repository, path, commit) in the file's module comment and add a row here.
3. Never copy from FiveM, leaked sources, or anything whose licence is unclear.
4. Never commit game files, SDK binaries, keys, or data extracted from the game.
