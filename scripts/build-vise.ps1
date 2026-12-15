# Builds VISE (VI Script Extender, MIT, https://github.com/letilav0/VISE) from one pinned commit
# and assembles the files ViceMP bundles into its portable mods folder:
#
#   target\vise\bundle\vise\vise_core.dll
#   target\vise\bundle\vise\profiles\1.0.2.1.json            (the build profile VISE matches)
#   target\vise\bundle\vise\profiles\natives.1.0.2.1.json    (VISE's native map)
#   target\vise\bundle\vise\vise.ini                         (ViceMP's settings, see below)
#   target\vise\bundle\vise\plugins\                         (vicemp.asi goes here)
#   target\vise\bundle\vise\licenses\*                       (every licence the binary needs)
#   target\vise\bundle\vise\SOURCE.txt                       (where the source is, and hashes)
#
# VISE's xinput1_4.dll proxy, installer, menu, mouse-and-keyboard, VFS and Luau plugins are not
# bundled: ViceMP never places files beside the player's runner (ARCHITECTURE.md D9). Its own
# loader, vicemp_vise.dll in portable\mods, starts vise_core.dll with portable\mods\vise as root.
#
#   scripts\build-vise.cmd                 clone (first time), build, test, assemble
#   scripts\build-vise.cmd -Source <dir>   build an existing checkout of the pinned commit
#   scripts\build-vise.cmd -Url <git url>  clone from a mirror of the same commit
#   scripts\build-vise.cmd -SkipTests
#
# Needs Visual Studio 2022/2026 or its Build Tools (MSVC, CMake, Ninja) and git. CMake fetches
# Dear ImGui 1.91.6, pinned by SHA-256 in VISE's core/CMakeLists.txt. Nothing is downloaded or
# loaded at game run time.
[CmdletBinding()]
param([string]$Source, [string]$Url = $env:VICEMP_VISE_URL, [switch]$SkipTests)

$ErrorActionPreference = 'Stop'
function Fail([string]$msg) { Write-Host "build-vise: $msg" -ForegroundColor Red; exit 1 }

$Pin = 'e3be05ee3bf494edc08623b4a35f9392225013b2'
$Upstream = 'https://github.com/letilav0/VISE'
if (-not $Url) { $Url = $Upstream }
$Build = '1.0.2.1'   # the game build ViceMP supports

$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'target\vise'
$bdir = Join-Path $out 'build'; $bundle = Join-Path $out 'bundle'

# ---- source at the pinned commit ---------------------------------------------------------
if (-not $Source) {
    $Source = Join-Path $out 'src'
    if (-not (Test-Path -LiteralPath (Join-Path $Source '.git'))) {
        New-Item -ItemType Directory -Force -Path $out | Out-Null
        git clone --quiet --filter=blob:none $Url $Source
        if ($LASTEXITCODE) { Fail "git clone $Url failed; pass -Url or set VICEMP_VISE_URL to a copy of commit $Pin" }
    }
    $head = (git -C $Source rev-parse HEAD).Trim()
    if ($head -ne $Pin) {
        git -C $Source fetch --quiet origin $Pin; if ($LASTEXITCODE) { Fail "cannot fetch $Pin" }
        git -C $Source -c advice.detachedHead=false checkout --quiet $Pin; if ($LASTEXITCODE) { Fail "cannot check out $Pin" }
    }
}
$Source = [IO.Path]::GetFullPath($Source)
$head = (git -C $Source rev-parse HEAD).Trim()
if ($head -ne $Pin) { Fail "$Source is at $head, not the pinned $Pin" }
if (git -C $Source status --porcelain --untracked-files=no) { Fail "$Source has local changes; ViceMP bundles only the unmodified pinned commit" }
Write-Host "Source:  $Source @ $Pin"

# ---- toolchain ---------------------------------------------------------------------------
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere)) { Fail 'Visual Studio or its Build Tools are not installed' }
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { Fail 'no Visual Studio install with the C++ x64 tools (MSVC) found' }
Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
Enter-VsDevShell -VsInstallPath $vs -DevCmdArguments '-arch=x64 -host_arch=x64' -SkipAutomaticLocation | Out-Null
foreach ($tool in 'cmake', 'ninja', 'cl') { if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { Fail "$tool not found in $vs" } }
Write-Host "Toolset: $vs"

# ---- build and test ----------------------------------------------------------------------
# VISE_BUILD_HOSTS brings its offline test hosts and CTest; ADAPTERS builds vise_core.dll.
# The menu, plugins and Luau are off: ViceMP does not ship them. A multi-config generator, as
# VISE's own CI uses: its console test expects the Release\ folder layout (plugins/vise-console/
# tests/console_tests.cpp fileLogTests writes vise.log one level above the test executable).
$options = @('-DVISE_BUILD_HOSTS=ON', '-DVISE_BUILD_ADAPTERS=ON',
             '-DVISE_BUILD_PLUGINS=OFF', '-DVISE_BUILD_MENU_PLUGIN=OFF', '-DVISE_BUILD_LUAU_PLUGIN=OFF',
             '-DVISE_BUILD_LUAU_TESTS=OFF')
# Native tools write progress to stderr; keep that from stopping the script, check exit codes.
$ErrorActionPreference = 'Continue'
cmake -S $Source -B $bdir -G 'Ninja Multi-Config' @options 2>&1 | Out-Host
if ($LASTEXITCODE) { Fail 'cmake configure failed' }
cmake --build $bdir --config Release 2>&1 | Out-Host
if ($LASTEXITCODE) { Fail 'build failed' }
if (-not $SkipTests) {
    ctest --test-dir $bdir -C Release --output-on-failure --no-tests=error 2>&1 | Out-Host
    if ($LASTEXITCODE) { Fail 'VISE tests failed' }
}
$ErrorActionPreference = 'Stop'

# ---- assemble the bundle -----------------------------------------------------------------
if (Test-Path -LiteralPath $bundle) { Remove-Item -LiteralPath $bundle -Recurse -Force }
$root = Join-Path $bundle 'vise'
$copies = [ordered]@{
    'vise_core.dll'                    = Join-Path $bdir 'core\Release\vise_core.dll'
    "profiles\$Build.json"             = Join-Path $Source "profiles\$Build.json"
    "profiles\natives.$Build.json"     = Join-Path $Source "profiles\natives.$Build.json"
}
foreach ($f in $copies.Keys) {
    if (-not (Test-Path -LiteralPath $copies[$f])) { Fail "missing: $($copies[$f])" }
    $dst = Join-Path $root $f
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dst) | Out-Null
    Copy-Item -LiteralPath $copies[$f] -Destination $dst
}
New-Item -ItemType Directory -Force -Path (Join-Path $root 'plugins') | Out-Null

# ViceMP's settings for VISE (keys and defaults: core/include/vise/core_config.hpp and
# core/src/core_config.cpp at the pinned commit).
#   enable_save_blob = false  VISE otherwise hooks xgameruntime.dll story-save blobs; ViceMP
#                             never touches saves (AGENTS.md rule 10).
#   enable_luau_watch = false ViceMP ships no VISE Luau scripts; nothing to watch.
#   enable_plugin_watch       stays off (the default): plugins load once, at start.
#   stop_game_watchdog        stays off (the default): the game keeps its own hang check.
$ini = @(
    '; Written by ViceMP scripts\build-vise.ps1. See there before changing anything.',
    '[vise]',
    'log_level = info',
    'enable_save_blob = false',
    'enable_luau_watch = false',
    'enable_plugin_watch = false',
    'stop_game_watchdog = false',
    'profiles_dir = profiles',
    'plugins_dir = plugins',
    'scripts_dir = scripts'
)
[IO.File]::WriteAllText((Join-Path $root 'vise.ini'), ($ini -join "`r`n") + "`r`n", (New-Object Text.UTF8Encoding $false))

$lic = Join-Path $root 'licenses'
New-Item -ItemType Directory -Force -Path $lic | Out-Null
$licenses = [ordered]@{
    'VISE-MIT.txt'      = Join-Path $Source 'LICENSE'
    'ViceHook-MIT.txt'  = Join-Path $Source 'docs\licenses\vicehook.txt'
    'DearImGui-MIT.txt' = Join-Path $bdir '_deps\vise_imgui-src\LICENSE.txt'
}
foreach ($name in $licenses.Keys) {
    if (-not (Test-Path -LiteralPath $licenses[$name])) { Fail "licence file not found: $($licenses[$name])" }
    Copy-Item -LiteralPath $licenses[$name] -Destination (Join-Path $lic $name)
}

$published = if ($Url -match '^https://') { $Url } else { $Upstream }
$natives = Get-Content -Raw -LiteralPath (Join-Path $root "profiles\natives.$Build.json") | ConvertFrom-Json
$lines = @(
    'VISE (VI Script Extender), bundled with ViceMP. Built unmodified from:',
    "  $published",
    "  commit $Pin",
    "  cmake -G 'Ninja Multi-Config' $($options -join ' ') (Release)",
    'by ViceMP scripts\build-vise.ps1. VISE is MIT; it includes Dear ImGui (MIT) and credits',
    'ViceHook research (MIT). Licences in licenses\. vise.ini is ViceMP''s own.',
    "profiles\natives.$Build.json (from VISE): $($natives.source)",
    'The native names are strings from the game and belong to their owners.',
    '',
    'SHA-256:'
)
foreach ($f in $copies.Keys) { $lines += "  $((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $root $f)).Hash.ToLower())  $f" }
Set-Content -LiteralPath (Join-Path $root 'SOURCE.txt') -Value $lines -Encoding utf8
Get-Content -LiteralPath (Join-Path $root 'SOURCE.txt') | Select-Object -Last ($copies.Count + 1) | Out-Host
Write-Host "Bundle:  $bundle"
