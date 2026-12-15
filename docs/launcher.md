# ViceMP portable launcher preview

Place `ViceMP.exe` in its own writable local folder on 64-bit Windows 10/11, outside the
game and any runtime installation. Keep the path short. Launch the EXE directly. No checkout,
Rust installation or separate VISE build is needed by the player. The browser and host
work without game files. The unsigned EXE uses Tauri 2, Rust and a bundled React UI. Windows must have
WebView2 installed. WebView2 data lives in `portable\webview`. Windows PowerShell remains
necessary for the game wrapper, local runtime installer, hardware query and PortWatch.

On startup the EXE extracts the wrappers, server, client, VISE and its loader, the server resources
(`server\resources`: `example` and the `freeroam` gamemode) and notices into
`portable\app\<package-id>`. `target\release\THIRD-PARTY-NOTICES.txt` there holds the licence
texts of the Rust crates built into the server and client (`scripts\third-party-notices.ps1`
writes it at package time and fails when a crate has no licence file); VISE's and Dear ImGui's
are in `target\vise\bundle\vise\licenses`. It checks cached files against the embedded copies and
repairs missing or changed files. Only one launcher can use a folder at once. Keep the folder
private. To update the launcher, close it and replace the EXE with a trusted local build.
The profile and installed runtimes stay beside it. Old app caches are retained.

Discover artwork is bundled locally from Unsplash ([bay](https://images.unsplash.com/photo-1535498730771-e735b998cd64), [Ocean Drive](https://images.unsplash.com/photo-1533106497176-45ae19e68ba2), [license](https://unsplash.com/license)).

### Build from source

Build VISE once with `scripts\build-vise.cmd` as described in
[CONTRIBUTING](../CONTRIBUTING.md). Then run the following from the repository root.

Use Node.js 24, Rust with MSVC, Windows Build Tools and local dependency caches.
The Tauri application has a separate Cargo workspace so headless server builds do not need
the Windows UI dependencies. To prepare the React dependencies from a populated npm cache:

~~~powershell
npm.cmd ci --offline --ignore-scripts --prefix apps/launcher
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\build-launcher.ps1
$test = Start-Process .\target\standalone\ViceMP.exe -ArgumentList '--self-test' -Wait -PassThru
$test.ExitCode
~~~

The build script compiles the server and client, verifies the VISE bundle hashes and embeds an
explicit file list in the Tauri binary. `ViceMP.cmd` opens the built executable. The
`--self-test` mode renders the five React views, exercises the Tauri bridge and starts,
queries and stops a password-protected test host on loopback. It writes `portable\self-test.log`.
Run `powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\test-tauri.ps1` to
also test a legacy profile and both runtime dry runs with inert fixture files.
The frontend uses only local assets. No dependency download runs at launcher startup.

### Discover and setup

Discover shows saved servers and the last requested launch. Use the sun or moon in the top bar to switch between After Hours (dark) and South Beach (light). The theme button under Appearance restores the palette after choosing a custom accent. Reconnect requires confirmation.
Choose a local avatar, dark or light appearance and accent color in Setup. Romanian is
available for the interface and setting labels. Raw diagnostics, upstream descriptions and INI values remain in English.
Series S is the default. Choose Series X or follow the runtime configuration. Hardware
displays the processor, video adapter and RAM on demand. The wizard uses DXGI dedicated video memory and physical RAM to suggest a preset.

### Launcher controls

First launch walks through language, player, path, runtime, graphics and readiness checks.
Rerun the wizard in **Setup → Launcher**. The highest dedicated GPU memory and system RAM
determine a starting preset. These are estimates, not measured frame rates. Review the
upscaler mode and FPS cap before saving. Named profiles store the player, console, runner
and saved picture options. Switching previews the graphics draft. Up to 12 profiles share
the portable files. Invalid browser profiles are archived and the last valid backup is
restored when available. Archive a closed runner's cache to start fresh. Restore before
another cache is created, or explicitly delete the archived copy to free space.

The tray icon restores the window. Session monitoring uses the wrapper exit status and
fresh client diagnostic lines. An interrupted session means monitoring ended without
a recorded exit. Check Activity before retrying. Discord presence requires the desktop
client and your own public Discord application ID. It sends only a generic playing status.

Set a trusted HTTPS directory URL and press **Directory** in Servers. The JSON shape is
{"servers":[{"address":"example.org:7788","name":"Club","country":"RO","tags":["RP"],"description":"Community server"}]}. The first 64 entries are temporary. Only explicit queries contact them.
Directory metadata never supplies pins, passwords, images, launch arguments or code.

**Check releases** reads GitHub release notes. Automatic updates are opt-in. The installed
and replacement binaries must both be valid Authenticode-signed ViceMP builds with the
same signer. The new GitHub release must have a higher stable version, a matching tag,
exact asset URL and SHA-256 digest. Replacement runs after exit. Check portable\update.log
for failures. A previous signed build can be restored on exit. Unsigned builds require a
manual first signed installation. Runtime ZIPs always remain local and player-selected.
PortWatch compares listing changes. **Compare latest release** checks the runner's GitHub ZIP digests against the active and installed archive ID prefixes. Select a package to fill its expected full SHA-256 for local installation. A different archive is not necessarily newer.

The Windows workflow builds and tests artifacts on main. A matching v-prefixed release tag
uses the launcher-release environment with LAUNCHER_PFX_BASE64 and LAUNCHER_PFX_PASSWORD
to sign, timestamp and publish. Protect this environment and release tags before use.
Signed updates, desktop integrations and live directory service require separate validation.

### Game settings

Open **Setup → Game settings**. The runtime selector also chooses the runner for the
next launch. Choose **Picture** or **Untested**, search by label or INI key, or use
**Configured** to review overrides. **Default** returns an option to runner control.
Close the game before pressing **Save game settings**. Changes apply to the selected
runner's portable file only. Unsaved changes are lost on launcher exit.

- Vodka uses `portable\data\7952987A\settings.ini`.
- LarpCity uses `portable\larpcity\data\7952987A\settings.ini`.

The first saved change creates the file when needed. Later saves keep the previous
file as `settings.ini.bak`. If another program changed the file, reload before editing
again. The controls follow the [pinned runner versions](../UPSTREAM.md), so other
versions may differ. Unknown keys remain intact. Launch options can override INI values.

### Connect

Paste `vicemp://connect/host:port` into the address box or use the copy button to share a link.
Optional registration in Setup → Launcher writes only the current Windows user’s ViceMP URL association. Unregister before moving the EXE. Following a link requires confirmation. The player graph uses the last 30 replies.

1. Add a trusted `host:port` (or `[IPv6]:port`). The initial address is your own PC.
   **Refresh** invokes `vicemp-server --query-json` for saved addresses in background batches
   of six. Optional auto-refresh runs every 30 seconds when idle. Offline addresses can each take several seconds. The selected
   row shows the public name, software and protocol versions, slots, password flag, build
   and any player names disclosed. A timeout does not establish that the host is down.
   Queries are unauthenticated. **Find LAN** sends a single IPv4 broadcast on UDP 7788 via `--discover-lan`. It waits
   one second and accepts up to 64 replies. Discovered addresses are temporary until you add
   or favorite them. Only saved servers are refreshed. No public directory URL ships by default.
   Sort by address, measured query round trip or player count. **Quick join** refreshes saved
   entries and ranks visible, unlocked servers with space, matching protocol and the expected
   build (or no required build) by latency, then population. Confirm the address before launch.
   Set your expected build manually in Player setup. The default comes from `server/server.toml`
   and does not identify your local game.
2. Select Vodka or LarpCity. **Auto-detect** reads environment paths and the portable
   launch options or Vodka configuration. To override the game folder, select
   the folder containing `game_scarlett_master.exe`. Changes automatically save the game path, runtime, nickname,
   addresses and favorites in `portable\browser.json`. No password is stored.
3. For a fresh install choose **Install local ZIP** with the corresponding runtime selected.
   Use only a trusted clean Windows release. Enter a trusted SHA-256 digest before installation to check the ZIP.
   Without one, no integrity comparison is made. Publisher signatures are not checked.
   Keep game files separate. The installer accepts a wrapper directory, rejects traversal,
   player data and mods, limits expanded size to 4 GiB and refuses existing destinations.
   Each new ZIP installs alongside older builds under `versions\<first 16 SHA-256 digits>`.
   **Switch build or roll back** selects a previous version for the next launch. **Original** selects a legacy
   portable installation if present. Saves, settings and cache remain in the same profile.
   LarpCity stages its mods under the selected build. No downloads or automatic deletions occur.
   - Vodka needs `vodka.exe` beside `shader-replace\`. It installs to `portable\vodka`.
     Without a ZIP, the existing test wrapper can use a detected Vodka executable.
   - LarpCity needs `bin\larp.exe`. It installs into `portable\larpcity` and uses its
     own data, cache, controls, mods and process-local LocalAppData path. Existing LarpCity
     installations are never used as mod destinations. Original CNF packages are outside
     these two runtime targets.
4. Use **Dry run** and inspect the output before
   **Join**. Both go through `scripts\vodka-test.cmd`. The wrapper's dry run stages no game files. Join hands control to the wrapper. A handoff does not establish a connection.
   Only use trusted servers. The client remembers the first server key. Expand **Password and public key** to enter a session
   password or pin an independently verified 64-digit hexadecimal public key for the address.
   Pins on saved servers persist when saving the profile. A pin overrides remembered trust. Existing Vodka mods may still load as described
   in CONTRIBUTING. Import settings only through the player-run import script.
5. **PortWatch** requests [tracker.json](https://portwatch-vi.xyz/data/tracker.json)
   on demand or at startup when enabled and displays matching effort or candidate metadata for `skuza-oss/vodka`
   and `larpcity/larp`. Missing listings are reported. This is a project tracker, not a
   ViceMP server directory or a trusted package source. No remote code is installed.

## Host and activity

**Host a server** launches the local release server with a generated `portable\host\launcher.toml`,
a persistent server key and a log. The host defaults to loopback. Enabling network connections
binds all IPv4 interfaces and can expose the server outside your LAN. No router or firewall
changes are made. Use the default UDP port for LAN discovery. Starting adds the loopback address
to Servers. Stop sends the server's normal `quit` command, as does closing the launcher.
Save a host preset to retain the name, port and limit. Network exposure and passwords reset on startup.
The host console sends commands to the local process only. Use `help` to list supported commands.
Protect the host folder and never distribute its private key.
The host runs the `freeroam` example gamemode from the app folder (`[resources]` in
`launcher.toml`); its stored data, such as places added with `loc add`, stays in
`portable\host\data`. Type `stop freeroam` in the host console for a server without it.

Passwords use the child process environment (`VICEMP_HOST_PASSWORD` overrides the host TOML
password when nonempty, `VICEMP_SESSION_PASSWORD` supplies the client). Processes with access
to that environment can read them. They are excluded from the launcher profile, history,
command arguments, dry runs and generated TOML. Use a unique game password.

**Activity** exports favorite addresses to timestamped text files under `portable`. Import
accepts local text files up to 32 KiB with one address per line and at most 64 unique entries.
Review trusted lists before refreshing. Import disables auto-refresh and preserves existing
favorites and pins. **Setup checks** reports file presence only.

**Activity** records the latest 30 launch requests. Select a previous address, clear history
or inspect up to 32 KiB of client, host or launcher output. A launch request does
not prove a connection was established.

## Feature inventory and next work

Reviewed [ReVIved-MP's current overview](https://github.com/ReVIvedMP/ReVIved-MP)
and [its launcher at 60ea182](https://github.com/ReVIvedMP/ReVIved-MP/blob/60ea182faa435df8e221008595c40b3746dcb779/launcher/README.md).
The table separates useful design ideas from implementation. ReVIved's public directory,
join codes and relay were described as planned. Its query format is incompatible with ViceMP.

| Area | ViceMP preview or existing capability | Candidate work and dependencies |
|---|---|---|
| Classic SA-MP browser | Direct addresses, favorites, search, manual and timed refresh, LAN, player names, slots, sorting, filters and copy address | Successful connection history and ping limits |
| Quick Join | Protocol, build, lock and capacity filtering, latency and population ranking, confirmation | Detect local build and expose ranking preferences |
| FiveM-style community discovery | Saved list, optional HTTPS directory, country, tags, description and join links | Rules, uptime and peak population need validated metadata. Public listings, private codes, NAT traversal and relay need separate services |
| Hosting | Local and network modes, name, port, player cap, session password, logs, clean stop | Listing preview and permissions |
| Setup and releases | Standalone EXE, local ZIP installer with SHA-256, runtime selection and rollback, inspired by [AmericasLauncher](https://github.com/isaac-btw/AmericasLauncher) | Verify the signed launcher release path with production credentials |
| Session records | Launch history and plugin and server log viewers | Session duration, peak players, latency, correction counts, stalls, crashes and redacted exports |
| Local co-op | Separate portable folders supported by existing scripts | Per-instance launch profiles, input assignments and window layout require isolation and device tests. Exclude save swapping, scanning and importing |
| Platform resources | Existing server scripting and opt-in local client Lua | Resource manifests, permissions, dependency validation, server rules, moderation, chat, scoreboard, notifications and local diagnostics. No server-pushed native plugins |
| World synchronization | Existing movement, damage, time and weather experiments | Verify appearance, animation, vehicles, passengers, traffic, pedestrians, AI, world objects, ownership handoff and recovery independently. Keep jobs, economy, crime scenarios and progression in resources |
| Reliability | Simulated tests and loopback | Multi-PC soak tests, disconnect recovery, bandwidth and tick metrics, then larger measured sessions before capacity claims |

## Evidence

LarpCity source at `larpcity/larp` commit `3c9c2d91832adafb3d9b4cf4d9862a4641aec44b`:
`apps/larp/src/mods.rs` (load_mods), `crates/larp-core/src/config.rs` (data and cache),
`crates/larp-hle/src/modules/gameinput/mouse.rs` (controls), `docs/environment-variables.md`
(run arguments). The wrapper reuses the Vodka launch path. Runtime acceptance of its options,
plugin loading, save isolation in a live process and multiplayer compatibility remain unverified.

The source-only WPF regression suite in `scripts/test-launcher.ps1` remains separate from the
Tauri test. It checks the shared installer, malformed input, rollback and wrapper fixtures.
The packaged application contains no WPF launcher or C# bootstrap.
