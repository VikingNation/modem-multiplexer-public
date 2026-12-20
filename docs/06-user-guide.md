# Modem Multiplexer: user guide

The Modem Multiplexer lets **VarAC use several HF and FM modems at once on one radio**: VARA (HF or FM), Mercury and Data2G, and other modems with VARA's interface listed in its modem catalog, such as Aether (section 6). It works the way an RMS Trimode gateway does. VarAC sees one VARA modem. Behind it, the mux:

- keeps every modem listening,
- lets whichever modem hears a call answer it,
- sends your own calls, CQs and broadcasts on the modem you pick.

**The mux changes the modems' own settings files.** Its setup wizard writes the ports into each modem's settings file (`VARA.ini` or `VARAFM.ini`, `mercury.ini`) and makes a Data2G settings file for each callsign, in `C:\Users\<you>\AppData\Local\Data2G`. If you turn on `clear_sound_devices` for a Data2G, the mux also takes the sound devices out of that file each time it starts Data2G (section 4.2); by default it leaves them alone. It backs up every file before the wizard changes it. Section 8 lists every file the mux writes and where it is.

```
            VarAC  (talks to the mux as if it were VARA)
              |
       Modem Multiplexer   ── status page: http://127.0.0.1:8088
        /     |      \
     VARA  Mercury  Data2G   (each on its own ports, all on the same radio audio)
```

This guide covers setting it up, daily use, and what to do when something goes wrong. The design and test notes are in [`05-multi-modem-plan.md`](05-multi-modem-plan.md).

## Contents

1. [What you need](#1-what-you-need)
2. [Install](#2-install)
3. [First start: the setup wizard](#3-first-start-the-setup-wizard)
4. [Set up VarAC, the modems and the radio](#4-set-up-varac-the-modems-and-the-radio)
5. [Everyday use](#5-everyday-use)
6. [The status page](#6-the-status-page)
7. [The configuration page](#7-the-configuration-page)
8. [Files the mux writes](#8-files-the-mux-writes)
9. [Troubleshooting](#9-troubleshooting)
10. [Known issues and limits](#10-known-issues-and-limits)
11. [Reporting a problem](#11-reporting-a-problem)
12. [Command line reference](#12-command-line-reference)

---

## 1. What you need

- **Windows** (10 or 11). The mux, VarAC and the modems all run on the same PC.
- **VarAC.**
- **At least one modem program:**
  - VARA HF or VARA FM (`VARA.exe`, `VARAFM.exe`),
  - Mercury (`mercury-ui.exe`, or `mercury.exe`),
  - Data2G (`data2g-gui.exe` or `data2g-web.exe`).
- **One copy of each modem program per callsign, for VARA and Mercury.** They keep their ports in their own folder (`VARA.ini`, `mercury.ini`), so two callsigns can't share one copy. Copy the folder to make a second copy, for example `C:\VARA` to `C:\VARA-N0CALL`. Data2G doesn't need a copy: one Data2G program serves every callsign, because each callsign gets its own Data2G settings file (section 3).
- **Radio control through FLRIG**, as VarAC normally uses. VarAC keys the radio itself; the modems don't.

## 2. Install

### 2.1 From the release zip

Download `modem-mux-<version>.zip` and, beside it, `modem-mux-<version>.zip.sig` (its signature). Unzip it into a folder of its own, for example `C:\modem-mux`. The program and its signature (`modem-mux.exe.asc`), the launchers (`Start-Mux.bat` and the others), `mux.example.toml`, this guide, `DISCLAIMER.txt`, `LICENSE` and `THIRD-PARTY-NOTICES.txt` stay together in that folder.

**Check the download (recommended).** The zip, and `modem-mux.exe` inside it, are signed with the author's GnuPG key (K3JSJ@arrl.net), the key published at https://k3jsj.net. Key fingerprint:

```
821A C544 6D1B 881F 285D  2FF6 A651 48C1 5EA5 530E
```

With GnuPG installed (Gpg4win on Windows, https://gpg4win.org), import the key once, then check the zip and, after unzipping, the program:

```
gpg --keyserver keyserver.ubuntu.com --recv-keys 821AC5446D1B881F285D2FF6A65148C15EA5530E
gpg --verify modem-mux-<version>.zip.sig modem-mux-<version>.zip
gpg --verify modem-mux.exe.asc modem-mux.exe
```

Each should say `Good signature from "Jason Johnson <k3jsj@arrl.net>"`. A warning that the key isn't certified with a trusted signature only means you haven't marked the key as trusted yourself; compare the fingerprint it shows with the one above. The download page also gives the zip's SHA-256: `Get-FileHash modem-mux-<version>.zip` in PowerShell shows it.

This is a GnuPG signature, not Windows code signing, so Windows may still warn when the program first starts (section 10).

### 2.2 From source

Build it from source with Rust (https://rustup.rs):

```
git clone https://github.com/VikingNation/modem-multiplexer-public.git
cd modem-multiplexer-public
cargo build --release
```

The program is `target\release\modem-mux.exe`. Each build records the git commit it was made from, which the pages show at the bottom ("Version 0.1.0-beta3 · commit …").

A release build also makes this guide as a PDF, `target\release\modem-mux-user-guide.pdf`, to hand out with the program. Edge (or Chrome) prints it during the build. Set `MUX_NO_PDF=1` to skip it. If no browser is found, the build only warns.

## 3. First start: the setup wizard

Start the mux with the name of the configuration file you want to use:

```
target\release\modem-mux.exe -c mux.toml
```

Or use one of the launchers in the program's folder. They find `modem-mux.exe` (next to them, or in `target\release`) and take a relative file name from their own folder:

- **`Start-Mux.bat`:** double-click it and it asks which configuration file to use. It lists the configuration files in its folder: type a number from the list or a file name (`.toml` is added if you leave it off), or press Enter for `mux.toml`. From a command prompt you can give the file straight away: `Start-Mux.bat mux-n0call.toml`, or `Start-Mux.bat mux.toml check` to check the file and show the ports.
- **`Start-Mux.ps1`:** the same from PowerShell: `.\Start-Mux.ps1` asks; `.\Start-Mux.ps1 -Config mux-n0call.toml` doesn't; `.\Start-Mux.ps1 -Config mux.toml -Check` checks.

**If that file doesn't exist yet, the mux opens the setup wizard in your web browser** (http://127.0.0.1:8088/wizard). Until a configuration file exists, the other pages send you to the wizard too. You can also open the wizard at any time from **Setup wizard** at the top of the configuration page, for example to add another callsign.

The wizard has four steps.

### Step 1: callsign and file

- **Callsign:** your callsign, without `/P`, `-1` and the like. It is checked as you type, and must follow the usual pattern: a prefix (K, VE, 2E…), the call area digit, then 1 to 4 letters, such as N0CALL, VE3XYZ or 2E0ABC.
- **Save the configuration in this file:** required.
  - The name must end in `.toml`.
  - A name without a folder goes next to the file the mux was started with.
  - **Use the current file** fills in the mux's own file.
  - A file that doesn't exist yet is created.
  - If the file exists, the callsign is added to it, and the old version is kept as a backup.

### Step 2: modems

- Tick the modems to use for this callsign: **VARA**, **Mercury**, **Data2G**, and the other modems in the modem catalog (section 6), such as **Aether**.
- For each one, choose the program:
  - **Found on this PC:** programs found in `C:\`, Program Files and your Programs folder. Programs another callsign already uses are marked.
  - **Browse…** opens a normal Windows file picker.
- **Aether** serves several callsigns from one copy: each callsign needs its own radio in Aether. Before setting up a second callsign, add a radio for it in Aether's **Setup**.
- **Start it with the mux:** the mux starts the program when the mux starts. **Don't tick it for Mercury yet** (section 10: it can crash Windows Audio; use `Start-Mercury.bat`). This is ticked for Data2G, because the mux starts Data2G with the callsign's own settings file (`--config`), which holds its ports. Data2G started from its own shortcut uses its usual settings file instead. To start Data2G yourself with the callsign's file, use `Start-Data2G.bat` (section 5).

### Step 3: check

Nothing is written until you press **Apply**. This page shows:

- **VarAC's ports:** the ports to enter in VarAC (section 4.1). For your first callsign this is normally VarAC's usual 8300 (data 8301) and KISS 8100, so VarAC needs no change.
- **Each modem's ports**, chosen so they are free both in the file and on this PC: command from 18300 (data is command + 1) and KISS from 18100.
- **What changes in each modem's own settings:**
  - **VARA:** `TCP Command Port` and `KISS Port` in `VARA.ini` (or `VARAFM.ini`), next to the program.
  - **Mercury:** `arq_tcp_base_port` and `broadcast_tcp_port` in `mercury.ini`, plus a separate `ui_port` if another Mercury copy already uses the same one.
  - **Data2G:** a settings file of its own for each callsign, `data2g-<callsign>-modem-mux.conf` (for example `data2g-N0CALL-modem-mux.conf`), in the same folder as Data2G's usual `data2g.conf`. That is normally your Windows profile's Data2G folder, `%LOCALAPPDATA%\Data2G`, which is `C:\Users\<you>\AppData\Local\Data2G` (for example `C:\Users\<you>\AppData\Local\Data2G\data2g-N0CALL-modem-mux.conf`). If you run a portable Data2G that keeps a `data2g.conf` next to its program, the file goes next to the program instead. The wizard's summary shows the full path it used. The wizard makes it as a copy of that `data2g.conf`, so the sound card and rig settings carry over. Then it sets `command_port`, `kiss_port` and `mycall` (the callsign) in the copy. Data2G's usual file isn't changed. The mux starts Data2G with `--config "<that file>"`, so its ports come from that file, as VARA's and Mercury's come from theirs. If the file is there already (the callsign set up again), the wizard changes it in place, after a backup.
  - **A modem from the catalog (Aether):** the keys its catalog entry names, the same as the **Set *modem*'s ports** button on the configuration page. For Aether: `callsign`, `[host] bind` and `[kiss] bind` in the radio's `station.toml`. The first radio's is `%APPDATA%\aether-hf\station.toml`, and each added radio has its own in `%APPDATA%\aether-hf\radios\<number>\station.toml`. The wizard picks a radio no other callsign of the configuration uses: one that holds this callsign already, else the first radio, else any free one. If several radios hold the callsign (an old radio left over), it picks the newest file and says so. **Settings file** lists all the radios' files, so you can pick another. A radio other than the first is saved as the modem's **Settings file** in the configuration. If every radio is another callsign's, the wizard says to add one in Aether's Setup.
- **Warnings**, for example:
  - **"VARA looks to be running"** (for Aether, "Aether is running": any copy of `aetherd.exe` counts, since its radios share the program). A modem that is running writes its settings back when it closes, which would undo the change, so the wizard leaves its file alone. Close the modem and press **Check again**, or set the ports in the modem by hand.
  - **No `VARA.ini` yet.** A VARA copy that has never been run has no `VARA.ini`. Start it once, close it, then press **Check again**.
  - **No `data2g.conf` to copy.** Data2G creates its settings file when it saves its settings. Run Data2G, set it up (sound card, rig) and save, close it, then press **Check again**.
- **If the callsign is already in the file,** tick **Set it up again** to replace it. It keeps its existing VarAC and modem ports.

### Step 4: done

The page lists:

- what was written, and the backup made of each file,
- what is still to do, for example VarAC's ports.

**Restart the multiplexer now** restarts the mux from the file you saved to, and then opens the status page. If you saved to a different file from the one the mux was started with, start it with that file from now on (`-c "<file>"`).

## 4. Set up VarAC, the modems and the radio

### 4.1 VarAC

In VarAC's VARA settings, point it at the **mux**, not at a modem:

- **VARA command port:** the VarAC command port the wizard gave you (normally 8300; the data port is always command + 1).
- **VARA KISS port:** the VarAC KISS port the wizard gave you (normally 8100).
- **Host:** 127.0.0.1.

If VarAC is set to start the VARA program itself, turn that off. You, or the mux ("Start it with the mux"), start the modems instead.

Each callsign has its own VarAC with its own ports, if you run more than one.

### 4.2 The modems

- **Rig control and PTT: off in every modem.** VarAC keys the radio through FLRIG when a modem asks for PTT.
  - **VARA:** PTT set to none.
  - **Mercury:** the same.
  - **Data2G:** untick **Use rig control**.

  If the modems opened the radio's control port themselves, they would fight over it.
- **Audio:** every modem uses the **same** sound device for the radio:
  - **Input:** the radio's receive audio.
  - **Output:** the radio's transmit audio.

  Windows shares the device between them. Only one modem transmits at a time.
- **Data2G's sound devices: optionally cleared at each start.** Data2G can hang at start-up if a sound device saved in its settings misbehaves (seen with VB-Audio loopback cables). If that happens to you, set `clear_sound_devices = true` on the Data2G modem (or tick **Clear sound devices before start** on the settings page): the mux, and `Start-Data2G.bat`, then take `input_device` and `output_device` out of the callsign's Data2G settings file just before starting Data2G, and you pick the devices in the Data2G window once it is up. **By default this is off** and Data2G keeps the devices you picked.
- **Ports:** the wizard sets them. To change them later, use the configuration page (section 7) and the modem's own settings, and keep the two the same.

### 4.3 How the modems share the radio

- **Listening:** every modem with **Listen for calls** on (the default) listens on the radio's frequency.
- **A call comes in:** the first modem that hears a call answers it and holds the session. The others stop listening at once, so nothing else keys up. They start listening again 3 s after the session ends; this guard time is a setting. If the modem that held the session transmits again after it ended (Data2G does, for a few seconds), the others wait until it has stopped and then the guard time. After a Data2G session they wait at least 8 s. The log shows this as `M2 <modem>: on the air …` and `off the air …`.
- **Calls, CQs, beacons and broadcasts you send** go out on the station's **TX modem**, which you pick on the status page. The other modems pause while you are on the air.
- **Heard on any modem:** CQs, beacons and broadcasts heard on any modem reach VarAC.
- **BUSY and PTT:** VarAC sees `BUSY` while any modem hears activity. It sees `PTT ON` while any modem transmits.
- **PTT safety limit:** if PTT stays on for 120 s, the mux tells VarAC to unkey and shows a warning.

## 5. Everyday use

1. Start the **modem programs**, or let the mux start the ones marked "Start with the mux" (not Mercury yet: section 10). For Data2G, use `Start-Data2G.bat` (below) rather than Data2G's own shortcut, so it gets the callsign's settings file and ports.
2. Start the **mux**:
   ```
   target\release\modem-mux.exe -c mux.toml
   ```
   or double-click `Start-Mux.bat` (section 3). Keep its console window open. It shows what happens and any warnings. Ctrl-C stops it.
3. Start **VarAC** (one per callsign).
4. Open the **status page**: http://127.0.0.1:8088.

Things that are fine to do while it runs:

- **Close or restart a modem.** VarAC stays connected while any of the station's modems is up. A modem that comes back gets VarAC's settings again by itself.
- **Change the TX modem.** If you change it during a QSO, the change happens when the QSO ends.
- **Restart the mux** from the status page or the configuration page. VarAC's link drops for a few seconds and comes back. The modem programs keep running.

### Starting Data2G yourself

`Start-Data2G.bat` and `Start-Data2G.ps1`, in the mux's folder, start Data2G for each callsign in a configuration file the way the mux does. Use them when Data2G isn't marked "Start with the mux", or to start it again after it was closed.

- **`Start-Data2G.bat`:** double-click it and it asks which configuration file to use. It lists the files in its folder that have a Data2G: type a number or a file name, or press Enter for `mux.toml`. From a command prompt: `Start-Data2G.bat mux-n0call.toml` starts every callsign's Data2G in that file, and `Start-Data2G.bat mux.toml N1CALL` starts one callsign's only.
- **`Start-Data2G.ps1`:** the same from PowerShell: `.\Start-Data2G.ps1 -Config mux.toml -Station N1CALL`. `-WhatIf` shows what it would do without doing it. Each Data2G's sound devices are taken out only if it has `clear_sound_devices = true`; `-ClearAudio` takes them out of every file anyway, and `-KeepAudio` leaves them in every file.

For each Data2G it:

1. Skips it if something already answers on its command port (it is running). If a Data2G with the same settings file is running but its port doesn't answer, it is hung: end it in Task Manager and run the script again.
2. Checks the Windows Audio service and starts it if it is stopped (it asks for administrator rights). A Data2G started without the sound system hangs.
3. If the modem has `clear_sound_devices = true`, takes the sound devices out of the callsign's settings file (section 4.2).
4. Starts Data2G with the program and arguments from the configuration file: `--config "<data2g-<callsign>-modem-mux.conf>"`. The ports are in that file, and it warns if they aren't the configuration's. (If the file isn't there yet, it gives the ports with `--command-port` and `--kiss-port` instead.)
5. Waits up to 20 s and says whether each one answers on its port.

If the sound devices were taken out, pick them in each Data2G window.

To stop, press **Shut down** at the top of the status page. It asks first. Tick **Also close the modem programs** to close every modem in the configuration as well, whether the mux started it or not. Each modem is asked to close, as its close button would, so it saves its settings. One still open after 15 s is closed by force. Leave the box unticked and the modems keep running for the next time the mux starts.

## 6. The status page

http://127.0.0.1:8088. It updates every second. There is one card per callsign:

- **State:** Idle, Calling, Answering, Connected or Disconnecting, and for how long.
- **The link:** who is connected and at what bandwidth.
- **Signal:** SN, speed, bytes still queued, and PTT (RX/TX).
- **Links:** which VarAC and modem connections are up.
- **TX modem:** one button per modem. Click one to send your calls, CQs and broadcasts on it. ⚠ marks a modem that isn't connected. The choice is remembered across restarts.
- **The modem table**, one row per modem:
  - **Version:** what the modem reports. For Mercury it shows the real program version first, because Mercury always reports "VARA version 4.9.0 registered". This is the modem's own answer, not what VarAC is told (see "VarAC sees Mercury and Data2G as VARA HF v4.9.3" in section 10).
  - **State:** tags for TX, listening, session, BUSY and PTT.
  - **SN** and **when it was last heard.**
  - **Program**, with a **Start** button for a modem program that isn't running. The mux never restarts a modem by itself.
- **Counters** for the fixes the mux applied (see [`01-mercury-varac-fixups.md`](01-mercury-varac-fixups.md)). The ones about lost data turn orange above zero.
- **Force disconnect** (click twice) ends a stuck session. Clicked again while the modem is still disconnecting, it closes the session at once.

**About**, at the top, opens a page saying what the program is for, with ARSFI's request about testing experimental modems on the air: use direct peer-to-peer sessions, away from Winlink gateways and the ACDS sub-bands. Its **User guide** link opens this guide as a PDF in a new tab (`user-guide.pdf`, from next to `modem-mux.exe` or its `docs` folder), and **Source** links to the project on GitHub. **Show the disclaimer** there shows `DISCLAIMER.txt`, the program's disclaimer and terms of use, **Show the licence** shows `LICENSE` (the MIT License), and **Show the third-party notices** shows `THIRD-PARTY-NOTICES.txt`, the licences of the open-source libraries built into the program. The mux reads each file when it is asked for, from next to `modem-mux.exe` (or the folders above it, or next to the configuration file); if it is missing, empty, too big or not UTF-8 text, the page says so.

Below the cards, the **event log** lists events newest first:

- **Instance** shows only one callsign's events.
- **Warnings** are highlighted; **Warnings only** hides everything else.
- **Show detail** adds the routine fixes.

### The Modems page

**Modems**, at the top of the status, configuration and About pages, shows which modems the mux knows and how well each has been tested.

- **Compatibility** is a table of every modem against the client programs: VarAC, SafecomLink, Winlink Express (RMS Express), RMS Trimode, BPQ32 and QtTermTCP. Hover over a status to see the versions tested and the date. K3JSJ keeps this list; you can't change it. Each says:
  - **Validated:** tested with the Modem Multiplexer and that program; it works.
  - **Works, with known issues:** it works; the note below the table says what doesn't.
  - **Doesn't work:** tested, and it doesn't work with that program yet.
  - **Not tested:** not tried yet. A modem you add yourself is always this.
- **Modem catalog** lists each modem the setup wizard and **Scan for modems** (section 7) look for: its name, its driver (how the mux talks to it), its program names and the folders searched. Your changes are kept in `modems.local.json` next to the configuration file (section 8), so an update never overwrites them. On the PC running the mux you can:
  - **Edit** a modem, for example to add the folder you installed it in. A search path can use Windows variables such as `%LOCALAPPDATA%`, and a path ending in `\*` means every folder inside it. With no search paths, the usual folders are searched: the folders in `C:\`, Program Files and Program Files (x86), and your Programs folder.
  - **Add a modem…** that isn't listed. Pick the driver "Other modem with VARA's interface (no fix-ups)" unless it is a copy of VARA, Mercury or Data2G. **A modem can only be used through the mux if it speaks VARA's TCP interface.** One with its own interface, such as ARDOP, needs support in the mux first.
  - **Hide** a published modem (**Show again** brings it back), **Delete** one you added, and **Reset to published** to drop your changes.
- **Updates** says which copy of the catalog and of the compatibility list is in use (built into the program, or downloaded) and its date. **Check for updates** downloads the latest ones from `downloads.k3jsj.net`. **The mux only goes on the internet when you press it**: it never checks by itself. Whichever copy is newer, the downloaded one or the one built into the program, is used.

To ask for a modem to be added or tested, or to report how one works with your client program, send a note to **k3jsj@arrl.net**.

### The Band plan page (proposed)

**Band plan**, at the top of the pages, shows a **proposed** frequency plan for testing modems with the Modem Multiplexer on 40 m and 20 m, to give testers a common place to meet. **It's a proposal, not a settled plan, and input is welcome:** please email comments to **k3jsj@arrl.net**. It may change with what operators report.

- **One slot for wide modems** (W1, up to 2800 Hz) and, above it, **three slots for 500 Hz modems** (-1, CF and +1, 750 Hz apart), with at least 250 Hz clear between the edges of every slot.
- The proposed slots sit **above the VarAC frequency band and below the SafecomLink PACTOR band**, away from the Winlink RMS gateway and ACDS sub-bands (see About).
- The page shows the chart and, for each band, a table of each channel's **dial frequency** (set the radio there, in USB) and **center frequency** (where the middle of the signal lands, with the modem's audio centered at 1500 Hz).
- **modem-mux-frequency-plan.txt**, linked on the page, holds the same channels in the format VarAC's and SafecomLink's frequency lists use, so you can add them there and pick each slot by name.

| Slot | 20 m dial (USB) | 20 m center | 40 m dial (USB) | 40 m center |
|---|---:|---:|---:|---:|
| W1 (up to 2800 Hz) | 14.112.500 | 14.114.000 | 7.112.500 | 7.114.000 |
| -1 (500 Hz) | 14.114.650 | 14.116.150 | 7.114.650 | 7.116.150 |
| CF (500 Hz) | 14.115.400 | 14.116.900 | 7.115.400 | 7.116.900 |
| +1 (500 Hz) | 14.116.150 | 14.117.650 | 7.116.150 | 7.117.650 |

**Your input is welcome.** If you test on these frequencies, or think the proposal should change (slots, spacing, bands, or a clash with other activity you hear there), please send a note to **k3jsj@arrl.net**.

## 7. The configuration page

**Configuration** at the top of the status page. It only works on the PC running the mux.

### Dashboard

- **Port:** where the status and configuration pages are served (8088 by default). **Apply port** moves them to the new port and opens the page there. The new port must be free. VarAC and the modems aren't affected.
- **Colour scheme:** saved as soon as you pick it, and used on every page.
  - **System:** follows Windows' light or dark setting.
  - **Light**
  - **Dark**
  - **Night:** dim red on black, which keeps your night vision in the shack.

### Callsigns

The toolbar at the top lists your callsigns.

- **+ Add callsign** adds a callsign with free ports. Edit its name and modems below it, or use the **Setup wizard**, which also sets the modems' own files.
- **Delete callsign:** pick one and click twice. The last callsign can't be deleted.
- **Enable / Disable** on each callsign's section keeps it in the file without running it.

For each callsign:

| Field | What it is |
|---|---|
| Station name | The callsign |
| VarAC command port, VarAC KISS port | The ports VarAC connects to (data = command + 1) |
| TX modem at start-up | The TX modem when nothing has been picked on the status page |
| Relisten guard (s) | How long the other modems wait after a session or your transmission before listening again (default 3) |

For each modem:

| Field | What it is |
|---|---|
| Name, type | The modem's name, and its type: a modem from the catalog (VARA HF, VARA FM, Mercury, Data2G, Aether, or one you added on the Modems page), "Other (VARA interface)" or "Auto". The file keeps only how the mux talks to it (`type = "vara"` and so on) |
| Host, command / data / KISS port | Where the modem listens. These must match the modem's own settings |
| Program, arguments | The modem program (**Browse…**) and its command line |
| Enabled | Off: the mux doesn't use it |
| Listen for calls | Off: it only transmits when it is the TX modem |
| Start with the mux | The mux starts the program if it isn't already running |

- **Up and down arrows** move a modem; **Remove** deletes it; **+ Add modem** adds a blank one.
- **Scan for modems** looks for the catalog's modem programs on this PC (in the folders set on the Modems page) and lists each one found, with its compatibility and whether another callsign already uses it. **Add** puts it on the callsign with its name, type and program, host 127.0.0.1 and free ports.
  - **Set the same ports in the modem's own settings**: the page says which. Add doesn't change the modem's files (the setup wizard does, for VARA, Mercury, Data2G and the catalog's other modems such as Aether). Or use the **Set *modem*'s ports** button on its card (below).
  - A program another callsign uses can't be added: each callsign needs its own copy, in its own folder. Data2G is the exception, but it needs its own settings file for each callsign, which the setup wizard makes.
  - Nothing is saved until you press **Save**.
- A modem from the catalog shows a line with its compatibility, from the Modems page.
- **Set *modem*'s ports** (and callsign) is on each modem from the catalog that says where the modem keeps its own settings: VARA HF and VARA FM (`VARA.ini` or `VARAFM.ini` beside the program), Mercury (`mercury.ini`), Data2G (the file named with `--config` in Arguments, one for each callsign) and Aether (`%APPDATA%\aether-hf\station.toml`). It shows what would change in that file to match the card's ports, and the callsign for Data2G and Aether. **Write these** changes the file and keeps a dated copy of the old one. A Data2G set up by an older version may also have `--command-port` and `--kiss-port` in Arguments, which win over the file: the page takes them out once the file has the ports, so press **Save** afterwards. Close the modem first, since it saves its own settings when it closes and would undo the change; the page says so if it's running. The modem must have run once, so the file exists.
- **Settings file**, under the button, is for a modem whose settings aren't in the usual place. Aether 0.3.0 and later runs a second callsign as a second **radio** (added in Aether's Setup), and keeps that radio's settings in `%APPDATA%\aether-hf\radios\<number>\station.toml`. Put that file in the N1CALL Aether card's **Settings file** box. If you press the button on a card whose file belongs to another callsign, the page won't change it: it lists the settings files it finds nearby, with the callsign in each, and a **Use this** button. Press **Save** to keep the choice.
- **Test connection** opens the modem's ports and shows its version.

### Saving

- **Save** writes the file. Comments and layout are kept, and the old file is copied to a dated backup. A setting that would stop the mux from starting is refused, with the reason, and nothing is written.
- **Discard changes** goes back to what is in the file.
- **Restart multiplexer** (click twice) starts everything again from the saved file. **Changes take effect after a restart.**

## 8. Files the mux writes

In the mux's folder (next to the configuration file):

| File | What it is |
|---|---|
| `mux.toml` (or the name you gave) | The configuration. You can edit it in a text editor too |
| `mux.20261211-053342.toml.bak` | A backup made each time the configuration page or wizard saves. The time is UTC. Delete old ones when you no longer need them |
| `mux.tx.json` | The TX modem picked for each callsign on the status page. Delete it to go back to "TX modem at start-up" |
| `modems.local.json` | Your changes to the modem catalog, made on the Modems page. Delete it to go back to the published catalog |
| `modems.downloaded.json`, `validation.downloaded.json` | The catalog and compatibility list downloaded by **Check for updates** on the Modems page. Delete them to use the ones built into the program |
| `logs\<callsign>-<time>.jsonl` | The traffic log: everything VarAC, the mux and the modems sent each other. Useful when reporting a problem. Turn it off with `traffic = false` under `[log]` |

The modems' own settings files, which the mux changes (section 3):

| File | Where | What the mux changes |
|---|---|---|
| `VARA.ini` (`VARAFM.ini` for VARA FM) | Next to `VARA.exe` (`VARAFM.exe`) | The wizard sets `TCP Command Port` and `KISS Port` |
| `mercury.ini` | Next to the Mercury program | The wizard sets `arq_tcp_base_port` and `broadcast_tcp_port`, and `ui_port` if another Mercury copy uses the same one |
| `data2g-<callsign>-modem-mux.conf` | `C:\Users\<you>\AppData\Local\Data2G` (`%LOCALAPPDATA%\Data2G`), or next to a portable Data2G | The wizard makes it from Data2G's `data2g.conf` and sets `command_port`, `kiss_port` and `mycall`. With `clear_sound_devices = true`, `input_device` and `output_device` are taken out each time the mux or `Start-Data2G.bat` starts Data2G (section 4.2) |
| `station.toml` (Aether) | `%APPDATA%\aether-hf`, and `radios\<number>` below it for each added radio | The wizard and **Set Aether's ports** set `callsign`, `[host] bind` and `[kiss] bind` |
| `<file>.<time>.bak` (for example `VARA.ini.20261211-053342.bak`) | Next to the file | The file as it was before the wizard changed it. The time is UTC |

Data2G's usual `data2g.conf` is never changed.

## 9. Troubleshooting

| What you see | What to do |
|---|---|
| The browser doesn't open on the first start | Open http://127.0.0.1:8088/wizard yourself |
| "port … in use" in the console, or a callsign stops at start-up | Another program, or another copy of the mux, has the port. Close it, or change the port on the configuration page. The other callsigns keep running |
| The page doesn't open | Is the mux running? Is another copy using 8088? The address is in the console ("status page: http://…") |
| A modem shows **not connected** | Is the program running? Do its ports match the configuration page? Use **Test connection**. Check the modem's own settings (`VARA.ini`, `mercury.ini`, or the callsign's `data2g-<callsign>-modem-mux.conf`: see section 8) |
| The wizard says a modem "looks to be running" | Close that modem and press **Check again**, or set the ports in the modem by hand |
| VarAC doesn't connect | VarAC's VARA ports must be the **mux's** VarAC ports (section 4.1), not the modem's |
| Two callsigns can't use the same modem program | Give each callsign its own copy of the modem's folder |
| Sound stops working after restarting VARA (seen on the test bench) | Restart the Windows Audio service in an administrator prompt: `net start audiosrv`. Starting modems with "Start with the mux", rather than restarting them while running, avoids it |
| Data2G starts but no window opens, it shows **Not Responding** in Task Manager, and the status page shows it connected but it never answers | It was started while Windows Audio was down, or with a sound device that misbehaves. End it in Task Manager, run `net start audiosrv` in an administrator prompt if `sc query audiosrv` says STOPPED, then start it again with `Start-Data2G.bat` or the **Start** button. It doesn't recover on its own |
| Changes on the configuration page do nothing | Press **Restart multiplexer**. Changes take effect after a restart |
| The colour scheme is back to System | The file names a scheme the pages don't have. Pick one again on the configuration page |

To report a problem, see section 11.

## 10. Known issues and limits

The Modem Multiplexer is beta software. These are known, and either can't be fixed in the mux or are still to do:

- **Starting the modems from the mux needs more work.** "Start with the mux" and the status page's **Start** button start the modem programs, but before starting Mercury the mux doesn't clear the sound devices saved in `mercury.ini`, as `Start-Mercury.bat` does: the file is in Program Files, which the mux can't change without administrator rights. On the test bench, Mercury started with its devices still saved **crashed Windows Audio**, and every modem lost its sound. Until this is fixed, **start Mercury with `Start-Mercury.bat`**, and don't tick "Start with the mux" for Mercury. Data2G can be started by the mux as long as Windows Audio is running (set `clear_sound_devices = true` if it hangs on a saved device). If it happens: close the modems, run `net start audiosrv` in an administrator prompt, restart Voicemeeter's audio engine if you use it, and start the modems again with the launchers.
- **Data2G's signal reports jump.** Data2G doesn't send VARA's `SN` (signal-to-noise) line, which VarAC builds its reports from. The mux gives VarAC one from Data2G's own measurement of each burst it hears, so CQs show an SNR, QSOs carry `<R+nn>` reports and pings are answered. But Data2G's numbers depend on the kind of burst, not on how strong the signal is: on a test bench, call and disconnect bursts read about 40-50 dB and data bursts about 5-18 dB, and lowering the signal by 20 dB changed neither. So a report can be +48 on one QSO and +13 on the next, and says little about the path. The numbers are Data2G's own; the mux doesn't change them.
- **VarAC sees Mercury and Data2G as VARA HF v4.9.3.** VarAC only accepts VARA's own version answer: with Data2G's it logs "Failed to read VARA version" at every start, and it ignores Mercury's. So when VarAC asks the version and Mercury or Data2G answers, the mux tells VarAC `VERSION VARA HF v4.9.3`, a fixed answer that stands for "this modem works with VARA's interface". It doesn't mean VARA is running. VARA's own answer always passes unchanged. Effects:
  - VarAC's log and its version replies to other stations name VARA HF v4.9.3, not Mercury or Data2G;
  - the status page and the mux's log show the modem's real answer;
  - to turn it off, set `version_to_app = ""` under `[fixups]` in the mux's settings file. VarAC then gets the modem's own answer, and its version error comes back with Data2G.
- **Other modems with VARA's interface** (the "Other (VARA interface)" type, such as Aether) get no fix-ups, and their own answer to VarAC's version question passes unchanged. If VarAC says "Failed to read VARA version" with one, please report it (section 11).
- **Data2G may send a beacon or broadcast late.** During a QSO, or while it hears another station transmitting, Data2G holds a beacon or broadcast and sends it when the channel is free, up to a minute later. VarAC shows it as sent straight away. VARA and Mercury send at once.
- **Data2G can hang on a saved sound device** (section 4.2). Set `clear_sound_devices = true` on the Data2G modem to have the mux, and `Start-Data2G.bat`, take the devices out of Data2G's settings file before each start; then pick them in the Data2G window. Off by default.
- **Data2G hangs if it starts while Windows Audio is down.** See section 9.
- **Restarting VARA can stop Windows Audio** (seen on the test bench): sound stops for every program. Run `net start audiosrv` in an administrator prompt. Starting the modems with "Start with the mux", rather than restarting them while they run, avoids it.
- **Elgato's audio software** (for Elgato microphones and capture cards) crashed together with Windows Audio on the test bench. If you have it and sound keeps failing, close it before starting the modems.
- **Changes on the configuration page need a restart** of the mux. VarAC's link to the mux drops for a few seconds; the modem programs keep running.
- **One bandwidth for every modem.** VarAC's bandwidth setting (500, 2300 or 2750 Hz) is sent to every modem as it is.
- **Mercury broadcasts are short.** Broadcasts go out on Mercury's most robust mode, which holds 77 characters of text in one frame (VarAC allows 150). The status page warns when a broadcast is too long.
- **Windows may block `modem-mux.exe`.** It's signed with GnuPG (section 2.1), not with a Windows code-signing certificate, so Windows SmartScreen may warn on the first start ("More info", then "Run anyway"). Microsoft Defender may also remove the program. If `modem-mux.exe` disappears from its folder, check **Windows Security → Virus & threat protection → Protection history**, and restore it there if you trust the download.
- **Windows only.** The mux, VarAC and the modems run on the same Windows PC.

## 11. Reporting a problem

Please report problems on GitHub: https://github.com/VikingNation/modem-multiplexer-public/issues

Include:

1. **What happened, and what you expected.** For example: "N1CALL called me on Data2G; VarAC showed the link but no text came through."
2. **When:** the date and time, local or UTC (say which), so the log lines can be found.
3. **Versions:**
   - the mux's version and commit, shown at the bottom of every page (for example "Version 0.1.0-beta3 · commit 3f82862");
   - VarAC's version;
   - each modem's version, shown on the status page.
4. **The traffic log** for that time: `logs\<callsign>-<time>.jsonl`, next to the configuration file (section 8). The file name gives the start time, so pick the one that was running then.
5. **The console output**: the text in the mux's window. Select it, copy it, and paste it into a text file.
6. **Your configuration file** (`mux.toml` or the name you gave), if the problem is about ports or setup.

**Before you send logs, look through them.** The traffic log records everything VarAC and the modems exchanged: the callsigns you worked and the text of your messages. Remove anything you don't want to share.

## 12. Command line reference

```
modem-mux.exe [-c FILE] [--check] [--replay LOG.jsonl [--verbose]]
```

| Option | What it does |
|---|---|
| `-c FILE` | The configuration file (default `mux.toml`). If it doesn't exist, the setup wizard opens |
| `--check` | Load the file, print the port plan and exit |
| `--replay LOG.jsonl` | Run a recorded traffic log through the mux's fixes and print what it would have done (`--verbose` prints every line). For troubleshooting |
| `MUX_NO_BROWSER=1` | Environment variable: don't open the browser on a first start |
| `RUST_LOG=debug` | Environment variable: more detail in the console (or `level = "debug"` under `[log]`) |

**Security:**

- The pages answer only on 127.0.0.1 by default.
- The configuration page, wizard and buttons only work from the PC itself.
- If you set the port's address to `0.0.0.0` in the file to see the status page from another PC, anyone on your network can see it and press Force disconnect.
