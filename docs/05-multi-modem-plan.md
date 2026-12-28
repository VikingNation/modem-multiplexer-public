# Modem multiplexer: design part 5, several modems at once ("Trimode for VarAC")

Status: **plan**, 2026-12-02; **phases 0 and 1 built** (phase 0 bench-checked 2026-12-05; phase 1 written 2026-12-05, bench-checked 2026-12-08; phase 2 built and bench-checked 2026-12-08; phase 3 built 2026-12-08, bench check to do). It replaces the outline in [`01`, section 8](01-mercury-varac-fixups.md#8-later-switching-between-modems).

## 1. Goal

Run VARA HF, Mercury, Data2G and later other modems **at the same time, on one radio**, behind the single VARA-style interface VarAC already uses. It should work the way Winlink's RMS Trimode does for a gateway:

- **Listen on every enabled modem at once.** A call can arrive in any mode.
- **One session at a time.** Once a call is up on one modem, the others are locked out until it ends.
- **The operator picks the modem for outgoing traffic** (calls, CQ, beacons, broadcasts) from the status page.
- **`BUSY` from any modem goes to VarAC**, so VarAC holds off whenever any mode hears activity.
- **VarAC keys the radio** through FLRIG (CAT). The modems don't touch the radio: they tell VarAC when to key with `PTT ON`/`PTT OFF`, so **`PTT` from whichever modem is transmitting must reach VarAC** too.
- **A configuration page** where the operator enters each modem: where its program is, and which host and ports the mux connects to.

VarAC doesn't change. It keeps connecting to 8300/8301/8100 and still believes it's talking to one VARA.

## 2. What changes in the multiplexer

Today (parts 1-4) each instance pairs **one VarAC connection with one modem connection**: when VarAC connects, the mux opens the modem's port, and one `Core` state machine handles both sides with Mercury's fix-ups.

The new shape:

```
                                    ┌─ modem link "VARA"     (adapter: pass-through) ── VARA HF  :18300/18301/18100
 VarAC ── :8300/8301/8100 ── station ┼─ modem link "Mercury"  (adapter: F1-F18)       ── Mercury  :18400/18401/18101
           (one VARA face)   session ├─ modem link "Data2G"   (adapter: near pass-through) ── Data2G :18600/18601/18103
                             + arbiter└─ …
```

- **Station session** (one per VarAC): the VarAC-facing state machine (Idle, Calling, Answering, Connected, Disconnecting), and the **arbiter** that decides which modem owns the session. It speaks VARA to VarAC.
- **Modem link** (one per modem): a **persistent** connection to that modem's command, data and KISS ports, opened at start-up and kept open whether VarAC is connected or not, with reconnect and the F13 health check. Each link has an **adapter** chosen by the modem's type:
  - `vara`: pass-through (VARA is the reference).
  - `mercury`: today's fix-ups F1-F18 and the loss checks.
  - `data2g`: Data2G already has a VARA-compatible TNC (section 2.1), so this is mostly pass-through, with a few differences handled.
  - `generic-vara`: pass-through for any other modem that copies VARA's TCP interface.
### 2.1 The three modems

| | VARA HF | Mercury | Data2G |
|---|---|---|---|
| Interface | The reference | VARA-like, needs fix-ups F1-F18 (part 1) | [VARA-compatible TNC](https://github.com/arodland/Data2G/blob/master/docs/user-guide.md#5-connecting-applications), open source, beta |
| `VERSION` answer | `VERSION VARA HF v4.9.2` | `VARA version 4.9.0 registered` | `VERSION Data2G <version>` |
| `LISTEN ON/OFF` | Yes | Yes (F18 uses it) | Yes |
| `CQFRAME` | Yes | Yes | Yes (500/2300 Hz) |
| `BUSY` | Yes, also on noise | Never (`busy_detect = false`) | Yes, with mid-burst detection |
| `PTT ON/OFF` lines | Yes | Yes | Yes; with **Use rig control** unticked, Data2G never keys and the client does |
| `BUFFER` counts down | Yes | No (F16 estimates it) | Yes (bytes not yet acknowledged, as VARA) |
| `CLEANTXBUFFER` | (not used by VarAC on VARA) | `WRONG` (F12) | `OK` / `BUFFEREMPTY` / `FAILED` |
| Bandwidths | 500/2300/2750 | Mercury's modes | `BW500`, `BW1200`, `BW2300`, `BW2750` (2750 = 2300) |
| Broadcasts (KISS) | Sent at once | One frame, cut off (M4) | Waits for a clear channel (up to 60 s), **held during a session** |
| Extra lines it sends | `REGISTERED`, `ENCRYPTION DISABLED`, `LINK UNREGISTERED` | `REGISTERED <call>`, `BUFFER 0` | `MODE <submode>` at each key-up, `REGISTERED <call>`; `DISCONNECTED ABORT` only with `DATA2G ON` (not sent by VarAC) |
| Default ports | 8300/8301/8100 | INI `arq_tcp_base_port`, `broadcast_tcp_port` | 8300/8301/8100: move them with Settings, Station, Ports (`--command-port`, `--kiss-port`). **`data2g-web` uses 8400 for its own page**, which clashes with the bench's second VarAC: use `data2g-gui`, or `--web-port` |
| One copy per station | Own folder per instance | `--config` per instance | A `data2g.conf` next to the program (one folder copy per station), or `--config FILE` |

**What this means for the adapters:**
- **The modem must be identified by its `VERSION` answer, not guessed.** Tonight's X1 fix treats any modem that isn't VARA as Mercury, so Data2G would get Mercury's frame count (false loss warnings, a false F16 `BUFFER`). In the multi-modem config the type comes from the config file; until then, **X7**: only treat `VARA version … registered` as Mercury (part 1, section 3.3).
- **F14 (Mercury's listen mode) must not run on other modems.** It sends `MODE` queries, and it also reads any `MODE …` line from the modem, which Data2G sends at every key-up with a submode name. Part of X7.
- Data2G's `MODE <submode>` lines are not VARA lines; VarAC ignores unknown lines, so pass them through, or drop them if VarAC complains.

### 2.2 Splitting the code

- The current `Core` splits along that line: the session parts (state, F3 hold, F5 watchdog, X3) move to the station session; the Mercury-specific parts (F1, F2, F7, F12, F14, F16, F17, the frame count) move to the Mercury adapter. Most unit tests carry over.

## 3. Routing between VarAC and the modems

### 3.1 VarAC's commands

| From VarAC | Goes to | Reply to VarAC |
|---|---|---|
| Start-up and setup: `MYCALL`, `LISTEN ON/OFF`, `LISTEN CQ`, `CHAT ON`, `BW…`, `IGNOREKISSDCD`, `COMPRESSION…` | **Every** modem (and replayed to a modem that connects later) | The TX modem's reply; the others' replies are swallowed (the existing F14 mechanism). A modem that rejects a setting (`WRONG`) is logged, not reported to VarAC |
| `VERSION` | The TX modem | Its answer. VarAC uses it in its `<VER>` reply (E6), so it names the modem in use. **Since F22 (2026-12-12):** VARA's answer unchanged; Mercury's and Data2G's become `VERSION VARA HF v4.9.3` (VarAC reads only VARA's wording), so `<VER>` then names VARA HF v4.9.3 |
| `CONNECT`, `CQFRAME` | **The TX modem only** | Its replies |
| `DISCONNECT`, `ABORT`, `CLEANTXBUFFER` | The **session modem** (the one the link is on) | Its replies, with that adapter's fix-ups |
| Data port | The session modem only. Data written while no session is up is dropped (F4) | |
| KISS frames (broadcast, Pathfinder, `<SMP>`) | **The TX modem only** | |

`LISTEN ON/OFF` from VarAC is the operator's master switch; the arbiter (3.3) turns individual modems' listening on and off underneath it.

### 3.2 What the modems send

| From a modem | To VarAC |
|---|---|
| `BUSY ON` / `BUSY OFF` | **Combined from every modem** (3.4) |
| `PTT ON` / `PTT OFF` | **Combined from every modem** (3.5): VarAC keys the radio from these |
| `PENDING`, `CONNECTED`, `DISCONNECTED`, `CANCELPENDING`, `PTT`, `SN`, `BITRATE`, `BUFFER`, `UNENCRYPTED LINK`, `LINK …`, data | From the **session modem** only. Before a session, from the modem that raised `PENDING` (3.3) |
| `CQFRAME <call>-<ssid> <bw>` (a CQ or beacon heard) | From **any** modem: CQs and beacons are heard in every mode |
| KISS frames received | From **any** modem, merged into VarAC's KISS stream. A frame heard by two modems at once is passed once (same bytes within 2 s) |
| `IAMALIVE` | Generated by the mux every 60 s while at least one modem is alive. The modems' own `IAMALIVE`s feed each link's health check |
| `REGISTERED`, `ENCRYPTION …`, `VERSION …`, replies to setup | Only the TX modem's, as in 3.1 |

### 3.3 Arbiter: listening, answering and calling

| Situation | What the arbiter does |
|---|---|
| **Idle** | Every modem with "listen" ticked has `LISTEN ON` (if VarAC asked for listening). |
| **A call comes in** (`PENDING` from modem X) | X becomes the session modem. **At once, `LISTEN OFF` to every other modem**, so nothing else answers or keys up. VarAC gets X's `PENDING`. |
| Two `PENDING`s close together | The first one wins. The loser gets `DISCONNECT` (or `ABORT` if it already keyed up) and its lines go only to the log. |
| **The operator calls** (`CONNECT` from VarAC) | Sent to the TX modem, which becomes the session modem; `LISTEN OFF` to the others first. |
| CQ, beacon or broadcast from VarAC | Sent to the TX modem. The other modems are paused (`LISTEN OFF`) for the time on air, as X2 already detects it (`PENDING` … `CANCELPENDING`). |
| **Session ends** (`DISCONNECTED`, or a local close by F5) | After a guard time (default 3 s, for the last ACK), `LISTEN ON` again to the modems that listen. **M2 (docs/07, G5):** if the session modem keys again within 30 s, not for VarAC, the others go to `LISTEN OFF` and wait for its `PTT OFF` plus the guard time; after a Data2G session they wait at least 8 s. |
| A modem link drops | Marked down on the status page; if it held the session, VarAC gets `DISCONNECTED` (as F15/F5 do today). The others carry on. |
| The operator changes the TX modem | Takes effect at once when idle; **during a session it waits until the session ends**. The setup commands are not re-sent (all modems already have them). |

Sending `LISTEN OFF` to the idle modems is what keeps two modems from keying up at once on the shared radio. Every modem in scope accepts it: VARA's spec has it, and Mercury already gets it from F18.

### 3.4 `BUSY` from every modem

- The mux keeps each modem's last `BUSY` state and sends VarAC **`BUSY ON` when the first modem goes busy and `BUSY OFF` when the last one clears**. VarAC never sees two `BUSY ON`s in a row.
- Every modem counts, including modems that aren't listening for calls: busy detection is about the channel, not about answering.
- A modem that never sends `BUSY` (Mercury with `busy_detect = false`) simply adds nothing; F6 (Mercury busy detection) is separate.
- VARA reports `BUSY ON` on bench noise every 20-70 s for about 1.5 s (A5), and around its own transmissions. Both reach VarAC, as they would with VARA alone.
- The status page shows which modem is busy.

### 3.5 `PTT`: VarAC keys the radio

VarAC controls the radio through FLRIG and keys it when the modem says `PTT ON`. So:

- **Every modem has its own rig control off** and lets the client key: VARA's PTT set to none (VarAC keys), Mercury the same, Data2G with **Use rig control** unticked. None of them opens the radio's CAT port, so there is no fight over it.
- The mux passes **`PTT ON` when any modem keys and `PTT OFF` when the last one unkeys**, like `BUSY`. That includes a listening modem answering a call by itself (VARA sends `PENDING|PTT ON` together, B2), which is why `PTT` can't come from the session modem only.
- **Two modems keyed at once is a fault:** the arbiter should prevent it (3.3), so if it happens the mux logs a warning, keeps `PTT ON` until both are off, and sends `ABORT` to the one that isn't the session modem.
- A safety limit: if `PTT ON` lasts longer than a set time (default 120 s) with no `PTT OFF`, the mux sends VarAC `PTT OFF` and warns, so a crashed modem can't leave the radio keyed.

## 4. Sharing one radio

The mux handles the protocol; the audio and PTT are set up outside it, as RMS Trimode's are.

- **Receive:** every modem opens the radio's receive audio as its input. Windows shares a capture device between programs (shared mode), and on the bench a Voicemeeter bus can feed several programs.
- **Transmit:** every modem plays into the radio's transmit audio; Windows mixes them. Only one modem transmits at a time, because the arbiter keeps the others from answering and VarAC only sends through the TX modem.
- **PTT:** VarAC keys the radio through FLRIG, from the modems' `PTT` lines (3.5). The modems' own rig control is off.
- **Frequency:** all modems share the radio's dial frequency; VarAC's QSY slots stay audio offsets as today.

**On the bench:** each station's receive bus feeds that station's VARA, Mercury and Data2G inputs, and all three play into the station's transmit strip. A station's transmit audio must not reach its own receive bus; if it does, its other modems decode its own transmissions and report `BUSY`. (A real radio mutes receive while transmitting.)

## 5. Configuration

### 5.1 File format

A station gets a list of modems. Old configs (one modem per instance) keep working: they read as a station with one modem of type `mercury`.

```toml
[[station]]
name = "N0CALL"
listen_cmd_port = 8300           # VarAC: VARA command port (data 8301)
listen_kiss_port = 8100          # VarAC: VARA KISS port
tx_modem = "VARA"                # modem for calls, CQ, beacons and broadcasts (also set from the UI)
relisten_guard_secs = 3.0

  [[station.modem]]
  name = "VARA"
  type = "vara"                  # vara | mercury | data2g | generic-vara
  enabled = true
  listen = true                  # answer incoming calls in this mode
  host = "127.0.0.1"
  cmd_port = 18300               # data port = cmd_port + 1 unless data_port is set
  kiss_port = 18100
  program = 'C:\VARA-4.9.2\VARA.exe'   # optional: where the modem is installed
  args = ""
  start_with_mux = false         # optional: the mux starts the program if it isn't running

  [[station.modem]]
  name = "Mercury"
  type = "mercury"
  enabled = true
  listen = true
  host = "127.0.0.1"
  cmd_port = 18500
  kiss_port = 18102
  program = 'C:\Mercury\mercury-ui.exe'
  args = "--config mercury-n0call.ini"
    [station.modem.fixups]       # Mercury's adapter settings (today's [fixups])
    broadcast_mode = 12

  [[station.modem]]
  name = "Data2G"
  type = "data2g"
  enabled = true
  listen = true
  host = "127.0.0.1"
  cmd_port = 18600               # set in Data2G: Settings, Station, Ports (or --command-port)
  kiss_port = 18103              # --kiss-port
  program = 'C:\Data2G-N0CALL\data2g-gui.exe'   # its own folder copy, with a data2g.conf beside it
  args = ""
```

Checks at load: no two ports the same; modem ports not equal to VarAC's; `tx_modem` names an enabled modem; at least one modem enabled.

### 5.2 Configuration page

A **Configuration** item in the status page's menu opens a form per station:

| Field | Notes |
|---|---|
| Modem name, type | Type picks the adapter |
| Program location | Path to the modem's `.exe`, with a **Browse** button (file picker on the PC running the mux) and the arguments |
| Host, command port, data port, KISS port | Data port defaults to command + 1 |
| Enabled, Listen for calls, Start with the mux | Check boxes |
| Fix-ups | Shown for the Mercury type, with today's defaults |
| **Test connection** | Opens the modem's ports, sends `VERSION`, shows the reply |
| Add / remove / reorder modems | |

- **Save** writes the TOML file (keeping comments and layout, with `toml_edit`) and keeps a dated backup of the old one.
- **Apply** reconnects only the modems that changed; VarAC and the other modems stay up. Changing VarAC's own ports needs a restart (the page says so).
- The page only works from the PC itself (`127.0.0.1`), and saving needs the same anti-forgery header the Disconnect button uses. Starting programs from a path typed into a web page is powerful, so **"Start with the mux" only runs paths saved in the config file**, never a path sent with the request.

### 5.3 Picking the modem on the status page

- Each station card gets a **TX modem** selector (one button per enabled modem) and, per modem: connected, version, listening, `BUSY`, last `IAMALIVE`, `SN`, and the session if it holds one.
- The selector is greyed out during a session, with "changes after this QSO".
- The choice is saved, so it survives a restart.
- Later (section 8): automatic choice per called station or band, and falling back to another modem when a call isn't answered.

## 6. Starting the modems (optional)

With "Start with the mux", the mux starts the modem's program at start-up if nothing answers on its ports, waits for its command port, and shows its state. It does **not** restart a modem that exits by itself unless asked to: on this bench restarting VARA hangs Windows Audio (A6), so the default is off, with a **Start** button on the status page instead.

## 7. Plan of work

| Phase | What | Done when |
|---|---|---|
| **0. Refactor** (done 2026-12-05: bench-checked on VARA) | **X7 first** (identify Mercury only by its own `VERSION` answer; F14 only on Mercury). Split `Core` into station session + modem link + adapter; persistent modem connections opened at start-up. When a modem drops, VarAC is still reset (F15) and sends its setup again (decided 2026-12-03); replaying VarAC's setup to a restarted modem, so VarAC can stay connected, moves to phase 1. **One modem per station, no behaviour change** (except: VarAC leaving mid-session now gets an `ABORT` sent for it, and F18 also works at mux start-up) | All 65 unit tests pass; replay of the Mercury and VARA baseline logs gives the same output as today |
| **1. Several modems, one at a time** (built 2026-12-05; see 7.1) | New config format (old format still read); replay VarAC's setup (`MYCALL`, `LISTEN`, `BW`, `CHAT`, …) to a modem that (re)connects, so one modem restarting doesn't reset VarAC; routing of 3.1/3.2; TX modem chosen in the config file; **`BUSY` and `PTT` combined from all modems (3.4, 3.5)**; the other modems kept at `LISTEN OFF` | Bench: VARA and Mercury both connected; switch the TX modem between sessions; a connect, chat and disconnect on each; `BUSY` from either reaches VarAC |
| **2. Modem picker in the UI** (built 2026-12-08; see 7.2) | TX modem selector and per-modem status (5.3) | Bench: switch modems from the page; a switch during a session waits for the end |
| **3. Trimode listening** (built 2026-12-08, bench-checked 2026-12-10; see 7.3) | Arbiter of 3.3: all modems listen, first `PENDING` wins, the rest `LISTEN OFF`, relisten after the guard time; CQ/beacon/KISS heard on any modem | Bench: N1CALL calls N0CALL on VARA, then on Mercury, with N0CALL listening on both and its TX modem left alone; no second modem keys up; the baseline tests B1, C1, D1, E1, E4 pass in both modes |
| **4. Configuration page** (page and saving built 2026-12-10; see 7.4) | Form of 5.2, Test connection, save with backup, apply without restart | A modem added, changed and removed from the page while VarAC stays connected |
| **5. Starting modems** (built 2026-12-11; see 7.5) | Section 6 | Bench: the mux starts a stopped VARA and Mercury at start-up and leaves running ones alone; Start on the status page; a modem that exits is reported and not restarted |
| **6. Data2G** | Adapter (mostly pass-through, section 2.1); one Data2G copy per bench station on its own ports; then the baseline tests (part 2), as for Mercury and VARA | Its own summary, like parts 3 and 4 |
| **7. Later** | Automatic modem choice; fall back to another modem when a call fails; per-modem bandwidth mapping | |

Phases 0-3 are the core of the request; 4 and 5 can be done in either order after 1.

### 7.1 Phase 1 as built (2026-12-05)

- **Config:** `[[station]]` with `[[station.modem]]` (`name`, `type` = `vara` / `mercury` / `data2g` / `generic-vara`, `enabled`, `host`, `cmd_port`, `data_port`, `kiss_port`, `fixups`), and `tx_modem` (default: the first enabled modem). `listen`, `program`, `args`, `start_with_mux` and `relisten_guard_secs` are accepted but not used yet. The old `[[instance]]` format still works: one modem whose type comes from `VERSION`. Bench file: `mux.multi.toml` (VARA and Mercury per station). Checks at load: no port used twice (data port included), `tx_modem` an enabled modem, unique modem names, at least one enabled.
- **Routing:** VarAC's setup commands go to every connected modem; only the TX modem's reply reaches VarAC. `LISTEN ON/OFF` goes to the TX modem only; the others get `LISTEN OFF` when they connect and when the TX modem changes. `VERSION`, `CONNECT`, `CQFRAME`, KISS frames: TX modem. `DISCONNECT`, `ABORT`, `CLEANTXBUFFER`, data: the session modem (always the TX modem in phase 1). From the other modems only `BUSY` and `PTT` reach VarAC; the rest goes to the traffic log, and a `PENDING` there is logged as a fault and refused (`ABORT`, then `LISTEN OFF`). **`LISTEN OFF` is repeated** to the other modems after VarAC's `MYCALL` and `LISTEN CQ`: on the bench (2026-12-08) Mercury was listening again after these and answered a call meant for the station's VARA side.
- **Setup memory:** the latest of each setting (`MYCALL`, `LISTEN`, `LISTEN CQ`, `BW…`, `CHAT`, …) is sent again to a modem that reconnects. **VarAC stays connected while any modem is up**; it is reset (F15) only when none is. While the TX modem is down, the mux answers VarAC's setup with `OK`. A dropped session modem ends the session (VarAC gets `DISCONNECTED`).
- **`BUSY`/`PTT`:** combined as in 3.4/3.5 (one modem: passed as is). A second modem keying while another is keyed gets `ABORT`; `PTT ON` for 120 s sends VarAC `PTT OFF`.
- **TX modem change:** `POST /api/instances/<station>/tx/<modem>` with header `X-Mux: 1` (the buttons are phase 2). At once when idle (old TX modem `LISTEN OFF`, new one VarAC's `LISTEN`), otherwise at the end of the session.
- **Status page:** a "Modems" row per station (connected, TX, session, busy, PTT, version on hover).
- **Open question 1 decided:** VarAC gets the TX modem's own `VERSION` answer.
- **Logs:** with several modems, modem lines carry a `"modem"` field; `--replay` routes by it.
- **Checked:** 93 unit tests (12 new for phase 1), clippy clean; replay of every log with `mux.toml`, `mux.loopback.toml`, `mux.baseline.toml` identical to before, except that the replay now also sends the F18 `LISTEN OFF` the live mux sent when the modem connected without VarAC; a socket test with two fake modems (setup, BUSY combining, TX change by POST, status).
- **Bench check 2026-12-08, passed** (`mux.multi.toml`; VARA 4.9.2/4.9.3 and Mercury per station, logs `logs/N*-20261208-061808.jsonl` and `-064144.jsonl`): VARA connect, chat, disconnect; TX switched by POST to Mercury on both stations; Mercury connect, chat, a 2 kB file (`<SFOK>` received: VarAC logged "File successfully sent", though its screen still said waiting), disconnect; the other modem's `BUSY` reached VarAC throughout (each VARA hears the other station's Mercury); N1CALL's Mercury closed and restarted with VarAC staying connected, VarAC's 6 setup lines re-sent at once. **Found:** the non-TX Mercury answered a call (above); fixed and retested both ways: N1CALL's non-TX Mercury decoded N0CALL's Mercury call (SN 23) and stayed silent; N0CALL's non-TX VARA heard 16 VARA call frames and stayed silent. Side notes: Mercury answers `VERSION` with `VARA version 4.9.0 registered`, so with the old `[[instance]]` config it is taken for VARA (X7 follow-up); VarAC's "Unable to color sent text … overflow" warning, seen on every Mercury day since 2026-11-15, is VarAC's own display bug.

### 7.2 Phase 2 as built (2026-12-08)

- **TX modem picker:** each station card with more than one modem has a "TX modem" button row (one per enabled modem; ⚠ on one that isn't connected). A click posts `POST /api/instances/<station>/tx/<modem>`. During a session the buttons are dimmed with "Changes after this QSO"; a choice made then is outlined and the hint says "<modem> takes over after this QSO". Clicking the current TX modem during a session cancels a pending change. Clicking the modem already queued does nothing.
- **Per-modem table:** connected, name and `VERSION` answer, tags (TX, next TX, listening, session, `BUSY`, `PTT`, silent, not connected), last `SN` and when the modem was last heard. A modem that isn't TX now keeps its own `SN` too (what it hears while another modem is active).
- **Listening** = the TX modem, connected, with VarAC connected and its last `LISTEN` being `LISTEN ON`.
- **Saved choice:** every TX change is written to a JSON file next to the config (`mux.multi.toml` → `mux.multi.tx.json`, `{ "<station>": "<modem>" }`, written via a temporary file). At start-up it wins over `tx_modem` while it names an enabled modem of that station (logged as "TX modem … (saved in …)"); delete the file to go back to the config. A file that can't be read is reported and left alone (the config's choice is used, nothing saved). Git ignores `*.tx.json`.
- **Checked:** 97 unit tests (status fields, the TX memory: save, reload, unknown modem, broken file), clippy clean; a test copy with a fake VARA: status fields, the page's script run under Node against the live status (idle and in-session renderings), a switch writing the file and a restart coming back on the saved modem.
- **Bench check 2026-12-08, passed** (logs `logs/N*-20261208-070632.jsonl`): the buttons switched both stations to Mercury when idle and saved `mux.multi.tx.json`; "listening" shown on the TX modem once VarAC reconnected; mid-QSO click on VARA queued the change ("will change to VARA when this session ends"), the switch happened the moment the QSO ended (Mercury `LISTEN OFF`, VARA `LISTEN ON`) and the file followed; a mux restart came back on the saved modems (N0CALL VARA, N1CALL Mercury). Repeated clicks on the queued modem each logged the change again: now ignored on the page. A Mercury broadcast during the check went out at 31 bps (MFSK500, 26.6 s on air for 32 bytes) and arrived whole.

### 7.3 Phase 3 as built (2026-12-08)

- **On when** a station has several modems and one besides the TX modem has `listen = true` (the default). Otherwise phase 1 behaviour; a one-modem station is unchanged (replays of every log with `mux.toml`, `mux.loopback.toml`, `mux.baseline.toml` identical to the phase 2 build).
- **Listening:** after every input the mux works out whether each modem should listen: VarAC connected and its last `LISTEN` is `LISTEN ON`, the modem connected, it is the TX modem or has `listen = true`, the station idle. It sends `LISTEN ON/OFF` only on a change (the TX modem gets VarAC's own `LISTEN`, whose reply VarAC sees; the others get the mux's own, replies swallowed). The modem holding a session is never touched. After `MYCALL`/`LISTEN CQ` (which turn Mercury's listening back on) the other modems get their state again. A modem that reconnects gets VarAC's setup without `LISTEN`, then its listening state.
- **A call** (`PENDING`) on a listening modem while idle: that modem becomes the session modem (it may not be the TX modem), every other modem gets `LISTEN OFF` at once, and VarAC gets that modem's last `SN` and the `PENDING`. Its `PTT`, `CONNECTED`, data, `DISCONNECTED` reach VarAC; VarAC's `DISCONNECT`, `ABORT`, data go to it. A `PENDING` on another modem meanwhile is refused (`ABORT`, `LISTEN OFF`) and VarAC doesn't see it. Logged as "call came in on <modem>".
- **Our call** (`CONNECT`): `LISTEN OFF` to the others first, then `CONNECT` to the TX modem.
- **Our CQ, beacon or KISS broadcast:** the others get `LISTEN OFF` until the TX modem has keyed and unkeyed (at most 60 s); the TX modem keeps listening.
- **Guard time:** after a session or our broadcast, modems that aren't listening wait `relisten_guard_secs` (station setting, default 3 s) before `LISTEN ON`; one still listening keeps on. M2 (2026-12-11): the session modem's own keydowns after the session (Data2G's tail) hold them too, see the table in 3.3.
- **Heard on any modem:** `CQFRAME` lines (CQs, beacons) and KISS frames from every modem reach VarAC; the same KISS frame from two modems within 2 s is passed once.
- **The modem that held the session** gets the F14 mode check and the F4 `CLEANTXBUFFER` after it (before, always the TX modem).
- **Status page:** "listening" is what the mux last sent each modem; the hint says every listening modem answers calls.
- **Checked:** 107 unit tests (10 new: listening on/off with VarAC, a call on the other modem taking the session and a second call refused, a call on the TX modem, our call's order, CQ and KISS pauses and the guard, CQ/KISS heard on any modem with the dedupe, a modem reconnecting, VarAC leaving, a TX switch, a modem with `listen = false`), clippy clean; replays as above.
- **Bench check 2026-12-10, passed** (04:17-04:32 UTC; build of 2026-12-09 22:53 local, `mux.multi.toml`; logs `logs/N*-20261210-035408.jsonl`). VARA 4.9.3 (N0CALL) and 4.9.2 (N1CALL), Mercury on both; N0CALL's TX modem VARA throughout, N1CALL's switched on the page. Watched with a poller on `/api/status` (0.5 s) and checked in the logs:

  | Test | On VARA | On Mercury |
  |---|---|---|
  | Call answered on the modem it came in on | N1CALL → N0CALL 04:18 (answering 2 s after the call, connected 04:18:23/24); N0CALL → N1CALL 04:25, answering CQ, **N1CALL answered on VARA while its TX modem was Mercury** | N1CALL → N0CALL 04:20: **N0CALL answered on Mercury while its TX modem was VARA** (answering 4 s after the call, connected 04:20:35/40) |
  | Other modem during the session | `LISTEN OFF` from the call (or our `CONNECT`) to the end on both stations | Same |
  | PTT during the session | Only VARA (N1CALL 04:25-04:29: 32 `PTT ON`, all VARA) | Only Mercury |
  | C1 chat, D1 disconnect | Chat both ways; disconnect 04:19:46 → both Idle by 04:19:57 (the called side told 3 s after, as VARA does) | Chat both ways (F16 `BUFFER` estimates as expected); disconnect 04:22:09 → both Idle 04:22:22 |
  | B1 CQ (`CQFRAME <call>-4`, twice 10 s apart) | Not sent separately (N0CALL answered N1CALL's CQ by calling) | N1CALL 04:25:13 and :23, 3.7 s on air each; **heard on N0CALL's Mercury (not its TX modem)** `SN 16.2`/`16.1`, passed to VarAC, N0CALL stayed Idle |
  | E1 KISS broadcast | N0CALL 04:30:49, 42 B, `BITRATE (2)`, 11.5 s on air; **received byte-exact on N1CALL's VARA (not its TX modem)** | N1CALL 04:30:08, 37 B, mode 103 (31 bps), 26.6 s on air; **received byte-exact on N0CALL's Mercury** |
  | E4 beacon (`CQFRAME <call>-9`, one frame) | N0CALL 04:31:05, 5.5 s; heard on N1CALL's VARA, `SN 15.2` | N1CALL 04:31:29, 3.7 s; heard on N0CALL's Mercury, `SN 15.2` |
  | Pause and guard | The other modem got `LISTEN OFF` in the same millisecond as our CQ/beacon/broadcast went to the TX modem, and `LISTEN ON` **3.0 s** after `PTT OFF` (from the logs, every time) | Same |

  No modem keyed while another held a session; no data-loss, watchdog or other warning counters. Two things seen: (1) while our own TX modem transmits, the station's other modem hears it and reports `BUSY ON/OFF`, which the mux relays to VarAC (open question 2, 9); no harm seen. (2) Mercury still sends KISS broadcasts at 31 bps (as in 7.2), so a one-frame broadcast holds the other modem off for about 30 s.

### 7.4 Phase 4 as built so far (2026-12-10): the page and saving

- **Page:** `/config` (link "Configuration" on the status page). One card per `[[station]]`: name, VarAC command and KISS ports, TX modem at start-up, relisten guard. One card per modem: name, type, host, command/data/KISS ports (data shows "command + 1" when blank), program with **Browse…**, arguments, Enabled, Listen for calls, Start with the mux (used from phase 5, 7.5). Mercury modems show their fix-ups read-only (edit them in the file). Add, remove, move up/down; Save; Discard changes; a warning before leaving with unsaved changes.
- **Save** (`POST /api/config`): edits the file with `toml_edit`. Existing stations and modems are found by their name as loaded (renames work); each modem keeps its table, so its comments, fix-ups and any other keys go with it when it is moved. A changed value keeps the comment after it; a key left at its default isn't added; a cleared optional key is removed. New modems are indented like their neighbours. The file's line endings (CRLF here) are kept. The result is loaded and checked exactly as at start-up (ports used twice, unknown TX modem, no enabled modem …); if it fails, nothing is written and the page shows why. Otherwise the old file is copied to `<name>.<UTC yyyymmdd-hhmmss>.toml.bak` and the new one written through a temporary file. Saving an unchanged form writes nothing. Stations can't be added or removed on the page; an old `[[instance]]` file is shown as not editable.
- **Test connection** (`POST /api/config/test`): opens the command, data and KISS ports, sends `VERSION` and shows the reply (2 s). For a modem the running mux already uses (same host and command port) it does **not** open a second connection (VARA takes one client per port); it shows the mux's own state and `VERSION` answer instead.
- **Browse…** (`POST /api/config/browse`): a Windows file dialog (PowerShell, on top) on the PC running the mux; the chosen path goes into the field. Nothing is started.
- **Guards:** every `/config` and `/api/config*` route answers only connections from this PC (loopback), even if `[web] listen` is opened to the network; POSTs need `X-Mux: 1`; the Host check applies as before.
- **Not yet:** the running mux doesn't change until it is restarted (the page says so). Applying without a restart, VarAC staying connected, is the next step of phase 4.
- **Checked:** 113 unit tests (6 new: an unchanged form writes the same file in CRLF and LF; a change keeps comments and line count; add, remove and reorder modems with comments moving along and the new one indented; port clash, unknown TX modem and a missing station refused; station and modem rename; backup name), clippy clean. A test copy on spare ports (web 8089) with a fake modem: read, Test connection (fake modem: three ports open and its `VERSION`; a port the test mux holds: not reopened; nothing listening: refused), 403 without `X-Mux` and with a wrong Host, save with reorder + new disabled Data2G + port change (diff as expected, backup written), a port clash refused with the reason (422), an unchanged save writing nothing, and the page's script run under Node against it (render, edit, add, test, refused save, save). Browse not tried (it opens a dialog on the desktop).

**Callsigns (2026-12-11):** a toolbar at the top of the page lists the callsigns (`[[station]]`s, disabled ones struck through) with **+ Add callsign** (a new `N<n>CALL` with VarAC ports 100 above the highest in use, KISS +1, and one VARA modem on the next free hundred, e.g. 18700) and **Delete callsign** (pick one, click twice; not the last). Each callsign's section has **Enable / Disable**: `enabled = false` keeps the station in the file but the mux doesn't run it (its ports aren't checked until it is enabled again); the last enabled callsign can't be disabled. Saving checks that names are unique and at least one callsign is enabled. Existing stations keep their comments when others are added, deleted or reordered; a new one starts after a blank line with its modems indented like the others. Checked: 122 unit tests (2 new: a disabled station isn't run, duplicate and no-enabled refused; add/delete/disable through the save, comments and indentation), and the page's own script driven in jsdom against a test mux: disable, add, delete (two clicks), save, reload, file and backup as expected; the API refuses all-disabled, a duplicate name and no stations (422).

**Restart button (2026-12-11):** **Restart multiplexer** in the page's footer (two clicks; with unsaved changes the second click says they will be lost). `POST /api/restart` (this PC only, `X-Mux: 1`) first loads the file: if it doesn't load, nothing happens and the page shows why (422). Otherwise the mux stops every station and the web UI and starts them again from the file **in the same process and console** (`main.rs`: `run` in a loop); the log level is kept from the first start. VarAC's links drop for a moment (after a restart change each VarAC's bandwidth once, as for any mux restart); the modem programs keep running, and "Start with the mux" skips them because their ports answer (the Program column then shows "running", not "started by the mux"). The page waits until `/api/status` shows a new start time, then reloads itself (30 s limit; if the new file moves or turns off the status page it says where it went instead). Each station's listener, connection and modem tasks now belong to the station (a `JoinSet`), so stopping it closes all its sockets; ports are bound with a 5 s retry after a restart. Checked: the page's script in jsdom against a test mux with a fake VarAC and a fake modem started by the mux: reloaded 0.8 s after the click, VarAC's link dropped and it reconnected to the new run, the modem was not started again; a file that doesn't load (port clash) refused with the reason and the mux kept running; no `X-Mux` 403; two restarts in a row.

**Modem versions (2026-12-11):** the mux now sends `VERSION` to **every** modem when it connects to it, the TX modem included (before, the TX modem's version was only known once VarAC asked). The answer is kept for the pages and isn't passed to VarAC; VarAC's own `VERSION` questions are counted, so VarAC still gets its answer when both ask at once (VarAC's first), and an answer after the mux stopped waiting (`SWALLOW_WINDOW`) goes to VarAC. Shown on the status page in a new **Version** column (one-modem stations: "Version …" in the links row; "asking…" while connected without an answer) and on the configuration page under each modem's name ("Version: VARA HF v4.9.3", "not connected", "not running in the mux (restart to use it)", or for a modem added on the page "known after saving and restarting"), refreshed every 3 s without touching the form. Replays of old logs now show one more `VERSION` to the TX modem at each modem connect. Checked: 123 unit tests (1 new: the TX modem's answer kept from VarAC, VarAC's own question answered, both at once, a late answer), and on a test mux with a fake modem and a fake VarAC: VarAC got nothing unasked and one answer to its own `VERSION`; both pages rendered by their own scripts in jsdom show the versions as above.

**Program versions (2026-12-11):** Mercury's answer to `VERSION` is always `VARA version 4.9.0 registered` (every Mercury answer in the 61 bench logs), so it doesn't tell which Mercury it is. At start-up the mux now reads, in the background, the version of each modem's `program` (paths from the config file only): for Mercury it runs `mercury.exe -V` beside `mercury-ui.exe` (`Rhizomatica Mercury Version 1.9.24 (git 1b13fab1)`; it prints and exits without reading `mercury.ini`, at most 5 s, no window), for the others it reads the file's Windows version information (`VARA HF Modem 4.09.0003`; `mercury-ui.exe` has none). In `/api/status` as `programs[].file_version`; logged ("Mercury program version: …"). The pages show Mercury's real version first with "reports: VARA version 4.9.0 registered" under it, and for the other modems the reported version with "program: …" under it; the Version column now wraps instead of cutting the text. Checked: 124 unit tests (1 new: version from a Windows program file, a missing file, and this bench's Mercury), and a test mux pointing at this bench's VARA 4.9.3 and Mercury programs (not started): both pages showed `VARA HF Modem 4.09.0003` and `Rhizomatica Mercury Version 1.9.24 (git 1b13fab1)`.

**Build and dashboard port (2026-12-11):** `build.rs` stamps the git commit the program is built from (short hash, `+changes` if `src`, `Cargo.*` or `build.rs` differ from it, and the commit date); `/api/status` has `commit` and `commit_date`, and both pages show "Version 0.1.0 · commit 22e507e (2026-12-10)" in the footer (the commit linked on GitHub) and the hash in the status page's header. The configuration page has a **Dashboard** card: the address `[web] listen` uses, its port editable, and **Apply port** (`POST /api/config/web`, this PC only, `X-Mux: 1`). The new port is checked against every VarAC and modem port and **opened first**; if it can't be (in use, not allowed) nothing changes and the page says why. Then `[web] listen` is saved with a backup (a comment after it naming the old address is updated), the pages are served on the new port and the old one closes 2 s later; VarAC and the modems aren't touched. The page waits for the new address to answer and opens itself there; it asks to save or discard other changes first. Checked: 125 unit tests (1 new: port checks against VarAC and modem ports, the save with its comment and backup, a file without `[web]`), and on a test mux with the page's own script in jsdom: VarAC's port refused (422), a port held by another program refused (409), no `X-Mux` 403; moving 8089 → 8095 opened the page at the new address 0.1 s after the click, 8089 closed 2 s later, VarAC's port stayed open, same run; the build line shown on both pages.

**Colour scheme (2026-12-11):** the Dashboard card on the configuration page has **Colour scheme**: System (follows Windows, the old behaviour), Light, Dark, or Night (dim red on black, for the shack at night). Picking one shows it at once and saves `[web] theme` (`POST /api/config/theme`, backup as usual; with no file yet, kept until restart). Every page is served with `data-theme` set from it, so there's no flash of the other scheme; pages already open elsewhere take it on their next load. **Since 2026-12-26** it is a list in the menu bar of every page instead, and another device keeps its own choice in a cookie.

### 7.6 Setup wizard (2026-12-11)

`/wizard`, linked from the configuration page's header: four steps.

**No configuration file:** when the file given with `-c` (default `mux.toml`) isn't there, the mux starts with no stations, serves its pages on 127.0.0.1:8088 (`/` and `/config` redirect to `/wizard`) and opens the wizard in the default browser (`MUX_NO_BROWSER=1` skips that). The wizard's last step restarts the mux from the file it saved, in the same process.

1. **Callsign**, checked as you type and again by the mux (`wizard::callsign`): 3 to 7 letters and digits; the last digit is the call area digit, with 1 to 4 letters after it and a 1 to 3 character prefix with a letter before it (N2CALL, VE3XYZ, 2E0ABC, 9A1AA, 3DA0XY). `/P`, `-1` and the like are refused. **The file to save in** is required: a name ending in `.toml`, in a folder that is there; a name without a folder goes next to the running mux's file. A new file gets `[log]`, `[web]` (the address the page is on now) and the station; a file that is there gets the station added, with a backup. If it isn't the file the mux runs from, the last step restarts the mux from it and says to start it with `-c` that file from then on.
2. **Modems**: tick VARA, Mercury and/or Data2G and pick each program, from a list of the programs found one folder down in `C:\`, Program Files, Program Files (x86) and `%LOCALAPPDATA%\Programs` (`VARA.exe`, `VARAFM.exe`, `mercury-ui.exe` or `mercury.exe`, `data2g-gui.exe`, `data2g-web.exe`; those another station uses are marked), or with Browse. "Start it with the mux" per modem (on for Data2G).
3. **Check** (`POST /api/wizard/plan`, nothing written): the ports, and what changes in each modem's own settings file. Ports are free in the mux's file and on the PC (can't be bound, or something answers): VarAC from 8300/8100 in steps of 100/1, modems from 18300 (data +1) and KISS from 18100. **VARA**: `VARA.ini` (`VARAFM.ini`) next to the program, `[Setup]` `TCP Command Port`, `KISS Port`. **Mercury**: `mercury.ini`, `[main]` `arq_tcp_base_port`, `broadcast_tcp_port`, and a new `ui_port` if another station's Mercury has the same one. **Data2G**: `--command-port`, `--kiss-port` (and `--web-port` from 8480 for `data2g-web`) in the modem's `args`, so the mux must start it. A modem whose current port answers is taken to be running and its file isn't changed (it would write its settings back when it closes); the page says to close it or set the ports by hand. A program another station uses is refused (each callsign needs its own copy). A callsign in the file already is set up again only if ticked, keeping its VarAC and modem ports.
4. **Apply** (`POST /api/wizard/apply`): the mux's file is checked first (a refusal changes nothing), then each settings file is copied (`VARA.ini.20261211-053341.bak`) and changed, then the station is added to the mux's file with a backup. The page lists what is still to do (VarAC's ports, anything by hand) and has **Restart the multiplexer now**.

Checked (file to save in, start without a file): the unit test also makes a new file named relative to the running one and refuses an empty name, `mux.txt` and a missing folder; started with `-c` a missing `mux.toml` (`MUX_NO_BROWSER=1`), `/` and `/config` redirected to the wizard, which showed its welcome, refused no name, `mux.txt` and a missing folder, wrote a new `mux.toml` (CRLF, loads), and its Restart brought the mux up with the N2CALL station 0.8 s later. Earlier: 128 unit tests (3 new: callsigns, INI changes keeping everything else, plan and apply with a port in use, a running modem, a second run, another callsign taking a station's program); on a test mux with the page's script in jsdom and fake program folders: bad callsigns refused, 18 programs found here, ports skipped where this PC's VARA, Mercury and mux already listen, Mercury (sharing the real `mercury.ini`'s port 18500, which answers) left alone, `VARA.ini` changed in one line with CRLF kept, the station written, the second run asking to replace, another callsign refused N0CALL's VARA.

### 7.5 Phase 5 as built (2026-12-11): starting the modems

- **What can be started:** every enabled modem with a `program` in the configuration file the mux loaded (`src/launcher.rs`). A web request names only the station and modem, never a path. A program saved on the configuration page later is used after the mux restarts, like the rest of the page's changes.
- **At start-up,** before the stations open their modem links, each modem with `start_with_mux = true` is started unless something already answers on its command port (a 1 s connection test). Skipped ones are logged ("B not started: something already answers on its command port 19310").
- **Start button** (status page, Program column of the modem table; on a one-modem station, in the links row): shown when the mux isn't connected to the modem and the program isn't running. `POST /api/instances/<station>/modems/<modem>/start`, from this PC only, with `X-Mux: 1`. Refused (409, reason in the event log) when the program the mux started is still running, the mux is connected to the modem, or something answers on its command port. A modem on another host (not 127.0.0.1/localhost/::1) is refused: start it there.
- **How it is started:** the arguments are passed exactly as written in `args`; the working folder is the program's folder (VARA and Mercury keep their INI beside the program); its own console and process group, so Ctrl-C or closing the mux's window doesn't reach it; outside the mux's Windows job when the job allows it.
- **Afterwards:** the event log says when the mux reaches the modem ("A is up: connected 1 s after starting it"), warns if its command port still doesn't answer after 60 s, and reports an exit ("A exited (code 1) after 28 s; not restarted"). **A modem that exits is never restarted** (A6), and **stopping the mux leaves the modems running.** The Program column shows: started by the mux / started N s ago, port not answering yet / running / exited (code N) / couldn't start (reason in the tooltip) / not running, with the program path in the tooltip.
- **Not handled:** Mercury's sound devices (the INI keys `Start-Mercury.ps1` clears) are not cleared before the mux starts Mercury; a `.bat` as `program` works, but the mux then tracks the batch file, not the modem, so the column says "exited" while the modem runs (the link state is still right). A modem that is starting but not yet listening, started by something else, isn't detected: Start would start a second copy.
- **Checked:** 120 unit tests (7 new. Six for the launcher: no program, port already answering, another host, missing program, start / second start refused / exit code reported (whoever notices the exit first), loopback hosts. One for phase 4: keys added to an existing modem are indented like its other keys), clippy clean. Test mux on spare ports (web 8089, `generic-vara` fake modems under `pythonw`): A (`start_with_mux`) started and reached in 1 s; B (`start_with_mux`, already running) skipped; C (no `start_with_mux`) started by the API; 403 without `X-Mux`, 409 for a running or connected modem, 404 for an unknown one; A killed: "exited (code 1)", link warnings, Start again worked. Ending the mux with TerminateProcess (Task Manager's End task) and with a console break (Ctrl-C) left A and C running. The page's script run under Node against the live status and made-up states (all six labels, Start shown only when not connected and not running, warning colour on exited/failed, one-modem card). Not yet tried with VARA or Mercury.

## 8. Tests

- **Unit tests** with fake modems: routing tables 3.1/3.2, `BUSY` combining (two modems going on and off in every order), the arbiter (simultaneous `PENDING`s, a modem dropping mid-session, a TX change during a session), config load and save.
- **Replay:** today's logs replayed through a station with one modem must give byte-identical output to VarAC.
- **Bench:** two stations, each with VARA and Mercury on the shared Voicemeeter buses (section 4). The part 2 tests that matter most for switching: A1/A7 (start-up, VarAC reconnect), B1/B2 (CQ), C1/C6 (connect, chat), D1/D3/D7/D8 (disconnects), E1/E4/E5 (broadcast, beacon, ping), each run with the call arriving on each modem.

## 9. Open questions

**Answered 2026-12-02:**
- **Data2G's interface:** a VARA-compatible TNC on command/data/KISS ports, with extensions VarAC doesn't use ([repository](https://github.com/arodland/Data2G), [user's guide](https://github.com/arodland/Data2G/blob/master/docs/user-guide.md)). Section 2.1.
- **PTT:** VarAC does CAT through FLRIG and keys the radio; the modems defer to it. Section 3.5.

**Still open:**
1. **Which `VERSION` should VarAC see** when the TX modem isn't VARA? Passing the modem's own answer is honest (VarAC then names it in `<VER>`); a fixed `VERSION VARA HF …` would be safer if VarAC ever checks it.
2. **`BUSY` during our own session:** should `BUSY` from the idle modems still reach VarAC while a QSO is up on another modem? The requirement says every `BUSY` is relayed; VarAC may hold back its own sending while it sees `BUSY`, which could slow the QSO. Check on the bench in phase 1. **Seen 2026-12-10 (phase 3 check):** during our own CQ, beacon or broadcast the paused modem hears our signal and reports `BUSY` (e.g. N1CALL's VARA during its Mercury CQ), relayed to VarAC; nothing went wrong, and it cleared within a second or two of `PTT OFF`.
3. **Bandwidth:** VarAC's `BW500/2300/2750` means different things per modem (Data2G also has 1200, and treats 2750 as 2300). Send it as is, or map it per modem?
4. **CQ in several modes:** should a CQ go out on every listening modem in turn (as Trimode scans), or only on the TX modem? This plan sends it on the TX modem only.
5. **Mercury's `REGISTERED`/`ENCRYPTION`** lines differ from VARA's (A1). Check VarAC is happy when Mercury or Data2G is the TX modem from start-up. **Data2G, 2026-12-12:** VarAC works, but logs "Failed to read VARA version" at every start: it reads only VARA's own wording. F22 (docs/07 G15) tells VarAC `VERSION VARA HF v4.9.3` for Data2G and Mercury (operator's decision; this also answers question 1). **Passed on the bench with Data2G** (no error). **Mercury, 2026-12-12:** VarAC started cleanly with Mercury as TX (F22 version, Mercury's `REGISTERED` lines, `TUNE -15`), then called N1CALL and connected. **Answered.**
6. **Design confirmed 2026-12-12:** VarAC does all rig control; the modems never key the radio themselves. **Mercury, 2026-12-12:** N1CALL's Mercury (not its TX modem, so Trimode) answered N0CALL by itself: `PENDING` 11:46:34.6, `PTT ON` 11:46:35.4 with no command from VarAC, passed to VarAC, and **N1CALL's VarAC showed PTT** (operator). **Data2G, 2026-12-12:** N0CALL called N1CALL on Data2G and **N1CALL's VarAC showed PTT** when its Data2G answered (operator). **Answered** for both. **Does VarAC key reliably from `PTT` lines** when the `PTT ON` comes from a modem answering on its own, with no command from VarAC just before? On VARA it does today (B2, C1: the called station's VARA answers by itself); check with Mercury and Data2G.
7. **Data2G holds KISS broadcasts during a session and on a busy channel** (up to 60 s). VarAC may expect a broadcast to go out at once; check E1/E2 on Data2G. **Decided 2026-12-12:** acceptable; noted in the user guide's known issues (docs/07 G16).
