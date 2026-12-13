# ViceMP

An open-source, general-purpose multiplayer platform for the Xbox Series build of GTA VI
running on Windows through the [Vodka](https://github.com/skuza-oss/vodka) compatibility layer: a dedicated
server, a client plugin and a documented wire protocol. ViceMP is a platform, not a gamemode.

**Status: early foundation. It does not yet work in the game.** The server, protocol and sync
logic are built and tested with simulated clients. The client plugin identifies the game build
and nothing more; no game capability has been verified yet. See COMPATIBILITY.md.

ViceMP is not affiliated with Rockstar Games, Take-Two or Microsoft, never contacts their
services, and ships no game files. You need your own legally obtained copy of the game.

## Quick start (simulated clients)

```sh
cargo run --release -p vicemp-server -- --config server/server.toml
cargo run --release -p vicemp-bot -- --server 127.0.0.1:7788 --count 2 --build b99f876b74d4a77f
```

## Documents

| | |
|-|-|
| [RESEARCH.md](RESEARCH.md) | Phase 0 audit: sources, commits, facts vs assumptions |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Decisions, components, authority, replication |
| [ROADMAP.md](ROADMAP.md) | Phases and acceptance criteria |
| [COMPATIBILITY.md](COMPATIBILITY.md) | Builds, hosts, verified capabilities, test record |
| [SECURITY.md](SECURITY.md) | Threat model, measures, known weaknesses |
| [UPSTREAM.md](UPSTREAM.md) | Adapted code and attribution |
| [CONTRIBUTING.md](CONTRIBUTING.md), [AGENTS.md](AGENTS.md) | How to contribute |
| [docs/protocol/wire-v1.md](docs/protocol/wire-v1.md) | Wire protocol |

## Licence

GPL-3.0-or-later. Parts of the transport are adapted from ReVIvedMP (GPL-3.0-or-later); see
UPSTREAM.md.
