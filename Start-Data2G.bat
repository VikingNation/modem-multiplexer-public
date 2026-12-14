@echo off
rem Double-click: start Data2G for each callsign in a mux configuration, with the callsign's
rem own settings file and ports. It asks which configuration file to use (Enter: mux.toml).
rem The sound devices are taken out of the settings files first only for a modem with
rem clear_sound_devices = true in the configuration: then pick them in Data2G.
rem   Start-Data2G.bat                          asks for the configuration file
rem   Start-Data2G.bat mux.multi.toml           every station's Data2G in this file
rem   Start-Data2G.bat mux.multi.toml N1CALL    only this callsign's Data2G
if "%~1"=="" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Data2G.ps1"
) else if "%~2"=="" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Data2G.ps1" -Config "%~1"
) else (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Data2G.ps1" -Config "%~1" -Station %2
)
pause
