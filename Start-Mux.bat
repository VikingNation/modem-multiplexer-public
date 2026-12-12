@echo off
rem Double-click: start the Modem Multiplexer. It asks which configuration file to use
rem (Enter: mux.toml; the setup wizard opens if the file isn't there yet).
rem   Start-Mux.bat                    asks for the configuration file
rem   Start-Mux.bat mux-n0call.toml    this configuration file
rem   Start-Mux.bat mux.toml check     check the file, show the ports and exit
if "%~1"=="" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mux.ps1"
) else if /i "%~2"=="check" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mux.ps1" -Config "%~1" -Check
) else (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mux.ps1" -Config "%~1"
)
pause
