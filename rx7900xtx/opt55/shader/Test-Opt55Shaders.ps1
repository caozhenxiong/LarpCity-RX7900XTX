# Exercise the offline exporter without launching a game or using local assets.
$ErrorActionPreference = 'Stop'
$dir = Join-Path ([IO.Path]::GetTempPath()) ("opt55-fixture-" + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $dir
$prefix = Join-Path $dir 'synthetic'
$export = Join-Path $PSScriptRoot 'Measure-Opt55Shaders.ps1'
try {
    $lines = [Collections.Generic.List[string]]::new()
    $lines.Add('Opt55 active hash=117143a278e9a631 metadata=preserved')
    $lines | Set-Content -LiteralPath "$prefix.log" -Encoding UTF8
    & $export -Stem $prefix
    if (@(Import-Csv -LiteralPath "$prefix.shader55.csv").Count -ne 0) { throw 'No capture must have no measured rows' }
    foreach ($n in 1..5) {
        $transition = ($n -eq 3).ToString().ToLowerInvariant()
        $lost = [int]($n -eq 4)
        $overflow = [int]($n -eq 2)
        $stretches = [int]($n -ne 5)
        $lines.Add("Opt40 GPU coverage window=$n frames=100 heavy=1 transition=$transition missed=0 alloc_failed=0")
        $lines.Add("Opt40 GPU timeline window=$n lost_intervals=$lost")
        $lines.Add("Opt55 fixed window=$n queue=0 generation=55 shader=117143a278e9a631 unparsed=0 stretches=$stretches ms_per_frame=0.01000000")
        $lines.Add("Opt55 joint window=$n queue=0 id=67 pso=7 stage=compute shader=117143a278e9a631 stretches=5 ms_per_frame=0.01000000 draws=0 dispatches=2 mesh=0 indirect=0 groups=2 shape=mixed")
        $lines.Add("Opt55 coverage window=$n queue=0 keys=12 emitted=2 tail_ms=0.1 overflow=$overflow overflow_ms=0.0 unparsed=0")
        $lines.Add("Opt40 phase window=$n queue=0 id=67 name=unnamed")
    }
    $lines | Set-Content -LiteralPath "$prefix.log" -Encoding UTF8
    & $export -Stem $prefix
    $fixed = @(Import-Csv -LiteralPath "$prefix.shader55.csv")
    $joint = @(Import-Csv -LiteralPath "$prefix.gpu55.csv")
    if (($fixed.status -join ',') -ne 'observed,observed,partial,incomplete,no_stretch') { throw 'Fixed coverage mismatch' }
    if ($joint[0].phaseId -ne '67' -or $joint[0].phase -ne 'unnamed' -or $joint[0].shape -ne 'mixed') { throw 'Phase join failed' }
    if ($joint[0].windowMs -ne '1' -or $joint[0].selection -ne 'active') { throw 'Invalid conversion or shader selection' }
    if ($joint[1].status -ne 'overflow' -or $joint[3].msPerFrame -ne '') { throw 'Bad incomplete sample handling' }
} finally {
    foreach ($suffix in '.log','.gpu55.csv','.shader55.csv') {
        if (Test-Path -LiteralPath "$prefix$suffix") { Remove-Item -LiteralPath "$prefix$suffix" -Force }
    }
    [IO.Directory]::Delete($dir)
}
