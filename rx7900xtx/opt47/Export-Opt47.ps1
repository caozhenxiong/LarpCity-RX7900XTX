# Emit the new stage timings independently from the shared Opt40 telemetry format.
# Counts per window are not times. A blank column means no matching measurement.
param([Parameter(Mandatory=$true)][string]$Stem)
$ErrorActionPreference = 'Stop'
$rows = [Collections.Generic.List[object]]::new()
$tails = [Collections.Generic.List[object]]::new()
$windows = @{}
$sent = @{}
$queue = @{}
if (Test-Path -LiteralPath "$Stem.queues.csv") {
    foreach ($q in Import-Csv -LiteralPath "$Stem.queues.csv") {
        if ($q.queue -eq '0') { $queue[$q.report] = $q }
    }
}
foreach ($raw in [IO.File]::ReadLines("$Stem.log")) {
    if (!$raw.Contains('Opt47 ') -and !$raw.Contains('Opt46 overlap')) { continue }
    $line = $raw -replace '\x1b\[[0-9;]*m',''
    if ($line -notmatch '^(\S+Z)\s+.*\bOpt4[67] (policy|overlap|ready|submit|submit_tail|mip_sent|mip_drains|mip_cache|stream_tail|upload) (.*)$') { continue }
    $when,$eventName,$body = $Matches[1],$Matches[2],$Matches[3]
    $m=[ordered]@{utc=$when; event=$eventName}
    foreach ($token in [regex]::Matches($body,'\b([a-z0-9_]+)=([-0-9.]+|true|false|NaN)\b')) {
        $m[$token.Groups[1].Value]=$token.Groups[2].Value
    }
    $rows.Add([pscustomobject]$m)
    if ($m.report) {
        if (!$windows.ContainsKey($m.report)) { $windows[$m.report]=[ordered]@{report=$m.report;utc=$when} }
        foreach ($key in $m.Keys) {
            if ($key -notin 'utc','event','report') { $windows[$m.report]["$($eventName)_$key"]=$m[$key] }
        }
    }
    if ($eventName -eq 'mip_sent') { $sent["$($m.seq)-$($m.handle)-$($m.change)"]=$m }
    if ($eventName -in 'stream_tail','submit_tail') { $tails.Add($m) }
}
function Write-Opt47Table($Records, [string]$Suffix) {
    if (!$Records.Count) { return }
    $known = @{}
    $headers = [Collections.Generic.List[string]]::new()
    foreach ($record in $Records) {
        foreach ($key in $record.PSObject.Properties.Name) {
            if (!$known.ContainsKey($key)) { $known[$key]=$true; $headers.Add($key) }
        }
    }
    $Records | Select-Object -Property $headers.ToArray() | Export-Csv -LiteralPath "$Stem.$Suffix.csv" -NoTypeInformation -Encoding UTF8
}
Write-Opt47Table $rows 'opt47'
$joined=@(foreach ($id in @($windows.Keys | Sort-Object { [int]$_ })) {
    $w=$windows[$id]
    if ($queue.ContainsKey($id)) {
        $w['idle_ms']=$queue[$id].idle_ms
        $w['host_wait_ms']=$queue[$id].host_wait_ms
    }
    if ([int]$w.submit_frames -gt 0) {
        foreach ($k in 'front','wait','hold','plan','blocked_setup','prep','order','send','release') {
            $field="submit_$($k)_us"
            if ($w.Contains($field)) { $w["$($k)_ms_per_frame"]=[math]::Round(([double]$w[$field]/1000)/[int]$w.submit_frames,5) }
        }
    }
    [pscustomobject]$w
})
Write-Opt47Table $joined 'pipeline47'
$details=@(foreach ($tail in $tails) {
    if ($tail.event -eq 'stream_tail' -and $tail.tracked -eq '1') {
        $match=$sent["$($tail.seq)-$($tail.handle)-$($tail.change)"]
        if ($match) {
            foreach ($k in 'submission','queued_us','sent_us','enqueue_to_send_us') { $tail[$k]=$match[$k] }
        }
    }
    [pscustomobject]$tail
})
Write-Opt47Table $details 'tails47'
Write-Host "Opt47 events $($rows.Count), report intervals $($joined.Count), long events $($details.Count). Missing evidence stays blank."
if (Test-Path -LiteralPath "$Stem.gpu.csv") { & (Join-Path $PSScriptRoot 'Measure-Opt47Shaders.ps1') -Stem $Stem }
