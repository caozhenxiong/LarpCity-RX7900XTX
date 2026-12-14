# Independent Opt47 data and cache with one automatic GPU sample in the default mode.
param([switch]$CheckOnly, [switch]$Intro, [switch]$Detailed, [switch]$LightOnly, [switch]$Serial, [switch]$Rgp)
$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess) { throw 'Start in 64-bit Windows PowerShell.' }
if ($Detailed -and $LightOnly) { throw 'Choose either -Detailed or -LightOnly.' }

if ($Rgp -and ($Detailed -or $LightOnly -or $Serial)) { throw 'Use -Rgp alone for a separate capture.' }
$here = $PSScriptRoot
$bin = Join-Path $here 'bin'
$stableBin = Join-Path (Split-Path -Parent $here) 'Larp-v1.3.1-amd\bin'
$exe = Join-Path $bin 'larp-base.exe'
$data = Join-Path $here 'data'
$cache = Join-Path $here 'cache'
$logs = Join-Path $here 'logs'
$checks = Join-Path $here 'checks'
$shaders = Join-Path $bin 'shader-replace'
$mode = if ($Serial) { 'Opt47-Serial' } else { 'Opt47' }
if ($Rgp) { $mode += '-Rgp' }
if ($Detailed) { $mode += '-Trace' }
elseif ($LightOnly) { $mode += '-Light' }
$cardTimes = if ($Detailed) { '1' } elseif ($LightOnly) { '' } else { 'opt40' }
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
        throw 'Invalid Opt47 manifest entry.'
    }
    $path = [IO.Path]::GetFullPath((Join-Path $bin $entry.Path))
    if (!$path.StartsWith($binPrefix, [StringComparison]::OrdinalIgnoreCase) -or $seen.ContainsKey($path)) {
        throw "Duplicate or out-of-package Opt47 manifest entry: $($entry.Path)"
    }
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $entry.SHA256) {
        throw "Opt47 runtime mismatch: $path"
    }
    $seen[$path] = $true
}
foreach ($key in '11bbed94ee7a3243','34fb51b8a0312e82','8cb27ccf2d50c606','915ed81ea580a276','940c2635dc1312f4','fd46520032208bed') {
    if (!$seen.ContainsKey((Join-Path $shaders "opt24\$key.compute.dxil"))) { throw "Missing Opt24 variant: $key" }
}
if (@($seen.Keys | Where-Object { $_.StartsWith((Join-Path $shaders 'opt38\'),[StringComparison]::OrdinalIgnoreCase) -and $_ -match '\\[a-f0-9]{16}\.compute\.dxil$' }).Count -ne 56) {throw 'Incomplete Opt38 shader set.'}
if (@($seen.Keys | Where-Object { $_.StartsWith((Join-Path $shaders 'opt47\'),[StringComparison]::OrdinalIgnoreCase) -and $_ -match '\\[a-f0-9]{16}\.compute\.dxil$' }).Count -ne 11) {throw 'Incomplete Opt47 shader set.'}
if ($seen.Count -ne 326) { throw 'Incomplete Opt47 runtime manifest.' }
foreach ($file in 'larp-base.exe', 'D3D12\D3D12Core.dll', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
    if (!$seen.ContainsKey((Join-Path $bin $file))) { throw "Missing Opt47 manifest entry: $file" }
}
if (!($seen.Keys | Where-Object { $_.StartsWith($shaders + '\', [StringComparison]::OrdinalIgnoreCase) -and $_ -like '*.dxil' } | Select-Object -First 1)) {
    throw 'Missing Opt47 shader files in the manifest.'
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
$keys += $modules
foreach ($entry in Get-Content -LiteralPath (Join-Path $here 'opt47.ini')) {
    $item=($entry -replace '[;#].*$','').Trim()
    if (!$item) {continue}
    if ($item -notmatch '^([a-z0-9]+)\s*=\s*([01])$' -or $Matches[1] -notin $keys -or $switches.ContainsKey($Matches[1])) {throw "Bad Opt47 option: $item"}
    $switches[$Matches[1]]=$Matches[2]
}
if ($switches.Count -ne $keys.Count) {throw 'Incomplete opt47.ini'}
# 41..47 use bits 0..6. The Rust policy checks the actual adapter before use.
$mask = 0
for ($i = 0; $i -lt $modules.Count; ++$i) {
    if ($switches[$modules[$i]] -eq '1') { $mask = $mask -bor (1 -shl $i) }
}
if ($switches.versions -eq '0') { $mask = $mask -band 111 }
if ($Serial) { $mask = $mask -band 95 }
if ($switches.dxil -eq '0') { $mask = $mask -band 63 }
$env:LARP_OPT47_MASK = [string]$mask
$env:LARP_OPT28_TITLE = if ($Serial -or $Detailed) { '0' } else { $switches.native28 }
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
if ($Serial) { $env:LARP_ONE_QUEUE = '1' }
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
        throw "Opt47 cannot find its data or cache directory: $dir"
    }
    if (Test-Path -LiteralPath $dir) {
        $item = Get-Item -LiteralPath $dir -Force
        if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Opt47 needs an independent local directory: $dir"
        }
    }
}
if (!(Test-Path -LiteralPath (Join-Path $data '7952987A\settings.ini') -PathType Leaf) -or
    !(Test-Path -LiteralPath (Join-Path $data '7952987A\saves') -PathType Container)) {
    throw 'Missing the test save or settings copy.'
}
if ($env:LARP_FSR_VERSION -ne '4.1.2' -or [string]$env:LARP_CARD_TIMES -cne $cardTimes -or $env:LARP_SUBRENDER_WORKERS -ne $workers -or
    ((Test-Path -LiteralPath 'env:LARP_ONE_QUEUE') -ne [bool]$Serial) -or (Test-Path -LiteralPath 'env:LARP_GPU_TIMING') -or
    $env:LARP_DATA_DIR -ne $data -or $env:LARP_CACHE_DIR -ne $cache) {
    throw 'Unexpected test configuration.'
}
Write-Host "Opt47 requested mask=$mask (127 = all seven) / timeline, lifetime, prepare, versions, ready, overlap, hot"
Write-Host "Opt28 per-dispatch bridge $env:LARP_OPT28_TITLE / Opt27 dependency scan / Opt29 earlier waits $env:LARP_OPT29_OVERLAP / Opt30 streamed reads"
Write-Host "Opt47 phases=$env:LARP_OPT31_PHASES graph=$env:LARP_OPT32_GRAPH resident=$env:LARP_OPT34_RESIDENT upload=$env:LARP_OPT35_UPLOAD pso=$env:LARP_OPT36_PSO stream=$env:LARP_OPT36_STREAM order=$env:LARP_OPT37_ORDER dxil=$env:LARP_OPT38_DXIL batch=$env:LARP_OPT39_BATCH"
Write-Host 'Independent test saves. Progress does not sync with other builds.'
Add-Type -Path (Join-Path $checks 'Opt40Trace.cs')
Write-Host "LarpCity 1.3.1 AMD / $mode / $($env:LARP_FRAME_RATE) FPS / FSR $env:LARP_FSR_VERSION requested / no LS launch"
Write-Host "RX 7900 XTX Opt47 / keep this window open until the game exits."
if ($Serial) { Write-Host '5 workers / title queues serialized / Opt46 off' }
else { Write-Host '5 workers / title async compute allowed / dependency-aware COPY and compute' }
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
if ($Detailed) { Write-Host 'GPU timestamps enabled for the entire run. This may affect FPS.' }
elseif ($LightOnly) { Write-Host 'GPU timestamps disabled. Windows monitoring remains on.' }
else { Write-Host 'Windows monitoring is on. GPU sampling starts after two busy windows from gameplay window 4 (fallback 32) and ends after four heavy windows or eight total.' }

if ($CheckOnly) {
    & (Join-Path $checks 'Update-Opt47Hints.ps1') -HomeDir $here -InspectOnly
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

$mutex = [Threading.Mutex]::new($false, 'Local\LarpCity-RX7900XTX-Opt47')
$locked = $false
try {
    try { $locked = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $locked = $true }
    if (!$locked -or (Get-Process -Name larp,larp-base -ErrorAction SilentlyContinue)) {
        throw 'Close the other LarpCity session first.'
    }
    New-Item -ItemType Directory -Force -Path $data, $cache, $logs | Out-Null
    & (Join-Path $checks 'Update-Opt47Hints.ps1') -HomeDir $here
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
    foreach ($suffix in '.log', '.log.err', '.vs30.csv', '.shader47.csv', '.opt47.csv', '.pipeline47.csv', '.tails47.csv', '.csv', '.windows.csv', '.queues.csv', '.gpu.csv', '.compare.csv', '.vs06.csv', '.vs07.csv', '.vs10.csv', '.vs13.csv', '.vs16.csv', '.vs19.csv', '.vs25.csv', '.phase.csv', '.graph.csv', '.edge.csv', '.dependencies.csv', '.memory.csv', '.read_ahead.csv', '.summary.csv', '.architecture.csv', '.assets.csv', '.asset-hitches.csv', '.variants.csv', '.render.csv', '.pso.csv', '.hotspots.csv', '.hitches.csv', '.stream.csv') {
        $old = Join-Path $logs "$stem$suffix"
        if (Test-Path -LiteralPath $old -PathType Leaf) {
            Move-Item -LiteralPath $old -Destination (Join-Path $logs "$stem-$stamp$suffix")
        }
    }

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
    try { & (Join-Path $checks 'Join-Opt40Trace.ps1') -LogFile $log }
    catch { Write-Warning "Summary failed, raw logs kept. $($_.Exception.Message)" }
    if (!$Detailed -and !$LightOnly) {
        try { & (Join-Path $checks 'Export-Opt40Gpu.ps1') -ReferenceGpu (Join-Path $checks 'reference-Opt40.gpu.csv') -Stem (Join-Path $logs $stem) }
        catch { Write-Warning "GPU summary failed. Raw log kept. $($_.Exception.Message)" }
        try { & (Join-Path $checks 'Export-Opt40Render.ps1') -Stem (Join-Path $logs $stem) }
        catch { Write-Warning "Render summary failed. Raw log kept. $($_.Exception.Message)" }
        try { & (Join-Path $checks 'Export-Opt40Plan.ps1') -Stem (Join-Path $logs $stem) -Analysis $switches.analysis }
        catch { Write-Warning "Opt47 analysis failed: $_" }
        try { & (Join-Path $checks 'Export-Opt40Architecture.ps1') -Stem (Join-Path $logs $stem) }
        catch { Write-Warning "Architecture summary failed. Raw log kept. $($_.Exception.Message)" }
    }
    try { & (Join-Path $checks 'Export-Opt47.ps1') -Stem (Join-Path $logs $stem) }
    catch { Write-Warning "Opt47 timeline summary failed. Raw log kept. $($_.Exception.Message)" }
    if (!$Detailed -and !$Rgp -and (Test-Path -LiteralPath (Join-Path $logs "$stem.windows.csv"))) {
        try {
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt40') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.compare.csv")
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt30') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.vs30.csv")
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt25') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.vs25.csv")
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt19') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.vs19.csv")
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt16') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.vs16.csv")
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt13') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.vs13.csv")
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt10') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.vs10.csv")
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt06') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.vs06.csv")
            & (Join-Path $checks 'Compare-Opt47.ps1') -Reference (Join-Path $checks 'reference-Opt07') -Stem (Join-Path $logs $stem) -Output (Join-Path $logs "$stem.vs07.csv")
        } catch { Write-Warning "Comparison failed, raw logs kept. $($_.Exception.Message)" }
    }
} finally {
    if ($panel) {
        try { Stop-Rgp40 -Panel $panel } catch { Write-Warning $_.Exception.Message }
    }
    if ($locked) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
exit $exitCode
