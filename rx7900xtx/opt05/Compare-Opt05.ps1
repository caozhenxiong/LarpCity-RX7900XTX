# Compare light intervals from the recorded traces without changing any input.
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
    $map = [Collections.Generic.List[DateTimeOffset]]::new()
    $begins = [Collections.Generic.List[DateTimeOffset]]::new()
    $ends = [Collections.Generic.List[DateTimeOffset]]::new()
    $presents = @{}
    $rawPresent = $null
    $presentSummary = $null
    foreach ($rawLine in [IO.File]::ReadLines("$Prefix.log")) {
        $line = $rawLine -replace '\x1b\[[0-9;]*m', ''
        if ($line.Contains('present_us ')) {
            $rawPresent = $null
            $presentSummary = $null
            if ($line -match '^(\S+Z)\s+.*larp_gpu::host: Opt0[45] present_us \[(\d+(?:,\s*\d+)*)\]\s*$') {
                $time = [DateTimeOffset]::Parse($Matches[1])
                $items = $Matches[2].Split(',')
                $values = [Collections.Generic.List[uint32]]::new()
                foreach ($item in $items) {
                    $value = [uint32]0
                    if (![uint32]::TryParse($item, [ref]$value)) { break }
                    $values.Add($value)
                }
                if ($values.Count -eq $items.Count) { $rawPresent = @{ Time = $time; Values = $values.ToArray() } }
            }
            continue
        }
        if ($line -match '^(\S+Z)\s+.*larp_gpu::host: times between presents over (\d+) frames:') {
            $time = [DateTimeOffset]::Parse($Matches[1])
            $count = [int]$Matches[2]
            $presentSummary = $null
            if ($rawPresent -and $rawPresent.Values.Count -eq $count -and
                $rawPresent.Time -le $time -and ($time - $rawPresent.Time).TotalSeconds -le 1) {
                $presentSummary = @{ Time = $time; Values = $rawPresent.Values }
            }
            $rawPresent = $null
            continue
        }
        if ($line -match '^(\S+Z)\s+.*larp_gpu::host: ([\d.]+) fps, .*?, (\d+) draws/frame;') {
            $time = [DateTimeOffset]::Parse($Matches[1])
            $fps = [double]$Matches[2]
            $draws = [int]$Matches[3]
            if ($fps -gt 0 -and $draws -ge 5000) {
                # Match Join's precise headline key, including the truncation to milliseconds.
                $key = $time.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
                if (!$presents.ContainsKey($key) -and $presentSummary -and
                    $presentSummary.Time -le $time -and ($time - $presentSummary.Time).TotalSeconds -le 1) {
                    $presents[$key] = @{ Values = $presentSummary.Values; Draws = $draws; Fps = $fps }
                } else { $presents[$key] = $null }
            }
            # Even an ineligible headline consumes its own interval summary.
            $rawPresent = $null
            $presentSummary = $null
            continue
        }
        $isMap = $line.Contains('the world map is open')
        $isBegin = $line.Contains('Opt05 GPU sample begin') -or $line.Contains('Opt04 GPU sample begin')
        $isEnd = $line.Contains('Opt05 GPU sample end')
        if (!$isMap -and !$isBegin -and !$isEnd) { continue }
        if ($line -notmatch '(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z)') { continue }
        $time = [DateTimeOffset]::Parse($Matches[1])
        if ($isMap) { $map.Add($time) }
        if ($isBegin) { $begins.Add($time) }
        if ($isEnd) { $ends.Add($time) }
    }
    $begin = $begins | Sort-Object | Select-Object -First 1
    $end = $null
    if ($null -ne $begin) { $end = $ends | Where-Object { $_ -ge $begin } | Sort-Object | Select-Object -First 1 }

    $eligible = @(
        foreach ($row in Import-Csv -LiteralPath "$Prefix.windows.csv") {
            if ([int]$row.draws -lt 5000 -or [double]$row.estSeconds -le 0 -or [int]$row.frames -le 0) { continue }
            $windowEnd = [DateTimeOffset]::Parse($row.endUTC)
            $windowStart = $windowEnd.AddSeconds(-[double]$row.estSeconds)
            $present = $presents[$windowEnd.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ')]
            $presentUs = $null
            if ($present -and $present.Values.Count -eq [int]$row.frames -and
                $present.Draws -eq [int]$row.draws -and $present.Fps -eq [double]$row.fps) {
                $presentUs = $present.Values
            }
            $opensMap = $false
            foreach ($mark in $map) {
                if ($mark -gt $windowStart -and $mark -le $windowEnd) {
                    $opensMap = $true
                    break
                }
            }
            [pscustomobject]@{
                End = $windowEnd
                Frames = [int]$row.frames
                Seconds = [double]$row.estSeconds
                Fps = [double]$row.fps
                Draws = [int]$row.draws
                MaxMs = [double]$row.maxMs
                PresentUs = $presentUs
                MapOpening = $opensMap
                Timed = $false
                Cooldown = $false
            }
        }
    )

    # Count positions before applying any exclusions. The caller pairs by these positions.
    $cooldownPending = $null -ne $end
    foreach ($window in $eligible | Sort-Object End) {
        if ($null -ne $begin -and $window.End -gt $begin) {
            if ($null -eq $end -or $window.End -le $end) { $window.Timed = $true }
            elseif ($cooldownPending) {
                $window.Cooldown = $true
                $cooldownPending = $false
            }
        }
        $window
    }
}

function Get-PresentStats([object[]]$Rows) {
    $samples = [Collections.Generic.List[uint32]]::new()
    foreach ($row in $Rows) {
        if ($null -eq $row.PresentUs -or $row.PresentUs.Count -ne $row.Frames) { return }
        $samples.AddRange($row.PresentUs)
    }
    if (!$samples.Count) { return }
    $samples.Sort()
    $tail = [int][Math]::Ceiling($samples.Count / 100.0)
    $sum = 0.0
    for ($i = $samples.Count - $tail; $i -lt $samples.Count; $i++) { $sum += $samples[$i] }
    # Use the nearest rank for the pooled frame-time percentile.
    $p99 = [int][Math]::Ceiling(0.99 * $samples.Count) - 1
    [pscustomobject]@{
        Frames = $samples.Count
        P99Ms = [Math]::Round($samples[$p99] / 1000.0, 3)
        Low1Pct = if ($sum -gt 0) { [Math]::Round(1000000.0 * $tail / $sum, 2) }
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

$oldAll = @(Get-WindowSample $Reference)
$newAll = @(Get-WindowSample $Stem)
$old = @($oldAll | Where-Object { !$_.Timed -and !$_.Cooldown })
$new = @($newAll | Where-Object { !$_.Timed -and !$_.Cooldown })
$oldNoMap = @($old | Where-Object { !$_.MapOpening })
$newNoMap = @($new | Where-Object { !$_.MapOpening })
$oldHeavy = @($oldNoMap | Where-Object { $_.Draws -ge 9000 })
$newHeavy = @($newNoMap | Where-Object { $_.Draws -ge 9000 })

# Match original eligible-window ordinals before excluding the sample, cooldown or map.
# If one side is excluded at a position, its peer is excluded as well.
$headCount = [Math]::Min($oldAll.Count, $newAll.Count)
$headPairs = @(
    for ($i = 0; $i -lt $headCount; $i++) {
        $a = $oldAll[$i]
        $b = $newAll[$i]
        if ($a.Timed -or $b.Timed -or $a.Cooldown -or $b.Cooldown -or $a.MapOpening -or $b.MapOpening) { continue }
        [pscustomobject]@{ Old = $a; New = $b }
    }
)
$heavyPairs = @($headPairs | Where-Object { $_.Old.Draws -ge 9000 -and $_.New.Draws -ge 9000 })
$groups = @(
    @{ Name = 'all'; Old = $old; New = $new }
    @{ Name = 'exclude_map_open'; Old = $oldNoMap; New = $newNoMap }
    @{ Name = 'heavy_9000'; Old = $oldHeavy; New = $newHeavy }
    @{ Name = 'heavy_no_100ms'; Old = @($oldHeavy | Where-Object { $_.MaxMs -lt 100 }); New = @($newHeavy | Where-Object { $_.MaxMs -lt 100 }) }
    @{ Name = 'matched_head_no_map'; Old = @($headPairs | ForEach-Object Old); New = @($headPairs | ForEach-Object New); PrefixWindows = $headCount }
    @{ Name = 'matched_head_heavy_9000'; Old = @($heavyPairs | ForEach-Object Old); New = @($heavyPairs | ForEach-Object New); PrefixWindows = $headCount }
)

$stats = @(
    foreach ($group in $groups) {
        if (!$group.Old.Count -or !$group.New.Count) { continue }
        $a = Get-TraceStats $group.Old
        $b = Get-TraceStats $group.New
        $oldPresent = Get-PresentStats $group.Old
        $newPresent = Get-PresentStats $group.New
        [pscustomobject]@{
            segment = $group.Name
            Opt04 = [Math]::Round($a.Fps, 2)
            Opt05 = [Math]::Round($b.Fps, 2)
            delta = [Math]::Round($b.Fps - $a.Fps, 2)
            windows04 = $a.Samples
            windows05 = $b.Samples
            windowsAt30_04 = $a.Above30
            windowsAt30_05 = $b.Above30
            windows100ms_04 = $a.Stalls
            windows100ms_05 = $b.Stalls
            maxMs04 = $a.Longest
            maxMs05 = $b.Longest
            matchedPrefixWindows = $group.PrefixWindows
            seconds04 = [Math]::Round($a.Seconds, 2)
            seconds05 = [Math]::Round($b.Seconds, 2)
            drawsPerFrame04 = [Math]::Round($a.DrawsPerFrame)
            drawsPerFrame05 = [Math]::Round($b.DrawsPerFrame)
            measuredFrames04 = $oldPresent.Frames
            measuredFrames05 = $newPresent.Frames
            p99Ms04 = $oldPresent.P99Ms
            p99Ms05 = $newPresent.P99Ms
            low1PctFps04 = $oldPresent.Low1Pct
            low1PctFps05 = $newPresent.Low1Pct
        }
    }
)

if ($stats.Count) {
    $stats | Export-Csv -LiteralPath $outputPath -Encoding UTF8 -NoTypeInformation
    $stats | Format-Table segment,Opt04,Opt05,delta,windows04,windows05 -AutoSize | Out-Host
    $timed = @($newAll | Where-Object Timed).Count
    $cooldown = @($newAll | Where-Object Cooldown).Count
    Write-Host "GPU sample windows excluded: $timed. Cooldown windows excluded: $cooldown."
    Write-Host "Light trace comparison: $outputPath"
} else {
    Write-Warning 'No eligible light windows in one or both traces.'
}
