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
    $edition = if (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'report73.py')) { 'Opt73' } elseif (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'report70.py')) { 'Opt70' } elseif (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'report69.py')) { 'Opt69' } elseif (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'report67.py')) { 'Opt67' } elseif (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'report60.py')) { 'Opt60' } else { 'Opt56' }
    $latest = Get-ChildItem -LiteralPath $logs -Filter "play-$edition*.log" -File |
        Where-Object { $_.Name -notmatch '-recovered-' } | Sort-Object LastWriteTime -Descending | Select-Object -First 1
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
$diag = $meta.probe71 -eq '1' -or $meta.probe70 -eq '1' -or ($meta.amd70 -and $meta.amd70 -ne 'Off') -or $meta.experiment68 -or $meta.gpu69 -eq '1' -or $meta.diagnose -eq '1' -or $meta.rgp -eq 'True'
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
$py = Get-Command -Name python.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if ($py) {
    & $py.Source -I -B -X utf8 (Join-Path $PSScriptRoot 'Analyze-Opt56.py') --stem $Stem
    if ($LASTEXITCODE) { throw 'Opt56 analysis failed. Check the original trace.' }
} else {
    Write-Warning 'Python unavailable. Raw logs and Opt55-compatible CSV files retained.'
}
if ($Recover -or $diag -or $sampled -or $meta.exit_code -ne '0') { Write-Host 'Diagnostic, interrupted or recovered session. No benchmark score.'; return }
$effective = Select-String -LiteralPath "$Stem.log" -Pattern 'Opt56 policy report=\d+ profile=(Base|Retain) diagnose=0 capture=0 retain=([01])' | Select-Object -First 1
if (!$effective -or $effective.Matches[0].Groups[1].Value -ne $meta.profile -or
    [int]$effective.Matches[0].Groups[2].Value -ne [int]($meta.profile -eq 'retain')) {
    Write-Warning 'Unverified Opt56 profile. No benchmark score.'; return
}
if (!$policy -or $policy.enabled -ne $meta.opt55 -or $policy.supported -ne 'true' -or
    $baseMask -ne $meta.opt47 -or $policy.cache_mb -ne $meta.cache_mib -or $policy.diagnostic -ne 'false') {
    Write-Warning 'Missing or different effective device policy. Benchmark omitted.'; return
}
if ($meta.edition -in '67','69','70','73' -and (Select-String -LiteralPath "$Stem.log" -Pattern '0x8007000E|os error 1455|0x800705af|did not finish suspending|Opt61 lifecycle phase=timeout|\sERROR\s' -Quiet)) {
    Write-Warning 'Session errors or incomplete shutdown. See Opt67 report. No benchmark score.'; return
}
if ($meta.edition -in '67','69','70','73') {
    $conflicts = @(Select-String -LiteralPath "$Stem.log" -Pattern '\bOpt67 reads ')
    if ($conflicts.Count -ne 1 -or $conflicts[0].Line -notmatch '\bOpt67 reads stale=0 overlap=0\b') {
        Write-Warning 'Missing final read counters or conflicting ownership. Diagnostic results only.'; return
    }
    if ($meta.drain61 -eq '1') {
        $finish = @(Select-String -LiteralPath "$Stem.log" -Pattern '\bOpt61 lifecycle phase=finish\b')
        if ($finish.Count -ne 1 -or $finish[0].Line -notmatch '\bdrained=1\b' -or
            $finish[0].Line -notmatch '\btarget_valid=1\b' -or $finish[0].Line -notmatch '\bcallback_done=1\b' -or
            $finish[0].Line -notmatch '\bdeadline=0\b' -or $finish[0].Line -notmatch '\breason=target_met\b') {
            Write-Warning 'Opt61 incomplete or unknown. Diagnostic results only.'; return
        }
    }
}
if ($meta.edition -in '60','67','69','70','73') {
    foreach ($key in @('prepare','mirror')) {
        $requested = if ($key -eq 'prepare') { $meta.mip59 } else { $meta.mirror59 }
        $policy60 = Select-String -LiteralPath "$Stem.log" -Pattern "\bOpt59 $key report=\d+ enabled=([01])\b"
        if (!$policy60 -or @($policy60 | Where-Object { $_.Matches[0].Groups[1].Value -ne $requested }).Count) {
            Write-Warning "Unverified Opt59 $key state. No benchmark score."; return
        }
    }
}
if ($meta.edition -eq '73') {
    $enabled = @(Select-String -LiteralPath "$Stem.log" -Pattern '\bOpt73 policy ')
    if ($enabled.Count -ne 1 -or $enabled[0].Line -notmatch '\bprobe71=0\b' -or
        $enabled[0].Line -notmatch "\bshader72=$($meta.shader72)\b" -or
        $enabled[0].Line -notmatch "\bbindings73=$($meta.bindings73)\b" -or
        ($meta.shader72 -eq '1' -and !(Select-String -LiteralPath "$Stem.log" -Quiet -Pattern '\bOpt72 active hash=919bafe017d59512 metadata=preserved\b'))) {
        Write-Warning 'Unverified Opt73 controls or unused Opt72 candidate. No benchmark score.'
        return
    }
}
if (!(Test-Path -LiteralPath "$Stem.windows.csv")) { throw 'No frame windows.' }
& (Join-Path $PSScriptRoot 'Compare-Opt56.ps1') -Reference (Join-Path $PSScriptRoot 'reference-Opt55') -Stem $Stem -Output "$Stem.compare.csv"
