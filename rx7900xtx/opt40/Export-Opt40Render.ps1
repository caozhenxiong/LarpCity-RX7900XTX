# Join Opt40 telemetry by report number and group logged PSO waits by frame and pipeline.
param(
    [Parameter(Mandatory=$true)][string]$Stem
)
$ErrorActionPreference = 'Stop'
$invariant = [Globalization.CultureInfo]::InvariantCulture
$prefetchKeys = 'hot', 'related', 'live', 'kept', 'paused', 'first_ready', 'first_pending'
$renderKeys = 'om_bound', 'om_saved', 'scratch_new', 'scratch_reused', 'scratch_new_bytes', 'scratch_reused_bytes'

function Read-Fields([string]$Text) {
    $fields = @{}
    foreach ($entry in [regex]::Matches($Text, '(?:^|\s)([a-z][a-z_0-9]*)=(\[[^\]]*\]|\S+)')) {
        $fields[$entry.Groups[1].Value] = $entry.Groups[2].Value
    }
    $fields
}

function Read-Count([string]$Text) {
    $value = [uint64]0
    if ([uint64]::TryParse($Text, [Globalization.NumberStyles]::None, $invariant, [ref]$value)) { $value }
}

function Format-Utc($Time) {
    if ($null -ne $Time) { $Time.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.ffffffZ', $invariant) }
}

function Save-Rows([string]$Path, [object[]]$Rows, [string[]]$Columns) {
    if ($Rows.Count) {
        $Rows | Select-Object -Property $Columns | Export-Csv -LiteralPath $Path -NoTypeInformation -Encoding UTF8
    } else {
        # Clear a previous result when this capture has no rows, while preserving its schema.
        Set-Content -LiteralPath $Path -Value ('"' + ($Columns -join '","') + '"') -Encoding UTF8
    }
}

$render = @{}
$prefetch = @{}
$waits = @{}
$hitches = [Collections.Generic.List[object]]::new()
$headline = $null
$unparsed = 0
foreach ($raw in [IO.File]::ReadLines("$Stem.log")) {
    if (!$raw.Contains('Opt40 ') -and !$raw.Contains(' fps, ') -and !$raw.Contains('waited for its pipeline in play')) {
        continue
    }
    $line = $raw -replace '\x1b\[[0-9;]*m', ''
    if ($line -notmatch '^(\S+Z)\s+') { continue }
    $time = [DateTimeOffset]::MinValue
    if (![DateTimeOffset]::TryParse($Matches[1], $invariant, [Globalization.DateTimeStyles]::AssumeUniversal, [ref]$time)) {
        continue
    }

    if ($line -match 'larp_gpu::host: [\d.]+ fps, .*, (\d+) draws/frame;') {
        $headline = @{ Time = $time; Draws = (Read-Count $Matches[1]) }
        continue
    }
    if ($line -match '\bOpt40 (render|prefetch) (report=.*)$') {
        $kind = $Matches[1]
        $fields = Read-Fields $Matches[2]
        $id = Read-Count $fields.report
        if ($null -eq $id) { $unparsed++; continue }
        $record = @{ Time = $time; Fields = $fields }
        if ($kind -eq 'render') {
            # The host headline immediately precedes this report. Avoid carrying a stale headline.
            if ($headline -and $headline.Draws -eq (Read-Count $fields.draws) -and
                $time -ge $headline.Time -and ($time - $headline.Time).TotalSeconds -le 1) {
                $record['End'] = $headline.Time
            }
            if (!$render.ContainsKey($id) -or $time -gt $render[$id].Time) { $render[$id] = $record }
        } elseif (!$prefetch.ContainsKey($id) -or $time -gt $prefetch[$id].Time) {
            $prefetch[$id] = $record
        }
        continue
    }
    if ($line -match '\bOpt40 hitch (idx=.*)$') {
        $fields = Read-Fields $Matches[1]
        $frameUs = Read-Count $fields.frame_us
        if ($null -ne $frameUs) {
            $hitches.Add(@{ Time = $time; Index = $fields.idx; Ms = $frameUs / 1000.0; Phase = $fields.phase })
        }
        continue
    }
    if ($line -notmatch 'pipeline: a draw or dispatch waited for its pipeline in play\s+(.+)$') { continue }
    $fields = Read-Fields $Matches[1]
    $frame = Read-Count $fields.frame
    $ms = Read-Count $fields.ms
    $pso = $fields.pso
    if ($null -eq $frame -or $null -eq $ms -or $pso -notmatch '^[0-9a-fA-F]+$') { $unparsed++; continue }

    $key = "$frame/$pso"
    if (!$waits.ContainsKey($key)) {
        $waits[$key] = @{ Frame = $frame; Pso = $pso; First = $time; Count = 0; Max = $ms; MaxTime = $time; Fields = $fields }
    }
    $wait = $waits[$key]
    $wait.Count++
    if ($time -lt $wait.First) { $wait.First = $time }
    if ($ms -gt $wait.Max -or ($ms -eq $wait.Max -and $time -lt $wait.MaxTime)) {
        $wait.Max = $ms
        $wait.MaxTime = $time
        $wait.Fields = $fields
    }
}

$reportIds = @($render.Keys) + @($prefetch.Keys) | Sort-Object -Unique
$renderRows = @(foreach ($report in $reportIds) {
    $draw = $render[$report]
    $pre = $prefetch[$report]
    $previous = if ($report -gt 0) { $prefetch[[uint64]($report - 1)] }
    # Report zero is a startup snapshot and may arrive after the first periodic reports.
    if ($pre -and $previous -and $previous.Time -gt $pre.Time) { $previous = $null }
    $row = [ordered]@{
        report = $report
        reportKind = $(if ($report -eq 0) { 'startup' } else { 'window' })
        endUTC = $(if ($draw.End) { $draw.End.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ', $invariant) })
        renderUTC = Format-Utc $draw.Time
        prefetchUTC = Format-Utc $pre.Time
        frames = Read-Count $draw.Fields.frames
        draws = Read-Count $draw.Fields.draws
        sampling = Read-Count $draw.Fields.sampling
        transition = $draw.Fields.transition
        prefetchDeltaState = $(if ($report -eq 0) { 'startup' } elseif (!$pre) { 'missing' } elseif (!$previous) { 'no_previous_report' } else { 'ok' })
    }
    foreach ($name in $renderKeys) {
        $row[$name] = Read-Count $draw.Fields.$name
    }
    foreach ($name in $prefetchKeys) {
        $current = Read-Count $pre.Fields.$name
        $row["prefetch_${name}_total"] = $current
        $delta = $null
        if ($pre -and $previous) {
            $before = Read-Count $previous.Fields.$name
            if ($null -eq $current -or $null -eq $before) {
                if ($row.prefetchDeltaState -eq 'ok') { $row.prefetchDeltaState = 'partial' }
            } elseif ($current -lt $before) {
                $row.prefetchDeltaState = 'counter_decreased'
            } else {
                $delta = [decimal]$current - [decimal]$before
            }
        }
        $row["prefetch_${name}_delta"] = $delta
    }
    [pscustomobject]$row
})
$renderColumns = @('report', 'reportKind', 'endUTC', 'renderUTC', 'prefetchUTC', 'frames', 'draws', 'sampling', 'transition', 'prefetchDeltaState') + $renderKeys
foreach ($name in $prefetchKeys) { $renderColumns += "prefetch_${name}_total", "prefetch_${name}_delta" }
Save-Rows "$Stem.render.csv" $renderRows $renderColumns

$psoRows = @(foreach ($wait in ($waits.Values | Sort-Object { $_.Frame }, { $_.Pso })) {
    # Render PSO frame and present hitch idx use different counters. Link by time only, within 100 ms.
    $nearest = $null
    $offsetMs = $null
    $maxDistanceMs = 100.0
    foreach ($hitch in $hitches) {
        $offset = ($hitch.Time - $wait.MaxTime).TotalMilliseconds
        $distanceMs = [Math]::Abs($offset)
        if ($distanceMs -lt $maxDistanceMs -or ($null -eq $nearest -and $distanceMs -eq $maxDistanceMs)) {
            $nearest = $hitch
            $offsetMs = [Math]::Round($offset, 3)
            $maxDistanceMs = $distanceMs
        }
    }
    [pscustomobject]@{
        frame = $wait.Frame
        pso = $wait.Pso
        shaders = $wait.Fields.shaders
        maxWaitMs = $wait.Max
        logCount = $wait.Count
        firstWaitUTC = Format-Utc $wait.First
        maxWaitUTC = Format-Utc $wait.MaxTime
        madeByThisThread = $wait.Fields.made_by_this_thread
        compute = $wait.Fields.compute
        quad = $wait.Fields.quad
        createdInPlayFromBlobTotal = Read-Count $wait.Fields.created_in_play_from_blob
        createdInPlayCompiledTotal = Read-Count $wait.Fields.created_in_play_compiled
        closestHitchUTC = Format-Utc $nearest.Time
        closestHitchOffsetMs = $offsetMs
        closestHitchFrameMs = $nearest.Ms
        closestHitchIndex = $nearest.Index
        closestHitchPhase = $nearest.Phase
    }
})
$psoColumns = 'frame', 'pso', 'shaders', 'maxWaitMs', 'logCount', 'firstWaitUTC', 'maxWaitUTC',
    'madeByThisThread', 'compute', 'quad', 'createdInPlayFromBlobTotal', 'createdInPlayCompiledTotal',
    'closestHitchUTC', 'closestHitchOffsetMs', 'closestHitchFrameMs', 'closestHitchIndex', 'closestHitchPhase'
Save-Rows "$Stem.pso.csv" $psoRows $psoColumns

$worst = if ($psoRows.Count) { " Max $(($psoRows | Measure-Object -Property maxWaitMs -Maximum).Maximum) ms." } else { '' }
Write-Host "Opt40 render reports $($render.Count), prefetch reports $($prefetch.Count), logged PSO waits grouped by frame/PSO $($waits.Count).$worst"
if ($unparsed) { Write-Warning "$unparsed telemetry lines had missing or invalid report identifiers or wait fields." }
