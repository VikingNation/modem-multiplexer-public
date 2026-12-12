<#
.SYNOPSIS
    Clears Mercury's sound card selections, then starts Mercury. One instance for normal use,
    two with -Loopback for bench testing.

.DESCRIPTION
    Mercury started with the VB-Audio (Voicemeeter) devices still saved in its mercury.ini has
    crashed the Windows Audio service. This launcher avoids that:

      1. Refuses to touch an instance that is already running (it would rewrite its INI on exit).
      2. Clears input_device, output_device, input_device_name and output_device_name in each
         instance's mercury.ini, using mercury-snd-reset.ps1 (a timestamped .bak is kept).
         Program Files is write-protected, so this one step runs elevated: one UAC prompt for
         all instances. The same elevated step starts the Windows Audio service if it is stopped.
      3. Starts Mercury normally (not elevated), one instance at a time, a few seconds apart.

    Then pick the sound devices again in each Mercury window.

.PARAMETER Instance
    1 = C:\Program Files\MercuryHF (the normal install), 2 = C:\Program Files\MercuryHF-Instance2
    (the second station on a loopback bench). Default: 1.

.PARAMETER Loopback
    Start both instances, 1 and 2, for two stations on one PC (pairs with mux.loopback.toml).

.PARAMETER Exe
    mercury-ui.exe (the window, default) or mercury.exe (no window).

.PARAMETER DelaySeconds
    Pause between starting the instances. Default 5.

.PARAMETER NoReset
    Start Mercury without clearing the sound card settings.

.EXAMPLE
    .\Start-Mercury.ps1                 # reset and start Mercury (one station)
    .\Start-Mercury.ps1 -Loopback       # both instances, for the loopback bench
    .\Start-Mercury.ps1 -Instance 2     # only the second instance
    .\Start-Mercury.ps1 -WhatIf         # show what would happen
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [ValidateSet(1, 2)] [int[]] $Instance = @(1),
    [switch] $Loopback,
    [ValidateSet('mercury-ui.exe', 'mercury.exe')] [string] $Exe = 'mercury-ui.exe',
    [int] $DelaySeconds = 5,
    [switch] $NoReset
)

$ErrorActionPreference = 'Stop'
$Folders = @{
    1 = 'C:\Program Files\MercuryHF'
    2 = 'C:\Program Files\MercuryHF-Instance2'
}
$ResetScript = Join-Path $PSScriptRoot 'mercury-snd-reset.ps1'
if ($Loopback) { $Instance = @(1, 2) }

function Get-MercuryProcess([string] $dir) {
    Get-Process -ErrorAction SilentlyContinue |
        Where-Object { $_.ProcessName -match '^mercury' -and $_.Path -and $_.Path.StartsWith($dir + '\', 'OrdinalIgnoreCase') }
}

# 1. Which instances can be started?
$todo = @()
foreach ($n in $Instance) {
    $dir = $Folders[$n]
    $exePath = Join-Path $dir $Exe
    if (-not (Test-Path -LiteralPath $exePath)) {
        Write-Warning "Instance ${n}: $exePath not found, skipping."
        continue
    }
    $running = @(Get-MercuryProcess $dir)
    if ($running) {
        Write-Warning ("Instance ${n} is already running ({0}). Close it first, then run this again." -f
            (($running | ForEach-Object { "$($_.ProcessName) PID $($_.Id)" }) -join ', '))
        continue
    }
    $todo += [pscustomobject]@{ N = $n; Dir = $dir; Exe = $exePath }
}
if (-not $todo) { Write-Host 'Nothing to start.'; exit 1 }

# 2. Clear the sound card settings (and start Windows Audio if needed) in one elevated step.
$audioStopped = (Get-Service Audiosrv).Status -ne 'Running'
if ($audioStopped) { Write-Warning 'The Windows Audio service is not running; it will be started.' }

if ((-not $NoReset -or $audioStopped) -and $PSCmdlet.ShouldProcess(($todo.Dir -join ', '), 'Clear sound card settings')) {
    if (-not (Test-Path -LiteralPath $ResetScript)) { throw "Not found: $ResetScript" }
    $paths = ($todo | ForEach-Object { "'" + $_.Dir.Replace("'", "''") + "'" }) -join ','
    $cmd = @()
    if ($audioStopped) { $cmd += 'Start-Service Audiosrv' }
    if (-not $NoReset) { $cmd += "& '$($ResetScript.Replace("'", "''"))' -Path $paths" }
    $cmd += "if (`$LASTEXITCODE) { Read-Host 'Resetting failed. Press Enter to close' }"
    $cmd += 'exit $LASTEXITCODE'
    $script = ($cmd -join '; ')

    $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).
        IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if ($isAdmin) {
        & powershell -NoProfile -ExecutionPolicy Bypass -Command $script
        $code = $LASTEXITCODE
    }
    else {
        Write-Host 'Asking for administrator rights to edit mercury.ini in Program Files...'
        $p = Start-Process powershell -Verb RunAs -Wait -PassThru -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-Command', $script)
        $code = $p.ExitCode
    }
    if ($code -ne 0) { throw "Resetting the sound card settings failed (exit code $code). Mercury was not started." }
    Write-Host 'Sound card settings cleared.' -ForegroundColor Green
}

if ((Get-Service Audiosrv).Status -ne 'Running') {
    throw 'The Windows Audio service is still not running. Mercury was not started.'
}

# 3. Start each instance, not elevated, a few seconds apart.
$first = $true
foreach ($t in $todo) {
    if (-not $first -and $DelaySeconds -gt 0) { Start-Sleep -Seconds $DelaySeconds }
    $first = $false
    if ($PSCmdlet.ShouldProcess($t.Exe, 'Start')) {
        $p = Start-Process -FilePath $t.Exe -WorkingDirectory $t.Dir -PassThru
        Write-Host ("Started instance {0}: {1} (PID {2})" -f $t.N, $t.Exe, $p.Id) -ForegroundColor Green
    }
}
Write-Host 'Now choose the sound devices again in each Mercury window.'
