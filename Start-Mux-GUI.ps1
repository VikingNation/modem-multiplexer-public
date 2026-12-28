<#
.SYNOPSIS
    Starts the Modem Multiplexer (modem-mux.exe) and opens its pages in the companion app's
    window (mux-companion.exe) instead of the web browser.

.DESCRIPTION
    Runs Start-Mux-WebUI.ps1, which must be in the same folder, with -Gui. See there for the rest.

.EXAMPLE
    .\Start-Mux-GUI.ps1                       # %APPDATA%\modem-mux\mux.toml
    .\Start-Mux-GUI.ps1 -Config mux-n0call.toml
#>
[CmdletBinding()]
param(
    [string]$Config,
    [switch]$Check,
    [string]$Exe,
    [string]$Companion
)

& (Join-Path $PSScriptRoot 'Start-Mux-WebUI.ps1') -Gui @PSBoundParameters
exit $LASTEXITCODE
