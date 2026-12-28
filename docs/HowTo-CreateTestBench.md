# How to create a test bench: two stations on one PC

This guide sets up two complete stations, **N0CALL** and **N1CALL**, on one Windows PC. Their modems hear each other
through a virtual audio mixer instead of radios, so you can test modems, VarAC and the Modem Multiplexer without
transmitting.

N0CALL and N1CALL are placeholders. Use two callsigns of your own choosing wherever they appear; nothing goes on the air.

![Block diagram: N0CALL's modem plays into Voicemeeter In 2, strip 2 and bus B2, which N1CALL's modem hears on Voicemeeter Out B2. N1CALL's modem plays into Voicemeeter In 1, strip 1 and bus B1, which N0CALL's modem hears on Voicemeeter Out B1.](testbench-audio.png)

## 1. How it fits together

### The sound: a crossover

Each modem has a **speaker output**, where it transmits, and a **microphone input**, where it listens. The mixer joins
each station's output to the **other** station's input:

- N0CALL plays into strip 2. Strip 2 goes to bus B2 only. N1CALL listens to bus B2.
- N1CALL plays into strip 1. Strip 1 goes to bus B1 only. N0CALL listens to bus B1.

**A station must not hear itself.** If a strip goes to both buses, its station receives its own transmissions as if they
came from someone else: the channel looks busy, and calls fail. One strip, one bus.

All of a station's modems use the same two devices. Windows shares them.

### The programs: three tiers

![Tier diagram: VarAC for N0CALL and N1CALL at the top, connected by control, data and KISS ports to the Modem Multiplexer, which connects below to VARA, Data2G, Mercury, Aether and ARDOP for each station. ARDOP has no KISS port.](testbench-ports.png)

VarAC connects to the multiplexer, and the multiplexer connects to the modems. Each modem has:

- a **TNC** connection: a **control** (command) port, and a **data** port that is always one number higher;
- a **KISS** port, for broadcasts. **ARDOP has no KISS port**: the mux sends its CQs, beacons and broadcasts through ARDOP's other two ports. Use
  another modem for those.

| Port numbers in the diagram: control / data / KISS | N0CALL | N1CALL |
|---|---|---|
| **VarAC** to the multiplexer | 8300 / 8301 / 8100 | 8400 / 8401 / 8101 |
| VARA | 18300 / 18301 / 18100 | 18400 / 18401 / 18101 |
| Data2G | 18500 / 18501 / 18102 | 18600 / 18601 / 18103 |
| Mercury | 18700 / 18701 / 18104 | 18800 / 18801 / 18105 |
| ARDOP (Burst) | 18900 / 18901 / none | 19000 / 19001 / none |
| Aether | 19100 / 19101 / 18106 | 19200 / 19201 / 18107 |

**Your numbers may differ.** The setup wizard gives out free ports in the order you add modems. Any free port will do, as
long as no two programs share one and the modem and the multiplexer have the same number. (Aether's row is an example:
our bench has used other numbers for it, in configurations with fewer modems.)

## 2. Get and install Voicemeeter

You need **Voicemeeter Banana**. It has the two B buses this set-up needs. Plain Voicemeeter has only one, so it won't do.

1. Download it from VB-Audio: https://vb-audio.com/Voicemeeter/banana.htm. It is donationware: free to download and
   use, and you can pay what it is worth to you.
2. Right-click the setup program and choose **Run as administrator**. Press **Install**.
3. **Restart the PC.** The sound driver isn't ready until you do.
4. Start **Voicemeeter Banana**, and leave it running whenever you use the bench. Without it no sound passes.

### With or without the VAIO extension

Banana's installer adds more sound devices to Windows than Banana uses. `Voicemeeter In 1` to `In 5` and `Out A1` to `A5`
belong to the **VAIO extension**, which VB-Audio licenses separately. Windows lists them even when they don't work.
The bench can be built either way:

| | Banana as it comes | Banana with the VAIO extension (our bench) |
|---|---|---|
| N0CALL **plays to** | `Voicemeeter AUX Input` (strip 5, the second virtual input) | `Voicemeeter In 2` (strip 2) |
| N0CALL **listens on** | `Voicemeeter Out B1` | `Voicemeeter Out B1` |
| N1CALL **plays to** | `Voicemeeter Input` (strip 4, the first virtual input) | `Voicemeeter In 1` (strip 1) |
| N1CALL **listens on** | `Voicemeeter Out B2` | `Voicemeeter Out B2` |
| Noise plays to (optional) | `CABLE Input`, from the separate [VB-CABLE](https://vb-audio.com/Cable/); choose `CABLE Output` as strip 3's input | `Voicemeeter In 3` (strip 3) |
| Tested by us | **No.** It follows VB-Audio's manual, but we haven't run it | Yes |

If you use Banana as it comes, read "strip 5" for strip 2 and "strip 4" for strip 1 in the rest of this guide.

To use the extension, open Voicemeeter's **Menu**, find the **VAIO extension licence** box, and follow it to VB-Audio's
shop. The code you get belongs to your PC: keep it, you may need it again. Then switch the extension on for strips 1, 2
and 3 with each strip's own VAIO extension button.

VB-Audio's [Banana manual](https://vb-audio.com/Voicemeeter/VoicemeeterBanana_UserManual.pdf) lists which device belongs
to which strip and bus ("VAIO Control Panel" and "VAIO Extension"). Older versions show the names as `VM In 1`,
`VM Out B1` and so on.

### Set the mixer

| | Bus buttons | Fader | Everything else |
|---|---|---|---|
| Strip 2 (N0CALL's signal) | **B2 only** | 0 dB | off |
| Strip 1 (N1CALL's signal) | **B1 only** | 0 dB | off |
| Strip 3 (noise) | none | 0 dB | off |
| Every other strip | none | 0 dB | off |
| Buses B1 and B2 | | 0 dB | off |

"Everything else" is Mute, Solo, Mono, EQ, the compressor and the gate. They change the sound, or stop it. A1, A2 and A3
stay off on every strip: they lead to real speakers. To listen in, choose your speakers at **A1** and press a strip's A1
button; expect it to be loud.

You don't have to choose a device at A1. Without one, Voicemeeter runs on its own clock, as our bench does.

### Set Windows

1. In **Settings > System > Sound**, keep your normal speakers and microphone as the default devices, not a Voicemeeter
   one. Otherwise Windows' own sounds end up in a modem's receiver.
2. Under **All sound devices**, open each Voicemeeter device you use and set **Audio enhancements** to **Off**. Effects
   change the signal, and on our PC one of them (Waves MaxxAudio) hung Windows Audio.
3. **Check this again after every driver installation or update.** A reinstall makes new devices with the enhancements
   turned back on.

### Check the mixer before you go on

In Windows' older sound window (press Windows+R, type `mmsys.cpl`), on the **Playback** tab, select `Voicemeeter In 2` and
press **Test**:

- strip 2's meter and bus B2's meter should move;
- bus B1's meter should **not**.

Do the same with `Voicemeeter In 1`: strip 1 and bus B1 move, B2 doesn't. Then the crossover is right, and any later
problem is in a modem's settings.

## 3. Get and install the multiplexer and the modems

### The Modem Multiplexer

Download the zip from its [releases page](https://github.com/VikingNation/modem-multiplexer-public/releases) and unzip it
into a folder of its own. The [user guide](06-user-guide.md), section 2, has the details, including how to check the
signature.

### The modems and VarAC

You don't need them all. **Start with one modem on both stations**, get that working, then add the next.

| Program | Where to get it | Two stations on one PC |
|---|---|---|
| VarAC | https://www.varac-hamradio.com/download | One copy per station, each with its own ports |
| VARA HF | https://rosmodem.wordpress.com/ | A folder per station, for example `C:\VARA-N0CALL` and `C:\VARA-N1CALL` |
| Data2G | https://github.com/arodland/Data2G/releases | One program. The wizard makes a settings file for each station |
| Mercury | https://github.com/Rhizomatica/mercury/releases | A folder per station |
| Aether | https://github.com/KK4ODA/aether-hf/releases | One program. Add a second radio for N1CALL in its **Setup** |
| ARDOP_Win | Installed with Winlink Express, https://winlink.org/ | A folder per station |

- **ARDOP needs multiplexer version 0.1.0-beta4 or later.** For ARDOP_Win, copy `ARDOP_Win.exe` into the two folders, but
  not `ARDOP_Win TNC.ini`: that file holds the settings of your real station.
- **Turn off radio control and PTT in every modem.** No radio is connected.
- **VarAC:** give it a setting that keys no radio. If a real radio is connected to the PC, turn it off or unplug its
  control cable before testing.

### Connect them

1. Double-click `Start-Mux-WebUI.bat`. The first time, the setup wizard opens in your browser.
2. Run the wizard for **N0CALL** and tick its modems. It picks the ports and writes them into the modems' settings. Keep
   the modems closed meanwhile: an open one overwrites the change when it closes.
3. Run it again for **N1CALL**, with N1CALL's folders.
4. Add ARDOP on the **configuration page** instead (**Scan for modems** or **Add**). In its arguments put
   `TCPIP 18900 127.0.0.1` for N0CALL and `TCPIP 19000 127.0.0.1` for N1CALL, and tick **Start with the mux**. Without the
   arguments both copies also open port 8517 and clash.
5. In each VarAC's VARA settings, enter host 127.0.0.1 and the command and KISS ports the wizard shows for that station.
6. Write your port numbers down in a table like the one in section 1.

Leave **Start with the mux** off for Mercury. Use `Start-Mercury.bat` instead (section 5).

## 4. Set the modems' sound devices

> **Work modem by modem.** Take one modem, set it up for N0CALL and then for N1CALL, and test it before you touch the next
> one. **On each station, set the sound card OUTPUT first, and the INPUT (microphone) second.**

With the output set first, you can watch the mixer's meters and see that each station reaches the right strip before
anything listens. If you set everything at once and it fails, you can't tell which of the four settings is wrong.

| | Output (speaker, playback): **set first** | Input (microphone, capture): **set second** |
|---|---|---|
| **N0CALL** | `Voicemeeter In 2` | `Voicemeeter Out B1` |
| **N1CALL** | `Voicemeeter In 1` | `Voicemeeter Out B2` |

Without the VAIO extension the outputs are `Voicemeeter AUX Input` and `Voicemeeter Input` (section 2).

The names are confusing at first: a modem's **output** goes to a Voicemeeter **In**, and its **input** comes from a
Voicemeeter **Out**.

**For each modem:**

1. Check that Voicemeeter Banana is running.
2. Start N0CALL's copy. Set its **output** to `Voicemeeter In 2` and save.
3. Start N1CALL's copy. Set its **output** to `Voicemeeter In 1` and save.
4. Make each one transmit, for example with a CQ from its VarAC (for ARDOP, a call). N0CALL must move strip 2 and bus B2,
   and N1CALL strip 1 and bus B1. For this the multiplexer must be running, with this modem as the station's TX modem on
   the status page.
5. Set N0CALL's **input** to `Voicemeeter Out B1` and save.
6. Set N1CALL's **input** to `Voicemeeter Out B2` and save.
7. Check that Windows sound still works, then test the modem (section 5).
8. Close both copies, start them again, and check that the devices were kept. Then go on to the next modem.

If a modem won't save one device without the other, choose both, output first, and still check the outputs before you
trust the inputs.

**Where the settings are:**

| Modem | Sound devices | Take care |
|---|---|---|
| VARA | Its Settings menu, sound card. Saved in `VARA.ini` in its own folder | Check which folder you started: the two windows look the same |
| Data2G | Its settings window, once for each station's settings file | Start it from the multiplexer or with `Start-Data2G.bat`, so that it opens the right station's file |
| Mercury | Its own window. Saved in `mercury.ini` | `Start-Mercury.bat` clears the devices at each start; pick them again |
| Aether | Its **Setup**, for each radio | It may restart to apply a device. Do one radio at a time |
| ARDOP_Win | **Settings > Virtual TNC Setup**: capture is the input, playback the output | Set up one copy, close it, then the other. Don't have both open without the arguments from section 3 |

Leave each modem's own transmit level at its default to begin with.

## 5. Test and troubleshoot the audio

### Start in this order

1. Close other audio software you don't need (see Elgato below).
2. Start Voicemeeter Banana. If you have changed anything, use **Menu > Restart Audio Engine**.
3. Start the multiplexer with `Start-Mux-WebUI.bat`, then any modems it doesn't start itself.
4. Look at the status page, http://127.0.0.1:8088: the modem should be connected on both stations.
5. Start both VarACs.

### Test one modem

Wait for both stations to be idle between steps.

| # | Do | Should happen |
|---|---|---|
| 1 | Nothing, for a minute | Bus B1 and B2 meters stay still. No modem shows a busy channel |
| 2 | N0CALL calls N1CALL | Strip 2 and B2 move first, then strip 1 and B1 as N1CALL answers. Both VarACs show connected |
| 3 | Send a short text each way | Both arrive complete |
| 4 | Disconnect | Both stations go idle |
| 5 | The same, with N1CALL calling | The same, the other way round |
| 6 | N0CALL sends a CQ, then N1CALL (not ARDOP) | Each is heard on the other station |

If step 2 works but step 5 doesn't, one direction is at fault, and the meters show which.

### Levels

| Setting | Value | How sure |
|---|---|---|
| Strips 1 and 2, buses B1 and B2 | 0 dB | What our bench uses |
| Noise, at the generator | -30 dBFS, strip 3 at 0 dB | What our VARA and Mercury tests used. Start without noise |
| Each modem's own transmit level | its default | A starting point. Lower it if the modem or Voicemeeter shows clipping |
| VARA's `SN` on a clean link with this noise | about 15 to 24 | Measured on our bench |
| Mercury's `SN` with this noise | about 16 to 18 on control frames, 8 to 10 on data | Measured on our bench |

**To test weak signals,** use noise as well. `utils-sound-card\Run-NoiseGenerator.bat` opens a noise generator: choose
`Voicemeeter In 3`, set -30 dBFS, and press strip 3's B1 and B2. Then lower the **sending** station's strip in steps:
-10, -15, -20, -25 dB. N0CALL's signal is strip 2, N1CALL's is strip 1. Without noise, lowering a fader makes the signal
quieter but hardly changes the signal-to-noise ratio.

**Put everything back afterwards:** faders to 0 dB, and strip 3 off B1 and B2.

### Measure what a station hears

`Measure-BusLevel.ps1`, in the multiplexer's source folder, records a bus and works out the signal level, the noise and
the signal-to-noise ratio. It only listens. In PowerShell:

```
.\Measure-BusLevel.ps1 -List
.\Measure-BusLevel.ps1 -Device 'Out B2' -Seconds 90 -FaderDb 0
```

`Out B2` is what N1CALL hears, so make N0CALL transmit a few times while it records. Use `Out B1` for the other direction.

### Problems and what to do

Work from the mixer outwards: do the meters move, is the routing right, is Windows Audio running, and only then the modem.

| What you see | Likely cause | What to do |
|---|---|---|
| The strip's meter doesn't move when a modem transmits | Wrong output device, or Voicemeeter isn't running | Set the modem's output again. Try the Windows **Test** button (section 2) |
| The strip moves but its bus doesn't | The strip's B button is off, or the strip is muted | Section 2, "Set the mixer" |
| The right bus moves but the other station hears nothing | Wrong input device on the other station | Set it again. Then restart the audio engine |
| A station answers itself, or shows busy whenever it transmits | A strip is on both buses, or its input is its own bus | One strip, one bus. Check the table in section 4 |
| One modem works, but another shows busy whenever its own station's other modem transmits | That modem's two copies are swapped: each station starts the other's folder | On the configuration page, compare each station's program and ports with your table (section 3) |
| **Both** stations show a busy channel, or work badly, all the time | Strip 3 (noise or music) was left on B1 and B2 | Turn both buttons off |
| It works, but slowly or only sometimes | A fader was left down after a weak-signal test | Put strips 1 and 2 back to 0 dB. At -20 dB our VARA link fell to less than 100 bps |
| A weak-signal test changes the wrong direction | The wrong strip was moved | Strip 2 is N0CALL's signal, strip 1 is N1CALL's |
| Sound arrives chopped, or modems stop hearing after working | Voicemeeter's engine | **Menu > Restart Audio Engine**. This has fixed it several times here |
| `Voicemeeter In 1` to `In 3` do nothing, or the Out devices seem to be missing, though Windows lists them | The VAIO extension has lost its activation | Enter the activation code again **before** you reinstall anything. A reinstall turns the enhancements back on, and modems may lose their devices |
| All sound on the PC stops, and programs freeze when they open a sound device | The Windows Audio service has hung or stopped | See below |
| A modem hangs as it starts | It is opening a saved Voicemeeter device | See below |
| No sound problem, but VarAC or the multiplexer can't reach a modem | Ports | Compare the modem's ports with the configuration page. Look for two programs on one port |

### When Windows Audio stops

We saw this many times: a modem opened a Voicemeeter device, and Windows Audio hung or stopped for every program. **It was
resolved here by updating Voicemeeter to its most recent version and turning off Windows' audio enhancements** for its
devices (section 2). Update first: installing turns the enhancements back on. If it happens to you:

1. Close VarAC and the modems.
2. Open a Command Prompt **as administrator** and run `net start audiosrv`. If it says that the service is already
   running but there is still no sound, restart the PC.
3. In Voicemeeter, **Menu > Restart Audio Engine**.
4. Check that **Audio enhancements** are off on the devices you use (section 2). On our PC, memory dumps of one hang showed
   Windows Audio and the Waves MaxxAudio effect waiting for each other. Check too that you
   have the latest Voicemeeter.
5. If you have Elgato audio software (Wave Link, Volume Controller), close it before bench sessions. It crashed together
   with Windows Audio here; `utils-sound-card\Stop-ElgatoAudio.ps1` closes it.
6. Start the modems again **one at a time**, and check the sound after each one.

`utils-sound-card\Get-AudioDiagnostics.ps1` changes nothing. It lists the sound devices, services and recent audio
crashes. See that folder's [README](../utils-sound-card/README.md) for the other scripts.

### When a modem hangs at start-up

The modem is probably opening the sound device saved in its settings. End it in Task Manager, get Windows Audio running
(above), clear the saved device, start the modem, and choose its devices again:

- **Mercury:** don't let the multiplexer start it. `Start-Mercury.bat` clears the saved devices first.
- **Data2G:** tick **Clear sound devices before start** for it on the configuration page, or set `clear_sound_devices = true`.
  Data2G also hangs if it starts while Windows Audio is down.
- **VARA:** `utils-sound-card\Reset-VaraAudio.ps1`, after you put your own VARA folders in the list at its top.

Close the modem before you clear its devices. An open modem saves the old ones again when it closes.

## 6. Replace the boxes with screenshots

The diagrams were drawn with GIMP. The editable files are [testbench-audio.xcf](testbench-audio.xcf) and
[testbench-ports.xcf](testbench-ports.xcf). Every VarAC and modem box is a layer of its own, named for example
`VarAC N0CALL (replace with screenshot)` or `Modem N1CALL Mercury (replace with screenshot)`.

1. Open the `.xcf` in GIMP and click the box's layer in the Layers panel.
2. **File > Open as Layers**, and choose the screenshot. It appears just above that layer.
3. Scale it (**Layer > Scale Layer**) and move it over the box. The labels and arrows are on higher layers and stay
   visible.
4. Hide the old box's layer.
5. Save the `.xcf`, then **File > Export As** the `.png` with the same name.

| Box | Size in pixels |
|---|---|
| Modem, audio diagram | 260 x 834. The Speaker Out and Mic In labels lie on top of it |
| VarAC, ports diagram | 540 x 210 |
| Modem, ports diagram | 164 x 150 |

Before you publish a screenshot, look for callsigns, registration keys and folder names in it.

`utils-docs/make-testbench-diagrams.py` drew the first versions. **Running it again overwrites both files**, and any
screenshots in them.
