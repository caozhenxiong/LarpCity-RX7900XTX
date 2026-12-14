# Separate real counters, offline file validation, and per-shader activation.
param([Parameter(Mandatory=$true)][string]$Stem)
$ErrorActionPreference='Stop'
$events=@{}
$assets=[System.Collections.Generic.List[object]]::new()
$hitches=[System.Collections.Generic.List[object]]::new()
$variants=[System.Collections.Generic.List[object]]::new()
foreach($raw in [IO.File]::ReadLines("$Stem.log")) {
    if (!$raw.Contains('Opt25 ') -and !$raw.Contains('Opt24 ')) {continue}
    $line = $raw -replace '\x1b\[[0-9;]*m',''
    if ($line -match '^(\S+Z)\s+.*\bOpt24 (active|original retained) hash=([a-f0-9]{16})\b') {
        $variants.Add([pscustomobject]@{utc=$Matches[1];action=$Matches[2];shader=$Matches[3]})
        continue
    }
    if ($line -notmatch '^(\S+Z)\s+.*\bOpt25 (scheduling|ranges|asset_hitch|asset|render) (.+)$') {continue}
    $stamp=$Matches[1]
    $kind=$Matches[2]
    $row=[ordered]@{utc=$stamp}
    foreach ($pair in [regex]::Matches($Matches[3],'(?:^| )([a-z_]+)=([a-z_]+|\d+)(?:$|(?= ))')) {
        $row[$pair.Groups[1].Value]=$pair.Groups[2].Value
    }
    if($kind -eq 'asset_hitch') { $hitches.Add([pscustomobject]$row); continue }
    if($row.report -notmatch '^\d+$') { continue }
    if($kind -eq 'asset') { $assets.Add([pscustomobject]$row); continue }
    $id=[int]$row.report
    if (!$events.ContainsKey($id)) {
        $events[$id]=[ordered]@{utc=$stamp;report=$id;frames=$null;draws=$null;sampling=$null;transition=$null;
            native_lists=$null;hash_groups=$null;setup_fallback=$null;covered_scans=$null;transitive_copy=$null;
            texture_entries=$null;texture_saved=$null;twin_entries=$null;twin_saved=$null;twin_whole=$null;
            alias_direct=$null;alias_staged=$null;ranges_on=$null;twins_on=$null}
    }
    foreach($key in $row.Keys) {
        if($events[$id].Contains($key)) { $events[$id][$key]=$row[$key] }
    }
}
$rows=@(foreach($i in $events.Keys | Sort-Object) { [pscustomobject]$events[$i] })
if ($rows.Count) { $rows | Export-Csv -LiteralPath "$Stem.architecture.csv" -NoTypeInformation -Encoding UTF8 }
if ($assets.Count) { $assets | Export-Csv -LiteralPath "$Stem.assets.csv" -NoTypeInformation -Encoding UTF8 }
if ($hitches.Count) { $hitches | Export-Csv -LiteralPath "$Stem.asset-hitches.csv" -NoTypeInformation -Encoding UTF8 }
if ($variants.Count) { $variants | Export-Csv -LiteralPath "$Stem.variants.csv" -NoTypeInformation -Encoding UTF8 }
Write-Host "Opt25 scheduling/range windows $($rows.Count), asset groups $($assets.Count), asset hitches $($hitches.Count), shader decisions $($variants.Count)."
