# Convert just the Opt05 burst to one row per queue, interval and compute key.
# These are spans from completed lists, not additive frame times across queues.
param([Parameter(Mandatory=$true)][string]$Stem)
$ErrorActionPreference = 'Stop'
$culture = [Globalization.CultureInfo]::InvariantCulture
$spans = @{}
$windows = @{}
$started = $false
$ended = $false
$rows = @(
    foreach ($line in [IO.File]::ReadLines("$Stem.log")) {
        if ($line.Contains('Opt05 GPU sample begin')) { $started = $true }
        if ($line.Contains('Opt05 GPU sample end')) { $ended = $true }
        if ($line -match 'Opt05 GPU spans window=(\d+) queue=(\d+) graphics_ms=([\d.]+) compute_ms=([\d.]+) compute_keys=(\d+) missed=(\d+)') {
            $spans["$($Matches[1])-$($Matches[2])"] = @($Matches[3], $Matches[4], $Matches[5], $Matches[6])
        }
        if ($line -notmatch 'Opt05 GPU title compute window=(\d+) queue=([01]) frames=(\d+) draws=(\d+) missed=(\d+) ms_per_frame(.*)$') { continue }
        $w = [int]$Matches[1]
        $q = [int]$Matches[2]
        $frames = [int]$Matches[3]
        $draws = [int]$Matches[4]
        $names = $Matches[6]
        $data = $spans["$w-$q"]
        if (!$data -or $frames -le 0) { continue }
        $windows[$w] = $true
        $queue = @('graphics', 'compute')[$q]
        $entries = [regex]::Matches($names,'compute ([0-9a-fA-F]{16})\]?\s+([\d.]+) ms \((\d+) stretches\)')
        $rank = 0
        foreach ($entry in $entries) {
            $rank += 1
            [pscustomobject]@{
                window = $w
                queue = $queue
                frames = $frames
                draws = $draws
                rank = $rank
                shader = $entry.Groups[1].Value
                msPerFrame = [double]::Parse($entry.Groups[2].Value, $culture)
                stretches = [int]$entry.Groups[3].Value
                graphicsSpansMs = $data[0]
                computeSpansMs = $data[1]
                computeKeys = $data[2]
                missedMarksAllQueues = $data[3]
            }
        }
    }
)
if (!$started) { Write-Warning 'No timed gameplay window was reached.'; return }
if (!$ended -or $windows.Count -lt 4) { Write-Warning "Partial GPU capture, $($windows.Count)/4 windows with timing data." }
if (!$rows.Count) { Write-Warning 'No compute keys returned. Check the raw GPU sample lines.'; return }
$rows | Export-Csv -NoTypeInformation -Encoding ASCII -LiteralPath "$Stem.gpu.csv"
Write-Host "GPU sample: $($windows.Count)/4 windows, $($rows.Count) compute rows. Keep queues separate. $Stem.gpu.csv"
