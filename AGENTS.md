# Instructions for AI agents and automated contributors

Read this before changing anything. CONTRIBUTING.md applies too; where they differ, this is stricter.

## Hard rules

1. **Do not invent game facts.** No native names, hashes, addresses, RVAs, signatures, struct
   offsets or behaviour unless you can cite the exact file and commit you read it in, or a
   recorded experiment. If you cannot cite it, return `GameError::Unsupported` and say so.
2. **Do not claim it works in the game** unless it ran in the game and the result is in
   COMPATIBILITY.md §5. Mock and simulation results are only network results.
3. **Do not hook** a site without a prologue check, and never `look_pull` (RVA 0xE4E3D0): Vodka
   hooks it by default (RESEARCH.md §3.2).
4. **Do not hide failures.** No `#[ignore]`, no weakened assertions, no deleting tests to pass CI.
   If a test fails, report it with the output.
5. **Do not add gameplay** (roleplay, economy, jobs, housing, inventory, progression) or a
   launcher, master server or official-service integration unless the roadmap phase says so.
6. **Do not load code from the network**, and never let the server push native code to clients.
7. **Do not add proprietary material**: game files, extracted data, SDK binaries, keys.
8. **Do not let `vicemp-game-api-mock` reach `apps/client`.**
9. **Do not block the game thread.** Use `GameThreadQueue`.
10. **Never risk the player's saves.** Game runs go through `scripts/vodka-test.cmd`; never
    weaken `save_isolation` in `apps/client` or start a session without it, and never write to
    a save folder or instruct a user to test with their normal data folder.

## Where things are

- Wire format: `crates/protocol`, spec `docs/protocol/wire-v1.md` (update both together).
- Server logic: `apps/server/src/lib.rs` (sans-IO; test through `tests/integration`).
- Game boundary: `crates/game-api`; the only real adapter is `crates/vodka-adapter`.
- Research and evidence: RESEARCH.md, COMPATIBILITY.md.

## Before you finish

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

State in your summary what you verified, how, and what you did not verify.
