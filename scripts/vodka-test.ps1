# Starts the game under Vodka for ViceMP testing, the way the Vodka launcher's Play does, but
# from ViceMP's own portable folder: nothing of anyone's existing Vodka setup is written
# (saves, settings, cache, key bindings, mods folder, launcher settings). ARCHITECTURE.md D9.
#
#   scripts\vodka-test.cmd            start the game
#   scripts\vodka-test.cmd -DryRun    print what would run, start nothing
#   scripts\vodka-test.cmd -Probe 192.168.0.10:7788   the plugin joins that server once, logs
#                                      the answer to vicemp.log and leaves (VICEMP_PROBE)
#   scripts\vodka-test.cmd -NoVise         run without the bundled VISE (-NoScriptHook still works)
#   scripts\vodka-test.cmd -ReadPlayer     experiment: the plugin reads the player's position and
#                                      rotation (read-only natives) and logs them raw
#                                      (VICEMP_EXPERIMENT=read-player)
#   scripts\vodka-test.cmd -SpawnPed       experiment: once a save is loaded, the plugin creates one ped
#                                      2 m from the player, logs it for 10 s, then deletes it
#                                      (VICEMP_EXPERIMENT=spawn-ped; may be combined with -ReadPlayer)
#   scripts\vodka-test.cmd -Server 127.0.0.1:7788 [-Name alice]   experiment: once a save is loaded,
#                                      join that ViceMP server, send the player's position and show
#                                      other players as peds (VICEMP_EXPERIMENT=session, VICEMP_SERVER)
#   ... -Server host:port -ServerKey <64 hex digits>   pin the server's key (the "server key" line
#                                      of its log; VICEMP_SERVER_KEY). Without it the first join
#                                      trusts the server's key and remembers it in
#                                      portable\known_servers.txt; later joins refuse another key
#
# VISE (built by scripts\build-vise.cmd) is copied into portable\mods\vise, with its loader
# portable\mods\vicemp_vise.dll (cargo build --release -p vicemp-vise-loader), which Vodka loads
# and which starts VISE with portable\mods\vise as its root. The plugin goes in as a VISE
# ScriptHook VI plugin, portable\mods\vise\plugins\vicemp.asi (ARCHITECTURE.md D10). VISE's own
# xinput1_4.dll proxy is never used: nothing goes beside vodka.exe. Logs: portable\mods\
# vicemp_vise.log, portable\mods\vise\vise.log and portable\mods\vise\plugins\vicemp.log. With
# -NoVise the plugin is portable\mods\vicemp.dll, loaded by Vodka, and has no tick.
#
# vodka.exe, the game folder and the launch options (console, resolution, DLC, graphics, pad)
# come from portable\launch.json once imported (scripts\import-settings.cmd), else they are
# READ from the Vodka launcher's settings (%APPDATA%\app.skuza.vodka\launcher-config.json).
# The command and variables mirror Vodka v0.7.0 launcher/src-tauri/src/process.rs
# `prepare_command` (commit ad61e45734ef790fe2de3f16e425eb566e48fc2d), with these replaced:
#   LARP_DATA_DIR     -> portable\data      (test saves, Vodka settings.ini)
#   LARP_CACHE_DIR    -> portable\cache     (shaders; the first run rebuilds it unless copied)
#   LARP_MODS_DIR     -> portable\mods      (vicemp_vise.dll, vise\, vicemp)
#   LARP_MNK_BINDINGS -> portable\bindings.ini, always: Vodka creates defaults there when it is
#                        missing and saves in-game rebinds there (larp-hle mnk.rs); left unset,
#                        it would use a bindings.ini beside vodka.exe
# Not applied: the MFG unlocker (the launcher writes a file beside vodka.exe for it).
[CmdletBinding()]
param([switch]$DryRun, [string]$Portable, [string]$Probe, [Alias('NoScriptHook')][switch]$NoVise, [switch]$ReadPlayer, [switch]$SpawnPed, [string]$Server, [string]$Name, [string]$ServerKey, [switch]$ClientScripts, [switch]$LarpCity)

$ErrorActionPreference = 'Stop'
function Fail([string]$msg) { Write-Host "vodka-test: $msg" -ForegroundColor Red; exit 1 }
if ($ClientScripts -and -not $Server) { Fail '-ClientScripts needs -Server host:port' }

$repo = Split-Path -Parent $PSScriptRoot
$portableRoot = Join-Path $repo 'portable'
if ($repo -match '\\portable\\app\\[0-9a-f]{20}$') {
    $portableRoot = Split-Path -Parent (Split-Path -Parent $repo)
}
if ($LarpCity) {
    # Only use a fresh launcher installation. Never stage mods in an existing Larp folder.
    $Portable = Join-Path $portableRoot 'larpcity'
    $pattern = '\A' + [regex]::Escape($Portable) + '\\(?:versions\\[0-9a-f]{16}\\)?bin\\larp\.exe\z'
    if ($env:VODKA_EXE -notmatch $pattern) {
        Fail 'Use the launcher to install LarpCity into portable\larpcity first.'
    }
}
if (-not $Portable) { $Portable = if ($env:VICEMP_PORTABLE) { $env:VICEMP_PORTABLE } else { $portableRoot } }
$Portable = [IO.Path]::GetFullPath($Portable)
$launcherRoot = Join-Path $env:APPDATA 'app.skuza.vodka'
if ($Portable.TrimEnd('\').StartsWith($launcherRoot.TrimEnd('\'), [StringComparison]::OrdinalIgnoreCase)) {
    Fail "refusing: the portable folder $Portable is inside the Vodka launcher's folder $launcherRoot"
}

# ---- the Vodka launcher's settings, read only --------------------------------------------
$imported = Join-Path $Portable 'launch.json'
$cfgFile = if (Test-Path -LiteralPath $imported) { $imported } else { Join-Path $launcherRoot 'launcher-config.json' }
$cfg = if (!$LarpCity -and (Test-Path -LiteralPath $cfgFile)) { Get-Content -Raw -LiteralPath $cfgFile | ConvertFrom-Json } else { $null }
if ($cfg) { Write-Host "Options:    $cfgFile (read only)" }
function Opt($section, [string]$name, $default) {
    if ($section -and ($section.PSObject.Properties.Name -contains $name) -and $null -ne $section.$name) { $section.$name } else { $default }
}
$paths = if ($cfg) { $cfg.paths } else { $null }
$launch = if ($cfg) { $cfg.launch } else { $null }

$vodka = if ($env:VODKA_EXE) { $env:VODKA_EXE } else { Opt $paths 'larpExe' '' }
$game = if ($env:LARP_GAME_DIR) { $env:LARP_GAME_DIR } else { Opt $paths 'gameDir' '' }
if (-not $vodka -or -not (Test-Path -LiteralPath $vodka -PathType Leaf)) { Fail "vodka.exe not found ('$vodka'); set VODKA_EXE" }
if ([IO.Path]::GetFileName($vodka) -ieq 'vodka-launcher.exe') { Fail "VODKA_EXE is the launcher; point it at vodka.exe" }
$gameExe = Join-Path $game 'game_scarlett_master.exe'
if (-not $game -or -not (Test-Path -LiteralPath $gameExe -PathType Leaf)) { Fail "game not found ('$gameExe'); set LARP_GAME_DIR" }
$root = Split-Path -Parent $vodka

if (Opt $launch 'disableNativeMods' $false) { Fail "native mods are disabled in the Vodka launcher (LARP_NO_MODS), so vicemp.dll could not load" }
if (Test-Path -LiteralPath (Join-Path $root 'mods\vicemp.dll')) { Fail "found vicemp.dll in $root\mods; remove it: ViceMP loads only from its portable mods folder" }
$dll = Join-Path $repo 'target\release\vicemp.dll'
if (-not (Test-Path -LiteralPath $dll)) { Fail "$dll not found; build it: cargo build --release -p vicemp-client" }
# Vodka loads its own mods folder as well as ours, and a VISE installed beside vodka.exe
# (its xinput1_4.dll proxy) starts with every run: either would start a second script host.
# ViceMP brings its own; it never moves the player's files, it only stops.
foreach ($f in 'mods\ScriptHookVI.dll', 'mods\vicemp_vise.dll', 'mods\vise_core.dll', 'xinput1_4.dll', 'vise_core.dll') {
    if (Test-Path -LiteralPath (Join-Path $root $f)) { Fail "found $root\$f; ViceMP brings its own script host (VISE) in its portable mods folder. Use a copy of the runner without it for test runs" }
}
if (($ReadPlayer -or $SpawnPed -or $Server) -and $NoVise) { Fail '-ReadPlayer, -SpawnPed and -Server need VISE (natives are called through it); drop -NoVise' }
$vise = Join-Path $repo 'target\vise\bundle'
$loader = Join-Path $repo 'target\release\vicemp_vise.dll'
if (-not $NoVise) {
    if (-not (Test-Path -LiteralPath (Join-Path $vise 'vise\vise_core.dll'))) { Fail "$vise not found; build it: scripts\build-vise.cmd (or run with -NoVise)" }
    if (-not (Test-Path -LiteralPath $loader)) { Fail "$loader not found; build it: cargo build --release -p vicemp-vise-loader" }
}

# ---- portable folders --------------------------------------------------------------------
$data = Join-Path $Portable 'data'; $cache = Join-Path $Portable 'cache'; $mods = Join-Path $Portable 'mods'
if ($LarpCity) {
    # LarpCity scans the selected build's root for mods. User data stays stable across versions.
    $mods = Join-Path (Split-Path -Parent $root) 'mods'
    foreach ($dir in $Portable, (Join-Path $Portable 'versions'), (Split-Path -Parent $root), $root, $mods) {
        if ((Test-Path -LiteralPath $dir) -and ((Get-Item -LiteralPath $dir -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Fail "refusing linked runtime path: $dir"
        }
    }
}
$bindings = Join-Path $Portable 'bindings.ini'
$marker = Join-Path $data 'vicemp-test-data.txt'   # the plugin refuses multiplayer without it
if (-not $DryRun) {
    foreach ($d in $data, $cache, $mods) { New-Item -ItemType Directory -Force -Path $d | Out-Null }
    if (-not (Test-Path -LiteralPath $marker)) { Set-Content -LiteralPath $marker -Value 'ViceMP test data folder. Saves here are test saves, not your own.' }
    # Exactly one copy of the plugin and one script host, where their loaders look; earlier
    # runs' copies are ours. ScriptHookVI.dll and shvi\plugins\vicemp.asi are left from before
    # ViceMP moved to VISE.
    $loaderDst = Join-Path $mods 'vicemp_vise.dll'
    $asOwn = Join-Path $mods 'vicemp.dll'
    $asPlugin = Join-Path $mods 'vise\plugins\vicemp.asi'
    foreach ($f in (Join-Path $mods 'ScriptHookVI.dll'), (Join-Path $mods 'shvi\plugins\vicemp.asi')) { if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f } }
    if ($NoVise) {
        foreach ($f in $loaderDst, $asPlugin) { if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f } }
        Copy-Item -LiteralPath $dll -Destination $asOwn -Force
    } else {
        if (Test-Path -LiteralPath $asOwn) { Remove-Item -LiteralPath $asOwn }
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $asPlugin) | Out-Null
        Copy-Item -LiteralPath $dll -Destination $asPlugin -Force
        Copy-Item -LiteralPath $loader -Destination $loaderDst -Force
        Get-ChildItem -LiteralPath $vise -Recurse -File | ForEach-Object {
            $dst = Join-Path $mods $_.FullName.Substring($vise.Length + 1)
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dst) | Out-Null
            Copy-Item -LiteralPath $_.FullName -Destination $dst -Force
        }
    }
}

# ---- environment, as prepare_command builds it --------------------------------------------
$managed = 'LARP_LOG LARP_GAME_DIR LARP_CACHE_DIR LARP_SHADER_REPLACE LARP_DATA_DIR LARP_DLSS_PATH LARP_FSR_PATH LARP_XESS_PATH LARP_STREAMLINE_DIR LARP_MNK_BINDINGS LARP_OVERLAY_THEME LARP_XESS_FG LARP_MFG_UNLOCKER LARP_DLSS_PRESET LARP_DLSS_INT8 LARP_DLSS_INT8_DIR LARP_OWNED LARP_RT LARP_SUBRENDER_WORKERS LARP_LAZY_PIPELINES LARP_PERF_OVERLAY LARP_HIDE_PIPELINE_BANNER LARP_GAME_LANGUAGE LARP_ULTRAWIDE LARP_MODS_DIR LARP_NO_TEARING LARP_VSYNC LARP_ASYNC_COMPUTE LARP_WEATHER_FIX LARP_DS_TRIGGERS LARP_DS_HAPTICS LARP_DS_TRIGGER_STRENGTH LARP_DS_LIGHTBAR LARP_MIP_BIAS LARP_KEPT_MIPS_MB LARP_DSTORAGE_CACHE_GB LARP_RESOLUTION LARP_NO_MODS' -split ' '
$envs = [ordered]@{}
$envs.LARP_LOG = 'info'; $envs.NO_COLOR = '1'
$envs.LARP_GAME_DIR = $game
$envs.LARP_CACHE_DIR = $cache
$shaderReplace = Opt $paths 'shaderReplace' ''
if (-not $shaderReplace) { $shaderReplace = Join-Path $root 'shader-replace' }
if ($LarpCity) {
    # larpcity/larp 3c9c2d9 apps/larp/src/mods.rs load_mods and docs/environment-variables.md
    $envs.LOCALAPPDATA = Join-Path $Portable 'local'
    $envs.LARP_CONTROLS_INI = Join-Path $Portable 'controls.ini'
} else {
    if ($root -ieq (Join-Path $portableRoot 'vodka') -or $root.StartsWith((Join-Path $portableRoot 'vodka\'), [StringComparison]::OrdinalIgnoreCase)) {
        $shaderReplace = Join-Path $root 'shader-replace'
    }
    if (-not (Test-Path -LiteralPath $shaderReplace -PathType Container)) { Fail "missing shader-replace folder: $shaderReplace" }
    $envs.LARP_SHADER_REPLACE = $shaderReplace
}
$envs.LARP_DATA_DIR = $data
function RuntimeDir([string]$sub, [string[]]$markers) {
    foreach ($dir in (Join-Path $root $sub), (Join-Path (Join-Path $game 'bin') $sub)) {
        foreach ($m in $markers) { if (Test-Path -LiteralPath (Join-Path $dir $m) -PathType Leaf) { return $dir } }
    }
    return $null
}
$envs.LARP_DLSS_PATH = (RuntimeDir 'dlss' 'nvngx_dlss.dll'), (Join-Path $root 'dlss') | Where-Object { $_ } | Select-Object -First 1
$envs.LARP_FSR_PATH = (RuntimeDir 'fsr' 'amd_fidelityfx_loader_dx12.dll'), (Join-Path $root 'fsr') | Where-Object { $_ } | Select-Object -First 1
$envs.LARP_XESS_PATH = (RuntimeDir 'xess' 'libxess.dll', 'libxess_fg.dll'), (Join-Path $root 'xess') | Where-Object { $_ } | Select-Object -First 1
$streamline = RuntimeDir 'streamline' 'sl.interposer.dll'
if ($streamline) { $envs.LARP_STREAMLINE_DIR = $streamline }
$envs.LARP_MNK_BINDINGS = $bindings
if ($Probe) { $envs.VICEMP_PROBE = $Probe }
$experiments = @()
if ($ReadPlayer) { $experiments += 'read-player' }
if ($SpawnPed) { $experiments += 'spawn-ped' }
if ($Server) { $experiments += 'session'; $envs.VICEMP_SERVER = $Server }
if ($Name) { $envs.VICEMP_NAME = $Name }
if ($ServerKey) {
    if ($ServerKey -notmatch '^[0-9a-fA-F]{64}$') { Fail "-ServerKey must be 64 hex digits (the server's 'server key' log line)" }
    $envs.VICEMP_SERVER_KEY = $ServerKey
}
# The plugin remembers server keys only here (portable\known_servers.txt), never elsewhere.
$envs.VICEMP_PORTABLE = $Portable
if ($ClientScripts) { $envs.VICEMP_CLIENT_SCRIPTS = '1' }
if ($experiments) { $envs.VICEMP_EXPERIMENT = $experiments -join ',' }
$theme = if ($cfg -and $cfg.theme) { $cfg.theme } else { $null }
$themeParts = @(Opt $theme 'preset' 'zinc')
if ($theme -and $theme.colors) { foreach ($p in $theme.colors.PSObject.Properties) { $themeParts += "$($p.Name)=$($p.Value)" } }
$envs.LARP_OVERLAY_THEME = $themeParts -join ';'

# XeSS frame generation comes from the (portable) Vodka settings.ini, as in the launcher.
$settings = @{}
$settingsIni = Join-Path $data '7952987A\settings.ini'
if (Test-Path -LiteralPath $settingsIni) {
    foreach ($line in Get-Content -LiteralPath $settingsIni) {
        if ($line -match '^\s*([^#;\[\s][^=]*?)\s*=\s*([^;#]*?)\s*(?:[;#].*)?$') { $settings[$Matches[1]] = $Matches[2] }
    }
}
$xessFg = if ($settings['frame_generator'] -eq 'xess') { @{ '2x' = '2'; '3x' = '3'; '4x' = '4' }[$settings['frame_generation']] } else { $null }
if ($xessFg) { $envs.LARP_XESS_FG = $xessFg }
elseif (Opt $launch 'useMfgUnlocker' $true) { Write-Host 'vodka-test: note: the MFG unlocker is not applied in test runs' -ForegroundColor Yellow }

$resolution = Opt $launch 'resolution' 'default'
if ($resolution -ne 'default') { $envs.LARP_RESOLUTION = $resolution }
$dlssPreset = Opt $launch 'dlssPreset' 'default'
if ($dlssPreset -ne 'default') { $envs.LARP_DLSS_PRESET = $dlssPreset }
$int8 = Opt $launch 'dlssInt8' 'off'
if ($int8 -ne 'off') {
    $envs.LARP_DLSS_INT8 = $int8
    $envs.LARP_DLSS_INT8_DIR = (RuntimeDir 'dlss-int8' 'dlssg_sm86.dll'), (Join-Path $root 'dlss-int8') | Where-Object { $_ } | Select-Object -First 1
}
$owned = @()
if (Opt $launch 'ultimateEdition' $false) { $owned += '9PN4LLBR8RCH' }
if (Opt $launch 'viceCityPack' $false) { $owned += '9PLVSSH8849X' }
if ($owned) { $envs.LARP_OWNED = $owned -join ',' }
$bool = { param($v) if ($v) { '1' } else { '0' } }
$envs.LARP_RT = 'hardware'
$envs.LARP_SUBRENDER_WORKERS = [string](Opt $launch 'subrenderWorkers' 8)
$envs.LARP_LAZY_PIPELINES = & $bool (Opt $launch 'lazyPipelines' $false)
$envs.LARP_PERF_OVERLAY = & $bool (Opt $launch 'perfOverlay' $false)
$envs.LARP_ULTRAWIDE = & $bool (Opt $launch 'ultrawide' $false)
$envs.LARP_MODS_DIR = $mods
if (Opt $launch 'hidePipelineBanner' $false) { $envs.LARP_HIDE_PIPELINE_BANNER = '1' }
$lang = Opt $launch 'gameLanguage' 'auto'
if ($lang -and $lang -ne 'auto') { $envs.LARP_GAME_LANGUAGE = $lang }
if (-not (Opt $launch 'allowTearing' $true)) { $envs.LARP_NO_TEARING = '1' }
if (Opt $launch 'vsync' $false) { $envs.LARP_VSYNC = '1' }
if (-not (Opt $launch 'asyncCompute' $true)) { $envs.LARP_ASYNC_COMPUTE = '0' }
if (Opt $launch 'weatherFix' $false) { $envs.LARP_WEATHER_FIX = '1' }
if (Opt $launch 'gpuCrashDiagnostics' $false) { $envs.LARP_D3D12_DRED = '1' }
switch (Opt $launch 'dsInput' 'auto') {
    'native' { $envs.LARP_DUALSENSE = 'native'; $envs.LARP_DS_SDL = '0' }
    'sdl' { $envs.LARP_DUALSENSE = 'auto'; $envs.LARP_DS_SDL = '1' }
}
if (-not (Opt $launch 'dsTriggers' $true)) { $envs.LARP_DS_TRIGGERS = '0' }
if (-not (Opt $launch 'dsHaptics' $true)) { $envs.LARP_DS_HAPTICS = '0' }
$strength = Opt $launch 'dsTriggerStrength' 'strong'
if ($strength -in 'strong', 'medium', 'weak', 'off') { $envs.LARP_DS_TRIGGER_STRENGTH = $strength }
$lightbar = Opt $launch 'dsLightbar' 'dynamic'
if ($lightbar -and $lightbar -ne 'dynamic') { $envs.LARP_DS_LIGHTBAR = $lightbar }
foreach ($pair in @(@('mipBias', 'LARP_MIP_BIAS'), @('keptMipsMb', 'LARP_KEPT_MIPS_MB'), @('dstorageCacheGb', 'LARP_DSTORAGE_CACHE_GB'))) {
    $v = Opt $launch $pair[0] $null
    if ($null -ne $v -and "$v" -ne '') { $envs[$pair[1]] = [string]$v }
}

# ---- arguments --------------------------------------------------------------------------
$console = Opt $launch 'console' 'series-s'
if ($env:VICEMP_CONSOLE -in 'series-s','series-x') { $console = $env:VICEMP_CONSOLE }
$argv = @('run', $gameExe, '--execute', '--console', $console)
foreach ($pair in @(@('streamBudget', '--stream-budget'), @('cardBudget', '--card-budget'))) {
    $v = Opt $launch $pair[0] $null
    if ($null -ne $v -and "$v" -ne '') { $argv += $pair[1], [string]$v }
}
$argv += '--'
if (Opt $launch 'skipIntro' $true) { $argv += '-skipToIIS' }

# Every path ViceMP lets Vodka write to must be under the portable folder.
foreach ($k in 'LARP_DATA_DIR', 'LARP_CACHE_DIR', 'LARP_MODS_DIR', 'LARP_MNK_BINDINGS') {
    if ($envs.Contains($k) -and -not ([IO.Path]::GetFullPath($envs[$k])).StartsWith($Portable, [StringComparison]::OrdinalIgnoreCase)) { Fail "internal error: $k is outside the portable folder" }
}

Write-Host "Runtime:    $vodka"
Write-Host "Game:       $game"
Write-Host "Portable:   $Portable  (data, cache, mods, bindings.ini$(if (-not (Test-Path -LiteralPath $bindings)) { ': Vodka will create defaults' }))"
Write-Host "Command:    $([IO.Path]::GetFileName($vodka)) $($argv -join ' ')"
foreach ($k in $envs.Keys) { Write-Host ("  {0}={1}" -f $k, $envs[$k]) }
if ($DryRun) { Write-Host 'Dry run: nothing started, nothing written.'; exit 0 }

foreach ($k in $managed + 'VICEMP_PROBE', 'VICEMP_EXPERIMENT', 'VICEMP_SERVER', 'VICEMP_NAME', 'VICEMP_SERVER_KEY', 'VICEMP_PORTABLE', 'VICEMP_CLIENT_SCRIPTS') { Remove-Item -LiteralPath "Env:$k" -ErrorAction SilentlyContinue }
foreach ($k in $envs.Keys) { Set-Item -LiteralPath "Env:$k" -Value $envs[$k] }
$pluginLog = if ($NoVise) { Join-Path $mods 'vicemp.log' } else { Join-Path $mods 'vise\plugins\vicemp.log' }
Write-Host "Starting. The plugin log is $pluginLog$(if (-not $NoVise) { "; VISE's is $(Join-Path $mods 'vise\vise.log'), its loader's $(Join-Path $mods 'vicemp_vise.log')" })"
$quoted = $argv | ForEach-Object { if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }
$p = Start-Process -FilePath $vodka -ArgumentList $quoted -WorkingDirectory $root -NoNewWindow -PassThru -Wait
exit $p.ExitCode
