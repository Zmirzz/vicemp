# Contributing

## Build and test

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

Run a local server and two simulated clients:

```sh
cargo run --release -p vicemp-server -- --config server/server.toml
cargo run --release -p vicemp-bot -- --server 127.0.0.1:7788 --count 2 --build b99f876b74d4a77f
```

The client plugin (`apps/client`, `vicemp.dll`) builds on Windows only. **ViceMP is portable
and never touches your existing Vodka setup** (ARCHITECTURE.md D9): never put it in Vodka's
own `mods\` folder and never test with your normal data folder. Everything a test run writes
stays under `<ViceMP>\portable\` (git-ignored; `VICEMP_PORTABLE` or `-Portable` moves it, but
never into the Vodka launcher's folder).

```bat
cargo build --release -p vicemp-client -p vicemp-vise-loader
scripts\build-vise.cmd                  (once: build the bundled VISE)
scripts\import-settings.cmd              (optional, once: copy your Vodka settings in)
scripts\vodka-test.cmd -DryRun           (show what would run)
scripts\vodka-test.cmd                   (start the game)
```

**Importing your settings** (`scripts/import-settings.ps1`) copies, only when you run it, your
Vodka launch options (`portable\launch.json`), Vodka `settings.ini` and keybinds
(`portable\bindings.ini`); `-IncludeCache` also copies the shader cache (large, but it saves a
slow first run). `-From LarpCity -LarpCityRoot <your Larp folder>` imports a LarpCity
`settings.ini` (Vodka ignores keys it does not know); LarpCity's `controls.ini` cannot be
imported, its format differs. Your files are only read, saves are never imported, earlier
imports are kept unless you pass `-Force`, and `-DryRun` shows what would be copied.

**VISE** (ARCHITECTURE.md D10), an MIT clean-room host of the ScriptHook VI plugin ABI, is
bundled: `scripts/build-vise.ps1` clones it at the pinned commit (`-Url` or `VICEMP_VISE_URL` for
a mirror; the hash is still checked), refuses a modified checkout, builds it with Visual Studio
2022/2026 or its Build Tools (MSVC, CMake, Ninja), runs its 74 tests and assembles
`target\vise\bundle\vise`: `vise_core.dll`, the build profile and native map for 1.0.2.1,
ViceMP's `vise.ini` (story-save hooking off), every licence the binary needs and `SOURCE.txt`
(commit, hashes). VISE's `xinput1_4.dll` proxy, menu and other plugins are left out. The test
launcher copies the bundle into `portable\mods\vise` with ViceMP's loader `vicemp_vise.dll` (it
starts VISE with that folder as its root); `-NoVise` runs without it. ScriptHook VI itself was the
host until its repository went offline on 2026-12-15. `-ReadPlayer`
turns on the read-only player read experiment (position and rotation in `vicemp.log`).
`-SpawnPed` creates one ped 2 m from the player once a save is loaded, watches it for 10 s and
deletes it (each step in `vise.log`, the stage reached in `vicemp.log`); the two may be combined.
Two copies of the game on one PC: `scripts\new-portable.cmd -To portable2` copies ViceMP's portable
folder (test saves, cache, launch options, key bindings; ~19 GB), then start
`scripts\vodka-test.cmd` and `scripts\vodka-test.cmd -Portable portable2`. Each copy writes only its
own folder. The second rebuilds its pipelines slowly while the first runs.
Two players on one PC: start the server (`target\release\vicemp-server.exe --config server\server.toml`),
then `scripts\vodka-test.cmd -Server 127.0.0.1:7788 -Name alpha` and
`scripts\vodka-test.cmd -Portable portable2 -Server 127.0.0.1:7788 -Name bravo`. Once a save is
loaded each copy joins, sends its player's position and shows the other player as a `cs_mandy` ped
moved at most twice a second and turned to face where they face (`apps/client/src/session.rs`;
progress in each copy's `vicemp.log`). Hurting the other player's ped hurts that player in their
own game, within the `[combat]` limits of `server.toml`; the server's time of day and `weather`
apply to both. Everything between them is encrypted (`crates/secure`): the server makes
`server\server.key` on its first start and logs its public key (`server key ...`). The first join
to a server trusts that key and remembers it in `portable\known_servers.txt`; later joins refuse
a server with another key. `-ServerKey <64 hex digits>` pins it instead. A
script host already in the runner (`xinput1_4.dll` or `vise_core.dll` beside `vodka.exe`, or
`ScriptHookVI.dll` in Vodka's own `mods\`) stops the launcher: it would start a second one.

**Local client scripts.** Add a UTF-8 `client.lua` to the portable folder you are using and
pass `-ClientScripts` alongside `-Server`. `-DryRun` shows whether the opt-in flag would be
set. See [the sandbox API and example](docs/scripting.md#local-client-scripts). This path
has been built and tested with mocked game state. Verification in a running game is pending.

**The test launcher** (`scripts/vodka-test.ps1`) starts the game as the Vodka launcher's Play
does (same command and options, mirrored from Vodka v0.7.0 `launcher/src-tauri/src/process.rs`),
with options from `portable\launch.json`, else read from the Vodka launcher's settings. It
always sets, overriding your environment:

| Variable | Folder | Holds |
|----------|--------|-------|
| `LARP_DATA_DIR` | `portable\data` | test saves (none at first) and Vodka `settings.ini` |
| `LARP_CACHE_DIR` | `portable\cache` | shader and image cache; rebuilt on the first run unless imported |
| `LARP_MODS_DIR` | `portable\mods` | the loader `vicemp_vise.dll` and its `vicemp_vise.log`, the VISE bundle in `vise\` with the plugin as `vise\plugins\vicemp.asi` (copied there), `vise\vise.log`, `vise\plugins\vicemp.log`; with `-NoVise`, `vicemp.dll` and `vicemp.log` |
| `LARP_MNK_BINDINGS` | `portable\bindings.ini` | keybinds; Vodka writes defaults if missing and saves rebinds here |

Not applied in test runs: the MFG unlocker (the Vodka launcher writes a file beside `vodka.exe`
for it). The launcher refuses to run if `vicemp.dll` is in Vodka's own `mods\` folder or if
native mods are disabled. The plugin keeps multiplayer off unless `LARP_DATA_DIR` holds the
marker file the launcher creates (`apps/client/src/lib.rs`, `save_isolation`). Other mods in
Vodka's own `mods\` folder still load in test runs, with the portable folders.

As an extra safety net before your first test, back up your saves: `<data>\7952987A\saves`,
where `<data>` is the Vodka launcher's data folder (`%APPDATA%\app.skuza.vodka\data`), or,
without the launcher, what `vodka.exe config` shows.

## Rules

- **Verified game facts only.** Never add a game function, native, address, signature or memory
  layout without a source (file and commit, or a reproducible experiment on a named build).
  Record it in COMPATIBILITY.md. Unverified operations return `GameError::Unsupported`.
- **No speculative hooks.** A hook site needs prologue checks, a reason, and a note on conflicts
  with Vodka's own hooks (RESEARCH.md §3.2).
- **Untrusted input.** Every new wire field gets bounds and a rejection test.
- **No blocking on the game thread.** Game work goes through `GameThreadQueue`.
- **Mocks stay in tests.** `vicemp-game-api-mock` must never be a dependency of `apps/client`
  (CI checks this).
- **No gameplay systems** in the platform (roleplay, economy, jobs, inventory, progression).
  Those belong in server resources.
- **No proprietary files**: no game files, assets, SDK binaries or keys, ever.
- **Licences**: GPL-3.0-or-later. Adapted code names its origin and is listed in UPSTREAM.md.
- **Never hide a failing test**; do not mark tests `#[ignore]` to get CI green.
- **Honest status**: don't claim something works in the game unless it was run in the game and
  recorded.

## Commits and reviews

Small commits, one concern each, with a message that says why. Architectural decisions go in
ARCHITECTURE.md §1 with their reason. Protocol changes update `docs/protocol/wire.md` in the
same commit.
