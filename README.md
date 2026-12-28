# modem-multiplexer

![Modem Multiplexer logo](docs/images/logo.png)

The modem multiplexer lets all your modems run at once and receive traffic. This allows seamless integration of multiple modems with VarAC.

This application is a TCP multiplexer that sits between VarAC and HF/FM modems and monitors all of them. It lets you pick your default transmit modem, and its web-based user interface lets you switch between the modems you want to transmit on. The multiplexer also makes each modem's TNC/KISS implementation compatible with VARA's TNC/KISS implementation. ARDOP, which has a host interface of its own, goes through a translator (`src/ardop.rs`): new in beta4, tested with ARDOP_Win and VarAC (ardopcf can be added by hand, but hasn't been tested). Its CQs, beacons and broadcasts are seen only by stations running this multiplexer with ARDOP.


**Setting it up and using it: see the [user guide](docs/06-user-guide.md).** It covers the setup wizard, VarAC and modem settings, the status and configuration pages, and troubleshooting. `cargo build --release` also makes it as a PDF for distribution: `target\release\modem-mux-user-guide.pdf`.
The design and the reasons for each fix-up are in [`docs/01-mercury-varac-fixups.md`](docs/01-mercury-varac-fixups.md).
The test evidence is in [`mercury-issues.md`](mercury-issues.md), and for Data2G in [`docs/07-data2g-baseline-summary.md`](docs/07-data2g-baseline-summary.md).
To test a new modem and submit it, see [`docs/10-testing-new-modems.md`](docs/10-testing-new-modems.md).

```
                 VarAC   :8300 cmd / :8301 data / :8100 KISS   (talks to the mux as if it were VARA)
                   |
               modem-mux   (Trimode listening; fix-ups F1-F24; traffic log)
                   |        status and configuration pages: http://127.0.0.1:8088
       +-----------+-----------+
       |           |           |
     VARA       Mercury      Data2G      each on its own ports, e.g. :18300 / :18301 / :18100,
                                         all on the same radio audio
```

## Request from ARSFI for testing

The Modem Multiplexer is for testing new modems, so this request from the Amateur Radio Safety Foundation, Inc. (ARSFI) applies to its users. It is also shown on the program's **About** page.

> The Amateur Radio Safety Foundation, Inc. (ARSFI) supports the development and testing of new amateur radio modems on the air. To ensure Winlink reliability during development, developers and operators should use only direct, peer-to-peer (P2P) mode for testing experimental modems. Please avoid conducting experimental sessions on production Winlink Radio Message Server (RMS) gateways and the Common Message Server (CMS) network within the limited ACDS sub-bands, which we share with other services using automatic control of a digital station per 47 CFR § 97.221(b)—the ACDS sub-bands.
>
> In the USA, the FCC Part 97.221(b) restricts automatic controlled unattended stations (ACDS). For instance, on 40 meters, the designated segment is from 7.100 to 7.105 MHz, just 5 kHz wide. A single 2.7 kHz signal would occupy more than half of that! Using the same frequencies as operational gateways reduces space for regular message traffic and emergency/backup communications. Also, consider other programs and services besides Winlink with its 250 plus US RMS Gateways under the FCC rules for automatically controlled digital stations.
>
> To coordinate P2P tests, please work with another operator and select authorized frequencies away from active Winlink gateway subbands. The rules permit wide bandwidths outside the ACDS sub-bands only if stations have a control operator present during transmissions. Direct testing allows developers to assess modem performance, identify issues, and share findings while maintaining routine Winlink RMS gateway station availability.

Source: "Testing of Experimental Modems using Winlink", posted by VA3ZTF on behalf of Chris Steinhardt, President, ARSFI, in the Winlink Programs Group: https://groups.google.com/g/winlink-programs-group/c/atkbn03wSyg (visible to the group's members).

## Modems that have been tested and fixed up
As the emerging HF/FM modems are tested it is expected that bugs and difference in relation to VARA TNC/KISS will be found. 


### Mercury

| ID | Fix | Default |
|---|---|---|
| F1 | Removes Mercury's `0x00` keepalive from the command port | on |
| F2 | Removes the `0x00` keepalive from the data port, only at VarAC message boundaries (`NN text` framing), or when one arrives alone after 25 s of silence | on |
| F3 | Holds VarAC's `DISCONNECT` while Mercury still reports queued data, until `BUFFER 0` or 120 s. Logs data loss | on |
| F4 | Drops data VarAC writes while no link is up, and warns when Mercury reports data VarAC didn't write. Optional `CLEANTXBUFFER` | drop on, clean off |
| F5 | Passes on only the first `DISCONNECT` and answers repeats with `OK`. A 150 s watchdog closes a stuck disconnect. If Mercury rejects VarAC's `ABORT`, or no `DISCONNECTED` follows within 30 s, the session is closed locally | on |
| F7 | Rewrites `BITRATE (3) 321 BPS` to VARA 4.9's `BITRATE (3)  321 bps TX/RX`, with optional VARA-style level numbers. Mercury's own format is the one in the VARA spec, so this is only needed if VarAC treats the two differently | off |
| F8 | Connect timeout | off |
| F10 | `UNENCRYPTED LINK` before `CONNECTED` | off |
| F12 | When Mercury answers VarAC's `CLEANTXBUFFER` with `WRONG`, replies `CLEANTXBUFFER FAILED` (or `BUFFEREMPTY` if nothing is queued), as the VARA spec does | on |
| F13 | Warns, in the log and on the status page, when Mercury's command port is silent for 150 s (Mercury sends `IAMALIVE` every 60 s) | on |
| F15 | When Mercury closes a connection, resets VarAC's side instead of closing it normally. VarAC doesn't notice a normal close until it next sends something; after a reset it reconnects by itself | on |
| F18 | When VarAC disconnects from the mux, sends Mercury `LISTEN OFF` first. Mercury keeps MYCALL and `LISTEN ON` with no VarAC attached and would answer calls for a station nobody is operating (seen 2026-11-22). VarAC's start-up turns `LISTEN ON` again | on |
| F16 | Mercury's `BUFFER` stays at the full size until everything is acknowledged, so VarAC's "% complete" doesn't move. The mux counts the data frames Mercury keys (one `BITRATE` line each) and gives VarAC a `BUFFER` that counts down, never below 1 until Mercury's real `BUFFER 0` | on |
| Loss | Warns "POSSIBLE DATA LOSS" when Mercury reports `BUFFER 0` although far fewer bytes went on the air than VarAC queued (the other station disconnected mid-transfer), and "DATA LOSS" when the link closes with data still queued | on |
| F14 | Keeps Mercury's listen mode on MFSK500 (`MODE 12`), the slowest and most robust mode. KISS broadcasts are sent at the listen mode, and Mercury's default is 321 bps. It checks when VarAC starts, after each session and after a `BW` change, and hides Mercury's replies from VarAC. It warns when a broadcast is too long for one frame (77 characters of text on MFSK500, 105 on DATAC3; VarAC allows 150). `broadcast_mode = -1` turns it off | MFSK500 |

### Data2G

Data2G (1.0.0-beta1) speaks VARA's interface well: data and files arrived byte-exact in the baseline. These fix-ups cover where it differs from VARA (problems G1-G13 in [`docs/07`](docs/07-data2g-baseline-summary.md)). F19-F21 act only on a modem of type `data2g`; F3 and F4 apply to every modem and matter for Data2G too.

| ID | Fix | Default |
|---|---|---|
| F3 | Data2G drops data still queued when it disconnects and reports `BUFFER 0` anyway (G9; a 2 kB message lost in the baseline). F3 holds VarAC's `DISCONNECT` until Data2G has sent VarAC's last write | on |
| F4 | Drops data VarAC writes with no link up: VarAC's leftovers after Data2G closes an idle session itself after 5 min (G12, G13) | on |
| M2 | Data2G transmits for a few seconds after `DISCONNECTED` (G5). With Trimode, the other modems don't listen again until the session modem has stopped and the guard time has passed, and at least 8 s after a Data2G session, so none answers a call while the radio is still keyed. Logged as `M2 <modem>: on/off the air` | always (Trimode) |
| F19 | Data2G's `ABORT` closes only its own side and sends nothing, leaving the other station connected for 60-90 s (G10). During a Data2G link, VarAC's `ABORT` is sent as `DISCONNECT`, which tells the other station; the real `ABORT` follows if no `DISCONNECTED` comes within 15 s. `abort_as_disconnect_secs` | 15 s |
| F20 | A Data2G station whose partner has gone stays connected for 60-90 s or more (G11). Data2G raises `BUSY` at every frame it hears, so 60 s with no `BUSY` and no data means the link is dead: the mux sends `DISCONNECT`, then `ABORT` 15 s later. `dead_link_secs` | 60 s |
| F21 | Data2G sends no `BITRATE`, so VarAC shows no speed, and sends `MODE <name>` lines VARA never sends (G3, G4). Each `MODE` line becomes `BITRATE (n)  r bps TX/RX`, from Data2G's mode table (level 1-21 at 500 Hz, nominal rate 25-1953 bps); ACK modes' lines are dropped. `data2g_bitrate` | on |
| F22 | VarAC reads only VARA's own version wording (`VERSION VARA HF v4.9.3`). Data2G's `VERSION Data2G 1.0.0-beta1` gave "Failed to read VARA version: Index was outside the bounds of the array" at every start, still with a `v` added; Mercury's `VARA version 4.9.0 registered` is ignored. Both are told to VarAC as `VERSION VARA HF v4.9.3`; the status page and the log keep the modem's own words. `version_to_app` | `VERSION VARA HF v4.9.3` |
| F23 | Data2G sends no `SN`, so VarAC has no signal reports, ping gets no answer and Pathfinder says `R+00` (G2). Data2G does measure each burst's SNR and reports it as `REF id end offset snr` once a client has sent a `HAND` command: the mux sends `HAND CANCEL` (does nothing, always `OK`), keeps the `REF` lines from VarAC and gives it `SN snr` where VARA would: with each frame heard in a session, and before `CQFRAME`, `PENDING`, `CONNECTED` and KISS frames. `data2g_snr` | on |
| F24 | Data2G sends KISS broadcasts in `qpsk-r1/5`, 1200 Hz wide, even when VarAC is set to 500 Hz. The mux sends `BCAST MODE 0 n10-qpsk-r1/5` (500 Hz) each time it connects to Data2G, and keeps the `BCAST` lines Data2G then sends from VarAC. Bench-tested 2026-12-23. `data2g_broadcast_mode` | `n10-qpsk-r1/5` |

**Not fixed: no signal reports.** Data2G never sends `SN`, the SNR line VarAC builds its reports from (G2), so QSOs carry no `<R+nn>`, ping gets no reply (disconnect by hand), and a Pathfinder reply says `R+00`. The fix is for Data2G to send `SN`; an estimated `SN` in the mux (M1) is possible but not built.

The KISS port and every other command line pass through byte for byte. F6 (BUSY) is still to do. F9 was dropped after the spec review.

## Setup

The full steps are in the [user guide](docs/06-user-guide.md) (sections 2-5). In short:

1. **Build:** `cargo build --release` (Rust from https://rustup.rs). The program is `target\release\modem-mux.exe`.
2. **Start the mux with a configuration file:** double-click `Start-Mux-WebUI.bat` (pages in the web browser) or `Start-Mux-GUI.bat` (pages in the companion app's window); both use `%APPDATA%\modem-mux\mux.toml` unless you give another file. Or run `target\release\modem-mux.exe -c mux.toml`. Without `-c` the mux uses `MUX_CONFIG`, else `mux.toml` next to `modem-mux.exe` if it is there, else `%APPDATA%\modem-mux\mux.toml`, never the current folder; a relative `[log] dir` is taken from the configuration file's folder (user guide section 3). **If the file doesn't exist, the setup wizard opens** (http://127.0.0.1:8088/wizard). For each callsign you pick the modems (VARA, Mercury, Data2G) and their programs; the wizard chooses free ports, writes them into each modem's own settings (`VARA.ini`, `mercury.ini`, a Data2G settings file per callsign), saves the configuration with a backup, and restarts the mux.
3. **VarAC:** point its VARA settings at the mux: 127.0.0.1, the command and KISS ports the wizard shows (normally VarAC's usual 8300 and 8100, so nothing changes). Turn off VarAC starting VARA itself.
4. **Modems:** rig control and PTT off in every modem (VarAC keys the radio through FLRIG); all modems on the same radio sound device. One copy of each modem program per callsign.
   - **Data2G:** start it with `Start-Data2G.bat <config>` (or tick "Start it with the mux"), so it gets the callsign's settings file and ports. If Data2G hangs at start-up on a saved sound device (seen with VB-Audio loopback), set `clear_sound_devices = true` on its modem (or tick "Clear sound devices before start") and the devices are taken out of its settings file before each start: pick them in the Data2G window. Off by default.
   - **Mercury:** `Start-Mercury.bat` clears its saved sound devices for the same reason. Don't let the mux start Mercury yet (see the note below).
5. **Open the status page,** http://127.0.0.1:8088: pick each station's TX modem (calls, CQs, beacons, broadcasts); every modem with "Listen for calls" answers calls (Trimode). Settings can be changed later on the configuration page (http://127.0.0.1:8088/config); saving keeps comments and a dated backup, and takes effect when the mux restarts.

> **Starting the modems from the mux needs more work** (bench test, 2026-12-12). "Start with the mux" (`start_with_mux = true`) and the status page's **Start** button start the programs, but the mux doesn't clear Mercury's saved sound devices first, as `Start-Mercury.bat` does: `mercury.ini` is in Program Files, which the mux can't change without administrator rights. On the bench, which uses VB-Audio loopback devices (Voicemeeter), Mercury started with its devices still saved crashed Windows Audio, and every modem lost its sound. The crashes were since resolved by updating to the latest VB-Audio version and turning off Windows' audio enhancements for its devices; that the mux can now start Mercury safely isn't confirmed yet. Until it is, **start Mercury with `Start-Mercury.bat`** and leave `start_with_mux = false` for Mercury. Data2G can be started from the mux, as long as Windows Audio is running.

```
target\release\modem-mux.exe -c mux.toml          # run
target\release\modem-mux.exe -c mux.toml --check  # check the file; show the port plan and fix-up settings
```

### Configuration file

One `[[station]]` per callsign (one VarAC), with a `[[station.modem]]` for each modem behind it. `[fixups]` holds the fix-up settings; a station or a modem can have its own. The wizard writes this for you:

```toml
[[station]]
name = "N0CALL"
listen_cmd_port = 8300      # VarAC's VARA command port (data 8301)
listen_kiss_port = 8100     # VarAC's VARA KISS port
tx_modem = "VARA"
relisten_guard_secs = 3.0   # after a session, before the other modems listen again

  [[station.modem]]
  name = "VARA"
  type = "vara"             # vara, mercury, data2g or generic-vara
  cmd_port = 18300          # data port 18301
  kiss_port = 18100
  program = 'C:\VARA-N0CALL\VARA.exe'
  start_with_mux = true

  [[station.modem]]
  name = "Data2G"
  type = "data2g"
  cmd_port = 18500
  kiss_port = 18102
  program = 'C:\Program Files\Data2G\data2g-gui.exe'
  args = '--config "C:\Users\<you>\AppData\Local\Data2G\data2g-N0CALL-modem-mux.conf"'
```

`mux.example.toml` is a commented starting point for one callsign (VARA on; Mercury and Data2G present with `enabled = false`) and lists every fix-up setting. The old format, one `[[instance]]` per VarAC with a single modem whose type is learnt from its `VERSION` reply, is still read, but the configuration page can't edit it: move such a file to `[[station]]` (one `[[station.modem]]` with `type = "auto"` behaves the same).

**Each station runs on its own:** its own ports, session state and traffic log. If one fails to start (for example because a port is in use), it is reported in the console and on the status page, and the others keep running.

### Bench: two stations on one PC (testing)

Two VarACs (N0CALL on 8300 / KISS 8100, N1CALL on 8400 / KISS 8101) and a copy of each modem per station, joined through Voicemeeter. This is the bench for the tests in `docs/`.

| File | What |
|---|---|
| `mux.multi.toml` | VARA and Data2G behind each VarAC, Trimode, normal fix-ups |
| `mux.baseline-data2g.toml` | One Data2G per station, record-only (every fix-up off) |
| `mux.loopback.toml` | One Mercury per station, all fix-ups |
| `mux.baseline.toml` | One modem per station (type from its `VERSION`), record-only |

```
Start-Mercury.bat loopback                              # both Mercury copies
Start-Data2G.bat mux.multi.toml                         # each station's Data2G (or: ... N1CALL for one)
target\release\modem-mux.exe -c mux.multi.toml          # mux
```

**Replay:** `--replay <log.jsonl>` runs a recorded traffic log through the current fix-ups and prints what the mux would have done. Set `MUX_TZ_HOURS=-5` for local time.

Set `level = "debug"` in `[log]` (or `RUST_LOG=debug`) to see every keepalive removed and BITRATE rewritten.

## Status page

While the mux runs, open **http://127.0.0.1:8088** (set in `[web]`; `enabled = false` turns it off). It updates every second. Full description: [user guide](docs/06-user-guide.md), sections 6 and 7.

- **One card per callsign (station):**
  - the state (Idle / Calling / Answering / Connected / Disconnecting) and how long it has been in it
  - the link (`N0CALL → N1CALL · 500 Hz`)
  - the session modem's SN, speed with RX/TX, the bytes still queued (outlined while a disconnect is held), and PTT
  - which VarAC and modem connections are up
  - **TX modem:** one button per modem; calls, CQs, beacons and broadcasts go out on the one picked. ⚠ marks a modem that isn't connected. Remembered across restarts
  - **the modem table,** one row per modem: version, tags for TX / listening / session / BUSY / PTT, SN and when it was last heard, and the program with a **Start** button if it isn't running (the mux never restarts a modem by itself)
  - counters for each fix-up; the data-loss, possible-loss, leaked-data and watchdog counters turn orange when above zero
- **Force disconnect** (click twice to confirm). The first use sends `DISCONNECT` to the session modem. Used again while the modem is still disconnecting, it closes the session at once and tells VarAC `DISCONNECTED`, like the watchdog.
- **Event log:** newest first, with a filter by callsign. Warnings are highlighted; "Warnings only" hides the rest; "Show detail" adds the routine fix-ups.
- **Support App** at the top: a note with a link for supporting the developer.
- **About** at the top: the version, what the program is for, the proposed band plan (**Show Band Plan**), a **User guide** link that opens [`docs/user-guide.pdf`](docs/user-guide.pdf) in a new tab (`GET /user-guide.pdf`), the GitHub **Source** link, and ARSFI's request (**A message from ARSFi**) to test experimental modems peer-to-peer, away from Winlink RMS gateways and the ACDS sub-bands (47 CFR § 97.221(b)), and buttons that display [`DISCLAIMER.txt`](DISCLAIMER.txt), [`LICENSE`](LICENSE) and [`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt), read from disk each time (`GET /api/about/disclaimer`, `/license`, `/notices`).
- **Restart** and **Shut down** at the top. Shut down can also close every modem program (each is asked to close, so it saves its settings).
- **Configuration** (http://127.0.0.1:8088/config): the page port, and each callsign's stations and modems, with Test connection and Browse. Saving keeps the file's comments and makes a dated backup; changes take effect when the mux restarts. **Setup wizard** at the top adds a callsign.
- **Colour scheme** (System, Light, Dark, Night): at the right end of the menu bar on every page. A phone or another PC keeps its own; the choice on the mux's PC is what new devices start with.

The pages have no external files and work offline. They only answer on 127.0.0.1 by default. They check the `Host` header, every button needs a header that other web pages can't send, and no other site can show them in a frame, so another site open in the browser can't use them.

**A phone, a tablet or another PC has to be paired first; until then it gets only the pairing page.** Press **Show QR code** on the **Phones/Tablets** page (mux PC only) and scan it. A paired device sees the status and the events, without file paths, and can change the TX modem and Force disconnect. Two switches on the configuration page allow paired devices **on the home network** (on by default) and **over Tailscale** (off by default). They take effect at once, and the address opens only while a device is paired or being added. A network address in `[web] listen` still works and is always open. The mux PC itself keeps using http://127.0.0.1:8088. Start, Restart, Shut down and the configuration work only on the PC running the mux, opened at 127.0.0.1. Reach the mux from a phone over Tailscale, and never open its port to the internet. To open the pages by a name, list it: `allowed_hosts = ["shack-pc"]`.

- **The home network connection isn't encrypted:** someone on the same network could read it and copy a phone's access. Tailscale encrypts it.
- **If a phone can't connect,** Windows Firewall may be blocking `modem-mux.exe`. The mux doesn't change firewall rules.
- **Never tunnel or forward the local port** (SSH forwarding, a reverse proxy, a tunnel service, router port forwarding). Visitors would seem to be on this PC. The mux refuses control to requests that say they came through a proxy, but not every proxy says so.

API (`POST` works only from this PC and needs the header `X-Mux: 1`): `GET /api/hello`, `GET /api/status`, `GET /api/events?after=<seq>`, `POST /api/instances/<station>/disconnect`, `POST /api/instances/<station>/tx/<modem>`, `POST /api/instances/<station>/modems/<modem>/start`, `POST /api/restart`, `POST /api/shutdown`.

## Logs

- **Console:** state changes and fix-up actions. Warnings mean possible data loss: `DATA LOSS`, `POSSIBLE DATA LOSS`, leaked buffer, watchdog.
- **Traffic log:** `logs\<instance>-<UTC time>.jsonl`. It holds every read and write on each side (`app>mux`, `mux>modem`, `modem>mux`, `mux>app`) in hex and text, plus every event. Use it in place of a packet capture.

## Code layout

| File | |
|---|---|
| `src/core.rs` | Session state machine and command/data fix-ups. No I/O, so it's unit-tested with sequences from the 2026-11-17 captures |
| `src/framing.rs` | F2 data-port keepalive filter |
| `src/bitrate.rs` | F7 BITRATE parse/format |
| `src/modes.rs` | F14 Mercury mode table and KISS frame length check |
| `src/catalog.rs` | The modem catalog and validation list (docs/08): reads and checks `catalog/*.json`, merges the user's `modems.local.json`, finds modem programs, Check for updates |
| `src/modemsettings.rs` | Writes a catalog modem's own settings file (its ports and callsign, from the catalog's `settings`), for the configuration page's "Set its ports and callsign" |
| `src/bandplan.rs` | The band plan on the About page: the 40 m / 20 m frequency plan's tables, from `docs/modem-mux-frequency-plan.txt` |
| `src/about_files.rs` | Finds and checks `DISCLAIMER.txt`, `LICENSE` and `THIRD-PARTY-NOTICES.txt` for the About page |
| `utils-release/make-release.ps1` | Builds the release zip (`dist\modem-mux-<version>.zip`) from a fixed list of files, after checking the tree, the tests and the build |
| `utils-docs/make-user-guide-pdf.py` | Writes `docs/user-guide.pdf` (the About page's User guide link) from `docs/06-user-guide.md`: run it after editing the guide |
| `utils-licenses/make-third-party-notices.py` | Writes `THIRD-PARTY-NOTICES.txt` from Cargo's data: run it after changing the dependencies (a test fails if a dependency is missing from it) |
| `src/data2g_modes.rs` | F21 Data2G mode table (level and nominal rate), from `data2g-host --list-modes` |
| `src/proxy.rs` | Tokio listeners, modem connections, per-instance actor |
| `src/traffic.rs` | JSONL traffic log |
| `src/hub.rs` | Shared status, counters and event ring for the web page |
| `src/web.rs` | HTTP server (axum) for the status page and API |
| `src/webguard.rs` | Who may do what on the pages: the `Host` check, this PC, a paired phone or only the pairing page, the security headers, and what phones aren't shown |
| `src/pairing.rs` | Phones paired for control: one-time codes, their keys, the QR code, which address a phone can use |
| `src/networks.rs` | The home network and Tailscale switches: finds, opens and closes this PC's address on each |
| `src/ui/mux.css`, `shared.js`, `nav.html`, `foot.html` | The style, script, navigation and footer every page shares |
| `src/ui/index.html` | The status page, compiled into the exe |
| `src/config.rs` | TOML config |

`cargo test` runs the unit tests.

## Licence

MIT License, copyright (c) 2026 Jason Johnson, K3JSJ: see [`LICENSE`](LICENSE). Use of the program is also subject to [`DISCLAIMER.txt`](DISCLAIMER.txt). The open-source libraries built into it, and their licences and copyright notices, are listed in [`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt) (223 libraries, all under permissive licences: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, Zlib, Unicode-3.0, Unlicense, BSL-1.0, CDLA-Permissive-2.0).

The Modem Multiplexer was developed with the help of AI coding tools, under the author's direction, and reviewed and tested on a two-station bench (see `DISCLAIMER.txt`, section 6).
