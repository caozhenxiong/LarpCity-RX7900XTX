# Rank by actual longest thread wait per pipeline, never by thread sum.
# No executable content or paths from the logs are accepted.
param([Parameter(Mandatory=$true)][string]$HomeDir, [switch]$InspectOnly)
$ErrorActionPreference = 'Stop'
$logs = Join-Path $HomeDir 'logs'
$cache = Join-Path $HomeDir 'cache\pipelines'
$file = Join-Path $cache 'opt17-hints.txt'
$seen = @{}
$files = @((Join-Path $HomeDir 'checks\reference-Opt16.log'), (Join-Path $HomeDir 'checks\reference-Opt19.log'), (Join-Path $HomeDir 'checks\reference-Opt25.log'), (Join-Path $HomeDir 'checks\reference-Opt30.log'), (Join-Path $HomeDir 'checks\reference-Opt40.log'))
$files += @(Get-ChildItem -LiteralPath $logs -File -Filter 'play-Opt47*.log' |
    Where-Object Name -Match '^play-Opt47(?:-\d{8}-\d{6}-\d{3})?\.log$' |
    Sort-Object LastWriteTime -Descending | Select-Object -First 3 -ExpandProperty FullName)
foreach ($source in $files) {
    if (!(Test-Path -LiteralPath $source -PathType Leaf)) { continue }
    foreach ($line in [IO.File]::ReadLines($source)) {
        if (!$line.Contains('waited for its pipeline in play')) { continue }
        $text = $line -replace '\x1b\[[0-9;]*m', ''
        if ($text -notmatch '\bin play ms=(\d{1,8}) .*compute=false .*shaders=\[(mesh|vertex) ([a-f0-9]{16})(?:, pixel ([a-f0-9]{16}))?\] .*pso=([a-f0-9]{32}) quad=false\b') { continue }
        $wait, $stage, $shader, $pixel, $key = [int]$Matches[1], $Matches[2], $Matches[3], $Matches[4], $Matches[5]
        $hint = if ($stage -eq 'mesh' -and $pixel) { "$key $shader $pixel" } elseif ($env:LARP_OPT36_PSO -ne '0') { "exact $key" } else { continue }
        if ($wait -lt 250 -or ($seen.ContainsKey($key) -and $seen[$key].Wait -ge $wait)) { continue }
        $seen[$key] = [pscustomobject]@{Wait=$wait; Hint=$hint}
    }
}
[string[]]$hints = @($seen.Values | Sort-Object -Property @{Expression='Wait';Descending=$true}, Hint |
    Select-Object -First 24 -ExpandProperty Hint)
Write-Host "Priority graphics pipelines from previous stalls: $($hints.Count)"
if ($InspectOnly) { return }
foreach ($dir in ($HomeDir, (Join-Path $HomeDir 'cache'), $cache)) {
    $entry = Get-Item -LiteralPath $dir -Force
    if (!$entry.PSIsContainer -or ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Independent local cache required for prefetch hints."
    }
}
$temp = Join-Path $cache ("opt17-" + [guid]::NewGuid().ToString('N') + '.tmp')
try {
    [IO.File]::WriteAllLines($temp, $hints, [Text.Encoding]::ASCII)
    if ([IO.File]::Exists($file)) {
        if ((Get-Item -LiteralPath $file -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid hint file' }
        [IO.File]::Replace($temp, $file, [NullString]::Value)
    } else {
        [IO.File]::Move($temp, $file)
    }
} finally {
    if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) }
}
