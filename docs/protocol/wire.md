# ViceMP wire protocol, version 5

Status: **draft, unstable**. The protocol changes freely until the first tagged release; after that
any incompatible change bumps `PROTOCOL_VERSION`. Source of truth: `crates/protocol`. If this
document and the code disagree, the code wins and this document has a bug.

Framing, the `seq`/`ack`/`ack_bits` scheme and the piggy-backed reliable part are adapted from
ReVIvedMP `crates/revived-proto` (GPL-3.0-or-later) at commit
`60ea182faa435df8e221008595c40b3746dcb779`. Messages, events and limits are ViceMP's own.

## Transport

- UDP, one message per datagram, at most **1200 bytes** (`MAX_DATAGRAM`) so datagrams fit the
  common path MTU without IP fragmentation. A packet (the header and body below) is at most
  **1164 bytes** (`MAX_PACKET`), so it still fits once sealed (36 bytes, `SEAL_OVERHEAD`).
- **Every packet travels sealed** in the secure channel (kinds 13-15, "Secure channel" below),
  except three frozen plaintext frames: Query (11), Info (12) and the cross-version Refuse (4).
  The packet layouts below are what a sealed datagram carries once opened.
- All integers little-endian. Floats IEEE-754; **non-finite floats are rejected** on decode.
- `var`: LEB128 unsigned varint (7 bits a byte, low first, high bit = more), 1 to 5 bytes, at
  most `u32::MAX`, shortest form only (a redundant zero last byte is rejected). `svar`: a signed
  value zigzag-mapped (0, −1, 1, −2, … → 0, 1, 2, 3, …) and sent as `var`.
- Strings: `u8` byte length + UTF-8; control characters rejected; each field has its own limit.
- Blobs: `u16` byte length + bytes.
- A decoder must consume the datagram exactly; trailing bytes are an error.
- Decoding never panics. Every malformed input is an error and the datagram is dropped.

## Header (20 bytes)

| Offset | Type  | Field      | Notes                                                        |
|-------:|-------|------------|--------------------------------------------------------------|
| 0      | u32   | magic      | `b"VMP1"` read little-endian                                 |
| 4      | u16   | protocol   | `1`                                                          |
| 6      | u8    | kind       | message kind, table below                                    |
| 7      | u8    | flags      | bit 0 = reliable part follows; other bits must be 0          |
| 8      | u32   | session    | 0 before Welcome; afterwards the session id Welcome carried  |
| 12     | u16   | seq        | sender's packet sequence number (wraps)                      |
| 14     | u16   | ack        | newest `seq` received from the peer                          |
| 16     | u32   | ack_bits   | bit *n* set = packet `ack - 1 - n` was received              |

### Reliable part (present when flags bit 0)

```
u8 count            1..=8 (MAX_RELIABLE_PER_PACKET)
count × { u16 rseq; blob event (≤ 1024 bytes, MAX_EVENT_LEN) }
```

Reliable events are delivered **in order, exactly once** per connection. A sender keeps at most
8 unacknowledged events in flight and resends them on later packets until the packet that
carried them is acknowledged. The receiver accepts `rseq` within a 32-event window of the next
expected one and buffers out-of-order events. More than 1024 queued events on one connection is
a fatal condition (`QueueFull`) and the server disconnects that player.

## Messages

| Kind | Name        | Dir | Body                                                                                   |
|-----:|-------------|-----|----------------------------------------------------------------------------------------|
| 1    | Hello       | c→s | `u16×3 client_version`, `str name (≤32)`, `[u8;8] game_build`, `[u8;32] password_proof` |
| 2    | Challenge   | s→c | `[u8;16] salt`                                                                         |
| 3    | Welcome     | s→c | `u16 player (≠0)`, `u8 tick_rate (≠0)`, `u64 server_time_us`, `u16 max_players`         |
| 4    | Refuse      | s→c | `u8 reason`, `str text (≤200)`                                                         |
| 5    | StateUpdate | c→s | `u64 client_time_us`, `u8 n (≤8)`, `n × { u32 net_id; Transform }`                     |
| 6    | Snapshot    | s→c | `u64 server_time_us`, `u8 n (≤16)`, `n × SnapshotEntry` (compressed; see below)         |
| 7    | Ping        | any | `u64 t0` (sender's clock)                                                              |
| 8    | Pong        | any | `u64 t0` (echoed), `u64 t1` (answerer's clock)                                         |
| 9    | Events      | any | empty; the packet exists to carry its reliable part                                    |
| 10   | Bye         | any | `u8 reason` (leave reasons below)                                                      |
| 11   | Query       | any→s | `u32 token`, then zero bytes so the datagram is exactly 512 bytes (`QUERY_LEN`)      |
| 12   | Info        | s→any | `u32 token`, `u16×3 version`, `u8 password (0/1)`, `u16 players`, `u16 max_players`, `[u8;8] required_build` (zero: any), `str name (≤64)`, `u8 n`, `n × str player (≤32)` |
| 13   | HandshakeInit  | c→s | secure channel; own layout, below                                                   |
| 14   | HandshakeReply | s→c | secure channel; own layout, below                                                   |
| 15   | Sealed      | any | secure channel: one encrypted packet of kinds 1-10; own layout, below                    |

### Transform (54 bytes)

Used by StateUpdate and EntitySpawn. Snapshot sends the compressed form in "Snapshot entries".

```
f64×3 pos        world metres; |v| ≤ 1e6 each
f32×4 rot        quaternion x,y,z,w; must be near unit length, renormalised on decode
f32×3 vel        metres/second; |vel| ≤ 1000
u16   flags      bit 0 PAUSED, bit 1 DEAD; actions (the owner's game's report): bit 2 SHOOTING,
                 bit 3 MELEE, bit 4 RUNNING, bit 5 SPRINTING, bit 6 JUMPING, bit 7 RELOADING;
                 unknown bits rejected
```

The coordinate frame is the game's world frame **as reported by the game adapter**. No adapter
reports positions yet (see `COMPATIBILITY.md`), so the axis convention is not yet verified.

### Snapshot entries

Snapshot entries are compressed: states are quantised, and an entity the client has already
acknowledged a recent state of is sent as a **delta** from that state.

```
var   net_id      ≠ 0
var   age_ms      ≤ 65535; ms between the server receiving this state and server_time_us
u8    base        0 = QTransform follows; 1..=64 = Delta follows, from this entity's state in
                  the packet whose seq is (this packet's seq − base), wrapping
QTransform (24 bytes, when base = 0):
  i32×3 pos       millimetres; |v| ≤ 1 000 000 000 (= 1e6 m)
  u32   rot       "smallest three" quaternion, below
  i16×3 vel       1/32 m/s; |vel| ≤ 32000 (= 1000 m/s)
  u16   flags     as in Transform; unknown bits rejected
Delta (when base ≥ 1):
  u8    mask      bit 0 pos, bit 1 rot, bit 2 vel, bit 3 flags; other bits must be 0
  svar×3 pos      if bit 0: change in millimetres
  u32   rot       if bit 1: the new rotation
  svar×3 vel      if bit 2: change in 1/32 m/s
  u16   flags     if bit 3: the new flags
```

A field left out of a delta is unchanged. The result of a delta must satisfy the same bounds as
a QTransform, or the datagram is rejected.

**Rotation** (`rot`): bits 30–31 hold the index (0 = x … 3 = w) of the component with the largest
magnitude, which is left out; the quaternion is negated first if needed so that component is
positive (the same rotation). The other three, in index order, take bits 20–29, 10–19 and 0–9,
each `round(c × 511 / (1/√2)) + 511` in 0..=1022 (1023 is rejected). The receiver rebuilds the
left-out component as `√(1 − a² − b² − c²)`; three components whose squares sum above 1 are
rejected.

**Precision.** Positions are within 0.5 mm per axis of the server's state, velocities within
1/64 m/s per axis (up to 1/16 m/s within 1% of the 1000 m/s cap, where the server scales an
over-long vector down), rotations within 0.3° (bound; the worst of 20 000 random rotations in
`crates/protocol/src/snapshot.rs` was 0.23°). Flags are exact. The states carried in
EntitySpawn and StateUpdate are not quantised.

**Baselines.** The server keeps, per player, the quantised states each snapshot packet carried
until that packet is acknowledged (`ack`/`ack_bits`); an entity's newest acknowledged state is
its baseline. It sends a delta only from a baseline at most 64 packets (`MAX_BASELINE_AGE`)
older than the packet being built, and only when the delta is smaller than the full state;
otherwise, and for an entity with no acknowledged state, it sends the QTransform. Positions and
velocities are integers by then, so the client rebuilds exactly the server's state.

The client keeps every state it resolves, by entity and packet `seq`, for 128 packets, whether or
not the entity is spawned for it, and resolves every Snapshot its connection accepts (including
late ones). Since a baseline only ever comes from a packet the client accepted, and every entry
of such a packet was resolved, each delta's baseline is in the client's history. A delta whose
baseline is missing anyway is dropped (and counted); the rest of the datagram still applies.
Server and client start empty on every Welcome.

Before compression (protocol 3) an entry was `u32 net_id`, `u16 age_ms`
and a 54-byte Transform: 60 bytes. In the simulated run of `tests/integration/tests/snapshot.rs`
(20 players running circles at 6 m/s, each seeing 19, 20 Hz, no loss) an entry averages
15.9 bytes and snapshot datagrams are 3.3× smaller. These are simulated-network numbers only.

### Refuse reasons

| Value | Meaning            |
|------:|--------------------|
| 1     | ProtocolMismatch   |
| 2     | GameBuildMismatch  |
| 3     | ClientVersion      |
| 4     | BadPassword        |
| 5     | ServerFull         |
| 6     | NameTaken          |
| 7     | BadName            |
| 8     | Banned             |
| 9     | Refused            |
| 10    | NotAllowed         |
| 11    | TooManyFromAddress |

**The Refuse frame is frozen across protocol versions**: header without a reliable part
(flags 0), kind 4, `u8 reason`, `u8 len + utf8 text`. A server answers a Hello carrying another
protocol version with this frame stamped with *its own* version, so an old or new client can
always print why it was refused (`decode_refuse_any_version`).

### Server queries

A server browser (or `vicemp-server --query host:port`) learns a server's name, version, player
count and player names without joining: it sends a **Query** with a token of its choice and no
session, and the server answers with an **Info** echoing the token. Like Refuse, **both frames
are frozen across protocol versions** (header without a reliable part, kinds 11 and 12, the
bodies above), and a server answers a Query of any version stamped with its own version
(`decode_query_any_version`, `decode_info_any_version`), so one browser can list every server.

- A Query is exactly 512 bytes, its padding all zero; any other length or padding is ignored.
- An Info is never longer than 512 bytes: the server leaves out player names from the end until
  it fits (`players` still counts everyone). A forged source address therefore gets no
  amplification.
- The server answers at most `query.per_second` Queries a second from everyone together, may
  leave names out (`query.player_names = false`) or not answer at all (`query.enabled = false`).

## Reliable events

Each event starts with a `u16` type.

| Type | Event         | Body                                                                                       |
|-----:|---------------|--------------------------------------------------------------------------------------------|
| 1    | PlayerJoined  | `u16 player (≠0)`, `str name (≤32)`                                                        |
| 2    | PlayerLeft    | `u16 player (≠0)`, `u8 reason`                                                             |
| 3    | EntitySpawn   | `u32 net_id (≠0)`, `u8 kind`, `u32 model`, `u16 owner`, `u16 world`, `Transform`           |
| 4    | EntityDespawn | `u32 net_id (≠0)`                                                                          |
| 5    | OwnerChanged  | `u32 net_id (≠0)`, `u16 owner`                                                             |
| 6    | WorldTime     | `u16 minutes_of_day (<1440)`, `u32 ms_per_minute`                                          |
| 7    | Weather       | `u32 kind` (opaque; meaning belongs to the game adapter)                                   |
| 8    | ReportVitals  | c→s. `Vitals` of the sender's own character, sent when it changes                          |
| 9    | Vitals        | s→c. `u32 net_id (≠0)`, `Vitals`: a player character's health as its owner reported it     |
| 10   | Hit           | c→s. `u32 target net_id (≠0)`, `u16 amount (≠0)`: the sender's game saw the target lose it |
| 11   | Damage        | s→c. `u16 by player (≠0)`, `u16 amount (≠0)`: apply this damage to your own character      |
| 12   | Teleport      | s→c. `f64×3 pos`, each finite and within ±`MAX_COORD`: put your own character there         |
| 13   | SetHealth     | s→c. `u16 health (≤ 10000)`: set your own character's health; 0 kills, above max is max    |
| 14   | Say           | c→s. `str text (≤ 150 bytes, not blank)`: a chat line the player typed                     |
| 15   | Chat          | s→c. `u16 from` (0 = the server), `str text (≤ 200 bytes)`: a chat line to show            |
| 16   | PlayerPings   | s→c. `u8 n (≤ 255)`, `n × { u16 player (≠0); u16 ping_ms }`: round trips the server measured |
| 17   | GiveWeapon    | s→c. `u32 weapon (≠0)`, `u16 amount (≤ 10)`: give your own character this weapon           |

`Vitals` is `u16 health`, `u16 max` with `1 ≤ max ≤ 10000` and `health ≤ max`; health 0 is dead.

Events 1–7, 9, 11–13 and 15–17 go server to client; 8, 10 and 14 go client to server. A peer drops an event
meant for the other direction. A Hit is a claim: the server forwards it as Damage only after
the checks in the next paragraph, so a client can never set another player's health directly.

The server turns a Hit from player A on character T into Damage to T's owner when all hold:
`combat.pvp` is on; T is a player character other than A's own, in A's view, in A's world and
within `combat.max_range` metres of A's character; T's owner last reported health above 0 and
A's character is not dead; `amount ≤ combat.max_damage_per_hit`; and A is within
`combat.max_hits_per_second`. The allowance refills on the server's receive clock and is
capped by `combat.hit_burst` (0 uses the per-second limit). Grouped hits and hits against
different targets spend the same attacker's allowance. Rejected hits are counted and logged
without a wire reply.

The server can credit the latest accepted hit when it receives a death report within
`combat.hit_credit_ms`. Credit expires, clears when the attacker leaves, and is omitted for a
death report matching a server health order. If `combat.max_health_gain_per_second` is enabled,
gains between two live reports with the same maximum spend an allowance holding up to one
second's worth. A report above the allowance is logged and accepted. A matching server health
order is exempt once for up to five seconds after it was issued, including when the client
clamps the requested health to its maximum.

Teleport and SetHealth come only from the server's own decisions (a script or the operator at
the console), never forwarded from a client. Teleport `pos` is in the same frame clients report
their character's position in, so a position read from the server's state can be sent back as
is. A client applies the newest of each kind once its game can (one pending each; a newer one
replaces it).

GiveWeapon also comes only from the server (a script or the operator). `weapon` is opaque to the
network layer, like `model`: the game adapter reads it as the game's item hash. `amount` 0 or 1
asks for the game's own amount; 2-10 for that many times the weapon's standard amount. Unlike
Teleport and SetHealth, weapon orders queue: a client applies each once, in order, keeping at
most 16 that its game cannot take yet (a newer one past that drops the oldest).

A Say is never forwarded as sent: the server rate-limits it (`[chat]`), hands a line starting with
`/` to resources as a command, and otherwise sends everyone a Chat with the sender's id, unless a
script holds it back. Strings carry no control characters (`str` rule above).

PlayerPings lists each player whose round trip the server has measured (see Steady state), in
milliseconds rounded to the nearest, 65535 meaning that or more; players not measured yet are left
out. The server sends it to every player every `network.pings_every_ms` (default 2000; 0 never). A
list longer than 255 comes in several events; a client keeps the newest value per player and
forgets a player's ping when it leaves.

- `owner`: 0 = server, otherwise a player id.
- `kind`: 1 Player (a player's character), 2 Vehicle, 3 Object.
- `model`: opaque to the network layer; only a game adapter can interpret it.
- Leave reasons: 1 QUIT, 2 TIMEOUT, 3 KICKED, 4 REPLACED.

Version history: 5 added event 17 (GiveWeapon). 4 added compressed Snapshot entries, player pings (event 16), Ping/Pong from
the server, refuse reasons 10?11 and mandatory encryption (1164-byte inner packet cap).
Version 3 added events 12?15 (server teleport and health, chat), refuse reasons 8?9 and the
Query and Info messages (kinds 11?12). Version 2 added events 8?11
(health and damage) and the action flags; 1 was the first. This file was `wire-v2.md` before
version 3.

## Secure channel

Every packet between a client and a server is encrypted and authenticated with keys from a
**`Noise_NX_25519_ChaChaPoly_BLAKE2s`** handshake (the [Noise Protocol Framework], revision 34;
implemented with the `snow` crate in `crates/secure`). Frame layouts: `crates/protocol/src/secure.rs`.

[Noise Protocol Framework]: https://noiseprotocol.org/noise.html

**Why NX.** The server has a long-lived static X25519 key (`[server] key`, made on first start);
clients have none, because ViceMP has no accounts. In NX the server sends its static key,
encrypted, in the second and last handshake message, so the channel takes one round trip and
the client checks the key before it sends anything else. NK and IK need the server's key before
the first message, which a client trusting on first use does not have; XX adds a third message
to authenticate a client key nobody would check.

**Server identity.** A client accepts a server only if the static key it proved matches the key
the client expects: one the player pinned, or one it remembered from an earlier join (trust on
first use). With neither, it takes the key and its caller may remember it. A mismatch ends the
attempt before any packet is sent. The bot may run without a pin.

Every frame starts with the usual `magic u32`, `protocol u16`, `kind u8` and `flags u8` (always
0), so `peek_protocol` reads its version and a server on another version answers with the frozen
Refuse below. Integers little-endian as everywhere.

| Kind | Frame | Size | Layout after the 8-byte prefix |
|-----:|-------|-----:|--------------------------------|
| 13 | HandshakeInit (c→s) | exactly 128 | `u32 token`, Noise message 1 (32: the client's ephemeral key), zero padding |
| 14 | HandshakeReply (s→c) | exactly 112 | `u32 token` (echoed), `u32 index (≠0)`, Noise message 2 (96: server ephemeral, encrypted server static, empty payload's tag) |
| 15 | Sealed (both ways) | 36 + packet | `u32 index`, `u64 nonce (≠ u64::MAX)`, ChaCha20-Poly1305 ciphertext of one packet + 16-byte tag |

- **Prologue.** Both sides mix `"ViceMP" ‖ u16 protocol ‖ u32 token` into the handshake, so a
  handshake for another version or another attempt yields no keys.
- **Token.** Random per attempt, chosen by the client; a reply with another token is ignored
  without touching the handshake state, so an off-path attacker must guess 32 bits to even try a
  forged reply. A reply that fails to decrypt leaves the client's handshake as it was.
- **Index.** Random, non-zero, chosen by the server; it names the session in every Sealed frame
  both ways. A Sealed frame for an unknown index, or from an address other than the one that made
  the session, is dropped: a session is bound to its client's address.
- **Nonces and replay.** Each side counts the datagrams it seals from 0 and sends the counter as
  `nonce`; it is the AEAD nonce, so every datagram is opened independently and loss or reordering
  never desynchronises the keys. The receiver keeps a sliding replay window: it accepts a counter
  less than 960 behind the newest one it accepted (a 1024-bit ring of 64-bit blocks, RFC 6479 style): a counter seen
  before, or older than the window, is dropped. The window is checked before decrypting and
  updated only after the tag verified, so forged datagrams never move it. Counters never repeat
  within a session; `u64::MAX` is never sent.
- **Integrity of the clear header.** The header is not part of the AEAD's associated data, but
  every field is either checked exactly (magic, protocol, kind, flags) or selects the keys (index)
  or is the nonce itself, so a changed byte makes the datagram fail to open.
- **Resends.** The client resends the same HandshakeInit every 500 ms until a reply comes. The
  server keeps the reply of an unconfirmed session and sends the same bytes again for a resend of
  the same init, so both sides end up with one set of keys. The first Sealed frame from the client
  that opens confirms the session; it then replaces any older session of that address (a client
  that restarted on the same port).

Server rules (`crates/secure/src/server.rs`; limits from `server.toml`):

- Handshakes are answered at most `network.max_handshakes_per_second` a second from everyone
  together; each costs two X25519 operations.
- **No amplification**: a HandshakeInit is padded to 128 bytes and its reply is 112.
- **Bounded state**: at most one unconfirmed handshake per address and 256 in all (the oldest is
  forgotten), each forgotten after 5 s; a spoofed source never receives the reply, so it can never
  confirm. Confirmed sessions are capped at `2 × max_players + 32` (a handshake from a new address
  is not answered while full) and forgotten after `network.timeout_ms` of silence.
- A plaintext packet of this protocol version (a Hello, a StateUpdate, a Bye, ...) is dropped.
  A datagram of another version from an address without a session goes to the server core, which
  answers with the frozen Refuse; Queries go to it as well, and the Info and that Refuse are sent
  in the clear. Nothing else the core sends is ever sent unsealed.

Client rules (`crates/secure/src/client.rs`): before the channel is up the client reads only
HandshakeReply frames and the frozen Refuse with reason ProtocolMismatch from a server on another
version; afterwards only Sealed frames for its index. Plaintext of any other kind is ignored.

## Join handshake

```
client                                   server
  HandshakeInit (128 bytes) ─────────────▶ rate limit, Noise NX responder
  ◀───────────────────────── HandshakeReply (112 bytes): server key checked against the pin
  then, every packet sealed:
  Hello(session 0, proof 0) ─────────────▶ checks, in order:
                                            1. protocol version   → Refuse ProtocolMismatch (frozen frame)
                                            2. client major.minor → Refuse ClientVersion
                                            3. game build         → Refuse GameBuildMismatch
                                            4. password set, proof missing/wrong
                                                 → Challenge(salt), or Refuse BadPassword
                                            5. name rules          → Refuse BadName
                                            6. ban list (name or address) → Refuse Banned
                                            7. allowlist, if on (name) → Refuse NotAllowed
                                            8. name unique         → Refuse NameTaken
                                            9. players already joined from the same IP address
                                               ≥ network.max_players_per_address (0: no limit)
                                                                   → Refuse TooManyFromAddress
                                           10. free slot           → Refuse ServerFull
                                           11. scripts' playerConnecting → Refuse Refused
  ◀──────────────────────────────── Welcome(session id in header)
                                    + reliable: own EntitySpawn, PlayerJoined×N,
                                      WorldTime, Weather, Teleport to a `[spawn]` point
                                      (if any), spawns in interest range
```

- The client resends Hello every 500 ms until it hears back.
- A Hello from an address that already has a session gets the same Welcome again (lost Welcome).
- `game_build` is the first 8 bytes of the BLAKE3 of the **original** title executable; all
  zero means unknown. The server compares it to `game.required_build` (empty = accept any).
- `password_proof = SHA-256(password ‖ salt)`, sent sealed. The password never travels, and
  only the server sees the proof; see `SECURITY.md` for what this does and does not protect.
- Names (after trimming): 1–32 characters, each a letter or digit (Unicode `is_alphanumeric`),
  space, or one of `_ - . [ ]`; at most 32 bytes on the wire; unique ignoring ASCII case.

## Steady state

- Every packet from a joined peer carries the session id; packets with the wrong session are
  dropped.
- The client sends StateUpdate for entities it owns at the configured state rate and Ping once
  per second; the server answers Ping with Pong, which feeds the client's clock offset estimate.
- The server sends each player a Ping once per second; the client answers with a Pong on its next
  poll (`t0` echoed, `t1` its own clock, which the server ignores). The server takes only the Pong
  whose `t0` is that of the last Ping it sent, and smooths `now − t0` like TCP's SRTT (RFC 6298,
  gain 1/8): that is the player's ping. A Ping not answered before the next is forgotten. Ping is
  for display (scoreboard, console, scripts): a client can delay its Pong, so it is not used for
  any decision.
- The server sends Snapshot packets each tick, at most `max_send_bytes_per_second` per player,
  split over several packets when needed. Each entity a player sees gains priority every tick,
  more the nearer it is (half as much at 50 m), and drops to zero when it is sent; the highest
  go first. Near entities update most often, and far ones still get through when the budget is
  short.
- Snapshot entries are deltas from what the player acknowledged where possible (see "Snapshot
  entries"), so an entity in steady motion costs about 16 bytes an update instead of 60.
- Entities enter and leave a player's view through EntitySpawn/EntityDespawn as they cross
  `interest_radius` (with a per-player cap of `max_visible_entities`).
- StateUpdate entries for entities the sender does not own are ignored.
- Silence for `timeout_ms` (default 10 s) ends the session with reason TIMEOUT.
