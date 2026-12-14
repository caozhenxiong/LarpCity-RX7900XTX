# Match the approved compute programs to the ranked GPU timing subset.
# Prewarming may select shaders which never actually appear during sampling.
param(
    [Parameter(Mandatory)][string]$Stem,
    [string]$Selection = (Join-Path $PSScriptRoot 'validation\selection47.csv')
)
$ErrorActionPreference = 'Stop'
if (!(Test-Path -LiteralPath $Selection -PathType Leaf)) {
    Write-Warning 'Opt47 shader baseline unavailable. Skipping shader coverage.'
    return
}
$selectionRows = @(Import-Csv -LiteralPath $Selection)
if (!$selectionRows.Count) { return }
$status = @{}
if (Test-Path -LiteralPath "$Stem.log" -PathType Leaf) {
    foreach ($line in [IO.File]::ReadLines("$Stem.log")) {
        if ($line -match '\bOpt47 (active|original retained) hash=([a-f0-9]{16})\b') {
            $key = $Matches[2]
            $action = $Matches[1]
            if ($status.ContainsKey($key) -and $status[$key] -ne $action) { $action = 'mixed' }
            $status[$key] = $action
        }
    }
}
$frames = 0
$discarded = 0
$timing = @{}
if (Test-Path -LiteralPath "$Stem.gpu.csv" -PathType Leaf) {
    $groups = Import-Csv -LiteralPath "$Stem.gpu.csv" | Group-Object window
    foreach ($group in $groups) {
        $rows = $group.Group
        $first = $rows[0]
        if ($first.transition -ne 'false' -or $first.heavy -ne '1') { continue }
        $n = [int]$first.frames
        $invalid = $rows | Where-Object {
            $_.transition -ne 'false' -or $_.heavy -ne '1' -or [int]$_.frames -ne $n -or
            $_.missedMarksAllQueues -ne '0' -or $_.allocationFailures -ne '0' -or $_.lostIntervals -ne '0'
        }
        if ($invalid -or $n -lt 1) { $discarded++; continue }
        $frames += $n
        foreach ($row in $rows) {
            if ($row.stage -ne 'compute') { continue }
            $key = $row.shader
            if (!$timing.ContainsKey($key)) {
                $timing[$key] = [pscustomobject]@{ ms = 0.0; stretches = 0 }
            }
            $timing[$key].ms += $n * [double]::Parse($row.msPerFrame, [Globalization.CultureInfo]::InvariantCulture)
            $timing[$key].stretches += [int]$row.stretches
        }
    }
}
$result = foreach ($ref in $selectionRows) {
    $key = $ref.shader
    $seen = $timing[$key]
    [pscustomobject]@{
        shader = $key
        selection = $(if ($status.ContainsKey($key)) { $status[$key] } else { 'unconfirmed' })
        ranked = [bool]$seen
        heavyFrames = $frames
        skippedHeavyWindows = $discarded
        rankedStretches = $(if ($seen) { $seen.stretches })
        rankedMsPerFrame = $(if ($seen) { [Math]::Round($seen.ms / $frames, 7) })
        opt40HeavyFrames = $ref.heavy_frames
        opt40RankedMsPerFrame = $ref.ranked_ms_per_frame
    }
}
$result | Export-Csv -LiteralPath "$Stem.shader47.csv" -Encoding UTF8 -NoTypeInformation
$confirmed = @($result | Where-Object { $_.ranked -and $_.selection -eq 'active' }).Count
Write-Host "Opt47 shaders selected and ranked in GPU sample $confirmed/$($selectionRows.Count), heavy frames $frames."
