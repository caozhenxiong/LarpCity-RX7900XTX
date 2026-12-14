# One row per ranked stage. Queue totals repeat per queue, clock/coverage per window.
# A queue without a ranked shader still gets a summary; no clocks => blank, never zero.
param([Parameter(Mandatory=$true)][string]$Stem)
$ErrorActionPreference = 'Stop'
$log = "$Stem.log"
$windows = [ordered]@{}
$spans = [ordered]@{}
$ranks = @{}
$timeline = @{}
$queueRows = [Collections.Generic.List[object]]::new()
$system = @()
if (Test-Path -LiteralPath "$Stem.csv" -PathType Leaf) {
    $system = @(Import-Csv -LiteralPath "$Stem.csv" | Where-Object { $_.utc -and $_.intervalSec })
}
$hitches = [Collections.Generic.List[object]]::new()
$stream = [Collections.Generic.List[object]]::new()
$sampleIndex = 0
$lastFrame = ''
$started = $false
$finished = $false
foreach ($raw in [IO.File]::ReadLines($log)) {
    if (!$raw.Contains(' fps, ') -and !$raw.Contains('Opt13 ')) { continue }
    $line = $raw -replace '\x1b\[[0-9;]*m', ''
    if ($line.Contains(' fps, ') -and $line -match '(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+Z).*host: [\d.]+ fps,') {
        $lastFrame = ([DateTimeOffset]::Parse($Matches[1])).UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
    }
    if (!$line.Contains('Opt13 ')) { continue }
    if ($line.Contains('Opt13 GPU sample begin')) { $started = $true; continue }
    if ($line.Contains('Opt13 GPU sample end')) { $finished = $true; continue }
    if ($line -match '^(\S+Z)\s+.*Opt13 (hitch|stream) (.*)$') {
        $stamp = [DateTimeOffset]::Parse($Matches[1])
        $kind = $Matches[2]
        $fields = $Matches[3]
        $item = [ordered]@{utc=$stamp.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.ffffffZ')}
        foreach ($pair in [regex]::Matches($fields, '([a-z_]+)=(\S+)')) {
            $item[$pair.Groups[1].Value] = $pair.Groups[2].Value
        }
        if ($kind -eq 'stream') {
            $item['endUTC'] = $lastFrame
            $stream.Add([pscustomobject]$item)
        } else {
            # Match the containing PDH interval. Leave gaps and an incomplete tail blank.
            $left = 0
            $right = $system.Count
            while ($left -lt $right) {
                $mid = ($left + $right) -shr 1
                if ([DateTimeOffset]::Parse($system[$mid].utc) -lt $stamp) { $left = $mid + 1 }
                else { $right = $mid }
            }
            $pdh = $null
            if ($left -lt $system.Count) {
                $candidate = $system[$left]
                $age = ([DateTimeOffset]::Parse($candidate.utc) - $stamp).TotalSeconds
                if ($age -le [double]$candidate.intervalSec) { $pdh = $candidate }
            }
            $item['frameMs'] = [Math]::Round([double]$item.frame_us / 1000, 3)
            $item['pdhEndUTC'] = $pdh.utc
            foreach ($key in 'intervalSec','marginMiB','processPrivateMiB','processReadMiBps','systemPagesInputSec',
                             'systemDiskReadMiBps','game3DPeakPct','gameCopyPeakPct','gameComputePeakPct') {
                $item[$key] = if ($pdh) { $pdh.$key } else { '' }
            }
            $hitches.Add([pscustomobject]$item)
        }
        continue
    }
    if ($line -match 'Opt13 queues (report=.*)$') {
        $item = [ordered]@{endUTC=$lastFrame}
        foreach ($pair in [regex]::Matches($Matches[1], '([a-z_]+)=(\S+)')) {
            $v = $pair.Groups[2].Value
            if ($v -eq 'NaN') { $v = '' }
            $item[$pair.Groups[1].Value] = $v
        }
        if ($item.sampling -eq '1' -and $item.queue -eq '0') { $sampleIndex++ }
        $item['window'] = if ($item.sampling -eq '1') { $sampleIndex } else { '' }
        $queueRows.Add([pscustomobject]$item)
        continue
    }
    if ($line -notmatch 'Opt13 GPU (coverage|spans|rank|timeline) (window=.*)$') { continue }
    $type = $Matches[1]
    $fields = $Matches[2]
    $values = @{}
    foreach ($pair in [regex]::Matches($fields, '([a-z_]+)=(\S+)')) {
        if ($pair.Groups[2].Value -ne 'NaN') { $values[$pair.Groups[1].Value] = $pair.Groups[2].Value }
    }
    $id = $values.window
    $key = "$id-$($values.queue)"
    switch ($type) {
        'timeline' { $timeline[$id] = $values }
        'coverage' { $windows[$id] = $values }
        'spans' { $spans[$key] = $values }
        'rank' {
            if (!$ranks.ContainsKey($key)) { $ranks[$key] = [Collections.Generic.List[object]]::new() }
            $pos = 0
            foreach ($record in ($values.top -split ',')) {
                if ($record -notmatch '^([A-Za-z0-9_-]+)/([0-9a-fA-F]+):([\d.]+):(\d+)$') {
                    Write-Warning "Unrecognized shader entry in GPU window $id."
                    continue
                }
                $pos++
                $ranks[$key].Add(@{
                    kind = $values.kind; stage = $Matches[1]; shader = $Matches[2]; rank = $pos
                    ms = $Matches[3]; n = $Matches[4]; keys = $values['keys']; tail = $values.tail_ms
                })
            }
        }
    }
}
if ($stream.Count) { $stream | Export-Csv -LiteralPath "$Stem.stream.csv" -NoTypeInformation -Encoding UTF8 }
if ($hitches.Count) { $hitches | Export-Csv -LiteralPath "$Stem.hitches.csv" -NoTypeInformation -Encoding UTF8 }
Write-Host "Streaming reports $($stream.Count), present intervals >= 50 ms (including load) $($hitches.Count)."
if ($queueRows.Count) {
    # Host counters are repeated for the two queues. Count each interval only once.
    $primary = @($queueRows | Where-Object { $_.queue -eq '0' })
    if ($primary.Count -and $null -ne $primary[0].host_early_batches) {
        $early = ($primary | Measure-Object host_early_batches -Sum).Sum
        $busy = ($primary | Measure-Object host_early_busy -Sum).Sum
        $folded = ($primary | Measure-Object host_folded_globals -Sum).Sum
        $multi = ($primary | Measure-Object host_multi_globals -Sum).Sum
        Write-Host "Early uploads $early batches, busy fallback $busy. Folded $folded of $multi global entries in multi-entry groups."
    }
    if ($primary.Count -and $null -ne $primary[0].host_tile_scoped) {
        $scoped = ($primary | Measure-Object host_tile_scoped -Sum).Sum
        $covered = ($primary | Measure-Object host_async_covered -Sum).Sum
        Write-Host "Unmaps with unrelated tail $scoped. Already-covered dependency scans skipped $covered."
    }
    $queueRows | Export-Csv -LiteralPath "$Stem.queues.csv" -NoTypeInformation -Encoding UTF8
    $asyncRows = @($queueRows | Where-Object { $_.queue -eq '1' -and [long]$_.lists -gt 0 })
    if ($asyncRows.Count) {
        $asyncCount = ($asyncRows | Measure-Object lists -Sum).Sum
        Write-Host "Compute work submitted to second DIRECT queue: $asyncCount lists in $($asyncRows.Count) intervals."
    } else {
        Write-Host 'No second-queue lists. Expected with 8 workers.'
    }
} else {
    Write-Warning 'No queue reports available. Raw log kept.'
}
if (!$started) { Write-Warning 'No GPU sample was triggered. CPU and frame logs are still usable.'; return }
if (!$finished) { Write-Warning 'GPU sample incomplete at exit. Keeping only reported windows.' }
if (!$windows.Count) { Write-Warning 'No complete GPU sample windows.'; return }
$heavy = 0
$missing = 0
$dropped = 0
$records = foreach ($id in $windows.Keys) {
    $w = $windows[$id]
    $span = $timeline[$id]
    $heavy += [int]$w.heavy
    $dropped += [long]$w.missed
    $queues = @($spans.Keys | Where-Object { $_.StartsWith("$id-") })
    if (!$queues.Count) { $queues = @("$id-na"); $missing++ }
    foreach ($key in $queues) {
        $q = $spans[$key]
        $queue = switch ($q.queue) { '0' {'graphics'} '1' {'compute'} default {'unavailable'} }
        $items = $ranks[$key]
        if (!$items -or !$items.Count) { $items = @(@{}) }
        foreach ($item in $items) {
            [pscustomobject][ordered]@{
                window = $id; queue = $queue; frames = $w.frames; draws = $w.draws; heavy = $w.heavy; transition = $w.transition
                kind = $item.kind; stage = $item.stage; rank = $item.rank; shader = $item.shader
                msPerFrame = $item.ms; stretches = $item.n; keysInKind = $item['keys']; tailMs = $item.tail
                graphicsSpansMs = $q.graphics_ms; computeSpansMs = $q.compute_ms; upscaleMs = $q.upscale_ms
                rtBuildMs = $q.rt_build_ms; textureMs = $q.texture_ms; layerMs = $q.layer_ms; otherMs = $q.other_ms
                queueStretches = $q.stretches; missedMarksAllQueues = $w.missed
                extraPagesAllQueues = $w.extra_pages; allocationFailures = $w.alloc_failed
                clockFrames = $w.clock_frames; idleMs = $w.idle_ms; idleDuringSubmitMs = $w.behind_ms
                submitWaitMs = $w.submit_wait_ms; concurrentMs = $w.concurrent_ms
                graphicsWaitMs = $w.graphics_wait_ms; computeWaitMs = $w.compute_wait_ms
                savedVertexBinds = $w.saved_vb; savedIndexBinds = $w.saved_ib; savedConstantWrites = $w.saved_words
                mergedOrderChecks = $w.merged_checks; savedSignals = $w.saved_signals
                gfxLists = $span.gfx_lists; asyncLists = $span.async_lists; lostIntervals = $span.lost_intervals
                gfxSpanMs = $span.gfx_span_ms; asyncSpanMs = $span.async_span_ms; overlapMs = $span.overlap_ms
                captureEnded = [int]$finished
            }
        }
    }
}
$records | Export-Csv -LiteralPath "$Stem.gpu.csv" -NoTypeInformation -Encoding UTF8
Write-Host "GPU windows $($windows.Count), heavy $heavy, missing $missing, dropped markers $dropped."
if ($missing -or $dropped -or $heavy -lt 4) { Write-Warning 'Limited GPU coverage. Inspect window flags before comparing.' }
