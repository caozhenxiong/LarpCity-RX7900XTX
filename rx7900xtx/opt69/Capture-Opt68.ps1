# Dot-sourced by Opt69 and opt-in Opt70 Diagnose. All game, trace and CLI paths are local.
# The request follows two completed windows. It cannot identify the captured
# frame in advance, and the overlapping diagnostic run must never be scored.
function New-Rgp68Route {
    param([ValidateSet('Low','High')][string]$Band = 'High')
    return @{
        Band = $Band.ToLowerInvariant(); Last = 0; Parts = @{}; Blocked = $false
        Epoch = ''; Streak = 0; Valid = 0; Offset = [long]0; Tail = ''
    }
}

function Test-Rgp68Window {
    param($Route)
    $size = $Route.Parts['67']
    $mode = $Route.Parts['66']
    $load = $Route.Parts['60']
    # The actual per-present FSR record must agree with the scheduler. In
    # particular, never use a context maximum or a lone "GPU sample begin".
    if ($mode.preset -cne 'quality' -or $mode.target -ne '1' -or $mode.aligned -ne '1' -or
        $mode.render -ne '2560x1440' -or $mode.output -ne '3840x2160' -or
        $mode.epoch -notmatch '^[1-9]\d*$' -or $size.source -ne 'fsr_record' -or
        $load.frames -notmatch '^[1-9]\d*$' -or $mode.heavy -ne '1' -or
        $load.draws -notmatch '^\d{1,9}$' -or [int]$load.draws -lt 9000 -or
        $load.valid -notmatch '^\d{1,5}$' -or $load.requests_s -notmatch '^\d{1,12}(\.\d+)?$' -or
        $mode.band -cne $Route.Band -or $load.band -cne $Route.Band -or
        !$mode.step -or $mode.step -ne $load.step -or $mode.window -notmatch '^\d+$' -or
        $mode.window -ne $load.window) { return $false }
    foreach ($k in 'epoch','render','output','target','preset') {
        if ($size[$k] -ne $mode[$k]) { return $false }
    }
    foreach ($k in 'frames','success','covered','presents') {
        if ($size[$k] -ne $load.frames) { return $false }
    }
    foreach ($k in 'failed','skipped','missing','duplicate','mixed','switched','transition') {
        if ($size[$k] -ne '0') { return $false }
    }
    $rate = [double]::Parse($load.requests_s, [Globalization.CultureInfo]::InvariantCulture)
    if ($Route.Band -eq 'high') { return $rate -ge 3000 }
    return $rate -lt 1500
}

function Read-Rgp68Selection {
    param($Route, [string]$Chunk)
    $lines = ($Route.Tail + $Chunk).Split([char]10)
    $Route.Tail = $lines[-1]
    if ($Route.Tail.Length -gt 262144) { $Route.Tail = ''; $Route.Streak = 0 }
    $candidate = $null
    for ($i = 0; $i -lt ($lines.Length - 1); $i++) {
        if (!$lines[$i].Contains('Opt6')) { continue }
        $line = $lines[$i] -replace '\x1B\[[0-9;]*m',''
        if ($line -notmatch '\bOpt(60 sampling|66 sampling|67 sizes) report=(\d{1,9})\s+(.+)$') { continue }
        $kind = $Matches[1].Substring(0,2)
        $id = [int]$Matches[2]
        $fields = $Matches[3].Trim()
        # Keep exactly one report. Missing, late or duplicated records cannot
        # build a streak. A backlog only ever selects the most recent window.
        $candidate = $null
        if ($id -lt $Route.Last) { $Route.Streak = 0; continue }
        if ($id -gt $Route.Last) {
            if ($id -ne ($Route.Last + 1) -or $Route.Parts.Count -ne 3) { $Route.Streak = 0 }
            $Route.Last = $id
            $Route.Parts = @{}
            $Route.Blocked = $false
        }
        if ($Route.Blocked -or $Route.Parts.ContainsKey($kind)) {
            $Route.Blocked = $true; $Route.Streak = 0; continue
        }
        $row = @{}
        foreach ($token in $fields.Split(' ')) {
            $kv = $token.Split('=',2)
            if ($kv.Length -ne 2) { continue }
            if ($row.ContainsKey($kv[0])) { $Route.Blocked = $true; $Route.Streak = 0; break }
            $row[$kv[0]] = $kv[1]
        }
        $Route.Parts[$kind] = $row
        if ($Route.Blocked -or $Route.Parts.Count -ne 3) { continue }
        if (!(Test-Rgp68Window $Route)) { $Route.Streak = 0; continue }
        $load = $Route.Parts['60']
        $epoch = $Route.Parts['66'].epoch
        if ($Route.Epoch -ne $epoch -or ($Route.Valid + 1) -ne [int]$load.valid) { $Route.Streak = 0 }
        $Route.Epoch = $epoch
        $Route.Valid = [int]$load.valid
        $Route.Streak++
        $minimum = if ($Route.Band -eq 'high') { 30 } else { 6 }
        if ($Route.Valid -ge $minimum -and $Route.Streak -ge 2) {
            $candidate = "report=$id valid=$($Route.Valid) epoch=$epoch draws=$($load.draws) requests_s=$($load.requests_s) streak=$($Route.Streak)"
        }
    }
    return $candidate
}

function Write-Rgp68Event {
    param($Panel, [string]$Message)
    try {
        [IO.File]::AppendAllText("$($Panel.Capture).trigger.txt",
            ([DateTime]::UtcNow.ToString('o') + ' Opt68 ' + $Message + [Environment]::NewLine))
    } catch { Write-Warning "RGP log unavailable. $($_.Exception.Message)" }
}

function Get-Rgp68Options {
    param([ValidateSet('Legacy','Timeline','Counters','Instructions')][string]$Profile)
    if ($Profile -eq 'Legacy') { return '--rgp-instruction-tracing' }
    $options = '--rgp-sqtt-buffer-size low'
    if ($Profile -eq 'Counters') { $options += ' --rgp-counter-collection' }
    if ($Profile -eq 'Instructions') { $options += ' --rgp-instruction-tracing' }
    return $options
}

# Opt70 observes two independent one-second PDH samples. Missing values, a
# sampling pause or a rapid fall in available commit must not arm a capture.
function Update-Rgp68Margin {
    param($Panel, [string]$Sample, [long]$Tick = [Diagnostics.Stopwatch]::GetTimestamp())
    $fields = $Sample.Split(',')
    $prev = $Panel.Margin
    $elapsed = ($Tick - [long]$Panel.Tick) / [double][Diagnostics.Stopwatch]::Frequency
    $Panel.Tick = $Tick
    $Panel.Margin = $null
    $Panel.Guard = 'missing_commit'
    if ($fields.Length -lt 10 -or $fields[8] -cnotmatch '^\d{1,10}(\.\d+)?$') { return }
    $Panel.Margin = [double]::Parse($fields[8],[Globalization.CultureInfo]::InvariantCulture)
    if ($Panel.Margin -lt 4096) { $Panel.Guard = 'low_commit' }
    elseif ($null -eq $prev -or $prev -lt 4096 -or $elapsed -lt 0.5 -or $elapsed -gt 2.5) { $Panel.Guard = 'need_two_samples' }
    elseif (($prev - $Panel.Margin) / $elapsed -gt 512) { $Panel.Guard = 'falling_commit' }
    else { $Panel.Guard = 'ready' }
}

function Get-Rgp68Progress {
    param([string]$Path)
    try {
        $file = [IO.File]::Open($Path,'Open','Read',([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        try {
            $size = [int][Math]::Min([long]8192,$file.Length)
            $file.Position = $file.Length - $size
            $buf = [byte[]]::new($size)
            $read = $file.Read($buf,0,$size)
            $hits = [regex]::Matches([Text.Encoding]::ASCII.GetString($buf,0,$read),'(\d{1,3})%\s+([\d.]+)\s*/\s*([\d.]+)\s+MB')
            if ($hits.Count) {
                $parts = $hits[$hits.Count-1].Groups
                return "percent=$($parts[1].Value) received_mb=$($parts[2].Value) total_mb=$($parts[3].Value)"
            }
        } finally { $file.Dispose() }
    } catch {}
    return 'percent=unknown'
}

function Write-Rgp68Exit {
    param($Panel)
    if ($Panel.ExitRecorded) { return }
    $Panel.ExitRecorded = $true
    $code = $Panel.Process.ExitCode
    if ($code -ne 0 -or (!$Panel.Report -and !$Panel.Stopped)) { $Panel.Failed = $true }
    $stage = if ($Panel.Report) { 'transfer' } else { 'wait' }
    $progress = Get-Rgp68Progress "$($Panel.Capture).txt"
    Write-Rgp68Event $Panel "exit stage=$stage code=$code hex=$('0x{0:X8}' -f [int]$code) $progress"
}

function Start-Rgp68 {
    param([string]$Cli, [string]$Capture, [ValidateSet('High','Low')][string]$Band = 'High', [int]$FixedFrame = 0,
          [ValidateSet('Legacy','Timeline','Counters','Instructions')][string]$Profile = 'Legacy')
    $panel = $null
    try {
        $Capture = [IO.Path]::GetFullPath($Capture)
        if ($Capture -notmatch '\.rgp$' -or $Capture.Contains('"') -or
            (Test-Path -LiteralPath $Capture) -or (Test-Path -LiteralPath "$Capture.trigger.txt")) {
            throw 'Expected a new .rgp and trigger path.'
        }
        $panel = @{
            Profile = $Profile; Guarded = ($Profile -ne 'Legacy'); Guard = 'missing_commit'; Skipped = 0
            ExitRecorded = $false; Margin = $null; Tick = 0
            Capture = $Capture; Route = New-Rgp68Route $Band; Fixed = $FixedFrame; Report = 0
            Process = [Diagnostics.Process]::new(); Failed = $false; Stopped = $false; Started = $false
            Warned = $false; OutFile = $null; ErrFile = $null; OutTask = $null; ErrTask = $null
        }
        if ($FixedFrame -and $panel.Guarded) { throw 'Guarded capture requires a sampled route.' }
        if ($FixedFrame -and $FixedFrame -lt 5) { throw 'Fixed-frame RGP needs a frame >=5.' }
        $cliFile = Get-Item -LiteralPath $Cli -ErrorAction Stop
        if ($cliFile.Name -ne 'RadeonDeveloperPanelCLI.exe' -or
            (Get-FileHash -LiteralPath $Cli -Algorithm SHA256).Hash -ne '4B1FC3D2C73B02FE357927BAAB931D534916EA18D97F9AFDCE657D931D4959F1' -or
            (Get-AuthenticodeSignature -LiteralPath $Cli).Status -ne 'Valid') { throw 'Unverified AMD CLI.' }
        $adapter = Get-CimInstance Win32_VideoController -OperationTimeoutSec 4 -ErrorAction Stop |
            Where-Object { $_.Status -eq 'OK' -and $_.Name -match '\bRX 7900 XTX\b' }
        if (!$adapter) { throw 'RX 7900 XTX not detected.' }
        # AMD --process uses a substring, not a PID. Never attach to an
        # already running game, interfere with a panel, or start another game.
        if (Get-Process -Name RadeonDeveloperPanel,RadeonDeveloperPanelCLI,'*larp-base*' -ErrorAction SilentlyContinue) {
            throw 'Existing Radeon panel or matching process.'
        }
        $p = $panel.Process
        $si = $p.StartInfo
        $si.FileName = $cliFile.FullName
        $si.WorkingDirectory = $cliFile.DirectoryName
        $si.Arguments = '--mode profiling --process larp-base --rgp-capture-mode frame ' + (Get-Rgp68Options $Profile) + ' --output "' + $Capture + '"'
        if ($FixedFrame) { $si.Arguments += " --rgp-auto-capture frame:$FixedFrame" }
        $si.UseShellExecute = $false
        $si.CreateNoWindow = $true
        $si.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
        $si.RedirectStandardInput = $si.RedirectStandardOutput = $si.RedirectStandardError = $true
        $panel.OutFile = [IO.File]::Open("$Capture.txt",'CreateNew','Write','ReadWrite')
        $panel.ErrFile = [IO.File]::Open("$Capture.err",'CreateNew','Write','ReadWrite')
        if (!$p.Start()) { throw 'AMD CLI failed to start.' }
        $panel.Started = $true
        $panel.OutTask = $p.StandardOutput.BaseStream.CopyToAsync($panel.OutFile)
        $panel.ErrTask = $p.StandardError.BaseStream.CopyToAsync($panel.ErrFile)
        $p.StandardInput.AutoFlush = $true
        if ($p.WaitForExit(1500)) { throw "AMD CLI exited at startup, code $($p.ExitCode)." }
        Write-Rgp68Event $panel "ready band=$($panel.Route.Band) fixed=$FixedFrame pid=$($p.Id) profile=$Profile"
        if ($FixedFrame) { Write-Host "AMD RGP at frame $FixedFrame. Scene load unknown." }
        else { Write-Host "AMD RGP waiting for sustained $Band streaming at heavy draw load." }
        return $panel
    } catch {
        Write-Warning "AMD capture unavailable. Built-in diagnostics continue. $($_.Exception.Message)"
        if ($panel) {
            $panel.Failed = $true
            Write-Rgp68Event $panel "error stage=start $($_.Exception.Message)"
            Stop-Rgp68 -Panel $panel
        }
    }
}

function Test-Rgp68Target {
    param([int]$GamePid)
    $games = @(Get-Process -Name '*larp-base*' -ErrorAction SilentlyContinue)
    return $games.Count -eq 1 -and $games[0].Id -eq $GamePid -and $games[0].ProcessName -eq 'larp-base'
}

function Invoke-Rgp68Sample {
    param($Panel, [string]$LogFile, [int]$GamePid, [string]$Sample)
    if (!$Panel -or $Panel.Stopped -or $Panel.Failed -or $Panel.Fixed -or $Panel.ExitRecorded) { return }
    if ($Panel.Guarded) {
        if ($Panel.Process.HasExited) { Write-Rgp68Exit $Panel; return }
        if (!$Panel.Report) { Update-Rgp68Margin $Panel $Sample }
    }
    if ($Panel.Report) { return }
    if ($Panel.Process.HasExited) {
        $Panel.Failed = $true
        Write-Rgp68Event $Panel "error stage=wait code=$($Panel.Process.ExitCode)"
        Write-Warning 'AMD CLI exited before capture. Built-in diagnostics continue.'
        return
    }
    if (![IO.File]::Exists($LogFile)) { return }
    try {
        $file = [IO.File]::Open($LogFile,'Open','Read',([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        try {
            $route = $Panel.Route
            if ($file.Length -eq $route.Offset) { return }
            if ($file.Length -lt $route.Offset -or $file.Length - $route.Offset -gt 2097152) {
                $route = New-Rgp68Route $route.Band
                $Panel.Route = $route
                $route.Offset = [Math]::Max([long]0,$file.Length - 2097152)
            }
            $file.Position = $route.Offset
            $bytes = [byte[]]::new($file.Length - $route.Offset)
            $count = $file.Read($bytes,0,$bytes.Length)
            $route.Offset = $file.Position
            $chunk = [Text.Encoding]::ASCII.GetString($bytes,0,$count)
        } finally { $file.Dispose() }
    } catch {
        if (!$Panel.Warned) {
            $Panel.Warned = $true
            Write-Rgp68Event $Panel "error stage=read $($_.Exception.Message)"
        }
        return
    }
    $selection = Read-Rgp68Selection $route $chunk
    if (!$selection) { return }
    if ($Panel.Guarded -and $Panel.Guard -ne 'ready') {
        $Panel.Skipped++
        Write-Rgp68Event $Panel "skip reason=$($Panel.Guard) margin_mib=$($Panel.Margin) $selection"
        return
    }
    try {
        if (!(Test-Rgp68Target $GamePid)) {
            throw 'Ambiguous game process.'
        }
        $Panel.Process.StandardInput.WriteLine('c')
        $Panel.Report = $route.Last
        Write-Rgp68Event $Panel "request band=$($route.Band) $selection profile=$($Panel.Profile) margin_mib=$($Panel.Margin)"
        Write-Host "AMD RGP requested ($selection). Keep driving through the same scene."
    } catch {
        $Panel.Failed = $true
        Write-Rgp68Event $Panel "error stage=request $($_.Exception.Message)"
        Write-Warning "AMD capture skipped. $($_.Exception.Message)"
    }
}

function Stop-Rgp68 {
    param($Panel)
    if (!$Panel -or $Panel.Stopped) { return }
    $Panel.Stopped = $true
    $p = $Panel.Process
    try {
        if ($Panel.Started -and !$p.HasExited) {
            if (($Panel.Report -or $Panel.Fixed) -and !(Test-Path -LiteralPath $Panel.Capture)) {
                $null = $p.WaitForExit(3500)
            }
            if (!$p.HasExited) {
                try { $p.StandardInput.WriteLine('q'); $p.StandardInput.Close() } catch {}
                if (!$p.WaitForExit(6500)) {
                    # Only the private CLI process handle. Never stop a service or game.
                    $p.Kill()
                    $null = $p.WaitForExit(2500)
                    Write-Rgp68Event $Panel 'error stage=shutdown timeout=1'
                }
            }
        }
    } catch { Write-Warning "Closing AMD CLI. $($_.Exception.Message)" }
    finally {
        foreach ($task in $Panel.OutTask,$Panel.ErrTask) {
            if ($task) { try { $null = $task.Wait(2000) } catch { Write-Warning $_.Exception.Message } }
        }
        if ($Panel.OutFile) { $Panel.OutFile.Dispose() }
        if ($Panel.ErrFile) { $Panel.ErrFile.Dispose() }
        if ($Panel.Started -and $Panel.Guarded) {
            if ($p.HasExited) { Write-Rgp68Exit $Panel }
            else { $Panel.Failed = $true }
        }
        $p.Dispose()
    }
    $file = Get-Item -LiteralPath $Panel.Capture -ErrorAction SilentlyContinue
    $bytes = if ($file) { $file.Length } else { 0 }
    $status = if ($Panel.Failed) { 'unavailable' }
        elseif (!$Panel.Report -and $Panel.Skipped) { 'commit_guard' }
        elseif (!$Panel.Report -and !$Panel.Fixed) { 'no_trigger' }
        elseif ($bytes -gt 0) { 'file' } else { 'no_output' }
    if ($Panel.Guarded -and $Panel.Report) {
        $progress = Get-Rgp68Progress "$($Panel.Capture).txt"
        Write-Rgp68Event $Panel "progress $progress"
        if ($status -eq 'file' -and $progress -match '^percent=(\d+) ' -and [int]$Matches[1] -lt 100) {
            $status = 'incomplete'
        }
    }
    Write-Rgp68Event $Panel "result status=$status band=$($Panel.Route.Band) report=$($Panel.Report) bytes=$bytes fixed=$($Panel.Fixed)"
    if ($status -eq 'file') { Write-Host "AMD capture saved for inspection: $($Panel.Capture)" }
    elseif (!$Panel.Failed) { Write-Warning "AMD capture: $status. Built-in diagnostic results retained." }
}
