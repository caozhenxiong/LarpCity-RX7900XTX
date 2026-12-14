# Dot-source only in Profile mode. No global event subscribers or shell commands.
function Write-Rgp30Note {
    param($Panel, [string]$Message)
    try {
        [IO.File]::AppendAllText("$($Panel.Capture).trigger.txt",
          ([DateTime]::UtcNow.ToString('o') + ' ' + $Message + [Environment]::NewLine))
    } catch { Write-Warning "RGP trigger log: $($_.Exception.Message)" }
}

function Start-Rgp30 {
    param([Parameter(Mandatory)][string]$Cli, [Parameter(Mandatory)][string]$Capture)
    $Cli = (Get-Item -LiteralPath $Cli -ErrorAction Stop).FullName
    $Capture = [IO.Path]::GetFullPath($Capture)
    if ($Capture -notmatch '(?i)\.rgp$' -or $Capture.Contains('"') -or (Test-Path -LiteralPath $Capture)) {
        throw "Expected a fresh RGP output path: $Capture"
    }
    [int]$fixed = 0
    if ($env:RGP30_FIXED_FRAME) {
        if (![int]::TryParse($env:RGP30_FIXED_FRAME, [ref]$fixed) -or $fixed -lt 5) {
            throw 'RGP30_FIXED_FRAME must be an integer >= 5. Leave unset for adaptive capture.'
        }
    }
    while ($true) {
        $p = [Diagnostics.Process]::new()
        $si = $p.StartInfo
        $si.FileName = $Cli
        $si.WorkingDirectory = [IO.Path]::GetDirectoryName($Cli)
        $si.Arguments = '--mode profiling --process larp-base --rgp-instruction-tracing --output "' + $Capture + '"'
        if ($fixed) { $si.Arguments += " --rgp-auto-capture frame:$fixed" }
        $si.UseShellExecute = $false
        $si.CreateNoWindow = $true
        $si.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
        $si.RedirectStandardInput = $true
        $si.RedirectStandardOutput = $true
        $si.RedirectStandardError = $true
        $panel = [pscustomobject]@{
            Process = $p; Capture = $Capture; Fixed = $fixed; Offset = [long]0; Tail = ''
            Last = 0; Valid = 0; Streak = 0; Sent = $false; Failed = $false; Stopped = $false
            Started = $false; Warned = $false; OutFile = $null; ErrFile = $null; OutTask = $null; ErrTask = $null
        }
        try {
            $panel.OutFile = [IO.File]::Open("$Capture.txt", 'Append', 'Write', 'ReadWrite')
            $panel.ErrFile = [IO.File]::Open("$Capture.err", 'Append', 'Write', 'ReadWrite')
            if (!$p.Start()) { throw 'AMD panel process failed to start.' }
            $panel.Started = $true
            # Pump both pipes concurrently. Synchronous ReadToEnd can deadlock the CLI.
            $panel.OutTask = $p.StandardOutput.BaseStream.CopyToAsync($panel.OutFile)
            $panel.ErrTask = $p.StandardError.BaseStream.CopyToAsync($panel.ErrFile)
            $p.StandardInput.AutoFlush = $true
            if ($p.WaitForExit(1500)) {
                if (!$fixed -and $p.ExitCode -eq 0 -and ![IO.File]::Exists($Capture)) {
                    Write-Warning 'RGP CLI did not stay interactive. Using frame 3500 from the Opt19 route.'
                    Write-Rgp30Note $panel 'Interactive input unavailable at startup; switching to frame 3500.'
                    Stop-Rgp30 -Panel $panel -StartupFailure
                    $fixed = 3500
                    continue
                }
                throw "RGP CLI stopped before launch (exit $($p.ExitCode)). See $Capture.txt and $Capture.err."
            }
            if ($fixed) { Write-Host "AMD RGP fixed-frame fallback at frame $fixed. Scene load is unknown." }
            else { Write-Host 'AMD RGP waiting for a heavy scene. Keep driving for a few seconds after the trigger.' }
            Write-Rgp30Note $panel "ready pid=$($p.Id) fixed_frame=$fixed"
            return $panel
        } catch {
            Stop-Rgp30 -Panel $panel -StartupFailure
            throw
        }
    }
}

function Invoke-Rgp30Sample {
    param([Parameter(Mandatory)]$Panel, [Parameter(Mandatory)][string]$LogFile)
    if ($Panel.Stopped -or $Panel.Fixed -or $Panel.Sent -or $Panel.Failed) { return }
    if ($Panel.Process.HasExited) {
        $Panel.Failed = $true
        Write-Rgp30Note $Panel "CLI exited before trigger, code=$($Panel.Process.ExitCode)"
        Write-Warning 'AMD CLI exited before capture. See the CLI logs. Fixed-frame fallback: RGP30_FIXED_FRAME=3500.'
        return
    }
    if (![IO.File]::Exists($LogFile)) { return }
    try {
        $stream = [IO.File]::Open($LogFile, 'Open', 'Read', ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        try {
            if ($stream.Length -lt $Panel.Offset) {
                $Panel.Offset = 0; $Panel.Tail = ''; $Panel.Last = 0; $Panel.Valid = 0; $Panel.Streak = 0
            }
            if ($stream.Length -eq $Panel.Offset) { return }
            $stream.Position = $Panel.Offset
            # Count bytes for seeking. Trigger tokens are ASCII regardless of console locale.
            $reader = [IO.StreamReader]::new($stream, [Text.Encoding]::ASCII, $false, 8192, $true)
            try {
                $chunk = $Panel.Tail + $reader.ReadToEnd()
                $Panel.Offset = $stream.Position
            } finally { $reader.Dispose() }
        } finally { $stream.Dispose() }
    } catch {
        if (!$Panel.Warned) {
            $Panel.Warned = $true
            Write-Warning "RGP trace read delayed. Retrying. $($_.Exception.Message)"
            Write-Rgp30Note $Panel "read failed: $($_.Exception.Message)"
        }
        return
    }
    $lines = $chunk.Split([char]10)
    $Panel.Tail = $lines[-1]
    if ($Panel.Tail.Length -gt 262144) { $Panel.Tail = $Panel.Tail.Substring($Panel.Tail.Length - 512) }
    for ($i = 0; $i -lt ($lines.Length - 1); $i++) {
        if (!$lines[$i].Contains('Opt30')) { continue }
        $line = $lines[$i] -replace '\x1B\[[0-9;]*m',''
        if ($line -match '\bOpt30 queues report=(\d+) queue=0 frames=(\d+) draws=(\d+) sampling=\d+ transition=(true|false)\b') {
            $id = [long]$Matches[1]; $frames = [long]$Matches[2]; $draws = [long]$Matches[3]
            $valid = $frames -gt 0 -and $draws -ge 5000 -and $Matches[4] -eq 'false'
            if ($id -le $Panel.Last) { continue }
            if ($id -ne ($Panel.Last + 1)) { $Panel.Streak = 0 }
            $Panel.Last = $id
            if ($valid) { $Panel.Valid++ }
            if ($valid -and $draws -ge 9000) { $Panel.Streak++ } else { $Panel.Streak = 0 }
            if ($Panel.Valid -lt 4 -or $Panel.Streak -lt 2) { continue }
            $reason = "heavy streak report=$id valid=$($Panel.Valid) draws=$draws"
        } elseif ($line -match '\bOpt30 GPU sample begin\b.*?\bdraws=(\d+)\b') {
            if ([long]$Matches[1] -lt 9000) { continue }
            $reason = "GPU sample begin draws=$($Matches[1])"
        } else { continue }
        try {
            $Panel.Process.StandardInput.WriteLine('c')
            $Panel.Sent = $true
            Write-Rgp30Note $Panel "capture requested: $reason"
            Write-Host "AMD RGP capture requested ($reason)."
        } catch {
            $Panel.Failed = $true
            Write-Rgp30Note $Panel "capture request failed: $($_.Exception.Message)"
            Write-Warning "AMD RGP command failed. $($_.Exception.Message)"
        }
        return
    }
}

function Stop-Rgp30 {
    param([Parameter(Mandatory)]$Panel, [switch]$StartupFailure)
    if ($Panel.Stopped) { return }
    $Panel.Stopped = $true
    $p = $Panel.Process
    try {
        if ($Panel.Started -and !$p.HasExited) {
            if (!$StartupFailure -and ($Panel.Fixed -or $Panel.Sent) -and ![IO.File]::Exists($Panel.Capture)) {
                $null = $p.WaitForExit(3500)
            }
            if (!$p.HasExited) {
                try { $p.StandardInput.WriteLine('q'); $p.StandardInput.Close() } catch {}
                if (!$p.WaitForExit(6500)) {
                    Write-Warning 'RGP did not finish after quit. Closing only the CLI started by this launcher.'
                    $p.Kill()
                    $null = $p.WaitForExit(2500)
                }
            }
        }
    } catch { Write-Warning "RGP shutdown: $($_.Exception.Message)" }
    finally {
        foreach ($task in @($Panel.OutTask, $Panel.ErrTask)) {
            if ($null -ne $task) {
                try { if (!$task.Wait(2000)) { Write-Warning 'RGP CLI output drain timeout.' } }
                catch { Write-Warning "RGP CLI output: $($_.Exception.Message)" }
            }
        }
        if ($Panel.OutFile) { $Panel.OutFile.Dispose() }
        if ($Panel.ErrFile) { $Panel.ErrFile.Dispose() }
        $p.Dispose()
    }
    if ($StartupFailure) { return }
    $capture = $Panel.Capture
    $file = Get-Item -LiteralPath $capture -ErrorAction SilentlyContinue
    if ($file -and $file.Length -gt 0) {
        Write-Rgp30Note $Panel "output bytes=$($file.Length)"
        Write-Host "AMD capture: $capture ($($file.Length) bytes)"
    } elseif (!$Panel.Fixed -and !$Panel.Sent -and !$Panel.Failed) {
        Write-Rgp30Note $Panel "no trigger: valid=$($Panel.Valid) last_report=$($Panel.Last)"
        Write-Warning "No qualifying heavy scene observed ($($Panel.Valid) valid windows). No AMD capture requested. Check the game log if the count is zero."
    } else {
        Write-Rgp30Note $Panel 'no output file'
        Write-Warning "No nonempty AMD capture. See $capture.txt and $capture.err. For noninteractive drivers retry with RGP30_FIXED_FRAME=3500."
    }
}
