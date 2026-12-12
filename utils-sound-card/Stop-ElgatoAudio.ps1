<#
.SYNOPSIS
    Closes Elgato Volume Controller's audio processes before a bench session.

.DESCRIPTION
    Elgato's ElgatoAudioControlServer has crashed in WindowsAudioRouterApi.dll right after
    Windows Audio hung (2026-11-29, 2026-12-07), and the bench ran without hangs once it was
    closed (2026-12-02). See docs/STATUS.md, "Windows Audio block".

    The watcher restarts the server, so the watcher is stopped first, then the server.
    Elgato comes back at the next login (the "Volume Controller SD plugin" Run entry,
    Stream Deck); run this again, or turn that entry off.

.EXAMPLE
    .\Stop-ElgatoAudio.ps1 -WhatIf
    .\Stop-ElgatoAudio.ps1
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param()

$order = 'ElgatoAudioControlServerWatcher', 'ElgatoAudioControlServer'
$found = $false
foreach ($name in $order) {
    foreach ($p in @(Get-Process -Name $name -ErrorAction SilentlyContinue)) {
        $found = $true
        if ($PSCmdlet.ShouldProcess("$($p.Name) (PID $($p.Id))", 'Stop')) {
            Stop-Process -Id $p.Id -Force
            "Stopped $($p.Name) (PID $($p.Id))"
        }
    }
}
if (-not $found) { 'Elgato audio processes are not running.' ; return }

Start-Sleep -Seconds 2
$back = @(Get-Process -Name $order -ErrorAction SilentlyContinue)
if ($back) {
    Write-Warning ("Running again: {0}. Something restarted them (Stream Deck?)." -f (($back | ForEach-Object { "$($_.Name) PID $($_.Id)" }) -join ', '))
} else {
    'Elgato audio processes are closed.'
}
