# Standalone Opt55. Scoring never starts timestamp capture.
param(
    [switch]$CheckOnly, [switch]$Intro, [switch]$Diagnose, [switch]$Rgp,
    [switch]$WarmOnly,
    [ValidateSet('Default','Cache512','Cache1024','Cache2048','NoPages','NoHelper','NoPrepare','NoPrefix','NoOverlap','NoHot','NoRDNA','Timeline','NoTimeline','Baseline')][string]$Case='Default'
)
$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess) { throw 'Start in 64-bit Windows PowerShell.' }
if (($CheckOnly -and $WarmOnly) -or ($Rgp -and ($Diagnose -or $WarmOnly))) { throw 'Choose only one check, warmup or capture mode.' }
if (($Diagnose -or $Rgp) -and $Case -ne 'Default') { throw 'Keep diagnostics separate from comparisons.' }
$here = $PSScriptRoot
$bin = Join-Path $here 'bin'
$stableBin = Join-Path (Split-Path -Parent $here) 'Larp-v1.3.1-amd\bin'
$exe = Join-Path $bin 'larp-base.exe'
$data = Join-Path $here 'data'
$cache = Join-Path $here 'cache'
$logs = Join-Path $here 'logs'
$checks = Join-Path $here 'checks'
$shaders = Join-Path $bin 'shader-replace'
$mode = 'Opt55'
if ($Case -ne 'Default') { $mode += "-$Case" }
if ($Diagnose) { $mode += '-Diagnose' }
if ($Rgp) { $mode += '-Rgp' }
$cardTimes = 'opt55'
$workers = '5'
$stem = "play-$mode"
$log = Join-Path $logs "$stem.log"
$stderr = "$log.err"
$metrics = Join-Path $logs "$stem.csv"

# The build manifest contains bin-relative paths and SHA-256 values.
$seen = @{}
$binPrefix = $bin + [IO.Path]::DirectorySeparatorChar
foreach ($entry in Import-Csv -LiteralPath (Join-Path $checks 'manifest.csv')) {
    if (!$entry.Path -or [IO.Path]::IsPathRooted($entry.Path) -or $entry.SHA256 -notmatch '^[0-9A-Fa-f]{64}$') {
        throw 'Invalid Opt55 manifest entry.'
    }
    $path = [IO.Path]::GetFullPath((Join-Path $bin $entry.Path))
    if (!$path.StartsWith($binPrefix, [StringComparison]::OrdinalIgnoreCase) -or $seen.ContainsKey($path)) {
        throw "Duplicate or out-of-package Opt55 manifest entry: $($entry.Path)"
    }
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $entry.SHA256) {
        throw "Opt55 runtime mismatch: $path"
    }
    $seen[$path] = $true
}
foreach ($key in '11bbed94ee7a3243','34fb51b8a0312e82','8cb27ccf2d50c606','915ed81ea580a276','940c2635dc1312f4','fd46520032208bed') {
    if (!$seen.ContainsKey((Join-Path $shaders "opt24\$key.compute.dxil"))) { throw "Missing Opt24 variant: $key" }
}
if (@($seen.Keys | Where-Object { $_.StartsWith((Join-Path $shaders 'opt38\'),[StringComparison]::OrdinalIgnoreCase) -and $_ -match '\\[a-f0-9]{16}\.compute\.dxil$' }).Count -ne 56) {throw 'Incomplete Opt38 shader set.'}
if (@($seen.Keys | Where-Object { $_.StartsWith((Join-Path $shaders 'opt47\'),[StringComparison]::OrdinalIgnoreCase) -and $_ -match '\\[a-f0-9]{16}\.compute\.dxil$' }).Count -ne 11) {throw 'Incomplete Opt47 shader set.'}
foreach ($hash in '117143a278e9a631','b22a16a178976e1b') {
    if (!$seen.ContainsKey((Join-Path $shaders "opt55\$hash.compute.dxil"))) { throw "Missing Opt55 variant: $hash" }
}
if ($seen.Count -ne 328) { throw 'Incomplete Opt55 runtime manifest.' }
foreach ($file in 'larp-base.exe', 'D3D12\D3D12Core.dll', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
    if (!$seen.ContainsKey((Join-Path $bin $file))) { throw "Missing Opt55 manifest entry: $file" }
}
if (!($seen.Keys | Where-Object { $_.StartsWith($shaders + '\', [StringComparison]::OrdinalIgnoreCase) -and $_ -like '*.dxil' } | Select-Object -First 1)) {
    throw 'Missing base shader files in the manifest.'
}
if (!(Test-Path -LiteralPath (Join-Path $stableBin 'fsr\amd_fidelityfx_loader_dx12.dll') -PathType Leaf)) {
    throw "Missing 1.3.1 AMD FidelityFX runtime: $stableBin\fsr"
}
$gameDir = (Get-Content -LiteralPath (Join-Path $here 'game-dir.txt') -TotalCount 1).Trim()
if (!$gameDir) { throw 'Set the Xbox Series game path in game-dir.txt.' }
$title = Join-Path $gameDir 'game_scarlett_master.exe'
if (!(Test-Path -LiteralPath $title -PathType Leaf)) { throw "Game executable not found: $title" }

$opt = @{ frame_rate = '60'; stream_budget = 'default'; fsr_fg_version = 'default' }
$ini = Join-Path $here 'options.ini'
if (Test-Path -LiteralPath $ini -PathType Leaf) {
    foreach ($line in Get-Content -LiteralPath $ini) {
        $text = ($line -replace '[;#].*$', '').Trim()
        if (!$text) { continue }
        $key, $value = $text -split '=', 2 | ForEach-Object { $_.Trim().ToLowerInvariant() }
        if ($null -eq $value -or !$opt.ContainsKey($key)) { Write-Warning "Unknown options.ini entry: $line"; continue }
        $opt[$key] = $value
    }
}
if ($opt['frame_rate'] -notin '30', '40', '60') { throw 'frame_rate must be 30, 40, or 60.' }
if ($opt['stream_budget'] -notmatch '^(default|[1-9][0-9]{0,6})$') { throw 'stream_budget must be default or a number of MB.' }
if ($opt['fsr_fg_version'] -notmatch '^(default|[0-9]+(\.[0-9]+){0,2})$') { throw 'fsr_fg_version must be default or a version number.' }

# Use the Trace-A environment and apply local presentation preferences first.
Get-ChildItem Env:LARP_* | ForEach-Object { Remove-Item -LiteralPath "env:$($_.Name)" }
$env:LARP_DISPLAY_MODE = 'borderless'
$env:LARP_DS_TRIGGERS = '1'
$env:LARP_PROMPTS = 'auto'
$env:LARP_TRAINER = '1'
$userEnv = Join-Path $here 'user.env'
if (Test-Path -LiteralPath $userEnv -PathType Leaf) {
    foreach ($line in Get-Content -LiteralPath $userEnv) {
        $text = $line.Trim()
        if (!$text -or $text -match '^[#;]') { continue }
        if ($text -notmatch '^(LARP_[A-Za-z0-9_]+)\s*=\s*(.*)$') { Write-Warning "Unknown user.env entry: $line"; continue }
        $key = $Matches[1]
        $value = $Matches[2]
        if ($value -match '^"(.*)"$' -or $value -match "^'(.*)'$") { $value = $Matches[1] }
        if ($value) { Set-Item -LiteralPath "env:$key" -Value $value }
        else { Remove-Item -LiteralPath "env:$key" -ErrorAction SilentlyContinue }
    }
}
# Always emit the info-level counters, even in a terminal with RUST_LOG=warn.
$env:LARP_LOG = 'info'
$env:LARP_CACHE_DIR = $cache
$env:LARP_DATA_DIR = $data
$env:LARP_PIPELINE_CACHE_DIR = Join-Path $cache 'pipelines'
$env:LARP_SHADER_REPLACE = $shaders
$env:LARP_FRAME_RATE = $opt['frame_rate']
$env:LARP_DLSS_PATH = Join-Path $stableBin 'dlss'
$env:LARP_FSR_PATH = Join-Path $stableBin 'fsr'
$env:LARP_FSR_VERSION = '4.1.2'
$env:LARP_PERF_OVERLAY = 'mini'
$env:LARP_SUBRENDER_WORKERS = $workers
$env:LARP_OPT08_EARLY_HEAP = '1'
$env:LARP_OPT_COPY_BATCH = '1'
$env:LARP_OPT17_PREFETCH = '1'
$env:LARP_OPT18_SCRATCH = '1'
$env:LARP_OPT19_TARGETS = '1'
$env:LARP_OPT21_NATIVE = '1'
$env:LARP_OPT22_DEPS = '1'
$env:LARP_OPT23_RANGES = '1'
$env:LARP_OPT24_DXIL = '1'
$env:LARP_OPT25_TWINS = '1'
$env:LARP_OPT27_DEPS = '1'
$switches = @{}
$modules = @('timeline','lifetime','prepare','versions','ready','overlap','hot')
$keys = 'phases','graph','analysis','resident','upload','pso','stream','order','dxil','batch','native28'
$next = @('monitor','cache','pages','helper','submit','prefix','joint','rdna')
$keys += $modules + $next
$capacity = $null
foreach ($entry in Get-Content -LiteralPath (Join-Path $here 'opt55.ini')) {
    $item=($entry -replace '[;#].*$','').Trim()
    if (!$item) {continue}
    if ($item -match '^cachemb\s*=\s*(512|1024|2048)$' -and $null -eq $capacity) { $capacity=$Matches[1]; continue }
    if ($item -notmatch '^([a-z0-9]+)\s*=\s*([01])$' -or $Matches[1] -notin $keys -or $switches.ContainsKey($Matches[1])) {throw "Bad Opt55 option: $item"}
    $switches[$Matches[1]]=$Matches[2]
}
if ($switches.Count -ne $keys.Count -or !$capacity) {throw 'Incomplete opt55.ini'}
if ($Diagnose) { $switches.timeline='1'; $switches.monitor='1'; $switches.phases='1'; $switches.joint='1' }
switch ($Case) {
    'Cache512'  { $capacity='512';  $switches.cache='1' }
    'Cache1024' { $capacity='1024'; $switches.cache='1' }
    'Cache2048' { $capacity='2048'; $switches.cache='1' }
    'NoPages'   { $switches.pages='0' }
    'NoHelper'  { $switches.helper='0' }
    'NoPrepare' { $switches.submit='0' }
    'NoPrefix'  { $switches.prefix='0' }
    'NoOverlap' { $switches.overlap='0'; $switches.prefix='0' }
    'NoHot'     { $switches.hot='0' }
    'NoRDNA'    { $switches.rdna='0' }
    'Timeline'  { $switches.timeline='1' }
    'NoTimeline'{ $switches.timeline='0' }
    'Baseline'  { foreach ($key in $next[1..7]) { $switches[$key]='0' } }
}
if ($switches.prepare -eq '0') { $switches.submit='0' }
if ($switches.overlap -eq '0') { $switches.prefix='0' }
if ($switches.phases -eq '0') { $switches.joint='0' }
if ($switches.dxil -eq '0') { $switches.rdna='0' }
$nextMask = 0
for ($i = 0; $i -lt $next.Count; ++$i) {
    if ($switches[$next[$i]] -eq '1') { $nextMask = $nextMask -bor (1 -shl $i) }
}
$env:LARP_OPT55_MASK = [string]$nextMask
$env:LARP_OPT55_DIAG = if ($Diagnose) { '1' } else { '0' }
# The larger cap is applied only by the device-gated policy in mips.rs.
Remove-Item -LiteralPath env:LARP_KEPT_MIPS_MB -ErrorAction SilentlyContinue
$env:LARP_OPT55_CACHE_MB = [string]$capacity
# 41..47 use bits 0..6. The Rust policy checks the actual adapter before use.
$mask = 0
for ($i = 0; $i -lt $modules.Count; ++$i) {
    if ($switches[$modules[$i]] -eq '1') { $mask = $mask -bor (1 -shl $i) }
}
if ($switches.versions -eq '0') { $mask = $mask -band 111 }
if ($switches.dxil -eq '0') { $mask = $mask -band 63 }
$env:LARP_OPT47_MASK = [string]$mask
$env:LARP_OPT28_TITLE = $switches.native28
$env:LARP_OPT31_PHASES = $switches.phases
$env:LARP_OPT32_GRAPH = if ($switches.phases -eq '1') { $switches.graph } else { '0' }
$env:LARP_OPT34_RESIDENT = $switches.resident
$env:LARP_OPT35_UPLOAD = $switches.upload
$env:LARP_OPT36_PSO = $switches.pso
$env:LARP_OPT36_STREAM = $switches.stream
$env:LARP_OPT37_ORDER = $switches.order
$env:LARP_OPT38_DXIL = $switches.dxil
$env:LARP_OPT39_BATCH = $switches.batch
$env:LARP_OPT29_OVERLAP = '1'
$env:LARP_OPT30_STREAM = '1'
Remove-Item -LiteralPath 'env:LARP_ONE_QUEUE', 'env:LARP_GPU_TIMING' -ErrorAction SilentlyContinue
if ($opt['fsr_fg_version'] -ne 'default') { $env:LARP_FSR_FG_VERSION = $opt['fsr_fg_version'] }
# Restore the stock drawn-pipeline policy even if user.env contains Trace-B settings.
Remove-Item -LiteralPath 'env:LARP_KEEP_DRAWN_PIPELINES' -ErrorAction SilentlyContinue
Remove-Item -LiteralPath 'env:LARP_KEEP_GRAPHICS_PIPELINES' -ErrorAction SilentlyContinue
Remove-Item -LiteralPath 'env:LARP_KEEP_WORLD_LOAD' -ErrorAction SilentlyContinue
# Opt40 is the legacy telemetry protocol, not the runtime version.
if ($cardTimes) { $env:LARP_CARD_TIMES = $cardTimes }
else { Remove-Item -LiteralPath 'env:LARP_CARD_TIMES' -ErrorAction SilentlyContinue }

foreach ($dir in $data, $cache, $logs) {
    if ($dir -in $data, $cache -and !(Test-Path -LiteralPath $dir -PathType Container)) {
        throw "Opt55 cannot find its data or cache directory: $dir"
    }
    if (Test-Path -LiteralPath $dir) {
        $item = Get-Item -LiteralPath $dir -Force
        if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Opt55 needs an independent local directory: $dir"
        }
    }
}
if (!(Test-Path -LiteralPath (Join-Path $data '7952987A\settings.ini') -PathType Leaf) -or
    !(Test-Path -LiteralPath (Join-Path $data '7952987A\saves') -PathType Container)) {
    throw 'Missing the test save or settings copy.'
}
if ($env:LARP_FSR_VERSION -ne '4.1.2' -or [string]$env:LARP_CARD_TIMES -cne $cardTimes -or $env:LARP_SUBRENDER_WORKERS -ne $workers -or
    (Test-Path -LiteralPath 'env:LARP_ONE_QUEUE') -or (Test-Path -LiteralPath 'env:LARP_GPU_TIMING') -or
    $env:LARP_DATA_DIR -ne $data -or $env:LARP_CACHE_DIR -ne $cache) {
    throw 'Unexpected test configuration.'
}
Write-Host "Opt55 requested mask=$nextMask / Opt47 mask=$mask / cache policy=$($switches.cache) ceiling=$capacity MiB / diagnostic=$env:LARP_OPT55_DIAG"
Write-Host "Opt55 modules $($next -join ', ')"
Write-Host 'Independent saves. FSR 4.1.2 and HDR settings are stored in data. No external frame generation launch.'
if ($WarmOnly) {
    $warmLock = [Threading.Mutex]::new($false, 'Local\LarpCity-RX7900XTX-Opt55')
    $owned = $false
    try {
        try { $owned=$warmLock.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned=$true }
        if (!$owned -or (Get-Process -Name larp,larp-base -ErrorAction SilentlyContinue)) { throw 'Close the other LarpCity session first.' }
        Push-Location -LiteralPath $here
        try {
            & $exe warm-catalog $cache
            $warmExit = $LASTEXITCODE
        } finally { Pop-Location }
    } finally {
        if ($owned) { $warmLock.ReleaseMutex() }
        $warmLock.Dispose()
    }
    exit $warmExit
}
Add-Type -Path (Join-Path $checks 'Opt40Trace.cs')
Write-Host "LarpCity 1.3.1 AMD / $mode / $($env:LARP_FRAME_RATE) FPS / 5 workers / keep this window open until exit"
$panel = $null
if ($Rgp) {
    $tools = Join-Path $here 'tools\RDTS'
    $cli = Join-Path $tools 'RadeonDeveloperPanelCLI.exe'
    if ((Get-FileHash -LiteralPath $cli -Algorithm SHA256).Hash -ne '4B1FC3D2C73B02FE357927BAAB931D534916EA18D97F9AFDCE657D931D4959F1' -or
        (Get-AuthenticodeSignature -LiteralPath $cli).Status -ne 'Valid') { throw 'Verify the installed Radeon Developer Panel CLI.' }
    . (Join-Path $checks 'Rgp40.ps1')
    Write-Host 'Separate AMD capture on sustained heavy work. Excluded from FPS comparisons.'
}
Write-Host "Guarded early COPY: $env:LARP_OPT08_EARLY_HEAP"
Write-Host "Runtime: $exe"
Write-Host "Shaders: $shaders"
Write-Host "Data:    $data"
Write-Host "Cache:   $cache"
Write-Host "Log:     $log"
if ($Diagnose) { Write-Host 'Adaptive GPU capture enabled. Diagnostic results are not scored.' }
else { Write-Host 'Light frame, resource and Windows counters. No automatic GPU timestamps.' }
if ($CheckOnly) {
    $settings = Get-Content -LiteralPath (Join-Path $data '7952987A\settings.ini') -Raw
    foreach ($rule in 'hdr=on','resolution=3840x2160','upscaler=fsr','upscaler_mode=quality','frame_generation=off') {
        $pattern = '(?im)^\s*' + $rule.Replace('=', '\s*=\s*') + '\s*$'
        if ($settings -notmatch $pattern) { Write-Warning "Changed graphics setting, expected $rule" }
    }
    & (Join-Path $checks 'Update-Opt55Hints.ps1') -HomeDir $here -InspectOnly
    $probe = [Opt40Trace.Probe]::new([Diagnostics.Process]::GetCurrentProcess())
    try {
        Start-Sleep -Milliseconds 1050
        $sample = $probe.Sample()
        if (!$sample) { throw 'Missing PDH sample.' }
        $check = @([Opt40Trace.Probe]::Header, $sample) | ConvertFrom-Csv
        if ($check.marginMiB -eq '' -or $check.systemPagesInputSec -eq '' -or $check.systemLP0to11PeakPct -eq '') {
            throw 'Missing PDH counters.'
        }
        Write-Host "Checks passed. Commit margin $($check.marginMiB) MiB. Game not started."
    } finally { $probe.Dispose() }
    exit 0
}

$arguments = @('run', "`"$title`"", '--execute')
if ($opt['stream_budget'] -ne 'default') { $arguments += @('--stream-budget', $opt['stream_budget']) }
$arguments += '--'
if (!$Intro) { $arguments += '-skipToIIS' }

$mutex = [Threading.Mutex]::new($false, 'Local\LarpCity-RX7900XTX-Opt55')
$locked = $false
try {
    try { $locked = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $locked = $true }
    if (!$locked -or (Get-Process -Name larp,larp-base -ErrorAction SilentlyContinue)) {
        throw 'Close the other LarpCity session first.'
    }
    New-Item -ItemType Directory -Force -Path $data, $cache, $logs | Out-Null
    & (Join-Path $checks 'Update-Opt55Hints.ps1') -HomeDir $here
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
    foreach ($old in Get-ChildItem -LiteralPath $logs -File -Filter "$stem.*") {
        if ($old.Name.StartsWith("$stem.",[StringComparison]::OrdinalIgnoreCase)) {
            Move-Item -LiteralPath $old.FullName -Destination (Join-Path $logs ($stem + '-' + $stamp + $old.Name.Substring($stem.Length)))
        }
    }
    @("case=$Case","opt47=$mask","opt55=$nextMask","cache_mib=$capacity","diagnose=$env:LARP_OPT55_DIAG","rgp=$Rgp",
      "frame_rate=$env:LARP_FRAME_RATE","stream_budget=$($opt['stream_budget'])","workers=$workers",
      "settings=$((Get-FileHash -LiteralPath (Join-Path $data '7952987A\settings.ini')).Hash)",
      "build=$((Get-FileHash -LiteralPath $exe).Hash)") | Set-Content -LiteralPath (Join-Path $logs "$stem.run.txt") -Encoding Ascii
    if ($Rgp) {
        if (Get-Process -Name RadeonDeveloperPanel,RadeonDeveloperPanelCLI -ErrorAction SilentlyContinue) {
            throw 'Close the existing Radeon Developer Panel before using this mode.'
        }
        $capture = Join-Path $logs "$stem-$stamp.rgp"
        $panel = Start-Rgp40 -Cli $cli -Capture $capture
    }
    $process = Start-Process -FilePath $exe -WorkingDirectory $here -ArgumentList $arguments -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError $stderr
    $null = $process.Handle
    $probe = $null
    $output = $null
    try {
        $output = [IO.StreamWriter]::new($metrics, $false, [Text.Encoding]::ASCII)
        $output.AutoFlush = $true
        $output.WriteLine([Opt40Trace.Probe]::Header)
        $probe = [Opt40Trace.Probe]::new($process)
        while (!$process.WaitForExit(1000)) {
            if ($panel) {
                try { Invoke-Rgp40Sample -Panel $panel -LogFile $stderr }
                catch { Write-Warning "RGP trigger unavailable. $($_.Exception.Message)" }
            }
            $sample = $probe.Sample()
            if ($sample) { $output.WriteLine($sample) }
        }
    } catch {
        if (!$process.HasExited) { Write-Warning "Sampler stopped while the game is still running. $($_.Exception.Message)" }
    } finally {
        if ($probe) { $probe.Dispose() }
        if ($output) { $output.Dispose() }
    }
    $process.WaitForExit()
    if ((Get-Item -LiteralPath $stderr).Length) {
        $outputLog = [IO.File]::Open($log, [IO.FileMode]::Append)
        try {
            $separator = [Text.Encoding]::UTF8.GetBytes("`r`n")
            $outputLog.Write($separator, 0, $separator.Length)
            $errorLog = [IO.File]::OpenRead($stderr)
            try { $errorLog.CopyTo($outputLog) } finally { $errorLog.Dispose() }
        } finally { $outputLog.Dispose() }
    }
    $exitCode = $process.ExitCode
    Write-Host "Exit code: $exitCode"
    try { & (Join-Path $checks 'Summarize-Opt55.ps1') -Stem (Join-Path $logs $stem) }
    catch { Write-Warning "Summary failed. Raw logs retained. $($_.Exception.Message)" }
} finally {
    if ($panel) {
        try { Stop-Rgp40 -Panel $panel } catch { Write-Warning $_.Exception.Message }
    }
    if ($locked) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
exit $exitCode
