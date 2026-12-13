# Makes another portable folder from an existing one, so a second copy of the game can run beside
# the first (two clients on one PC). Each copy then has its own saves, cache, mods, logs and key
# bindings: two running games never write the same file.
#
#   scripts\new-portable.cmd -To portable2              copy portable -> portable2
#   scripts\new-portable.cmd -From portable -To portable2 -Update   refresh an existing copy
#
# Copies launch.json, bindings.ini, data\ (ViceMP's test saves and Vodka settings.ini) and cache\
# (shaders, large; copied so the second game does not rebuild it). mods\ is filled by
# vodka-test.cmd on each run. Reads only from the source portable folder: never from a player's
# Vodka setup (AGENTS.md rule 10). Then: scripts\vodka-test.cmd -Portable portable2
[CmdletBinding()]
param([string]$From, [Parameter(Mandatory)][string]$To, [switch]$Update)

$ErrorActionPreference = 'Stop'
function Fail([string]$msg) { Write-Host "new-portable: $msg" -ForegroundColor Red; exit 1 }

$repo = Split-Path -Parent $PSScriptRoot
if (-not $From) { $From = Join-Path $repo 'portable' }
if (-not [IO.Path]::IsPathRooted($From)) { $From = Join-Path $repo $From }
if (-not [IO.Path]::IsPathRooted($To)) { $To = Join-Path $repo $To }
$From = [IO.Path]::GetFullPath($From).TrimEnd('\')
$To = [IO.Path]::GetFullPath($To).TrimEnd('\')
$launcherRoot = (Join-Path $env:APPDATA 'app.skuza.vodka').TrimEnd('\')
foreach ($p in $From, $To) {
    if ($p.StartsWith($launcherRoot, [StringComparison]::OrdinalIgnoreCase)) { Fail "refusing: $p is inside the Vodka launcher's folder" }
}
if ($From -ieq $To) { Fail 'source and destination are the same folder' }
if ($To.StartsWith($From + '\', [StringComparison]::OrdinalIgnoreCase) -or $From.StartsWith($To + '\', [StringComparison]::OrdinalIgnoreCase)) { Fail 'one folder is inside the other' }
if (-not (Test-Path -LiteralPath (Join-Path $From 'data\vicemp-test-data.txt'))) { Fail "$From is not a ViceMP portable folder (no data\vicemp-test-data.txt)" }
if ((Test-Path -LiteralPath $To) -and -not $Update) { Fail "$To exists; pass -Update to refresh it" }
if ($Update -and (Test-Path -LiteralPath $To) -and -not (Test-Path -LiteralPath (Join-Path $To 'data\vicemp-test-data.txt'))) { Fail "$To is not a ViceMP portable folder; not touching it" }
if (Get-Process vodka -ErrorAction SilentlyContinue) { Fail 'a game is running; close it first (its cache and saves may be changing)' }

New-Item -ItemType Directory -Force -Path $To | Out-Null
foreach ($f in 'launch.json', 'bindings.ini') {
    $src = Join-Path $From $f
    if (Test-Path -LiteralPath $src) { Copy-Item -LiteralPath $src -Destination (Join-Path $To $f) -Force }
}
foreach ($d in 'data', 'cache') {
    $src = Join-Path $From $d
    if (-not (Test-Path -LiteralPath $src)) { continue }
    Write-Host "Copying $d ..."
    # /E subfolders, /XO keep newer files at the destination, no deletes; quiet output.
    robocopy $src (Join-Path $To $d) /E /XO /R:1 /W:1 /NFL /NDL /NJH /NP | Out-Host
    if ($LASTEXITCODE -ge 8) { Fail "robocopy failed copying $d (exit $LASTEXITCODE)" }
}
Write-Host "Made $To. Start it with: scripts\vodka-test.cmd -Portable `"$To`""
exit 0
