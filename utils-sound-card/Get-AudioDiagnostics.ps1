<#
.SYNOPSIS
    Read-only health check of the Windows sound system for the modem bench.

.DESCRIPTION
    Changes nothing. Reports:
      - free memory and commit charge (a full commit limit has stopped bench programs);
      - the Windows Audio and Audio Endpoint Builder services, and Windows Audio's recovery actions;
      - the bench programs that are running (Voicemeeter, VARA, Mercury, VarAC, modem-mux) and the
        audio add-ons suspected of hanging Windows Audio (Elgato Volume Controller, Waves MaxxAudio);
      - every sound endpoint and sound driver with its status (Voicemeeter's VM IN/OUT included);
      - Windows Audio crashes (System 7031) and application hangs/crashes (Application 1000/1002),
        with the application log around the latest audio crash;
      - low-memory warnings (Resource-Exhaustion 2004) and recent system clock changes (sleep/resume,
        or a clock set to the wrong date).

    Background: docs/STATUS.md ("Windows Audio block") - Audiosrv hangs after VARA starts, with
    Elgato crashing in WindowsAudioRouterApi.dll; `net start audiosrv` (Repair-WindowsAudio.ps1)
    brings it back.

.PARAMETER Hours
    How far back to look in the event logs. Default 24.

.EXAMPLE
    .\Get-AudioDiagnostics.ps1
    .\Get-AudioDiagnostics.ps1 -Hours 72 | Out-File audio-report.txt
#>
[CmdletBinding()]
param([int] $Hours = 24)

function Short([string] $s, [int] $n = 170) {
    $l = ($s -split "`r?`n")[0]
    if ($l.Length -gt $n) { $l.Substring(0, $n) } else { $l }
}
function Section([string] $t) { ""; "--- $t" }
function Table($rows, [int] $width = 220) { if ($rows) { $rows | Format-Table -AutoSize -Wrap | Out-String -Width $width } else { "  (none)" } }

$since = (Get-Date).AddHours(-$Hours)
$os = Get-CimInstance Win32_OperatingSystem
"Audio diagnostics {0}  (UTC {1}); looking back {2} h" -f (Get-Date), (Get-Date).ToUniversalTime(), $Hours
"Last boot: {0}" -f $os.LastBootUpTime
"Free RAM: {0} MB of {1} MB" -f [int]($os.FreePhysicalMemory / 1024), [int]($os.TotalVisibleMemorySize / 1024)
$used = $os.TotalVirtualMemorySize - $os.FreeVirtualMemory
"Commit: {0} MB used of {1} MB ({2:N0}%)" -f [int]($used / 1024), [int]($os.TotalVirtualMemorySize / 1024), (100 * $used / $os.TotalVirtualMemorySize)

Section "Services"
Table (Get-Service Audiosrv, AudioEndpointBuilder | Select-Object Name, Status, StartType)
"Windows Audio recovery actions:"
(sc.exe qfailure Audiosrv) -match 'RESTART|RESET_PERIOD' | ForEach-Object { "  " + $_.Trim() }

Section "Bench programs and audio add-ons running"
$pattern = '^(voicemeeter.*|VARA.*|mercury.*|VarAC|modem-mux|audiodg|Elgato.*|Waves.*)$'
Table (Get-Process | Where-Object { $_.Name -match $pattern } | Sort-Object Name |
    Select-Object Name, Id, StartTime, @{ n = 'MB'; e = { [int]($_.WorkingSet64 / 1MB) } }, Path)
"  Elgato should be closed for bench sessions (Stop-ElgatoAudio.ps1)."

Section "Sound endpoints"
Table (Get-PnpDevice -Class AudioEndpoint -ErrorAction SilentlyContinue | Sort-Object FriendlyName | Select-Object Status, FriendlyName)
Section "Sound drivers"
Table (Get-PnpDevice -Class MEDIA -ErrorAction SilentlyContinue | Sort-Object FriendlyName | Select-Object Status, FriendlyName)
"  'Unknown' usually means the device is unplugged; 'Error' means a driver problem."

Section "Windows Audio crashes (System 7031)"
$crashes = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; Id = 7031; StartTime = $since } -ErrorAction SilentlyContinue |
    Where-Object { $_.Message -match 'Audio' })
Table ($crashes | Select-Object TimeCreated, @{ n = 'Msg'; e = { Short $_.Message 200 } })
$future = @($crashes | Where-Object { $_.TimeCreated -gt (Get-Date) })
if ($future) { "  Note: {0} event(s) dated in the future: the clock was wrong when they were logged." -f $future.Count }

Section "Application hangs and crashes (Application 1000/1002)"
Table (Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000, 1002; StartTime = $since } -ErrorAction SilentlyContinue |
    Select-Object TimeCreated, Id, @{ n = 'Msg'; e = { Short $_.Message } })

$last = $crashes | Where-Object { $_.TimeCreated -le (Get-Date) } | Select-Object -First 1
if ($last) {
    $t = $last.TimeCreated
    Section ("Warnings and errors 3 min either side of the latest audio crash ({0})" -f $t)
    $around = @()
    foreach ($log in 'Application', 'System') {
        $around += Get-WinEvent -FilterHashtable @{ LogName = $log; StartTime = $t.AddMinutes(-3); EndTime = $t.AddMinutes(3) } -ErrorAction SilentlyContinue |
            Where-Object { $_.Level -le 3 }
    }
    Table ($around | Sort-Object TimeCreated | Select-Object TimeCreated, LogName, Id, ProviderName, @{ n = 'Msg'; e = { Short $_.Message 140 } })
}

Section "Low-memory warnings (Resource-Exhaustion 2004)"
Table (Get-WinEvent -FilterHashtable @{ LogName = 'System'; Id = 2004; StartTime = $since } -ErrorAction SilentlyContinue |
    Select-Object TimeCreated, @{ n = 'Msg'; e = { Short $_.Message 200 } })

Section "Clock changes (sleep/resume shows as a jump)"
Table (Get-WinEvent -FilterHashtable @{ LogName = 'System'; ProviderName = 'Microsoft-Windows-Kernel-General'; Id = 1; StartTime = $since } -ErrorAction SilentlyContinue |
    Select-Object -First 10 TimeCreated, @{ n = 'Msg'; e = { Short $_.Message 200 } })
