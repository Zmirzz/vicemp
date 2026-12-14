# ViceMP

![ViceMP project banner](docs/branding/banner.png)

ViceMP is an open-source multiplayer platform in development for Windows. It includes a
dedicated server, a client plugin for the [Vodka](https://github.com/skuza-oss/vodka)
compatibility layer, and a documented wire protocol.

**Status: Phase 2, first real session.** Two simulated clients have joined the dedicated server
over UDP. Under Vodka, the plugin joined a server on the same PC. Separate in-game experiments
verified reading player position and spawning and removing one pedestrian. Two-machine
multiplayer remains unverified. See the [verification record](COMPATIBILITY.md#5-verification-record).

ViceMP is an independent project. It ships no game files and does not connect to official services.

## Quick start (simulated clients)

```sh
cargo run --release -p vicemp-server -- --config server/server.toml
cargo run --release -p vicemp-server -- --query 127.0.0.1:7788   # name, version, players
cargo run --release -p vicemp-bot -- --server 127.0.0.1:7788 --count 2 --build b99f876b74d4a77f
# load test: 20 bots chatting, fighting and rejoining for a minute, then a summary
cargo run --release -p vicemp-bot -- --server 127.0.0.1:7788 --count 20 --build b99f876b74d4a77f --chat 5 --fight 2 --churn 10 --seconds 60 --quiet
```

Traffic between clients and the server is encrypted and authenticated (Noise NX, `crates/secure`).
The server makes `server/server.key` on its first start and logs its public key; bots and the
plugin can pin it (`--server-key`, `vodka-test.cmd -ServerKey`), and the plugin otherwise trusts
and remembers it on the first join. See [SECURITY.md](SECURITY.md) for what this does and does not
protect.

Every server setting is documented in [server/server.toml](server/server.toml): password, bans,
an optional allowlist, a per-address player cap, a message of the day and an optional log file.
Type `help` at the server console for its commands (`status`, `players`, `kick`, `ban`, `allow`,
resources and more); [docs/scripting.md](docs/scripting.md#the-server-console) describes them.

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
| [docs/server.md](docs/server.md) | Running a server: files, console, queries, load tests, service |
| [docs/protocol/wire.md](docs/protocol/wire.md) | Wire protocol |
| [docs/scripting.md](docs/scripting.md) | Server scripting (Luau resources) |

## Licence

GPL-3.0-or-later. Parts of the transport are adapted from ReVIvedMP (GPL-3.0-or-later); see
UPSTREAM.md.
