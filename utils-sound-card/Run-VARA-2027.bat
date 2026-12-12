@echo off
REM Launches VARA v4.9.1 so it sees the date as 1 Jan 2027, 12:01 AM.
REM Only VARA sees the fake date; the Windows clock is unchanged.
REM   /immediate : apply the fake date from the moment VARA starts
REM   /movetime  : keep the fake clock ticking forward (needed for normal operation)
REM   /startin   : run from VARA's own folder so it uses that folder's VARA.ini
REM Date format is dd\mm\yyyy.
REM Start VARA with this file BEFORE starting VarAC, and turn off VarAC's auto-launch of VARA.

set "RUNASDATE=%~dp0RunAsDate\RunAsDate.exe"
set "VARADIR=C:\VARA_v4.9.1"

if not exist "%RUNASDATE%" (
    echo RunAsDate.exe not found at "%RUNASDATE%"
    pause
    exit /b 1
)
if not exist "%VARADIR%\VARA.exe" (
    echo VARA.exe not found in "%VARADIR%"
    pause
    exit /b 1
)

start "" "%RUNASDATE%" /immediate /movetime /startin "%VARADIR%" 01\01\2027 00:01:00 "%VARADIR%\VARA.exe"
