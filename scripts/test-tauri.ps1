param([string]$Executable = "$PSScriptRoot\..\target\standalone\ViceMP.exe")
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dir = Join-Path $root "target\tauri test $([guid]::NewGuid().ToString('N').Substring(0,8))"
$portable = "$dir\portable"
foreach ($sub in 'test-fixture','larpcity\versions\1111111111111111\bin','vodka\versions\2222222222222222\shader-replace') {
    [void][IO.Directory]::CreateDirectory("$portable\$sub")
}
Copy-Item -LiteralPath $Executable -Destination "$dir\ViceMP.exe"
foreach ($file in 'test-fixture\game_scarlett_master.exe','larpcity\versions\1111111111111111\bin\larp.exe','vodka\versions\2222222222222222\vodka.exe') {
    [IO.File]::WriteAllText("$portable\$file",'')
}
[IO.File]::WriteAllText("$portable\LarpCity.active",'1111111111111111')
[IO.File]::WriteAllText("$portable\Vodka.active",'2222222222222222')
$profile = @{player='MigrationTest';game="$portable\test-fixture";city=$false;build='b99f876b74d4a77f'
    servers=@(@{Address='127.0.0.1:7788';Favorite=$true;Pin=''});history=@()} | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText("$portable\browser.json",$profile)
$dir
$process = Start-Process -FilePath "$dir\ViceMP.exe" -ArgumentList '--self-test' -WorkingDirectory $dir -WindowStyle Hidden -PassThru -Wait
$result = [IO.File]::ReadAllText("$portable\self-test.log")
$result
if ($process.ExitCode -ne 0 -or $result -notlike 'PASS:*Both portable dry runs passed.*') { throw "Tauri test failed ($($process.ExitCode))" }
if ([IO.File]::ReadAllText("$portable\browser.json") -ne $profile) { throw 'Self-test modified player settings' }

# Recovery must preserve the corrupt file and recover the real favorites from the backup.
$lightProfile = $profile | ConvertFrom-Json
$lightProfile | Add-Member -NotePropertyName light -NotePropertyValue $true
$lightProfile | Add-Member -NotePropertyName lang -NotePropertyValue 'ro'
[IO.File]::WriteAllText("$portable\browser.backup.json",($lightProfile | ConvertTo-Json -Depth 4))
[IO.File]::WriteAllText("$portable\browser.json",'{broken')
$recovery = Start-Process -FilePath "$dir\ViceMP.exe" -ArgumentList '--self-test' -WorkingDirectory $dir -WindowStyle Hidden -PassThru -Wait
$restored = [IO.File]::ReadAllText("$portable\browser.json") | ConvertFrom-Json
$archived = Get-ChildItem -LiteralPath $portable -Filter 'browser-*.corrupt'
if ($recovery.ExitCode -ne 0 -or $restored.player -ne 'MigrationTest' -or !$restored.light -or !$restored.servers[0].Favorite -or
    !$archived -or [IO.File]::ReadAllText($archived.FullName) -ne '{broken') { throw 'Corrupt profile recovery failed' }
'PASS: Corrupt profile archived and backup restored.'
