<#
.SYNOPSIS
    Brings Windows Audio back after a hang or crash, without a reboot.

.DESCRIPTION
    After repeated hangs Windows can leave the Windows Audio service (Audiosrv) STOPPED; on
    2026-12-07 `net start audiosrv` from an admin prompt brought the sound system back.
    This script does the same, more carefully:

      1. Starts Audio Endpoint Builder (Windows Audio depends on it) if it is stopped.
      2. Starts Windows Audio if it is stopped. With -Restart, restarts it even if running
         (use when sound is stuck but the service still shows Running).
      3. Waits for both to report Running and lists the Voicemeeter endpoints.

    Starting services needs an elevated (Administrator) PowerShell; without it the script
    says so and changes nothing.

    Afterwards: Voicemeeter > Menu > Restart Audio Engine, then restart the modems (VARA,
    Mercury), whose sound devices are lost when the service goes. A VARA started during a hang
    never answers on its TCP ports.

.PARAMETER Restart
    Restart Windows Audio even when it is running.

.EXAMPLE
    .\Repair-WindowsAudio.ps1 -WhatIf
    .\Repair-WindowsAudio.ps1
    .\Repair-WindowsAudio.ps1 -Restart
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param([switch] $Restart)

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)

$svc = Get-Service Audiosrv, AudioEndpointBuilder
$svc | Format-Table Name, Status -AutoSize | Out-String
$need = @($svc | Where-Object Status -ne 'Running')
if (-not $need -and -not $Restart) { 'Both audio services are running; nothing to do (use -Restart to restart Windows Audio).'; return }
if (-not $admin) { Write-Warning 'Run this from an elevated (Administrator) PowerShell to start or restart the audio services.'; return }

foreach ($name in 'AudioEndpointBuilder', 'Audiosrv') {
    $s = Get-Service $name
    if ($s.Status -ne 'Running') {
        if ($PSCmdlet.ShouldProcess($name, 'Start service')) { Start-Service $name; "Started $name" }
    } elseif ($Restart -and $name -eq 'Audiosrv') {
        if ($PSCmdlet.ShouldProcess($name, 'Restart service')) { Restart-Service $name -Force; "Restarted $name" }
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
'Next: Voicemeeter > Menu > Restart Audio Engine, then restart VARA and Mercury.'
