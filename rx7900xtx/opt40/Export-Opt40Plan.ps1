# Opt40 runtime evidence. Only compare counter intervals by equal report IDs.
param([Parameter(Mandatory=$true)][string]$Stem,[ValidateSet('0','1')][string]$Analysis='1')
$ErrorActionPreference='Stop'
$buckets=@{}
$render=@{}
$phases=@{'0'='unattributed'}
foreach($key in 'phase','graph','edge','memory','read_ahead') {
    $buckets[$key]=[System.Collections.Generic.List[object]]::new()
}
foreach ($raw in [IO.File]::ReadLines("$Stem.log")) {
    if (!$raw.Contains('Opt40 ')) {continue}
    $line=$raw -replace '\x1b\[[0-9;]*m',''
    if ($line -notmatch '^(\S+Z)\s+.*\bOpt40 (phase|graph|edge|memory|read_ahead|render) (.+)$') {continue}
    $kind=$Matches[2]
    $row=[ordered]@{utc=$Matches[1]}
    foreach($pair in [regex]::Matches($Matches[3],'(?:^| )([a-z_0-9]+)=([a-zA-Z_0-9.-]+)(?= |$)')) {
        $row[$pair.Groups[1].Value]=$pair.Groups[2].Value
    }
    if ($kind -eq 'phase') {
        if($row.window -notmatch '^\d+$' -or $row.id -notmatch '^\d+$') {continue}
        if ($row.id -ne '0' -and $row.name) { $phases[$row.id]=$row.name }
    } elseif ($row.report -notmatch '^\d+$') {continue}
    if ($kind -eq 'render') {$render[$row.report]=[pscustomobject]$row; continue}
    if ($kind -eq 'graph') {
        $row['truncated']=([long]$row.skipped + [long]$row.overflow + [long]$row.dropped_edges -gt 0)
        $row['top_subset']=([long]$row.shown -lt [long]$row.keys)
    }
    $buckets[$kind].Add([pscustomobject]$row)
}
foreach ($key in $buckets.Keys) {
    if ($buckets[$key].Count) {
        $buckets[$key] | Export-Csv -LiteralPath "$Stem.$key.csv" -Encoding UTF8 -NoTypeInformation
    }
}
if ($Analysis -eq '0') {return}
function Resolve-PhaseName([string]$id) {
    if ($phases.ContainsKey($id)) {return $phases[$id]}
    return "phase_$id"
}
# Each graph report contains up to 48 most frequent edges. These are
# observations in submission order, never proof of a stall or safe reordering.
$edges=@{}
foreach ($e in $buckets.edge) {
    if ($e.hazard -notin 'raw','war','waw' -or $e.count -notmatch '^\d+$') {continue}
    $key=$e.src,$e.dst,$e.sq,$e.dq,$e.resource -join '/'
    if (!$edges.ContainsKey($key)) {
        $edges[$key]=[pscustomobject][ordered]@{
            src=$e.src; source=(Resolve-PhaseName $e.src); dst=$e.dst; destination=(Resolve-PhaseName $e.dst)
            sq=$e.sq; dq=$e.dq; cross=($e.sq -ne $e.dq); resource=$e.resource
            raw=0L; war=0L; waw=0L; observations=0L
        }
    }
    $record=$edges[$key]
    $field=$e.hazard
    $record.$field += [long]$e.count
    $record.observations += [long]$e.count
}
if ($edges.Count) {
    $edges.Values | Sort-Object -Property observations -Descending | Export-Csv -LiteralPath "$Stem.dependencies.csv" -Encoding UTF8 -NoTypeInformation
}
# Stable and diagnostic samples remain separate. A peak is never a byte delta.
$summary=[System.Collections.Generic.List[object]]::new()
$reads=@{}
foreach($entry in $buckets.read_ahead) { $reads[$entry.report]=$entry }
foreach ($m in $buckets.memory) {
    $r=$render[$m.report]
    $io=$reads[$m.report]
    $frames=[int]$r.frames
    $traffic=[long]$m.heap + [long]$m.object + [long]$m.taken + [long]$m.pieces
    $summary.Add([pscustomobject][ordered]@{
        report=$m.report; utc=$m.utc; frames=$r.frames; draws=$r.draws; sampling=$r.sampling; transition=$r.transition
        copyMiBPerFrame=$(if ($frames -gt 0) {[math]::Round($traffic/1MB/$frames,4)})
        backWaitMsPerFrame=$(if ($frames -gt 0) {[math]::Round([double]$m.back_us/1000/$frames,5)})
        waits=$m.waits; orders=$m.orders; covered=$m.covered; pressure=$m.pressure
        usedMiB=$(if ([long]$m.budget) {[math]::Round([long]$m.used/1MB,1)})
        budgetMiB=$(if ([long]$m.budget) {[math]::Round([long]$m.budget/1MB,1)})
        limitMiB=$(if ([long]$m.last_limit) {[long]$m.last_limit/1MB})
        mirrorMiB=[math]::Round([long]$m.live/1MB,2); beforeMiB=[math]::Round([long]$m.before/1MB,2)
        promoted=$m.promoted; arena=$m.arena; fallback=$m.fallback
        reverse=$m.reverse; folded=$m.folded; slots=$m.slots
        queued=$io.queued; warmed=$io.warmed; reused=$io.reused; skipped=$io.skipped; errors=$io.errors
    })
}
if ($summary.Count) {
    $summary | Export-Csv -LiteralPath "$Stem.summary.csv" -Encoding UTF8 -NoTypeInformation
}
$truncated=@($buckets.graph | Where-Object truncated).Count
Write-Host "Opt40 phase rows $($buckets.phase.Count), graph intervals $($buckets.graph.Count) (truncated $truncated), observed dependency groups $($edges.Count), memory intervals $($summary.Count)."
foreach ($key in 'promoted','arena','fallback','covered','reverse','folded','slots','queued','warmed','reused','skipped','errors') {
    if ($summary.Count) {Write-Host "$key = $(($summary | Measure-Object -Property $key -Sum).Sum)"}
}
