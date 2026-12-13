# Post-process the light trace after exit. Keep the unfiltered 5s windows intact.
param([Parameter(Mandatory=$true)][string]$Stem,
      [Parameter(Mandatory=$true)][string]$Reference,
      [Parameter(Mandatory=$true)][string]$Output)
$ErrorActionPreference = 'Stop'
function Get-WindowSample([string]$Prefix) {
    $rows = @(Import-Csv -LiteralPath "$Prefix.windows.csv")
    $map = @(
        foreach ($line in [IO.File]::ReadLines("$Prefix.log")) {
            if ($line.Contains('the world map is open') -and $line -match '(\d{4}-\d{2}-\d{2}T[\d:.]+Z)') {
                [DateTimeOffset]::Parse($Matches[1])
            }
        }
    )
    foreach ($row in $rows) {
        if ([int]$row.draws -lt 5000 -or [double]$row.estSeconds -le 0) { continue }
        $end = [DateTimeOffset]::Parse($row.endUTC)
        $start = $end.AddSeconds(-[double]$row.estSeconds)
        $opening = $false
        foreach ($t in $map) { if ($t -gt $start -and $t -le $end) { $opening=$true } }
        $row | Add-Member -NotePropertyName MapOpening -NotePropertyValue $opening -PassThru
    }
}
function Get-TraceStats([object[]]$Rows) {
    if (!$Rows.Count) { return }
    $frames = ($Rows | Measure-Object -Property frames -Sum).Sum
    $seconds = ($Rows | Measure-Object -Property estSeconds -Sum).Sum
    [pscustomobject]@{
        fps = $frames / $seconds
        samples = $Rows.Count
        stalls = @($Rows | Where-Object { [double]$_.maxMs -ge 100 }).Count
        above30 = @($Rows | Where-Object { [double]$_.fps -ge 30 }).Count
        longest = [double](($Rows | Measure-Object -Property maxMs -Maximum).Maximum)
    }
}
$old = @(Get-WindowSample $Reference)
$new = @(Get-WindowSample $Stem)
$stats = @(
    foreach ($segment in 'all', 'exclude_map_open', 'heavy_9000', 'heavy_no_100ms') {
        $filter = {
            if ($segment -eq 'all') { return $true }
            if ($_.MapOpening) { return $false }
            if ($segment -eq 'exclude_map_open') { return $true }
            if ([int]$_.draws -lt 9000) { return $false }
            return ($segment -eq 'heavy_9000' -or [double]$_.maxMs -lt 100)
        }
        $a = Get-TraceStats @($old | Where-Object $filter)
        $b = Get-TraceStats @($new | Where-Object $filter)
        if (!$a -or !$b) { continue }
        [pscustomobject]@{
            segment = $segment
            Opt02 = [math]::Round($a.fps,2)
            Opt03 = [math]::Round($b.fps,2)
            delta = [math]::Round($b.fps-$a.fps,2)
            windows02 = $a.samples
            windows03 = $b.samples
            windowsAt30_02 = $a.above30
            windowsAt30_03 = $b.above30
            windows100ms_02 = $a.stalls
            windows100ms_03 = $b.stalls
            maxMs02 = $a.longest
            maxMs03 = $b.longest
        }
    }
)
if ($stats.Count) {
    $stats | Export-Csv -LiteralPath $Output -Encoding UTF8 -NoTypeInformation
    $stats | Format-Table segment,Opt02,Opt03,delta,windows02,windows03 -AutoSize | Out-Host
    Write-Host "Light trace comparison: $Output"
}
