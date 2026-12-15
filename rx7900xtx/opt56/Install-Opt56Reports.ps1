# Install the tracked support files next to an existing standalone build.
# The Opt40/47 wire formats remain valid. No writes to old packages.
param([Parameter(Mandatory=$true)][string]$Package, [switch]$Opt60, [switch]$Opt67, [switch]$Opt69, [switch]$Opt70, [switch]$Opt73)
$ErrorActionPreference = 'Stop'
if ($Opt73) { $Opt70=$true }
if ($Opt70) { $Opt69=$true }
if ($Opt69) { $Opt67=$true }
if ($Opt67) { $Opt60=$true }
$edition = if ($Opt73) { 'Opt73' } elseif ($Opt70) { 'Opt70' } elseif ($Opt69) { 'Opt69' } elseif ($Opt67) { 'Opt67' } elseif ($Opt60) { 'Opt60' } else { 'Opt56' }
$dest = Get-Item -LiteralPath $Package
if (!$dest.PSIsContainer -or $dest.Name -ne "LarpCity-RX7900XTX-$edition" -or ($dest.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Expected the independent $edition folder." }
$checks = Get-Item -LiteralPath (Join-Path $dest.FullName 'checks')
if (!$checks.PSIsContainer -or ($checks.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Invalid checks directory.' }
$base = Split-Path -Parent $PSScriptRoot
$utf8 = [Text.UTF8Encoding]::new($true)
foreach ($file in 'Opt40Trace.cs','Export-Opt40Gpu.ps1','Export-Opt40Render.ps1','Export-Opt40Plan.ps1','Export-Opt40Architecture.ps1','Join-Opt40Trace.ps1','Rgp40.ps1') {
    $content = [IO.File]::ReadAllLines((Join-Path $base "opt40\$file"))
    for ($i=0; $i -lt $content.Length; ++$i) {
        if ($content[$i] -cmatch '^\s*Write-Host ') { $content[$i] = $content[$i].Replace('Opt40',$edition) }
        if ($file -eq 'Export-Opt40Gpu.ps1') {
            $content[$i] = $content[$i].Replace('opt40','opt55').Replace('$started = $true; continue','$started = $true; $finished = $false; continue')
            if ($content[$i] -like '*No GPU sample was triggered*') {
                $content[$i] = "    Write-Host 'No GPU timestamp window. Using frame, queue and resource records.'"
            }
        }
    }
    [IO.File]::WriteAllLines((Join-Path $checks.FullName $file), $content, $utf8)
}
# Same statistic definitions as the published references. Only score runs
# without GPU samples. The captured reference has the original single burst.
$compare = [IO.File]::ReadAllText((Join-Path $base 'opt47\Compare-Opt47.ps1'))
$compare = $compare.Replace('47',$edition.Substring(3)).Replace('|30|40))$', '|30|40|47|55))$')
[IO.File]::WriteAllText((Join-Path $checks.FullName 'Compare-Opt56.ps1'), $compare, $utf8)
$editionDir = Join-Path $base $edition
$legacy69 = Join-Path $base 'opt69'
if ($Opt73) {
    foreach ($file in 'report71_dispatch.py','report73.py') {
        Copy-Item -LiteralPath (Join-Path $editionDir $file) -Destination $checks.FullName -Force
    }
    $seed = Join-Path $checks.FullName 'reference-Opt70.log'
    if (!(Test-Path -LiteralPath $seed)) {
        Copy-Item -LiteralPath (Join-Path $dest.Parent.FullName 'LarpCity-RX7900XTX-Opt70\logs\play-Opt70-Diagnose.log') -Destination $seed
    }
}
if ($Opt70) {
    foreach ($file in 'report70.py','hints70.py') {
        Copy-Item -LiteralPath (Join-Path $base "opt70\$file") -Destination $checks.FullName -Force
    }
    $seed = Join-Path $checks.FullName 'reference-Opt69.log'
    if (!(Test-Path -LiteralPath $seed)) {
        Copy-Item -LiteralPath (Join-Path $dest.Parent.FullName 'LarpCity-RX7900XTX-Opt69\logs\play-Opt69-Diagnose.log') -Destination $seed
    }
}
if ($Opt60) {
    foreach ($file in 'Update-Opt60Hints.ps1','report60.py') {
        Copy-Item -LiteralPath (Join-Path $base "opt60\$file") -Destination $checks.FullName -Force
    }
    if ($Opt67) {
        foreach ($file in 'report67.py','gpu67.py','lifetime67.py','Trial-Opt67.ps1') {
            Copy-Item -LiteralPath (Join-Path $base "opt67\$file") -Destination $checks.FullName -Force
        }
        if ($Opt69) {
            foreach ($file in 'Capture-Opt68.ps1','Trial-Opt68.ps1','report69.py','isa\baseline.csv','isa\liveness.csv') {
                Copy-Item -LiteralPath (Join-Path $legacy69 $file) -Destination $checks.FullName -Force
            }
            $seed = Join-Path $checks.FullName 'reference-Opt67.log'
            if (!(Test-Path -LiteralPath $seed)) {
                Copy-Item -LiteralPath (Join-Path $dest.Parent.FullName 'LarpCity-RX7900XTX-Opt67\logs\play-Opt67-Diagnose.log') -Destination $seed
            }
        }
        $old60 = Join-Path $dest.Parent.FullName 'LarpCity-RX7900XTX-Opt60'
        $seed = Join-Path $checks.FullName 'reference-Opt60.log'
        if (!(Test-Path -LiteralPath $seed)) {
            Copy-Item -LiteralPath (Join-Path $old60 'logs\play-Opt60-Diagnose.log') -Destination $seed
        }
    }
    $sample = Join-Path $dest.Parent.FullName 'LarpCity-RX7900XTX-Opt56\logs\play-Opt56-Diagnose.log'
    $reference = Join-Path $checks.FullName 'reference-Opt56.log'
    if (!(Test-Path -LiteralPath $reference)) { Copy-Item -LiteralPath $sample -Destination $reference }
} else {
    # Keep the legacy installer usable without changing an existing package.
    $hints = [IO.File]::ReadAllText((Join-Path $base 'opt47\Update-Opt47Hints.ps1'))
    $hints = $hints.Replace('play-Opt47*.log','play-Opt56*.log').Replace('^play-Opt47','^play-Opt56(?:-Retain)?(?:-Diagnose(?:-NoReadback)?|-Rgp)?').Replace("'checks\reference-Opt40.log'", "'checks\reference-Opt55.log'")
    [IO.File]::WriteAllText((Join-Path $checks.FullName 'Update-Opt56Hints.ps1'), $hints, $utf8)
}
foreach ($file in 'Export-Opt47.ps1','shader\Measure-Opt47Shaders.ps1') {
    Copy-Item -LiteralPath (Join-Path $base "opt47\$file") -Destination $checks.FullName -Force
}
Copy-Item -LiteralPath (Join-Path $base 'opt55\shader\Measure-Opt55Shaders.ps1') -Destination $checks.FullName -Force
foreach ($file in 'Summarize-Opt56.ps1','Analyze-Opt56.py','Compare-ABBA.py','light60.py') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $checks.FullName -Force
}
# Ensure CMD scripts are CRLF even in a checkout configured for LF.
foreach ($file in 'Launch-Opt56.ps1','Play-Opt56.cmd','Diagnose-Opt56.cmd','Recover-Opt56.cmd') {
    $lines = [IO.File]::ReadAllLines((Join-Path $PSScriptRoot $file))
    $encoding = if ($file.EndsWith('.cmd')) { [Text.Encoding]::ASCII } else { $utf8 }
    $target = $file.Replace('Opt56',$edition)
    if ($Opt60 -and $file.EndsWith('.cmd')) {
        $lines = @($lines | ForEach-Object { $_.Replace('Launch-Opt56.ps1',"Launch-$edition.ps1").Replace(' - Opt56 - '," - $edition - ") })
    }
    [IO.File]::WriteAllLines((Join-Path $dest.FullName $target), $lines, $encoding)
    if ($Opt73 -and $file -eq 'Diagnose-Opt56.cmd') {
        $experiment = @($lines | ForEach-Object { $_.Replace(' -Diagnose %*', ' -Diagnose -Shader72 %*') })
        if (!($experiment -match ' -Diagnose -Shader72 ')) { throw 'Missing experiment arguments.' }
        [IO.File]::WriteAllLines((Join-Path $dest.FullName 'Diagnose-Opt73-Shader72.cmd'), $experiment, $encoding)
    }
}
$iniName = $edition.ToLowerInvariant() + '.ini'
if (!(Test-Path -LiteralPath (Join-Path $dest.FullName $iniName))) {
    Copy-Item -LiteralPath (Join-Path $editionDir $iniName) -Destination $dest.FullName
}
$readme = Join-Path $editionDir 'README.md'
$readmeOut = Join-Path $dest.FullName "$edition-README.md"
if ($Opt69) {
    $isa = Join-Path $checks.FullName 'isa'
    if (!(Test-Path -LiteralPath $isa)) { New-Item -ItemType Directory -Path $isa | Out-Null }
    if ((Get-Item -LiteralPath $isa).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid ISA folder.' }
    foreach ($name in 'README.md','baseline.csv','comparisons.csv','inferred.csv','liveness.csv') {
        Copy-Item -LiteralPath (Join-Path $legacy69 "isa\$name") -Destination $isa -Force
    }
    Copy-Item -LiteralPath (Join-Path $legacy69 'compare_outputs.py') -Destination $checks.FullName -Force
    $content = [IO.File]::ReadAllText($readme).Replace('(isa/README.md)', '(checks/isa/README.md)')
    if ($Opt73) {
        # Keep Opt69's ISA baseline and the separate compiler experiment.
        $isa72 = Join-Path $checks.FullName 'isa72'
        if (!(Test-Path -LiteralPath $isa72)) { New-Item -ItemType Directory -Path $isa72 | Out-Null }
        if ((Get-Item -LiteralPath $isa72).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid ISA72 folder.' }
        foreach ($file in 'README.md','audit.csv','opt72.rs','proof.py','gpu.cpp') {
            Copy-Item -LiteralPath (Join-Path $editionDir "isa\$file") -Destination $isa72 -Force
        }
        $content = $content.Replace('(checks/isa/README.md)', '(checks/isa72/README.md)')
    }
    [IO.File]::WriteAllText($readmeOut, $content, $utf8)
} else {
    Copy-Item -LiteralPath $readme -Destination $readmeOut -Force
}

# Reference traces are read locally and never bundled in the repository.
$prior = Join-Path $dest.Parent.FullName 'LarpCity-RX7900XTX-Opt55'
$selection = Join-Path $prior 'checks\validation\selection47.csv'
if (Test-Path -LiteralPath $selection -PathType Leaf) {
    $validation = Join-Path $checks.FullName 'validation'
    if (!(Test-Path -LiteralPath $validation)) { New-Item -ItemType Directory -Path $validation | Out-Null }
    if ((Get-Item -LiteralPath $validation).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid validation directory.' }
    Copy-Item -LiteralPath $selection -Destination $validation -Force
}
foreach ($ext in 'log','csv','windows.csv','queues.csv') {
    $from = Join-Path $prior "logs\play-Opt55.$ext"
    $to = Join-Path $checks.FullName "reference-Opt55.$ext"
    if (!(Test-Path -LiteralPath $to)) { Copy-Item -LiteralPath $from -Destination $to }
}
foreach ($file in 'reference-Opt16.log','reference-Opt19.log','reference-Opt25.log','reference-Opt30.log','reference-Opt47.gpu.csv') {
    $from = Join-Path $prior "checks\$file"
    if (Test-Path -LiteralPath $from) { Copy-Item -LiteralPath $from -Destination $checks.FullName -Force }
}
