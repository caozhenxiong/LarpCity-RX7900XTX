# Optional real-run replay: pass -ReferenceDir pointing at the Opt56 package.
# All generated files, including any copied references, stay in the test tree.
param([string]$ReferenceDir)
$ErrorActionPreference = 'Stop'
$update = Join-Path $PSScriptRoot 'Update-Opt60Hints.ps1'
$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$leaf = 'Opt60Hints-' + [guid]::NewGuid().ToString('N')
$sandbox = (New-Item -ItemType Directory -Path (Join-Path $temp $leaf)).FullName
$prior = $env:LARP_OPT36_PSO

function Assert-Opt60Hints([string[]]$Expected, [string]$Case) {
    $actual = [IO.File]::ReadAllLines($outputPath)
    if (($actual -join '|') -cne ($Expected -join '|')) {
        throw "Failed $Case. Got $($actual -join ', ')"
    }
}

function New-Opt60Wait([int]$Id, [int]$Ms) {
    $key = $Id.ToString('x32')
    "pipeline: a draw or dispatch waited for its pipeline in play ms=$Ms made_by_this_thread=true compute=false lasting=false shaders=[mesh 96666760385f34d6] nth=1 frame=10 pso=$key quad=false created_in_play=1"
}

try {
    $env:LARP_OPT36_PSO = '1'
    $checks = [IO.Directory]::CreateDirectory((Join-Path $sandbox 'checks')).FullName
    $logs = [IO.Directory]::CreateDirectory((Join-Path $sandbox 'logs')).FullName
    $pipes = [IO.Directory]::CreateDirectory((Join-Path $sandbox 'cache\pipelines')).FullName
    $outputPath = Join-Path $pipes 'opt17-hints.txt'
    $base = Join-Path $checks 'reference-Opt55.log'
    $prev = Join-Path $checks 'reference-Opt56.log'
    $exact1 = 'exact ' + (1).ToString('x32')
    $exact3 = 'exact ' + (3).ToString('x32')
    $pair = (2).ToString('x32') + ' 96666760385f34d6 1c6d67035b7177df'
    $pairRecord = (New-Opt60Wait 2 700).Replace('34d6]', '34d6, pixel 1c6d67035b7177df]')
    $esc = [char]27
    [IO.File]::WriteAllLines($base, [string[]]@(
        (New-Opt60Wait 1 250).Replace('mesh ', 'vertex '),
        (New-Opt60Wait 4 249),
        (New-Opt60Wait 5 999).Replace('compute=false','compute=true'),
        (New-Opt60Wait 6 999).Replace('quad=false','quad=true'),
        (New-Opt60Wait 7 999).Replace('pso=', 'pso=../'),
        (New-Opt60Wait 8 999).Replace('mesh ', 'pixel '),
        (New-Opt60Wait 9 999).Replace('quad=false', 'quad=falseX')
    ))
    [IO.File]::WriteAllText($prev, "$esc[32m$pairRecord$esc[0m")
    & $update -HomeDir $sandbox -InspectOnly
    if ([IO.File]::Exists($outputPath)) { throw 'Inspection wrote a new hint file.' }
    & $update -HomeDir $sandbox -Baseline
    & $update -HomeDir $sandbox -InspectOnly
    Assert-Opt60Hints @($exact1) 'baseline and inspection of existing file'
    & $update -HomeDir $sandbox
    Assert-Opt60Hints @($pair, $exact1) 'Opt56 replay and strict PSO fields'
    $env:LARP_OPT36_PSO = '0'
    & $update -HomeDir $sandbox
    Assert-Opt60Hints @($pair) 'exact mode disabled'
    $env:LARP_OPT36_PSO = '1'

    foreach ($suffix in @('', '-Diagnose', '-Retain', '-Retain-Diagnose', '-Diagnose-NoReadback',
                           '-Retain-Diagnose-NoReadback-20261214-232959-101', '-Rgp', '-20261214-232959-102')) {
        $path = Join-Path $logs "play-Opt60$suffix.log"
        [IO.File]::WriteAllLines($path,[string[]]@((New-Opt60Wait 1 900),(New-Opt60Wait 1 300),(New-Opt60Wait 3 500)))
        & $update -HomeDir $sandbox
        Assert-Opt60Hints @($exact1,$pair,$exact3) "name and longest wait $suffix"
        [IO.File]::Delete($path)
    }
    foreach ($i in 1..4) {
        $path = Join-Path $logs "play-Opt60-Diagnose-20261214-100000-00$i.log"
        [IO.File]::WriteAllText($path, (New-Opt60Wait ($i+10) (500+$i)))
        [IO.File]::SetLastWriteTimeUtc($path, [datetime]::UtcNow.AddDays($i-10))
    }
    foreach ($bad in 'Opt47','Opt56','Opt60x','Opt60-NoReadback','Opt60-Retain-Rgp','Opt60-Diagnose-Rgp',
                     'Opt60-Diagnose-20261214-100000-00','Opt60.log.err','Opt60-recovered') {
        [IO.File]::WriteAllText((Join-Path $logs "play-$bad.log"), (New-Opt60Wait 25 5000))
    }
    & $update -HomeDir $sandbox
    $three = @(14,13,12 | ForEach-Object { 'exact ' + $_.ToString('x32') })
    Assert-Opt60Hints (@($pair) + $three + $exact1) 'three latest supported names only'
    & $update -HomeDir $sandbox -Baseline
    Assert-Opt60Hints @($exact1) 'baseline ignores current runs'
    $many = @(1..30 | ForEach-Object { New-Opt60Wait $_ (1100+$_) })
    [IO.File]::WriteAllLines((Join-Path $logs 'play-Opt60.log'), [string[]]$many)
    & $update -HomeDir $sandbox
    Assert-Opt60Hints @(30..7 | ForEach-Object { 'exact ' + $_.ToString('x32') }) 'top 24'

    # The restricted legacy wait can be missing for a new key, or carry
    # shader metadata for a shorter wait than the full-resolution record.
    $file67 = Join-Path $logs 'play-Opt67.log'
    $ev = 'Opt65 pso event=wait key=' + (3).ToString('x32') + ' kind=0 frame=5 ready=1 elapsed_us=900000 low=0'
    $mesh = $ev.Replace((3).ToString('x32'),(2).ToString('x32')).Replace('900000','930001')
    $bad = $ev.Replace((3).ToString('x32'),(4).ToString('x32'))
    # The old logger stops emitting every key after wait 16. Only
    # Opt65 knows the exact key for the 17th long wait (900 ms).
    $prefix = @(foreach ($i in 1..16) { $pairRecord.Replace('nth=1 ', "nth=$i ") })
    [IO.File]::WriteAllLines($file67,[string[]]($prefix + @(
        $ev, $mesh, $pairRecord, $bad.Replace('ready=1','ready=0'), $bad.Replace('900000','249999'),
        $bad.Replace('event=wait','event=first'), $bad.Replace('key=','key=../'), $bad.Replace('kind=0','kind=5')
    )))
    & $update -HomeDir $sandbox -Opt67
    Assert-Opt60Hints @($pair,$exact3,$exact1) 'Opt65 wait 17 and mesh metadata'
    $env:LARP_OPT36_PSO = '0'
    & $update -HomeDir $sandbox -Opt67
    Assert-Opt60Hints @($pair) 'Opt65 exact unavailable'
    $env:LARP_OPT36_PSO = '1'
    & $update -HomeDir $sandbox -Opt67
    $trial = Join-Path $PSScriptRoot '..\opt67\Trial-Opt67.ps1'
    if (!(Test-Path -LiteralPath $trial)) { $trial = Join-Path $PSScriptRoot 'Trial-Opt67.ps1' }
    . $trial
    $null = [IO.Directory]::CreateDirectory((Join-Path $sandbox 'data\7952987A\saves'))
    $null = [IO.Directory]::CreateDirectory((Join-Path $sandbox 'bin'))
    foreach ($name in 'bin\larp-base.exe','data\7952987A\saves\test','data\7952987A\settings.ini',
                      'cache\pipelines\created-pipelines.bin','cache\pipelines\created-shaders.bin',
                      'cache\pipelines\quad-pipelines.txt','cache\pipelines\drawn-pipelines.txt') {
        [IO.File]::WriteAllText((Join-Path $sandbox $name), 'test')
    }
    Set-Trial67Freeze $sandbox
    $frozen = Read-Trial67Freeze $sandbox
    [IO.File]::AppendAllText($file67, (New-Opt60Wait 5 5300))
    $stamp = [IO.File]::GetLastWriteTimeUtc($outputPath)
    foreach ($leg in 1..4) {
        $match = Read-Trial67Freeze $sandbox
        $dest = Join-Path $sandbox "copy-$leg"
        $copyHash = Get-Trial67Digest @(Get-Trial67Data (Join-Path $sandbox 'data') $dest)
        if ($copyHash -ne $match.data_sha256 -or $match.freeze_id -ne $frozen.freeze_id) { throw 'Snapshot drift.' }
        [IO.File]::AppendAllText((Join-Path $dest '7952987A\saves\test'), 'played')
    }
    if ($stamp -ne [IO.File]::GetLastWriteTimeUtc($outputPath)) { throw 'Frozen hints rewritten.' }
    $blocked = $false
    try { & $update -HomeDir $sandbox -Opt67 } catch { $blocked = $true }
    if (!$blocked) { throw 'Freeze did not block direct learning.' }
    foreach ($path in $outputPath, (Join-Path $pipes 'drawn-pipelines.txt'), (Join-Path $sandbox 'data\7952987A\saves\test')) {
        $bytes = [IO.File]::ReadAllBytes($path)
        [IO.File]::AppendAllText($path, 'changed')
        $blocked = $false
        try { $null = Read-Trial67Freeze $sandbox } catch { $blocked = $true }
        if (!$blocked) { throw 'Trial failed to stop on modified file.' }
        [IO.File]::WriteAllBytes($path,$bytes)
    }
    Set-Trial67Freeze $sandbox -Thaw
    & $update -HomeDir $sandbox -Opt67
    if ([IO.File]::ReadAllLines($outputPath).Length -ne 4) { throw 'Thaw did not resume learning.' }

    if ($ReferenceDir) {
        foreach ($v in 16,19,25,30,55) {
            [IO.File]::Copy((Join-Path $ReferenceDir "checks\reference-Opt$v.log"), (Join-Path $checks "reference-Opt$v.log"), $true)
        }
        [IO.File]::Copy((Join-Path $ReferenceDir 'logs\play-Opt56-Diagnose.log'), $prev, $true)
        Get-ChildItem -LiteralPath $logs -File | ForEach-Object { Remove-Item -LiteralPath $_.FullName }
        & $update -HomeDir $sandbox -Baseline
        $original = [IO.File]::ReadAllLines((Join-Path $ReferenceDir 'cache\pipelines\opt17-hints.txt'))
        if ($original.Count -ne 16) { throw 'The optional Opt56 replay expects the December 14 baseline.' }
        Assert-Opt60Hints $original 'original 16 in baseline order'
        & $update -HomeDir $sandbox
        $rows = [IO.File]::ReadAllLines($outputPath)
        $extra = @($rows | Where-Object { $original -cnotcontains $_ })
        $expected = @('exact 54a563afa3ceec3a55e22ddee3eb38be',
                      'ebe59859cc0fb561d5a5e8dda69a270b a657e35ddede6595 9eff33adf8b88610',
                      '55b95563e16bf63c97e9e0711dee4b87 34589f566102e37f 1c6d67035b7177df')
        if ($rows.Count -ne 19 -or $extra.Count -ne 3 -or (Compare-Object $extra $expected -CaseSensitive)) {
            throw 'Expected the 16 original and 3 new Opt56 pipelines.'
        }
    }
    if (@(Get-ChildItem -LiteralPath $pipes -File -Filter '*.tmp').Count) { throw 'Leaked temporary files.' }
    Write-Host 'Opt60 priority list tests passed.'
} finally {
    $env:LARP_OPT36_PSO = $prior
    if ([IO.Path]::GetFullPath($sandbox) -eq (Join-Path $temp $leaf) -and
        !((Get-Item -LiteralPath $sandbox -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        Remove-Item -LiteralPath $sandbox -Recurse -Force
    }
}
