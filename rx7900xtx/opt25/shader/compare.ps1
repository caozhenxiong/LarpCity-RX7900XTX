param(
    [ValidateSet("integer","address","legacy","dual","combined")][string]$Variant = "address",
    [string]$Pattern = ".*",
    [int]$MaxBytes=999999
)
$ErrorActionPreference = "Stop"
$Repo = (Resolve-Path "$PSScriptRoot/../../..").Path
$Working = Join-Path $PSScriptRoot ".private"
$InputRoot = Join-Path $Working "exports"
$Analysis = Join-Path $Working "rga-$Variant"
$RgaBin = Join-Path $Repo "rx7900xtx/local/opt13/amd/rga-2.15"
$Dxc = Join-Path $RgaBin "utils/dx12/dxc/dxc.exe"
$Rga = Join-Path $RgaBin "rga.exe"
if ((Get-AuthenticodeSignature $Rga).Status -ne "Valid") { throw "RGA verification failed" }
$Original = Join-Path $InputRoot "shipping"
$Replacement = Join-Path $InputRoot $Variant
$Known = @{}
Import-Csv -LiteralPath "$Repo/rx7900xtx/local/opt19/final.csv" | ForEach-Object {$Known[$_.id]=$_.dxil}
$Verified = @{}
foreach ($line in Get-Content -LiteralPath "$Working/build.log") {
    if ($line -match "shipping ([a-f0-9]{16}) (?:Cs|Ps) [0-9]+ ([a-f0-9]{64})") {
        $Verified[$Matches[1]]= $Matches[2] -eq $Known["$($Matches[1])-0"]
    }
}
foreach ($file in Get-ChildItem -Path $Replacement -Filter "*.dxil" -File |Sort-Object Length) {
    $id = $file.BaseName.Split('.')[0]
    $name = $file.BaseName
    if ($name -notmatch $Pattern -or $file.Length -gt $MaxBytes -or !$Verified[$id]) { continue }
    if ((Get-FileHash "$Original/$name.dxil").Hash -eq (Get-FileHash "$Replacement/$name.dxil").Hash) { continue }
    if ((Test-Path "$Analysis/$name/changed") -and (Get-ChildItem "$Analysis/$name/changed" -Filter "*.isa")) { continue }
    foreach ($folder in @($Original,$Replacement)) {
        & $Dxc -dumpbin -Fc "$folder/$name.ll" "$folder/$name.dxil"
        if ($LASTEXITCODE -ne 0) { throw "Failed DXIL disassembly for $name" }
    }
    try {
        & "$Repo/rx7900xtx/opt13/amd/Compare-Isa.ps1" -Rga $Rga -Baseline $Original -Changed $Replacement -Output $Analysis -Shaders $name
    } catch {
        Write-Warning "Skipped $name. $_"
    }
}
