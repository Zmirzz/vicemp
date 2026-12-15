# ViceMP

![ViceMP project banner](docs/branding/banner.png)

ViceMP is an open-source multiplayer platform in development for Windows. It includes a
dedicated server, a client plugin for the [Vodka](https://github.com/skuza-oss/vodka)
compatibility layer, and a documented wire protocol.

**Status:** Two game clients on one PC joined a protocol 2 session under Vodka, saw each
other move, and exchanged damage. Protocols 4 and 5 add encrypted sessions, compressed
snapshots, player pings and weapons from the server. Their networking is verified with simulated
clients and UDP loopback. Two-machine in-game multiplayer, the current client in-game, weapons,
and local client scripts under Vodka still need verification. The example gamemode `freeroam`
(`server/resources/freeroam`) has been tested only with simulated players. Those game runs
used ScriptHook VI as the script host; ViceMP now bundles VISE in its place (its repository went
offline), and **nothing has run under VISE in game yet**. Under VISE, giving weapons is off: VISE
does not provide the async native task it needs. See the [verification record](COMPATIBILITY.md#5-verification-record).

ViceMP is an independent project. It ships no game files and does not connect to official services.

## Portable Tauri launcher (Windows x64)

The Discover tab shows saved servers and your last launch. Use the sun or moon in the top bar
to switch between After Hours (dark) and South Beach (light).

Open `ViceMP.exe` in a writable local folder with WebView2 installed. The interface uses React and Rust. The standalone package includes
the server, client and VISE (the script host). Browse saved or LAN servers, sort by latency, use Quick join,
or host a local server. Setup includes a first-run wizard, graphics profiles, cache controls and optional HTTPS directory and signed launcher updates. Network hosting is opt-in. Activity shows recent launches and server lists.

To package from source, prepare the [offline UI dependencies](docs/launcher.md#build-from-source), build VISE with `scripts\build-vise.cmd` and run
`powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\build-launcher.ps1`.
The output is `target\standalone\ViceMP.exe`. See [setup and limitations](docs/launcher.md)
for Vodka and LarpCity ZIP installation, PortWatch and dry runs. Neither launcher path
has been verified in game.

## Quick start (simulated clients)

Start the dedicated server:

```sh
cargo run --release -p vicemp-server -- --config server/server.toml
```

From another terminal, query it or join with two bots:

```sh
cargo run --release -p vicemp-server -- --query 127.0.0.1:7788   # name, version, players
cargo run --release -p vicemp-bot -- --server 127.0.0.1:7788 --count 2 --build b99f876b74d4a77f
```

Protocols 4 and 5 use Noise NX. The server makes `server/server.key` on its first start and
logs its public key. Bots and the plugin can pin it with `--server-key` or `-ServerKey`,
respectively. The plugin remembers the key on first use when no pin is supplied. See
[SECURITY.md](SECURITY.md) for session and public query behavior.

Every server setting is documented in [server/server.toml](server/server.toml): password, bans,
an optional allowlist, a per-address player cap, a message of the day and an optional log file.
Type `help` at the server console for its commands (`status`, `players`, `kick`, `ban`, `allow`,
resources and more); [docs/scripting.md](docs/scripting.md#the-server-console) describes them.
For load testing, deployment, and server settings, see the [server guide](docs/server.md).

## Luau scripting

Server resources handle events and console commands. For local client scripting, put
`client.lua` in your ViceMP portable folder and opt in with
`scripts\vodka-test.cmd -Server 127.0.0.1:7788 -ClientScripts`. Client scripts receive
read-only session snapshots and can write bounded messages to `vicemp.log`. File access,
network access, gameplay commands and native calls are outside the sandbox API. See the
[client script example](docs/scripting.md#local-client-scripts) and
[portable setup instructions](CONTRIBUTING.md#build-and-test).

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
| [docs/scripting.md](docs/scripting.md) | Server resources and local client scripts in Luau |

## Licence

GPL-3.0-or-later. Parts of the transport are adapted from ReVIvedMP (GPL-3.0-or-later); see
UPSTREAM.md.
