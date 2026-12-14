# One row per ranked stage. Queue totals repeat per queue, clock/coverage per window.
# A queue without a ranked shader still gets a summary; no clocks => blank, never zero.
param(
    [Parameter(Mandatory=$true)][string]$Stem,
    [string]$ReferenceGpu
)
$ErrorActionPreference = 'Stop'
if (!$ReferenceGpu) { $ReferenceGpu = Join-Path $PSScriptRoot 'reference-Opt30.gpu.csv' }
$referencePath = [IO.Path]::GetFullPath($ReferenceGpu)
foreach ($suffix in '.stream.csv', '.hitches.csv', '.queues.csv', '.gpu.csv', '.hotspots.csv') {
    if ($referencePath.Equals([IO.Path]::GetFullPath("$Stem$suffix"), [StringComparison]::OrdinalIgnoreCase)) {
        throw 'The GPU reference must be a different file from this trace output.'
    }
}

function Get-NonnegativeNumber([string]$Text) {
    $number = 0.0
    if ([double]::TryParse($Text, [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$number) -and
        $number -ge 0 -and ![double]::IsInfinity($number)) {
        return $number
    }
    return $null
}

function Get-StableGraphicsWindows([object[]]$Rows) {
    $heavyStable = 0
    $nonHeavyStable = 0
    $transitionWindows = 0
    $unknownWindows = 0
    $eligible = @(foreach ($group in ($Rows | Where-Object { $_.window } | Group-Object window)) {
        $header = $group.Group[0]
        $frames = Get-NonnegativeNumber $header.frames
        if ($frames -le 0 -or $header.heavy -notin @('0', 'false', '1', 'true') -or
            $header.transition -notin @('0', 'false', '1', 'true')) {
            $unknownWindows++
            continue
        }
        if ($header.transition -in @('1', 'true')) {
            $transitionWindows++
            continue
        }
        if ($header.heavy -in @('0', 'false')) {
            $nonHeavyStable++
            continue
        }
        $heavyStable++

        # Counts and frame totals are repeated across ranks. Treat a window as one sample.
        $graphics = @($group.Group | Where-Object { $_.queue -eq 'graphics' })
        if (!$graphics.Count) { continue }
        $summary = $graphics[0]
        $missed = Get-NonnegativeNumber $summary.missedMarksAllQueues
        $failed = Get-NonnegativeNumber $summary.allocationFailures
        $lost = Get-NonnegativeNumber $summary.lostIntervals
        if ($missed -ne 0 -or $failed -ne 0 -or $lost -gt 0) { continue }
        [pscustomobject]@{ Frames = $frames; Draws = (Get-NonnegativeNumber $summary.draws); Rows = $graphics }
    })
    $frames = 0.0
    $draws = 0.0
    $drawsKnown = $true
    foreach ($window in $eligible) {
        $frames += $window.Frames
        if ($null -eq $window.Draws) { $drawsKnown = $false }
        else { $draws += $window.Frames * $window.Draws }
    }
    [pscustomobject]@{
        HeavyStable = $heavyStable
        NonHeavyStable = $nonHeavyStable
        TransitionWindows = $transitionWindows
        UnknownWindows = $unknownWindows
        Windows = $eligible
        Frames = $frames
        DrawsPerFrame = if ($drawsKnown -and $frames) { [math]::Round($draws / $frames, 1) } else { $null }
    }
}

function Get-HotspotCoverage($Run, [string]$Hash, [string]$Stage, [string]$Kind) {
    $observed = 0
    $frames = 0.0
    $weighted = 0.0
    foreach ($window in $Run.Windows) {
        $matchesInWindow = @($window.Rows | Where-Object { $_.shader -eq $Hash -and $_.stage -eq $Stage -and $_.kind -eq $Kind })
        if ($matchesInWindow.Count -ne 1) { continue }
        $ms = Get-NonnegativeNumber $matchesInWindow[0].msPerFrame
        if ($null -eq $ms) { continue }
        $observed++
        $frames += $window.Frames
        $weighted += $ms * $window.Frames
    }
    [pscustomobject]@{
        Windows = $observed
        Frames = $frames
        Percent = if ($Run.Frames) { [math]::Round(100 * $frames / $Run.Frames, 2) } else { $null }
        MsPerFrame = if ($frames) { $weighted / $frames } else { $null }
    }
}

function Export-Hotspots([object[]]$Current) {
    $hasReference = Test-Path -LiteralPath $ReferenceGpu -PathType Leaf
    $referenceName = [IO.Path]::GetFileName($ReferenceGpu)
    $referenceLabel = if ($referenceName -match '(?:^|[-_.])(Opt(?:06|07|10|13|16|19|25|30|40))(?:[-_.]|$)') { $Matches[1] } else { $referenceName }
    if (!$hasReference) { Write-Warning "No GPU reference at $ReferenceGpu. Hotspot differences remain unknown." }
    $reference = @(if ($hasReference) { Import-Csv -LiteralPath $ReferenceGpu })
    $base = Get-StableGraphicsWindows $reference
    $opt = Get-StableGraphicsWindows $Current
    $targetShaders = @(
        '39f0e9aeb156a61c.Cs', '2dc364df5d3278b8.Cs', '8bbcbda6008eaa37.Cs', '60aa3af524b8e3d4.Ps',
        '6318f669e4f17d65.Ps', '59b1ba494f18c894.Ps', '43e24028d4a1faef.Ps',
        '915ed81ea580a276.Cs', '191ecaed66eea3b1.Cs',
        '11bbed94ee7a3243.Cs', '34fb51b8a0312e82.Cs', '8cb27ccf2d50c606.Cs',
        '940c2635dc1312f4.Cs', 'fd46520032208bed.Cs'
    )
    $hotspots = foreach ($shader in $targetShaders) {
        $hash, $suffix = $shader -split '\.', 2
        $stage = if ($suffix -eq 'Cs') { 'compute' } else { 'pixel' }
        $kind = if ($suffix -eq 'Cs') { 'compute' } else { 'graphics' }
        $before = Get-HotspotCoverage $base $hash $stage $kind
        $after = Get-HotspotCoverage $opt $hash $stage $kind
        # The top ranks are partial. Absence gives no zero or comparable average.
        $coverage = if (!$hasReference) { 'unknown_reference_file_missing' }
            elseif (!$base.Windows.Count) { 'unknown_reference_no_eligible_windows' }
            elseif (!$opt.Windows.Count) { 'unknown_opt40_no_eligible_windows' }
            elseif (!$before.Windows -or !$after.Windows) { 'unknown_shader_unranked' }
            elseif ($before.Windows -ne $base.Windows.Count -or $after.Windows -ne $opt.Windows.Count) { 'unknown_partial_rank_coverage' }
            else { 'full_rank_coverage' }
        $delta = if ($coverage -eq 'full_rank_coverage') { $after.MsPerFrame - $before.MsPerFrame } else { $null }
        [pscustomobject][ordered]@{
            shader = $shader; stage = $stage; queue = 'graphics'; kind = $kind; coverage = $coverage; reference = $referenceLabel
            referenceHeavyStableWindows = $base.HeavyStable; opt40HeavyStableWindows = $opt.HeavyStable
            referenceNonHeavyStableWindows = $base.NonHeavyStable; opt40NonHeavyStableWindows = $opt.NonHeavyStable
            referenceTransitionWindows = $base.TransitionWindows; opt40TransitionWindows = $opt.TransitionWindows
            referenceUnknownWindows = $base.UnknownWindows; opt40UnknownWindows = $opt.UnknownWindows
            referenceEligibleWindows = $base.Windows.Count; opt40EligibleWindows = $opt.Windows.Count
            referenceObservedWindows = $before.Windows; opt40ObservedWindows = $after.Windows
            referenceEligibleFrames = $base.Frames; opt40EligibleFrames = $opt.Frames
            referenceObservedFrames = $before.Frames; opt40ObservedFrames = $after.Frames
            referenceFrameCoveragePct = $before.Percent; opt40FrameCoveragePct = $after.Percent
            referenceEligibleDrawsPerFrame = $base.DrawsPerFrame; opt40EligibleDrawsPerFrame = $opt.DrawsPerFrame
            referenceObservedMsPerFrame = if ($null -ne $before.MsPerFrame) { [math]::Round($before.MsPerFrame, 6) } else { $null }
            opt40ObservedMsPerFrame = if ($null -ne $after.MsPerFrame) { [math]::Round($after.MsPerFrame, 6) } else { $null }
            deltaMsPerFrame = if ($null -ne $delta) { [math]::Round($delta, 6) } else { $null }
            deltaPct = if ($null -ne $delta -and $before.MsPerFrame -gt 0) { [math]::Round(100 * $delta / $before.MsPerFrame, 2) } else { $null }
        }
    }
    $hotspots | Export-Csv -LiteralPath "$Stem.hotspots.csv" -NoTypeInformation -Encoding UTF8
    $full = @($hotspots | Where-Object { $_.coverage -eq 'full_rank_coverage' }).Count
    Write-Host "GPU sample classes ($referenceLabel/Opt40): heavy stable $($base.HeavyStable)/$($opt.HeavyStable), non-heavy stable $($base.NonHeavyStable)/$($opt.NonHeavyStable), transitions $($base.TransitionWindows)/$($opt.TransitionWindows), unknown $($base.UnknownWindows)/$($opt.UnknownWindows)."
    Write-Host "Graphics hotspot coverage $full of $($targetShaders.Count) hashes in all eligible heavy stable windows ($referenceLabel $($base.Windows.Count), Opt40 $($opt.Windows.Count))."
}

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
    if (!$raw.Contains(' fps, ') -and !$raw.Contains('Opt40 ')) { continue }
    $line = $raw -replace '\x1b\[[0-9;]*m', ''
    if ($line.Contains(' fps, ') -and $line -match '(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+Z).*host: [\d.]+ fps,') {
        $lastFrame = ([DateTimeOffset]::Parse($Matches[1])).UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
    }
    if (!$line.Contains('Opt40 ')) { continue }
    if ($line.Contains('Opt40 GPU sample begin')) { $started = $true; continue }
    if ($line.Contains('Opt40 GPU sample end')) { $finished = $true; continue }
    if ($line -match '^(\S+Z)\s+.*Opt40 (hitch|stream) (.*)$') {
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
    if ($line -match 'Opt40 queues (report=.*)$') {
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
    if ($line -notmatch 'Opt40 GPU (coverage|spans|rank|timeline) (window=.*)$') { continue }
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
        Write-Host 'No second-queue lists in this capture.'
    }
} else {
    Write-Warning 'No queue reports available. Raw log kept.'
}
if (!$started) {
    Write-Warning 'No GPU sample was triggered. CPU and frame logs are still usable.'
    Export-Hotspots -Current @()
    return
}
if (!$finished) { Write-Warning 'GPU sample incomplete at exit. Keeping only reported windows.' }
if (!$windows.Count) {
    Write-Warning 'No complete GPU sample windows.'
    Export-Hotspots -Current @()
    return
}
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
Export-Hotspots -Current @($records)
Write-Host "GPU windows $($windows.Count), heavy $heavy, missing $missing, dropped markers $dropped."
if ($missing -or $dropped -or $heavy -lt 4) { Write-Warning 'Limited GPU coverage. Inspect window flags before comparing.' }
