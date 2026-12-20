<#
.SYNOPSIS
    Brings Windows Audio back after a hang or crash, without a reboot.

.DESCRIPTION
    After repeated hangs Windows can leave the Windows Audio service (Audiosrv) STOPPED; on
    2026-12-07 `net start audiosrv` from an admin prompt brought the sound system back.
    This script does the same, more carefully:

      1. If Windows Audio is stuck stopping or starting (STOP_PENDING / START_PENDING, seen
         2026-12-19: a hung Windows Audio never finishes stopping, so a plain restart waits
         forever), or with -Restart does not stop within -TimeoutSec, ends the svchost process
         it runs in (only when that process hosts nothing but Windows Audio).
      2. Starts Audio Endpoint Builder (Windows Audio depends on it) if it is stopped.
      3. Starts Windows Audio if it is stopped. With -Restart, restarts it even if running
         (use when sound is stuck but the service still shows Running).
      4. Waits for both to report Running and lists the Voicemeeter endpoints.

    Starting services needs an elevated (Administrator) PowerShell; without it the script
    says so and changes nothing.

    Afterwards: Voicemeeter > Menu > Restart Audio Engine, then restart the modems (VARA,
    Mercury), whose sound devices are lost when the service goes. A VARA started during a hang
    never answers on its TCP ports.

.PARAMETER Restart
    Restart Windows Audio even when it is running.

.PARAMETER TimeoutSec
    How long to wait for Windows Audio to stop before ending its process. Default 10.

.EXAMPLE
    .\Repair-WindowsAudio.ps1 -WhatIf
    .\Repair-WindowsAudio.ps1
    .\Repair-WindowsAudio.ps1 -Restart
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [switch] $Restart,
    [int] $TimeoutSec = 10
)

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)

# Programs that were opening a sound card at every Windows Audio crash of 2026-12-19.
$suspects = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^aether' }
if ($suspects) {
    Write-Warning ("Aether is running ({0}). Close it first: Windows Audio hung each time it opened a Voicemeeter device." -f
        (($suspects | ForEach-Object { "$($_.ProcessName) $($_.Id)" }) -join ', '))
}

$svc = Get-Service Audiosrv, AudioEndpointBuilder
$svc | Format-Table Name, Status -AutoSize | Out-String
$need = @($svc | Where-Object Status -ne 'Running')
if (-not $need -and -not $Restart) { 'Both audio services are running; nothing to do (use -Restart to restart Windows Audio).'; return }
if (-not $admin) { Write-Warning 'Run this from an elevated (Administrator) PowerShell to start or restart the audio services.'; return }

# End the process Windows Audio runs in, if it hosts nothing else. Returns $true if ended.
function Stop-HungAudiosrv {
    $wmi = Get-CimInstance Win32_Service -Filter "Name='Audiosrv'"
    $procId = [int]$wmi.ProcessId
    if ($procId -eq 0) { return $true }   # no process: already gone
    $others = @(Get-CimInstance Win32_Service -Filter "ProcessId=$procId" | Where-Object Name -ne 'Audiosrv')
    if ($others) {
        Write-Warning ("Windows Audio shares process {0} with {1}; not ending it. Reboot instead." -f $procId, ($others.Name -join ', '))
        return $false
    }
    if (-not $PSCmdlet.ShouldProcess("svchost $procId (Windows Audio)", 'End hung process')) { return $false }
    Stop-Process -Id $procId -Force -ErrorAction Stop
    "Ended hung Windows Audio process $procId"
    $deadline = (Get-Date).AddSeconds(15)
    while ((Get-Service Audiosrv).Status -ne 'Stopped' -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    return ((Get-Service Audiosrv).Status -eq 'Stopped')
}

$a = Get-Service Audiosrv
if ($a.Status -in 'StopPending', 'StartPending', 'PausePending', 'ContinuePending') {
    "Windows Audio is stuck ($($a.Status))."
    if (-not (Stop-HungAudiosrv)) { Write-Warning 'Windows Audio could not be stopped.'; return }
} elseif ($Restart -and $a.Status -eq 'Running') {
    if ($PSCmdlet.ShouldProcess('Audiosrv', 'Stop service')) {
        # Ask it to stop without waiting (Stop-Service would wait forever on a hung service).
        & sc.exe stop Audiosrv | Out-Null
        try { (Get-Service Audiosrv).WaitForStatus('Stopped', [TimeSpan]::FromSeconds($TimeoutSec)); 'Stopped Audiosrv' }
        catch {
            "Windows Audio did not stop within $TimeoutSec s."
            if (-not (Stop-HungAudiosrv)) { Write-Warning 'Windows Audio could not be stopped.'; return }
        }
    }
}

foreach ($name in 'AudioEndpointBuilder', 'Audiosrv') {
    $s = Get-Service $name
    if ($s.Status -eq 'Stopped') {
        if ($PSCmdlet.ShouldProcess($name, 'Start service')) {
            try { Start-Service $name -ErrorAction Stop; "Started $name" }
            catch { Write-Warning "Could not start ${name}: $($_.Exception.Message)" }
        }
    } elseif ($s.Status -ne 'Running') {
        Write-Warning "$name is $($s.Status); not touched."
    }
}

foreach ($name in 'AudioEndpointBuilder', 'Audiosrv') {
    try { (Get-Service $name).WaitForStatus('Running', [TimeSpan]::FromSeconds(20)) }
    catch { Write-Warning "$name did not reach Running within 20 s." }
}
Get-Service Audiosrv, AudioEndpointBuilder | Format-Table Name, Status -AutoSize | Out-String
'Voicemeeter endpoints:'
Get-PnpDevice -Class AudioEndpoint -ErrorAction SilentlyContinue | Where-Object FriendlyName -match 'VB-Audio' |
    Sort-Object FriendlyName | Format-Table Status, FriendlyName -AutoSize | Out-String -Width 120
'Next: Voicemeeter > Menu > Restart Audio Engine, then restart the modems and pick their devices.'
'Note: after its third crash in a day Windows waits 3 minutes before restarting Windows Audio;'
'      run this script instead of waiting. Windows Audio crashes today:'
Get-WinEvent -FilterHashtable @{ LogName = 'System'; Id = 7031; StartTime = (Get-Date).Date } -ErrorAction SilentlyContinue |
    Where-Object Message -match 'Windows Audio' | ForEach-Object { '        ' + $_.TimeCreated }
