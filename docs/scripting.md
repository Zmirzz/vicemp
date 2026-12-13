# Server scripting

ViceMP servers run **resources**: small programs in [Luau](https://luau.org) that react to what
players do and change the world through the server. Scripts run **only on the server**. They are
never sent to players, and the server never sends code of any kind to a game (AGENTS.md rule 6).

Status: Phase 3 foundation. Tested with the real server and simulated players
(`tests/integration/tests/scripting.rs`, `crates/scripting/src/tests.rs`); not yet used in a session
with the game.

## Resources

A resource is a folder under the server's resource folder (`[resources] dir` in `server.toml`,
relative to that file; `server/resources` in this repository):

```
resources/
  example/
    resource.toml     description = "...", main = "server.lua" (both optional)
    server.lua
```

Names are 1-64 letters, digits, `-` and `_`. `[resources] start` lists those started with the
server, in order. A resource that fails to start is logged and skipped; the server runs on.

Console commands: `resources`, `start <name>`, `restart <name>`, `stop <name>`; for players
`players` (ids, health, positions), `kick <id> [reason]`, `tp <id> <x> <y> <z>`, `tp <id> <to-id>`
and `health <id> <value>` (0 kills). Stopping a resource
removes its event handlers, commands and timers.

## Limits and sandbox

- Each resource has its **own Luau state**. Resources do not share globals.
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

| Event         | Arguments                     | Notes                                                                     |
|---------------|-------------------------------|---------------------------------------------------------------------------|
| `playerJoin`  | `id`, `name`                  | After the player is in the player list                                    |
| `playerLeave` | `id`, `reason`                | `reason`: `"quit"`, `"timeout"`, `"kicked"`, `"replaced"`                 |
| `playerDeath` | `id`, `killer` (id or `nil`)  | `killer` is whoever last dealt accepted damage                            |
| `playerHit`   | `attacker`, `victim`, `amount`| After the server's own checks (`[combat]`). Return `false` to cancel it   |

### Reading the world

- `vicemp.players()`: a list of player tables.
- `vicemp.player(id)`: one player table, or `nil`.

A player table has `id`, `name`, `x`, `y`, `z`, `world`, and, once the player's game reported it,
`health` and `maxHealth`.

- `vicemp.time()`: the server's clock, milliseconds.

### Acting

Actions take effect right after the script returns.

- `vicemp.kick(id, reason)`: disconnects the player (the reason is logged on the server).
- `vicemp.setTime(hours, minutes)`: the time of day for everyone.
- `vicemp.setPosition(id, x, y, z)`: moves the player's character there (positions as
  `vicemp.player` reports them). The game does not wait for the area to load, so a far move can
  arrive before the ground has.
- `vicemp.setHealth(id, health)`: sets the character's health, capped at its maximum; 0 kills
  (a `playerDeath` follows). Whether a dead character can be brought back this way is not known
  yet: the player's game logs it if not.
- `vicemp.setWeather(name)`: a weather name (`"SUNNY"`, `"THUNDERSTORM"`, ...) or `"0x..."` hash
  for everyone, as `world.weather` takes it; `""` leaves each game's own weather. Names are those in
  ScriptHook VI's weather list (`WEATHER_NAMES` in `apps/server/src/config.rs`), any case; an
  unknown name is logged and ignored.

### Timers and commands

- `vicemp.setTimeout(ms, function)` and `vicemp.setInterval(ms, function)` (at least 1 ms) return
  a timer id; `vicemp.clearTimer(id)` removes it. Timers run on server ticks, earliest first.
- `vicemp.command(name, function)`: adds a server console command; the function gets the words
  after the name as strings.
- `vicemp.log(...)` and `print(...)`: write to the server log, prefixed with the resource's name.

## Not yet

There is no way yet to show text to players (chat, messages, name tags): the game side has no
verified way to draw text. There are no client scripts. Both are later work (ROADMAP Phase 3).
