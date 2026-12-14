# Separate real counters, offline file validation, and per-shader activation.
param([Parameter(Mandatory=$true)][string]$Stem)
$ErrorActionPreference='Stop'
$events=@{}
$assets=[System.Collections.Generic.List[object]]::new()
$hitches=[System.Collections.Generic.List[object]]::new()
$variants=[System.Collections.Generic.List[object]]::new()
foreach($raw in [IO.File]::ReadLines("$Stem.log")) {
    if (!$raw.Contains('Opt40 ') -and !$raw.Contains('Opt24 ') -and !$raw.Contains('Opt38 ')) {continue}
    $line = $raw -replace '\x1b\[[0-9;]*m',''
    if ($line -match '^(\S+Z)\s+.*\b(Opt24|Opt38) (active|original retained) hash=([a-f0-9]{16})\b') {
        $variants.Add([pscustomobject]@{utc=$Matches[1];variant=$Matches[2];action=$Matches[3];shader=$Matches[4]})
        continue
    }
    if ($line -notmatch '^(\S+Z)\s+.*\bOpt40 (scheduling|ranges|asset_hitch|asset|render|title|dependency|io_merges) (.+)$') {continue}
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
            alias_direct=$null;alias_staged=$null;ranges_on=$null;twins_on=$null;
            seen=$null;listed=$null;denied=$null;state=$null;measurement=$null;failed=$null;recorded=$null;
            submitted=$null;from_graphics=$null;from_compute=$null;limited=$null;fresh=$null;available=$null;indirect_hits=$null;blocked_boundary=$null;incomplete_roots=$null;
            scans=$null;inspected=$null;elided=$null;marked=$null;proven=$null;narrowed=$null;unmap=$null;
            joins=$null;extra=$null;levels=$null;decoded=$null;trimmed=$null;level_joins=$null;retries=$null}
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
Write-Host "Opt40 queue and storage windows $($rows.Count), asset groups $($assets.Count), asset hitches $($hitches.Count), shader decisions $($variants.Count)."

if ($rows.Count) {
    $normal = @($rows | Where-Object { $_.sampling -eq '0' -and $_.transition -in '0','false' })
    if ($normal.Count) {
        foreach ($col in 'submitted','from_compute','from_graphics','indirect_hits','narrowed','unmap','elided','joins','level_joins','retries','levels','trimmed') {
            $samples = @($normal | Where-Object { $null -ne $_.$col })
            if ($samples.Count) { Write-Host "Non-sampling, non-transition $col = $(($samples | Measure-Object -Property $col -Sum).Sum)" }
        }
    }
}
