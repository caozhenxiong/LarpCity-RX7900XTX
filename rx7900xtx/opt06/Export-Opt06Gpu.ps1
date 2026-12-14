# One row per ranked stage. Queue totals repeat per queue, clock/coverage per window.
# A queue without a ranked shader still gets a summary; no clocks => blank, never zero.
param([Parameter(Mandatory=$true)][string]$Stem)
$ErrorActionPreference = 'Stop'
$log = "$Stem.log"
$windows = [ordered]@{}
$spans = [ordered]@{}
$ranks = @{}
$started = $false
$finished = $false
foreach ($raw in [IO.File]::ReadLines($log)) {
    if (!$raw.Contains('Opt06 GPU ')) { continue }
    $line = $raw -replace '\x1b\[[0-9;]*m', ''
    if ($line.Contains('Opt06 GPU sample begin')) { $started = $true; continue }
    if ($line.Contains('Opt06 GPU sample end')) { $finished = $true; continue }
    if ($line -notmatch 'Opt06 GPU (coverage|spans|rank) (window=.*)$') { continue }
    $type = $Matches[1]
    $fields = $Matches[2]
    $values = @{}
    foreach ($pair in [regex]::Matches($fields, '([a-z_]+)=(\S+)')) {
        if ($pair.Groups[2].Value -ne 'NaN') { $values[$pair.Groups[1].Value] = $pair.Groups[2].Value }
    }
    $id = $values.window
    $key = "$id-$($values.queue)"
    switch ($type) {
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
if (!$started) { Write-Warning 'No GPU sample was triggered. CPU and frame logs are still usable.'; return }
if (!$finished) { Write-Warning 'GPU sample incomplete at exit. Keeping only reported windows.' }
if (!$windows.Count) { Write-Warning 'No complete GPU sample windows.'; return }
$heavy = 0
$missing = 0
$dropped = 0
$records = foreach ($id in $windows.Keys) {
    $w = $windows[$id]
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
                captureEnded = [int]$finished
            }
        }
    }
}
$records | Export-Csv -LiteralPath "$Stem.gpu.csv" -NoTypeInformation -Encoding UTF8
Write-Host "GPU windows $($windows.Count), heavy $heavy, missing $missing, dropped markers $dropped."
if ($missing -or $dropped -or $heavy -lt 4) { Write-Warning 'Limited GPU coverage. Inspect window flags before comparing.' }
