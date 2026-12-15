# Shared launcher for the standalone Opt56, Opt60, Opt67, Opt69, Opt70 and Opt73 packages. Scoring never starts timestamp capture.
param(
    [switch]$CheckOnly, [switch]$Intro, [switch]$Diagnose, [switch]$Rgp,
    [switch]$Opt60Baseline, [switch]$WarmOnly, [switch]$NoReadback, [switch]$Retain,
    [switch]$NoPrepare, [switch]$BaselineHints, [switch]$LegacySampling, [switch]$MirrorLookup,
    [switch]$FreezeHints, [switch]$ThawHints, [switch]$FrozenTrial,
    [switch]$Opt70Baseline, [switch]$NoProbe71, [switch]$Shader72, [switch]$NoBindings73,
    [switch]$Opt69Baseline, [switch]$NoPso70, [switch]$NoTexture70, [switch]$NoProbe70,
    [ValidateSet('Timeline','Counters','Instructions')][string]$AmdProfile,
    [switch]$Opt67Baseline, [ValidateSet('High','Low','Off')][string]$Band='High',
    [ValidateSet('Quality','Balanced','Fsr316','Fsr234')][string]$Experiment
)
$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess) { throw 'Start in 64-bit Windows PowerShell.' }
if (($CheckOnly -and $WarmOnly) -or ($Rgp -and ($Diagnose -or $WarmOnly))) { throw 'Choose only one check, warmup or capture mode.' }
if (($NoReadback -and !$Diagnose) -or ($Retain -and ($Rgp -or $WarmOnly)) -or
    ($Diagnose -and $WarmOnly -and [IO.Path]::GetFileName($PSCommandPath) -notin 'Launch-Opt67.ps1','Launch-Opt69.ps1','Launch-Opt70.ps1','Launch-Opt73.ps1')) {
    throw 'NoReadback requires Diagnose. Check profile and warmup compatibility.'
}
$Case = if ($Retain) { 'Retain' } else { 'Default' }
$profile56 = if ($Retain) {
    if ($Diagnose) { 'retain_trace' } else { 'retain' }
} elseif (!$Diagnose) { 'base' } elseif ($NoReadback) { 'trace' } else { 'capture' }
$runId = [guid]::NewGuid().ToString('N')
$here = $PSScriptRoot
$bin = Join-Path $here 'bin'
$stableBin = Join-Path (Split-Path -Parent $here) 'Larp-v1.3.1-amd\bin'
$exe = Join-Path $bin 'larp-base.exe'
$data = Join-Path $here 'data'
$cache = Join-Path $here 'cache'
$logs = Join-Path $here 'logs'
$checks = Join-Path $here 'checks'
$shaders = Join-Path $bin 'shader-replace'
$edition73 = [IO.Path]::GetFileName($PSCommandPath) -eq 'Launch-Opt73.ps1'
$edition70 = $edition73 -or [IO.Path]::GetFileName($PSCommandPath) -eq 'Launch-Opt70.ps1'
$edition69 = $edition70 -or [IO.Path]::GetFileName($PSCommandPath) -eq 'Launch-Opt69.ps1'
$edition67 = $edition69 -or [IO.Path]::GetFileName($PSCommandPath) -eq 'Launch-Opt67.ps1'
$edition60 = $edition67 -or [IO.Path]::GetFileName($PSCommandPath) -eq 'Launch-Opt60.ps1'
$edition = if ($edition73) { 'Opt73' } elseif ($edition70) { 'Opt70' } elseif ($edition69) { 'Opt69' } elseif ($edition67) { 'Opt67' } elseif ($edition60) { 'Opt60' } else { 'Opt56' }
if (!$edition73 -and ($Opt70Baseline -or $NoProbe71 -or $Shader72 -or $NoBindings73)) {
    throw 'These controls require Opt73.'
}
if ($edition73) {
    if ($Opt69Baseline) { throw 'The Opt73 control is -Opt70Baseline.' }
    if ($Opt70Baseline -and ($NoProbe71 -or $Shader72 -or $NoBindings73 -or $NoPso70 -or
        $NoTexture70 -or $NoProbe70 -or $AmdProfile -or $Experiment -or $NoPrepare -or $MirrorLookup -or
        $LegacySampling -or $Retain -or $BaselineHints)) {
        throw 'Use -Opt70Baseline without additional overrides.'
    }
}
if (!$edition70 -and ($Opt69Baseline -or $NoPso70 -or $NoTexture70 -or $NoProbe70 -or $AmdProfile)) {
    throw 'These controls require Opt70.'
}
if ($edition70) {
    if ($Rgp -or $Opt67Baseline -or $Opt60Baseline) { throw 'Use -Opt69Baseline or a dedicated -AmdProfile on Opt70.' }
    if ($Opt69Baseline -and ($NoPso70 -or $NoTexture70 -or $NoProbe70 -or $AmdProfile -or $Experiment)) {
        throw 'The Opt69 control already disables all Opt70 changes.'
    }
    if ($AmdProfile -and (!$Diagnose -or $WarmOnly -or $Band -eq 'Off' -or $NoReadback -or $LegacySampling)) {
        throw 'AMD profiles require a separate Diagnose run with adaptive sampling and High or Low.'
    }
    if (!$AmdProfile) {
        if ($PSBoundParameters.ContainsKey('Band') -and $Band -ne 'Off') { throw 'Choose -AmdProfile explicitly before enabling an AMD capture.' }
        $Band='Off'
    }
}
if (($Opt67Baseline -or $PSBoundParameters.ContainsKey('Band')) -and (!$edition69 -or !$Diagnose)) {
    throw 'Use Opt69 Diagnose for -Band or -Opt67Baseline.'
}
if ($edition69 -and $Rgp) { throw 'Use Diagnose-Opt69.cmd -Band High or Low for a gated RGP capture.' }
if ($Experiment -and (!$edition69 -or $Diagnose -or $WarmOnly -or $FrozenTrial -or $FreezeHints -or $ThawHints -or
    $Retain -or $Intro -or $Opt60Baseline -or $NoPrepare -or $BaselineHints -or $LegacySampling -or $MirrorLookup)) {
    throw 'Opt68 experiments require an isolated, unscored Play-Opt69 run.'
}
if ($FreezeHints -or $ThawHints -or $FrozenTrial) {
    if (!$edition67) { throw 'Frozen trials require Opt67.' }
    if (($FreezeHints -or $ThawHints) -and $PSBoundParameters.Count -ne 1) {
        throw 'Use -FreezeHints or -ThawHints alone. Neither launches the game.'
    }
    if ($Diagnose -or $Intro -or $Rgp -or $Retain -or $BaselineHints -or $LegacySampling -or
        $MirrorLookup -or ($Opt60Baseline -and $NoPrepare)) { throw 'Choose a single unsampled trial.' }
}
if ($edition67) {
    . (Join-Path $checks 'Trial-Opt67.ps1')
    $marker67 = Join-Path $checks 'opt67-frozen.json'
    if ($ThawHints) {
        $unlock = [Threading.Mutex]::new($false, "Local\LarpCity-RX7900XTX-$edition")
        $owned = $false
        try {
            try { $owned = $unlock.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned = $true }
            if (!$owned -or (Get-Process -Name larp,larp-base -ErrorAction SilentlyContinue)) { throw 'Close LarpCity first.' }
            Set-Trial67Freeze $here -Thaw
        } finally { if ($owned) { $unlock.ReleaseMutex() }; $unlock.Dispose() }
        exit 0
    }
    if (!$FrozenTrial -and (Test-Path -LiteralPath $marker67)) { throw 'Use -FrozenTrial or end the frozen series with -ThawHints.' }
}
if ($Opt60Baseline -and !$edition67) {throw 'Opt60Baseline requires Opt67.'}
if (!$edition60 -and ($NoPrepare -or $BaselineHints -or $LegacySampling -or $MirrorLookup)) { throw 'Opt60 switches require Opt60.' }
$mode = $edition
if ($Experiment) { $mode += "-Experiment-$Experiment" }
if ($Opt70Baseline) { $mode += '-Baseline70' }
if ($NoProbe71) { $mode += '-NoProbe71' }
if ($Shader72) { $mode += '-Shader72' }
if ($NoBindings73) { $mode += '-NoBindings73' }
if ($Opt69Baseline) { $mode += '-Baseline69' }
if ($AmdProfile) { $mode += "-AMD-$AmdProfile-$Band" }
if ($NoPso70) { $mode += '-NoPso70' }
if ($NoTexture70) { $mode += '-NoTexture70' }
if ($NoProbe70) { $mode += '-NoProbe70' }
if ($Opt67Baseline) { $mode += '-Baseline67' }
if ($Case -ne 'Default') { $mode += "-$Case" }
if ($Diagnose) { $mode += '-Diagnose' }
if ($NoReadback) { $mode += '-NoReadback' }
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
        throw 'Invalid Opt56 manifest entry.'
    }
    $path = [IO.Path]::GetFullPath((Join-Path $bin $entry.Path))
    if (!$path.StartsWith($binPrefix, [StringComparison]::OrdinalIgnoreCase) -or $seen.ContainsKey($path)) {
        throw "Duplicate or out-of-package $edition manifest entry: $($entry.Path)"
    }
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $entry.SHA256) {
        throw "$edition runtime mismatch: $path"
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
$hasShader72 = $edition73 -and $seen.ContainsKey((Join-Path $shaders 'opt72\919bafe017d59512.compute.dxil'))
if ($seen.Count -ne (328 + [int]$hasShader72)) { throw "Incomplete $edition runtime manifest." }
if ($Shader72 -and !$hasShader72) { throw 'No verified local candidate for -Shader72. Keep the original shader.' }
foreach ($file in 'larp-base.exe', 'D3D12\D3D12Core.dll', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
    if (!$seen.ContainsKey((Join-Path $bin $file))) { throw "Missing $edition manifest entry: $file" }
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
if ($edition60) { $keys += @('learnpso','mip59','sample60','mirror59') }
$capacity = $null
$features67 = [ordered]@{drain61='DRAIN';gaps62='GAPS';prepare63='PREPARE';phases64='PHASES';pso65='PSO';late66='LATE';recheck67='RECHECK'}
if ($edition67) { $keys += @($features67.Keys) }
if ($edition73) { $keys += @('probe71','bindings73') }
if ($edition70) { $keys += @('pso70','texture70','probe70') }
if ($edition69) { $keys += @('rgp68','gpu69') }
foreach ($entry in Get-Content -LiteralPath (Join-Path $here "$edition.ini")) {
    $item=($entry -replace '[;#].*$','').Trim()
    if (!$item) {continue}
    if ($item -match '^cachemb\s*=\s*(512|1024|2048)$' -and $null -eq $capacity) { $capacity=$Matches[1]; continue }
    if ($item -notmatch '^([a-z0-9]+)\s*=\s*([01])$' -or $Matches[1] -notin $keys -or $switches.ContainsKey($Matches[1])) {throw "Bad $edition option: $item"}
    $switches[$Matches[1]]=$Matches[2]
}
if ($switches.Count -ne $keys.Count -or !$capacity) {throw "Incomplete $edition.ini"}
if ($Diagnose) { $switches.timeline='1'; $switches.monitor='1'; $switches.phases='1'; $switches.joint='1' }
if ($capacity -ne '1024' -or $switches.cache -ne '1' -or $switches.monitor -ne '1') {
    throw 'The Opt56 comparison requires 1024 MiB and the baseline counters.'
}
$env:LARP_OPT56_MODE = $profile56
if ($edition60) {
    if ($NoPrepare) { $switches.mip59='0' }
    if ($BaselineHints) { $switches.learnpso='0' }
    if ($LegacySampling) { $switches.sample60='0' }
    if ($MirrorLookup) { $switches.mirror59='1' }
    # Preserve Opt56's legacy trial as an isolated comparison.
    if ($Retain) { $switches.mip59='0'; $switches.mirror59='0' }
    $env:LARP_OPT59_PREPARE = $switches.mip59
    $env:LARP_OPT59_MIRROR = $switches.mirror59
    $env:LARP_OPT60_SAMPLE = if ($Diagnose) { $switches.sample60 } else { '0' }
    Write-Host "$edition PSO learning=$($switches.learnpso) / mip preparation=$env:LARP_OPT59_PREPARE / mirror lookup=$env:LARP_OPT59_MIRROR / adaptive sampling=$env:LARP_OPT60_SAMPLE"
}
$extras67 = @()
if ($edition67) {
    $env:LARP_OPT67_SIZES = '1'
    $env:LARP_OPT67_FROZEN = [string][int]$FrozenTrial.IsPresent
    foreach ($key in $features67.Keys) {
        $flag = $switches[$key]
        if ($Opt60Baseline -or (!$Diagnose -and $key -in 'gaps62','phases64','late66') -or
            ($key -eq 'late66' -and $env:LARP_OPT60_SAMPLE -ne '1')) { $flag = '0' }
        $var = 'LARP_OPT' + $key.Substring($key.Length-2) + '_' + $features67[$key]
        Set-Item -LiteralPath "Env:$var" -Value $flag
        $extras67 += "$key=$flag"
    }
    Write-Host "Opt67 $($extras67 -join ' ')"
}
$auto68 = $false
if ($edition69) {
    . (Join-Path $checks 'Trial-Opt68.ps1')
    $ready = $Diagnose -and !$Opt67Baseline -and $env:LARP_OPT66_LATE -eq '1' -and $env:LARP_OPT64_PHASES -eq '1'
    $auto68 = $ready -and $Band -ne 'Off' -and $switches.rgp68 -eq '1' -and !$WarmOnly
    $env:LARP_OPT69_GPU = [string][int]($ready -and $switches.gpu69 -eq '1')
    if ($AmdProfile -and !$auto68) { throw 'Selected AMD profile requires rgp68 and adaptive diagnostics.' }
    if (!$auto68) { $Band='Off' }
    if ($auto68) {
        . (Join-Path $checks 'Capture-Opt68.ps1')
        $cli = Join-Path $here 'tools\RDTS\RadeonDeveloperPanelCLI.exe'
    }
    Write-Host "Opt68 RGP target=$Band / Opt69 GPU attribution=$env:LARP_OPT69_GPU"
}
if ($edition70) {
    $env:LARP_OPT70_PSO = [string][int](!$Opt69Baseline -and !$NoPso70 -and $switches.pso70 -eq '1' -and $env:LARP_OPT65_PSO -eq '1' -and $switches.pso -eq '1')
    $env:LARP_OPT70_TEXTURE = [string][int](!$Opt69Baseline -and !$NoTexture70 -and $switches.texture70 -eq '1')
    $env:LARP_OPT70_PROBE = [string][int](!$Opt69Baseline -and !$NoProbe70 -and !$AmdProfile -and !$NoReadback -and $switches.probe70 -eq '1' -and $env:LARP_OPT69_GPU -eq '1')
    $profile70 = if ($AmdProfile) { $AmdProfile } else { 'Off' }
    Write-Host "Opt70 PSO=$env:LARP_OPT70_PSO / texture=$env:LARP_OPT70_TEXTURE / probe=$env:LARP_OPT70_PROBE / AMD=$profile70"
}
if ($edition73) {
    $env:LARP_OPT71 = [string][int](!$Opt70Baseline -and !$NoProbe71 -and !$AmdProfile -and
        $switches.probe71 -eq '1' -and $env:LARP_OPT69_GPU -eq '1')
    $env:LARP_OPT72 = [string][int]$Shader72.IsPresent
    $env:LARP_OPT73 = [string][int](!$Opt70Baseline -and !$NoBindings73 -and $switches.bindings73 -eq '1')
    Write-Host "Opt73 requested probe71=$env:LARP_OPT71 shader72=$env:LARP_OPT72 bindings73=$env:LARP_OPT73"
}
function Update-LarpPriorityList([switch]$InspectOnly) {
    if ($FrozenTrial) {
        $null = Read-Trial67Freeze $here
        return
    }
    if ($edition60) {
        & (Join-Path $checks 'Update-Opt60Hints.ps1') -HomeDir $here -Opt67:$edition67 -Opt69:$edition69 -Opt70:$edition70 -Opt73:$edition73 -InspectOnly:$InspectOnly -Baseline:($switches.learnpso -eq '0')
    } else {
        & (Join-Path $checks 'Update-Opt56Hints.ps1') -HomeDir $here -InspectOnly:$InspectOnly
    }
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
        throw "$edition cannot find its data or cache directory: $dir"
    }
    if (Test-Path -LiteralPath $dir) {
        $item = Get-Item -LiteralPath $dir -Force
        if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "$edition needs an independent local directory: $dir"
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
Write-Host "$edition profile=$profile56 / Opt59 retained reference trial=$Retain / flags inherited from Opt55"
Write-Host "Opt55 requested mask=$nextMask / Opt47 mask=$mask / cache policy=$($switches.cache) ceiling=$capacity MiB / diagnostic=$env:LARP_OPT55_DIAG"
Write-Host "$edition modules $($next -join ', ')"
Write-Host 'Independent saves. FSR 4.1.2 and HDR settings are stored in data. No external frame generation launch.'
if ($WarmOnly -or $FreezeHints) {
    $warmLock = [Threading.Mutex]::new($false, "Local\LarpCity-RX7900XTX-$edition")
    $owned = $false
    try {
        try { $owned=$warmLock.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned=$true }
        if (!$owned -or (Get-Process -Name larp,larp-base -ErrorAction SilentlyContinue)) { throw 'Close the other LarpCity session first.' }
        Push-Location -LiteralPath $here
        try {
            if ($FreezeHints -and ($switches.learnpso -ne '1' -or $env:LARP_OPT36_PSO -ne '1')) {
                throw 'Enable learnpso and pso before learning the frozen list.'
            }
            if ($edition60) { Update-LarpPriorityList }
            if ($FreezeHints) {
                Set-Trial67Freeze $here
                exit 0
            }
            # Only the offline command. Match the dimensions and profile used by Diagnose.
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
if ($Retain) { Write-Warning 'Opt59 is an experimental reference-retention change. Compare only after reviewing texture data.' }
if ($Diagnose) { Write-Host 'Adaptive GPU capture enabled. Diagnostic results are not scored.' }
else { Write-Host 'Light frame, resource and Windows counters. No automatic GPU timestamps.' }
if ($CheckOnly) {
    if ($edition73) {
        foreach ($tool in 'report71_dispatch.py','report73.py') {
            if (!(Test-Path -LiteralPath (Join-Path $checks $tool) -PathType Leaf)) { throw "Missing $tool" }
        }
    }
    if ($edition70) {
        foreach ($tool in 'report70.py','hints70.py') {
            if (!(Test-Path -LiteralPath (Join-Path $checks $tool) -PathType Leaf)) { throw "Missing $tool" }
        }
    }
    if ($edition69) {
        foreach ($tool in 'report69.py','baseline.csv','liveness.csv','Capture-Opt68.ps1','Trial-Opt68.ps1') {
            if (!(Test-Path -LiteralPath (Join-Path $checks $tool) -PathType Leaf)) { throw "Missing $tool" }
        }
    }
    foreach ($tool in 'Summarize-Opt56.ps1','Analyze-Opt56.py','light60.py','Compare-ABBA.py','Compare-Opt56.ps1','Export-Opt47.ps1','Measure-Opt55Shaders.ps1') {
        if (!(Test-Path -LiteralPath (Join-Path $checks $tool) -PathType Leaf)) { throw "Missing $tool" }
    }
    if ($edition67) {
        foreach ($tool in 'gpu67.py','lifetime67.py','report67.py') {
            if (!(Test-Path -LiteralPath (Join-Path $checks $tool) -PathType Leaf)) { throw "Missing $tool" }
        }
    }
    $py = Get-Command -Name python.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($py) {
        & $py.Source -I -B -X utf8 (Join-Path $checks 'Analyze-Opt56.py') --help | Out-Null
        if ($LASTEXITCODE) { throw 'The diagnostic report reader failed its startup check.' }
    } else { Write-Warning 'Python is unavailable. Raw diagnostic logs will be retained.' }
    $settings = Get-Content -LiteralPath (Join-Path $data '7952987A\settings.ini') -Raw
    foreach ($rule in 'hdr=on','resolution=3840x2160','upscaler=fsr','upscaler_mode=quality','frame_generation=off') {
        $pattern = '(?im)^\s*' + $rule.Replace('=', '\s*=\s*') + '\s*$'
        if ($settings -notmatch $pattern) { Write-Warning "Changed graphics setting, expected $rule" }
    }
    Update-LarpPriorityList -InspectOnly
    if ($edition60 -and !(Test-Path -LiteralPath (Join-Path $checks 'report60.py') -PathType Leaf)) {throw 'Missing report60.py'}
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

$mutex = [Threading.Mutex]::new($false, "Local\LarpCity-RX7900XTX-$edition")
$locked = $false
try {
    try { $locked = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $locked = $true }
    if (!$locked -or (Get-Process -Name larp,larp-base -ErrorAction SilentlyContinue)) {
        throw 'Close the other LarpCity session first.'
    }
    New-Item -ItemType Directory -Force -Path $data, $cache, $logs | Out-Null
    Update-LarpPriorityList
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
    foreach ($old in Get-ChildItem -LiteralPath $logs -File -Filter "$stem.*") {
        if ($old.Name.StartsWith("$stem.",[StringComparison]::OrdinalIgnoreCase)) {
            Move-Item -LiteralPath $old.FullName -Destination (Join-Path $logs ($stem + '-' + $stamp + $old.Name.Substring($stem.Length)))
        }
    }
    if ($Experiment) {
        $trial = Join-Path $logs ('experiment-' + $runId)
        $trialHash = New-Opt68Experiment -Source $data -Destination $trial -Name $Experiment
        $data = $trial
        $env:LARP_DATA_DIR = $trial
        if ($Experiment -eq 'Fsr316') { $env:LARP_FSR_VERSION = '3.1.6' }
        if ($Experiment -eq 'Fsr234') { $env:LARP_FSR_VERSION = '2.3.4' }
        Write-Host "Unscored $Experiment / FSR $env:LARP_FSR_VERSION / disposable saves $trial"
    }
    $runFields = @("run=$runId","profile=$profile56","readback=$([int]($profile56 -eq 'capture'))","case=$Case","opt47=$mask","opt55=$nextMask","cache_mib=$capacity","diagnose=$env:LARP_OPT55_DIAG","rgp=$Rgp",
      "frame_rate=$env:LARP_FRAME_RATE","stream_budget=$($opt['stream_budget'])","workers=$workers",
      "settings=$((Get-FileHash -LiteralPath (Join-Path $data '7952987A\settings.ini')).Hash)",
      "build=$((Get-FileHash -LiteralPath $exe).Hash)")
    if ($edition60) {
        $runFields += @('edition=60',"mip59=$env:LARP_OPT59_PREPARE","mirror59=$env:LARP_OPT59_MIRROR",
            "sample60=$env:LARP_OPT60_SAMPLE","learnpso=$($switches.learnpso)",
            "hints_sha256=$((Get-FileHash -LiteralPath (Join-Path $cache 'pipelines\opt17-hints.txt')).Hash)")
    }
    if ($edition67) {
        $runFields = @($runFields | Where-Object { $_ -ne 'edition=60' }) + @(
            'edition=67','sizes67=1',"frozen=$env:LARP_OPT67_FROZEN","baseline67=$([int]$Opt60Baseline.IsPresent)"
        ) + $extras67
        if ($FrozenTrial) {
            $frozen = Read-Trial67Freeze $here
            $copy = Join-Path $logs ('leg-' + $runId.Substring(0,12))
            $copied = Get-Trial67Digest @(Get-Trial67Data $data $copy)
            if ($copied -cne $frozen.data_sha256) { throw 'Trial save copy mismatch.' }
            $env:LARP_DATA_DIR = $copy
            Write-Host "Using independent save copy $copy. Preparing this trial profile offline."
            $warmHash = Invoke-Trial67Warm $here (Join-Path $logs "$stem.warm67.log")
            $checked = Read-Trial67Freeze $here
            if ($checked.freeze_id -ne $frozen.freeze_id -or
                (Get-Trial67Digest @(Get-Trial67Data $copy)) -cne $copied) {
                throw 'Trial data or history changed during warmup.'
            }
            $runFields += @("freeze_id=$($frozen.freeze_id)","history_sha256=$($frozen.history_sha256)",
                "controls_sha256=$($frozen.controls_sha256)","data_sha256=$copied","hot_keys=$($frozen.hot_keys)",
                "warm_sha256=$warmHash")
        }
    }
    if ($edition69) {
        $runFields = @($runFields | Where-Object { $_ -ne 'edition=67' }) + @(
            'edition=69',"gpu69=$env:LARP_OPT69_GPU","band68=$Band",
            "fsr68=$env:LARP_FSR_VERSION","baseline69=$([int]$Opt67Baseline.IsPresent)"
        )
        if ($Experiment) { $runFields += @("source68_sha256=$trialHash","experiment68=$Experiment") }
    }
    if ($edition70) {
        $runFields = @($runFields | Where-Object { $_ -ne 'edition=69' }) + @(
            'edition=70',"pso70=$env:LARP_OPT70_PSO","texture70=$env:LARP_OPT70_TEXTURE",
            "probe70=$env:LARP_OPT70_PROBE","baseline70=$([int]$Opt69Baseline.IsPresent)","amd70=$profile70"
        )
    }
    if ($edition73) {
        $runFields = @($runFields | Where-Object { $_ -ne 'edition=70' }) + @(
            'edition=73',"probe71=$env:LARP_OPT71","shader72=$env:LARP_OPT72",
            "bindings73=$env:LARP_OPT73","baseline73=$([int]$Opt70Baseline.IsPresent)"
        )
    }
    $runFields | Set-Content -LiteralPath (Join-Path $logs "$stem.run.txt") -Encoding Ascii
    if ($Rgp) {
        if (Get-Process -Name RadeonDeveloperPanel,RadeonDeveloperPanelCLI -ErrorAction SilentlyContinue) {
            throw 'Close the existing Radeon Developer Panel before using this mode.'
        }
        $capture = Join-Path $logs "$stem-$stamp.rgp"
        $panel = Start-Rgp40 -Cli $cli -Capture $capture
    }
    if ($auto68) {
        $captureMode = if ($edition70) { $AmdProfile } else { 'Legacy' }
        try { $panel = Start-Rgp68 -Profile $captureMode -Cli $cli -Capture (Join-Path $logs "$stem.rgp") -Band $Band }
        catch { Write-Warning "External capture unavailable. $($_.Exception.Message)" }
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
            $sample = $probe.Sample()
            if ($sample) { $output.WriteLine($sample) }
            if ($panel) {
                try {
                    if ($auto68) { Invoke-Rgp68Sample -Panel $panel -Sample $sample -LogFile $stderr -GamePid $process.Id }
                    else { Invoke-Rgp40Sample -Panel $panel -LogFile $stderr }
                }
                catch { Write-Warning "RGP trigger unavailable. $($_.Exception.Message)" }
            }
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
    if ($panel -and $auto68) {
        try { Stop-Rgp68 -Panel $panel; $panel=$null } catch { Write-Warning $_.Exception.Message }
    }
    $exitCode = $process.ExitCode
    if ($FrozenTrial) {
        $checked = Read-Trial67Freeze $here
        if ($checked.freeze_id -ne $frozen.freeze_id) { throw 'Frozen series changed during play.' }
        Add-Content -LiteralPath (Join-Path $logs "$stem.run.txt") -Value 'frozen_verified=1' -Encoding Ascii
    }
    Add-Content -LiteralPath (Join-Path $logs "$stem.run.txt") -Value "exit_code=$exitCode" -Encoding Ascii
    Write-Host "Exit code: $exitCode"
    try { & (Join-Path $checks 'Summarize-Opt56.ps1') -Stem (Join-Path $logs $stem) }
    catch { Write-Warning "Summary failed. Raw logs retained. $($_.Exception.Message)" }
} finally {
    if ($panel) {
        try { if ($auto68) { Stop-Rgp68 -Panel $panel } else { Stop-Rgp40 -Panel $panel } } catch { Write-Warning $_.Exception.Message }
    }
    if ($locked) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
exit $exitCode
