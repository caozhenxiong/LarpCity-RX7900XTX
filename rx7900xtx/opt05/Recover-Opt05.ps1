# Rebuild reports from a stopped run in a new folder. Original files are read-only inputs.
param(
    [ValidateSet('Opt05', 'Opt05-Light', 'Opt05-Trace')][string]$Mode = 'Opt05',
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

& (Join-Path $checks 'Join-Opt05Trace.ps1') -LogFile "$output.log"
if ($Mode -eq 'Opt05') {
    try { & (Join-Path $checks 'Export-Opt05Gpu.ps1') -Stem $output }
    catch { Write-Warning "GPU summary failed. Raw log kept. $($_.Exception.Message)" }
}
if ($Mode -ne 'Opt05-Trace' -and (Test-Path -LiteralPath "$output.windows.csv" -PathType Leaf)) {
    & (Join-Path $checks 'Compare-Opt05.ps1') -Reference (Join-Path $checks 'reference-Opt04') -Stem $output -Output "$output.compare.csv"
}
Write-Host "Recovered trace: $recovered"
