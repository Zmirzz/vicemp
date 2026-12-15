# Server scripting

ViceMP servers run **resources**: small programs in [Luau](https://luau.org) that react to what
players do and change the world through the server. Scripts run **only on the server**. They are
never sent to players, and the server never sends code of any kind to a game (AGENTS.md rule 6).

Status: Phase 3. Tested with the real server and simulated players
(`tests/integration/tests/scripting.rs`, `tests/integration/tests/community.rs`,
`tests/integration/tests/script_api.rs`, `crates/scripting/src/tests.rs`); not yet used in a
session with the game.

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

[config]                     # read by the script as vicemp.config (see Configuration)
greeting = "Welcome"
spawns = [[0.0, 0.0, 10.0], [5.0, 0.0, 10.0]]
```

Names are 1-64 letters, digits, `-` and `_`. `[resources] start` lists those started with the
server, in order. A resource that fails to start is logged and skipped; the server runs on.

Two resources ship as examples. `example` is a minimal one. `freeroam` is the example gamemode,
a sandbox with teleports to places and players, saved spots, weapons (`/weapon`), passive mode,
solo worlds, spawn protection, private messages, and time and weather commands. Its `server.lua` is split
into sections that each show one part of this API, and `tests/integration/tests/freeroam.rs`
tests it with simulated players. It has not been run with the game yet. It ships with no
places, because there are no recorded coordinates to use: add them with `loc add <name>
<player id>` at the console. Weapons are picked by number, because no weapon names are known
yet. Operators can name them in `[config.weapon_names]`. It has no vehicle spawning, because ViceMP
does not sync vehicles yet.

## Permissions

Reading the world, logging, timers, events and storage need nothing. Everything that changes
players or the world needs a permission listed in `resource.toml`; a call without it is a script
error naming the missing permission.

| Permission | Allows |
|------------|--------|
| `admin`    | `kick`, `ban` |
| `players`  | `setPosition`, `setHealth`, `setWorld` |
| `weapons`  | `giveWeapon` |
| `world`    | `setTime`, `setWeather` |
| `chat`     | `sendMessage` |

An unknown name in `permissions` stops the resource from starting (a typo is not silently ignored).
`vicemp.hasPermission(name)` tells a script what it holds.

## The server console

| Command | Does |
|---------|------|
| `help` | lists the built-in commands |
| `status` | uptime; players and the maximum; entities; worlds in use; packets and KiB per second in and out over the last metrics window (30 s); that window's tick count and mean and longest tick time; resources running; allowlist size |
| `players` | ids, names, addresses, pings, health, positions and worlds |
| `say <text>` | a chat line from the server to everyone |
| `kick <id> [reason]` | disconnects a player |
| `ban <id> [reason]` / `unban <name or address>` / `bans` | the ban list (see Bans) |
| `allow <name>` / `disallow <name>` / `allowlist` | the allowlist, when `[server] allowlist` is set (see Allowlist) |
| `tp <id> <x> <y> <z>`, `tp <id> <to-id>` | moves a player |
| `health <id> <value>` | sets a player's health; 0 kills |
| `weapon <id> <0xhash> [amount]` | gives a player a weapon (see `vicemp.giveWeapon`) |
| `world <id> <n>` | moves a player to world `n` |
| `resources`, `start <name>`, `restart <name>`, `stop <name>` | resources; stopping one removes its handlers, commands and timers and saves its stored values. `restart` stops the running copy and loads the resource from disk again; if that fails, it stays stopped |
| `quit` | stops the server |

Anything else is a console command a resource added with `vicemp.command`; the built-in names
above come first. Every line typed is written to the log (target `console`), so a `log_file`
keeps a record of what the operator did.

## Limits and sandbox

- Each resource has its **own Luau state**. Resources do not share globals; they talk through
  events (`vicemp.emit`).
- Luau's **sandbox mode**: the standard library and the `vicemp` table (with `vicemp.store`,
  `vicemp.json` and `vicemp.config`) are read-only. There is no file, process or network access
  (`io`, `os.execute`, `require` are absent).
- **Memory**: `[resources] memory_mb` per resource (default 64).
- **Time**: every call into a script (its main chunk, a handler, a timer, a command) may run for
  `[resources] call_budget_ms` (default 50). A script that runs longer is stopped with an error.
  An export another resource calls gets its own budget, but never runs past the deadline of the
  call that started the chain (see Exports).
- **Plain data**: whatever crosses from one resource to another (`vicemp.emit`, `vicemp.call`) or
  into JSON is copied: `nil`, booleans, numbers, text and tables of those, nested at most 16 deep,
  10,000 values in all. A table that holds itself goes over the depth limit.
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
| `playerDeath`      | `id`, `killer` (id or `nil`)   | `killer` is the latest accepted attacker within `combat.hit_credit_ms`, if still connected. Server-ordered deaths and deaths without an eligible hit have `killer = nil` |
| `playerHit`        | `attacker`, `victim`, `amount` | After the server's own checks (`[combat]`). Return `false` to cancel it |
| `playerChat`       | `id`, `text`                   | A chat line (not a `/command`). Return `false` to keep it from everyone |
| `playerTooFast`    | `id`, `metres`, `seconds`      | The player's character moved faster than `movement.max_speed` allows (after `[movement]`'s own action) |
| `resourceStart`    | `name`                         | Another resource started (or restarted). A resource does not hear its own start; `vicemp.resources()` lists those already running |
| `resourceStop`     | `name`                         | Another resource stopped (from the console, or before a restart). Not sent when the server shuts down |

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

### Exports: `vicemp.export(name, function)` and `vicemp.call(resource, name, ...)`

A resource offers functions to the others with `vicemp.export`; another resource runs one with
`vicemp.call`, straight away, and gets its results:

```lua
-- in "bank":
vicemp.export("balance", function(id) return balances[id] or 0, "coins" end)
-- in "hud":
local amount, currency = vicemp.call("bank", "balance", id)
if not amount then vicemp.log("bank said: " .. currency) end
```

- Arguments and results are copied as plain data (see Limits); a function, or a table that holds
  itself, cannot cross. Changing a copied table does not change the other resource's.
- A failure is never raised in the caller: `vicemp.call` returns `nil` and a message when the
  resource is not running, has no such export, the arguments or results are not plain data, or
  the export failed (its error is also logged under the exporting resource's name).
- Export names are 1-64 letters, digits, `-` and `_`; exporting a name again replaces it.
- Calls nest at most 8 deep (an export that calls an export ...); deeper calls return `nil` and a
  message.
- The export runs in its own resource, with its own time budget, but never past the deadline of
  the call that started the chain: an export that runs until it is stopped also uses up the
  caller's budget, and the caller is stopped too. A chain of exports cannot hold the server
  longer than one call's budget.
- **An export acts with its own resource's permissions**, not the caller's. A resource with
  `admin` that exports a function which kicks lets every resource kick through it: export only
  what any resource may use.
- A stopped resource's exports go with it.

### JSON: `vicemp.json.encode(value)` and `vicemp.json.decode(text)`

- `encode` takes plain data and returns JSON text. A table whose keys are exactly 1 to n is an
  array; a table with only text keys is an object (keys sorted); an empty table is `{}`. Other
  tables (mixed keys, holes), NaN and infinities have no JSON form.
- `decode` takes JSON text and returns the value. `null` becomes `nil`, so a `null` in an array
  leaves a hole and in an object drops the key.
- Both return `nil` and a message on failure instead of raising an error. Text is at most 256 KiB
  either way; decoded values follow the plain-data limits (16 deep, 10,000 values).

### The server and its resources

- `vicemp.server()`: a table with `name`, `maxPlayers`, `tickRate` (from `[server]` in
  `server.toml`) and `playerCount` (players in the player list now). A copy: changing it changes
  nothing.
- `vicemp.resource()`: the calling resource's name.
- `vicemp.resources()`: the names of the running resources, in the order they started (a resource
  is listed from the start of its own main chunk).

### Configuration: `vicemp.config`

The `[config]` table of the resource's `resource.toml`, read-only. Values are text, numbers,
booleans, and arrays and tables of those, nested at most 16 deep; at most 1000 values and 64 KiB
of text in all. A date, or a `[config]` over the limits, stops the resource from starting. Without
`[config]`, `vicemp.config` is an empty table. Resources started from code (not from a folder) have
an empty one. The file is read when the resource starts: `restart <name>` picks up a change.

### Reading the world

- `vicemp.players()`: a list of player tables.
- `vicemp.player(id)`: one player table, or `nil`.

A player table has `id`, `name`, `x`, `y`, `z`, `world`, and, once the player's game reported it,
`health` and `maxHealth`. Once the server has measured it (about a second after joining), `ping` is
the round trip between the server and the player's client in milliseconds, smoothed (wire spec,
Steady state). It is for showing, not for decisions: a client can make its own ping look worse,
though not better.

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
- `vicemp.giveWeapon(id, weapon, amount)`: gives the player's character a weapon. `weapon` is the
  game's item hash, as text (`"0x9B877501"`) or a number; `amount` (default 1) is 1 for the game's
  own amount or up to 10 for that many times the weapon's standard amount. No weapon names are
  known yet. `server/resources/freeroam/resource.toml` lists the 46 hashes the game's own scripts
  pass to its weapon natives. Whether the game accepts a hash shows only in the player's game:
  its log says whether the player has the weapon 5 s later. ScriptHook VI's trainer found that
  the game refuses some hashes at once. Players see a weapon only in their own hands: other games
  do not show what a player holds or does with it yet, though the damage it deals is synced.
  Never run in the game through ViceMP yet. **Off under VISE**, ViceMP's script host since
  2026-12-15: it lacks the native task this needs, so players' logs say once that their game
  cannot give weapons, and nothing else happens (RESEARCH.md §9.1).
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

- `vicemp.setTimeout(ms, function)` and `vicemp.setInterval(ms, function)` return a timer id;
  `vicemp.clearTimer(id)` removes it. Timers run on server ticks (`[server] tick_rate`, 20 per
  second by default), earliest first.
- An interval runs at most every **50 ms**: a shorter period is raised to 50 ms. There is no
  per-tick callback; something that must run often is an interval, and each run has the time
  budget. A timeout may be 0 ms (the next tick).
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

## Allowlist

`[server] allowlist = "allowlist.toml"` (relative to `server.toml`) turns on an allowlist: only
names on it (any case) may join; anyone else is refused with NotAllowed before any script's
`playerConnecting` runs. A ban still wins over the allowlist. The file is

```toml
names = ["Alice", "Bob"]
```

The server reads it at start and writes it (through a temporary file) whenever `allow` or
`disallow` changes it. A missing file is an empty list, so nobody can join until names are
added; a file that does not read stops the server from starting. `disallow` does not kick a
player who is already joined. Like bans, names are not accounts: anyone who knows an allowed name
can use it while its owner is not joined. A `password` keeps strangers out better; the two can be
combined.

## Players per address and message of the day

`[network] max_players_per_address` (default 4, 0 for no limit) caps the players joined at once
from one IP address; more are refused with TooManyFromAddress. Players behind one home router or
a shared network count together, so raise it for LAN events.

`[server] motd` is sent to each joining player as server chat lines, one per line of the text
(blank lines skipped, at most 20 lines of at most 200 bytes).

## Spawn points

`[spawn] points = [[x, y, z], ...]` in `server.toml`: each joining player is moved to the next one
in turn. Empty (the default) leaves players where their game has them.

## Local client scripts

Put a UTF-8 `client.lua` (up to 64 KiB) in your own ViceMP portable folder. Opt in when
starting a portable session with `scripts\vodka-test.cmd -Server host:port -ClientScripts`.
For a custom `-Portable` folder, put the script in that folder on a local disk.

The script returns one callback. The client samples a joined session at most once per second
while the player is in the world. The snapshot contains `playerId`, `playerCount` (including
you), `rttMs` and `worldMinutes`. The last two are `nil` until measured or received.

```lua
local previousCount = nil

return function(view)
    if view.playerCount ~= previousCount then
        previousCount = view.playerCount
        print(string.format("Players connected: %d", previousCount))
    end
end
```

The worker uses an 8 MiB Luau memory limit and a 10 ms interrupt budget per script call.
`print` takes one string and writes up to four lines per call to `vicemp.log`, with a
256-byte limit per line. A script error stops the script for the current run. Busy workers
skip samples. Scripts run off the game and network threads. They can keep local Lua state
and read the snapshot. The API gives them no access to files, sockets, gameplay commands
or natives. The server sends session data only. Restart the client to load a changed script.

The sandbox and snapshot delivery were tested with mock game state. In-game verification is
pending.
