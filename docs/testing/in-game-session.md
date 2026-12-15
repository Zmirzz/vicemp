# One in-game session: what to run and what to record

This checklist covers as many of the unverified rows in COMPATIBILITY.md as one sitting on one PC
can. It uses two copies of the game: `portable` and `portable2`, made with
`scripts\new-portable.cmd -To portable2` and already used on 2026-12-13. Every game start goes
through `scripts\vodka-test.cmd`, so your own saves and settings are never touched (AGENTS.md
rule 10). Write down what you see. The logs give the numbers, and you are the only one who can say
what was on screen. Record the results in COMPATIBILITY.md §5 afterwards.

Nothing here has passed yet. Each step says what would count as a pass.

## Before you start

1. Build the release binaries:
   `cargo build --release -p vicemp-server -p vicemp-client -p vicemp-vise-loader`.
2. Build the VISE bundle with `scripts\build-vise.cmd`. ViceMP now runs on VISE, not ScriptHook
   VI, and nothing has run under VISE in game yet, so check 0 below comes first.
3. Start the server with the freeroam gamemode:
   `target\release\vicemp-server.exe --config server\server.toml`, then type `start freeroam`.
   Copy the `server key` line from its output.
4. Start both games:
   - `scripts\vodka-test.cmd -Server 127.0.0.1:7788 -Name alpha -ServerKey <key>`
   - `scripts\vodka-test.cmd -Portable portable2 -Server 127.0.0.1:7788 -Name bravo -ServerKey <key>`

   Load the test save in each.

The logs are `portable\mods\vise\plugins\vicemp.log` and
`portable2\mods\vise\plugins\vicemp.log`, VISE's `vise.log` one folder up from each, the loader's
`vicemp_vise.log` in each `mods` folder, plus the server's output.

## The checks

| # | Do | A pass looks like | Row it settles |
|---|----|-------------------|----------------|
| 0 | Start alpha alone first, load the save, play a minute | `vicemp_vise.log`: "started VISE". `vise.log`: the game image matched and plugins loaded, including `vicemp.asi`. `vicemp.log`: a game-thread tick rate. Mouse aim, vehicles and frame generation still work | VISE as the script host under Vodka (RESEARCH.md §9.1) |
| 1 | Wait for both to join | Server: both joined. Each client log has "session" lines and no refusal | Protocol 5 and the encrypted channel in game (Phase 4 row "Plugin over the encrypted channel") |
| 2 | Walk and turn in alpha, watch bravo's screen | bravo's copy of alpha follows and **faces the same way** | Facing (Phase 2 step 5) |
| 3 | Press T in alpha, type `hello`, Enter | The line shows in both games' chat box | Chat box |
| 4 | Hold Tab in each | A scoreboard with both names, ids and pings. Note whether 32-character names fit | Scoreboard |
| 5 | In alpha's chat: `/help`, `/goto bravo`, `/savepos`, walk away, `/loadpos` | Replies in chat; alpha lands beside bravo, then back at the saved spot | Server teleport through ViceMP, freeroam |
| 6 | Server console: `health 2 50`, then `/heal` from that player | Health drops to 50, then back to full | SetLocalHealth through ViceMP |
| 7 | Server console: `weapon 1 0x9B877501` | Under VISE, expected to do nothing in game: alpha's `vicemp.log` says once `game adapter lacks GiveWeapon: ... cannot give this player weapons` and the session carries on (VISE lacks the native task; RESEARCH.md §9.1). Any other outcome is worth noting | GiveWeapon stays off under VISE |
| 9 | Attack bravo from alpha until bravo dies | bravo dies. Note whether alpha's game shows bravo's character dying. Server: `bravo was killed by alpha` | Remote death rendering |
| 10 | Let bravo respawn (the game's own respawn) | bravo's character comes back for alpha, at the new place | Respawn |
| 11 | `/time 22 0` and `/weather RAIN` from either | Both games change | SetWorldTime / SetWeather through ViceMP |
| 12 | Close bravo's game | Within 10 s the server logs bravo leaving (timeout) and bravo's character disappears for alpha | Disconnect removes the remote player |
| 13 | Keep alpha running to 15 minutes in all, then close it | No crash, and memory roughly flat (Task Manager, noted at the start and the end) | 15 minutes without a crash or leak |

If something fails, keep going with the rest and note the step number and the log time. A
failure is a result too.

## Afterwards

Check that your real saves, launcher settings and keybinds are unchanged, as on 2026-12-13. Then
send the three logs and your notes, or add a COMPATIBILITY.md §5 row per check with the date,
the commit, what you did and what you saw.

Not covered: two machines (Phase 2 acceptance), weapon gifts and naming the weapon hashes (off
under VISE), and what other players see of a weapon (not synced yet).
