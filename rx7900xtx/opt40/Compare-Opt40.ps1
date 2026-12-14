# Compare gameplay intervals from the light traces. Matched rows use report position as a proxy for the route.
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
    $headlines = [Collections.Generic.List[DateTimeOffset]]::new()
    $presents = @{}
    $rawPresent = $null
    $presentSummary = $null
    foreach ($rawLine in [IO.File]::ReadLines("$Prefix.log")) {
        $line = $rawLine -replace '\x1b\[[0-9;]*m', ''
        if ($line.Contains('present_us ')) {
            $rawPresent = $null
            $presentSummary = $null
            if ($line -match '^(\S+Z)\s+.*larp_gpu::host: Opt(?:06|07|10|13|16|19|25|30|40) present_us \[(\d+(?:,\s*\d+)*)\]\s*$') {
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
            $headlines.Add($time)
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
        $isBegin = $line -cmatch '\bOpt(?:06|07|10|13|16|19|25|30|40) GPU sample begin\b'
        $isEnd = $line -cmatch '\bOpt(?:06|07|10|13|16|19|25|30|40) GPU sample end\b'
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
                LoadingStart = $false
                Timed = $false
                Cooldown = $false
            }
        }
    )

    $cooldownKey = $null
    if ($null -ne $end) {
        # Count the next report even if its draw count does not qualify for the CSV.
        $afterEnd = $headlines | Where-Object { $_ -gt $end } | Sort-Object | Select-Object -First 1
        if ($null -ne $afterEnd) { $cooldownKey = $afterEnd.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ') }
    }
    $first = $true
    foreach ($window in $eligible | Sort-Object End) {
        if ($first) {
            $window.LoadingStart = $window.MaxMs -ge 500
            $first = $false
        }
        if ($null -ne $begin -and $window.End -gt $begin) {
            if ($null -eq $end -or $window.End -le $end) { $window.Timed = $true }
            elseif ($window.End.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ') -eq $cooldownKey) {
                $window.Cooldown = $true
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
    $count50 = 0
    $count100 = 0
    $met30 = 0
    $spanUs = 0.0
    foreach ($us in $samples) {
        $spanUs += $us
        if ($us -le 33333) { $met30++ }
        if ($us -ge 50000) { $count50++ }
        if ($us -ge 100000) { $count100++ }
    }
    $samples.Sort()
    $tail = [int][Math]::Ceiling($samples.Count / 100.0)
    $sum = 0.0
    for ($i = $samples.Count - $tail; $i -lt $samples.Count; $i++) { $sum += $samples[$i] }
    # Use the nearest rank for the pooled frame-time percentile.
    $p99 = [int][Math]::Ceiling(0.99 * $samples.Count) - 1
    [pscustomobject]@{
        Frames = $samples.Count
        Hitches50 = $count50
        Hitches100 = $count100
        Hitches100PerMin = $(if ($spanUs -gt 0) { [Math]::Round(60000000.0 * $count100 / $spanUs, 3) })
        Met30Pct = [Math]::Round(100.0 * $met30 / $samples.Count, 2)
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

$referenceName = [IO.Path]::GetFileName($Reference)
$baseline = if ($referenceName -match '(Opt(?:06|07|10|13|16|19|25|30|40))$') { $Matches[1] } else { $referenceName }
$oldAll = @(Get-WindowSample $Reference)
$newAll = @(Get-WindowSample $Stem)
$oldLoading = $oldAll | Where-Object LoadingStart | Select-Object -First 1
$newLoading = $newAll | Where-Object LoadingStart | Select-Object -First 1
$oldLoadingEnd = if ($oldLoading) { $oldLoading.End.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ') }
$newLoadingEnd = if ($newLoading) { $newLoading.End.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ') }
$oldGameplay = @($oldAll | Where-Object { !$_.LoadingStart })
$newGameplay = @($newAll | Where-Object { !$_.LoadingStart })
$old = @($oldGameplay | Where-Object { !$_.Timed -and !$_.Cooldown })
$new = @($newGameplay | Where-Object { !$_.Timed -and !$_.Cooldown })
$oldNoMap = @($old | Where-Object { !$_.MapOpening })
$newNoMap = @($new | Where-Object { !$_.MapOpening })
$oldHeavy = @($oldNoMap | Where-Object { $_.Draws -ge 9000 })
$newHeavy = @($newNoMap | Where-Object { $_.Draws -ge 9000 })

# Match gameplay positions after discarding the initial load window, before filtering the sample, cooldown or map.
# If one side is excluded at a position, its peer is excluded as well.
$headCount = [Math]::Min($oldGameplay.Count, $newGameplay.Count)
$headPairs = @(
    for ($i = 0; $i -lt $headCount; $i++) {
        $a = $oldGameplay[$i]
        $b = $newGameplay[$i]
        if ($a.Timed -or $b.Timed -or $a.Cooldown -or $b.Cooldown -or $a.MapOpening -or $b.MapOpening) { continue }
        [pscustomobject]@{ Old = $a; New = $b }
    }
)
$heavyPairs = @($headPairs | Where-Object { $_.Old.Draws -ge 9000 -and $_.New.Draws -ge 9000 })
$steadyPairs = @($heavyPairs | Where-Object { $_.Old.MaxMs -lt 100 -and $_.New.MaxMs -lt 100 })
$mediumPairs = @($headPairs | Where-Object { $_.Old.Draws -lt 9000 -and $_.New.Draws -lt 9000 })
$steadyMediumPairs = @($mediumPairs | Where-Object { $_.Old.MaxMs -lt 100 -and $_.New.MaxMs -lt 100 })
$groups = @(
    @{ Name = 'matched_heavy_no_100ms'; Old = @($steadyPairs | ForEach-Object Old); New = @($steadyPairs | ForEach-Object New); PrefixWindows = $headCount }
    @{ Name = 'matched_medium_5000_8999'; Old = @($mediumPairs | ForEach-Object Old); New = @($mediumPairs | ForEach-Object New); PrefixWindows = $headCount }
    @{ Name = 'matched_medium_no_100ms'; Old = @($steadyMediumPairs | ForEach-Object Old); New = @($steadyMediumPairs | ForEach-Object New); PrefixWindows = $headCount }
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
            reference = $baseline
            baseFps = [Math]::Round($a.Fps, 2)
            Opt40 = [Math]::Round($b.Fps, 2)
            delta = [Math]::Round($b.Fps - $a.Fps, 2)
            deltaPct = [Math]::Round(100.0 * ($b.Fps / $a.Fps - 1), 2)
            windowsBase = $a.Samples
            windows40 = $b.Samples
            windowsAt30_Base = $a.Above30
            windowsAt30_40 = $b.Above30
            windows100ms_Base = $a.Stalls
            windows100ms_40 = $b.Stalls
            maxMsBase = $a.Longest
            maxMs40 = $b.Longest
            matchedPrefixWindows = $group.PrefixWindows
            secondsBase = [Math]::Round($a.Seconds, 2)
            seconds40 = [Math]::Round($b.Seconds, 2)
            drawsPerFrameBase = [Math]::Round($a.DrawsPerFrame)
            drawsPerFrame40 = [Math]::Round($b.DrawsPerFrame)
            measuredFramesBase = $oldPresent.Frames
            measuredFrames40 = $newPresent.Frames
            framesAtMost33333us_BasePct = $oldPresent.Met30Pct
            framesAtMost33333us_40Pct = $newPresent.Met30Pct
            frames50ms_Base = $oldPresent.Hitches50
            frames50ms_40 = $newPresent.Hitches50
            frames100ms_Base = $oldPresent.Hitches100
            frames100ms_40 = $newPresent.Hitches100
            frames100msPerMinute_Base = $oldPresent.Hitches100PerMin
            frames100msPerMinute_40 = $newPresent.Hitches100PerMin
            p99MsBase = $oldPresent.P99Ms
            p99Ms40 = $newPresent.P99Ms
            low1PctFpsBase = $oldPresent.Low1Pct
            low1PctFps40 = $newPresent.Low1Pct
            loadingFirstEndBase = $oldLoadingEnd
            loadingFirstEnd40 = $newLoadingEnd
            loadingFirstMaxMsBase = $oldLoading.MaxMs
            loadingFirstMaxMs40 = $newLoading.MaxMs
        }
    }
)

if ($stats.Count) {
    $stats | Export-Csv -LiteralPath $outputPath -Encoding UTF8 -NoTypeInformation
    $stats | Format-Table segment,reference,baseFps,Opt40,delta,deltaPct,windowsBase,windows40 -AutoSize | Out-Host
    $timedBase = @($oldAll | Where-Object Timed).Count
    $timed40 = @($newAll | Where-Object Timed).Count
    $cooldownBase = @($oldAll | Where-Object Cooldown).Count
    $cooldown40 = @($newAll | Where-Object Cooldown).Count
    if ($oldLoading) { Write-Host "$baseline initial load window excluded: $($oldLoading.MaxMs) ms." }
    if ($newLoading) { Write-Host "Opt40 initial load window excluded: $($newLoading.MaxMs) ms." }
    Write-Host "GPU sample windows excluded ($baseline/Opt40): $timedBase/$timed40. Cooldown: $cooldownBase/$cooldown40."
    Write-Host "Light trace comparison: $outputPath"
} else {
    Write-Warning 'No eligible light windows in one or both traces.'
}
