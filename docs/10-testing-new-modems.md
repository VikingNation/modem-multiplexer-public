# Testing a new modem and submitting it

This guide is for operators and modem developers who want a modem added to the Modem Multiplexer. It explains how to
check that the modem can work, how to test it, and what to send. You don't need to write any code.

You can also just ask. A note saying "please look at this modem" is welcome, but one that comes with test results is
much easier to act on.

## 1. Can the modem work with the multiplexer?

The multiplexer sits between VarAC (or a similar program) and the modem, and speaks **VARA's TCP interface**. Look in the
modem's manual or settings for a "VARA-compatible", "TNC" or "host" interface.

| What the modem has | What it means |
|---|---|
| VARA's TCP interface: a command port, and a data port one number higher | You can test it today, with the driver **Other modem with VARA's interface** |
| The same, with a KISS port too | Best case: broadcasts can work as well |
| A TCP interface of its own | It needs a new driver, which is code. Send the interface's documentation (section 7) |
| Only an audio or serial connection, or only its own window | It can't be used through the multiplexer now |

The modem must also:

- run on **Windows**, on the same PC as the multiplexer;
- let you choose its **ports**, and turn off its **own radio control**. The program that connects to it keys the radio,
  when the modem sends `PTT ON`;
- be **publicly documented**, if you will use it on the air. In the USA, for example, see 47 CFR 97.309(a)(4). Check the
  rules for your own country.

## 2. Before you start

You need:

- the Modem Multiplexer, set up and working with a modem it already supports ([user guide](06-user-guide.md), sections
  2-5). Then you know that a new problem comes from the new modem;
- VarAC, or another client program from the Modems page;
- **a second station** with the same modem: another operator, or a second PC. One PC can hold both stations, with a
  virtual audio mixer such as Voicemeeter between them, but that takes more setting up.
  [How to create a test bench](HowTo-CreateTestBench.md) has the steps.

**Test off the air first if you can**, with the two stations joined by audio cables or a virtual mixer.

**On the air:** test peer-to-peer only, with an operator at both ends, away from the Winlink RMS gateway and ACDS
sub-bands. Read [Testing on the air](../CONTRIBUTING.md#testing-on-the-air) and the
[request from ARSFI](../README.md#request-from-arsfi-for-testing) first. The
[proposed band plan](modem-mux-frequency-plan.png) has slots for this.

## 3. Add the modem

1. **Try the modem alone first**, connected straight to VarAC. Write down any problems: those belong to the modem, not to
   the multiplexer.
2. In the modem, turn its own radio control off. Give it ports that nothing else uses, for example 18900 for commands
   (data is then 18901) and 19100 for KISS.
3. On the multiplexer's **Modems** page, press **Add a modem…**. Enter its name, its program's file name and its folder,
   and pick the driver **Other modem with VARA's interface (no fix-ups)**.
4. On the **Configuration** page, press **Scan for modems** on your callsign and add it. Set the ports to the ones in the
   modem, **Save**, and press **Restart multiplexer**.
5. On the **Status** page, check that the modem is connected and shows a version. Make it the **TX modem**.

In the configuration file, the result looks like this:

```toml
  [[station.modem]]
  name = "My Modem"
  type = "generic-vara"
  cmd_port = 18900      # data is 18901
  kiss_port = 19100     # leave this line out if the modem has no KISS port
```

Start with this modem alone on the callsign. Add your other modems again for test 12.

## 4. The tests

Do the **core tests** first. If one fails, send what you have: you don't have to finish the list. Swap roles too, so that
each station calls and answers at least once.

The IDs are those of the full test list in [02-varac-baseline-tests.md](02-varac-baseline-tests.md), which has more
detail and more tests.

### Core tests

| # | Test | ID | It passes when |
|---|---|---|---|
| 1 | Start the modem, then VarAC | A1 | VarAC connects and shows no error. Note any message about the VARA version |
| 2 | Leave both stations idle for 5 minutes | A5 | Nothing disconnects and nothing transmits |
| 3 | Connect to the other station | C1 | Both stations show the link |
| 4 | Send three short messages each way | C6 | Every message arrives once, complete and in order |
| 5 | Send a file of about 2 kB, then one of about 20 kB | C10 | The file received is identical (see below) |
| 6 | Disconnect from the calling station; next time from the other | D1, D2 | Both stations show the link closed |
| 7 | Call a station that isn't there | C2 | The call ends by itself, and VarAC can call again |
| 8 | Cancel a call before it is answered | C3 | **Both** stations go back to idle |

### More tests

| # | Test | ID | It passes when |
|---|---|---|---|
| 9 | Call CQ, and send a beacon | B1, E4 | The other VarAC lists them |
| 10 | Send a short broadcast, then the longest VarAC allows | E1, E2 | The text arrives complete, and no transmission is longer than 25 s (see below) |
| 11 | Disconnect with a message still being sent | D3 | The message arrives first, or VarAC shows that it wasn't sent |
| 12 | Use it beside a second modem on the same callsign | – | The right modem answers each call, and two modems never transmit at once |
| 13 | Lose the link during a QSO: turn the audio down at one station | D8 | Both stations notice. Note how long each takes |
| 14 | Send a VMail | C12 | It arrives and VarAC confirms it |
| 15 | Try VarAC's 500, 2300 and 2750 Hz settings | A2 | The modem uses a width no wider than the one chosen |
| 16 | Repeat tests 3 to 5 with a weak signal | C11 | It slows down but still delivers |

**To check a file,** run this in PowerShell at both stations and compare the results:

```powershell
Get-FileHash "C:\path\to\the\file"
```

**The 25-second limit:** VarAC 16.1.8 turns PTT off after 25 seconds. A modem that transmits for longer loses the end of
the transmission when VarAC keys the radio. VarAC logs "PTT is ON for too long" when it happens.

## 5. Keep the logs

The multiplexer writes a **traffic log** for each callsign, `logs\<callsign>-<time>.jsonl`, next to the configuration
file. It holds every command and every byte in both directions, with exact times, so it shows causes that the screen
can't. For each test, note the **time it started**, and whether that is local time or UTC. Keep the logs from both
stations if you can.

**For developers: recording without fix-ups.** [`mux.baseline.toml`](../mux.baseline.toml) turns off everything that
changes traffic, so the log shows exactly what VarAC and the modem say to each other. The release zip doesn't include
it. Take it from the source of the same version you run, put in your callsign and ports, remove the second station if
you have only one, and start the multiplexer with `-c mux.baseline.toml`. Use it on the bench, not for everyday work.

**Look through the logs before you share them.** They hold callsigns and the text of your messages, and the other
operator's too: ask them first. Take out registration keys and anything else private from the configuration file.

## 6. What to send

Send it to **k3jsj@arrl.net**, with "New modem:" and the modem's name in the subject. Copy this and fill in what you know:

```text
MODEM
  Name and version:
  Author, website, where to download it:
  Price or licence:
  Where its signal format and its interface are documented:
  Interface: VARA's TCP commands / its own / not sure
  Has a KISS port: yes / no
  Bandwidths:
  Program file name(s) and usual folder:
  Settings file, and the names of the port settings in it:
  Can two copies run on one PC: yes / no / not tried

TEST SET-UP
  Modem Multiplexer version and commit (bottom of every page):
  Client program and version (for example VarAC 16.1.8):
  Windows version:
  Bench or on the air (band, rough distance):
  Second station: same versions? If not, which:

RESULTS (pass / fail / not done, start time, notes)
   1 Start:                      9 CQ and beacon:
   2 Idle 5 minutes:            10 Broadcasts:
   3 Connect:                   11 Disconnect while sending:
   4 Messages:                  12 Beside a second modem:
   5 Files:                     13 Lost link:
   6 Disconnect:                14 VMail:
   7 No answer:                 15 Bandwidths:
   8 Cancelled call:            16 Weak signal:

PROBLEMS
  What happened, what you expected, and at what time:
  Does it also happen without the multiplexer:

MAY WE NAME YOU AS THE TESTER? (name or callsign, or no):
```

Attach the traffic logs, zipped, and your configuration file. **Don't attach the modem's program:** a link to its
author's site is better.

A failed test is as useful as a passed one. Please report what you saw, and write "not done" rather than guess.

## 7. If you write modems

What helps most:

- **VARA's TCP interface, as VARA behaves**, including its unprompted lines: `PENDING`, `CONNECTED`, `DISCONNECTED`,
  `BUFFER`, `PTT`, `BUSY`, `SN`, `BITRATE`, `CQFRAME` and `IAMALIVE`.
- **`LISTEN OFF` obeyed at once.** Several modems share one radio, and this is how the multiplexer keeps the others quiet.
- **`ABORT` that stops transmitting at once,** during a CQ or broadcast too.
- **`BUFFER` that counts down** as data is delivered, and reaches 0 only when the other station has it.
- **`DISCONNECTED` sent every time a link or call ends,** soon after it ends, at both stations.
- **`SN` before `PENDING` and `CONNECTED`,** so that VarAC can send a signal report in its greeting.
- **Transmissions under 25 seconds,** with long broadcasts split up.
- **A real answer to `VERSION`,** with the modem's own name.
- **A settings file or command-line options** for the ports, so that the multiplexer can set them.

[05-multi-modem-plan.md](05-multi-modem-plan.md), section 3, shows which commands go to which modem.
[07-data2g-baseline-summary.md](07-data2g-baseline-summary.md) shows what a full comparison with VARA looks like, and the
kind of differences that matter.

**If your modem has its own interface,** send its documentation: the commands and replies, how data is framed, and how
calls, disconnects and PTT are reported. A short log of one complete session helps a lot.

## 8. What happens next

1. K3JSJ reads your report and may ask for more logs or another test.
2. The modem is tested on the project's bench when time allows. If it can't be obtained or tested there, that is said.
3. The outcome is one of these:

   | Outcome | When |
   |---|---|
   | **Added to the catalog** | It works with a driver the multiplexer already has. This doesn't need a new release: users get it with **Check for updates** |
   | **Needs fix-ups or a driver** | It needs new code, so it waits for a later release |
   | **Problem sent to the modem's author** | The fault is in the modem and is best fixed there |
   | **Not added** | It doesn't fit the project, or can't be used legally or safely. You are told why |

4. Its row on the **Modems** page shows **Validated**, **Works, with known issues** or **Doesn't work** for each client
   program. The chart shows what K3JSJ has tested; until then it says **Not tested**. A modem can be in the catalog and still say that.

This is a beta project looked after by one person, so sending a modem in doesn't promise that it will be added, or by
when. You can keep using a modem you added yourself in the meantime: it stays in your own list, and updates don't remove
it. See [08-modem-catalog.md](08-modem-catalog.md) for how the catalog works.

**A bug in a modem that is already supported?** Use the
[Bug report form](https://github.com/VikingNation/modem-multiplexer-public/issues) instead.
