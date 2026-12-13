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

The client plugin (`apps/client`, `vicemp.dll`) builds on Windows only. To try it, copy
`target/release/vicemp.dll` into Vodka's `mods\` folder. It currently only identifies the
game build and logs to `vicemp.log`.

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
