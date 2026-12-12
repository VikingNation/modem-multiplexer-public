<#
.SYNOPSIS
    Clears the sound card selections (hardware IDs and device names) from Mercury's mercury.ini.

.DESCRIPTION
    For each Mercury install folder, blanks these keys in the [main] section of mercury.ini:
        input_device, output_device, input_device_name, output_device_name
    They are set to "" so Mercury makes you pick the devices again on its next start.
    Everything else in the file (ports, PTT, ARQ, sound_system, capture_channel, ...) is left untouched.

    A timestamped backup (mercury.ini.YYYYMMDD-HHMMSS.bak) is written next to each file first.
    Line endings (CRLF) are preserved and the file is written as UTF-8 without a BOM.

    Program Files is write-protected, so run this from an elevated (Administrator) PowerShell.
    Close Mercury first, or it may overwrite the file with its old settings when it exits.

.PARAMETER Path
    One or more Mercury install folders. Defaults to both instances.

.PARAMETER NoBackup
    Skip writing the .bak file.

.EXAMPLE
    .\mercury-snd-reset.ps1 -WhatIf      # show what would change
    .\mercury-snd-reset.ps1              # reset both instances
    .\mercury-snd-reset.ps1 -Path 'C:\Program Files\MercuryHF-Instance2'
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string[]] $Path = @(
        'C:\Program Files\MercuryHF',
        'C:\Program Files\MercuryHF-Instance2'
    ),
    [switch] $NoBackup
)

$ErrorActionPreference = 'Stop'
$KeysToClear = @('input_device', 'output_device', 'input_device_name', 'output_device_name')

# Warn (do not kill) if Mercury is running.
$running = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match 'mercury' }
if ($running) {
    Write-Warning ("Mercury appears to be running (PID {0}). Close it first, or it may rewrite mercury.ini on exit." -f (($running.Id) -join ', '))
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$failed = 0

foreach ($dir in $Path) {
    $ini = Join-Path $dir 'mercury.ini'
    Write-Host "`n=== $ini" -ForegroundColor Cyan

    if (-not (Test-Path -LiteralPath $ini -PathType Leaf)) {
        Write-Warning "Not found, skipping."
        $failed++
        continue
    }

    try {
        $text = [System.IO.File]::ReadAllText($ini)
        $nl = if ($text -match "`r`n") { "`r`n" } else { "`n" }
        $lines = $text -split "`r?`n"

        $section = ''
        $changes = 0
        for ($i = 0; $i -lt $lines.Count; $i++) {
            $line = $lines[$i]
            if ($line -match '^\s*\[(.+?)\]\s*$') { $section = $Matches[1].Trim(); continue }
            if ($section -ne 'main') { continue }

            if ($line -match '^\s*([A-Za-z0-9_]+)\s*=\s*(.*)$') {
                $key = $Matches[1]
                $val = $Matches[2]
                if ($KeysToClear -contains $key -and $val.Trim() -ne '""') {
                    Write-Host ("  {0,-20} {1}  ->  """"" -f $key, $val)
                    $lines[$i] = "$key = """""
                    $changes++
                }
            }
        }

        if ($changes -eq 0) {
            Write-Host "  Already clear, nothing to do." -ForegroundColor Green
            continue
        }

        if ($PSCmdlet.ShouldProcess($ini, "Clear $changes sound device setting(s)")) {
            if (-not $NoBackup) {
                $bak = "$ini.{0}.bak" -f (Get-Date -Format 'yyyyMMdd-HHmmss')
                Copy-Item -LiteralPath $ini -Destination $bak
                Write-Host "  Backup: $bak"
            }
            [System.IO.File]::WriteAllText($ini, ($lines -join $nl), $utf8NoBom)
            Write-Host "  Cleared $changes setting(s)." -ForegroundColor Green
        }
    }
    catch [System.UnauthorizedAccessException] {
        Write-Error "  Access denied writing $ini. Re-run this script from an elevated (Run as Administrator) PowerShell." -ErrorAction Continue
        $failed++
    }
    catch {
        Write-Error "  Failed on ${ini}: $($_.Exception.Message)" -ErrorAction Continue
        $failed++
    }
}

if ($failed) { exit 1 }
