<#
.SYNOPSIS
    Starts the Modem Multiplexer (modem-mux.exe) with a configuration file.

.DESCRIPTION
    Finds modem-mux.exe next to this script (a distributed copy) or in target\release (a
    build from source) and runs it in this window, so its log shows here. Ctrl+C, or Shut down
    on the status page, stops it.

    Without -Config it asks for the configuration file, listing the .toml files in this
    script's folder: type a number from the list or a file name, or press Enter for mux.toml.

    A relative file name is taken from this script's folder. If the file isn't there, the mux
    opens the setup wizard in the browser to make it.

.PARAMETER Config
    The configuration file. Without it, the script asks (Enter: mux.toml).

.PARAMETER Check
    Check the configuration, print the port plan and exit (the mux's --check).

.PARAMETER Exe
    The program to run, if it isn't next to this script or in target\release.

.EXAMPLE
    .\Start-Mux.ps1                       # asks which configuration file (Enter: mux.toml)
    .\Start-Mux.ps1 -Config mux-n0call.toml
    .\Start-Mux.ps1 -Config mux.toml -Check   # check mux.toml and show the ports
#>
[CmdletBinding()]
param(
    [string]$Config,
    [switch]$Check,
    [string]$Exe
)

$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot

if (-not $Exe) {
    $Exe = @(
        (Join-Path $here 'modem-mux.exe'),
        (Join-Path $here 'target\release\modem-mux.exe')
    ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    if (-not $Exe) {
        Write-Error "modem-mux.exe not found next to this script or in target\release. Build it with 'cargo build --release', or give -Exe."
    }
} elseif (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) {
    Write-Error "$Exe is not there."
}

if (-not $Config) {
    # Only mux configurations (not Cargo.toml and the like).
    $files = @(Get-ChildItem -LiteralPath $here -Filter *.toml -File | Sort-Object Name |
        Where-Object { Select-String -LiteralPath $_.FullName -Quiet -Pattern '^\s*\[(\[station\]|\[instance\]|web|log)\]' })
    if ($files) {
        Write-Host "Configuration files in ${here}:"
        for ($i = 0; $i -lt $files.Count; $i++) { Write-Host ("  {0}. {1}" -f ($i + 1), $files[$i].Name) }
    }
    $answer = (Read-Host 'Configuration file (a number, a file name, or Enter for mux.toml)').Trim().Trim('"')
    if (-not $answer) {
        $Config = 'mux.toml'
    } elseif ($answer -match '^\d+$' -and [int]$answer -ge 1 -and [int]$answer -le $files.Count) {
        $Config = $files[[int]$answer - 1].Name
    } else {
        $Config = $answer
        if (-not [System.IO.Path]::GetExtension($Config)) { $Config += '.toml' }
    }
}

if (-not [System.IO.Path]::IsPathRooted($Config)) {
    $Config = Join-Path $here $Config
}
if (-not (Test-Path -LiteralPath $Config) -and -not $Check) {
    Write-Host "$Config isn't there yet: the setup wizard opens in the browser to make it."
}

$muxArgs = @('-c', $Config)
if ($Check) { $muxArgs += '--check' }

Write-Host "Starting: `"$Exe`" $($muxArgs -join ' ')"
# From the script's folder, so the log folder in the configuration lands beside it.
Push-Location $here
try {
    & $Exe @muxArgs
    $code = $LASTEXITCODE
} finally {
    Pop-Location
}
if ($code) { Write-Host "modem-mux exited with code $code." -ForegroundColor Yellow }
exit $code
