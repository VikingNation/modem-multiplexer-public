<#
.SYNOPSIS
    Blanks the Input/Output sound device settings in VARA / VARA FM config files.

.DESCRIPTION
    For each folder listed below, opens VARA.ini (HF) or VARAFM.ini (FM) and
    clears the value after "=" on the "Input Device Name" and
    "Output Device Name" lines. A timestamped .bak copy is made first.
    VARA must be closed, or it will rewrite the INI on exit.
#>

$Folders = @(
    'C:\VARA',
    'C:\VARA-Instance2',
    'C:\VARA_v4.9.1',
    'C:\VARA_v4.9.1 - Instance 2',
    'C:\VARA-4.9.2',
    'C:\VARA-4.9.2-Instance2',
    'C:\VARA-4.9.3',
    'C:\VARA-4.9.3-20261130',
    'C:\VARA FM',
    'C:\VARA FM (4.4.1)',
    'C:\VARA FM (4.4.1) - Instance 2',
    'C:\VARA FM - Instance2',
    'C:\VARA FM - N0CALL (4.4.3)',
    'C:\VARA FM - N1CALL (4.4.3)'
)

$IniNames = @('VARA.ini', 'VARAFM.ini')
$Keys     = @('Input Device Name', 'Output Device Name')

# Latin-1 round-trips every byte unchanged, so the file's encoding is preserved.
$Enc = [System.Text.Encoding]::GetEncoding(28591)

# Warn if VARA is running - it saves its settings on exit and would undo this.
$running = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^VARA' }
if ($running) {
    Write-Host "WARNING: VARA is running ($($running.ProcessName -join ', ')). Close it first or changes may be overwritten." -ForegroundColor Yellow
    $answer = Read-Host "Continue anyway? (y/N)"
    if ($answer -notmatch '^[yY]') { Write-Host "Aborted."; return }
}

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$ok = 0; $fail = 0

foreach ($folder in $Folders) {
    Write-Host "`n[$folder]" -ForegroundColor Cyan

    if (-not (Test-Path -LiteralPath $folder)) {
        Write-Host "  SKIPPED - folder not found" -ForegroundColor Yellow
        $fail++; continue
    }

    $ini = $IniNames | ForEach-Object { Join-Path $folder $_ } |
           Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $ini) {
        Write-Host "  SKIPPED - no VARA.ini / VARAFM.ini found" -ForegroundColor Yellow
        $fail++; continue
    }

    try {
        Copy-Item -LiteralPath $ini -Destination "$ini.$stamp.bak" -ErrorAction Stop
        Write-Host "  Backup  : $ini.$stamp.bak"

        $text    = [System.IO.File]::ReadAllText($ini, $Enc)
        $newline = if ($text -match "`r`n") { "`r`n" } else { "`n" }
        $lines   = $text -split "`r?`n"

        foreach ($key in $Keys) {
            $pattern = '^\s*' + [regex]::Escape($key) + '\s*='
            $found = $false
            for ($i = 0; $i -lt $lines.Count; $i++) {
                if ($lines[$i] -match $pattern) {
                    $old = ($lines[$i] -split '=', 2)[1]
                    $lines[$i] = "$key="
                    $found = $true
                    if ($old) { Write-Host "  Cleared : $key (was '$old')" -ForegroundColor Green }
                    else      { Write-Host "  OK      : $key (already blank)" -ForegroundColor DarkGreen }
                }
            }
            if (-not $found) { Write-Host "  MISSING : '$key' not in file" -ForegroundColor Yellow }
        }

        [System.IO.File]::WriteAllText($ini, ($lines -join $newline), $Enc)
        Write-Host "  DONE    : $ini" -ForegroundColor Green
        $ok++
    }
    catch {
        Write-Host "  FAILED  : $($_.Exception.Message)" -ForegroundColor Red
        $fail++
    }
}

Write-Host "`nFinished: $ok updated, $fail skipped/failed." -ForegroundColor Cyan
