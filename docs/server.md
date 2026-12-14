# Running a ViceMP server

The dedicated server (`vicemp-server`) needs no game files, GPU or display. It runs on Windows
and Linux, uses one UDP port and keeps everything it writes next to its config file. This guide
is about the server program; what the game client can do is in `COMPATIBILITY.md`.

## Start

```sh
cargo build --release -p vicemp-server
target/release/vicemp-server --config server/server.toml
```

Without `--config` it reads `server.toml` in the current folder, and with no file at all it runs
on the defaults. Every key is optional and unknown keys stop the start, so a typo never falls
back to a default silently. `server/server.toml` lists every key with its default and a comment.

Open the UDP port (`[server] bind`, default `0.0.0.0:7788`) in the firewall. Nothing else
listens; there is no TCP port and no web interface.

## Files it keeps

All paths are relative to the config file, so a server folder can be copied or moved whole.

| File or folder | Key | Written when |
|---|---|---|
| `bans.toml` | `[server] bans` | the ban list changes; read at start (a broken file stops the start) |
| `server.key` | `[server] key` | first start, if missing. Keep it private and retain it across restarts |
| Allowlist file | `[server] allowlist` | allowlist changes, when enabled |
| Log file | `[server] log_file` | each log entry, when enabled |
| `data/<resource>.toml` | `[resources] data` | resources store values (`vicemp.store`): changed values each server tick, and on stop |
| `resources/<name>/` | `[resources] dir` | never: your scripts |

Writes go through a temporary file and a rename, so a crash never leaves half a file.

## Console

Type commands into the server's terminal; `help` lists them and `docs/scripting.md` ("The
server console") describes each. `quit`, Ctrl+C, or SIGTERM on Linux stop the server cleanly:
players are told, stored values and the ban list are saved. A second Ctrl+C stops it at once.
With no terminal (a service), the console is simply closed and the server keeps running.

## Is it up? Who is on?

```sh
vicemp-server --query 203.0.113.5:7788
```

prints the name, version, protocol, player count, whether a password is needed, the required
game build and player names. It uses the wire Query message (`docs/protocol/wire.md`), the same
one a server browser would. `[query]` sets how many answers a second the server sends, hides
player names (`player_names = false`) or turns answers off.

## Logs and metrics

Logs go to stderr; `RUST_LOG=debug` shows more, `RUST_LOG=warn` less. Every 30 seconds the
server logs a `metrics` line: players, entities, packets and KiB in and out, malformed and
rate-limited packets, rejected updates, hits forwarded and rejected, deaths, chat lines and
queries. `hits_rate_limited` counts rejections from the attacker's rate or burst limit, and
`rapid_health_gains` counts health reports past the configured allowance.

## Combat timing

`[combat] max_hits_per_second` controls how quickly each player's hit allowance refills.
`hit_burst` caps the allowance for hits that arrive together. Its default of 0 uses the
per-second limit. `hit_credit_ms` controls how long a hit may be credited on death and defaults
to 5000 ms.

Set `max_health_gain_per_second` to a positive number to count rapid gains and log them at
`RUST_LOG=debug`. The server accepts the reported health even when it logs a gain.

## Load testing

`vicemp-bot` runs simulated players (the real client session over UDP, with a mock game):

```sh
cargo build --release -p vicemp-bot
target/release/vicemp-bot --server 127.0.0.1:7788 --count 20 --chat 5 --fight 2 --churn 10 --seconds 60 --quiet
```

The bots chat, report hits on each other and leave and rejoin, then print a summary. Set
`[game] required_build = ""` on a test server, or pass the same `--build` it requires.
Set `[network] max_players_per_address = 0` on a localhost test server to run more than four
bots from the same IP. Use `--server-key HEX` to pin the server's public key, printed at startup.
`scripts/smoke.sh` does a short run of all of this and is what CI runs on every push.

Bots prove the server and the network protocol only. Nothing about the game itself is tested
by them.

## Running as a service on Linux

A systemd unit, with the server in `/opt/vicemp` under its own user:

```ini
# /etc/systemd/system/vicemp.service
[Unit]
Description=ViceMP dedicated server
After=network-online.target
Wants=network-online.target

[Service]
User=vicemp
WorkingDirectory=/opt/vicemp
ExecStart=/opt/vicemp/vicemp-server --config /opt/vicemp/server.toml
# SIGTERM is a clean stop: players are told, stored values and bans are saved.
KillSignal=SIGTERM
TimeoutStopSec=10
Restart=on-failure
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/opt/vicemp

[Install]
WantedBy=multi-user.target
```

`journalctl -u vicemp -f` shows the log. On Windows, run it in a terminal; this project does
not ship or recommend a service wrapper.

## Security

Read `SECURITY.md` before running a public server. Protocol 4 encrypts sessions using Noise NX.
Share the public key with players so they can pin it for the first connection. Server queries
remain public, and bans are by name and address.
