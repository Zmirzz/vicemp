param([switch]$SelfTest)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationFramework
$core = Join-Path $PSScriptRoot 'launcher-core.ps1'
. $core
$window = [Windows.Markup.XamlReader]::Parse([IO.File]::ReadAllText("$PSScriptRoot\launcher.xaml"))
$ui = @{}
foreach ($id in ('Logo Website Player Vodka City Runtime Install Detect Game Browse Save News Feed Log Refresh Add Address Stars Search Join Star Forget Check Details Servers PlayTab SetupTab ActivityTab HostTab PlayView HostView ActivityView SetupView Identity OpenOnly PublicOnly Compatible Sort Auto Lan Quick Copy Summary Empty Secret Pin Digest Build HostName HostPassword Port Capacity Share HostState StartHost StopHost HostLog Replay History ClientLog ClearHistory' -split ' ')) {
    $ui[$id] = $window.FindName($id)
    if (!$ui[$id]) { throw "Missing control $id" }
}
$ui.Logo.Source = [Uri]"$repo\docs\branding\icon.png"
$window.Icon = $ui.Logo.Source
foreach ($id in 'Activate','Versions','ImportList','ExportList','Diagnostics') { $ui[$id] = $window.FindName($id) }
$profilePath = "$base\browser.json"
$serverExe = "$repo\target\release\vicemp-server.exe"
$rows = [Collections.ArrayList]::new()
function Add-Endpoint([string]$addr, [bool]$star = $false) {
    if (!(Test-Endpoint $addr)) { throw 'Enter a host and port, for example 127.0.0.1:7788.' }
    foreach ($row in $rows) { if ($row.Address -eq $addr) { return $row } }
    if ($rows.Count -ge 64) { throw 'The portable list holds up to 64 servers.' }
    $row = [pscustomobject]@{Address=$addr; Favorite=$star; Label=''; Saved=$true; Pin=''; Status=$null; Slots=''; Ping=''; Info='Refresh to query this server.'}
    [void]$rows.Add($row)
    return $row
}

function Show-View($name) {
    foreach ($tab in 'Play','Host','Setup','Activity') {
        $active = $tab -eq $name
        $ui["$($tab)View"].Visibility = if ($active) { 'Visible' } else { 'Collapsed' }
        $ui["$($tab)Tab"].Background = if ($active) { '#413252' } else { 'Transparent' }
        $ui["$($tab)Tab"].Foreground = if ($active) { '#FFB7A8' } else { '#CDCBDE' }
    }
    $ui.Identity.Text = "$($ui.Player.Text)   /   $(if ($ui.City.IsChecked) {'LarpCity'} else {'Vodka'})"
}
function Show-Servers($selected = $ui.Servers.SelectedItem) {
    $ui.Servers.Items.Clear()
    $ui.Details.Text = ''
    $live = 0
    $players = 0
    foreach ($row in $rows) {
        $s = $row.Status
        $mark = if ($row.Favorite) { [char]0x2605 + '  ' } else { '' }
        if ($s) {
            $live++
            $players += $s.players
            $row.Label = "$mark$($s.name)"
            $row.Slots = "$(if ($s.locked) {'Locked  '})$($s.players)/$($s.capacity)"
            $row.Ping = "$($s.rtt_ms) ms"
        } else {
            $row.Label = "$mark$(if ($row.Info -like 'Refresh*') {'Not queried'} else {'No response'})"
            $row.Slots = ''
            $row.Ping = ''
        }
    }
    $order = switch ($ui.Sort.Content) {
        'Lowest ping' { { if ($_.Status) { $_.Status.rtt_ms } else { 999999 } } }
        'Most players' { { if ($_.Status) { -$_.Status.players } else { 1 } } }
        default { { $_.Address } }
    }
    foreach ($row in ($rows | Sort-Object $order)) {
        $s = $row.Status
        if ($ui.Stars.IsChecked -and !$row.Favorite) { continue }
        if ($ui.OpenOnly.IsChecked -and (!$s -or $s.players -ge $s.capacity)) { continue }
        if ($ui.PublicOnly.IsChecked -and (!$s -or $s.locked)) { continue }
        if ($ui.Compatible.IsChecked -and !$s.protocol_match) { continue }
        if ("$($row.Label) $($row.Address)".IndexOf($ui.Search.Text, [StringComparison]::OrdinalIgnoreCase) -lt 0) { continue }
        [void]$ui.Servers.Items.Add($row)
    }
    $ui.Summary.Text = "$live online     /     $players players     /     $($rows.Count) known server$(if ($rows.Count -ne 1) {'s'})"
    $ui.Empty.Visibility = if ($ui.Servers.Items.Count) { 'Collapsed' } else { 'Visible' }
    if ($selected -and $ui.Servers.Items.Contains($selected)) { $ui.Servers.SelectedItem = $selected }
    elseif ($ui.Servers.Items.Count) { $ui.Servers.SelectedIndex = 0 }
}
function Select-Address($addr) {
    $row = Add-Endpoint $addr
    $row.Saved = $true
    $ui.Search.Clear()
    foreach ($filter in 'Stars','OpenOnly','PublicOnly','Compatible') { $ui[$filter].IsChecked = $false }
    Show-Servers $row
    Show-View Play
    Save-Profile
}
function Get-Match {
    $build = $ui.Build.Text
    if ($build -notmatch '\A[0-9a-f]{16}\z') { throw 'Set the expected build in Player setup.' }
    $ui.Servers.Items | Where-Object {
        $s = $_.Status
        $_.Saved -and $s.protocol_match -and !$s.locked -and $s.players -lt $s.capacity -and
            ($s.build -eq '0000000000000000' -or $s.build -eq $build)
    } | Sort-Object { $_.Status.rtt_ms }, { -$_.Status.players } | Select-Object -First 1
}
function Import-Addresses([string[]]$addresses) {
    $new = @($addresses | Where-Object { $rows.Address -notcontains $_ })
    if ($rows.Count + $new.Count -gt 64) { throw 'Not enough space. Remove some servers first.' }
    foreach ($addr in $addresses) {
        $row = Add-Endpoint $addr
        $row.Saved = $true
    }
    $ui.Auto.IsChecked = $false
    Save-Profile
    Show-Servers
    $ui.Log.Text = "Imported $($addresses.Count) addresses. Review the list before refreshing."
}
function Update-List([bool]$lan, [bool]$quick) {
    if (![IO.File]::Exists($serverExe)) { throw 'Run cargo build --release -p vicemp-server first.' }
    $targets = @($rows | Where-Object Saved | ForEach-Object Address)
    if ($timer.IsEnabled) { throw 'Wait for the current operation to finish.' }
    $script:quickPending = $quick
    Start-Task {
        param($exe,$addresses,$discover)
        # A small batch bounds simultaneous processes and avoids changing console encoding.
        if ($discover) { $addresses = @('LAN') }
        for ($offset = 0; $offset -lt $addresses.Count; $offset += 6) {
            $jobs = foreach ($addr in ($addresses | Select-Object -Skip $offset -First 6)) {
                $argsText = if ($discover) { '--discover-lan' } else { "--query-json $addr" }
                $psi = [Diagnostics.ProcessStartInfo]::new($exe,$argsText)
                $psi.CreateNoWindow = $true
                $psi.UseShellExecute = $false
                $psi.RedirectStandardOutput = $true
                $psi.RedirectStandardError = $true
                $psi.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
                $p = [Diagnostics.Process]::Start($psi)
                [pscustomobject]@{Address=$addr; Process=$p; Out=$p.StandardOutput.ReadToEndAsync(); Err=$p.StandardError.ReadToEndAsync()}
            }
            foreach ($job in $jobs) {
                try {
                    $job.Process.WaitForExit()
                    if ($job.Process.ExitCode) { throw $job.Err.Result.Trim() }
                    $data = $job.Out.Result | ConvertFrom-Json
                    if ($discover) {
                        foreach ($s in $data) { [pscustomobject]@{Address=$s.address; Status=$s; Lan=$true} }
                    } else {
                        if (!$data.details) { throw 'Rebuild vicemp-server for JSON queries.' }
                        [pscustomobject]@{Address=$job.Address; Status=$data}
                    }
                } catch {
                    if ($discover) { throw }
                    [pscustomobject]@{Address=$job.Address; Error=$_.Exception.Message}
                } finally { $job.Process.Dispose() }
            }
        }
    } @($serverExe,$targets,$lan) {
        param($results)
        foreach ($item in $results) {
            $row = $rows | Where-Object Address -eq $item.Address | Select-Object -First 1
            if (!$row -and $item.Lan -and $rows.Count -lt 64) {
                $row = Add-Endpoint $item.Address
                $row.Saved = $false
            }
            if (!$row) { continue }
            $row.Status = $item.Status
            $row.Info = if ($item.Status) { $item.Status.details } else { $item.Error }
        }
        Show-Servers
        $ui.Log.Text = "$($results.Count) results. LAN discoveries are temporary until you favorite or add them."
        if ($quickPending) {
            $best = Get-Match
            if (!$best) { throw 'No saved server matches your filters, protocol and expected build with an open, unlocked slot.' }
            $ui.Servers.SelectedItem = $best
            if ([Windows.MessageBox]::Show("Join $($best.Address) at $($best.Ping)?",'Quick join','YesNo') -eq 'Yes') { Invoke-Join $false }
        }
    }
}


function Start-LocalHost {
    if ($hostProcess -and !$hostProcess.HasExited) { throw 'Stop the running server first.' }
    $name = $ui.HostName.Text.Trim()
    if (!$name -or [Text.Encoding]::UTF8.GetByteCount($name) -gt 64 -or $name -match '[\p{Cc}"\\]') { throw 'Use a name up to 64 bytes without quotes, backslashes or control characters.' }
    $port = $ui.Port.Text
    if (!(Test-Endpoint "127.0.0.1:$port") -or $ui.Capacity.Text -notmatch '^[1-9]\d{0,3}$' -or [int]$ui.Capacity.Text -gt 1000) { throw 'Choose port 1-65535 and 1-1000 players.' }
    $bind = if ($ui.Share.IsChecked) { '0.0.0.0' } else { '127.0.0.1' }
    $dir = "$base\host"
    foreach ($file in 'launcher.toml','server.key','host.log','bans.toml') { Assert-Portable "$dir\$file" }
    [void][IO.Directory]::CreateDirectory($dir)
    $config = @('[server]',('name = "{0}"' -f $name),('bind = "{0}:{1}"' -f $bind,$port),"max_players = $($ui.Capacity.Text)",'log_file = "host.log"')
    [IO.File]::WriteAllLines("$dir\launcher.toml",$config,[Text.UTF8Encoding]::new($false))
    Select-Address "127.0.0.1:$port"
    Show-View Host
    $info = [Diagnostics.ProcessStartInfo]::new($serverExe,'--config launcher.toml')
    $info.WorkingDirectory = $dir
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.EnvironmentVariables.Remove('VICEMP_HOST_PASSWORD')
    if ($ui.HostPassword.Password.Length) { $info.EnvironmentVariables['VICEMP_HOST_PASSWORD'] = $ui.HostPassword.Password }
    $script:hostProcess = [Diagnostics.Process]::Start($info)
    $ui.HostPassword.Clear()
    $ui.HostState.Text = "Started process $($hostProcess.Id) for $bind on port $port. Refresh Servers to confirm availability."
}
function Stop-LocalHost {
    if ($hostProcess -and !$hostProcess.HasExited) {
        $hostProcess.StandardInput.WriteLine('quit')
        $hostProcess.StandardInput.Flush()
        $ui.HostState.Text = 'Stopping server...'
    }
}
function Read-RecentLog($path) {
    Assert-Portable $path
    if (![IO.File]::Exists($path)) { throw 'No log yet for this profile.' }
    $ui.Log.Text = (Get-Content -LiteralPath $path -Tail 30 -Encoding UTF8) -join [Environment]::NewLine
    $ui.Log.ScrollToEnd()
}
function Add-History($addr,$date,$runtime) {
    if (!(Test-Endpoint $addr)) { return }
    $ui.History.Items.Insert(0,[pscustomobject]@{Address=$addr; Date=$date; Runtime=$runtime; Title="$date       $runtime       $addr"})
    if ($ui.History.Items.Count -gt 30) { $ui.History.Items.RemoveAt(30) }
}
function Save-Profile {
    Assert-Portable $profilePath
    [void][IO.Directory]::CreateDirectory($base)
    $state = @{player=$ui.Player.Text; city=[bool]$ui.City.IsChecked; game=$ui.Game.Text
        build=$ui.Build.Text; history=@($ui.History.Items | Select-Object Address,Date,Runtime)
        servers=@($rows | Where-Object Saved | Select-Object Address,Favorite,Pin)}
    $tmp = "$base\$([guid]::NewGuid()).tmp"
    [IO.File]::WriteAllText($tmp, ($state | ConvertTo-Json -Depth 4))
    if ([IO.File]::Exists($profilePath)) { [IO.File]::Replace($tmp,$profilePath,"$tmp.bak"); [IO.File]::Delete("$tmp.bak") }
    else { [IO.File]::Move($tmp,$profilePath) }
}
function Show-Runtime {
    $kind = if ($ui.City.IsChecked) { 'LarpCity' } else { 'Vodka' }
    $marker = "$base\$kind.active"
    $active = if ([IO.File]::Exists($marker)) { [IO.File]::ReadAllText($marker).Trim() } else { 'Original' }
    $ui.Versions.Items.Clear()
    if ([IO.File]::Exists((Get-RuntimePath $kind Original))) { [void]$ui.Versions.Items.Add('Original') }
    $versions = "$base\$kind\versions"
    if ([IO.Directory]::Exists($versions)) {
        foreach ($dir in (Get-ChildItem -LiteralPath $versions -Directory | Sort-Object CreationTime -Descending)) {
            if ($dir.Name -match '\A[0-9a-f]{16}\z' -and [IO.File]::Exists((Get-RuntimePath $kind $dir.Name))) {
                [void]$ui.Versions.Items.Add($dir.Name)
            }
        }
    }
    $ui.Versions.SelectedItem = $active
    $ui.Activate.IsEnabled = $ui.Versions.Items.Count -gt 0
    $script:binary = Get-RuntimePath $kind $active
    if ([IO.File]::Exists($binary)) { $ui.Runtime.Text = "Active build   /   $active" }
    elseif ([IO.File]::Exists($marker)) { $ui.Runtime.Text = 'Missing build. Choose another installed version.' }
    elseif ($ui.City.IsChecked) { $ui.Runtime.Text = 'Install a clean LarpCity ZIP with bin\larp.exe.' }
    else { $ui.Runtime.Text = 'Using Vodka settings if available. Dry run checks paths.' }
}
function Find-Setup {
    $cfg = "$base\launch.json"
    if (![IO.File]::Exists($cfg)) { $cfg = "$env:APPDATA\app.skuza.vodka\launcher-config.json" }
    $paths = if ([IO.File]::Exists($cfg)) { ([IO.File]::ReadAllText($cfg) | ConvertFrom-Json).paths }
    $ui.Game.Text = if ($env:LARP_GAME_DIR) { $env:LARP_GAME_DIR } else { [string]$paths.gameDir }
    Show-Runtime
    if (!$ui.City.IsChecked -and ![IO.File]::Exists($binary)) {
        $exe = if ($env:VODKA_EXE) { $env:VODKA_EXE } else { $paths.larpExe }
        if ([IO.File]::Exists($exe)) { $ui.Runtime.Text = "Detected   /   $exe" }
    }
}
function Get-Selected {
    if (!$ui.Servers.SelectedItem) { throw 'Select a server first.' }
    return $ui.Servers.SelectedItem
}
# Work off the dispatcher, with a single outstanding operation and no network-supplied commands.
$timer = [Windows.Threading.DispatcherTimer]::new()
$timer.Interval = [TimeSpan]::FromMilliseconds(150)
function Start-Task($work, $arguments, $done) {
    if ($timer.IsEnabled) { throw 'Wait for the current operation to finish.' }
    $script:worker = [PowerShell]::Create()
    $worker.Runspace.SessionStateProxy.SetVariable('ErrorActionPreference','Stop')
    [void]$worker.AddScript($work.ToString())
    foreach ($arg in $arguments) { [void]$worker.AddArgument($arg) }
    $script:callback = $done
    $script:pending = $worker.BeginInvoke()
    $timer.Start()
    $ui.Log.Text = 'Working...'
}
$timer.Add_Tick({
    if (!$pending.IsCompleted) { return }
    $timer.Stop()
    try {
        $result = $worker.EndInvoke($pending)
        & $callback $result
    } catch { $ui.Log.Text = $_.Exception.GetBaseException().Message }
    finally { $worker.Dispose() }
})
function Invoke-Join([bool]$dry) {
    $addr = (Get-Selected).Address
    $nick = $ui.Player.Text
    if (!(Test-Endpoint $addr) -or $nick -notmatch '\A[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,31}\z') {
        throw 'Use 1-32 letters, digits, underscores, dots or hyphens. Start with a letter, digit or underscore.'
    }
    Show-Runtime
    $city = [bool]$ui.City.IsChecked
    if ($city -and ![IO.File]::Exists($binary)) { throw 'Install LarpCity first.' }
    if (!$city -and [IO.File]::Exists("$base\Vodka.active") -and ![IO.File]::Exists($binary)) { throw 'Select an installed Vodka build.' }
    Assert-Portable $binary
    if (![IO.File]::Exists("$($ui.Game.Text)\game_scarlett_master.exe")) { throw 'Choose the game folder first.' }
    Save-Profile
    $argsText = "-Server $addr -Name $nick"
    $pin = (Get-Selected).Pin
    if ($pin) {
        if ($pin -notmatch '\A[0-9a-f]{64}\z') { throw 'Enter a 64-digit hexadecimal public key or clear the key field.' }
        $argsText += " -ServerKey $pin"
    }
    if ($city) { $argsText += ' -LarpCity' }
    if ($dry) { $argsText += ' -DryRun' }
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = "$env:SystemRoot\System32\cmd.exe"
    $start.WorkingDirectory = $repo
    $start.Arguments = "/d /c scripts\vodka-test.cmd $argsText"
    $start.UseShellExecute = $false
    $start.EnvironmentVariables['VICEMP_PORTABLE'] = $base
    $start.EnvironmentVariables['LARP_GAME_DIR'] = $ui.Game.Text
    if ([IO.File]::Exists($binary)) { $start.EnvironmentVariables['VODKA_EXE'] = $binary }
    $start.EnvironmentVariables.Remove('VICEMP_SESSION_PASSWORD')
    if (!$dry) {
        if ($ui.Secret.Password.Length) { $start.EnvironmentVariables['VICEMP_SESSION_PASSWORD'] = $ui.Secret.Password }
        $ui.Secret.Clear()
        [void][Diagnostics.Process]::Start($start)
        Add-History $addr (Get-Date -Format 'yyyy-MM-dd HH:mm') $(if ($city) {'LarpCity'} else {'Vodka'})
        Save-Profile
        $ui.Log.Text = "Handed $addr to vodka-test.cmd. See the console for startup and errors."
        return
    }
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    Start-Task {
        param($info)
        $p = [Diagnostics.Process]::Start($info)
        $err = $p.StandardError.ReadToEndAsync()
        $out = $p.StandardOutput.ReadToEnd()
        $p.WaitForExit()
        "Exit $($p.ExitCode)   $out $($err.Result)"
    } @($start) { param($output) $ui.Log.Text = "$output"; $ui.Log.ScrollToEnd() }
}
$ui.Pin.Add_TextChanged({
    if ($ui.Servers.SelectedItem) { $ui.Servers.SelectedItem.Pin = $ui.Pin.Text.Trim() }
})
$ui.Servers.Add_SelectionChanged({
    $ui.Pin.Text = [string]$ui.Servers.SelectedItem.Pin
    if ($ui.Servers.SelectedItem -and $script:secretFor -ne $ui.Servers.SelectedItem.Address) {
        $ui.Secret.Clear()
        $script:secretFor = $ui.Servers.SelectedItem.Address
    }
    $ui.Details.Text = [string]$ui.Servers.SelectedItem.Info
    $ui.Star.Content = if ($ui.Servers.SelectedItem.Favorite) { 'Unfavorite' } else { 'Favorite' }
})
$ui.Search.Add_TextChanged({ Show-Servers })
foreach ($filter in 'Stars','OpenOnly','PublicOnly','Compatible') { $ui[$filter].Add_Click({ Show-Servers }) }
$ui.City.Add_Click({ Show-Runtime })
$ui.Vodka.Add_Click({ Show-Runtime })
$actions = @{
    ImportList = {
        $picker = [Microsoft.Win32.OpenFileDialog]::new()
        $picker.Filter = 'ViceMP addresses|*.txt'
        if (!$picker.ShowDialog($window)) { return }
        $addresses = @(Read-ServerList $picker.FileName)
        if ([Windows.MessageBox]::Show("Add $($addresses.Count) addresses? A refresh will contact these hosts.",'Import trusted list','YesNo') -eq 'Yes') {
            Import-Addresses $addresses
        }
    }
    ExportList = {
        $list = @($rows | Where-Object Favorite | ForEach-Object Address)
        if (!$list.Count) { throw 'Favorite a server first.' }
        $path = "$base\favorites-$(Get-Date -Format yyyyMMdd-HHmmss-fff).txt"
        Assert-Portable $path
        [void][IO.Directory]::CreateDirectory($base)
        [IO.File]::WriteAllLines($path,[string[]]$list)
        $ui.Log.Text = "Saved addresses only to $path"
    }
    Diagnostics = {
        Show-Runtime
        $files = [ordered]@{
            Server=$serverExe
            Client="$repo\target\release\vicemp.dll"
            VISE="$repo\target\vise\bundle\vise\vise_core.dll"
            Loader="$repo\target\release\vicemp_vise.dll"
            Game="$($ui.Game.Text)\game_scarlett_master.exe"
        }
        if ($ui.City.IsChecked -or [IO.File]::Exists($binary)) { $files.Runtime = $binary }
        $report = foreach ($key in $files.Keys) {
            "$key $(if ([IO.File]::Exists($files[$key])) {'OK'} else {'missing'})"
        }
        $ui.Log.Text = ($report -join '   /   ') + ". Use Dry run to check runtime options. Portable folder: $base"
    }
    PlayTab = { Show-View Play }
    SetupTab = { Show-View Setup }
    ActivityTab = { Show-View Activity }
    HostTab = { Show-View Host }
    StartHost = { Start-LocalHost }
    StopHost = { Stop-LocalHost }
    HostLog = { Read-RecentLog "$base\host\host.log" }
    ClientLog = {
        Show-Runtime
        $dir = if ($ui.City.IsChecked) { Split-Path -Parent (Split-Path -Parent $binary) } else { $base }
        Read-RecentLog "$dir\mods\vise\plugins\vicemp.log"
    }
    Replay = { if ($ui.History.SelectedItem) { Select-Address $ui.History.SelectedItem.Address } }
    ClearHistory = { $ui.History.Items.Clear(); Save-Profile }
    Copy = { [Windows.Clipboard]::SetText((Get-Selected).Address) }
    Sort = {
        $ui.Sort.Content = switch ($ui.Sort.Content) { 'Sort by address' {'Lowest ping'} 'Lowest ping' {'Most players'} default {'Sort by address'} }
        Show-Servers
    }
    Add = { Select-Address $ui.Address.Text.Trim() }
    Star = { $row = Get-Selected; $row.Saved = $true; $row.Favorite = !$row.Favorite; Show-Servers; Save-Profile }
    Forget = { $rows.Remove((Get-Selected)); Show-Servers; Save-Profile }
    Detect = { Find-Setup }
    Save = { Save-Profile; Show-View Setup; $ui.Log.Text = 'Saved to portable\browser.json' }
    Browse = {
        $picker = [Microsoft.Win32.OpenFileDialog]::new()
        $picker.Filter = 'Game executable|game_scarlett_master.exe'
        if ($picker.ShowDialog($window)) { $ui.Game.Text = [IO.Path]::GetDirectoryName($picker.FileName) }
    }
    Activate = {
        if (!$ui.Versions.SelectedItem) { throw 'Select a build first.' }
        $kind = if ($ui.City.IsChecked) { 'LarpCity' } else { 'Vodka' }
        Set-RuntimeVersion $kind $ui.Versions.SelectedItem
        Show-Runtime
        $ui.Log.Text = "Next launch will use $binary"
    }
    Install = {
        $picker = [Microsoft.Win32.OpenFileDialog]::new()
        $picker.Filter = 'Trusted clean runtime package|*.zip'
        if (!$picker.ShowDialog($window)) { return }
        $kind = if ($ui.City.IsChecked) { 'LarpCity' } else { 'Vodka' }
        if ([Windows.MessageBox]::Show("Install $kind from $($picker.FileName)? Only use a trusted build. ViceMP does not verify its publisher.",'Install local build','YesNo') -ne 'Yes') { return }
        Start-Task {
            param($scriptPath,$kind,$file,$digest)
            . $scriptPath
            Install-Runtime $kind $file $digest
        } @($core,$kind,$picker.FileName,$ui.Digest.Text.Trim()) { param($output) $ui.Digest.Clear(); Show-Runtime; $ui.Log.Text = "Installed $output. Run a dry run before joining." }
    }
    Website = { Start-Process 'https://portwatch-vi.xyz/' }
    News = {
        Start-Task {
            param($scriptPath)
            . $scriptPath
            $feed = Invoke-RestMethod 'https://portwatch-vi.xyz/data/tracker.json' -TimeoutSec 12 -MaximumRedirection 0
            if (!$feed.updated) { throw 'Unexpected PortWatch response.' }
            Get-TrackerText $feed
        } @($core) { param($output) $ui.Log.Text = $output -join [Environment]::NewLine; $ui.Log.ScrollToHome() }
    }
    Refresh = { Update-List $false $false }
    Lan = { Update-List $true $false }
    Quick = { Update-List $false $true }
    Check = { Invoke-Join $true }
    Join = { Invoke-Join $false }
}
foreach ($key in $actions.Keys) {
    $ui[$key].Add_Click({ param($sender,$eventArgs)
        try { & $actions[$sender.Name] } catch { $ui.Log.Text = $_.Exception.Message }
    })
}
$watch = [Windows.Threading.DispatcherTimer]::new()
$watch.Interval = [TimeSpan]::FromSeconds(1)
$watch.Add_Tick({
    if ($hostProcess -and $hostProcess.HasExited) {
        $ui.HostState.Text = "Server exited with code $($hostProcess.ExitCode). Check the host log."
        $hostProcess.Dispose()
        $script:hostProcess = $null
    }
    if ($ui.Auto.IsChecked -and !$timer.IsEnabled -and (Get-Date) -ge $nextRefresh) {
        $script:nextRefresh = (Get-Date).AddSeconds(30)
        try { Update-List $false $false } catch { $ui.Log.Text = $_.Exception.Message }
    }
})
$window.Add_Closed({ $watch.Stop(); Stop-LocalHost })
Show-View Play
if ($SelfTest) { return }
Find-Setup
if ([IO.File]::Exists($profilePath)) {
    $saved = [IO.File]::ReadAllText($profilePath) | ConvertFrom-Json
    if ($saved.build) { $ui.Build.Text = $saved.build }
    $recent = @($saved.history | Select-Object -First 30)
    [array]::Reverse($recent)
    foreach ($h in $recent) { if ($h) { Add-History $h.Address $h.Date $h.Runtime } }
    $ui.Player.Text = $saved.player
    $ui.City.IsChecked = [bool]$saved.city
    if ($saved.game) { $ui.Game.Text = $saved.game }
    foreach ($item in $saved.servers) { (Add-Endpoint $item.Address $item.Favorite).Pin = [string]$item.Pin }
    Show-Runtime
} else { [void](Add-Endpoint '127.0.0.1:7788') }
Show-Servers
Show-View Play
$nextRefresh = Get-Date
$watch.Start()
[void]$window.ShowDialog()
