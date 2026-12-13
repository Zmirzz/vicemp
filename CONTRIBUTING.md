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
own `mods\` folder and never test with your normal data folder. Run it through the test
launcher, which keeps everything Vodka writes under `<ViceMP>\portable\`:

```bat
cargo build --release -p vicemp-client
scripts\vodka-test.cmd [the arguments you normally give vodka.exe]
```

`vodka.exe` and the game folder are read (never written) from the Vodka launcher's settings
(`%APPDATA%\app.skuza.vodka\launcher-config.json`: `larpExe`, `gameDir`); set `VODKA_EXE` or
`LARP_GAME_DIR` to override them. The launcher's `dataDir` and `cacheDir` are never used.

It always sets, overriding your environment:

| Variable | Folder | Holds |
|----------|--------|-------|
| `LARP_DATA_DIR` | `portable\data` | saves and Vodka settings of the test profile (starts with no save) |
| `LARP_CACHE_DIR` | `portable\cache` | shader and image cache; the first run rebuilds it, which is slow |
| `LARP_MODS_DIR` | `portable\mods` | `vicemp.dll` (copied there) and `vicemp.log` |

`VICEMP_PORTABLE` moves the portable folder; it is refused inside the Vodka launcher's folder.
To skip the slow first run you may copy your own Vodka cache into `portable\cache` yourself
(it holds only data Vodka can rebuild); the script never does it for you. It refuses to run if
`vicemp.dll` is in Vodka's own `mods\` folder. Before a run it prints `vodka.exe config`, so you can check
the data folder is the test one. The plugin itself keeps multiplayer off unless `LARP_DATA_DIR`
holds the marker file the launcher creates (`apps/client/src/lib.rs`, `save_isolation`).

As an extra safety net before your first test, copy your normal saves folder somewhere safe.
Saves are in `<data>\<title id>\saves`. If you start Vodka directly, `vodka.exe config` shows
`<data>`; if you start it through a launcher, the launcher chooses it (the Vodka launcher uses
`%APPDATA%\app.skuza.vodka\data`), so look there.

Other mods in Vodka's own `mods\` folder still load in test runs; they use the test data folder
too.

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
ARCHITECTURE.md §1 with their reason. Protocol changes update `docs/protocol/wire-v1.md` in the
same commit.
