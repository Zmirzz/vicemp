# ViceMP architecture

ViceMP is a general-purpose multiplayer platform: a dedicated server, a client plugin and a
wire protocol. It is not a gamemode. Gameplay (roleplay, economy, missions, anything else)
belongs to sandboxed server resources (ROADMAP Phase 3).

Status markers used here: **[built]** exists and is tested; **[designed]** decided but not
written; **[open]** not decided.

## 1. Decisions

| # | Decision | Why |
|---|----------|-----|
| D1 | **Separate workspace**, not a fork of ReVIvedMP. Transport pieces ported with attribution. | ReVIvedMP is a co-op build whose protocol, ids and limits (u8 players, 16 max, robbery/wanted events) are gameplay-shaped, and whose client reaches the game through 8k lines of direct `viper-rt` calls and global mailboxes. Its sans-IO transport is good and small. RESEARCH.md §4. |
| D2 | **GPL-3.0-or-later.** | The ported code (ReVIvedMP) and the host (Vodka/larp) are GPL-3.0-or-later. |
| D3 | **Sans-IO cores.** Server, client session and transport take bytes + time, return bytes. | Deterministic tests with a virtual clock, latency and loss; no sockets or threads in logic. |
| D4 | **Server authority over existence, ownership, interest, time; owners simulate.** | The game simulates physics on the client; the server cannot. §5. |
| D5 | **All game access through `GameApi`**, capability-gated, with explicit `Unsupported`. | Only verified operations get implemented; everything else fails loudly. §4. |
| D6 | **No game access is implemented yet.** The Vodka adapter only identifies the build. | No hook or native has been verified under Vodka by this project. COMPATIBILITY.md. |
| D7 | **Std UDP, no Tokio** in the server for now. | One socket, one loop; Tokio adds nothing until there is concurrent I/O (HTTP query, master server). Revisit then. |
| D8 | **Server scripting in Luau** (2026-12-13; was deferred). One sandboxed Luau state per resource (mlua, `crates/scripting`), with a memory cap and a time budget per call through Luau's interrupt. Scripts only queue actions the server applies; they never touch its state directly. | Luau has the sandbox and interrupt built in (RESEARCH.md §7), which "scripts run with resource limits" needs; Lua 5.4 would need both added. The action queue keeps the sans-IO server testable with scripts. `docs/scripting.md`. |
| D9 | **Portable, and never touch an existing setup.** ViceMP keeps its own settings, saves, cache, mods and (later) launcher under its own folder (`portable\`), and never writes to a player's Vodka data, cache, mods folder or launcher settings. Reading them (to find `vodka.exe` and the game, or to import settings by copying when the player asks) is the most it does. | A working Vodka setup is hard for players to get right; ViceMP must not be able to break their singleplayer saves or settings. RESEARCH.md §3.4. |
| D10 | **The game side goes through VISE, bundled, over the ScriptHook VI plugin ABI.** ViceMP hooks no game code itself: the frame tick and native calls come from the ScriptHook VI plugin ABI (`tick_register`, natives by name), served by VISE's MIT clean-room host. ViceMP builds VISE unmodified from a pinned commit and ships it in its portable `mods` folder, started by its own loader (`vicemp_vise.dll`), never by VISE's `xinput1_4.dll` proxy beside the runner (D9). | Vodka cannot share a hook site, and a second hook on `script_call` would clash with players who run a script host. The ABI table layout matches ScriptHook VI's through `ped_create` (checked offset by offset against `sdk/compat/shvi/shvi.h`); VISE stubs `script_native_task` and object pins, so weapon gifts are off. Pinning one version means everyone runs what was tested. ScriptHook VI (GPL) was the host until 2026-12-15, when its repository went offline. RESEARCH.md §9; VISE not yet run under Vodka. |
| D11 | **Client scripts are local and opt-in.** A separate Luau worker reads `client.lua` from the client's portable folder. It receives copies of session data through a one-slot, nonblocking channel and exposes read-only snapshots and bounded logging. | The client can expose session data to local extensions while keeping script execution and disk I/O off the game and network threads. The wire protocol carries data only. |

## 2. Components

```
                     ┌──────────── dedicated server (apps/server) ─────────────┐
                     │ main.rs: UdpSocket loop, config, key, stdin, metrics     │
                     │ secure::ServerEndpoint: handshakes, seal / open          │
                     │ lib.rs : Server (sans-IO)                                │
                     │   sessions ─ handshake ─ rate limits ─ timeouts          │
                     │   entities::Registry ─ InterestGrid ─ snapshots          │
                     └───────────────▲───────────────────────────┬─────────────┘
                                     │ UDP v3, sealed (Noise NX) │
┌────────────────────────────────────┴───────────────────────────▼─────────────┐
│ client plugin vicemp.dll (apps/client), a VISE (ShVI ABI) plugin (D10)       │
│  network thread: client-core::ClientSession (sans-IO) + UdpSocket  [designed]│
│  game thread   : VISE tick → GameThreadQueue → GameApi             [designed]│
│  today         : identifies the build; the tick only counts           [built]│
└──────────────────────────────────────────────────────────────────────────────┘
```

| Crate | Role | Status |
|-------|------|--------|
| `crates/protocol` | Wire types, codec, packet framing, events, validation | built |
| `crates/transport` | Connection (acks, reliable ordered events), clock sync, interpolation, token bucket | built (ported) |
| `crates/secure` | Secure channel (sans-IO): Noise NX handshake, sealing, replay window, server key; wraps the server core and the client session | built; not yet run in the game |
| `crates/entities` | Entity registry, ownership, orphan migration, interest grid | built |
| `crates/game-api` | `GameApi` trait, capabilities, known builds, game-thread job queue | built |
| `crates/game-api-mock` | **Test-only** fake game | built |
| `crates/vodka-adapter` | Detects the Vodka-mapped title image and reads its PE identity | built (Windows) |
| `crates/scripthook` | Checked binding to the ScriptHook VI plugin ABI (through `native_exists`), named natives, tick counter, lock-free sample slot | built; not yet run in the game |
| `crates/client-core` | Client session state machine driving a `GameApi` | built, tested against the mock only |
| `apps/server` | Dedicated server binary + sans-IO core | built |
| `apps/client` | `vicemp.dll` plugin: `DllMain`, `shvi_plugin_load` | built; run under Vodka (COMPATIBILITY.md §5), not yet as a ScriptHook VI plugin |
| `tools/bot` | Simulated UDP clients backed by the mock | built |
| `tests/integration` | Multi-client simulations (virtual clock, latency, loss) | built |

## 3. Threads (client)

- `DllMain` does nothing but `CreateThread`. Loader-lock rules forbid more.
- The plugin thread waits (up to 10 minutes) for Vodka to map `larp-image-*.dll`, then identifies it.
- **[designed]** A network thread owns the socket and `ClientSession`. It never touches game
  memory. Everything game-side becomes a job on `GameThreadQueue`.
- **[designed]** A game-thread tick drains the queue with a time budget (at least one job per run
  so the queue always moves). Where that tick comes from is **[open]**: the obvious site
  (`look_pull`, RVA 0xE4E3D0) is already hooked by Vodka. COMPATIBILITY.md §3.
- Nothing blocks in frame-critical code: the queue is bounded and non-blocking; a full queue
  drops the job with an error.

## 4. GameApi rules

`crates/game-api/src/lib.rs`. Every adapter:

1. Reports a `CapabilitySet`. A capability is set only when the operation is verified on the
   detected build by a reproducible test (COMPATIBILITY.md records it).
2. Returns `GameError::Unsupported` for everything else. The trait's default methods already do.
3. Refuses unknown builds (`UnsupportedBuild`) instead of guessing addresses.
4. Runs game calls only on the game thread; callers on other threads go through `GameThreadQueue`.
5. Never loads code delivered by a server.

`client-core` checks capabilities before calling and logs each `Unsupported` once, so a client
on an incomplete adapter joins, receives state and keeps working with whatever the game supports.

## 5. Authority

- **Server-owned**: sessions, player ids, the entity registry (ids, kind, model, world),
  ownership, interest, world time, weather. Clients cannot create or destroy entities.
- **Owner-simulated**: each entity has exactly one owner, the server or a player. A player's
  character is always owned by that player. The owner's client simulates the entity in its game
  and sends StateUpdate; the server accepts state **only from the owner**, validates every field
  (finite, bounded coordinates and speed, normalised rotation, known flags) and relays it.
- **Server-owned entities with no simulator** (orphans): every second the server offers each one
  to the nearest player in the same world within `interest_radius` who has reported a state; that player becomes owner.
- **Leaving**: a player's character is destroyed; everything else they owned becomes an orphan.
- **Not yet enforced** (ROADMAP Phase 4): plausibility over time (teleport/speed checks between
  updates), per-entity world consistency. The server validates each value, not each trajectory.

## 6. Replication

- Reliable ordered events: joins, leaves, spawns, despawns, ownership, time, weather.
- Unreliable snapshots: newest state of each visible entity, by accumulated priority (nearer
  gains faster, sending resets it), within a per-player byte budget (`max_send_bytes_per_second`).
  Entries are quantised and, where the player acknowledged an earlier state of the entity, sent
  as a delta from it (`protocol::snapshot`, `transport::delta`; wire spec "Snapshot entries").
- Interest: a uniform grid; an entity is visible within `interest_radius` in the same world, up
  to `max_visible_entities`. Leaving range despawns it for that client.
- Clients interpolate remote entities ~100 ms behind using the clock offset from Ping/Pong
  (`transport::interp`, nlerp for rotation).

## 7. Server operation

- Configuration: `server/server.toml` (every key optional, unknown keys refused).
- Logging: `tracing`, `RUST_LOG` filter. A metrics line every 30 s (packets and bytes in/out,
  malformed, rate-limited, rejected updates, refusals, joins, leaves; secure sessions, handshakes,
rejected and replayed sealed datagrams).
- Shutdown: `quit`/`exit` on stdin sends Bye to every player. EOF on stdin does not stop the
  server, so it can run detached. There is no Ctrl+C handler yet: Ctrl+C ends the process and
  clients notice by timeout.
- Direct connect is the only discovery. A master server, if ever built, stays optional (ROADMAP).

## 8. What is deliberately absent

Launcher, master server, resources/scripting, voice, chat UI, vehicles/weapons sync, any
gameplay system, client authentication (there are no accounts). Each has a ROADMAP entry or a
SECURITY.md note.
