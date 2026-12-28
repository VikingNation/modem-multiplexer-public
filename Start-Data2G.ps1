<#
.SYNOPSIS
    Starts Data2G for each callsign in a mux configuration, with that callsign's own settings
    file and ports, as the mux does with start_with_mux = true.

.DESCRIPTION
    Reads the Data2G modems ([[station.modem]] with type = "data2g") from the mux configuration
    file and, for each one:

      1. Skips it if something already answers on its command port, or a Data2G is already
         running with its settings file.
      2. If the modem has clear_sound_devices = true in the configuration (or -ClearAudio is
         given), takes input_device and output_device out of its settings file: Data2G can
         hang if a saved sound device misbehaves (seen with VB-Audio loopback), so it starts
         with none and you pick them in its window. The mux does the same before it starts
         Data2G. By default the sound devices are left alone.
      3. Starts it with the program and arguments from the configuration: the wizard writes
         --config "<data2g-CALL-modem-mux.conf>", and the ports are in that file, as VARA's
         and Mercury's are in theirs. A modem with no arguments gets them made up the same way
         (settings file beside Data2G's data2g.conf: next to the program if one is there, else
         %LOCALAPPDATA%\Data2G). It warns if the file's ports aren't the configuration's.
         It adds --kiss-bw 500, so broadcasts stay within 500 Hz, unless the arguments have
         --kiss-bw or --broadcast-mode already, the settings file saves a broadcast mode, or
         data2g_broadcast_mode (in the configuration's [fixups] or the modem's) is "" or a wider mode.

    Before starting anything it checks the Windows Audio service and, if it is stopped, starts
    it (one UAC prompt): a Data2G started without the sound system hangs (Not Responding, no
    window, no answer on its ports) and has to be ended and started again.

.PARAMETER Config
    The mux configuration file (a name without a folder: this script's folder, else
    %APPDATA%\modem-mux). Without it, the script asks (Enter: mux.toml), listing the
    configurations in this script's folder and the profile folder that have a Data2G.

.PARAMETER Station
    Only these callsigns (the [[station]] names). Default: every station with a Data2G.

.PARAMETER ClearAudio
    Take the sound device lines out of every settings file, whatever clear_sound_devices says.

.PARAMETER KeepAudio
    Leave the sound device lines in every settings file, whatever clear_sound_devices says.

.PARAMETER DelaySeconds
    Pause between starting two Data2Gs. Default 3.

.EXAMPLE
    .\Start-Data2G.ps1                                # asks for the configuration file
    .\Start-Data2G.ps1 -Config mux.multi.toml         # every station's Data2G
    .\Start-Data2G.ps1 -Config mux.multi.toml -Station N1CALL
    .\Start-Data2G.ps1 -Config mux.multi.toml -WhatIf # show what would happen
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string] $Config,
    [string[]] $Station,
    [switch] $ClearAudio,
    [switch] $KeepAudio,
    [int] $DelaySeconds = 3
)

$ErrorActionPreference = 'Stop'
if ($ClearAudio -and $KeepAudio) { throw 'Give -ClearAudio or -KeepAudio, not both.' }
$here = $PSScriptRoot

# --- A small reader for the parts of the mux configuration needed here. ---

# A TOML value: 'literal', "basic" (\\ and \" unescaped), a number or true/false; a comment
# after it is dropped.
function ConvertFrom-TomlValue([string] $v) {
    $v = $v.Trim()
    if ($v -match "^'([^']*)'") { return $Matches[1] }
    if ($v -match '^"((?:[^"\\]|\\.)*)"') { return ($Matches[1] -replace '\\(["\\])', '$1') }
    return ($v -replace '\s*#.*$', '').Trim()
}

function Get-Data2GModems([string] $file) {
    $modems = @()
    $stationName = $null
    $m = $null
    $section = ''
    $broadcast = 'n10-qpsk-r1/5' # the mux's default
    foreach ($line in Get-Content -LiteralPath $file) {
        $t = $line.Trim()
        if ($t -eq '' -or $t.StartsWith('#')) { continue }
        if ($t -match '^\[\[\s*station\s*\]\]') { $section = 'station'; $stationName = $null; $m = $null; continue }
        if ($t -match '^\[\[\s*station\.modem\s*\]\]') {
            $section = 'modem'
            $m = [ordered]@{ station = $stationName; name = ''; type = ''; host = '127.0.0.1'; enabled = 'true'
                             cmd_port = ''; kiss_port = ''; program = ''; args = ''; clear_sound_devices = 'false'; broadcast = $null; narrow = $false }
            $modems += $m
            continue
        }
        if ($t -match '^\[\s*fixups\s*\]') { $section = 'fixups'; $m = $null; continue }
        if ($m -and $t -match '^\[\s*station\.modem\.fixups\s*\]') { $section = 'modemfixups'; continue }
        if ($t.StartsWith('[')) { $section = ''; $m = $null; continue }
        if ($t -notmatch '^([A-Za-z0-9_]+)\s*=\s*(.*)$') { continue }
        $key = $Matches[1]; $val = ConvertFrom-TomlValue $Matches[2]
        if ($section -eq 'station' -and $key -eq 'name') { $stationName = $val }
        elseif ($section -eq 'fixups' -and $key -eq 'data2g_broadcast_mode') { $broadcast = $val }
        elseif ($section -eq 'modemfixups' -and $key -eq 'data2g_broadcast_mode') { $m.broadcast = $val }
        elseif ($section -eq 'modem' -and $m.Contains($key)) { $m[$key] = $val }
    }
    # n4 and n10 modes are the ones within 500 Hz (200 and 500 Hz wide).
    foreach ($x in $modems) { $x.narrow = $(if ($null -ne $x.broadcast) { $x.broadcast } else { $broadcast }) -match '^n(4|10)-' }
    $modems | Where-Object { $_.type -eq 'data2g' -and $_.enabled -ne 'false' }
}

# The file after --config in a program's arguments, quotes taken off.
function Get-ConfigArg([string] $args_) {
    if ($args_ -match '--config(?:=|\s+)"([^"]+)"') { return $Matches[1] }
    if ($args_ -match '--config(?:=|\s+)(\S+)') { return $Matches[1] }
    return $null
}

function Test-Port([string] $hostName, [int] $port) {
    $c = New-Object Net.Sockets.TcpClient
    try { return $c.ConnectAsync($hostName, $port).Wait(1000) -and $c.Connected } catch { return $false } finally { $c.Close() }
}

# Takes input_device= and output_device= lines out of a Data2G settings file. True if any were there.
function Remove-AudioDevices([string] $file) {
    $text = [IO.File]::ReadAllText($file)
    $lines = [regex]::Split($text, '(?<=\n)')
    $keep = @($lines | Where-Object { $_ -notmatch '^\s*(input|output)_device=' })
    if ($keep.Count -eq $lines.Count) { return $false }
    $out = -join $keep
    if (-not $text.EndsWith("`n")) { $out = $out.TrimEnd("`r", "`n") }
    [IO.File]::WriteAllText($file, $out, (New-Object Text.UTF8Encoding $false))
    return $true
}

# --- Which configuration file? ---

# Configuration files live in this script's folder or in the profile folder (%APPDATA%\modem-mux).
$profileDir = if ($env:APPDATA) { Join-Path $env:APPDATA 'modem-mux' } else { $here }
$dirs = @($here, $profileDir) | Select-Object -Unique

if (-not $Config) {
    $files = @()
    foreach ($d in $dirs | Where-Object { Test-Path -LiteralPath $_ -PathType Container }) {
        $found = @(Get-ChildItem -LiteralPath $d -Filter *.toml -File | Sort-Object Name |
            Where-Object { Select-String -LiteralPath $_.FullName -Quiet -Pattern '^\s*type\s*=\s*"data2g"' })
        if ($found) {
            Write-Host "Configurations with Data2G in ${d}:"
            foreach ($f in $found) { $files += $f; Write-Host ("  {0}. {1}" -f $files.Count, $f.Name) }
        }
    }
    $answer = (Read-Host 'Configuration file (a number, a file name, or Enter for mux.toml)').Trim().Trim('"')
    if (-not $answer) { $Config = 'mux.toml' }
    elseif ($answer -match '^\d+$' -and [int]$answer -ge 1 -and [int]$answer -le $files.Count) { $Config = $files[[int]$answer - 1].FullName }
    else {
        $Config = $answer
        if (-not [IO.Path]::GetExtension($Config)) { $Config += '.toml' }
    }
}
# A name without a folder: this script's folder if it is there, else the profile folder.
if (-not [IO.Path]::IsPathRooted($Config)) {
    $Config = @($dirs | ForEach-Object { Join-Path $_ $Config } | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf }) + @(Join-Path $profileDir $Config) | Select-Object -First 1
}
if (-not (Test-Path -LiteralPath $Config -PathType Leaf)) { throw "$Config is not there." }

$modems = @(Get-Data2GModems $Config)
if ($Station) { $modems = @($modems | Where-Object { $Station -contains $_.station }) }
if (-not $modems) {
    Write-Host "No Data2G in $Config$(if ($Station) { " for $($Station -join ', ')" })." -ForegroundColor Yellow
    exit 1
}

# --- What to start ---

$running = @(Get-WmiObject Win32_Process -Filter "Name like 'data2g%'" -ErrorAction SilentlyContinue)
$todo = @()
foreach ($m in $modems) {
    $who = "$($m.station) $($m.name)"
    if ($m.host -notin @('127.0.0.1', 'localhost', '::1')) { Write-Warning "${who}: on another computer ($($m.host)), start it there."; continue }

    $exe = $m.program
    if (-not $exe) {
        $exe = @("$env:ProgramFiles\Data2G\data2g-gui.exe", "$env:LOCALAPPDATA\Programs\Data2G\data2g-gui.exe") |
            Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    }
    if (-not $exe -or -not (Test-Path -LiteralPath $exe -PathType Leaf)) { Write-Warning "${who}: program not found ($(if ($exe) { $exe } else { 'no program in the configuration' }))."; continue }
    $dir = Split-Path -Parent $exe

    $argLine = $m.args
    $conf = Get-ConfigArg $argLine
    if (-not $conf) {
        # As the wizard does: the callsign's file beside the data2g.conf it copies.
        $base = if (Test-Path -LiteralPath (Join-Path $dir 'data2g.conf')) { $dir } else { Join-Path $env:LOCALAPPDATA 'Data2G' }
        $conf = Join-Path $base "data2g-$($m.station)-modem-mux.conf"
        $argLine = "--config `"$conf`" $argLine".Trim()
    }
    if (Test-Path -LiteralPath $conf) {
        # The ports are in the settings file: say if they aren't the configuration's.
        $text = Get-Content -LiteralPath $conf -Raw
        foreach ($p in @(@('command_port', $m.cmd_port, '--command-port'), @('kiss_port', $m.kiss_port, '--kiss-port'))) {
            if (-not $p[1] -or $argLine -match [regex]::Escape($p[2])) { continue }
            $now = if ($text -match "(?m)^\s*$($p[0])\s*=\s*(\d+)") { $Matches[1] } else { '(not set)' }
            if ($now -ne "$($p[1])") {
                Write-Warning "${who}: $($p[0]) in $conf is $now, but the configuration says $($p[1]). Use Set Data2G's ports and callsign on the mux's configuration page (with Data2G closed)."
            }
        }
    } else {
        # No settings file yet: give the ports on the command line, or Data2G uses its defaults.
        if ($m.cmd_port -and $argLine -notmatch '--command-port') { $argLine += " --command-port $($m.cmd_port)" }
        if ($m.kiss_port -and $argLine -notmatch '--kiss-port') { $argLine += " --kiss-port $($m.kiss_port)" }
    }

    # Broadcasts within 500 Hz (F24). A saved broadcast mode wider than --kiss-bw stops Data2G's modem starting.
    $savedMode = (Test-Path -LiteralPath $conf) -and ((Get-Content -LiteralPath $conf -Raw) -match '(?m)^\s*broadcast_mode\s*=[ \t]*[^\s]')
    if ($m.narrow -and -not $savedMode -and $argLine -notmatch '--(kiss-bw|broadcast-mode)\b') { $argLine += ' --kiss-bw 500' }

    if ($m.cmd_port -and (Test-Port '127.0.0.1' ([int]$m.cmd_port))) {
        Write-Warning "${who}: something already answers on its command port $($m.cmd_port), so it is running. Not started."
        continue
    }
    $same = @($running | Where-Object { $_.CommandLine -and $_.CommandLine.IndexOf($conf, [StringComparison]::OrdinalIgnoreCase) -ge 0 })
    if ($same) {
        Write-Warning ("${who}: a Data2G with this settings file is already running (PID {0}), but its port doesn't answer: it may be hung. End it, then run this again." -f ($same.ProcessId -join ', '))
        continue
    }
    if (-not (Test-Path -LiteralPath $conf)) {
        Write-Warning "${who}: $conf is not there: Data2G starts with its own defaults and these ports. Run the mux's setup wizard to make it."
    }
    $clear = if ($ClearAudio) { $true } elseif ($KeepAudio) { $false } else { $m.clear_sound_devices -eq 'true' }
    $todo += [pscustomobject]@{ Who = $who; Exe = $exe; Dir = $dir; Args = $argLine; Conf = $conf; Port = $m.cmd_port; Clear = $clear }
}
if (-not $todo) { Write-Host 'Nothing to start.'; exit 1 }

# --- Windows Audio must be up first ---

if ((Get-Service Audiosrv).Status -ne 'Running') {
    Write-Warning 'The Windows Audio service is not running. Starting it (administrator rights needed)...'
    if ($PSCmdlet.ShouldProcess('Audiosrv', 'Start service')) {
        $p = Start-Process powershell -Verb RunAs -Wait -PassThru -ArgumentList @('-NoProfile', '-Command', 'Start-Service Audiosrv')
        Start-Sleep -Seconds 2
        if ((Get-Service Audiosrv).Status -ne 'Running') {
            throw 'The Windows Audio service is still not running. Data2G was not started (it would hang). Try "net start audiosrv" from an Administrator prompt.'
        }
        Write-Host 'Windows Audio started. Restart Voicemeeter''s audio engine if the sound is choppy.' -ForegroundColor Green
    }
}

# --- Start them ---

$first = $true
foreach ($t in $todo) {
    if ($t.Clear -and (Test-Path -LiteralPath $t.Conf) -and $PSCmdlet.ShouldProcess($t.Conf, 'Take out input_device and output_device')) {
        if (Remove-AudioDevices $t.Conf) { Write-Host "$($t.Who): sound devices taken out of $($t.Conf)." }
    }
    if (-not $first -and $DelaySeconds -gt 0) { Start-Sleep -Seconds $DelaySeconds }
    $first = $false
    if ($PSCmdlet.ShouldProcess("`"$($t.Exe)`" $($t.Args)", 'Start')) {
        $p = Start-Process -FilePath $t.Exe -ArgumentList $t.Args -WorkingDirectory $t.Dir -PassThru
        Write-Host ("Started {0}: `"{1}`" {2} (PID {3})" -f $t.Who, $t.Exe, $t.Args, $p.Id) -ForegroundColor Green
    }
}

# --- Did they come up? ---

if (-not $WhatIfPreference) {
    $wait = @($todo | Where-Object Port)
    $deadline = (Get-Date).AddSeconds(20)
    while ($wait -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 1
        $wait = @($wait | Where-Object { -not (Test-Port '127.0.0.1' ([int]$_.Port)) })
    }
    foreach ($t in $todo | Where-Object Port) {
        if ($wait -contains $t) { Write-Warning "$($t.Who): nothing on port $($t.Port) after 20 s. If its window didn't open, check the Windows Audio service." }
        else { Write-Host "$($t.Who): up on port $($t.Port)." -ForegroundColor Green }
    }
}
if ($todo | Where-Object Clear) { Write-Host 'Now pick the sound devices in each Data2G window whose devices were taken out.' }
