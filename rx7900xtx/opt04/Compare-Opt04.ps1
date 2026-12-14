# Compare the recorded light traces. The original five-second windows stay intact.
param(
    [Parameter(Mandatory=$true)][string]$Stem,
    [Parameter(Mandatory=$true)][string]$Reference,
    [Parameter(Mandatory=$true)][string]$Output
)

$ErrorActionPreference = 'Stop'
$outputPath = [IO.Path]::GetFullPath($Output)
foreach ($prefix in $Stem, $Reference) {
    foreach ($suffix in '.log', '.csv', '.windows.csv') {
        if ($outputPath.Equals([IO.Path]::GetFullPath("$prefix$suffix"), [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Write the comparison to a different file from the input traces.'
        }
    }
}

function Get-WindowSample([string]$Prefix) {
    $mapOpenings = [Collections.Generic.List[DateTimeOffset]]::new()
    $sampleBegin = $null
    foreach ($line in [IO.File]::ReadLines("$Prefix.log")) {
        $isMap = $line.Contains('the world map is open')
        $isSample = $line.Contains('Opt04 GPU sample begin')
        if ((!$isMap -and !$isSample) -or $line -notmatch '(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z)') { continue }
        $timestamp = [DateTimeOffset]::Parse($Matches[1])
        if ($isMap) { $mapOpenings.Add($timestamp) }
        if ($isSample -and ($null -eq $sampleBegin -or $timestamp -lt $sampleBegin)) { $sampleBegin = $timestamp }
    }
    foreach ($row in Import-Csv -LiteralPath "$Prefix.windows.csv") {
        if ([int]$row.draws -lt 5000 -or [double]$row.estSeconds -le 0 -or [int]$row.frames -le 0) { continue }
        $end = [DateTimeOffset]::Parse($row.endUTC)
        # A window ending after the marker may contain GPU instrumentation.
        if ($null -ne $sampleBegin -and $end -gt $sampleBegin) { continue }
        $start = $end.AddSeconds(-[double]$row.estSeconds)
        $opensMap = $false
        foreach ($mark in $mapOpenings) {
            if ($mark -gt $start -and $mark -le $end) {
                $opensMap = $true
                break
            }
        }
        [pscustomobject]@{
            End = $end
            Frames = [int]$row.frames
            Seconds = [double]$row.estSeconds
            Fps = [double]$row.fps
            Draws = [int]$row.draws
            MaxMs = [double]$row.maxMs
            MapOpening = $opensMap
        }
    }
}

function Get-TraceStats([object[]]$Rows) {
    $frames = ($Rows | Measure-Object -Property Frames -Sum).Sum
    $seconds = ($Rows | Measure-Object -Property Seconds -Sum).Sum
    $drawFrameTotal = 0.0
    foreach ($row in $Rows) { $drawFrameTotal += [double]$row.Draws * $row.Frames }
    [pscustomobject]@{
        Fps = $frames / $seconds
        Samples = $Rows.Count
        Seconds = $seconds
        DrawsPerFrame = $drawFrameTotal / $frames
        Stalls = @($Rows | Where-Object { $_.MaxMs -ge 100 }).Count
        Above30 = @($Rows | Where-Object { $_.Fps -ge 30 }).Count
        Longest = ($Rows | Measure-Object -Property MaxMs -Maximum).Maximum
    }
}

$old = @(Get-WindowSample $Reference | Sort-Object End)
$new = @(Get-WindowSample $Stem | Sort-Object End)
$oldNoMap = @($old | Where-Object { !$_.MapOpening })
$newNoMap = @($new | Where-Object { !$_.MapOpening })
$oldHeavy = @($oldNoMap | Where-Object { $_.Draws -ge 9000 })
$newHeavy = @($newNoMap | Where-Object { $_.Draws -ge 9000 })

# Equal-size prefixes avoid comparing an extra route segment from the longer run.
# Heavy samples come from those same prefixes and are also limited to an equal count.
$headCount = [Math]::Min($oldNoMap.Count, $newNoMap.Count)
$oldHead = @($oldNoMap | Select-Object -First $headCount)
$newHead = @($newNoMap | Select-Object -First $headCount)
$oldHeadHeavy = @($oldHead | Where-Object { $_.Draws -ge 9000 })
$newHeadHeavy = @($newHead | Where-Object { $_.Draws -ge 9000 })
$matchedHeavyCount = [Math]::Min($oldHeadHeavy.Count, $newHeadHeavy.Count)

$groups = @(
    @{ Name = 'all'; Old = $old; New = $new }
    @{ Name = 'exclude_map_open'; Old = $oldNoMap; New = $newNoMap }
    @{ Name = 'heavy_9000'; Old = $oldHeavy; New = $newHeavy }
    @{ Name = 'heavy_no_100ms'; Old = @($oldHeavy | Where-Object { $_.MaxMs -lt 100 }); New = @($newHeavy | Where-Object { $_.MaxMs -lt 100 }) }
    @{ Name = 'matched_head_no_map'; Old = $oldHead; New = $newHead; PrefixWindows = $headCount }
    @{ Name = 'matched_head_heavy_9000'; Old = @($oldHeadHeavy | Select-Object -First $matchedHeavyCount); New = @($newHeadHeavy | Select-Object -First $matchedHeavyCount); PrefixWindows = $headCount }
)

$stats = @(
    foreach ($group in $groups) {
        if (!$group.Old.Count -or !$group.New.Count) { continue }
        $a = Get-TraceStats $group.Old
        $b = Get-TraceStats $group.New
        [pscustomobject]@{
            segment = $group.Name
            Opt03 = [Math]::Round($a.Fps, 2)
            Opt04 = [Math]::Round($b.Fps, 2)
            delta = [Math]::Round($b.Fps - $a.Fps, 2)
            windows03 = $a.Samples
            windows04 = $b.Samples
            windowsAt30_03 = $a.Above30
            windowsAt30_04 = $b.Above30
            windows100ms_03 = $a.Stalls
            windows100ms_04 = $b.Stalls
            maxMs03 = $a.Longest
            maxMs04 = $b.Longest
            matchedPrefixWindows = $group.PrefixWindows
            seconds03 = [Math]::Round($a.Seconds, 2)
            seconds04 = [Math]::Round($b.Seconds, 2)
            drawsPerFrame03 = [Math]::Round($a.DrawsPerFrame)
            drawsPerFrame04 = [Math]::Round($b.DrawsPerFrame)
        }
    }
)

if ($stats.Count) {
    $stats | Export-Csv -LiteralPath $outputPath -Encoding UTF8 -NoTypeInformation
    $stats | Format-Table segment,Opt03,Opt04,delta,windows03,windows04 -AutoSize | Out-Host
    Write-Host "Light trace comparison: $outputPath"
} else {
    Write-Warning 'No eligible windows in one or both traces.'
}
