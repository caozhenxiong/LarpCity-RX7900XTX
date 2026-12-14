[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Rga,
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Changed,
    [Parameter(Mandatory)][string]$Output,
    [string[]]$Shaders = @('2dc364df5d3278b8.Cs', '6318f669e4f17d65.Ps'),
    [string]$Target = 'gfx1100',
    [string]$Dxc,
    [switch]$LiveRegisters
)

$ErrorActionPreference = 'Stop'
$rgaPath = (Resolve-Path -LiteralPath $Rga).Path
$baselinePath = (Resolve-Path -LiteralPath $Baseline).Path
$changedPath = (Resolve-Path -LiteralPath $Changed).Path
$outputPath = (New-Item -ItemType Directory -Path $Output -Force).FullName
if (!$Dxc) {
    $Dxc = Join-Path (Split-Path -Parent $rgaPath) 'utils/dx12/dxc/dxc.exe'
}
$dxcPath = (Resolve-Path -LiteralPath $Dxc).Path

function Get-SampleRootSignature([string]$Disassembly) {
    [string[]]$lines = Get-Content -LiteralPath $Disassembly
    $bindings = [System.Collections.Generic.List[string]]::new()
    $bindings.Add('RootFlags(ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT | CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED | SAMPLER_HEAP_DIRECTLY_INDEXED)')
    $start = [Array]::FindIndex($lines, [Predicate[string]]{ param($line) $line -match '^; Resource Bindings:' })
    if ($start -lt 0) { throw "Resource binding table missing in $Disassembly" }
    $userDataSize = $null
    foreach ($line in $lines[0..$start]) {
        if ($line -match '^;\s*\[(\d+) x i8\] \(type annotation not present\)') {
            if ($null -ne $userDataSize) { throw "Ambiguous constant-buffer sizes in $Disassembly" }
            $userDataSize = [int]$Matches[1]
        }
    }
    for ($i = $start + 4; $i -lt $lines.Count -and $lines[$i].Trim() -ne ';'; $i++) {
        if ($lines[$i] -notmatch '\s+(cb|t|u|s)(\d+)(?:,space(\d+))?\s+(\d+)\s*$') {
            throw "Unrecognized binding in ${Disassembly}: $($lines[$i])"
        }
        $kind, $slot, $space, $count = $Matches[1], [int]$Matches[2], [int]$Matches[3], [int]$Matches[4]
        if ($count -ne 1) { throw "Binding arrays require a pipeline-specific root signature in $Disassembly" }
        switch ($kind) {
            'cb' {
                if ($slot -eq 0 -and $space -eq 0 -and $userDataSize -gt 0 -and ($userDataSize % 4) -eq 0) {
                    $bindings.Add("RootConstants(num32BitConstants=$($userDataSize / 4), b0)")
                } else {
                    $bindings.Add("CBV(b$slot, space=$space)")
                }
            }
            't' { $bindings.Add("SRV(t$slot, space=$space)") }
            'u' { $bindings.Add("UAV(u$slot, space=$space)") }
            's' {
                $comparison = '^!\d+ = !\{i32 \d+, %struct\.SamplerState\* undef, !"", i32 ' + $space + ', i32 ' + $slot + ', i32 1, i32 1, null\}$'
                if ($lines -match $comparison) {
                    $bindings.Add("StaticSampler(s$slot, space=$space, filter=FILTER_COMPARISON_MIN_MAG_MIP_LINEAR)")
                } else {
                    $bindings.Add("StaticSampler(s$slot, space=$space)")
                }
            }
        }
    }
    return '#define ROOT_SIG "' + ($bindings -join ', ') + '"'
}

foreach ($shader in $Shaders) {
    if ($shader -notmatch '^[0-9a-fA-F]{16}\.(Cs|Ps)$') { throw "Expected a hash with .Cs or .Ps suffix: $shader" }
    $stage = $Matches[1].ToLowerInvariant()
    $work = (New-Item -ItemType Directory -Path (Join-Path $outputPath $shader) -Force).FullName
    $rootHlsl = Join-Path $work 'root.hlsl'
    $rootBinary = Join-Path $work 'root.bin'
    $before = Get-SampleRootSignature (Join-Path $baselinePath "$shader.ll")
    $after = Get-SampleRootSignature (Join-Path $changedPath "$shader.ll")
    if ($before -cne $after) { throw "The inputs have different inferred bindings: $shader" }
    Set-Content -LiteralPath $rootHlsl -Value $before -Encoding ascii
    & $dxcPath -T rootsig_1_1 -E ROOT_SIG -Fo $rootBinary $rootHlsl
    if ($LASTEXITCODE -ne 0) { throw "DXC rejected the analysis root signature for $shader" }

    foreach ($pair in @(@{Name='base'; Path=$baselinePath}, @{Name='changed'; Path=$changedPath})) {
        $variant = (New-Item -ItemType Directory -Path (Join-Path $work $pair.Name) -Force).FullName
        $blob = (Resolve-Path -LiteralPath (Join-Path $pair.Path "$shader.dxil")).Path
        $savedTemp, $savedTmp = $env:TEMP, $env:TMP
        Push-Location -LiteralPath $variant
        try {
            $env:TEMP = $env:TMP = $variant
            Write-Host "$shader $($pair.Name) on $Target"
            $options = @('-s', 'dx12', '-c', $Target, "--$stage-blob", $blob, '--rs-bin', $rootBinary,
                '--isa', 'disassembly.isa', '--analysis', 'statistics.csv',
                '--autogen-dir', $variant)
            if ($LiveRegisters) { $options += @('--livereg', 'vgpr-live.txt') }
            if ($stage -eq 'ps') { $options += @('--all-model', '6_6') }
            & $rgaPath @options 2>&1 | Tee-Object -FilePath 'rga.log'
            if ($LASTEXITCODE -ne 0 -or !(Get-ChildItem -Filter '*.isa' -File)) {
                throw "RGA failed on $shader $($pair.Name). See $variant/rga.log"
            }
        } finally {
            $env:TEMP, $env:TMP = $savedTemp, $savedTmp
            Pop-Location
        }
    }
}
