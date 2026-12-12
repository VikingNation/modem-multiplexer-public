@echo off
REM Opens the AWGN Noise Generator window (low-level white noise for VARA's waterfall).
start "" powershell.exe -NoProfile -WindowStyle Hidden -File "%~dp0Start-NoiseGenerator.ps1"
