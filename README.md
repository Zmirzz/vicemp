# ViceMP

An open-source, general-purpose multiplayer platform for the Xbox Series build of GTA VI
running on Windows through the [Vodka](https://github.com/skuza-oss/vodka) compatibility layer: a dedicated
server, a client plugin and a documented wire protocol. ViceMP is a platform, not a gamemode.

**Status: Phase 2, first real session.** Two simulated clients have joined the dedicated server
over UDP. Under Vodka, the plugin joined a server on the same PC. Separate in-game experiments
verified reading player position and spawning and removing one pedestrian. Two-machine
multiplayer remains unverified. See the [verification record](COMPATIBILITY.md#5-verification-record).

ViceMP is not affiliated with Rockstar Games, Take-Two or Microsoft, never contacts their
services, and ships no game files. You need your own legally obtained copy of the game.

## Quick start (simulated clients)

```sh
cargo run --release -p vicemp-server -- --config server/server.toml
cargo run --release -p vicemp-server -- --query 127.0.0.1:7788   # name, version, players
cargo run --release -p vicemp-bot -- --server 127.0.0.1:7788 --count 2 --build b99f876b74d4a77f
```

## Project site

Open [site/index.html](site/index.html) for a local preview. To deploy from a GitHub repository,
set **Settings → Pages → Build and deployment → Source** to **GitHub Actions**. Run **Deploy
project site to GitHub Pages** from the Actions tab on `main` for the first deployment. Later
pushes to `main` that change the site or workflow deploy automatically.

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
| [docs/protocol/wire.md](docs/protocol/wire.md) | Wire protocol |
| [docs/scripting.md](docs/scripting.md) | Server scripting (Luau resources) |

## Licence

GPL-3.0-or-later. Parts of the transport are adapted from ReVIvedMP (GPL-3.0-or-later); see
UPSTREAM.md.
