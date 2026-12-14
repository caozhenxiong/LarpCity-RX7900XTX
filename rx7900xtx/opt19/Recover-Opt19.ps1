# Rebuild reports from a stopped run in a new folder. Original files are read-only inputs.
param(
    [ValidateSet('Opt19', 'Opt19-Light', 'Opt19-Trace', 'Opt19-Serial', 'Opt19-Serial-Light', 'Opt19-Serial-Trace', 'Opt19-Rgp')][string]$Mode = 'Opt19',
    [ValidatePattern('^\d{8}-\d{6}-\d{3}$')][string]$ArchiveStamp
)

$ErrorActionPreference = 'Stop'
if (Get-Process -Name larp,larp-base -ErrorAction SilentlyContinue) {
    throw 'Close the game before recovering its trace.'
}

$logs = Join-Path $PSScriptRoot 'logs'
$checks = Join-Path $PSScriptRoot 'checks'
$name = "play-$Mode"
if ($ArchiveStamp) { $name += "-$ArchiveStamp" }
$source = Join-Path $logs $name
if (!(Test-Path -LiteralPath "$source.log" -PathType Leaf)) { throw "Trace missing: $source.log" }
$stdout = [IO.File]::ReadAllText("$source.log")
$stderr = ''
if (Test-Path -LiteralPath "$source.log.err" -PathType Leaf) {
    $stderr = [IO.File]::ReadAllText("$source.log.err")
}

$merged = $stdout
if ($stderr -and !$stdout.EndsWith($stderr, [StringComparison]::Ordinal)) {
    if (!$stdout) { $merged = $stderr }
    else {
        # Do not duplicate a stderr tail that the original launcher partly appended.
        $anchor = $stderr.Substring(0, [Math]::Min(128, $stderr.Length))
        $at = $stdout.LastIndexOf($anchor, [StringComparison]::Ordinal)
        $part = if ($at -ge 0) { $stdout.Substring($at) } else { '' }
        if ($part -and $stderr.StartsWith($part, [StringComparison]::Ordinal)) {
            $merged = $stdout + $stderr.Substring($part.Length)
        } else { $merged = $stdout + "`r`n" + $stderr }
    }
}
if (!$merged.Trim()) { throw 'The stopped run has no log content to recover.' }

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
$recovered = Join-Path $logs "recovered-$stamp"
New-Item -Path $recovered -ItemType Directory | Out-Null
$output = Join-Path $recovered "play-$Mode"
[IO.File]::WriteAllText("$output.log", $merged, [Text.UTF8Encoding]::new($false))
if (Test-Path -LiteralPath "$source.csv" -PathType Leaf) {
    Copy-Item -LiteralPath "$source.csv" -Destination "$output.csv"
}

& (Join-Path $checks 'Join-Opt19Trace.ps1') -LogFile "$output.log"
if ($Mode -in 'Opt19', 'Opt19-Serial', 'Opt19-Rgp') {
    try { & (Join-Path $checks 'Export-Opt19Gpu.ps1') -Stem $output }
    catch { Write-Warning "GPU summary failed. Raw log kept. $($_.Exception.Message)" }
    try { & (Join-Path $checks 'Export-Opt19Render.ps1') -Stem $output }
    catch { Write-Warning "Render summary failed. Raw log kept. $($_.Exception.Message)" }
}
if ($Mode -ne 'Opt19-Rgp' -and !$Mode.EndsWith('-Trace') -and (Test-Path -LiteralPath "$output.windows.csv" -PathType Leaf)) {
    & (Join-Path $checks 'Compare-Opt19.ps1') -Reference (Join-Path $checks 'reference-Opt16') -Stem $output -Output "$output.compare.csv"
    & (Join-Path $checks 'Compare-Opt19.ps1') -Reference (Join-Path $checks 'reference-Opt13') -Stem $output -Output "$output.vs13.csv"
    & (Join-Path $checks 'Compare-Opt19.ps1') -Reference (Join-Path $checks 'reference-Opt10') -Stem $output -Output "$output.vs10.csv"
    & (Join-Path $checks 'Compare-Opt19.ps1') -Reference (Join-Path $checks 'reference-Opt06') -Stem $output -Output "$output.vs06.csv"
    & (Join-Path $checks 'Compare-Opt19.ps1') -Reference (Join-Path $checks 'reference-Opt07') -Stem $output -Output "$output.vs07.csv"
}
Write-Host "Recovered trace: $recovered"
