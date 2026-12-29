# Modem Multiplexer: user guide

![Modem Multiplexer logo](images/logo.png)

The Modem Multiplexer lets **VarAC use several HF and FM modems at once on one radio**: VARA (HF or FM), Mercury, Data2G and ARDOP, and other modems with VARA's interface listed in its modem catalog, such as Aether (section 6). It works the way an RMS Trimode gateway does. VarAC sees one VARA modem. Behind it, the mux:

- keeps every modem listening,
- lets whichever modem hears a call answer it,
- sends your own calls, CQs and broadcasts on the modem you pick.

**The mux changes the modems' own settings files.** Its setup wizard writes the ports into each modem's settings file (`VARA.ini` or `VARAFM.ini`, `mercury.ini`, `ARDOP_Win TNC.ini`, Aether's `station.toml`) and makes a Data2G settings file for each callsign, in `C:\Users\<you>\AppData\Local\Data2G`. If you turn on `clear_sound_devices` for a Data2G, the mux also takes the sound devices out of that file each time it starts Data2G (section 4.2); by default it leaves them alone. It backs up every file before the wizard changes it. Section 8 lists every file the mux writes and where it is.

```
            VarAC  (talks to the mux as if it were VARA)
              |
       Modem Multiplexer   ── status page: http://127.0.0.1:8088
      /     |      |      \      \
   VARA  Mercury  Data2G  ARDOP  Aether   (each on its own ports, all on the same radio audio)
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
  - Data2G (`data2g-gui.exe` or `data2g-web.exe`),
  - ARDOP: `ARDOP_Win.exe` (installed with Winlink Express). **New in beta4** (see section 10). ardopcf (`ardopcf.exe`) can be added by hand, but hasn't been tested.
- **One copy of each modem program per callsign, for VARA and Mercury.** They keep their ports in their own folder (`VARA.ini`, `mercury.ini`), so two callsigns can't share one copy. Copy the folder to make a second copy, for example `C:\VARA` to `C:\VARA-N0CALL`. Data2G doesn't need a copy: one Data2G program serves every callsign, because each callsign gets its own Data2G settings file (section 3).
- **Radio control through FLRIG**, as VarAC normally uses. VarAC keys the radio itself; the modems don't.

## 2. Install

### 2.1 From the release zip

Download `modem-mux-<version>.zip` and, beside it, `modem-mux-<version>.zip.sig` (its signature). Unzip it into a folder of its own, for example `C:\modem-mux`. The program (`modem-mux.exe`), the companion app (`mux-companion.exe`), their signatures (`.asc`), the launchers (`Start-Mux-WebUI` and `Start-Mux-GUI`, a `.bat` and a `.ps1` of each), `mux.example.toml`, this guide, `DISCLAIMER.txt`, `LICENSE` and `THIRD-PARTY-NOTICES.txt` stay together in that folder.

**Check the download (recommended).** The zip, and the two programs inside it, are signed with the author's GnuPG key (K3JSJ@arrl.net), the key published at https://k3jsj.net. Key fingerprint:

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

The program is `target\release\modem-mux.exe`. Each build records the git commit it was made from, which the pages show at the bottom ("Version 0.1.0-beta4 · commit …").

A release build also makes this guide as a PDF, `target\release\modem-mux-user-guide.pdf`, to hand out with the program. Edge (or Chrome) prints it during the build. Set `MUX_NO_PDF=1` to skip it. If no browser is found, the build only warns.

## 3. First start: the setup wizard

**Where the configuration file is.** Started without a file name, the mux uses, in this order:

1. the file named by the `MUX_CONFIG` environment variable, if it is set;
2. `mux.toml` next to `modem-mux.exe`, if it is there (how earlier versions kept it);
3. otherwise `mux.toml` in your profile folder, `%APPDATA%\modem-mux`, which is `C:\Users\<you>\AppData\Roaming\modem-mux`. A new installation keeps its configuration here, and the mux makes the folder.

To use another file, give it with `-c`, preferably as a full path:

```
modem-mux.exe -c "C:\Users\<you>\AppData\Roaming\modem-mux\mux-n0call.toml"
```

The mux never looks for the configuration in the current folder unless you give a file name without a folder (with `-c` or `MUX_CONFIG`). That matters when another program starts the mux, for example a logging program or a launcher: the mux finds its file whatever folder that program starts it in. If the program lets you give arguments, give `-c` with the full path; if it doesn't, set `MUX_CONFIG` to the full path (in Windows, **Edit environment variables for your account**), then restart that program so it picks it up. The console's first line says which file the mux uses and why.

Or use one of the launchers in the program's folder. They find `modem-mux.exe` next to them, or in `target\release`:

- **`Start-Mux-WebUI.bat`** opens the mux's pages in your web browser; **`Start-Mux-GUI.bat`** opens them in a window of their own, the companion app. Closing that window also shuts down the mux and its modem programs (section 5); closing the web browser doesn't. Otherwise the two are the same. (They replace beta3's `Start-Mux.bat`.)
- **Double-click one** and it uses `%APPDATA%\modem-mux\mux.toml`. It doesn't ask, and it doesn't use a `mux.toml` beside the program (it warns if there is one).
- **For another file,** give its name: `Start-Mux-WebUI.bat mux-n0call.toml`. Without a folder, the name is looked for in the launcher's folder, then in `%APPDATA%\modem-mux`; a new file goes in the second. For a double-click, make a shortcut to the launcher and add the file name at the end of its **Target**.
- **To check a file** and show its ports, add `check`: `Start-Mux-WebUI.bat mux-n0call.toml check`, or only `Start-Mux-WebUI.bat check` for the usual file.
- **From PowerShell:** `.\Start-Mux-WebUI.ps1`, with `-Config mux-n0call.toml` and `-Check` if wanted. `Start-Mux-GUI.ps1` takes the same, and needs `Start-Mux-WebUI.ps1` beside it.

![The status page in the companion app's own window, opened by Start-Mux-GUI.bat](images/gui-window.png)

**If that file doesn't exist yet, the setup wizard opens** (http://127.0.0.1:8088/wizard). Until a configuration file exists, the other pages send you to the wizard too. You can also open the wizard at any time from **Setup wizard** at the top of the configuration page, for example to add another callsign.

The wizard has four steps.

### Step 1: callsign and file

![Setup wizard, step 1: the callsign N0CALL and the configuration file](images/wizard-1-callsign.png)

- **Callsign:** your callsign, without `/P`, `-1` and the like. It is checked as you type, and must follow the usual pattern: a prefix (K, VE, 2E…), the call area digit, then 1 to 4 letters, such as N0CALL, VE3XYZ or 2E0ABC.
- **Save the configuration in this file:** required.
  - The name must end in `.toml`.
  - A name without a folder goes next to the file the mux was started with.
  - **Use the current file** fills in the mux's own file.
  - A file that doesn't exist yet is created.
  - If the file exists, the callsign is added to it, and the old version is kept as a backup.

### Step 2: modems

![Setup wizard, step 2: VARA, Mercury, Data2G, ARDOP and Aether ticked, with each one's program, and Aether on HF](images/wizard-2-modems.png)

- Tick the modems to use for this callsign: **VARA**, **Mercury**, **Data2G**, **ARDOP**, and the other modems in the modem catalog (section 6), such as **Aether**.
- For each one, choose the program:
  - **Found on this PC:** programs found in `C:\`, Program Files and your Programs folder. Programs another callsign already uses are marked.
  - **Browse…** opens a normal Windows file picker.
- **ARDOP** is ARDOP_Win, which Winlink Express installs in its own folder (usually `C:\RMS Express`). The wizard changes its port, so **if you also use ARDOP in Winlink Express, give the mux its own copy:** copy `ARDOP_Win.exe` to a new folder, such as `C:\ARDOP`, start it once, set its sound card and callsign, save, and close it. Then pick that copy. The next step warns you if you picked Winlink Express's own. ardopcf isn't offered here: add it on the configuration page (section 10).
- **Winlink Express on the mux's ARDOP (new in beta5).** Winlink Express can use the ARDOP behind the mux, in turn with VarAC. On the configuration page, set the ARDOP modem's **Winlink Express port** to 8200 (`host_port = 8200` in the file). Winlink Express keeps its usual settings, 127.0.0.1 and port 8200.
  - Give the mux its own copy of ARDOP, as above, on another port, such as 18900.
  - Start the mux before opening an ARDOP session in Winlink Express. If Winlink Express was first, close its ARDOP session: the mux takes the port 2 seconds later.
  - While its ARDOP session is open, Winlink Express has the station: VarAC's calls and CQs aren't sent, its broadcasts wait (up to 10 minutes), and no other modem answers calls. During a VarAC call Winlink Express can't connect.
  - Winlink Express still starts its own ARDOP_Win, which can't get the port and does nothing but listen to the sound card. It goes when the session is closed.
  - The status page has a **WINLINK (ARDOP)** line under VarAC. Its circle is green while Winlink Express is connected. Its calls show like VarAC's, with the callsigns, width, signal, speed and data waiting, and **Force disconnect** works on them.
  - Winlink Express takes the radio's COM port and keys the radio itself. If VarAC, FLRIG or Hamlib has that port, Winlink Express can't open it, and the reverse. The mux never opens it. If the mux reads the frequency from FLRIG or Hamlib on that port, it can't while Winlink Express has the port. To let both use the radio, share the port (section 4.4).
- **Aether** serves several callsigns from one copy: each callsign needs its own radio in Aether. Before setting up a second callsign, add a radio for it in Aether's **Setup**.
- **HF or FM?** is asked for Aether, and for any modem you added to the catalog: the same program can do either, so the mux can't tell. You must choose one. If the Aether radio's own settings say otherwise, the next step says so; change it in Aether.
- **Start it with the mux:** the mux starts the program when the mux starts. **Don't tick it for Mercury yet** (start it from its own shortcut: started by the mux, it crashed Windows Audio on a PC with VB-Audio loopback devices, section 10). This is ticked for Data2G, because the mux starts Data2G with the callsign's own settings file (`--config`), which holds its ports. Data2G started from its own shortcut uses its usual settings file instead. To start Data2G yourself with the callsign's file, use **Start** on the status page (section 5). It is ticked for ARDOP too: ARDOP_Win closes whenever the mux disconnects, and the mux then starts it again.

### Step 3: check

![Setup wizard, step 3: VarAC's ports, each modem's ports, and what changes in each modem's settings file](images/wizard-3-check.png)

Nothing is written until you press **Apply**. This page shows:

- **VarAC's ports:** the ports to enter in VarAC (section 4.1). For your first callsign this is normally VarAC's usual 8300 (data 8301) and KISS 8100, so VarAC needs no change.
- **Each modem's ports**, chosen so they are free both in the file and on this PC: command from 18300 (data is command + 1) and KISS from 18100. ARDOP has no KISS port.
- **What changes in each modem's own settings:**
  - **VARA:** `TCP Command Port` and `KISS Port` in `VARA.ini` (or `VARAFM.ini`), next to the program.
  - **Mercury:** `arq_tcp_base_port` and `broadcast_tcp_port` in `mercury.ini`, plus a separate `ui_port` if another Mercury copy already uses the same one.
  - **Data2G:** a settings file of its own for each callsign, `data2g-<callsign>-modem-mux.conf` (for example `data2g-N0CALL-modem-mux.conf`), in the same folder as Data2G's usual `data2g.conf`. That is normally your Windows profile's Data2G folder, `%LOCALAPPDATA%\Data2G`, which is `C:\Users\<you>\AppData\Local\Data2G` (for example `C:\Users\<you>\AppData\Local\Data2G\data2g-N0CALL-modem-mux.conf`). If you run a portable Data2G that keeps a `data2g.conf` next to its program, the file goes next to the program instead. The wizard's summary shows the full path it used. The wizard makes it as a copy of that `data2g.conf`, so the sound card and rig settings carry over. Then it sets `command_port`, `kiss_port` and `mycall` (the callsign) in the copy. Data2G's usual file isn't changed. The mux starts Data2G with `--config "<that file>"`, so its ports come from that file, as VARA's and Mercury's come from theirs. It also gives Data2G `--kiss-bw 500`, which keeps its broadcasts within 500 Hz (section 10). If the file is there already (the callsign set up again), the wizard changes it in place, after a backup.
  - **ARDOP:** `TCPIP Port` in `ARDOP_Win TNC.ini`, next to the program. The port is also put in Arguments (`TCPIP <port> 127.0.0.1`), so that two copies can run at once.
  - **A modem from the catalog (Aether):** the keys its catalog entry names, the same as the **Set *modem*'s ports** button on the configuration page. For Aether: `callsign`, `[host] bind` and `[kiss] bind` in the radio's `station.toml`. The first radio's is `%APPDATA%\aether-hf\station.toml`, and each added radio has its own in `%APPDATA%\aether-hf\radios\<number>\station.toml`. The wizard picks a radio no other callsign of the configuration uses: one that holds this callsign already, else the first radio, else any free one. If several radios hold the callsign (an old radio left over), it picks the newest file and says so. **Settings file** lists all the radios' files, so you can pick another. A radio other than the first is saved as the modem's **Settings file** in the configuration. If every radio is another callsign's, the wizard says to add one in Aether's Setup.
- **The version answer** (section 7). The wizard sets **VARA compatible**, with VARA HF v4.9.3 (and VARA FM v4.4.3 if an FM modem needs it), because VarAC reads only VARA's wording. It holds for every callsign in the file. A choice already in the file stays as it is.
- **Warnings**, for example:
  - **"VARA looks to be running"** (for Aether, "Aether is running": any copy of `aetherd.exe` counts, since its radios share the program). A modem that is running writes its settings back when it closes, which would undo the change, so the wizard leaves its file alone. Close the modem and press **Check again**, or set the ports in the modem by hand.
  - **No `VARA.ini` yet.** A VARA copy that has never been run has no `VARA.ini`. Start it once, close it, then press **Check again**.
  - **No `ARDOP_Win TNC.ini` yet.** The same: start that copy of ARDOP_Win once, set its sound card, close it, then press **Check again**.
  - **No `data2g.conf` to copy.** Data2G creates its settings file when it saves its settings. Run Data2G, set it up (sound card, rig) and save, close it, then press **Check again**.
- **If the callsign is already in the file,** tick **Set it up again** to replace it. It keeps its existing VarAC and modem ports.

### Step 4: done

![Setup wizard, step 4: the files written and what is still to do](images/wizard-4-done.png)

The page lists:

- what was written, and the backup made of each file,
- what is still to do, for example VarAC's ports.

**Restart the multiplexer now** restarts the mux from the file you saved to, and then opens the status page. If you saved to a different file from the one the mux was started with, start it with that file from now on (`-c "<file>"`, or give it to the launcher).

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
  - **ARDOP_Win:** in **Settings > Virtual TNC Setup**, leave **Enable Optional TNC Radio Control** off.

  If the modems opened the radio's control port themselves, they would fight over it. Winlink Express keys the radio itself: section 4.4 shows how it and FLRIG can share the radio.
- **Audio:** every modem uses the **same** sound device for the radio:
  - **Input:** the radio's receive audio.
  - **Output:** the radio's transmit audio.

  Windows shares the device between them. Only one modem transmits at a time.
- **Data2G's sound devices: optionally cleared at each start.** Data2G can hang at start-up if a sound device saved in its settings misbehaves (seen with VB-Audio loopback devices, before the fix in section 10, "Windows Audio and VB-Audio loopback devices"). If that happens to you, set `clear_sound_devices = true` on the Data2G modem (or tick **Clear sound devices before start** on the settings page): the mux then takes `input_device` and `output_device` out of the callsign's Data2G settings file just before it starts Data2G, and you pick the devices in the Data2G window once it is up. **By default this is off** and Data2G keeps the devices you picked.
- **Voicemeeter, VB-CABLE or another VB-Audio loopback device:** install its latest version, then turn **Audio enhancements** off for it in Windows (section 10). An ordinary radio sound card doesn't need this.
- **Ports:** the wizard sets them. To change them later, use the configuration page (section 7) and the modem's own settings, and keep the two the same.

### 4.3 How the modems share the radio

- **Listening:** every modem with **Listen for calls** on (the default) listens on the radio's frequency.
- **A call comes in:** the first modem that hears a call answers it and holds the session. The others stop listening at once, so nothing else keys up. They start listening again 3 s after the session ends; this guard time is a setting. If the modem that held the session transmits again after it ended (Data2G does, for a few seconds), the others wait until it has stopped and then the guard time. After a Data2G session they wait at least 8 s. The log shows this as `M2 <modem>: on the air …` and `off the air …`.
- **Calls, CQs, beacons and broadcasts you send** go out on the station's **TX modem**, which you pick on the status page. The other modems pause while you are on the air.
- **Heard on any modem:** CQs, beacons and broadcasts heard on any modem reach VarAC.
- **BUSY and PTT:** VarAC sees `BUSY` while any modem hears activity. It sees `PTT ON` while any modem transmits.
- **PTT safety limit:** if PTT stays on for 120 s, the mux tells VarAC to unkey and shows a warning.

### 4.4 Share the radio between FLRIG and Winlink Express

With this setup, **Winlink Express controls and keys the radio** through its CAT port, while **FLRIG reads the radio** and gives the frequency and mode to the mux for the status page. FLRIG keys the radio only if another program, such as VarAC, asks it to; the mux never does. It works for Winlink Express's VARA HF and ARDOP sessions.

Two programs can't open the same COM port, so a port splitter makes two virtual ports from the radio's one. The steps use [VSPE](https://eterlogic.com/Products.VSPE.html) (Virtual Serial Ports Emulator, a separate Windows program) and an Icom IC-7300 at 19200 baud. **Your COM port numbers, speed and radio address may differ.**

```
                       +-- COM4 --  FLRIG  -- 127.0.0.1:12345 --  Modem Multiplexer
  Radio -- COM3 -- VSPE                 (reads)                     (reads only)
                       +-- COM5 --  Winlink Express
                                        (frequency, mode and PTT)
```

| Program | Connects to | What it does |
|---|---|---|
| VSPE splitter | COM3, the radio's own port | Shares it as COM4 and COM5 |
| FLRIG | COM4 | Reads the radio. Keys it only when a program such as VarAC asks |
| Winlink Express | COM5 | Sets the frequency and mode, and keys the radio |
| Modem Multiplexer | FLRIG, 127.0.0.1 port 12345 | Reads the frequency and mode. Never opens a COM port |

**Before you start:** close every program that uses the radio's COM port. Set the radio's transmit time-out timer (on the IC-7300, **Time-Out Timer (CI-V)**), so that it can't stay keyed if the link fails. Make the first tests into a dummy load.

**On the IC-7300, turn USB SEND off:** **MENU > SET > Connectors > USB SEND/Keying > USB SEND**, and choose **OFF**. Otherwise the radio can transmit when a program or the port splitter changes the USB port's RTS or DTR line. With it off, programs key the radio by CAT command, as in the steps below; a program set to key by RTS or DTR no longer can.

#### Step 1: the port splitter (VSPE)

1. Create a **Splitter** device. Under **COM Port to use as a data source**, choose the radio's port (COM3).
2. Under **Virtual COM Ports the applications will connect to**, use **Add virtual port…** to add COM4 and COM5.
3. Click each virtual port in the list and check that **Allowed to receive data** and **Allowed to send data** are ticked. FLRIG has to send commands even to read the radio.
4. Leave **Special mode** and **Only first connected client can write data and update modem registers** unticked. With the second one on, Winlink Express couldn't key the radio if FLRIG connected first.

![VSPE's Virtual Splitter: COM3 as the data source at 19200 baud with no handshake, shared as COM4 and COM5](images/rig-vspe-splitter.png)

5. Press **Settings…** beside COM3. Set **Speed** to the radio's (19200), **Flow control** to **None**, **Parity** to no, **Byte size** to 8 and **Stop bits** to 1. Press **OK**.

![VSPE's serial port settings for COM3: speed 19200, flow control None, no parity, 8 bits, 1 stop bit](images/rig-vspe-port.png)

6. The line under COM3 must now say **Handshake=None**. Press **OK** and start the emulation.

> **Flow control must be None.** With XON/XOFF flow control, the bytes `11` and `13` mean "resume" and "pause", but Icom radios use them as ordinary data. The link can then freeze during a transmission, and the radio stays keyed because "stop transmitting" never reaches it.

#### Step 2: FLRIG

In **Config > Setup > Transceiver**, on the **Xcvr** page, choose the radio and the first virtual port, **COM4**. Set the radio's baud rate, and leave **RTS/CTS**, **RTS +12 v** and **DTR +12 v** unticked. Press **Init**; **Connected** turns green.

![FLRIG's Xcvr page: IC-7300 on COM4 at 19200 baud, RTS/CTS unticked, connected](images/rig-flrig-port.png)

On the **PTT-Generic** page, set **CAT** to **BOTH**, **RTS** and **DTR** to **OFF**, and the separate port to **NONE**. FLRIG then keys the radio by CAT command, and only when a program such as VarAC asks it to.

![FLRIG's PTT-Generic page: CAT set to BOTH, RTS and DTR off, and no separate PTT port](images/rig-flrig-ptt.png)

- **Poll page:** untick **ALC**, **SWR** and **power out**, which FLRIG reads while the radio transmits. The mux needs only the frequency and mode, so you can untick the rest too.
- **Restore page:** untick what you don't want FLRIG to change. FLRIG writes settings to the radio when it connects, so connect it **before** you start a Winlink session, not during one.

VarAC can keep keying the radio through FLRIG (section 4.2) with these settings. Don't let VarAC and Winlink Express transmit at the same time.

#### Step 3: Winlink Express

Open the radio settings from the session window. Choose the radio, and under **Radio Control Port** the second virtual port, **COM5**, at the same baud rate, with **Enable RTS** and **Enable DTR** unticked. Under **PTT Port**, choose **CI-V** (for an Icom), so Winlink Express keys the radio by CAT command. Press **Update**.

The VARA HF and ARDOP sessions each have their own radio settings window. Check both.

![Winlink Express's radio settings for VARA HF: Icom 7300, control port COM5 at 19200 baud, PTT port CI-V](images/rig-winlink-vara.png)

![Winlink Express's radio settings for ARDOP: the same, control port COM5 at 19200 baud, PTT port CI-V](images/rig-winlink-ardop.png)

To send through the mux, the sessions' modem ports must be the mux's: the VarAC command port (normally 8300) for VARA HF, and the **Winlink Express port** (normally 8200) for ARDOP (section 3). Only one program can use the VarAC port at a time, and a new one takes it from the other, so close VarAC before a VARA HF session.

#### Step 4: Modem Multiplexer

On the configuration page, on the callsign's card, set **Radio** to **FLRIG**, the address to 127.0.0.1, and leave the port empty for the usual 12345. Press **Test radio**: it shows the frequency. Then press **Save** and **Restart multiplexer**. Section 7 ("Radio frequency") describes the fields.

![The callsign's card on the configuration page: Radio set to FLRIG at 127.0.0.1, read every 2 seconds](images/rig-mux.png)

#### Start in this order, and check

1. Start VSPE, then FLRIG, then the mux, then Winlink Express.
2. The status page shows the radio's frequency. Turn the dial: it follows within a few seconds.
3. Choose a channel in Winlink Express: the radio changes frequency, and so does the status page.
4. Make a short call into a dummy load. The radio must go back to receive after **every** transmission. The status page doesn't read the radio while it transmits, so the frequency can lag a little.

**If the radio stays keyed,** turn it off. Then close FLRIG and Winlink Express, stop VSPE, and check **Flow control** in step 1 and, on an IC-7300, that **USB SEND** is **OFF**. If it happens again, keep FLRIG closed while you use Winlink Express: only the frequency on the status page is lost.

## 5. Everyday use

1. Start the **modem programs**, or let the mux start the ones marked "Start with the mux" (not Mercury yet: section 10). For Data2G, use **Start** on the status page (below) rather than its own shortcut, so it gets the callsign's settings file and ports.
2. Start the **mux**:
   ```
   target\release\modem-mux.exe
   ```
   (add `-c "<file>"` for a file other than the usual one: section 3), or double-click `Start-Mux-WebUI.bat` or `Start-Mux-GUI.bat`. Keep its console window open. It shows what happens and any warnings. Ctrl-C stops it.
3. Start **VarAC** (one per callsign).
4. Open the **status page**: http://127.0.0.1:8088.

Things that are fine to do while it runs:

- **Close or restart a modem.** VarAC stays connected while any of the station's modems is up. A modem that comes back gets VarAC's settings again by itself.
- **Change the TX modem.** If you change it during a QSO, the change happens when the QSO ends.
- **Restart the mux** from the status page or the configuration page. VarAC's link drops for a few seconds and comes back. The modem programs keep running.

### Starting Data2G yourself

Start Data2G with **Start** on its card on the status page, or tick "Start with the mux". Both start it with the callsign's own settings file and ports; its own shortcut uses Data2G's usual settings file instead. Windows Audio must be running, or Data2G hangs (section 9).

To stop, press **Shut down** under **Multiplexer**, at the bottom of the status page. It asks first. Leave **Also close the modem programs** ticked to close every modem in the configuration as well, whether the mux started it or not. Each modem is asked to close, as its close button would, so it saves its settings. One still open after 15 s is closed by force. Untick the box and the modems keep running for the next time the mux starts.

**In the companion app's window, closing the window does the same:** the mux shuts down and every modem in the configuration closes. It asks first only if a callsign is in a session. To keep the modems running, use **Shut down** with the box unticked instead, then close the window. If the window shows a mux on another PC, only the window closes.

## 6. The status page

http://127.0.0.1:8088. It updates every second. The top right corner says whether the mux answers (**Live** or **Not reachable**). Phones and tablets can use it once you pair them ("The Phones/Tablets page" below). There is one card per callsign:

![The status page: N0CALL connected to N2CALL on VARA, transmitting, with the other modems below](images/status.png)

- **State:** Idle, Calling, Answering, Connected or Disconnecting, and for how long.
- **The link:** who is connected and at what bandwidth, and under it the modem that carries the call. That can be another one than the TX modem: any listening modem answers calls.
- **Dial frequency**, mode and band, if you set up a radio program for the callsign ("Radio frequency" in section 7).
- **Radio** (RX or TX), **signal** (SN), **speed**, and the bytes still **waiting to send**.
- **TX modem:** one button per modem. Click one to send your calls, CQs and broadcasts on it. ⚠ marks a modem that isn't connected. The choice is remembered across restarts.
- **What is connected:** VarAC, then each modem. A filled green dot is connected. For each modem:
  - **Version:** what the modem reports. For Mercury it shows the real program version first, because Mercury always reports "VARA version 4.9.0 registered". This is the modem's own answer, not what VarAC is told (see "VarAC sees Mercury and Data2G as VARA HF v4.9.3" in section 10).
  - **Tags** for TX, listening, session, BUSY and PTT.
  - **SN** and **when it was last heard.**
  - **Program**, with a **Start** button for a modem program that isn't running. The mux never restarts a modem by itself.
- **Details** opens the ports, each VarAC and modem link, and counters for the fixes the mux applied (see [`01-mercury-varac-fixups.md`](01-mercury-varac-fixups.md)). Counted problems, such as lost data, are always shown on the card.
- **Force disconnect** ends a stuck session, after asking you to confirm. Used again while the modem is still disconnecting, it closes the session at once.

![Details opened: ports, links and counters](images/status-details.png)

**About**, at the top, opens a page saying which version this is and what the program is for. Click **A message from ARSFi** there to read ARSFI's request about testing experimental modems on the air: use direct peer-to-peer sessions, away from Winlink gateways and the ACDS sub-bands. **Show Band Plan** shows the proposed frequency plan ("The band plan" below). The page's **User guide** link opens this guide as a PDF in a new tab (`user-guide.pdf`, from next to `modem-mux.exe` or its `docs` folder), and **Source** links to the project on GitHub. **Show the disclaimer** there shows `DISCLAIMER.txt`, the program's disclaimer and terms of use, **Show the licence** shows `LICENSE` (the MIT License), and **Show the third-party notices** shows `THIRD-PARTY-NOTICES.txt`, the licences of the open-source libraries built into the program. The mux reads each file when it is asked for, from next to `modem-mux.exe` (or the folders above it, or next to the configuration file); if it is missing, empty, too big or not UTF-8 text, the page says so.

**Check for updates**, near the top of About on the mux PC, looks for a new version of the program and downloads the latest modem catalog and compatibility list from `downloads.k3jsj.net`. The catalog and the list are downloaded only when you press it; by itself, the mux only looks for a new version ("New versions" below).

![The top of the About page, with Check for updates](images/about.png)

**Support App**, beside **About** at the top, opens a page with a link for supporting the developer with a donation. It's optional: the program works the same without one.

**Colour scheme**, at the right end of the menu bar on every page (on a phone, tap the half-filled circle), changes the colours at once:

- **System:** follows the device's own light or dark setting.
- **Light**
- **Dark**
- **Night (red):** dim red on black, which keeps your night vision in the shack.

Each phone, tablet or other PC keeps its own choice in its browser. The choice made on the mux PC is saved in the configuration file, and is what a device shows until you pick one there. Clearing the browser's cookies, or private browsing, loses a device's choice.

**New versions:** shortly after it starts, and once a day, the mux asks `downloads.k3jsj.net` whether there is a new version of the program. If there is, the status page shows it with the release notes and, on the mux PC, a download link. **Dismiss** hides it until the next version. The mux sends only its own version number: no callsign and nothing from your configuration. It never downloads or installs a new version; you do. The notice is shown only if the file is signed with K3JSJ's key. To turn this off, clear **Check for new versions automatically** on the configuration page.

Below the cards, the **event log** lists events newest first:

- **Callsign** shows only one callsign's events.
- **Warnings** are highlighted; **Warnings only** hides everything else.
- **Show detail** adds the routine fixes.

![The event log](images/status-events.png)

### The Phones/Tablets page: control from a phone

**Phones/Tablets**, at the top of the pages on the mux PC, lets a phone or tablet watch and control the station from its web browser. **A device that isn't paired gets only the pairing page:** it can't watch either.

**Which networks:** the configuration page has two switches under **Dashboard**. They take effect at once.

- **Allow paired devices on the home network** (on at first): the phone is on the same network as the mux PC. This means whatever private network the PC is on, so turn it off if you take the PC to a hotel or other public Wi-Fi.
- **Allow paired devices over Tailscale** (off at first): the phone can be anywhere. Install [Tailscale](https://tailscale.com/download) on the mux PC and on the phone, with the same account.

The mux answers on a network only while a device is paired or being added. Turning a switch off, or removing a phone, cuts it off at once. The mux PC's own page, http://127.0.0.1:8088, always works.

**To pair a phone:**

1. On the mux PC, open **Phones/Tablets** and press **Show QR code**.
2. Scan it with the phone's camera and open the link. It opens in the phone's default browser (often Safari on an iPhone), and only that browser is paired.
3. Check the name and tap **Pair this phone**. The status page opens.

Each browser is paired on its own. If you get the pairing page again after pairing, you may be in another browser, such as Firefox instead of Safari, or in a private tab: pair there too, and remove the entry you don't use.

![The Phones/Tablets page showing a QR code, the address and the code to type](images/phones.png)

To pair another browser, or without scanning, open the address shown under the QR code in that browser and type the 8-character code. It is the same code, with the same limits: it works once, for 5 minutes, and ends after 10 wrong tries (5 from one device).

![The status page on a paired phone](images/status-phone.png)

| A paired phone can | Only the mux PC can |
|---|---|
| Watch the status and events | Start a modem's program |
| Change the TX modem | Restart or shut down the mux |
| Force disconnect | Use the configuration page and the setup wizard |
| | Change the modem catalog or check for updates |
| | Add and remove phones, and see file paths |

- **To remove a phone,** press **Remove** beside it, or **Remove all phones**. It is cut off at once. Do this if you lose a phone.
- A phone that isn't used for 90 days has to be paired again.
- The pairing belongs to the browser it was made in. Another browser on the same phone, a private tab, or (on an iPhone) an icon on the home screen may have to be paired separately. So may the same browser at another address: over Tailscale as well as the home network, or after the PC's address has changed.
- The event log on the mux PC and the traffic log (section 8) say which phone changed something, by the name it was paired with.
- You are the control operator of what your station sends, also from a phone. Check the rules that apply to you.

**How safe is it?** The pages use plain `http`, without encryption of their own. Over **Tailscale** the connection between the phone and the PC is encrypted by Tailscale. On an ordinary **home network** address it isn't: someone on the same network who can read the traffic could see the code or copy the phone's access, and then watch the station, change the TX modem and Force disconnect until you remove that phone. Use Tailscale if you can, and turn the home network switch off if you don't need it. **Never open the mux's port to the internet** (port forwarding, a tunnel, Tailscale Funnel).

### The Modems page

**Modems**, at the top of the status, configuration and About pages, shows which modems the mux knows and how well each has been tested.

![The Modems page: the compatibility table](images/modems.png)

- **Compatibility** (click the heading to close or open it) is a table of every modem against the client programs: VarAC, SafecomLink, Winlink Express (RMS Express), RMS Trimode, BPQ32 and QtTermTCP. **The chart shows what the author, K3JSJ, has tested.** Other members of the community have tested too, but their feedback isn't in it yet. So far every modem listed is validated with VarAC and SafecomLink, VARA HF, VARA FM and ARDOP with Winlink Express, and VARA HF and ARDOP with QtTermTCP. Point at a status to see the versions tested and the date, where they were recorded (a phone shows them under it). You can't change the chart. Each status says:
  - **Validated:** tested with the Modem Multiplexer and that program; it works. A note below the table may give its limits.
  - **Works, with known issues:** it works; the note below the table says what doesn't.
  - **Doesn't work:** tested, and it doesn't work with that program yet.
  - **Not tested:** the author hasn't tried it yet; others may have. A modem you add yourself is always this.
- **Modem catalog** lists each modem the setup wizard and **Scan for modems** (section 7) look for: its name, its driver (how the mux talks to it), its program names and the folders searched. Your changes are kept in `modems.local.json` next to the configuration file (section 8), so an update never overwrites them. On the PC running the mux you can:
  - **Edit** a modem, for example to add the folder you installed it in. A search path can use Windows variables such as `%LOCALAPPDATA%`, and a path ending in `\*` means every folder inside it. With no search paths, the usual folders are searched: the folders in `C:\`, Program Files and Program Files (x86), and your Programs folder.
  - **Add a modem…** that isn't listed. Pick the driver "Other modem with VARA's interface (no fix-ups)" unless it is a copy of VARA, Mercury, Data2G or ARDOP (for ardopcf, pick ARDOP). **A modem can only be used through the mux if it speaks VARA's TCP interface or ARDOP's.** One with another interface needs support in the mux first.
  - **Hide** a published modem (**Show again** brings it back), **Delete** one you added, and **Reset to published** to drop your changes.
- **Lists in use** says which copy of the catalog and of the compatibility list is in use (built into the program, or downloaded) and its date. **Check for updates**, on the **About** page, downloads the latest ones. Whichever copy is newer, the downloaded one or the one built into the program, is used.

To ask for a modem to be added or tested, or to report how one works with your client program, send a note to **k3jsj@arrl.net**.

### The band plan (proposed)

**Show Band Plan**, on the **About** page, shows a **proposed** frequency plan for testing modems with the Modem Multiplexer on 40 m and 20 m, to give testers a common place to meet. **It's a proposal, not a settled plan, and input is welcome:** please email comments to **k3jsj@arrl.net**. It may change with what operators report.

- **One slot for wide modems** (W1, up to 2800 Hz) and, above it, **three slots for 500 Hz modems** (-1, CF and +1, 750 Hz apart), with at least 250 Hz clear between the edges of every slot.
- The proposed slots sit **above the VarAC frequency band and below the SafecomLink PACTOR band**, away from the Winlink RMS gateway and ACDS sub-bands (see About).
- It shows the chart (click it for the full size) and, for each band, a table of each channel's **dial frequency** (set the radio there, in USB) and **center frequency** (where the middle of the signal lands, with the modem's audio centered at 1500 Hz).
- **modem-mux-frequency-plan.txt**, linked below the tables, holds the same channels in the format VarAC's and SafecomLink's frequency lists use, so you can add them there and pick each slot by name.

| Slot | 20 m dial (USB) | 20 m center | 40 m dial (USB) | 40 m center |
|---|---:|---:|---:|---:|
| W1 (up to 2800 Hz) | 14.112.500 | 14.114.000 | 7.112.500 | 7.114.000 |
| -1 (500 Hz) | 14.114.650 | 14.116.150 | 7.114.650 | 7.116.150 |
| CF (500 Hz) | 14.115.400 | 14.116.900 | 7.115.400 | 7.116.900 |
| +1 (500 Hz) | 14.116.150 | 14.117.650 | 7.116.150 | 7.117.650 |

**Your input is welcome.** If you test on these frequencies, or think the proposal should change (slots, spacing, bands, or a clash with other activity you hear there), please send a note to **k3jsj@arrl.net**.

## 7. The configuration page

**Configuration** at the top of the status page. It only works on the PC running the mux, opened at `127.0.0.1` or `localhost`.

### Dashboard

![The configuration page: the dashboard and the version answer](images/config-dashboard.png)

- **Port:** where the status and configuration pages are served (8088 by default). **Apply port** moves them to the new port and opens the page there. The new port must be free. VarAC and the modems aren't affected.
- **Allow paired devices on the home network** and **over Tailscale:** the networks a paired phone may use (section 6, "The Phones/Tablets page"). Under each is the address in use, or why there is none.
- **Check for new versions automatically:** see "New versions" in section 6.

These switches are saved as soon as you change them. The colour scheme is now in the menu bar (section 6).

### Version answer

What VarAC (or another client program) is told when it asks a modem for its version. VARA's own answer never changes. The choices, `[version]` in the file:

- **Each modem's own version** (`answer = "modem"`): the modem's answer as it is, for example `Data2G 1.0.0-beta1`.
  - **Warning:** VarAC only reads VARA's own wording, so it logs "Failed to read VARA version" at every start with Data2G ("Index was outside the bounds of the array") and with Aether ("Input string was not in a correct format"). It carries on working.
  - Mercury's answer (`VARA version 4.9.0 registered`) gives no error: VarAC ignores it. What VarAC makes of ARDOP's hasn't been noted yet.
- **VARA compatible** (`answer = "vara-compatible"`): `VARA HF v4.9.3 compatible (Data2G 1.0.0-beta1)`, or `VARA FM v4.4.3 compatible (…)` for an FM modem. It starts with VARA's own three words, which VarAC reads, and has the modem's own name and version in brackets. You must pick the VARA version: one for HF modems (`vara_hf`) and one for FM modems (`vara_fm`), each asked for only if an enabled modem needs it.
  - **HF or FM** then appears on each modem's card (`band`). Mercury, Data2G and ARDOP start as HF. For "Other" and "Auto" modems, such as Aether, you must choose, because the mux can't tell.
  - Mercury doesn't report its real version, so the mux reads it from the program set on its card. Without a program, the answer only says `Mercury`.
  - VarAC V16.1.8 accepts this answer (checked with Aether on the test bench, 2026-12-25). If another version of VarAC has trouble with it, choose the other setting, or delete `[version]` from the file.

With neither chosen, the mux works as before this setting: Mercury and Data2G are given as VARA HF v4.9.3 (section 10), other modems give their own answer.

### Callsigns

![The configuration page: the top of N0CALL's card, with the radio and the first modem](images/config-callsign.png)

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
| Radio | The program the radio's frequency is read from: None, FLRIG or Hamlib ("Radio frequency" below) |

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
- A modem from the catalog shows a line with its compatibility, from the Modems page, if its program is that modem's. ardopcf has none, as it hasn't been tested; **Scan for modems** doesn't look for it either, so use **+ Add modem**, type ARDOP, and **Browse…**.
- **Set *modem*'s ports** (and callsign) is on each modem from the catalog that says where the modem keeps its own settings: VARA HF and VARA FM (`VARA.ini` or `VARAFM.ini` beside the program), Mercury (`mercury.ini`), Data2G (the file named with `--config` in Arguments, one for each callsign) and Aether (`%APPDATA%\aether-hf\station.toml`). It shows what would change in that file to match the card's ports, and the callsign for Data2G and Aether. **Write these** changes the file and keeps a dated copy of the old one. A Data2G set up by an older version may also have `--command-port` and `--kiss-port` in Arguments, which win over the file: the page takes them out once the file has the ports, so press **Save** afterwards. Close the modem first, since it saves its own settings when it closes and would undo the change; the page says so if it's running. The modem must have run once, so the file exists.
- **Settings file**, under the button, is for a modem whose settings aren't in the usual place. Aether 0.3.0 and later runs a second callsign as a second **radio** (added in Aether's Setup), and keeps that radio's settings in `%APPDATA%\aether-hf\radios\<number>\station.toml`. Put that file in the N1CALL Aether card's **Settings file** box. If you press the button on a card whose file belongs to another callsign, the page won't change it: it lists the settings files it finds nearby, with the callsign in each, and a **Use this** button. Press **Save** to keep the choice.
- **Test connection** opens the modem's ports and shows its version.

### Radio frequency

Optional. The status page can show each callsign's dial frequency, mode and band, read from FLRIG or Hamlib. Under **Radio** on the callsign's section, choose one, check the address and port, press **Test radio**, then **Save** and **Restart multiplexer**.

- **FLRIG:** start it yourself. Its port is in FLRIG's settings, on the Server tab (usually 12345). To use it together with Winlink Express, see section 4.4.
- **Hamlib:** start `rigctld` yourself, for example `rigctld -m 3073 -r COM5 -s 19200 -T 127.0.0.1`, with your radio's model number (`rigctld -l` lists them), COM port and speed. Don't use `--vfo`. Its usual port is 4532.

**Read every (s)** is how often the mux asks for the frequency and mode: from 1 to 60 seconds, usually 2. FLRIG handles one request at a time, so try a longer time, such as 5, if FLRIG is slow or other programs use it too. The number on the status page then follows the radio more slowly. In the file it is `poll_secs` under `[station.rig]`.

**The mux only reads.** It never sets the frequency, mode or PTT, and it doesn't ask while you transmit, so the display follows the radio again shortly after a transmission ends. If the radio program stops answering, the number disappears. After three failed tries the page says "Radio: no answer from FLRIG", and the mux tries again every 10 seconds, or at your **Read every** time if that is longer. Calls aren't affected.

### Saving

- **Save** writes the file. Comments and layout are kept, and the old file is copied to a dated backup. A setting that would stop the mux from starting is refused, with the reason, and nothing is written.
- **Discard changes** goes back to what is in the file.
- **Restart multiplexer** asks first, then starts everything again from the saved file. **Changes take effect after a restart.** VarAC loses its connection meanwhile and may give up before the multiplexer is back: if so, connect it to the modem again in VarAC.

## 8. Files the mux writes

Next to the configuration file (normally `%APPDATA%\modem-mux`: section 3):

| File | What it is |
|---|---|
| `mux.toml` (or the name you gave) | The configuration. You can edit it in a text editor too |
| `mux.20261211-053342.toml.bak` | A backup made each time the configuration page or wizard saves. The time is UTC. Delete old ones when you no longer need them |
| `mux.phones.json` | The phones paired on the Phones/Tablets page: their names, when they were added and last seen, and a hash (not the key itself) of each one's key. Delete it, with the mux stopped, to remove them all |
| `mux.tx.json` | The TX modem picked for each callsign on the status page. Delete it to go back to "TX modem at start-up" |
| `modems.local.json` | Your changes to the modem catalog, made on the Modems page. Delete it to go back to the published catalog |
| `modems.downloaded.json`, `validation.downloaded.json` | The catalog and compatibility list downloaded by **Check for updates** on the About page. Delete them to use the ones built into the program |
| `logs\<callsign>-<time>.jsonl` | The traffic log: everything VarAC, the mux and the modems sent each other. Useful when reporting a problem. Turn it off with `traffic = false` under `[log]`. `dir` under `[log]` moves it: a folder without a drive is taken from the configuration file's folder |

The modems' own settings files, which the mux changes (section 3):

| File | Where | What the mux changes |
|---|---|---|
| `VARA.ini` (`VARAFM.ini` for VARA FM) | Next to `VARA.exe` (`VARAFM.exe`) | The wizard sets `TCP Command Port` and `KISS Port` |
| `mercury.ini` | Next to the Mercury program | The wizard sets `arq_tcp_base_port` and `broadcast_tcp_port`, and `ui_port` if another Mercury copy uses the same one |
| `data2g-<callsign>-modem-mux.conf` | `C:\Users\<you>\AppData\Local\Data2G` (`%LOCALAPPDATA%\Data2G`), or next to a portable Data2G | The wizard makes it from Data2G's `data2g.conf` and sets `command_port`, `kiss_port` and `mycall`. With `clear_sound_devices = true`, `input_device` and `output_device` are taken out each time the mux or `Start-Data2G.bat` starts Data2G (section 4.2) |
| `ARDOP_Win TNC.ini` (ARDOP_Win) | Beside `ARDOP_Win.exe` | **Set ARDOP's ports** sets `TCPIP Port` under `[ARDOP_Win TNC]` |
| `station.toml` (Aether) | `%APPDATA%\aether-hf`, and `radios\<number>` below it for each added radio | The wizard and **Set Aether's ports** set `callsign`, `[host] bind` and `[kiss] bind` |
| `<file>.<time>.bak` (for example `VARA.ini.20261211-053342.bak`) | Next to the file | The file as it was before the wizard changed it. The time is UTC |

Data2G's usual `data2g.conf` is never changed.

## 9. Troubleshooting

| What you see | What to do |
|---|---|
| The browser doesn't open on the first start | Open http://127.0.0.1:8088/wizard yourself |
| "port … in use" in the console, or a callsign stops at start-up | Another program, or another copy of the mux, has the port. Close it, or change the port on the configuration page. The other callsigns keep running |
| The page doesn't open | Is the mux running? Is another copy using 8088? The address is in the console ("status page: http://…") |
| "unexpected Host header" | The page was opened by a name or address the mux doesn't know. Use http://127.0.0.1:8088 on the mux PC; from another PC, its address, or a name in `allowed_hosts` (section 12, Security) |
| The phone doesn't open the link from the QR code | Is the phone on the same network as the PC (not a guest Wi-Fi, which often keeps devices apart), or is Tailscale connected on both? Is that network switched on under Dashboard on the configuration page? Does Windows Firewall let `modem-mux.exe` accept connections on private networks? The mux doesn't change the firewall. If the browser insists on `https`, type the address with `http://` |
| The phone says the code doesn't work | Codes work once and for 5 minutes. Make a new one on the Phones/Tablets page |
| The mux PC gets the pairing page | It was opened by the PC's network address or name. Open http://127.0.0.1:8088 instead |
| A phone that worked gets the pairing page, or can't connect | The PC's address may have changed. Open or scan the new one, and pair again if asked |
| A phone forgets its colour scheme | Its browser doesn't keep cookies. Leave private browsing, or allow cookies for this page |
| "Radio: no answer from FLRIG" (or Hamlib) | Is the program running? Do its address and port match the callsign's **Radio** fields? Try **Test radio** (section 7) |
| The radio stays keyed after Winlink Express transmits, with FLRIG open on a shared port | Turn the radio off. Then set **Flow control** to **None** in the port splitter, and untick **ALC** on FLRIG's Poll page. On an IC-7300, set **USB SEND** to **OFF** (section 4.4) |
| "can't listen on …" for the status page | The address under `[web]` isn't this PC's now (no network, or a new address). The page still works at http://127.0.0.1:8088. Correct the address or the network, then restart the mux |
| A modem shows **not connected** | Is the program running? Do its ports match the configuration page? Use **Test connection**. Check the modem's own settings (`VARA.ini`, `mercury.ini`, or the callsign's `data2g-<callsign>-modem-mux.conf`: see section 8) |
| A call ends after about 2 seconds, and the events say **call not sent: … isn't connected to the mux** | The TX modem isn't running, or not on the mux's ports. Start it, wait until the status page shows it connected, and call again. Or pick another TX modem |
| The wizard says a modem "looks to be running" | Close that modem and press **Check again**, or set the ports in the modem by hand |
| VarAC doesn't connect | VarAC's VARA ports must be the **mux's** VarAC ports (section 4.1), not the modem's |
| Two callsigns can't use the same modem program | Give each callsign its own copy of the modem's folder |
| Sound stops for every program, for example after restarting VARA (seen only with VB-Audio loopback devices, such as Voicemeeter) | Run `net start audiosrv` in an administrator prompt, restart Voicemeeter's audio engine, then start the modems again. To stop it happening, update the VB-Audio software and turn off Windows' audio enhancements (section 10) |
| Data2G starts but no window opens, it shows **Not Responding** in Task Manager, and the status page shows it connected but it never answers | It was started while Windows Audio was down, or with a sound device that misbehaves (seen with VB-Audio loopback devices: section 10). End it in Task Manager, run `net start audiosrv` in an administrator prompt if `sc query audiosrv` says STOPPED, then start it again with the **Start** button. It doesn't recover on its own |
| Changes on the configuration page do nothing | Press **Restart multiplexer**. Changes take effect after a restart |
| The colour scheme is back to System | The file names a scheme the pages don't have. Pick one again in the menu bar on the mux PC |

To report a problem, see section 11.

## 10. Known issues and limits

The Modem Multiplexer is beta software. These are known, and either can't be fixed in the mux or are still to do:

- **Windows Audio and VB-Audio loopback devices (resolved on our test bench).** This is about loopback devices, which carry sound from one program to another: VB-Audio's Voicemeeter and VB-CABLE. Our test bench uses them in place of a radio, and there Windows Audio often hung or stopped when a modem opened one of them, and sound stopped for every program. We haven't seen it with an ordinary radio sound card.
  - **What resolved it:** updating the VB-Audio software to its most recent version, and turning off Windows' audio enhancements for its devices. Do both, in this order:
    1. Install the latest version from https://vb-audio.com and restart the PC.
    2. In **Settings > System > Sound > All sound devices**, open each VB-Audio device the modems use, inputs and outputs, and set **Audio enhancements** to **Off**.
    3. Check step 2 again after every VB-Audio update: installing it turns the enhancements back on.
  - **If sound stops anyway:** close the modems, run `net start audiosrv` in an administrator prompt, restart Voicemeeter's audio engine (**Menu > Restart Audio Engine**), and start the modems again.
- **Start Mercury yourself, from its own shortcut.** "Start with the mux" and the status page's **Start** button start the modem programs. On the test bench, before the fix above, Mercury started this way with its loopback devices still saved **crashed Windows Audio**. That it is safe since the fix isn't confirmed yet, so don't tick "Start with the mux" for it yet. If Mercury crashes Windows Audio on your PC, apply the fix above. If it still does, close Mercury, set `input_device`, `output_device`, `input_device_name` and `output_device_name` in `mercury.ini` to `""` (as administrator: the file is in Program Files), and pick the devices again in Mercury. The mux can start Data2G as long as Windows Audio is running.
- **Data2G's signal reports jump.** Data2G doesn't send VARA's `SN` (signal-to-noise) line, which VarAC builds its reports from. The mux gives VarAC one from Data2G's own measurement of each burst it hears, so CQs show an SNR, QSOs carry `<R+nn>` reports and pings are answered. But Data2G's numbers depend on the kind of burst, not on how strong the signal is: on a test bench, call and disconnect bursts read about 40-50 dB and data bursts about 5-18 dB, and lowering the signal by 20 dB changed neither. So a report can be +48 on one QSO and +13 on the next, and says little about the path. The numbers are Data2G's own; the mux doesn't change them.
- **VarAC sees Mercury and Data2G as VARA HF v4.9.3,** unless you choose a **Version answer** on the configuration page (section 7). VarAC only accepts VARA's own version answer: with Data2G's it logs "Failed to read VARA version" at every start, and it ignores Mercury's. So when VarAC asks the version and Mercury or Data2G answers, the mux tells VarAC `VERSION VARA HF v4.9.3`, a fixed answer that stands for "this modem works with VARA's interface". It doesn't mean VARA is running. VARA's own answer always passes unchanged. Effects:
  - VarAC's log and its version replies to other stations name VARA HF v4.9.3, not Mercury or Data2G;
  - the status page and the mux's log show the modem's real answer;
  - to turn it off, set `version_to_app = ""` under `[fixups]` in the mux's settings file. VarAC then gets the modem's own answer, and its version error comes back with Data2G.
- **ARDOP (new in beta4).** Works with VarAC and SafecomLink. Tested with VarAC on the test bench: ARDOP_Win 1.9.4.612 (500, 2300 and 2750 Hz) and 1.9.5.621 (500 and 2750 Hz), with CQs, beacons, broadcasts and path finder on 1.9.5.621. VARA beside ARDOP answers calls again 3 s after a CQ, beacon or broadcast on ARDOP. **Known limit:** ARDOP sometimes takes a VARA signal for a call, and a VARA broadcast arriving just then can be lost. Send it again. **Not tested yet:** weak signals and ardopcf. ARDOP speaks its own host interface, so the mux translates between it and VarAC (type `ardop`). The setup wizard sets it up (section 3); for a callsign you already have, you can also use **Scan for modems** on the configuration page. What works and what doesn't:
  - **Connected sessions** (calls both ways, chat, files, VMail) and pings go through ARDOP. Without Burst Mode ARDOP is slower than VARA: about 2 kbps at best, at 2000 Hz. In Burst Mode it ran at about 1.8 to 2.3 kbps at 500 Hz and up to about 9 kbps at 2750 Hz on the bench, with a strong signal.
  - **CQs, beacons and broadcasts are seen only by stations running the Modem Multiplexer (beta4 or later) with ARDOP.** ARDOP has nothing like VarAC's CQ and no KISS port, so the mux sends them in its own format with ARDOP's FEC broadcasts, and the mux at the other end turns them back. Other ARDOP programs may show the raw data or nothing. A CQ or beacon takes about 2 s, a 150-character broadcast about 12 s, both 500 Hz wide. ARDOP gives no signal strength for them, so a CQ shows none, and VarAC answers a path finder with `<R+00>`: that means "heard", not 0 dB. During a call a broadcast waits until the call is over. If ARDOP doesn't send one (for example, because the channel stays busy), the status page says "not transmitted".
  - **Burst Mode.** Newer ARDOP_Win versions have it (1.9.4.612 does). An ordinary call changes to Burst Mode by itself, some seconds after connecting, when both stations have it. **Burst calls** on the configuration page (`burst_call = true`) makes ARDOP call in Burst Mode from the start. That is quicker, but a station without Burst Mode doesn't hear the call, so it is off by default. An ARDOP without Burst calls (such as ardopcf) makes an ordinary call.
  - **Speed:** in Burst Mode the mux works out the speed VarAC shows from ARDOP_Win's report of how each burst is sent. For the weak-signal modes it is only shown when sending. ardopcf doesn't report one.
  - **Idle sessions end after 4 minutes.** ARDOP ends a session by itself when no data has gone either way for a while. The mux sets that to 240 seconds each time it connects to ARDOP (ARDOP_Win's own setting was 120). The other station's ARDOP has its own time, and the shorter one counts.
  - **Bandwidth:** VarAC's 500 Hz is ARDOP's 500 Hz; 2300 Hz is ARDOP's 2000 Hz; 2750 Hz is ARDOP's 2400 Hz with an ARDOP_Win that has Burst Mode, otherwise 2000 Hz. With ordinary calls, two stations with different settings use the narrower one. With **Burst calls** on, a station set to 500 Hz doesn't hear a call from one set wider, and the call goes unanswered: set both the same (2300 and 2750 Hz do hear each other).
  - **Signal reports:** ARDOP_Win sends them (VarAC shows the SNR); ardopcf doesn't.
  - **The other station needs ARDOP too.** VarAC's own messages travel inside the session, so it must also be VarAC behind a mux with ARDOP.
  - **Tick "Start with the mux" for ARDOP_Win.** ARDOP_Win closes a few seconds after the program connected to it disconnects. So when the mux restarts, or loses its connection to ARDOP, ARDOP_Win closes; with "Start with the mux" ticked, the mux starts it again (the log says so). If it keeps closing at start-up (5 times in 2 minutes), the mux stops trying and says so: use **Start** on the status page once it's fixed. Closing ARDOP_Win by hand while the mux runs starts it again too. **Shut down** with the modems closed leaves it closed. The **Test** button on the configuration page connects to ARDOP_Win and disconnects, so ARDOP_Win closes after a test.
  - **One ARDOP_Win per callsign**, like VARA: it keeps its port in `ARDOP_Win TNC.ini` beside the program, so copy the `ARDOP_Win.exe` folder for a second callsign. With two running, the port must also be in Arguments (for example `TCPIP 18900 127.0.0.1`), where the wizard puts it: without it, each ARDOP_Win also listens on its FM port, 8517. ardopcf takes its port on the command line (Arguments, for example `18500 0 0`: port, capture and playback device numbers), so one installed copy serves several callsigns: give each callsign its own port, and the mux starts an ardopcf of its own for each.
- **Other modems with VARA's interface** (the "Other (VARA interface)" type, such as Aether) get no fix-ups, and their own answer to VarAC's version question passes unchanged unless you choose **VARA compatible** (section 7). With Aether's own answer, VarAC logs "Failed to read VARA version" and carries on.
- **Data2G may send a beacon or broadcast late.** During a QSO, or while it hears another station transmitting, Data2G holds a beacon or broadcast and sends it when the channel is free, up to a minute later. VarAC shows it as sent straight away. VARA and Mercury send at once.
- **Data2G's broadcasts are 500 Hz wide, and slower.** Data2G's own broadcast mode is 1200 Hz wide whatever bandwidth VarAC is set to, so the mux asks it for a 500 Hz one, `n10-qpsk-r1/5`, each time it connects. Tested on the bench with Data2G 1.0.0-beta1:
  - a 150-character broadcast takes about 14 s instead of 7 s. Two in a row go out as two transmissions;
  - other stations don't need to change anything: Data2G's documentation says it hears every mode, whatever its own broadcast mode;
  - CQs and beacons follow VarAC's bandwidth, as before;
  - to choose another mode, set `data2g_broadcast_mode` under `[fixups]` in the mux's settings file (`""` leaves Data2G's mode alone). For one wider than 500 Hz, also take `--kiss-bw 500` out of the Data2G modem's Arguments, or Data2G refuses it and the mux logs a warning.
- **Data2G can hang on a saved sound device** (section 4.2; seen with VB-Audio loopback devices, before the fix above). Set `clear_sound_devices = true` on the Data2G modem to have the mux take the devices out of Data2G's settings file before each start; then pick them in the Data2G window. Off by default.
- **Data2G hangs if it starts while Windows Audio is down.** See section 9.
- **Restarting VARA could stop Windows Audio** when VARA used a VB-Audio loopback device, such as Voicemeeter: sound stopped for every program. This was resolved by updating to the most recent VB-Audio version and turning off Windows' audio enhancements (see "Windows Audio and VB-Audio loopback devices" above). If it still happens, run `net start audiosrv` in an administrator prompt.
- **Elgato's audio software** (for Elgato microphones and capture cards) crashed together with Windows Audio on the test bench, which uses VB-Audio loopback devices. Apply the fix above first. If you have Elgato's software and sound keeps failing, close it before starting the modems.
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
   - the mux's version and commit, shown at the bottom of every page (for example "Version 0.1.0-beta4 · commit 3f82862");
   - VarAC's version;
   - each modem's version, shown on the status page.
4. **The traffic log** for that time: `logs\<callsign>-<time>.jsonl`, next to the configuration file (section 8). The file name gives the start time, so pick the one that was running then.
5. **The console output**: the text in the mux's window. Select it, copy it, and paste it into a text file.
6. **Your configuration file** (`mux.toml` or the name you gave), if the problem is about ports or setup.

**Before you send logs, look through them.** The traffic log records everything VarAC and the modems exchanged: the callsigns you worked, the text of your messages, and the names of paired phones that changed something. Remove anything you don't want to share.

## 12. Command line reference

```
modem-mux.exe [-c FILE] [--check] [--replay LOG.jsonl [--verbose]]
```

| Option | What it does |
|---|---|
| `-c FILE` | The configuration file. A full path is best; a name without a folder is taken from the current folder. Without `-c`: `MUX_CONFIG`, else `mux.toml` next to `modem-mux.exe` if it is there, else `%APPDATA%\modem-mux\mux.toml` (section 3). If the file doesn't exist, the setup wizard opens |
| `--check` | Load the file, print the port plan and exit |
| `--replay LOG.jsonl` | Run a recorded traffic log through the mux's fixes and print what it would have done (`--verbose` prints every line). For troubleshooting |
| `MUX_CONFIG=FILE` | Environment variable: the configuration file when `-c` isn't given. For a program that starts the mux and can't pass `-c` |
| `MUX_NO_BROWSER=1` | Environment variable: don't open the browser on a first start |
| `RUST_LOG=debug` | Environment variable: more detail in the console (or `level = "debug"` under `[log]`) |

**Security:**

- The pages answer only on 127.0.0.1 until you pair or add a phone. Then they also answer on the networks switched on under Dashboard (section 7): the PC's home network address, its Tailscale address, or both, and no other.
- Everything works on the PC running the mux, with the page opened at `127.0.0.1` or `localhost`. A phone you paired can watch, change the TX modem and Force disconnect, nothing else (section 6, "The Phones/Tablets page"). It sees no file paths.
- **A device that isn't paired gets only the pairing page.**
- A network address in `listen` under `[web]` (such as `"192.168.1.5:8088"` or `"0.0.0.0:8088"`), from an older version, still works and is always open, but there too a device must be paired.
- To open the pages by the PC's name instead of its address, list the name under `[web]`: `allowed_hosts = ["shack-pc"]`. Any other name is refused ("unexpected Host header").
- **Never tunnel or forward the local port** (SSH forwarding, a reverse proxy, a tunnel service, port forwarding in the router). Someone coming through it would look like you, sitting at the mux PC, and could change everything.
