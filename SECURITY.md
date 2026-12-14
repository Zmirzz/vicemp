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
| Transport | Every packet sealed with ChaCha20-Poly1305 under keys from a `Noise_NX_25519_ChaChaPoly_BLAKE2s` handshake; the server proves its static key, which clients pin or remember (trust on first use) and otherwise refuse; tampered, replayed (960-datagram window) and wrong-address datagrams dropped before the server core sees them; only Query, Info and the cross-version Refuse go in the clear | `crates/secure`, `crates/protocol/src/secure.rs` |
| Handshakes | Global handshake bucket (`network.max_handshakes_per_second`); request padded to 128 bytes, reply 112 (no amplification); unconfirmed handshakes capped at 256 and forgotten after 5 s; confirmed sessions capped at `2 × max_players + 32` and forgotten when silent | `crates/secure` |
| Parsing | Size cap 1200 bytes; exact-length decode; never panics (fuzz-style tests: truncations, bit flips, random snapshot entries); non-finite floats, control characters, unknown kinds/flags/events rejected; varints at most 5 bytes and in shortest form only | `crates/protocol` |
| Values | Coordinates ≤ 1e6, speed ≤ 1000 m/s, quaternion renormalised, unknown flag bits rejected, ids ≠ 0; the same bounds for compressed snapshot states, checked again after a delta is applied, and packed rotations that are no unit quaternion rejected | `crates/protocol/src/types.rs`, `crates/protocol/src/snapshot.rs` |
| Authority | Only an entity's owner may update it; clients cannot create, destroy or reassign entities | `apps/server`, `crates/entities` |
| Rate limits | Per-player packet token bucket; global Hello bucket; global Query bucket (`[query]`); pending password challenges capped at 256; per-player chat bucket (`[chat]`); players joined per IP address (`network.max_players_per_address`, default 4) | `apps/server` |
| Admission | Optional password; ban list by name and address; optional allowlist of names (`server.allowlist`); a ban or allowlist file that does not read stops startup | `apps/server` |
| Server files | Paths the server writes (`allowlist`, `log_file`) must be relative and stay inside the server folder (no `..`, root, drive or `:`); lists are written through a temporary file and a rename | `apps/server` |
| Chat | Lines ≤ 150 bytes from players, ≤ 200 from the server, no control characters; the client also drops `~` (game HUD markup) before drawing; never forwarded as sent (server decides) | `crates/protocol`, `apps/server`, `apps/client/src/chat.rs` |
| Scripts | Separate sandboxed Luau states with memory and time caps; actions that change players or the world need a permission from `resource.toml`; emitted events, export arguments and results carry plain data only (copied, at most 10,000 values, 16 deep) and are capped per call; exports nest at most 8 deep and never run past the deadline of the call that started the chain; an export acts with its own resource's permissions; JSON text at most 256 KiB each way; `[config]` read-only, at most 1000 values and 64 KiB of text; `setInterval` at least 50 ms; stored values bounded in size and count | `crates/scripting` |
| Memory | Reliable send queue capped (overflow disconnects); receive window and reorder buffer bounded; entity count capped; snapshot baselines bounded: the server keeps unacknowledged snapshot states for 64 packets and baselines only for entities in view, the client keeps states for 128 packets and sweeps entities it no longer hears of | `crates/transport`, `crates/entities` |
| Sessions | Random non-zero session id per join; packets with the wrong session dropped; each secure session bound to the address that made it | `apps/server`, `crates/secure` |
| Bandwidth | Per-player send budget per second, shared by snapshot priority so no entity in view starves | `apps/server` |
| Client | Drops snapshot deltas with missing baselines; logs and ignores malformed server data; refuses unknown game builds; refuses a server whose key differs from the pinned or remembered one; remembers keys only in ViceMP's portable folder | `crates/client-core`, `crates/vodka-adapter`, `apps/client/src/known_servers.rs` |
| Server key | Made from OS randomness on first start, written once (never replaced; mode 0600 on Unix), a file that does not read stops the server; the private half is never logged | `apps/server/src/main.rs`, `crates/secure/src/keys.rs` |

## Known weaknesses (accepted for now, tracked in ROADMAP)

- **Trust on first use.** A client that neither pinned the server's key nor joined it before
  takes whatever key answers, so an attacker on the path of that *first* join can pose as the
  server (and see that join's name, password proof and traffic). Later joins are protected. Pin
  the key (`vodka-test.cmd -ServerKey`, `vicemp-bot --server-key`) to close this. Keys are
  remembered per server name as the player typed it, so the same server under another name or
  address is a first join again. A server that loses or replaces its key is refused by every
  client that remembered the old one until each player deletes its line in
  `portable\known_servers.txt`.
- **No client authentication.** Clients have no keys (there are no accounts); the server knows a
  client only by its address and, after joining, its session. The password is the only gate.
- **Password proof** is `SHA-256(password ‖ salt)` with a per-attempt salt, now sent only inside
  the encrypted channel, so an eavesdropper learns nothing from it. The server (or whoever
  impersonates it to a client that did not pin its key, see above) can still brute-force a weak
  password offline from one proof. Do not reuse valuable passwords as server passwords. The salt
  comes from std's randomly keyed SipHash, which is unpredictable enough for a salt but is not a
  CSPRNG; the channel's keys, indices and tokens come from the OS (`getrandom`).
- **Traffic analysis.** Sizes and timing of sealed datagrams are visible: an observer can tell
  joins, chat bursts and movement apart. Nothing is padded except the handshake.
- **Session bound to the address.** A client whose address changes mid-session (NAT rebinding,
  roaming) is dropped and must join again; sessions do not migrate. A spoofed-source handshake
  from a player's address gets a reply sent to that player and expires unconfirmed; it does not
  disturb the player's session.
- **Handshake cost.** Each answered handshake costs the server two X25519 operations; the global
  bucket bounds the CPU a flood can use, but a flood of fresh handshakes from many real addresses
  can keep the bucket empty and delay real joins, as a Hello flood could before.
- **Unauthenticated plaintext frames.** The cross-version Refuse and Info are sent in the clear
  and can be forged by anyone who can send to the client: a client only reads the Refuse (reason
  ProtocolMismatch) before its channel is up, so a forged one can abort a join, nothing more.
  Info answers are not authenticated at all; a server browser must not trust them.
- **No rekeying.** A session uses one pair of keys for its life; with 64-bit counters it never
  runs out, but a key compromised in memory exposes that whole session. A static key compromise
  lets an attacker impersonate the server; it does not expose past sessions (the ephemeral keys
  give forward secrecy).
- **Amplification**: a HandshakeInit is 128 bytes and its reply 112. A plaintext Hello of
  another protocol version (at least 67 bytes) can still draw the cross-version Refuse, which
  carries readable text (70 bytes for a one-digit version, about the smallest Hello); those are
  rate-limited by the Hello bucket. A Query
  must be 512 bytes and its Info answer is cut to fit 512, so queries amplify nothing; they are
  rate-limited separately (`[query]`).
- **Pings are told to every player** (wire event 16), and shown on the console and to scripts.
  They say roughly how far each player is from the server; set `network.pings_every_ms = 0` to
  stop sending them to clients. A ping is measured with the client's help (its Pong) and is
  never used for a decision: a client can delay its answers to look slower, and cannot look
  faster than its real round trip except by guessing the server's exact microsecond timestamp.
- **Queries reveal player names** to anyone who asks. Set `query.player_names = false` to keep
  them private, or `query.enabled = false` to answer nothing.
- **Plausibility over time** uses the server's receipt clock. `[movement]` checks players' own
  characters and logs by default. `[combat]` limits the rate and burst of hits per attacker,
  even across targets, and stops crediting hits after a configurable window. Operators can
  enable rapid health gain logging. Health reports remain client-authoritative. The gain
  check skips initial reports, respawns, maximum-health changes and matching recent server
  health orders. A client can report its character dead to move freely. Other owned entities
  are checked per value.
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
