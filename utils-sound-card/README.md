# utils-sound-card

PowerShell helpers for the bench's sound system: Windows Audio, Voicemeeter, and the modems' sound device settings. Run them from PowerShell in this folder (`.\Name.ps1`). The ones that change things support `-WhatIf`.

## Diagnosing and fixing (written for this repo, 2026-12-08)

| Script | What it does |
|---|---|
| `Get-AudioDiagnostics.ps1 [-Hours 24]` | Read-only report: free memory and commit charge, the audio services, which bench programs and audio add-ons are running, every sound endpoint and driver, Windows Audio crashes, application hangs, warnings around the latest crash, low-memory warnings, clock jumps (sleep or wrong date). Start here. |
| `Stop-ElgatoAudio.ps1` | Closes Elgato's watcher, then its audio server (the watcher restarts the server otherwise). Elgato crashed in `WindowsAudioRouterApi.dll` alongside the Windows Audio hangs. Run before a bench session. |
| `Repair-WindowsAudio.ps1 [-Restart]` | Starts Audio Endpoint Builder and Windows Audio if they are stopped (`-Restart` restarts Windows Audio even if running). Needs an Administrator PowerShell. Afterwards: Voicemeeter > Menu > Restart Audio Engine, then restart VARA and Mercury. |
| `Reset-BenchSoundDevices.ps1 [-Modem Aether,Data2G,Mercury,Vara]` | Blanks the saved sound devices in Aether's `station.toml` files (every radio), Data2G's `.conf` files both `mercury.ini` and `C:\VARA-4.9.3-20261130\VARA.ini`, with dated backups. Close the modems first; Mercury needs Administrator. For when a modem starting with a Voicemeeter device saved hangs Windows Audio (Aether 0.3.0-beta.18, 2026-12-19). |

Mercury's sound device reset is `..\mercury-snd-reset.ps1` (Administrator, Mercury closed).

## Copied from `..\vara-reset-audio` (2026-12-08)

| Script | What it does |
|---|---|
| `Reset-VaraAudio.ps1` | Blanks the input and output sound device names in the VARA / VARA FM folders listed at the top of the script, including `C:\VARA-4.9.3-20261130` (with a `.bak` copy). Close VARA first. |
| `Start-NoiseGenerator.ps1`, `Run-NoiseGenerator.bat` | AWGN noise generator window, for noise into the modems. Its settings and level log (`NoiseGenerator.settings.json`, `NoiseGenerator.log.csv`) are written next to the script. |
| `Start-VaraTimeShift.ps1`, `Run-VARA-2027.bat` | Start VARA with a simulated date (for the VARA 4.9.1 2027 tests), using NirSoft RunAsDate. RunAsDate is not copied here: put `RunAsDate\RunAsDate.exe` next to these scripts, or run them from `..\vara-reset-audio`. |

The `vara-reset-audio` copies are the originals as of 2026-12-08; changes made there later are not carried over.

## Typical recovery when sound stops

1. `.\Get-AudioDiagnostics.ps1` to see what failed.
2. Close VARA, Mercury and VarAC. `.\Stop-ElgatoAudio.ps1`.
3. If Windows Audio is stopped or stuck: `.\Repair-WindowsAudio.ps1` (`-Restart` if stuck) from an Administrator PowerShell.
4. Voicemeeter > Menu > Restart Audio Engine.
5. If a modem lost its devices: `.\Reset-VaraAudio.ps1` and/or `..\mercury-snd-reset.ps1`, then start the modems and pick the devices again (see `docs/STATUS.md` for which station uses which).
