# Offline only: synthetic log fragments, a StringWriter instead of the AMD
# process and an optional historical Opt67 replay. No profiler or game starts.
param([string]$ReplayLog)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'Capture-Opt68.ps1')

function New-Rgp68Fixture {
    param([int]$Id, [int]$Valid, [string]$Band = 'high', [string]$Rate = '3000.000')
    @(
        "Opt67 sizes report=$Id frames=130 epoch=1 render=2560x1440 output=3840x2160 preset=quality target=1 success=130 failed=0 skipped=0 covered=130 missing=0 duplicate=0 mixed=0 switched=0 transition=0 source=fsr_record presents=130"
        "Opt66 sampling report=$Id window=0 epoch=1 render=2560x1440 output=3840x2160 preset=quality target=1 aligned=1 step=idle band=$Band heavy=1"
        "Opt60 sampling report=$Id step=idle window=0 valid=$Valid frames=130 draws=9000 requests_s=$Rate band=$Band"
        ''
    ) -join [Environment]::NewLine
}

$a = New-Rgp68Fixture 37 29
$b = New-Rgp68Fixture 38 30
$c = New-Rgp68Fixture 39 31
$wrong = @(
    $b.Replace('success=130','success=129')
    $b.Replace('transition=0','transition=1')
    $b.Replace('aligned=1','aligned=0')
    $b.Replace('mixed=0','mixed=1')
    $b.Replace('source=fsr_record','source=context')
    $b.Replace('render=2560x1440','render=1920x1080')
    $b.Replace('epoch=1','epoch=2')
    $b.Replace('valid=30','valid=31')
    $b.Replace('draws=9000','draws=8999')
    $b.Replace('draws=9000','draws=9000 draws=1')
    $b.Replace('requests_s=3000.000','requests_s=2999.999')
    $b.Replace('requests_s=3000.000','requests_s=NaN')
    $b.Replace('band=high','band=low')
    $b.Replace('report=38','report=39')
    $b.Replace('Opt67 sizes','missing')
    $b.Replace('Opt66 sampling','missing')
    $b.Replace('Opt60 sampling','missing')
    (($b.Split([char]10))[0] + [char]10 + $b)
)
foreach ($bad in $wrong) {
    if (Read-Rgp68Selection (New-Rgp68Route) ($a+$bad)) { throw "Rejected window triggered: $bad" }
}
if (Read-Rgp68Selection (New-Rgp68Route) ((New-Rgp68Fixture 36 28)+$a)) { throw 'Early high trigger' }
if (Read-Rgp68Selection (New-Rgp68Route) ($a+$b+$c.Replace('heavy=1','heavy=0'))) { throw 'Stale backlog trigger' }
$low = (New-Rgp68Fixture 13 5 low 1499.999) + (New-Rgp68Fixture 14 6 low 1499.999)
if ((Read-Rgp68Selection (New-Rgp68Route Low) $low) -notmatch '^report=14 ') { throw 'Expected low trigger' }
if (Read-Rgp68Selection (New-Rgp68Route Low) $low.Replace('1499.999','1500.000')) { throw 'Middle band counted as low' }
$chunks = New-Rgp68Route
if (Read-Rgp68Selection $chunks ($a+$b.Substring(0,$b.Length-1))) { throw 'Partial line caused trigger' }
if ((Read-Rgp68Selection $chunks ([char]10)) -notmatch '^report=38 ') { throw 'Partial line lost' }

# Exercise the incremental read, PID gate, fail-open path and one-shot command.
$base = Join-Path ([IO.Path]::GetTempPath()) ('test-opt68-' + [guid]::NewGuid().ToString('N'))
$writer = [IO.StringWriter]::new()
try {
    $missing = Start-Rgp68 -Cli "$base.absent" -Capture "$base.rgp" 3>$null
    if ($missing) {
        throw 'Missing CLI unexpectedly started'
    }
    if ([IO.File]::ReadAllText("$base.rgp.trigger.txt") -notmatch 'result status=unavailable') {
        throw 'Missing CLI not recorded'
    }
    $panel = @{
        Route = New-Rgp68Route; Process = @{ HasExited = $false; StandardInput = $writer }
        Stopped = $false; Fixed = 0; Failed = $false; Report = 0; Warned = $false; Capture = "$base.mock"
    }
    [IO.File]::WriteAllText("$base.log", $a+$b)
    & {
        function Test-Rgp68Target { param($GamePid) return $GamePid -eq 42 }
        Invoke-Rgp68Sample $panel "$base.log" 42 6>$null
        [IO.File]::AppendAllText("$base.log", $c)
        Invoke-Rgp68Sample $panel "$base.log" 42 6>$null
    }
    if ($panel.Report -ne 38 -or $writer.ToString() -ne ('c'+[Environment]::NewLine)) { throw 'Expected one request' }
    $panel.Report = 0
    $panel.Route = New-Rgp68Route
    Invoke-Rgp68Sample $panel "$base.log" 0 3>$null
    if (!$panel.Failed -or $panel.Report -or $writer.ToString() -ne ('c'+[Environment]::NewLine)) { throw 'Missing PID triggered' }
} finally {
    $writer.Dispose()
    foreach ($f in "$base.log","$base.rgp.trigger.txt","$base.mock.trigger.txt") {
        if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f }
    }
}

if ($ReplayLog) {
    foreach ($band in 'High','Low') {
        $route = New-Rgp68Route $band
        $expect = if ($band -eq 'High') { 42 } else { 14 }
        $found = $null
        foreach ($line in [IO.File]::ReadLines((Resolve-Path -LiteralPath $ReplayLog).Path)) {
            if ($line -notmatch 'Opt(67 sizes|66 sampling|60 sampling)') { continue }
            $found = Read-Rgp68Selection $route ($line+[char]10)
            if ($found) { break }
        }
        if (!$found -or $route.Last -ne $expect) { throw "Unexpected $band replay: $found" }
        Write-Host "Opt67 offline replay $band $found"
    }
}
Write-Host 'Opt68 offline trigger tests passed. No game or profiling process started.'
