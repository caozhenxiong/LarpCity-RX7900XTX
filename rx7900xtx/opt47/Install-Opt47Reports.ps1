# Use the Opt40 wire format and keep the label of the current build distinct
# from the reference in the GPU summary. Never rewrite the reference scripts.
param([Parameter(Mandatory=$true)][string]$Package)
$ErrorActionPreference='Stop'
$homeDir = Get-Item -LiteralPath $Package
if ($homeDir.Name -ne 'LarpCity-RX7900XTX-Opt47' -or !$homeDir.PSIsContainer -or ($homeDir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected the independent Opt47 folder.'
}
$checks = Join-Path $homeDir.FullName 'checks'
$target = Get-Item -LiteralPath $checks
if (!$target.PSIsContainer -or ($target.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Invalid checks directory.' }
$base = Join-Path (Split-Path -Parent $PSScriptRoot) 'opt40'
foreach ($file in 'Opt40Trace.cs','Export-Opt40Gpu.ps1','Export-Opt40Render.ps1','Export-Opt40Plan.ps1','Export-Opt40Architecture.ps1','Join-Opt40Trace.ps1','Rgp40.ps1') {
    $content = [IO.File]::ReadAllLines((Join-Path $base $file))
    for ($i=0; $i -lt $content.Length; ++$i) {
        if ($content[$i] -cmatch '^\s*Write-Host ') {
            $content[$i] = $content[$i].Replace('Opt40','Opt47')
        }
        if ($file -eq 'Export-Opt40Gpu.ps1') {
            $content[$i] = $content[$i].Replace('opt40','opt47')
        }
    }
    [IO.File]::WriteAllLines((Join-Path $checks $file), $content, [Text.UTF8Encoding]::new($true))
}
foreach ($file in 'Compare-Opt47.ps1','Update-Opt47Hints.ps1','Export-Opt47.ps1','shader\Measure-Opt47Shaders.ps1') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $checks -Force
}
