# Builds ScriptHook VI (GPL-3.0-or-later, https://github.com/modpapi/scripthook-vi) from one pinned
# commit and assembles the files ViceMP bundles into its portable mods folder:
#
#   target\scripthook-vi\bundle\ScriptHookVI.dll
#   target\scripthook-vi\bundle\shvi\shvi_crash.exe
#   target\scripthook-vi\bundle\shvi\natives\1794606036.json      (NativeDB, CC BY 4.0)
#   target\scripthook-vi\bundle\shvi\licenses\*                   (every licence the binaries need)
#   target\scripthook-vi\bundle\shvi\SOURCE.txt                   (where the source is, and hashes)
#
# Its sample plugins (trainer, menu_demo, hello_engine) and script runtimes are not bundled.
#
#   scripts\build-scripthook.cmd                 clone (first time), build, test, assemble
#   scripts\build-scripthook.cmd -Source <dir>   build an existing checkout of the pinned commit
#   scripts\build-scripthook.cmd -SkipTests
#   scripts\build-scripthook.cmd -Url <git url>  clone from a mirror of the same commit
#
# The upstream repository (and the modpapi account) answered 404 on 2026-12-15. -Url, or the
# VICEMP_SHVI_URL environment variable, names another copy; the pinned commit hash below is
# still checked, so a mirror can only supply that exact source. A release must point
# SOURCE.txt at a public copy (GPL-3.0 §6), so only an https:// URL is written there.
#
# Needs Visual Studio 2022/2026 or its Build Tools (MSVC, MASM, CMake, Ninja) and git. CMake
# fetches MinHook, Dear ImGui, Zydis and Zycore, each pinned by commit in ScriptHook VI's own
# CMakeLists.txt. Nothing is downloaded or loaded at game run time.
[CmdletBinding()]
param([string]$Source, [string]$Url = $env:VICEMP_SHVI_URL, [switch]$SkipTests)

$ErrorActionPreference = 'Stop'
function Fail([string]$msg) { Write-Host "build-scripthook: $msg" -ForegroundColor Red; exit 1 }

$Pin = '013488cf5df54dd37fa4eea86fb6bb32750ad223'
$Upstream = 'https://github.com/modpapi/scripthook-vi'
if (-not $Url) { $Url = $Upstream }
$Build = '1794606036'   # the game build ViceMP supports (TimeDateStamp of 1.0.2.1)

$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'target\scripthook-vi'
$bdir = Join-Path $out 'build'; $dist = Join-Path $out 'dist'; $bundle = Join-Path $out 'bundle'

# ---- source at the pinned commit ---------------------------------------------------------
if (-not $Source) {
    $Source = Join-Path $out 'src'
    if (-not (Test-Path -LiteralPath (Join-Path $Source '.git'))) {
        New-Item -ItemType Directory -Force -Path $out | Out-Null
        git clone --quiet $Url $Source
        if ($LASTEXITCODE) { Fail "git clone $Url failed (the upstream answered 404 on 2026-12-15; pass -Url or set VICEMP_SHVI_URL to a copy of commit $Pin)" }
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
foreach ($tool in 'cmake', 'ninja', 'cl', 'ml64') { if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { Fail "$tool not found in $vs" } }
Write-Host "Toolset: $vs"

# ---- build, test, install ----------------------------------------------------------------
# Native tools write progress to stderr; keep that from stopping the script, check exit codes.
$ErrorActionPreference = 'Continue'
cmake -S $Source -B $bdir -G Ninja -DCMAKE_BUILD_TYPE=Release -DSHVI_BUILD_SCRIPT_RUNTIMES=OFF -DSHVI_BUILD_DOTNET=OFF 2>&1 | Out-Host
if ($LASTEXITCODE) { Fail 'cmake configure failed' }
cmake --build $bdir 2>&1 | Out-Host
if ($LASTEXITCODE) { Fail 'build failed' }
if (-not $SkipTests) {
    ctest --test-dir $bdir --output-on-failure 2>&1 | Out-Host
    if ($LASTEXITCODE) { Fail 'ScriptHook VI tests failed' }
}
if (Test-Path -LiteralPath $dist) { Remove-Item -LiteralPath $dist -Recurse -Force }
cmake --install $bdir --prefix $dist 2>&1 | Out-Null
if ($LASTEXITCODE) { Fail 'install failed' }
$ErrorActionPreference = 'Stop'

# ---- assemble the bundle -----------------------------------------------------------------
if (Test-Path -LiteralPath $bundle) { Remove-Item -LiteralPath $bundle -Recurse -Force }
$from = Join-Path $dist 'mods'
$files = @('ScriptHookVI.dll', 'shvi\shvi_crash.exe', "shvi\natives\$Build.json")
foreach ($f in $files) {
    $src = Join-Path $from $f
    if (-not (Test-Path -LiteralPath $src)) { Fail "missing from the install: $f" }
    $dst = Join-Path $bundle $f
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dst) | Out-Null
    Copy-Item -LiteralPath $src -Destination $dst
}

# ---- natives ViceMP needs beyond the default table -----------------------------------------
# The default table binds only behaviour-checked names. ViceMP's spawn-ped experiment also needs
# three names ScriptHook VI's trainer calls in game (docs/TRAINER.md §3; trainer.hpp:1209-1210).
# The session adds the heading pair (the trainer reads and sets headings in game) and
# SET_BLOCKING_OF_NON_TEMPORARY_EVENTS (named by code position only, not run in game; the
# session uses each only when it is bound, see SESSION_OPTIONAL_NATIVES), and the six action
# getters of ACTION_NATIVES (code position only, read-only; the session counts what they
# report), and the weapon pair of WEAPON_NATIVES (VI_GIVE_ITEM_TO_PED_ASYNC, called only through the
# host's script_native_task as ScriptHook VI's trainer gives weapons in game, docs/TRAINER.md §5,
# and HAS_PED_GOT_WEAPON, which the trainer reads in game). They are copied unchanged from
# ScriptHook VI's own full table
# (nativedb/db/<build>/native_table_full.json, which its docs say to install for the trainer);
# the loader still binds a name only when the handler id at its RVA matches (docs/NATIVEDB.md §5).
$extraNatives = @('DOES_ENTITY_EXIST', 'SET_ENTITY_AS_MISSION_ENTITY', 'DELETE_PED',
                  'GET_ENTITY_HEADING', 'SET_ENTITY_HEADING', 'SET_BLOCKING_OF_NON_TEMPORARY_EVENTS',
                  'IS_PED_SHOOTING', 'IS_PED_IN_MELEE_COMBAT', 'IS_PED_RUNNING', 'IS_PED_SPRINTING',
                  'IS_PED_JUMPING', 'IS_PED_RELOADING', 'VI_GIVE_ITEM_TO_PED_ASYNC', 'HAS_PED_GOT_WEAPON')
$tablePath = Join-Path $bundle "shvi\natives\$Build.json"
$full = Get-Content -LiteralPath (Join-Path $Source "nativedb\db\$Build\native_table_full.json")
$table = [IO.File]::ReadAllText($tablePath)
$nl = if ($table.Contains("`r`n")) { "`r`n" } else { "`n" }
$marker = '"natives": {'
$at = $table.IndexOf($marker)
if ($at -lt 0) { Fail "no `"natives`" object in $tablePath" }
$insert = ''
foreach ($n in $extraNatives) {
    if ($table.Contains("`"$n`":")) { Fail "$n is already in the default table; drop it from `$extraNatives" }
    $line = @($full | Where-Object { $_.TrimStart().StartsWith("`"$n`":") })
    if ($line.Count -ne 1) { Fail "${n}: expected one entry in native_table_full.json, found $($line.Count)" }
    $insert += $nl + '    ' + $line[0].Trim().TrimEnd(',') + ','
}
$table = $table.Insert($at + $marker.Length, $insert)
$parsed = $table | ConvertFrom-Json
foreach ($n in $extraNatives) { if (-not $parsed.natives.$n) { Fail "$n missing after the merge" } }
[IO.File]::WriteAllText($tablePath, $table, (New-Object Text.UTF8Encoding $false))
Write-Host "Native table: added $($extraNatives -join ', ') from native_table_full.json"

$lic = Join-Path $bundle 'shvi\licenses'
New-Item -ItemType Directory -Force -Path $lic | Out-Null
$deps = Join-Path $bdir '_deps'
$licenses = [ordered]@{
    'ScriptHookVI-GPL-3.0.txt' = Join-Path $Source 'LICENSE'
    'NativeDB-CC-BY-4.0.txt'   = Join-Path $Source 'nativedb\db\LICENSE'
    'MinHook.txt'              = Join-Path $deps 'minhook-src\LICENSE.txt'
    'DearImGui.txt'            = Join-Path $deps 'imgui-src\LICENSE.txt'
    'Zydis.txt'                = Join-Path $deps 'zydis-src\LICENSE'
    'Zycore.txt'               = Join-Path $deps 'zycore-src\LICENSE'
}
foreach ($name in $licenses.Keys) {
    if (-not (Test-Path -LiteralPath $licenses[$name])) { Fail "licence file not found: $($licenses[$name])" }
    Copy-Item -LiteralPath $licenses[$name] -Destination (Join-Path $lic $name)
}

$published = if ($Url -match '^https://') { $Url } else { $Upstream }
if ($published -ne $Url) { Write-Warning "SOURCE.txt names $Upstream, which is offline; set -Url to a public https:// copy before distributing" }
$lines = @(
    'ScriptHook VI, bundled with ViceMP. Code built unmodified from:',
    "  $published",
    "  commit $Pin",
    '  cmake -G Ninja -DCMAKE_BUILD_TYPE=Release -DSHVI_BUILD_SCRIPT_RUNTIMES=OFF -DSHVI_BUILD_DOTNET=OFF',
    'by ViceMP scripts\build-scripthook.ps1. ScriptHook VI is GPL-3.0-or-later; its NativeDB',
    "(shvi\natives\$Build.json) is CC BY 4.0: GTA VI NativeDB from ScriptHook VI. Licences in shvi\licenses.",
    "ViceMP changed one file: shvi\natives\$Build.json is the default table plus the unchanged",
    "entries for $($extraNatives -join ', ')",
    "copied from nativedb\db\$Build\native_table_full.json of the same commit.",
    'The native names are strings from the game and belong to their owners.',
    '',
    'SHA-256:'
)
foreach ($f in $files) { $lines += "  $((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $bundle $f)).Hash.ToLower())  $f" }
Set-Content -LiteralPath (Join-Path $bundle 'shvi\SOURCE.txt') -Value $lines -Encoding utf8
Write-Host ''
$lines | Select-Object -Last ($files.Count + 1) | Out-Host
Write-Host "Bundle:  $bundle"
