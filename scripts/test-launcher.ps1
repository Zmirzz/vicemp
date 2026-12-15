# Windows PowerShell -STA. No game runs, network downloads or player profile writes.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\launcher.ps1" -SelfTest
function Assert-True($ok, $message) { if (!$ok) { throw $message } }
function Wait-Operation {
    $limit = [DateTime]::UtcNow.AddSeconds(20)
    while ($timer.IsEnabled -and [DateTime]::UtcNow -lt $limit) {
        [void]$window.Dispatcher.Invoke([Windows.Threading.DispatcherPriority]::Background,[Action]{})
        Start-Sleep -Milliseconds 30
    }
    Assert-True (!$timer.IsEnabled) 'Worker timed out'
}
function New-Fixture($file, $names) {
    $zip = [IO.Compression.ZipFile]::Open($file, [IO.Compression.ZipArchiveMode]::Create)
    try { foreach ($n in $names) { [void]$zip.CreateEntry($n) } } finally { $zip.Dispose() }
}
$testRoot = Join-Path $repo "target\launcher-$([guid]::NewGuid().ToString('N').Substring(0,12))"
$base = "$testRoot\portable"
$profilePath = "$base\browser.json"
[void][IO.Directory]::CreateDirectory($testRoot)
try {
    foreach ($bad in 'host:0','a:65536','a:1&dir','a:2%','-x:2',"a:4m") {
        Assert-True (!(Test-Endpoint $bad)) "Accepted $bad"
    }
    Assert-True (Test-Endpoint '[::1]:7788') 'IPv6'
    $ui.Address.Text = '127.0.0.1:1'
    & $actions.Add
    & $actions.Star
    Assert-True (([IO.File]::ReadAllText($profilePath) | ConvertFrom-Json).servers[0].Favorite) 'Favorite not saved'
    & $actions.ExportList
    $export = (Get-ChildItem -LiteralPath $base -Filter 'favorites-*.txt')[0].FullName
    Assert-True ([IO.File]::ReadAllText($export).Trim() -eq '127.0.0.1:1') 'Exported non-address data'
    Import-Addresses @(Read-ServerList $export)
    Assert-True ($rows.Count -eq 1 -and $rows[0].Favorite) 'Duplicate import lost favorite'
    [IO.File]::WriteAllText("$testRoot\invalid.txt","127.0.0.1:1" + [Environment]::NewLine + 'bad address')
    $failed = $false
    try { Read-ServerList "$testRoot\invalid.txt" } catch { $failed = $_.Exception.Message -like 'Invalid server list*' }
    Assert-True $failed 'Invalid list accepted'
    $ui.Search.Text = 'unknown'
    Assert-True ($ui.Servers.Items.Count -eq 0) 'Search'
    $ui.Search.Clear()
    New-Fixture "$testRoot\bad.zip" @('bin/larp.exe','../escaped.txt')
    $failed = $false
    try { Install-Runtime LarpCity "$testRoot\bad.zip" } catch { $failed = $_.Exception.Message -like 'Unsafe*' }
    Assert-True ($failed -and ![IO.File]::Exists("$base\escaped.txt")) 'Traversal'
    New-Fixture "$testRoot\city.zip" @('Larp/bin/larp.exe')
    New-Fixture "$testRoot\vodka.zip" @('vodka.exe','shader-replace/a')
    $failed = $false
    try { Install-Runtime Vodka "$testRoot\vodka.zip" ('0' * 64) } catch { $failed = $_.Exception.Message -like '*mismatch*' }
    Assert-True $failed 'Checksum mismatch accepted'
    foreach ($pair in @(@('LarpCity','city'),@('Vodka','vodka'))) {
        $digest = (Get-FileHash -LiteralPath "$testRoot\$($pair[1]).zip").Hash
        $path = Install-Runtime $pair[0] "$testRoot\$($pair[1]).zip" $digest
        Assert-True ([IO.File]::Exists($path)) 'Install'
        $failed = $false
        try { Install-Runtime $pair[0] "$testRoot\$($pair[1]).zip" } catch { $failed = $_.Exception.Message -like '*already exists*' }
        Assert-True $failed 'Reinstall'
        $kind = $pair[0]
        $ui.City.IsChecked = $kind -eq 'LarpCity'
        Show-Runtime
        $first = $ui.Versions.SelectedItem
        $entries = if ($ui.City.IsChecked) { @('bin/larp.exe','new.txt') } else { @('vodka.exe','shader-replace/b') }
        New-Fixture "$testRoot\$kind-2.zip" $entries
        $second = Install-Runtime $kind "$testRoot\$kind-2.zip"
        Show-Runtime
        Assert-True ($binary -eq $second -and $ui.Versions.Items.Count -eq 2) 'Side-by-side install'
        $ui.Versions.SelectedItem = $first
        & $actions.Activate
        Assert-True ($binary -eq $path -and [IO.File]::Exists($second)) 'Rollback'
    }
    $text = Get-TrackerText @{updated='now'; candidates=@(@{repo='larpcity/larp';description='fixture'})}
    Assert-True ("$text" -match 'fixture' -and "$text" -match 'No current listing') 'PortWatch'
    $socket = [Net.Sockets.UdpClient]::new(0)
    $port = $socket.Client.LocalEndPoint.Port
    $socket.Dispose()
    Set-Content -LiteralPath "$testRoot\server.toml" -Encoding ASCII -Value "[server]$([Environment]::NewLine)bind = ""127.0.0.1:$port"""
    $server = Start-Process -FilePath $serverExe -WorkingDirectory $testRoot -ArgumentList '--config server.toml' -WindowStyle Hidden -PassThru
    Start-Sleep -Milliseconds 500
    $ui.Address.Text = "127.0.0.1:$port"
    & $actions.Add
    & $actions.Refresh
    Wait-Operation
    Assert-True ($rows[1].Info -match 'protocol \d+') "Query failed: $($ui.Log.Text) / $($rows[1].Info)"
    Assert-True ($rows[0].Info -notmatch 'Refresh to query') 'No offline result'
    $rows[1].Info
    Assert-True ((Get-Match).Address -eq "127.0.0.1:$port") 'Quick join excluded reference server'
    $live = $rows[1].Status
    $live.locked = $true
    Assert-True ($null -eq (Get-Match)) 'Quick join selected locked server'
    $live.locked = $false
    $live.players = $live.capacity
    Assert-True ($null -eq (Get-Match)) 'Quick join selected full server'
    $live.players = 0
    $ui.Build.Text = 'ffffffffffffffff'
    Assert-True ($null -eq (Get-Match)) 'Quick join ignored build'
    $ui.Build.Text = $live.build
    & $actions.Sort
    Assert-True ($ui.Servers.Items[0].Address -eq $rows[1].Address) 'Ping sort'
    $ui.OpenOnly.IsChecked = $true
    Show-Servers
    Assert-True ($ui.Servers.Items.Count -eq 1) 'Open slots filter'
    $ui.Secret.Password = 'fixture-secret'
    Add-History $rows[1].Address 'today' 'Vodka'
    Save-Profile
    Assert-True (![IO.File]::ReadAllText($profilePath).Contains('fixture-secret')) 'Password persisted'
    $server.Kill()
    $server.WaitForExit()
    $ui.Port.Text = "$port"
    $ui.HostName.Text = 'Launcher test'
    $ui.HostPassword.Password = 'host-fixture'
    & $actions.StartHost
    Start-Sleep -Milliseconds 500
    $status = & $serverExe --query-json "127.0.0.1:$port" | ConvertFrom-Json
    Assert-True ($status.name -eq 'Launcher test') 'Host startup'
    Assert-True ($status.locked -and !$ui.HostPassword.Password) 'Host password flag'
    Assert-True (![IO.File]::ReadAllText("$base\host\launcher.toml").Contains('host-fixture')) 'Host password persisted'
    & $actions.StopHost
    Assert-True ($hostProcess.WaitForExit(5000) -and $hostProcess.ExitCode -eq 0) 'Clean host shutdown'
    # Exercise the actual GUI command handoff with inert fixture files.
    $originalRepo = $repo
    $repo = $testRoot
    try {
        foreach ($folder in 'scripts','target\release','target\vise\bundle\vise','game') {
            [void][IO.Directory]::CreateDirectory("$repo\$folder")
        }
        foreach ($ext in 'ps1','cmd') {
            Copy-Item -LiteralPath "$originalRepo\scripts\vodka-test.$ext" -Destination "$repo\scripts"
        }
        foreach ($file in 'target\release\vicemp.dll','target\release\vicemp_vise.dll','target\vise\bundle\vise\vise_core.dll','game\game_scarlett_master.exe') {
            [IO.File]::WriteAllText("$repo\$file",'')
        }
        $ui.Game.Text = "$repo\game"
        $ui.Pin.Text = 'a' * 64
        foreach ($city in $false,$true) {
            $ui.City.IsChecked = $city
            & $actions.Check
            Wait-Operation
            Assert-True ($ui.Log.Text -match 'Exit 0' -and $ui.Log.Text -match 'Dry run: nothing started') $ui.Log.Text
            Assert-True ($ui.Log.Text -match 'VICEMP_SERVER_KEY=a{64}') 'Key pin handoff'
            if ($city) {
                Assert-True ($ui.Log.Text.Contains("LARP_DATA_DIR=$base\larpcity\data") -and $ui.Log.Text.Contains("LARP_CONTROLS_INI=$base\larpcity\controls.ini")) 'LarpCity isolation'
                Assert-True ($ui.Log.Text.Contains("LARP_MODS_DIR=$base\larpcity\versions\")) 'Selected build mods'
            }
        }
    } finally { $repo = $originalRepo }
    foreach ($tab in 'Play','Host','Setup','Activity') {
        Show-View $tab
        $window.Content.Measure([Windows.Size]::new(1090,720))
        $window.Content.Arrange([Windows.Rect]::new(0,0,1090,720))
        $window.Content.UpdateLayout()
        Assert-True ($ui["$($tab)View"].ActualWidth -gt 0) "Empty $tab layout"
    }
    'Launcher tests passed.'
} finally {
    if ($hostProcess -and !$hostProcess.HasExited) { $hostProcess.Kill(); $hostProcess.WaitForExit() }
    if ($server -and !$server.HasExited) { $server.Kill(); $server.WaitForExit() }
    if ($testRoot -like "$repo\target\launcher-*" -and [IO.Path]::GetDirectoryName($testRoot) -eq "$repo\target") {
        Remove-Item -Recurse -Force -LiteralPath $testRoot
    }
}
