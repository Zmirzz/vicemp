Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$repo = Split-Path -Parent $PSScriptRoot
$base = Join-Path $repo 'portable'
if ($repo -match '\\portable\\app\\[0-9a-f]{20}$') {
    $base = Split-Path -Parent (Split-Path -Parent $repo)
}

function Test-Endpoint([string]$value) {
    if ($value -notmatch '\A([a-zA-Z0-9][a-zA-Z0-9.-]{0,252}|\[[0-9a-fA-F:]+\]):([0-9]{1,5})\z') { return $false }
    $port = [int]$Matches[2]
    return ($port -ge 1 -and $port -le 65535)
}

function Assert-Portable([string]$path) {
    $full = [IO.Path]::GetFullPath($path)
    if (!$full.StartsWith("$base\", [StringComparison]::OrdinalIgnoreCase) -or
        $full.StartsWith("$env:APPDATA\app.skuza.vodka\", [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Outside the ViceMP portable directory.'
    }
    while ($full) {
        if ((Test-Path -LiteralPath $full) -and ((Get-Item -Force -LiteralPath $full).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Linked path refused: $full"
        }
        $full = [IO.Path]::GetDirectoryName($full)
    }
}

function Get-RuntimePath([ValidateSet('Vodka','LarpCity')]$kind, [string]$version) {
    $folder = Join-Path $base $kind.ToLowerInvariant()
    if ($version -and $version -ne 'Original') {
        if ($version -notmatch '\A[0-9a-f]{16}\z') { throw 'Invalid runtime version.' }
        $folder = Join-Path $folder "versions\$version"
    }
    if ($kind -eq 'Vodka') { return "$folder\vodka.exe" }
    return "$folder\bin\larp.exe"
}

function Set-RuntimeVersion([ValidateSet('Vodka','LarpCity')]$kind, [string]$version) {
    $path = Get-RuntimePath $kind $version
    Assert-Portable $path
    if (![IO.File]::Exists($path)) { throw "Missing runtime: $path" }
    $marker = "$base\$kind.active"
    Assert-Portable $marker
    $tmp = "$base\$([guid]::NewGuid()).tmp"
    [IO.File]::WriteAllText($tmp,$version)
    if ([IO.File]::Exists($marker)) { [IO.File]::Replace($tmp,$marker,"$tmp.bak"); [IO.File]::Delete("$tmp.bak") }
    else { [IO.File]::Move($tmp,$marker) }
}

function Install-Runtime([ValidateSet('Vodka','LarpCity')]$kind, [string]$archive, [string]$digest) {
    if ($archive -notmatch '^[A-Za-z]:\\' -or [IO.DriveInfo]::new($archive.Substring(0,1)).DriveType -eq 'Network') {
        throw 'Choose a ZIP on a local disk.'
    }
    $entry = if ($kind -eq 'Vodka') { 'vodka.exe' } else { 'bin/larp.exe' }
    $stream = [IO.File]::OpenRead($archive)
    $zip = $null
    $stage = $null
    try {
        $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($digest -and ($digest -notmatch '\A[0-9a-f]{64}\z' -or $hash -ne $digest)) {
            throw 'ZIP SHA-256 mismatch. Installation stopped.'
        }
        $stream.Position = 0
        $version = $hash.Substring(0,16)
        $dest = Join-Path $base "$($kind.ToLowerInvariant())\versions\$version"
        Assert-Portable $dest
        if (Test-Path -LiteralPath $dest) { throw "Build $version already exists. Select it from installed builds." }
        $zip = [IO.Compression.ZipArchive]::new($stream,[IO.Compression.ZipArchiveMode]::Read)
        $files = @($zip.Entries | Where-Object { $_.FullName -match ('(^|/)' + [regex]::Escape($entry) + '$') })
        if ($files.Count -ne 1) { throw "Expected one $entry in a clean release ZIP." }
        $prefix = $files[0].FullName.Substring(0, $files[0].FullName.Length - $entry.Length)
        $stage = Join-Path $base ([guid]::NewGuid().ToString())
        $size = 0L
        if ($zip.Entries.Count -gt 30000) { throw 'Too many ZIP entries.' }
        foreach ($file in $zip.Entries) {
            if (!$file.FullName.StartsWith($prefix) -or $file.FullName.EndsWith('/')) { continue }
            $name = $file.FullName.Substring($prefix.Length)
            if ($name -match '[\\:*?"<>|\x00-\x1f]|(^|/)(\.{1,2}|data|cache|mods|saves|settings\.ini|bindings\.ini|controls\.ini|launch\.json|con|aux|nul|prn|com\d|lpt\d)(/|$)|[. ](/|$)|^/' ) {
                throw "Unsafe or non-clean package entry: $name"
            }
            $size += $file.Length
            if ($size -gt 4GB) { throw 'Expanded package exceeds 4 GiB.' }
            $path = [IO.Path]::GetFullPath((Join-Path $stage $name))
            if (!$path.StartsWith("$stage\", [StringComparison]::OrdinalIgnoreCase)) { throw 'Invalid ZIP path.' }
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
            [IO.Compression.ZipFileExtensions]::ExtractToFile($file, $path, $false)
        }
        if ($kind -eq 'Vodka' -and !(Test-Path -LiteralPath "$stage\shader-replace" -PathType Container)) {
            throw 'The Vodka package needs shader-replace beside vodka.exe.'
        }
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
        [IO.Directory]::Move($stage, $dest)
        Set-RuntimeVersion $kind $version
        return (Join-Path $dest ($entry.Replace('/','\')))
    } finally {
        if ($zip) { $zip.Dispose() }
        $stream.Dispose()
        if ($stage -and [IO.Directory]::Exists($stage) -and [IO.Path]::GetDirectoryName($stage) -eq $base) {
            [IO.Directory]::Delete($stage, $true)
        }
    }
}

function Get-TrackerText($feed) {
    "PortWatch   /   $($feed.updated)"
    foreach ($project in 'skuza-oss/vodka','larpcity/larp') {
        $item = @($feed.efforts) + @($feed.candidates) | Where-Object { $_.repo -eq $project } | Select-Object -First 1
        if ($item) { "$project   $($item.tier) $($item.pushedAt) $($item.description) $($item.summary)" }
        else { "$project   No current listing" }
    }
}

# Bookmarks contain addresses only. Never accept pins, launch arguments or code from a list.
function Read-ServerList([string]$path) {
    if ($path -notmatch '^[A-Za-z]:\\' -or [IO.DriveInfo]::new($path.Substring(0,1)).DriveType -eq 'Network') {
        throw 'Choose a local server list.'
    }
    $stream = [IO.File]::OpenRead($path)
    try {
        if ($stream.Length -gt 32768) { throw 'Server list exceeds 32 KiB.' }
        $reader = [IO.StreamReader]::new($stream)
        $addresses = [Collections.Generic.List[string]]::new()
        while ($null -ne ($line = $reader.ReadLine())) {
            $addr = $line.Trim()
            if (!$addr -or $addr.StartsWith('#')) { continue }
            if (!(Test-Endpoint $addr)) { throw 'Invalid server list. Use one host:port per line.' }
            if ($addresses -notcontains $addr) { $addresses.Add($addr) }
            if ($addresses.Count -gt 64) { throw 'At most 64 addresses per list.' }
        }
        if (!$addresses.Count) { throw 'No server addresses found.' }
        return $addresses
    } finally { $stream.Dispose() }
}
