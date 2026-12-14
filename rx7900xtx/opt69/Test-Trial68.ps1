# Offline tests. Use synthetic settings and saves exclusively.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\opt67\Trial-Opt67.ps1')
. (Join-Path $PSScriptRoot 'Trial-Opt68.ps1')

function Assert-Opt68Rejected {
    param([string]$Case, [string]$Source, [string]$Destination)
    $original = Get-Trial67Digest @(Get-Trial67Data $Source)
    $rejected = $false
    try { $null = New-Opt68Experiment $Source $Destination 'Balanced' }
    catch { $rejected = $true }
    if (!$rejected) { throw "Unexpectedly accepted $Case" }
    if ($original -cne (Get-Trial67Digest @(Get-Trial67Data $Source))) { throw "Modified source during $Case" }
}

$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$name = 'test-opt68-trial-' + [guid]::NewGuid().ToString('N')
$root = (New-Item -ItemType Directory -Path (Join-Path $temp $name)).FullName
try {
    $source = Join-Path $root 'input'
    $ini = '7952987A\settings.ini'
    $save = '7952987A\saves\profile\slot.sav'
    New-Item -ItemType Directory -Path (Split-Path -Parent (Join-Path $source $save)) -Force | Out-Null
    $inputIni = Join-Path $source $ini
    $inputSave = Join-Path $source $save
    [IO.File]::WriteAllBytes($inputSave, [byte[]](0,1,2,255,3,0))
    $initialSave = Get-Trial67Hash $inputSave
    foreach ($bom in $true,$false) {
        $utf = [Text.UTF8Encoding]::new($bom)
        $end = if ($bom) { [Environment]::NewLine } else { [string][char]10 }
        $text = @(
            '[picture]', ('; quality text ' + [char]0x6C34), 'hdr = on', 'resolution = 3840x2160',
            'upscaler = fsr', '  upscaler_mode = quality  ', 'frame_generation = off',
            'texture_detail = full', '[untested]', 'reflection_quality = medium'
        ) -join $end
        [IO.File]::WriteAllText($inputIni,$text,$utf)
        $expected = Join-Path $root 'expected.ini'
        [IO.File]::WriteAllText($expected,$text.Replace('mode = quality','mode = balanced'),$utf)
        $before = Get-Trial67Digest @(Get-Trial67Data $source)
        foreach ($mode in 'Quality','Balanced','Fsr316','Fsr234') {
            $dest = Join-Path $root "$mode-$bom"
            $digest = New-Opt68Experiment -Source $source -Destination $dest -Name $mode
            if ($digest -cne $before) { throw "Incorrect source digest for $mode" }
            $expectedIni = if ($mode -eq 'Balanced') { $expected } else { $inputIni }
            if ((Get-Trial67Hash (Join-Path $dest $ini)) -cne (Get-Trial67Hash $expectedIni)) {
                throw "Unexpected settings, encoding or line ending change in $mode (BOM=$bom)"
            }
            $copy = Join-Path $dest $save
            if ((Get-Trial67Hash $copy) -cne $initialSave) { throw "Save mismatch for $mode" }
            if ($mode -ne 'Balanced' -and $before -cne (Get-Trial67Digest @(Get-Trial67Data $dest))) {
                throw "Unexpected data changes for $mode"
            }
            [IO.File]::WriteAllBytes($copy, [byte[]](7,8,9))
            if ($before -cne (Get-Trial67Digest @(Get-Trial67Data $source))) { throw "Linked source for $mode" }
        }
    }
    $prior = Get-Trial67Digest @(Get-Trial67Data $dest)
    Assert-Opt68Rejected 'existing output' $source $dest
    if ($prior -cne (Get-Trial67Digest @(Get-Trial67Data $dest))) { throw 'Existing copy overwritten' }
    & {
        # Fail before any real copy even if the path guard regresses.
        function Get-Trial67Data { throw 'Unexpected copy attempt' }
        foreach ($nested in $source,(Join-Path $source 'other\..\test')) {
            try { $null = New-Opt68Experiment $source $nested 'Balanced'; throw 'Nested copy accepted' }
            catch { if ($_.Exception.Message -notlike 'Opt68 scratch data*') { throw } }
        }
    }
    $invalid = @(
        $text.Replace('upscaler = fsr','upscaler = none')
        $text.Replace('3840x2160','2560x1440')
        $text.Replace('mode = quality','mode = balanced')
        $text.Replace('hdr = on','hdr = off')
        $text.Replace('frame_generation = off','frame_generation = on')
        $text.Replace('frame_generation = off','; missing')
        ($text + $end + 'upscaler_mode=quality')
    )
    for ($i = 0; $i -lt $invalid.Count; $i++) {
        [IO.File]::WriteAllText($inputIni,$invalid[$i],$utf)
        Assert-Opt68Rejected "bad settings $i" $source (Join-Path $root "invalid-$i")
    }
    [IO.File]::WriteAllText($inputIni,$text,$utf)
    Remove-Item -LiteralPath $inputSave
    Assert-Opt68Rejected 'missing saved game' $source (Join-Path $root 'no-save')
    Write-Host 'Opt68 offline trial tests passed. Four modes, UTF-8 BOM/CRLF and LF, independent saves and invalid inputs.'
} finally {
    $actual = (Resolve-Path -LiteralPath $root).Path
    if ($actual -ne (Join-Path $temp $name) -or
        ((Get-Item -LiteralPath $actual).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected test output location.'
    }
    Remove-Item -LiteralPath $actual -Recurse -Force
}
