# Produce one x64 GUI executable with an explicit allowlist. Never package user state.
param([switch]$SkipRustBuild)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (!$SkipRustBuild) {
        cargo build --offline --locked --release -p vicemp-server -p vicemp-client
        if ($LASTEXITCODE) { throw 'Release build failed.' }
    }
    # Licence notices of the Rust crates built into vicemp.dll and vicemp-server.exe, beside them.
    & "$PSScriptRoot\third-party-notices.ps1" -Out 'target\release\THIRD-PARTY-NOTICES.txt'
    $bundle = 'target\scripthook-vi\bundle'
    if (!(Test-Path -LiteralPath "$bundle\shvi\SOURCE.txt")) { throw 'Run scripts\build-scripthook.cmd first.' }
    $files = @('LICENSE','UPSTREAM.md','docs\launcher.md','docs\branding\icon.png',
        'scripts\launcher-core.ps1','scripts\launcher-runtime.ps1',
        'scripts\vodka-test.cmd','scripts\vodka-test.ps1','target\release\vicemp.dll','target\release\vicemp-server.exe',
        'target\release\THIRD-PARTY-NOTICES.txt')
    # The shipped server resources (the example and the freeroam gamemode); a hosted server runs
    # them from here and keeps their stored data in its own host folder.
    $files += @(Get-ChildItem -LiteralPath 'server\resources' -File -Recurse |
        ForEach-Object { $_.FullName.Substring($root.Length + 1) } | Sort-Object)
    foreach ($item in 'ScriptHookVI.dll','shvi\shvi_crash.exe','shvi\SOURCE.txt','shvi\natives\1794606036.json') {
        $files += "$bundle\$item"
    }
    foreach ($notice in 'DearImGui','MinHook','NativeDB-CC-BY-4.0','ScriptHookVI-GPL-3.0','Zycore','Zydis') {
        $files += "$bundle\shvi\licenses\$notice.txt"
    }
    $source = [IO.File]::ReadAllText("$root\$bundle\shvi\SOURCE.txt")
    foreach ($item in 'ScriptHookVI.dll','shvi\shvi_crash.exe','shvi\natives\1794606036.json') {
        $hash = (Get-FileHash -LiteralPath "$bundle\$item").Hash.ToLowerInvariant()
        if (!$source.Contains("$hash  $item")) { throw "ScriptHook bundle hash mismatch: $item" }
    }
    $work = "$root\target\launcher-build"
    [void][IO.Directory]::CreateDirectory($work)
    [IO.File]::WriteAllLines("$work\files.txt",[string[]]$files,[Text.UTF8Encoding]::new($false))
    # PNG-compressed 256px ICO, generated from the existing project artwork.
    Add-Type -AssemblyName System.Drawing
    $image = [Drawing.Image]::FromFile("$root\docs\branding\icon.png")
    $bitmap = [Drawing.Bitmap]::new($image,256,256)
    $png = [IO.MemoryStream]::new()
    $writer = [IO.BinaryWriter]::new([IO.File]::Create("$work\ViceMP.ico"))
    try {
        $bitmap.Save($png,[Drawing.Imaging.ImageFormat]::Png)
        $writer.Write([byte[]](0,0,1,0,1,0,0,0,0,0,1,0,32,0))
        $writer.Write([int]$png.Length)
        $writer.Write([int]22)
        $writer.Write($png.ToArray())
    } finally { $writer.Dispose(); $png.Dispose(); $bitmap.Dispose(); $image.Dispose() }
    $app = "$root\apps\launcher"
    [void][IO.Directory]::CreateDirectory("$app\icons")
    Copy-Item -LiteralPath "$work\ViceMP.ico" -Destination "$app\icons\icon.ico" -Force
    Push-Location $app
    try {
        node node_modules/vite/bin/vite.js build
        if ($LASTEXITCODE) { throw 'Frontend build failed. Install the locked dependencies from the local npm cache.' }
        cargo build --release --locked --offline
        if ($LASTEXITCODE) { throw 'Tauri compilation failed.' }
    } finally { Pop-Location }
    [void][IO.Directory]::CreateDirectory("$root\target\standalone")
    Copy-Item -LiteralPath "$app\target\release\vicemp-launcher.exe" -Destination "$root\target\standalone\ViceMP.exe" -Force
    Get-FileHash -LiteralPath "$root\target\standalone\ViceMP.exe"
} finally { Pop-Location }
