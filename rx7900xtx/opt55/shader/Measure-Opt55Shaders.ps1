# Derived only from the landed timestamps and command counts of this run.
param([Parameter(Mandatory)][string]$Stem)
$ErrorActionPreference = 'Stop'
$sample = @{}
$timeline = @{}
$coverage = @{}
$names = @{}
$selected = @{}
$events = [Collections.Generic.List[object]]::new()

foreach ($line in [IO.File]::ReadLines("$Stem.log")) {
    if ($line -match '\bOpt(?:47|55) (active|original retained) hash=([a-f0-9]{16})\b') {
        $key = $Matches[2]
        $state = $Matches[1]
        if ($selected.ContainsKey($key) -and $selected[$key] -ne $state) { $state = 'mixed' }
        $selected[$key] = $state
        continue
    }
    if ($line -notmatch '\b(?:Opt40 (GPU coverage|GPU timeline|phase)|Opt55 (fixed|joint|coverage)) (window=\d+ .+)') { continue }
    $event = $Matches[1] + $Matches[2]
    $data = @{}
    foreach ($m in [regex]::Matches($Matches[3], '([a-z_]+)=([a-zA-Z0-9._-]+)')) {
        $data[$m.Groups[1].Value] = $m.Groups[2].Value
    }
    $window = $data.window
    $slot = "$window/$($data.queue)"
    switch ($event) {
        'GPU coverage' { $sample[$window] = $data }
        'GPU timeline' { $timeline[$window] = $data }
        'phase' { $names["$slot/$($data.id)"] = $data.name }
        'coverage' { $coverage[$slot] = $data }
        default {
            $data.event = $event
            $events.Add($data)
        }
    }
}

$joint = [Collections.Generic.List[object]]::new()
$fixed = [Collections.Generic.List[object]]::new()
foreach ($e in $events) {
    $w = $sample[$e.window]
    $clock = $timeline[$e.window]
    $slot = "$($e.window)/$($e.queue)"
    $cov = $coverage[$slot]
    $isFixed = $e.event -eq 'fixed'
    $status = 'observed'
    if (!$w -or !$cov -or !$clock -or [int]$w.frames -lt 1 -or
        $w.missed -ne '0' -or $w.alloc_failed -ne '0' -or $clock.lost_intervals -ne '0') {
        $status = 'incomplete'
    } elseif ($w.transition -ne 'false') {
        $status = 'partial'
    } elseif (!$isFixed -and $cov.overflow -ne '0') {
        $status = 'overflow'
    } elseif ($e.stretches -eq '0') {
        $status = if ($cov.unparsed -eq '0') { 'no_stretch' } else { 'incomplete' }
    }
    $ms = if ($e.ms_per_frame -and $status -ne 'incomplete') {
        [double]::Parse($e.ms_per_frame,[Globalization.CultureInfo]::InvariantCulture)
    }
    $item = [pscustomobject][ordered]@{
        window = $e.window
        queue = $e.queue
        frames = $w.frames
        heavy = $w.heavy
        status = $status
        phaseId = $e.id
        phase = $names["$slot/$($e.id)"]
        pso = $e.pso
        stage = $(if ($isFixed) { 'compute' } else { $e.stage })
        shader = $e.shader
        generation = $e.generation
        selection = $(if ($selected.ContainsKey($e.shader)) { $selected[$e.shader] } else { 'unconfirmed' })
        stretches = $e.stretches
        msPerFrame = $ms
        windowMs = $(if ($null -ne $ms) { [Math]::Round($ms * [int]$w.frames,6) })
        draws = $e.draws
        dispatches = $e.dispatches
        mesh = $e.mesh
        indirect = $e.indirect
        groups = $e.groups
        shape = $e.shape
        unparsed = $cov.unparsed
        overflow = $cov.overflow
        tailMsPerFrame = $cov.tail_ms
    }
    if ($isFixed) { $fixed.Add($item) } else { $joint.Add($item) }
}
foreach ($suffix in 'gpu55','shader55') {
    $rows = if ($suffix -eq 'gpu55') { $joint } else { $fixed }
    $path = "$Stem.$suffix.csv"
    if ($rows) {
        $rows | Export-Csv -LiteralPath $path -Encoding UTF8 -NoTypeInformation
    } else {
        # Do not present a missing sample as a zero GPU duration.
        $head = 'window,queue,frames,heavy,status,phaseId,phase,pso,stage,shader,generation,selection,stretches,msPerFrame,windowMs,draws,dispatches,mesh,indirect,groups,shape,unparsed,overflow,tailMsPerFrame'
        Set-Content -LiteralPath $path -Value $head -Encoding UTF8
    }
}
Write-Host "Opt55 GPU measurement: $($joint.Count) phase/program rows, $($fixed.Count) fixed shader rows."
