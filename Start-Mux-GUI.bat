@echo off
rem Double-click: start the Modem Multiplexer and open its pages in the companion app's window.
rem It uses mux.toml in your profile's AppData\Roaming\modem-mux folder (the setup wizard
rem opens if it isn't there yet). For another file, give its name:
rem   Start-Mux-GUI.bat mux-n0call.toml    this configuration file
rem   Start-Mux-GUI.bat mux-n0call.toml check    check it, show the ports and exit
rem   Start-Mux-GUI.bat check              the same for the usual mux.toml
if "%~1"=="" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mux-GUI.ps1"
) else if /i "%~1"=="check" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mux-GUI.ps1" -Check
) else if /i "%~2"=="check" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mux-GUI.ps1" -Config "%~1" -Check
) else (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mux-GUI.ps1" -Config "%~1"
)
pause
