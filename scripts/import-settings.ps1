# Imports a player's existing Vodka or LarpCity settings into ViceMP's portable folder, on
# request. Sources are only READ: nothing of the player's setup is changed (ARCHITECTURE.md D9).
# Saves are never imported; test runs keep their own.
#
#   scripts\import-settings.cmd                        from Vodka (launcher settings, or VODKA_EXE)
#   scripts\import-settings.cmd -IncludeCache          also copy Vodka's shader cache (large)
#   scripts\import-settings.cmd -From LarpCity -LarpCityRoot D:\Larp
#   add -DryRun to see what would be copied, -Force to replace earlier imports
#
# What is imported, and where each source location comes from:
#   Vodka v0.7.0 (ad61e45734ef790fe2de3f16e425eb566e48fc2d)
#     launch.json      <- launcher-config.json: paths.larpExe/gameDir/shaderReplace, launch, theme
#                         (launcher/src-tauri/src/config.rs); vodka-test.ps1 reads it first
#     data\7952987A\settings.ini <- <data>\7952987A\settings.ini (launcher/src-tauri/src/settings.rs)
#     bindings.ini     <- paths.bindings, else <gameDir>\bindings.ini, else <data>\bindings.ini
#                         (launcher process.rs prepare_command); without the launcher: beside
#                         vodka.exe, else %LOCALAPPDATA%\larp\bindings.ini (larp-hle mnk.rs)
#     cache\           <- paths.cacheDir, only with -IncludeCache
#     <data> without the launcher: LARP_DATA_DIR, else data\ beside vodka.exe, else
#                         %LOCALAPPDATA%\larp\data (crates/larp-core/src/config.rs)
#   LarpCity (larpcity/larp 3c9c2d91832adafb3d9b4cf4d9862a4641aec44b)
#     data\7952987A\settings.ini <- <root>\data\7952987A\settings.ini (its launchers set
#                         LARP_DATA_DIR=<root>\data, docs/launchers), else
#                         %LOCALAPPDATA%\larp\data\7952987A\settings.ini (larp-core/src/config.rs).
#                         Vodka ignores, with a log line, keys it does not know.
#     controls.ini is NOT imported: its format differs from Vodka's bindings.ini.
[CmdletBinding()]
param(
    [ValidateSet('Vodka', 'LarpCity')][string]$From = 'Vodka',
    [string]$LarpCityRoot,
    [switch]$IncludeCache,
    [switch]$Force,
    [switch]$DryRun,
    [string]$Portable
)

$ErrorActionPreference = 'Stop'
function Fail([string]$msg) { Write-Host "import-settings: $msg" -ForegroundColor Red; exit 1 }
function Under([string]$path, [string]$root) {
    $p = [IO.Path]::GetFullPath($path).TrimEnd('\') + '\'; $r = [IO.Path]::GetFullPath($root).TrimEnd('\') + '\'
    $p.StartsWith($r, [StringComparison]::OrdinalIgnoreCase)
}

$repo = Split-Path -Parent $PSScriptRoot
if (-not $Portable) { $Portable = if ($env:VICEMP_PORTABLE) { $env:VICEMP_PORTABLE } else { Join-Path $repo 'portable' } }
$Portable = [IO.Path]::GetFullPath($Portable)
$launcherRoot = Join-Path $env:APPDATA 'app.skuza.vodka'
if (Under $Portable $launcherRoot) { Fail "refusing: the portable folder $Portable is inside the Vodka launcher's folder" }

$plan = New-Object System.Collections.Generic.List[object]
function Plan([string]$what, [string]$src, [string]$dst, [switch]$Dir) {
    if (-not $src) { Write-Host ("  {0,-14} not found, skipped" -f $what); return }
    if (Under $src $Portable) { Fail "internal error: source $src is inside the portable folder" }
    if (-not (Under $dst $Portable)) { Fail "internal error: destination $dst is outside the portable folder" }
    $plan.Add([pscustomobject]@{ What = $what; Src = $src; Dst = $dst; Dir = [bool]$Dir })
}
function FirstFile([string[]]$candidates) {
    foreach ($c in $candidates) { if ($c -and (Test-Path -LiteralPath $c -PathType Leaf)) { return $c } }
    return $null
}

$settingsDst = Join-Path $Portable 'data\7952987A\settings.ini'
Write-Host "Importing from $From into $Portable"

if ($From -eq 'Vodka') {
    $cfgFile = Join-Path $launcherRoot 'launcher-config.json'
    if (Test-Path -LiteralPath $cfgFile) {
        Write-Host "  using the Vodka launcher's settings: $cfgFile"
        $cfg = Get-Content -Raw -LiteralPath $cfgFile | ConvertFrom-Json
        $paths = $cfg.paths
        $data = $paths.dataDir
        $launch = [ordered]@{
            source = $cfgFile
            paths  = [ordered]@{ larpExe = $paths.larpExe; gameDir = $paths.gameDir; shaderReplace = $paths.shaderReplace }
            launch = $cfg.launch
            theme  = $cfg.theme
        }
        $launchTmp = Join-Path ([IO.Path]::GetTempPath()) ("vicemp-launch-{0}.json" -f [guid]::NewGuid())
        $launch | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $launchTmp -Encoding UTF8
        Plan 'launch options' $launchTmp (Join-Path $Portable 'launch.json')
        Plan 'settings.ini' (FirstFile @($(if ($data) { Join-Path $data '7952987A\settings.ini' }))) $settingsDst
        Plan 'bindings.ini' (FirstFile @($paths.bindings, $(if ($paths.gameDir) { Join-Path $paths.gameDir 'bindings.ini' }), $(if ($data) { Join-Path $data 'bindings.ini' }))) (Join-Path $Portable 'bindings.ini')
        if ($IncludeCache) {
            if ($paths.cacheDir -and (Test-Path -LiteralPath $paths.cacheDir -PathType Container)) { Plan 'shader cache' $paths.cacheDir (Join-Path $Portable 'cache') -Dir }
            else { Plan 'shader cache' $null $null }
        }
    } else {
        if (-not $env:VODKA_EXE) { Fail "no Vodka launcher settings found ($cfgFile); set VODKA_EXE to your vodka.exe" }
        $exeDir = Split-Path -Parent ([IO.Path]::GetFullPath($env:VODKA_EXE))
        Write-Host "  no Vodka launcher settings; using vodka.exe in $exeDir"
        $data = if ($env:LARP_DATA_DIR) { $env:LARP_DATA_DIR } elseif (Test-Path -LiteralPath (Join-Path $exeDir 'data') -PathType Container) { Join-Path $exeDir 'data' } else { Join-Path $env:LOCALAPPDATA 'larp\data' }
        Plan 'settings.ini' (FirstFile @((Join-Path $data '7952987A\settings.ini'))) $settingsDst
        Plan 'bindings.ini' (FirstFile @($env:LARP_MNK_BINDINGS, (Join-Path $exeDir 'bindings.ini'), (Join-Path $env:LOCALAPPDATA 'larp\bindings.ini'))) (Join-Path $Portable 'bindings.ini')
        if ($IncludeCache) {
            $cache = if ($env:LARP_CACHE_DIR) { $env:LARP_CACHE_DIR } elseif (Test-Path -LiteralPath (Join-Path $exeDir 'cache') -PathType Container) { Join-Path $exeDir 'cache' } else { Join-Path $env:LOCALAPPDATA 'larp\cache' }
            Plan 'shader cache' $(if (Test-Path -LiteralPath $cache -PathType Container) { $cache }) (Join-Path $Portable 'cache') -Dir
        }
    }
} else {
    $candidates = @()
    if ($LarpCityRoot) { $candidates += Join-Path $LarpCityRoot 'data\7952987A\settings.ini' }
    $candidates += Join-Path $env:LOCALAPPDATA 'larp\data\7952987A\settings.ini'
    Plan 'settings.ini' (FirstFile $candidates) $settingsDst
    if ($IncludeCache) { Write-Host '  shader cache   not imported from LarpCity (another runtime builds its own)' }
    Write-Host '  controls.ini   not imported: LarpCity''s keybind format differs from Vodka''s bindings.ini'
}

if ($plan.Count -eq 0) { Write-Host 'Nothing to import.'; exit 0 }
$copied = 0
foreach ($item in $plan) {
    $exists = Test-Path -LiteralPath $item.Dst
    if ($exists -and -not $Force -and -not $item.Dir) { Write-Host ("  {0,-14} already imported, kept ({1}); -Force replaces it" -f $item.What, $item.Dst); continue }
    $label = if ($item.What -eq 'launch options') { 'Vodka launcher settings' } else { $item.Src }
    Write-Host ("  {0,-14} {1} -> {2}" -f $item.What, $label, $item.Dst)
    if ($DryRun) { continue }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $item.Dst) | Out-Null
    if ($item.Dir) {
        # Copy only; never mirror (no deletion anywhere). Existing files are skipped unless -Force.
        $opts = @('/E', '/COPY:DAT', '/DCOPY:T', '/MT:16', '/R:1', '/W:1', '/NFL', '/NDL', '/NP', '/XJ')
        if (-not $Force) { $opts += '/XC', '/XN', '/XO' }
        & robocopy $item.Src $item.Dst @opts | Out-Null
        if ($LASTEXITCODE -ge 8) { Fail "copying $($item.What) failed (robocopy $LASTEXITCODE)" }
    } else {
        Copy-Item -LiteralPath $item.Src -Destination $item.Dst -Force
        if ((Get-FileHash -LiteralPath $item.Src).Hash -ne (Get-FileHash -LiteralPath $item.Dst).Hash) { Fail "copy of $($item.What) does not match its source" }
    }
    $copied++
}
Get-ChildItem -LiteralPath ([IO.Path]::GetTempPath()) -Filter 'vicemp-launch-*.json' -ErrorAction SilentlyContinue | Remove-Item -ErrorAction SilentlyContinue
if ($DryRun) { Write-Host 'Dry run: nothing copied.' } else { Write-Host "Imported $copied item(s). Your original files were only read." }
