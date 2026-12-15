# Rebuild the runtime's bounded priority list. Baseline reproduces the fixed
# pre-Opt56 history, without learning from Opt56 or current play sessions.
param(
    [Parameter(Mandatory=$true)][string]$HomeDir,
    [switch]$InspectOnly, [switch]$Opt67, [switch]$Opt69, [switch]$Opt70, [switch]$Opt73,
    [switch]$Baseline
)
$ErrorActionPreference = 'Stop'

function Get-Opt60LocalDirectory([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if (!$item.PSIsContainer -or $item.PSProvider.Name -ne 'FileSystem' -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected an independent local directory for Opt60 hints."
    }
    $item.FullName
}

$root = Get-Opt60LocalDirectory $HomeDir
$checks = Get-Opt60LocalDirectory (Join-Path $root 'checks')
if (Test-Path -LiteralPath (Join-Path $checks 'opt67-frozen.json')) {
    throw 'Opt67 history is frozen. Verify through -FrozenTrial or unlock with -ThawHints.'
}
$versions = @(16,19,25,30,55)
if ($Opt73) { $Opt70 = $true }
if ($Opt70) { $Opt69 = $true }
if ($Opt69) { $Opt67 = $true }
if (!$Baseline) { $versions += 56; if ($Opt67) { $versions += 60 }; if ($Opt69) { $versions += 67 }; if ($Opt70) { $versions += 69 }; if ($Opt73) { $versions += 70 } }
$files = @(foreach ($version in $versions) {
    $path = Join-Path $checks "reference-Opt$version.log"
    if (Test-Path -LiteralPath $path -PathType Leaf) {
        $item = Get-Item -LiteralPath $path -Force
        if (!($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { $item.FullName }
    }
})
if (!$Baseline) {
    # Use one name rule for both fresh and archived files. Exclude crash
    # fragments, .log.err and incompatible switch combinations before ranking.
    $logs = Get-Opt60LocalDirectory (Join-Path $root 'logs')
    $name = '\Aplay-Opt60(?:(?:-Retain)?(?:-Diagnose(?:-NoReadback)?)?|-Rgp)(?:-[0-9]{8}-[0-9]{6}-[0-9]{3})?\.log\z'
    if ($Opt73) { $name = $name.Replace('play-Opt60','play-Opt73') }
    elseif ($Opt70) { $name = $name.Replace('play-Opt60','play-Opt70') }
    elseif ($Opt69) { $name = $name.Replace('play-Opt60','play-Opt69') }
    elseif ($Opt67) { $name = $name.Replace('play-Opt60','play-Opt67') }
    $files += @(Get-ChildItem -LiteralPath $logs -File |
        Where-Object { $_.Name -cmatch $name -and !($_.Attributes -band [IO.FileAttributes]::ReparsePoint) } |
        Sort-Object -Property @{Expression='LastWriteTimeUtc';Descending=$true}, Name |
        Select-Object -First 3 -ExpandProperty FullName)
}

$hints = $null
if ($Opt70 -and !$Baseline -and $env:LARP_OPT36_PSO -ne '0') {
    $py = Get-Command python.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($py) {
        [string[]]$hints = @(& $py.Source -I -B -X utf8 (Join-Path $checks 'hints70.py') @files)
        if ($LASTEXITCODE -or $hints.Count -gt 24 -or
            @($hints | Where-Object { $_ -cnotmatch '\A(?:exact [a-f0-9]{32}|[a-f0-9]{32} [a-f0-9]{16} [a-f0-9]{16})\z' }).Count) {
            throw 'Invalid Opt70 hint output. Original list retained.'
        }
    } else { Write-Warning 'Python unavailable. Using single wait ranking.' }
}
if ($null -eq $hints) {
    # Keep the original parser for older editions and machines without Python.
    # Only documented identifiers are emitted. Ignore compute, quad variants
    # and waits shorter than 250 ms. A second waiting thread is not a second PSO.
    $record = '\bwaited for its pipeline in play ms=([0-9]{1,8}) (?:made_by_this_thread=(?:true|false) )?compute=false (?:lasting=(?:true|false) )?' +
              'shaders=\[(mesh|vertex) ([a-f0-9]{16})(?:, pixel ([a-f0-9]{16}))?\] (?:nth=[0-9]+ frame=[0-9]+ )?pso=([a-f0-9]{32}) quad=false(?: |$)'
    # The legacy message is rate limited. Opt65 records every long non-quad
    # graphics wait, including unhinted keys. No shader-family inference here.
    $wait65 = '\bOpt65 pso event=wait key=([a-f0-9]{32}) kind=[0-3] frame=[0-9]+ ready=1 elapsed_us=([0-9]{1,15}) low=[01]\s*$'
    $seen = @{}
    foreach ($source in $files) {
        foreach ($line in [IO.File]::ReadLines($source)) {
            if (!$line.Contains('waited for its pipeline in play') -and !($Opt67 -and $line.Contains('Opt65 pso'))) { continue }
            $text = $line -replace '\x1b\[[0-9;]*m', ''
            $hint = $null
            if ($Opt67 -and $text -cmatch $wait65) {
                $key, $wait = $Matches[1], [long]$Matches[2]
            } elseif ($text -cmatch $record) {
                $wait = [long]$Matches[1] * 1000
                $stage, $shader, $pixel, $key = $Matches[2], $Matches[3], $Matches[4], $Matches[5]
                if ($stage -eq 'mesh' -and $pixel) { $hint = "$key $shader $pixel" }
            } else { continue }
            if ($wait -lt 250000) { continue }
            if ($seen.ContainsKey($key)) {
                $prior = $seen[$key]
                if (!$hint -or (!$prior.Hint.StartsWith('exact ') -and $prior.Wait -ge $wait)) { $hint = $prior.Hint }
                $wait = [Math]::Max([long]$prior.Wait,[long]$wait)
            }
            if (!$hint) { $hint = "exact $key" }
            $seen[$key] = [pscustomobject]@{Wait=$wait; Hint=$hint}
        }
    }
    [string[]]$hints = @($seen.Values | Where-Object { $env:LARP_OPT36_PSO -ne '0' -or !$_.Hint.StartsWith('exact ') } |
        Sort-Object -Property @{Expression='Wait';Descending=$true}, Hint |
        Select-Object -First 24 -ExpandProperty Hint)
}
Write-Host "Priority graphics pipelines from previous stalls: $($hints.Count) (sources=$($files.Count), baseline=$Baseline)"
if ($InspectOnly) { return }

$cache = Get-Opt60LocalDirectory (Join-Path $root 'cache')
$dir = Get-Opt60LocalDirectory (Join-Path $cache 'pipelines')
$dest = Join-Path $dir 'opt17-hints.txt'
$temp = Join-Path $dir ("opt17-" + [guid]::NewGuid().ToString('N') + '.tmp')
try {
    [IO.File]::WriteAllLines($temp, $hints, [Text.Encoding]::ASCII)
    if ([IO.File]::Exists($dest)) {
        if ((Get-Item -LiteralPath $dest -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Invalid priority list destination.'
        }
        [IO.File]::Replace($temp, $dest, [NullString]::Value)
    } else {
        [IO.File]::Move($temp, $dest)
    }
} finally {
    if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) }
}
