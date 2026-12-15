# Standalone Opt67 comparison helpers. Never overwrite real saved games or
# pipeline history. Freeze hashes only, copy data into a new per-leg directory.
function Get-Trial67Hash([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Invalid comparison input (file expected, no links).'
    }
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}

function Get-Trial67Digest([string[]]$Lines) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        [Array]::Sort($Lines,[StringComparer]::Ordinal)
        $bytes = [Text.Encoding]::UTF8.GetBytes(($Lines -join [char]10))
        [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-','')
    } finally { $sha.Dispose() }
}

function Get-Trial67Data([string]$Source, [string]$Dest = '', [string]$Prefix = '') {
    $dir = Get-Item -LiteralPath $Source -Force -ErrorAction Stop
    if (!$dir.PSIsContainer -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected local comparison data directory, no links.'
    }
    if ($Dest) { New-Item -ItemType Directory -Path $Dest -ErrorAction Stop | Out-Null }
    foreach ($item in $dir.GetFileSystemInfos()) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked input in comparison data.' }
        $to = if ($Dest) { Join-Path $Dest $item.Name } else { '' }
        if ($item.Attributes -band [IO.FileAttributes]::Directory) {
            Get-Trial67Data $item.FullName $to ($Prefix + $item.Name + '/')
        } else {
            if ($to) { [IO.File]::Copy($item.FullName, $to, $false) }
            $hash = if ($to) { Get-Trial67Hash $to } else { Get-Trial67Hash $item.FullName }
            $Prefix + $item.Name + '=' + $hash
        }
    }
}

function Get-Trial67Inputs([string]$Root) {
    $pipes = Join-Path $Root 'cache\pipelines'
    foreach ($folder in 'checks','bin','cache','cache\pipelines') {
        $item = Get-Item -LiteralPath (Join-Path $Root $folder) -Force -ErrorAction Stop
        if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Invalid trial directory $folder."
        }
    }
    $history = @(foreach ($file in 'created-pipelines.bin','created-shaders.bin','drawn-pipelines.txt','quad-pipelines.txt') {
        $file + '=' + (Get-Trial67Hash (Join-Path $pipes $file))
    })
    $controls = @(foreach ($file in 'checks\manifest.csv','opt67.ini','opt69.ini','opt70.ini','opt73.ini','user.env','options.ini') {
        $path = Join-Path $Root $file
        if (Test-Path -LiteralPath $path) { $file + '=' + (Get-Trial67Hash $path) }
    })
    $list = Join-Path $pipes 'opt17-hints.txt'
    $hash = Get-Trial67Hash $list
    $count = [IO.File]::ReadAllLines($list).Length
    if ($count -lt 1 -or $count -gt 24) { throw 'Expected 1 to 24 frozen pipeline hints.' }
    $dataRows = @(Get-Trial67Data (Join-Path $Root 'data'))
    if (!($dataRows -match '^7952987A/saves/')) { throw 'No actual saved game found.' }
    [ordered]@{
        hints_sha256 = $hash
        hot_keys = [string]$count
        history_sha256 = Get-Trial67Digest $history
        data_sha256 = Get-Trial67Digest $dataRows
        controls_sha256 = Get-Trial67Digest $controls
        build = Get-Trial67Hash (Join-Path $Root 'bin\larp-base.exe')
    }
}

function Read-Trial67Freeze([string]$Root) {
    $marker = Join-Path $Root 'checks\opt67-frozen.json'
    if (!(Test-Path -LiteralPath $marker -PathType Leaf)) {
        throw 'No frozen trial. Run this package with -FreezeHints once before starting the series.'
    }
    $null = Get-Trial67Hash $marker
    $saved = [IO.File]::ReadAllText($marker) | ConvertFrom-Json
    if ($saved.freeze_id -cnotmatch '^[0-9a-f]{32}$') { throw 'Invalid Opt67 trial ID.' }
    $actual = Get-Trial67Inputs $Root
    foreach ($field in $actual.Keys) {
        if ($saved.$field -cne $actual[$field]) {
            throw "Frozen Opt67 input changed ($field). Do not mix trials. Use -ThawHints to end this series."
        }
    }
    $saved
}

function Set-Trial67Freeze([string]$Root, [switch]$Thaw) {
    $marker = Join-Path $Root 'checks\opt67-frozen.json'
    if ($Thaw) {
        if (!(Test-Path -LiteralPath $marker -PathType Leaf)) {
            Write-Host 'No frozen trial. Normal learning is already active.'
            return
        }
        $null = Get-Trial67Hash $marker
        Remove-Item -LiteralPath $marker -ErrorAction Stop
        Write-Host 'Trial unlocked. Your saves, logs, trial copies and existing hints have been retained.'
        return
    }
    $inputs = Get-Trial67Inputs $Root
    $inputs.freeze_id = [guid]::NewGuid().ToString('N')
    $tmp = $marker + '.' + $inputs.freeze_id + '.tmp'
    try {
        [IO.File]::WriteAllText($tmp, ($inputs | ConvertTo-Json), [Text.Encoding]::ASCII)
        [IO.File]::Move($tmp,$marker)
    } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
    Write-Host "Frozen $($inputs.hot_keys) pipeline hints for trial $($inputs.freeze_id). Start each Play leg with -FrozenTrial."
}

function Invoke-Trial67Warm([string]$Root, [string]$OutputPath) {
    # Use this leg's actual environment and cache. A different profile may
    # legitimately rebuild the fast manifest, even with identical native blobs.
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $Root 'bin\larp-base.exe'
    $start.WorkingDirectory = $Root
    $start.Arguments = 'warm-catalog "' + (Join-Path $Root 'cache') + '"'
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $p = [Diagnostics.Process]::Start($start)
    try {
        $out = $p.StandardOutput.ReadToEndAsync()
        $err = $p.StandardError.ReadToEndAsync()
        $p.WaitForExit()
        $text = $out.Result + [Environment]::NewLine + $err.Result
        [IO.File]::WriteAllText($OutputPath,$text,[Text.UTF8Encoding]::new($false))
        if ($p.ExitCode -ne 0) { throw "Offline preparation failed. See $OutputPath." }
    } finally { $p.Dispose() }
    $text = $text -replace '\x1b\[[0-9;]*m',''
    if ($text -notmatch 'Offline warmup finished=([1-9][0-9]*) loaded=\d+ already_cached=\d+ new=0 pending_writes=0 omitted=\d+ skipped_bad=0 guard_caught=0 failures=0 shader_hits=\d+ shader_misses=0\b' -or
        $text -match '\sERROR\s|panicked at|0x8007000E|device removed') {
        throw "Cold or incomplete warmup. No game started. Review $OutputPath and retry on a warm cache."
    }
    Get-Trial67Hash $OutputPath
}
