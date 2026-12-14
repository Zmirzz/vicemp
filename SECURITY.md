# Security

## Reporting

Report vulnerabilities privately through the repository's security advisory page, not in public
issues. Include a reproduction. There is no bounty.

## Threat model

Servers are run by anyone; clients connect to servers they may not trust; anyone on the
internet can send datagrams to a server. So:

1. **Every datagram and every client-reported value is untrusted.** Both sides.
2. **A server must never be able to run code on a client.** Clients never load native binaries,
   scripts or other code delivered by a server. When resources exist (Phase 3), client-side
   scripts will run sandboxed with explicit permissions and resource limits, and native code will
   never be downloadable.
3. **No contact with official services.** ViceMP never talks to Rockstar or Xbox services, and
   Vodka keeps the title offline (RESEARCH.md §3.3).

## Players' existing setups

ViceMP must never affect a player's singleplayer saves, settings, cache, mods or launcher
settings (ARCHITECTURE.md D9). It is portable: test runs keep everything under `portable\`
(`scripts/vodka-test.cmd`), and the plugin refuses multiplayer unless that data folder is in
use (`save_isolation`, RESEARCH.md §3.4).

## What is enforced today

| Area | Measure | Where |
|------|---------|-------|
| Parsing | Size cap 1200 bytes; exact-length decode; never panics (fuzz-style tests: truncations, bit flips, random snapshot entries); non-finite floats, control characters, unknown kinds/flags/events rejected; varints at most 5 bytes and in shortest form only | `crates/protocol` |
| Values | Coordinates ≤ 1e6, speed ≤ 1000 m/s, quaternion renormalised, unknown flag bits rejected, ids ≠ 0; the same bounds for compressed snapshot states, checked again after a delta is applied, and packed rotations that are no unit quaternion rejected | `crates/protocol/src/types.rs`, `crates/protocol/src/snapshot.rs` |
| Authority | Only an entity's owner may update it; clients cannot create, destroy or reassign entities | `apps/server`, `crates/entities` |
| Rate limits | Per-player packet token bucket; global Hello bucket; global Query bucket (`[query]`); pending password challenges capped at 256; per-player chat bucket (`[chat]`); players joined per IP address (`network.max_players_per_address`, default 4) | `apps/server` |
| Admission | Optional password; ban list by name and address; optional allowlist of names (`server.allowlist`); a ban or allowlist file that does not read stops startup | `apps/server` |
| Server files | Paths the server writes (`allowlist`, `log_file`) must be relative and stay inside the server folder (no `..`, root, drive or `:`); lists are written through a temporary file and a rename | `apps/server` |
| Chat | Lines ≤ 150 bytes from players, ≤ 200 from the server, no control characters; the client also drops `~` (game HUD markup) before drawing; never forwarded as sent (server decides) | `crates/protocol`, `apps/server`, `apps/client/src/chat.rs` |
| Scripts | Separate sandboxed Luau states with memory and time caps; actions that change players or the world need a permission from `resource.toml`; emitted events, export arguments and results carry plain data only (copied, at most 10,000 values, 16 deep) and are capped per call; exports nest at most 8 deep and never run past the deadline of the call that started the chain; an export acts with its own resource's permissions; JSON text at most 256 KiB each way; `[config]` read-only, at most 1000 values and 64 KiB of text; `setInterval` at least 50 ms; stored values bounded in size and count | `crates/scripting` |
| Memory | Reliable send queue capped (overflow disconnects); receive window and reorder buffer bounded; entity count capped; snapshot baselines bounded: the server keeps unacknowledged snapshot states for 64 packets and baselines only for entities in view, the client keeps states for 128 packets and sweeps entities it no longer hears of | `crates/transport`, `crates/entities` |
| Sessions | Random non-zero session id per join; packets with the wrong session dropped | `apps/server` |
| Bandwidth | Per-player send budget per second, shared by snapshot priority so no entity in view starves | `apps/server` |
| Client | Logs and ignores malformed server data; refuses unknown game builds; a snapshot delta whose baseline it does not hold is dropped and counted, never guessed | `crates/client-core`, `crates/vodka-adapter` |

## Known weaknesses (accepted for now, tracked in ROADMAP)

- **No encryption or integrity protection.** Traffic can be read and, by an on-path attacker,
  modified or injected. Do not reuse valuable passwords as server passwords.
- **Session hijack by address spoofing** is possible for an attacker who can spoof the client's
  source address and learn the session id (it travels in clear).
- **Password proof** is `SHA-256(password ‖ salt)` with a per-attempt salt. It keeps the
  password off the wire but an observer can brute-force weak passwords offline from one exchange.
  The salt comes from std's randomly keyed SipHash, which is unpredictable enough for a salt but
  is not a CSPRNG. A real key exchange (e.g. Noise) is a Phase 4 item.
- **Amplification**: a Hello is at least 67 bytes. Challenge (36 bytes) is smaller; a Refuse
  carries readable text and can be up to ~1.5× the Hello (e.g. the build-mismatch text); Welcome
  and its join events are sent only after every check passes. Hellos are globally rate-limited,
  which bounds the reflected traffic, but a spoofed-source flood still gets replies. A Query must
  be 512 bytes and its Info answer is cut to fit 512, so queries amplify nothing; they are
  rate-limited separately (`[query]`).
- **Pings are told to every player** (wire event 16), and shown on the console and to scripts.
  They say roughly how far each player is from the server; set `network.pings_every_ms = 0` to
  stop sending them to clients. A ping is measured with the client's help (its Pong) and is
  never used for a decision: a client can delay its answers to look slower, and cannot look
  faster than its real round trip except by guessing the server's exact microsecond timestamp.
- **Queries reveal player names** to anyone who asks. Set `query.player_names = false` to keep
  them private, or `query.enabled = false` to answer nothing.
- **Plausibility over time** is checked only for players' own characters' movement
  (`[movement]`), by default only logged since the game's real speeds are not measured. A client
  can report its character dead to move freely, and can move at up to `max_speed`. Other
  entities it owns, and health over time, are checked per value only.
- **Name impersonation**: names are unique only ignoring ASCII case, and Unicode look-alikes are
  allowed.
- **Bans are by name and address only.** There are no accounts: a banned player can come back
  under another name from another address. A shared address (NAT, a café) bans everyone behind it.
- **The allowlist is by name only.** Without accounts anyone who knows an allowed name can join
  under it while its owner is away. Combine it with a `password` for a private server.
- **The per-address cap counts IP addresses.** One person with several addresses gets past it,
  and players behind one shared address (NAT, a café, carrier-grade NAT) share the cap. Without
  a password a forged Hello joins a player at the forged address until it times out
  (`network.timeout_ms`), so an attacker who can spoof source addresses can use up another
  address's cap (and server slots) for that long; Hellos are rate-limited globally.
- **The log file** (`server.log_file`) holds player names, addresses and chat. Treat it as
  personal data: keep it private and delete old logs. The server only appends; it never rotates
  or trims the file.

## Rules for contributors

- No `unsafe` without a `SAFETY:` comment; `unsafe_op_in_unsafe_fn` is denied workspace-wide.
- New wire fields come with bounds and a test that malformed input is rejected.
- No code path may load or execute data received from the network.
- Never commit game files, keys, tokens or SDK binaries.
