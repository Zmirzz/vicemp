# Server scripting

ViceMP servers run **resources**: small programs in [Luau](https://luau.org) that react to what
players do and change the world through the server. Scripts run **only on the server**. They are
never sent to players, and the server never sends code of any kind to a game (AGENTS.md rule 6).

Status: Phase 3. Tested with the real server and simulated players
(`tests/integration/tests/scripting.rs`, `tests/integration/tests/community.rs`,
`crates/scripting/src/tests.rs`); not yet used in a session with the game.

## Resources

A resource is a folder under the server's resource folder (`[resources] dir` in `server.toml`,
relative to that file; `server/resources` in this repository):

```
resources/
  example/
    resource.toml
    server.lua
```

`resource.toml` (every key optional):

```toml
description = "What it does"
main = "server.lua"          # the script, inside the folder
permissions = ["world"]      # see Permissions
```

Names are 1-64 letters, digits, `-` and `_`. `[resources] start` lists those started with the
server, in order. A resource that fails to start is logged and skipped; the server runs on.

## Permissions

Reading the world, logging, timers, events and storage need nothing. Everything that changes
players or the world needs a permission listed in `resource.toml`; a call without it is a script
error naming the missing permission.

| Permission | Allows |
|------------|--------|
| `admin`    | `kick`, `ban` |
| `players`  | `setPosition`, `setHealth`, `setWorld` |
| `world`    | `setTime`, `setWeather` |
| `chat`     | `sendMessage` |

An unknown name in `permissions` stops the resource from starting (a typo is not silently ignored).
`vicemp.hasPermission(name)` tells a script what it holds.

## The server console

| Command | Does |
|---------|------|
| `players` | ids, names, addresses, health, positions and worlds |
| `say <text>` | a chat line from the server to everyone |
| `kick <id> [reason]` | disconnects a player |
| `ban <id> [reason]` / `unban <name or address>` / `bans` | the ban list (see Bans) |
| `tp <id> <x> <y> <z>`, `tp <id> <to-id>` | moves a player |
| `health <id> <value>` | sets a player's health; 0 kills |
| `world <id> <n>` | moves a player to world `n` |
| `resources`, `start <name>`, `restart <name>`, `stop <name>` | resources; stopping one removes its handlers, commands and timers and saves its stored values |
| `quit` | stops the server |

Anything else is a console command a resource added with `vicemp.command`.

## Limits and sandbox

- Each resource has its **own Luau state**. Resources do not share globals; they talk through
  events (`vicemp.emit`).
- Luau's **sandbox mode**: the standard library and the `vicemp` table are read-only. There is no
  file, process or network access (`io`, `os.execute`, `require` are absent).
- **Memory**: `[resources] memory_mb` per resource (default 64).
- **Time**: every call into a script (its main chunk, a handler, a timer, a command) may run for
  `[resources] call_budget_ms` (default 50). A script that runs longer is stopped with an error.
- Errors are logged with the resource's name and never stop the server. A handler that fails counts
  as not having answered: a failing `playerHit` handler does not cancel the hit.

## API

Everything is in the `vicemp` table. Player ids are numbers; positions are metres.

### Events: `vicemp.on(event, function)`

| Event              | Arguments                      | Notes |
|--------------------|--------------------------------|-------|
| `playerConnecting` | `name`, `address`              | Before a player joins. Return `false` or a reason (a string) to turn them away; they see the reason |
| `playerJoin`       | `id`, `name`                   | After the player is in the player list |
| `playerLeave`      | `id`, `reason`                 | `reason`: `"quit"`, `"timeout"`, `"kicked"`, `"replaced"` |
| `playerDeath`      | `id`, `killer` (id or `nil`)   | `killer` is whoever last dealt accepted damage |
| `playerHit`        | `attacker`, `victim`, `amount` | After the server's own checks (`[combat]`). Return `false` to cancel it |
| `playerChat`       | `id`, `text`                   | A chat line (not a `/command`). Return `false` to keep it from everyone |
| `playerTooFast`    | `id`, `metres`, `seconds`      | The player's character moved faster than `movement.max_speed` allows (after `[movement]`'s own action) |

Any other name (1-64 letters, digits, `-`, `_`, `:`, `.`) is an event resources send each other.
A server event's name in the wrong case (`playerjoin`) is refused as a typo.

### Events between resources: `vicemp.emit(name, ...)`

Calls every resource's handlers for `name`, the sender's own included, right after the current
call returns. Arguments are copied: `nil`, booleans, numbers, text and tables of those (nested at
most 16 deep, 10,000 values in all); functions cannot be sent. The server's own events cannot be
emitted. Past 1,000 events in one go (two resources answering each other forever) the rest are
dropped with a log line.

```lua
-- in "races":   vicemp.emit("races:finished", id, { place = 1, time = 93.4 })
-- in "scores":  vicemp.on("races:finished", function(id, result) ... end)
```

### Reading the world

- `vicemp.players()`: a list of player tables.
- `vicemp.player(id)`: one player table, or `nil`.

A player table has `id`, `name`, `x`, `y`, `z`, `world`, and, once the player's game reported it,
`health` and `maxHealth`.

- `vicemp.time()`: the server's clock, milliseconds.

### Acting

Actions take effect right after the script returns. Each needs a permission (above).

- `vicemp.kick(id, reason)`: disconnects the player (the reason is logged on the server).
- `vicemp.ban(id, reason)`: bans the player's name and address, then kicks them.
- `vicemp.sendMessage(id, text)`: a chat line from the server to one player, or to everyone when
  `id` is `nil`. At most 200 bytes.
- `vicemp.setPosition(id, x, y, z)`: moves the player's character there (positions as
  `vicemp.player` reports them). The game does not wait for the area to load, so a far move can
  arrive before the ground has.
- `vicemp.setHealth(id, health)`: sets the character's health, capped at its maximum; 0 kills
  (a `playerDeath` follows). Whether a dead character can be brought back this way is not known
  yet: the player's game logs it if not.
- `vicemp.setWorld(id, world)`: puts the player in world `world` (0-65535; everyone starts in 0).
  Players see and can hurt only players in their own world; chat is shared.
- `vicemp.setTime(hours, minutes)`: the time of day for everyone.
- `vicemp.setWeather(name)`: a weather name (`"SUNNY"`, `"THUNDERSTORM"`, ...) or `"0x..."` hash
  for everyone, as `world.weather` takes it; `""` leaves each game's own weather. Names are those in
  ScriptHook VI's weather list (`WEATHER_NAMES` in `apps/server/src/config.rs`), any case; an
  unknown name is logged and ignored.

### Chat and commands

Players press **T** in the game to type (when their game supports it: see COMPATIBILITY.md). A
line starting with `/` is a command:

- `vicemp.playerCommand(name, function(id, ...))`: `/name a b` from player `id` calls it with
  `"a", "b"`. A `/command` no resource has gets "unknown command". Commands work even with
  `[chat] enabled = false`.
- `vicemp.command(name, function(...))`: a server console command.

Other lines go to everyone as "name: text" unless a `playerChat` handler returns `false` or
`[chat] enabled` is false. Each player may send `[chat] lines_per_second` lines (a burst of
`burst`); faster lines are dropped with a note to the sender.

### Storage: `vicemp.store`

Values a resource keeps across restarts of itself and of the server:

- `vicemp.store.get(key)`, `vicemp.store.set(key, value)` (`nil` removes), `vicemp.store.keys()`.
- Values are text (at most 4096 bytes), finite numbers and booleans; keys are 1-128 bytes of text;
  at most 1000 keys per resource.
- Kept in `[resources] data` (default `data/` next to `server.toml`), one TOML file per resource,
  written at most once per server tick when something changed, when the resource stops and when
  the server shuts down. A file that does not read stops the resource from starting, rather than
  starting it empty and losing the data at the next save.

This is a key-value store for resources. ViceMP itself keeps no player accounts, money or
inventories (ROADMAP: gameplay belongs to resources).

### Timers and logging

- `vicemp.setTimeout(ms, function)` and `vicemp.setInterval(ms, function)` (at least 1 ms) return
  a timer id; `vicemp.clearTimer(id)` removes it. Timers run on server ticks, earliest first.
- `vicemp.log(...)` and `print(...)`: write to the server log, prefixed with the resource's name.

## Bans

`ban` (console) and `vicemp.ban` add the player's name and address to `[server] bans` (default
`bans.toml` next to `server.toml`), which the server reads at start and writes whenever it changes:

```toml
[[ban]]
name = "Bob"
address = "203.0.113.7"
reason = "griefing"
```

A joining player whose name (any case) or address matches an entry is refused with the reason. An
entry may have only a name or only an address. A ban file that does not read stops the server from
starting, so a typo never lets banned players in. Names are not accounts: anyone can pick any
free name, so a name ban only stops someone who keeps the name.

## Spawn points

`[spawn] points = [[x, y, z], ...]` in `server.toml`: each joining player is moved to the next one
in turn. Empty (the default) leaves players where their game has them.

## Not yet

There are no client scripts, no per-player data the server keeps for you beyond `vicemp.store`,
and nothing drawn in the game besides the chat box.
