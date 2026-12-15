param([ValidateSet('install','activate','tracker','hardware')]$Action)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
. "$PSScriptRoot\launcher-core.ps1"
switch ($Action) {
    install { Install-Runtime $env:VMP_KIND $env:VMP_PATH $env:VMP_HASH }
    activate { Set-RuntimeVersion $env:VMP_KIND $env:VMP_VERSION }
    tracker {
        $feed = Invoke-RestMethod 'https://portwatch-vi.xyz/data/tracker.json' -TimeoutSec 12 -MaximumRedirection 0
        if (!$feed.updated) { throw 'Unexpected tracker format.' }
        Get-TrackerText $feed
    }
    hardware {
        (Get-CimInstance Win32_Processor).Name
        (Get-CimInstance Win32_VideoController).Name
        '{0:N1} GiB RAM' -f ((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
    }
}
