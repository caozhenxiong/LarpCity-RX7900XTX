# Synthetic harness. Optional replay consumes existing logs. No AMD process or game.
param([string]$ReplayStem)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\opt69\Capture-Opt68.ps1')

foreach ($name in 'Timeline','Counters','Instructions') {
    $value = Get-Rgp68Options $name
    if (!$value.Contains('--rgp-sqtt-buffer-size low') -or
        $value.Contains('--rgp-instruction-tracing') -ne ($name -eq 'Instructions') -or
        $value.Contains('--rgp-counter-collection') -ne ($name -eq 'Counters')) { throw 'mixed AMD controls' }
}

$panel = @{ Tick=0; Margin=$null; Guard=''; Guarded=$true; Failed=$false; Report=0; Skipped=0
            Route=New-Rgp68Route; Profile='Timeline'; ExitRecorded=$false; Stopped=$false }
$frequency = [Diagnostics.Stopwatch]::Frequency
$moment = 0
foreach ($case in '0,low_commit','4500,need_two_samples','4096,ready','5000,ready','4100,falling_commit',
                 ',missing_commit','8000,need_two_samples','ABC,missing_commit','8192,need_two_samples','8192,ready') {
    $margin,$expect = $case.Split(',')
    $moment += $frequency
    Update-Rgp68Margin $panel (',,,,,,,,' + $margin + ',0') $moment
    if ($panel.Guard -ne $expect) { throw "guard mismatch $case $($panel.Guard)" }
}
Update-Rgp68Margin $panel ',,,,,,,,8192,0' ($moment + 3*$frequency)
if ($panel.Guard -ne 'need_two_samples') { throw 'accepted stale sample' }

$base = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$writer = [IO.StringWriter]::new()
try {
    $panel.Capture = "$base.rgp"
    $panel.Process = @{HasExited=$false; StandardInput=$writer; ExitCode=-1073741819}
    if ($ReplayStem) {
        $rows = @([IO.File]::ReadLines("$ReplayStem.log") | Where-Object { $_ -match 'Opt(67 sizes|66 sampling|60 sampling) report=(47|48) ' })
        if ($rows.Count -ne 6) { throw 'Need the six matching Opt69 reference events.' }
        $samples = @([IO.File]::ReadLines("$ReplayStem.csv") | Where-Object { $_ -match 'T16:28:4[34]\.' })
        if ($samples.Count -ne 2) { throw 'Missing Opt69 trigger samples' }
        [IO.File]::WriteAllLines("$base.log",[string[]]$rows)
        function Test-Rgp68Target { return $true }
        Update-Rgp68Margin $panel $samples[0]
        Invoke-Rgp68Sample $panel "$base.log" 42 $samples[1]
        if ($panel.Report -or $panel.Skipped -ne 1 -or $writer.ToString() -or $panel.Guard -ne 'low_commit') {
            throw 'Opt69 low margin reached capture'
        }
        $panel.Route = New-Rgp68Route
        $panel.Tick = [Diagnostics.Stopwatch]::GetTimestamp() - $frequency
        $panel.Margin = 5000
        Invoke-Rgp68Sample $panel "$base.log" 42 ',,,,,,,,4950,0'
        if ($panel.Report -ne 48 -or $writer.ToString().Trim() -ne 'c') { throw 'safe synthetic trigger rejected' }
        Write-Host 'Opt69 report 48 skipped at 569 MiB, synthetic healthy control requested once.'
    }
    [IO.File]::WriteAllText("$base.rgp.txt",'80%  511.9 / 639.4 MB')
    $panel.Report = 48
    $panel.Process.HasExited = $true
    Invoke-Rgp68Sample $panel "$base.log" 42
    $log = [IO.File]::ReadAllText("$base.rgp.trigger.txt")
    if (!$panel.Failed -or !$panel.ExitRecorded -or $log -notmatch 'stage=transfer .*hex=0xC0000005 percent=80') {
        throw "Post-trigger termination missing. $log"
    }
} finally {
    $writer.Dispose()
    foreach ($path in "$base.log","$base.rgp.trigger.txt","$base.rgp.txt") {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
}
Write-Host 'Opt70 offline AMD capture checks passed.'
