<#
.SYNOPSIS
    Starts the Modem Multiplexer (modem-mux.exe) and opens its pages in the web browser.

.DESCRIPTION
    Finds modem-mux.exe next to this script (a distributed copy) or in target\release (a
    build from source) and runs it in this window, so its log shows here. Ctrl+C, or Shut down
    on the status page, stops it.

    It uses mux.toml in your profile folder, %APPDATA%\modem-mux. For another file, give
    -Config. A file name without a folder is then taken from this script's folder if it is
    there, else from the profile folder. If the file isn't there, the setup wizard opens to
    make it.

    The pages open in the default web browser once the mux answers. Start-Mux-GUI.ps1 is the
    same, with the pages in the companion app's window (mux-companion.exe) instead: it runs
    this script with -Gui. The app is looked for next to this script, then in
    %LOCALAPPDATA%\Programs\mux-companion.

.PARAMETER Config
    The configuration file. Without it: %APPDATA%\modem-mux\mux.toml.

.PARAMETER Check
    Check the configuration, print the port plan and exit (the mux's --check).

.PARAMETER Exe
    The program to run, if it isn't next to this script or in target\release.

.PARAMETER Gui
    Open the pages in the companion app's window, not in the web browser.

.PARAMETER Companion
    With -Gui: the companion app, if it isn't in one of the usual places.

.PARAMETER NoOpen
    Start only the mux: open neither.

.EXAMPLE
    .\Start-Mux-WebUI.ps1                       # %APPDATA%\modem-mux\mux.toml
    .\Start-Mux-WebUI.ps1 -Config mux-n0call.toml
    .\Start-Mux-WebUI.ps1 -Config mux.toml -Check   # check mux.toml and show the ports
#>
[CmdletBinding()]
param(
    [string]$Config,
    [switch]$Check,
    [string]$Exe,
    [switch]$Gui,
    [string]$Companion,
    [switch]$NoOpen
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

# Configuration files live in this script's folder (older setups, a copy from source) or in
# the profile folder, where the mux keeps a new one.
$profileDir = if ($env:APPDATA) { Join-Path $env:APPDATA 'modem-mux' } else { $here }
$dirs = @($here, $profileDir) | Select-Object -Unique

# A name without a folder: this script's folder if it is there, else the profile folder.
function Resolve-ConfigName([string] $name) {
    if ([System.IO.Path]::IsPathRooted($name)) { return $name }
    foreach ($d in $dirs) {
        $p = Join-Path $d $name
        if (Test-Path -LiteralPath $p -PathType Leaf) { return $p }
    }
    return (Join-Path $profileDir $name)
}

$own = Join-Path $here 'mux.toml'
$usual = Join-Path $profileDir 'mux.toml'
if (-not $Config) {
    $Config = $usual
    # An older version kept its file beside the program: say so rather than leave it unseen.
    if ($own -ne $usual -and (Test-Path -LiteralPath $own -PathType Leaf)) {
        Write-Warning "$own is not used. To use it, give it to this launcher, or move it to $profileDir."
    }
} elseif (-not [System.IO.Path]::GetExtension($Config)) {
    $Config += '.toml'
}
$Config = Resolve-ConfigName $Config
if (-not (Test-Path -LiteralPath $Config) -and -not $Check) {
    # The wizard saves only in a folder that is there.
    $dir = Split-Path -Parent $Config
    if ($dir -and -not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
    Write-Host "$Config isn't there yet: the setup wizard opens to make it."
}

# Where the status page may answer: this PC's own address first (the mux serves it there too
# when [web] listen is a network address), then the address in the configuration file.
function Get-StatusUrls([string] $file) {
    $listen = '127.0.0.1:8088'
    if (Test-Path -LiteralPath $file -PathType Leaf) {
        $section = ''
        foreach ($line in Get-Content -LiteralPath $file) {
            if ($line -match '^\s*\[+\s*([^\]\s]+)\s*\]') { $section = $Matches[1] }
            elseif ($section -eq 'web' -and $line -match '^\s*listen\s*=\s*["'']([^"'']+)["'']') { $listen = $Matches[1] }
        }
    }
    $listen = $listen -replace '^(0\.0\.0\.0|\[::\]):', '127.0.0.1:'
    $port = $listen -replace '^.*:', ''
    return @("http://127.0.0.1:$port", "http://$listen") | Select-Object -Unique
}

# Open the pages once the mux answers: in the companion app if $app is given, else in the web
# browser. The mux keeps this window until it stops, so the wait runs in the background.
function Open-PagesWhenReady([string] $app, [string[]] $urls) {
    $ps = [powershell]::Create()
    [void]$ps.AddScript({
        param($app, $urls)
        $deadline = (Get-Date).AddSeconds(60)
        while ((Get-Date) -lt $deadline) {
            foreach ($url in $urls) {
                try { [void](Invoke-WebRequest -Uri "$url/api/hello" -UseBasicParsing -TimeoutSec 3) }
                catch { continue }
                if ($app) { Start-Process -FilePath $app -ArgumentList $url -WorkingDirectory (Split-Path -Parent $app) }
                else { Start-Process $url }
                return
            }
            Start-Sleep -Milliseconds 500
        }
    }).AddArgument($app).AddArgument($urls)
    [void]$ps.BeginInvoke()
}

if (-not $Check -and -not $NoOpen) {
    $app = ''
    if ($Gui) {
        $places = @(if ($Companion) { $Companion } else { Join-Path $here 'mux-companion.exe' })
        if (-not $Companion -and $env:LOCALAPPDATA) { $places += Join-Path $env:LOCALAPPDATA 'Programs\mux-companion\mux-companion.exe' }
        $app = $places | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
        if ($app) { $app = (Resolve-Path -LiteralPath $app).ProviderPath }
        else { Write-Warning 'mux-companion.exe was not found: the pages open in the web browser instead.' }
    }
    $urls = @(Get-StatusUrls $Config)
    if ($app -and (Get-Process -Name ([System.IO.Path]::GetFileNameWithoutExtension($app)) -ErrorAction SilentlyContinue)) {
        Write-Host 'The companion app is open already: press Try again there if it is not connected.'
    } else {
        Write-Host "The pages open in $(if ($app) { 'the companion app' } else { 'the web browser' }) when $($urls[0]) answers."
        Open-PagesWhenReady $app $urls
    }
}
# This script opens the pages (the wizard too), so the mux doesn't.
$env:MUX_NO_BROWSER = '1'

$muxArgs = @('-c', $Config)
if ($Check) { $muxArgs += '--check' }

Write-Host "Starting: `"$Exe`" $($muxArgs -join ' ')"
# The mux takes a relative log folder from the configuration file's folder, so the current
# folder doesn't matter.
& $Exe @muxArgs
$code = $LASTEXITCODE
if ($code) { Write-Host "modem-mux exited with code $code." -ForegroundColor Yellow }
exit $code
