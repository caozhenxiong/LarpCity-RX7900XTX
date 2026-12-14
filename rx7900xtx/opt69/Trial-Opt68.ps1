# Only explicit, unscored FSR experiments use a scratch copy. The default
# Opt69 profile never edits the settings or changes its FSR version.
function New-Opt68Experiment {
    param([string]$Source, [string]$Destination,
          [ValidateSet('Quality','Balanced','Fsr316','Fsr234')][string]$Name)
    # Get-Trial67Data recursively enumerates its input after creating the
    # destination. Keep the scratch directory entirely outside that tree.
    $Source = (Get-Item -LiteralPath $Source -Force -ErrorAction Stop).FullName
    $Destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
    $prefix = $Source.TrimEnd('\') + '\'
    if (($Destination.TrimEnd('\') + '\').StartsWith($prefix,[StringComparison]::OrdinalIgnoreCase)) {
        throw 'Opt68 scratch data cannot be inside its source.'
    }
    $rows = @(Get-Trial67Data $Source)
    if (!($rows -match '^7952987A/saves/')) { throw 'No saved game for an Opt68 experiment.' }
    $before = Get-Trial67Digest $rows
    $copy = Get-Trial67Digest @(Get-Trial67Data $Source $Destination)
    if ($copy -cne $before) { throw 'Opt68 inputs changed during copy.' }
    $ini = Join-Path $Destination '7952987A\settings.ini'
    # ISO-8859-1 maps every byte to itself. Preserve encoding and line endings.
    $codec = [Text.Encoding]::GetEncoding(28591)
    $text = $codec.GetString([IO.File]::ReadAllBytes($ini))
    foreach ($wanted in 'upscaler=fsr','resolution=3840x2160','upscaler_mode=quality','hdr=on','frame_generation=off') {
        $key,$value = $wanted.Split('=')
        $rx = [regex]("(?im)^[ \t]*$key[ \t]*=[ \t]*([^\s]+)[ \t]*\r?$")
        $entries = $rx.Matches($text)
        if ($entries.Count -ne 1 -or $entries[0].Groups[1].Value -ne $value) {
            throw "Opt68 experiment requires original $wanted."
        }
        if ($key -eq 'upscaler_mode' -and $Name -eq 'Balanced') {
            $match = $entries[0].Groups[1]
            $text = $text.Remove($match.Index,$match.Length).Insert($match.Index,'balanced')
        }
    }
    if ($Name -eq 'Balanced') { [IO.File]::WriteAllBytes($ini,$codec.GetBytes($text)) }
    $before
}
