@echo off
rem Double-click: clear Mercury's sound card settings, then start Mercury (one station).
rem   Start-Mercury.bat            one station (C:\Program Files\MercuryHF)
rem   Start-Mercury.bat loopback   both instances, for two stations on one PC
rem   Start-Mercury.bat 2          only the second instance
if /i "%~1"=="loopback" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mercury.ps1" -Loopback
) else if "%~1"=="" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mercury.ps1"
) else (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start-Mercury.ps1" -Instance %1
)
pause
