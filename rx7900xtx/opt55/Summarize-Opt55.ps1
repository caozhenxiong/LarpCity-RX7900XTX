# Opt47 trace compatibility plus real cache deltas, CPU/texture work and the
# Opt54 joint table. Diagnostic and interrupted captures never enter scoring.
[CmdletBinding(DefaultParameterSetName='Trace')]
param(
    [Parameter(Mandatory,ParameterSetName='Trace')][string]$Stem,
    [Parameter(Mandatory,ParameterSetName='Recover')][switch]$Recover
)
$ErrorActionPreference = 'Stop'
if ($Recover) {
    if (Get-Process -Name larp,larp-base -ErrorAction SilentlyContinue) { throw 'Stop the title before recovery.' }
    $logs = Join-Path (Split-Path -Parent $PSScriptRoot) 'logs'
    $latest = Get-ChildItem -LiteralPath $logs -Filter 'play-Opt55*.log' -File | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (!$latest) { throw 'No session log.' }
    $source = $latest.FullName -replace '\.log$',''
    $Stem = "$source-recovered-$(Get-Date -Format yyyyMMdd-HHmmss-fff)"
    foreach ($suffix in '.log','.csv','.run.txt') {
        if (Test-Path -LiteralPath "$source$suffix") { Copy-Item -LiteralPath "$source$suffix" -Destination "$Stem$suffix" }
    }
    if ((Test-Path -LiteralPath "$source.log.err") -and !(Select-String -LiteralPath "$Stem.log" -SimpleMatch 'present_us [' -Quiet)) {
        Add-Content -LiteralPath "$Stem.log" -Value ([IO.File]::ReadAllText("$source.log.err")) -Encoding UTF8
    }
}
$meta = Get-Content -LiteralPath "$Stem.run.txt" -Raw | ConvertFrom-StringData
$diag = $meta.diagnose -eq '1' -or $meta.rgp -eq 'True'
$events = [Collections.Generic.List[object]]::new()
$columns = [Collections.Generic.List[string]]::new()
$old = $null
$report = 0
$policy = $null
$baseMask = $null
$sampled = $false
foreach ($line in [IO.File]::ReadLines("$Stem.log")) {
    $line = $line -replace '\x1b\[[0-9;]*m', ''
    if ($line -match '\bOpt47 policy requested=\d+ supported=true enabled=(\d+)') { $baseMask=$Matches[1] }
    if ($line.Contains('GPU sample begin')) { $sampled = $true }
    if ($line -notmatch '^(\S+Z)\s+.*\bOpt(52|53|55) ([a-z_]+) (.*)$') { continue }
    $r = [ordered]@{utc=$Matches[1]; module=$Matches[2]; event=$Matches[3]}
    if ($r.event -in 'joint','fixed','active','original') { continue }
    foreach ($v in [regex]::Matches($Matches[4],'\b([a-z][a-z_0-9]*)=([a-zA-Z0-9_.-]+)')) {
        $r[$v.Groups[1].Value] = $v.Groups[2].Value
    }
    if ($r.event -eq 'policy') { $policy = $r }
    if ($r.event -in 'cache','cache_missed') { $report = $r.report }
    if ($r.event -in 'allocation','pages','textures','prepare','timing','prefix','vertex','upload_api') { $r.report = $report }
    if ($r.event -eq 'cache') {
        if ($old) {
            $r.span_reports = [int]$r.report - [int]$old.report
            foreach ($k in 'asked','live','kept','hit_bytes','evicted') {
                $r["delta_$k"] = [long]$r[$k] - [long]$old[$k]
            }
            if ($r.delta_asked -gt 0) { $r.kept_pct = [math]::Round(100.0 * $r.delta_kept / $r.delta_asked, 3) }
        }
        $old = $r
    }
    foreach ($key in $r.Keys) { if (!$columns.Contains($key)) { $columns.Add($key) } }
    $events.Add([pscustomobject]$r)
}
if ($events.Count) { $events | Select-Object -Property ($columns.ToArray()) | Export-Csv -NoTypeInformation -Encoding UTF8 -LiteralPath "$Stem.opt55.csv" }
function Invoke-Report([string]$Name, [hashtable]$Arguments) {
    try { & (Join-Path $PSScriptRoot "$Name.ps1") @Arguments }
    catch { Write-Warning "$Name failed. $($_.Exception.Message)" }
}
Invoke-Report 'Join-Opt40Trace' @{LogFile="$Stem.log"}
if ($diag -or $sampled) {
    Invoke-Report 'Measure-Opt55Shaders' @{Stem=$Stem}
}
# The same reader exports queue, streaming and hitch records even without timestamps.
Invoke-Report 'Export-Opt40Gpu' @{Stem=$Stem; ReferenceGpu=(Join-Path $PSScriptRoot 'reference-Opt47.gpu.csv')}
foreach ($module in 'Export-Opt40Render','Export-Opt40Architecture','Export-Opt47') { Invoke-Report $module @{Stem=$Stem} }
Invoke-Report 'Export-Opt40Plan' @{Stem=$Stem;Analysis='1'}
if ($Recover -or $diag -or $sampled) { Write-Host 'Diagnostic or recovered session. No benchmark score.'; return }
if (!$policy -or $policy.enabled -ne $meta.opt55 -or $policy.supported -ne 'true' -or
    $baseMask -ne $meta.opt47 -or $policy.cache_mb -ne $meta.cache_mib -or $policy.diagnostic -ne 'false') {
    Write-Warning 'Missing or different effective device policy. Benchmark omitted.'; return
}
if (!(Test-Path -LiteralPath "$Stem.windows.csv")) { throw 'No frame windows.' }
& (Join-Path $PSScriptRoot 'Compare-Opt55.ps1') -Reference (Join-Path $PSScriptRoot 'reference-Opt47') -Stem $Stem -Output "$Stem.compare.csv"
# Match a pair only when it differs in cache ceiling alone.
if ($meta.case -notin 'Default','Cache512','Cache1024','Cache2048') { return }
$peer = Join-Path (Split-Path -Parent $Stem) $(if ($meta.case -eq 'Default') {'play-Opt55-Cache512'} else {'play-Opt55'})
if ((Test-Path -LiteralPath "$peer.run.txt") -and (Test-Path -LiteralPath "$peer.compare.csv")) {
    $prior = Get-Content -LiteralPath "$peer.run.txt" -Raw | ConvertFrom-StringData
    foreach ($k in 'build','settings','opt47','opt55','diagnose','rgp','frame_rate','stream_budget','workers') {
        if (!$meta[$k] -or $prior[$k] -ne $meta[$k]) { Write-Warning "Settings differ ($k). Skipping cache comparison."; return }
    }
    if ($prior.cache_mib -ne $meta.cache_mib -and ([int]$meta.opt55 -band 2)) {
        Write-Host "Real cache ceilings: $($prior.cache_mib) -> $($meta.cache_mib) MiB. Match save and route before interpreting."
        & (Join-Path $PSScriptRoot 'Compare-Opt55.ps1') -Reference $peer -Stem $Stem -Output "$Stem.pair.csv"
    }
}
