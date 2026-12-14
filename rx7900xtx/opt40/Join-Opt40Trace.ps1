# Join an Opt40 log to optional one-second Windows samples. No writes to either input.
param([Parameter(Mandatory=$true)][string]$LogFile,
      [string]$Counters, [string]$Output, [int]$MinDraws=5000)
$ErrorActionPreference = 'Stop'
$LogFile = (Resolve-Path -LiteralPath $LogFile).Path
if (!$Counters) { $Counters = [IO.Path]::ChangeExtension($LogFile,'csv') }
if (!$Output) { $Output = [IO.Path]::ChangeExtension($LogFile,'windows.csv') }
if ($Output -eq $Counters -or $Output -eq $LogFile) { throw 'Input and output paths must differ.' }
function Get-Token([string]$s,[string]$pattern) { if ($s -match $pattern) { [double]$Matches[1] } }
function Get-Metric($rows,[string]$k,[string]$op='Average') {
    $v = @($rows | ForEach-Object { if ($null -ne $_.$k -and $_.$k -ne '') { [double]$_.$k } })
    if ($v.Count) { [math]::Round(($v | Measure-Object -Average -Minimum -Maximum).$op,3) }
}
$samples = @()
if (Test-Path -LiteralPath $Counters) {
    $samples = @(Import-Csv -LiteralPath $Counters | Where-Object utc | ForEach-Object {
        $_ | Add-Member -Name EndTime -Value ([DateTimeOffset]::Parse($_.utc)) -MemberType NoteProperty -PassThru
    })
}
$all = [Collections.Generic.List[object]]::new()
$pending = $null
$r = $null
$index = 0
$lastEnd = $null
$waits = 0
$worstWait = 0
$warnings = 0
$fsrRuntime = $fsrMaxRender = $fsrMaxOutput = $fsrMode = $frameGeneration = $null
foreach ($raw in [IO.File]::ReadLines($LogFile)) {
    $s = $raw -replace '\x1b\[[0-9;]*m',''
    if ($s -match '^settings\s+.*settings\.ini:') {
        if ($s -match '\bupscaler_mode=([\w-]+)') { $fsrMode = $Matches[1] }
        if ($s -match '\bframe_generation=([\w-]+)') { $frameGeneration = $Matches[1] }
    }
    if ($s -match 'FSR: .*upscaler context made .*max_render=(\d+x\d+) max_upscale=(\d+x\d+) .*runs="([^"]+)"') {
        $fsrMaxRender, $fsrMaxOutput, $fsrRuntime = $Matches[1], $Matches[2], $Matches[3]
        if ($fsrRuntime -ne '4.1.2' -or $fsrMaxRender -ne '2560x1440' -or $fsrMaxOutput -ne '3840x2160') {
            Write-Warning "Unexpected FSR context $fsrRuntime / $fsrMaxRender / $fsrMaxOutput. Check before comparing."
        }
    }
    if ($s -match 'waited for its pipeline in play ms=(\d+)') {
        $waits++
        $worstWait = [math]::Max($worstWait,[int]$Matches[1])
    } elseif ($s -match 'headroom fell below') { $warnings++ }
    elseif ($s -match 'times between presents over (\d+) frames: .*median ([\d.]+), 95th percentile ([\d.]+), 99th ([\d.]+), longest ([\d.]+);') {
        $pending = @([int]$Matches[1],[double]$Matches[2],[double]$Matches[3],[double]$Matches[4],[double]$Matches[5])
    } elseif ($pending -and $s -match '^(\S+Z)\s+.*host: ([\d.]+) fps, ([\d.]+) ms/frame \(([\d.]+) ms preparing:.*?; ([\d.]+) ms on the GPU;.*?\), (\d+) draws/frame; dropped per frame: (\d+) without a host pipeline \((\d+) being made\), (\d+) indirect executions; the card about (\d+)% busy') {
        $endTime = [DateTimeOffset]::Parse($Matches[1])
        $fps = [double]$Matches[2]
        $draws = [int]$Matches[6]
        $f = $pending
        $pending = $null
        $r = $null
        $start = $lastEnd
        $lastEnd = $endTime
        $windowWaits = $waits
        $windowWorst = $worstWait
        $warn = $warnings
        $waits = $worstWait = $warnings = 0
        if ($fps -le 0 -or $draws -lt $MinDraws) { continue }
        $sec = $f[0]/$fps
        if (!$start -or [math]::Abs(($endTime-$start).TotalSeconds-$sec) -gt 1.0) { $start=$endTime.AddSeconds(-$sec) }
        $part = @(
            while ($index -lt $samples.Count -and $samples[$index].EndTime -le $endTime) {
                if ($samples[$index].EndTime -gt $start) { $samples[$index] }
                $index++
            }
        )
        $r = [pscustomobject][ordered]@{
            endUTC=$endTime.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
            endLocal=$endTime.ToLocalTime().ToString('HH:mm:ss.fff')
            fsrRuntime=$fsrRuntime; fsrMaxRender=$fsrMaxRender; fsrMaxOutput=$fsrMaxOutput
            configuredMode=$fsrMode; configuredFrameGeneration=$frameGeneration
            frames=$f[0]; estSeconds=[math]::Round($sec,4); fps=$fps; draws=$draws
            ms=[double]$Matches[3]; p50ms=$f[1]; p95ms=$f[2]; p99ms=$f[3]; maxMs=$f[4]
            prepMs=[double]$Matches[4]; hostWaitMs=[double]$Matches[5]
            queueBusyEstimate=[int]$Matches[10]; drops=[int]$Matches[7]+[int]$Matches[9]
            making=[int]$Matches[8]; psoWaitCount=$windowWaits; worstPsoWaitMs=$windowWorst; commitWarnings=$warn
            localVRAMMiB=$null; gfxMs=$null; computeMs=$null; gapMs=$null; gapMaxMs=$null
            copyGapMs=$null; copyGapMaxMs=$null; notSentMs=$null; notSentMaxMs=$null
            executeListsMs=$null; executeListsMaxMs=$null; fsrMs=$null; rtBuildMs=$null
            shadow191eMs=$null; position6d7fMs=$null; compute39f0Ms=$null; compute2dc3Ms=$null
            pixel6318Ms=$null; marksMissed=$null
            gfxKinds=$null; gfxWorkMs=$null; gfxDeltaMs=$null
            gfxDrawsMs=$null; gfxDispatchMs=$null; gfxUpscaleMs=$null; gfxRtBuildMs=$null; gfxTextureMs=$null; gfxOtherLayerMs=$null; gfxOtherMs=$null
            detachPeakMs=$null; sweepPeakMs=$null; lockPeakMs=$null; planPeakMs=$null
            blockedPeakMs=$null; setupPeakMs=$null; watchPeakMs=$null; recordPeakMs=$null
            flushPeakMs=$null; snapshotPeakMs=$null; texturePeakMs=$null; uploadPeakMs=$null
            orderPeakMs=$null; submitPeakMs=$null; joinPeakMs=$null; releasePeakMs=$null
            samples=$part.Count
            game3DavgPct=Get-Metric $part game3DPeakPct
            gameCopyAvgPct=Get-Metric $part gameCopyPeakPct
            gameComputeAvgPct=Get-Metric $part gameComputePeakPct
            gameDedicatedMaxMiB=Get-Metric $part gameDedicatedMiB Maximum
            gameSharedMaxMiB=Get-Metric $part gameSharedMiB Maximum
            gameCpuCores=Get-Metric $part processCpuCores
            systemPAvgPct=Get-Metric $part systemLP0to11AvgPct
            systemPPeakPct=Get-Metric $part systemLP0to11PeakPct Maximum
            systemEAvgPct=Get-Metric $part systemLP12to19AvgPct
            systemReadyMax=Get-Metric $part systemReadyThreads Maximum
            gameReadPeakMiBps=Get-Metric $part processReadMiBps Maximum
            gamePrivateMaxMiB=Get-Metric $part processPrivateMiB Maximum
            systemMarginMinMiB=Get-Metric $part marginMiB Minimum
            systemCommitLimitMiB=Get-Metric $part limitMiB Maximum
            systemFreeMinMiB=Get-Metric $part availMiB Minimum
            systemPagesInPeak=Get-Metric $part systemPagesInputSec Maximum
            systemPagesOutPeak=Get-Metric $part systemPagesOutputSec Maximum
            systemDiskReadMaxMiBps=Get-Metric $part systemDiskReadMiBps Maximum
            systemDiskWriteMaxMiBps=Get-Metric $part systemDiskWriteMiBps Maximum
        }
        $all.Add($r)
    } elseif ($r -and $s -match "the card's own in use (\d+) MB of a budget") { $r.localVRAMMiB=[int]$Matches[1] }
    elseif ($r -and $s -match 'Perf3 CPU phase peaks us: (.*)$') {
        foreach ($item in [regex]::Matches($Matches[1],'(\w+)=(\d+)')) {
            $key = $item.Groups[1].Value + 'PeakMs'
            if ($r.PSObject.Properties[$key]) { $r.$key = [double]$item.Groups[2].Value / 1000 }
        }
    }
    elseif ($r -and $s -match 'queue work by label \(LARP_CARD_TIMES\) queue=graphics frames=(\d+) kinds=(\d+) ms_per_frame draws=([\d.]+) dispatches=([\d.]+) upscale=([\d.]+) rt_build=([\d.]+) texture=([\d.]+) other_layer=([\d.]+) other=([\d.]+)') {
        if ([math]::Abs([int]$Matches[1]-$r.frames) -gt 1) { continue }
        $r.gfxKinds=[int]$Matches[2]
        $r.gfxDrawsMs=[double]$Matches[3]
        $r.gfxDispatchMs=[double]$Matches[4]
        $r.gfxUpscaleMs=[double]$Matches[5]
        $r.gfxRtBuildMs=[double]$Matches[6]
        $r.gfxTextureMs=[double]$Matches[7]
        $r.gfxOtherLayerMs=[double]$Matches[8]
        $r.gfxOtherMs=[double]$Matches[9]
        $r.gfxWorkMs=[math]::Round(($r.gfxDrawsMs + $r.gfxDispatchMs + $r.gfxUpscaleMs + $r.gfxRtBuildMs + $r.gfxTextureMs + $r.gfxOtherLayerMs + $r.gfxOtherMs),4)
    }
    elseif ($r -and $s -match "the card's time by what ran .+?over (\d+) frames: graphics queue ([\d.]+) ms .+?compute queue ([\d.]+) ms .+? ([\d.]+) marks not taken") {
        if ([math]::Abs([int]$Matches[1]-$r.frames) -gt 1) { continue }
        $r.gfxMs=[double]$Matches[2]; $r.computeMs=[double]$Matches[3]; $r.marksMissed=[double]$Matches[4]
        $r.gapMs=Get-Token $s 'between lists ([\d.]+) \('
        $r.gapMaxMs=Get-Token $s 'between lists [\d.]+ \([\d.]+, ([\d.]+)\)'
        $r.notSentMs=Get-Token $s 'between lists: a submission not yet sent ([\d.]+) '
        $r.notSentMaxMs=Get-Token $s 'between lists: a submission not yet sent [\d.]+ \([\d.]+, ([\d.]+)\)'
        $r.copyGapMaxMs=Get-Token $s 'between lists: a submission sent and not begun, behind a wait for the copy queue [\d.]+ \([\d.]+, ([\d.]+)\)'
        $r.fsrMs=Get-Token $s 'layer: FSR upscaling ([\d.]+) '
        $r.rtBuildMs=Get-Token $s 'layer: ray-tracing structure builds ([\d.]+) '
        $r.shadow191eMs=Get-Token $s 'compute 191ecaed66eea3b1 ([\d.]+) '
        $r.position6d7fMs=Get-Token $s 'compute 6d7fe7745ab9c6d8 ([\d.]+) '
        $r.compute39f0Ms=Get-Token $s 'compute 39f0e9aeb156a61c ([\d.]+) '
        $r.compute2dc3Ms=Get-Token $s 'compute 2dc364df5d3278b8 ([\d.]+) '
        $r.pixel6318Ms=Get-Token $s '(?:; |frame: )pixel 6318f669e4f17d65 ([\d.]+)(?:;|$)'
    } elseif ($r -and $s -match "the title's frame in the layer .*?over (\d+) frames:.*?ExecuteCommandLists ([\d.]+) \([\d.]+, ([\d.]+)\)") {
        if ([math]::Abs([int]$Matches[1]-$r.frames) -le 1) {
            $r.executeListsMs=[double]$Matches[2]
            $r.executeListsMaxMs=[double]$Matches[3]
        }
    } elseif ($r -and $s -match 'the time submissions stood sent and not begun.*?over (\d+) frames.*?behind a wait for the copy queue ([\d.]+) ms in') {
        if ([math]::Abs([int]$Matches[1]-$r.frames) -le 1) { $r.copyGapMs=[double]$Matches[2] }
    }
}
if (!$all.Count) { Write-Warning 'No qualifying gameplay yet.'; return }
$audited=0
$bad=0
foreach ($entry in $all) {
    if ($null -ne $entry.gfxWorkMs -and $null -ne $entry.gfxMs) {
        $entry.gfxDeltaMs=[math]::Round($entry.gfxWorkMs-$entry.gfxMs,4)
        $audited++
        if ([math]::Abs($entry.gfxDeltaMs) -gt 0.006) { $bad++ }
    }
}
if ($audited) {
    Write-Host "Opt40 graphics groups: $audited / $($all.Count) windows, $bad outside rounding tolerance."
    if ($bad) { Write-Warning 'Check graphics totals against raw logs.' }
} elseif ($all | Where-Object { $null -ne $_.gfxMs } | Select-Object -First 1) {
    Write-Warning 'No full graphics grouping in this recording. Check the build and log.'
}
$all | Export-Csv -LiteralPath $Output -Encoding UTF8 -NoTypeInformation
$frames=($all | Measure-Object frames -Sum).Sum
$seconds=($all | Measure-Object estSeconds -Sum).Sum
$avg=[math]::Round($frames/$seconds,2)
$stalls=@($all | Where-Object maxMs -ge 100).Count
Write-Host "FPS $avg over $([math]::Round($seconds)) s, $stalls of $($all.Count) windows with 100+ ms gaps."
Write-Host "Joined windows: $Output"
