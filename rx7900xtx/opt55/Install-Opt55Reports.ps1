# Install the tracked support files next to an existing standalone build.
# The Opt40/47 wire formats remain valid. No writes to old packages.
param([Parameter(Mandatory=$true)][string]$Package)
$ErrorActionPreference = 'Stop'
$dest = Get-Item -LiteralPath $Package
if (!$dest.PSIsContainer -or $dest.Name -ne 'LarpCity-RX7900XTX-Opt55' -or ($dest.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Expected the independent Opt55 folder.' }
$checks = Get-Item -LiteralPath (Join-Path $dest.FullName 'checks')
if (!$checks.PSIsContainer -or ($checks.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Invalid checks directory.' }
$base = Split-Path -Parent $PSScriptRoot
$utf8 = [Text.UTF8Encoding]::new($true)
foreach ($file in 'Opt40Trace.cs','Export-Opt40Gpu.ps1','Export-Opt40Render.ps1','Export-Opt40Plan.ps1','Export-Opt40Architecture.ps1','Join-Opt40Trace.ps1','Rgp40.ps1') {
    $content = [IO.File]::ReadAllLines((Join-Path $base "opt40\$file"))
    for ($i=0; $i -lt $content.Length; ++$i) {
        if ($content[$i] -cmatch '^\s*Write-Host ') { $content[$i] = $content[$i].Replace('Opt40','Opt55') }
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
$compare = $compare.Replace('47','55').Replace('|30|40))$', '|30|40|47))$')
[IO.File]::WriteAllText((Join-Path $checks.FullName 'Compare-Opt55.ps1'), $compare, $utf8)
$hints = [IO.File]::ReadAllText((Join-Path $base 'opt47\Update-Opt47Hints.ps1'))
$hints = $hints.Replace('play-Opt47*.log','play-Opt55*.log').Replace("'checks\reference-Opt40.log'", "'checks\reference-Opt47.log'")
[IO.File]::WriteAllText((Join-Path $checks.FullName 'Update-Opt55Hints.ps1'), $hints, $utf8)
foreach ($file in 'Export-Opt47.ps1','shader\Measure-Opt47Shaders.ps1') {
    Copy-Item -LiteralPath (Join-Path $base "opt47\$file") -Destination $checks.FullName -Force
}
foreach ($file in 'Summarize-Opt55.ps1','shader\Measure-Opt55Shaders.ps1') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $checks.FullName -Force
}
foreach ($file in 'Launch-Opt55.ps1','Play-Opt55.cmd','Diagnose-Opt55.cmd','Compare-Opt55.cmd','Recover-Opt55.cmd') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $dest.FullName -Force
}
if (!(Test-Path -LiteralPath (Join-Path $dest.FullName 'opt55.ini'))) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'opt55.ini') -Destination $dest.FullName
}
