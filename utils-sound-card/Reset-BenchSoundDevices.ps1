<#
.SYNOPSIS
    Blanks the saved sound devices in the bench modems' settings files (Aether, Data2G, Mercury, VARA).

.DESCRIPTION
    A modem that starts with a VB-Audio (Voicemeeter) device saved can hang Windows Audio while
    it opens the device (seen with Aether 0.3.0-beta.18 on 2026-12-19: every Windows Audio crash
    came at the second aetherd opened its card). This clears the devices so each modem starts
    with none; pick them again in the modem once it is up and Voicemeeter is running.

    Files and keys cleared:
      Aether   %APPDATA%\aether-hf\station.toml and radios\<n>\station.toml
               [audio] input, output                      -> ""
      Data2G   %LOCALAPPDATA%\Data2G\*.conf
               input_device, output_device                -> (empty)
      Mercury  C:\Program Files\MercuryHF*\mercury.ini     (needs Administrator)
               [main] input_device, output_device,
                      input_device_name, output_device_name -> ""
      VARA     C:\VARA-4.9.3-20261130\VARA.ini
               [Soundcard] Input Device Name, Output Device Name -> (empty)

    Nothing else in the files changes (ports, callsigns, PTT...). Each changed file gets a dated
    backup (<file>.<yyyyMMdd-HHmmss>.bak) next to it. Line endings are kept; files are written
    as UTF-8 without a BOM, except VARA.ini, whose other bytes are kept as they are.

    Close the modems first: they save their settings on exit and would put the devices back.
    Other VARA and VARA FM folders: use .\Reset-VaraAudio.ps1.

.PARAMETER Modem
    Which modems to reset. Default: Aether, Data2G, Mercury, Vara.

.PARAMETER NoBackup
    Skip the .bak copies.

.EXAMPLE
    .\Reset-BenchSoundDevices.ps1 -WhatIf          # show what would change
    .\Reset-BenchSoundDevices.ps1                  # all four (Mercury needs Administrator)
    .\Reset-BenchSoundDevices.ps1 -Modem Aether    # only Aether's radios
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [ValidateSet('Aether', 'Data2G', 'Mercury', 'Vara')]
    [string[]] $Modem = @('Aether', 'Data2G', 'Mercury', 'Vara'),
    [switch] $NoBackup
)

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$latin1 = [System.Text.Encoding]::GetEncoding(28591)   # keeps every byte of VARA.ini unchanged
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$script:changed = 0
$script:failed = 0

# Clear keys in one file.
#   $Section: only keys under this [section] ('' = any section)
#   $Format:  'quoted' writes key = ""   'bare' writes key=
function Reset-File {
    param([string] $File, [string] $Section, [string[]] $Keys, [string] $Format,
          [System.Text.Encoding] $Encoding = $utf8NoBom)

    Write-Host "`n=== $File" -ForegroundColor Cyan
    if (-not (Test-Path -LiteralPath $File -PathType Leaf)) {
        Write-Host "  not found, skipped" -ForegroundColor Yellow
        return
    }
    try {
        $text = [System.IO.File]::ReadAllText($File, $Encoding)
        $nl = if ($text -match "`r`n") { "`r`n" } else { "`n" }
        $lines = $text -split "`r?`n"
        $current = ''
        $n = 0
        for ($i = 0; $i -lt $lines.Count; $i++) {
            if ($lines[$i] -match '^\s*\[([^\]]+)\]\s*$') { $current = $Matches[1].Trim(); continue }
            if ($Section -and $current -ne $Section) { continue }
            if ($lines[$i] -match '^(\s*)([A-Za-z0-9_][A-Za-z0-9_ ]*?)(\s*)=\s*(.*?)\s*$') {
                $indent, $key, $val = $Matches[1], $Matches[2], $Matches[4]
                if ($Keys -notcontains $key) { continue }
                $blank = if ($Format -eq 'quoted') { '""' } else { '' }
                if ($val -eq $blank) { continue }
                Write-Host ("  {0,-20} {1}  ->  {2}" -f $key, $val, $(if ($blank) { $blank } else { '(empty)' }))
                $lines[$i] = if ($Format -eq 'quoted') { "$indent$key = `"`"" } else { "$indent$key=" }
                $n++
            }
        }
        if ($n -eq 0) { Write-Host "  already clear" -ForegroundColor Green; return }
        if ($PSCmdlet.ShouldProcess($File, "Clear $n sound device setting(s)")) {
            if (-not $NoBackup) {
                Copy-Item -LiteralPath $File -Destination "$File.$stamp.bak" -ErrorAction Stop
                Write-Host "  backup: $File.$stamp.bak"
            }
            [System.IO.File]::WriteAllText($File, ($lines -join $nl), $Encoding)
            Write-Host "  cleared $n setting(s)" -ForegroundColor Green
            $script:changed++
        }
    }
    catch [System.UnauthorizedAccessException] {
        Write-Host "  ACCESS DENIED: run this from an Administrator PowerShell" -ForegroundColor Red
        $script:failed++
    }
    catch {
        Write-Host "  FAILED: $($_.Exception.Message)" -ForegroundColor Red
        $script:failed++
    }
}

# Warn about running modems (they rewrite their settings on exit). Not stopped here.
$patterns = @{ Aether = '^aether'; Data2G = '^data2g'; Mercury = '^mercury'; Vara = '^vara(?!c)' }
foreach ($m in $Modem) {
    $p = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match $patterns[$m] }
    if ($p) {
        Write-Host ("WARNING: {0} is running ({1}). Close it first or it may put its devices back." -f $m,
            (($p | ForEach-Object { "$($_.ProcessName) $($_.Id)" }) -join ', ')) -ForegroundColor Yellow
    }
}

if ($Modem -contains 'Aether') {
    $root = Join-Path $env:APPDATA 'aether-hf'
    $files = @(Join-Path $root 'station.toml')
    $radios = Join-Path $root 'radios'
    if (Test-Path -LiteralPath $radios) {
        $files += Get-ChildItem -LiteralPath $radios -Directory |
                  ForEach-Object { Join-Path $_.FullName 'station.toml' } |
                  Where-Object { Test-Path -LiteralPath $_ }
    }
    foreach ($f in $files) { Reset-File -File $f -Section 'audio' -Keys @('input', 'output') -Format 'quoted' }
}

if ($Modem -contains 'Data2G') {
    $dir = Join-Path $env:LOCALAPPDATA 'Data2G'
    $files = @(Get-ChildItem -LiteralPath $dir -Filter '*.conf' -File -ErrorAction SilentlyContinue)
    if (-not $files) { Write-Host "`n=== $dir`n  no .conf files found" -ForegroundColor Yellow }
    foreach ($f in $files) { Reset-File -File $f.FullName -Section '' -Keys @('input_device', 'output_device') -Format 'bare' }
}

if ($Modem -contains 'Mercury') {
    $dirs = @(Get-ChildItem -Path 'C:\Program Files' -Directory -Filter 'MercuryHF*' -ErrorAction SilentlyContinue)
    foreach ($d in $dirs) {
        Reset-File -File (Join-Path $d.FullName 'mercury.ini') -Section 'main' -Format 'quoted' `
            -Keys @('input_device', 'output_device', 'input_device_name', 'output_device_name')
    }
}

if ($Modem -contains 'Vara') {
    Reset-File -File 'C:\VARA-4.9.3-20261130\VARA.ini' -Section 'Soundcard' -Format 'bare' -Encoding $latin1 `
        -Keys @('Input Device Name', 'Output Device Name')
}

Write-Host "`nDone: $script:changed file(s) changed, $script:failed failed." -ForegroundColor Cyan
Write-Host "Next: start Voicemeeter (Menu > Restart Audio Engine), then each modem, and pick its devices:"
Write-Host "  N0CALL: input VM OUT B1, output VM IN 2    N1CALL: input VM OUT B2, output VM IN 1"
if ($script:failed) { exit 1 }
