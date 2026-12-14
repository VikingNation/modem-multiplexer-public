# MODEM73: cross walk to VARA's TNC/KISS interface

Issue [#3](https://github.com/VikingNation/modem-multiplexer-public/issues/3), step 2: each
part of VARA's TNC/KISS interface that VarAC uses, against what MODEM73 offers
([`modem73-commands.md`](modem73-commands.md), step 1), and what the mux would have to do.
The VARA side is what VarAC was seen to use in the baseline tests
([docs/02](../02-varac-baseline-tests.md)) and what the mux already handles (`src/core.rs`).

Nothing here has been tried with MODEM73: it is the input to the test plan (step 3), and
each row marked "translate" or "emulate" is a test.

## 1. How to read the tables

| Mark | Meaning |
|---|---|
| **Direct** | MODEM73 does the same thing; pass it through |
| **Translate** | MODEM73 has it in another form; the mux converts (as the Mercury and Data2G fix-ups do) |
| **Emulate** | MODEM73 has nothing for it, but the mux can answer VarAC itself without the far station |
| **No** | Needs something MODEM73 doesn't have (a connected session, or a CQ frame); can't be done by the mux alone |

## 2. Ports

| VARA (what VarAC connects to) | MODEM73 | Mux |
|---|---|---|
| Command port (text lines, e.g. 8300) | **None.** Control port 8073 (length-prefixed JSON) | Emulate the command port to VarAC; drive MODEM73 through its control port |
| Data port (command + 1): session data | **None** (no sessions) | Nothing to connect to; VarAC's data connection stays idle |
| KISS port (e.g. 8100) | KISS port 8001 | Translate (section 5) |

**For the mux this is a new kind of modem link.** For every modem today the mux opens the
command port, the data port (command + 1) and the KISS port, and reads and writes VARA's
text lines on the command port (`src/proxy.rs`). MODEM73 needs a link made of its control
port (length-prefixed JSON, polled and with events) and its KISS port, with the mux making
the command lines VarAC expects.

## 3. Commands VarAC sends

| VARA command | VarAC uses it for (docs/02) | MODEM73 | Mark | What the mux would do |
|---|---|---|---|---|
| `VERSION` | start-up (A1); VarAC only accepts VARA's wording | `get_ui_state` → `version` (undocumented) | Emulate | Answer `VERSION VARA HF v4.9.3` as for Mercury and Data2G (F22); show the real version on the status page |
| `MYCALL <call> <call>-T` | start-up (A1) | `callsign` in `get_config` / `set_config` (one callsign; it goes out with each frame) | Translate | `set_config` `callsign` to the first call (or check it matches); reply `OK`, then `REGISTERED` as VARA does. The `-T` call is for ping, which can't work (E5) |
| `LISTEN ON` / `LISTEN OFF` | start-up (A1); answering calls | None (no calls to answer; MODEM73 always receives) | Emulate | Reply `OK`. KISS frames are received either way |
| `LISTEN CQ` | start-up (A1) | None | Emulate | Reply `OK` |
| `CHAT ON` | start-up (A1) | None | Emulate | Reply `OK` |
| `IGNOREKISSDCD ON` | start-up (A1) | None | Emulate | Reply `OK` |
| `BW500` / `BW2300` / `BW2750` | VarAC's bandwidth (A2) | Mode choice: 2400 Hz modes, or 600 Hz `RDMN` ROBUST modes | Emulate (or translate) | Reply `OK`. Whether `BW500` should switch MODEM73 to an `RDMN` mode is a step 5 decision (it narrows TX only; RX decodes all modes) |
| `TUNE ?` | start-up (A1, not always) | None | Emulate | Reply as Mercury does (`TUNE` + a value), or `OK`; to test what VarAC accepts |
| `CQFRAME <call>-<n> <bw>` | CQ (B1, `-1`/`-2`) and beacon (E4, `-9`) | **None** | **No** | Refuse (`WRONG`) or send it as a KISS frame only other mux stations understand (section 7) |
| `CONNECT <from> <to>` | calls (B2, C1-C16), ping (E5) | **None** | **No** | Refuse; VarAC times out the call |
| `DISCONNECT` | ending a session (D1-D6) | None | **No** (nothing to end) | Reply `OK` (no session exists) |
| `ABORT` | D7 | None | **No** | Reply `OK` |
| `CLEANTXBUFFER` | after a disconnect (D1) | None (the TX queue can't be emptied from outside) | Emulate | Reply as F12 does: `CLEANTXBUFFER BUFFEREMPTY` if `tx_queue` is 0, else `CLEANTXBUFFER FAILED` |

## 4. Lines VarAC expects from the modem

| VARA line | Meaning to VarAC | MODEM73 source | Mark | What the mux would do |
|---|---|---|---|---|
| `OK` / `WRONG` | command replies | (mux) | Emulate | As in section 3 |
| `REGISTERED`, `ENCRYPTION DISABLED` | sent by VARA after start-up | None | Emulate | Send them as VARA does (F10 already sends `UNENCRYPTED LINK`) |
| `IAMALIVE` | every 60 s | None (but the control connection being up is the same sign) | Emulate | Send every 60 s while the control port answers |
| `PTT ON` / `PTT OFF` | keydown | `get_status` `ptt_on` (**polled**: no event) | Translate | Poll a few times a second and send on each change |
| `BUSY ON` / `BUSY OFF` | channel busy (A5, A8) | `get_status` `channel_state` = `"rx"` (polled); `occupancy_pct` with CSMA | Translate | Send on each change of `channel_state` to or from `"rx"` (Mercury has the same gap, F6, still open) |
| `PENDING` / `CANCELPENDING` | VARA wraps its own KISS sends in them (E1, C13); also incoming calls | `tx_queue` going above 0 and back to 0, or `ptt_on` | Translate (optional) | Only for VarAC's KISS sends; VarAC doesn't seem to need them (Mercury sends none, E1) |
| `BUFFER n` | bytes queued (session data) | `tx_queue` (frames, not bytes) | Emulate | Only for sessions, which don't exist: not needed |
| `SN n` | SNR of the last frame heard (signal reports, Pathfinder) | `rx_frame` event `snr`, sent **just before** the KISS frame | Translate | Send `SN <snr>` to VarAC before passing the frame on, as F23 does for Data2G. May be what makes VarAC answer a Pathfinder (E7, see 6) |
| `BITRATE (n) r bps TX/RX` | speed shown in VarAC | `rx_frame` `mode` (e.g. `QPSK 1/2 N`, `RDM-600`); TX mode from `get_config` | Translate | As F21 does for Data2G: a table from MODEM73 mode to level and nominal rate |
| `CQFRAME <call>-<n> <bw>` | a CQ or beacon was heard (B1, E4) | **None** | **No** | Only from a mux-only KISS CQ (section 7) |
| `CONNECTED`, `DISCONNECTED` | session start and end | **None** | **No** | Never sent |
| `VERSION …` reply | VarAC's version check | (mux) | Emulate | See `VERSION` above |

## 5. KISS port

| Item | VARA (with VarAC) | MODEM73 | Mark | What the mux would do |
|---|---|---|---|---|
| VarAC → modem command byte | `0x01` (VARA's AX.25 frames); VARA also uses `0x02` (raw data) | Acts on `0x00` only; **`0x01` and `0x02` are ignored without an error** | Translate | Rewrite `0x01` (and `0x02`) to `0x00` going to MODEM73 |
| Modem → VarAC command byte | `0x01` (E1, byte-exact) | Always `0x00` | Translate | Rewrite `0x00` to `0x01` going to VarAC (whether VarAC needs it is a test; it also lets the mux's duplicate check (phase 3) match the same frame heard by two modems) |
| Payload | AX.25 UI frame: 18-byte header (8-byte address fields), `03 F0`, text (E1) | Carried as opaque bytes, no header added | Direct | Pass through |
| Longest frame | VarAC sends up to 171 bytes (150 characters, E2); VARA sends it all in several frames | OFDM: 256-6144 B. ROBUST: 510 B, or 170 B for `S` modes. Larger: split if `fragmentation_enabled`, else **cut** | Direct, or warn | Fits all but the ROBUST `S` modes. For those, turn fragmentation on in MODEM73, or warn as F17 does for Mercury |
| Directed frames | `<SMP>` VMail notice to one call (C13); Pathfinder reply `«R-nn»` (E7) | Same: any payload | Direct | Pass through |
| Frames that aren't VarAC's | (none seen) | MODEM73 text messages `M73:<call>:<text>` are delivered to KISS clients; other KISS programs on the same frequency may send anything | Translate (filter) | Pass only frames that look like AX.25 UI (as VarAC sends), so VarAC isn't shown other programs' traffic; to test what VarAC does with them |
| Delivery timing | 0.3-0.6 s after the sender's PTT off (E1, E8) | To measure | Test | |
| Receiving after VarAC reconnects | first frame delivered (E8) | Every KISS client gets every frame | Direct | |
| Busy channel | VARA holds off by itself | CSMA on by default (`threshold` mode) | Direct | Leave MODEM73's CSMA on |

## 6. VarAC functions (docs/02 test list)

| Test | Function | Through MODEM73 | Why |
|---|---|---|---|
| A1 | VarAC connects to the modem | **Yes, emulated** | Section 3: every start-up command can be answered by the mux |
| A2 | Bandwidth change | Yes, emulated | `OK`; mode mapping optional |
| A3 | Tune | Emulated (no tune signal) | MODEM73 has no tune command |
| A4 | Stop answering calls | Not applicable | No calls |
| A5 | Idle | Yes, emulated | `IAMALIVE`; `BUSY` from `channel_state` |
| A6, A7 | Modem or VarAC restarts | To design | The mux reconnects to MODEM73's control and KISS ports |
| A8 | Busy channel | Yes, translated | `channel_state`, plus MODEM73's own CSMA |
| B1-B3 | CQ, answering a CQ | **No** | `CQFRAME` and connect |
| C1-C16 | Calls and everything in a session (chat, files, VMail by connect, relay) | **No** | Connected sessions |
| D1-D9 | Disconnects | **No** | Connected sessions |
| E1 | Broadcast | **Yes, translated** | KISS command byte rewrite |
| E2 | Longest broadcast | Yes | Fits most modes (section 5) |
| E3 | Broadcast during a session | Not applicable | No sessions on MODEM73 |
| E4 | Beacon | **No** | `CQFRAME` |
| E5 | Ping | **No** | Connect to `<call>-T` |
| E6 | Inquiry | **No** | In-session tags |
| E7 | Pathfinder | **Request: yes. Reply: to test** | Both are KISS frames. On VARA the target answered, on Mercury it didn't; VARA gives an `SN` with the frame, so the mux sending `SN` from `rx_frame` (section 4) may be what's needed |
| E8 | Frame after VarAC reconnects | Yes | |
| C13 (notice only) | VMail-waiting notice `<SMP>` | **Notice: yes. Pick-up: no** | The notice is a directed KISS frame; picking the VMail up needs a connect |

**In short: through MODEM73 as it is, VarAC could send and receive broadcasts, Pathfinder
requests (and maybe replies) and VMail notices. CQs, beacons, pings and every QSO can't
work, because MODEM73 has no CQ frame and no connected sessions.**

## 7. Options for the mux (input to step 5)

1. **MODEM73 for KISS traffic only.** Add a MODEM73 link (control + KISS ports) that
   emulates VARA's command port as in sections 3-4, rewrites the KISS command byte, and
   refuses `CQFRAME` and `CONNECT`. In trimode it listens alongside the other modems, so
   VarAC hears MODEM73 broadcasts. As the TX modem it could carry only broadcasts; CQs and
   calls would need to go to another modem (or be refused). The least work, and useful on
   its own (broadcasts and Pathfinder on a new modem), but not what most VarAC users mean by
   "using a modem".
2. **The mux provides CQs and sessions itself, over KISS.** A CQ or beacon becomes a KISS
   frame in a mux-defined format, and a session becomes the mux's own ARQ (acknowledgements,
   retries, ordering) over MODEM73's frames. Both ends would need the mux: no other MODEM73
   program would understand it. A large piece of work, and it would compete with
   MODEM73's own ARQ when that arrives. **Not recommended.**
3. **Wait for MODEM73's ARQ.** Its 2.5.0 changelog announces an "integrated ARQ system".
   Once it has connect, disconnect and session data, most of the "No" rows above become
   "Translate", as for Mercury and Data2G.

**Suggested: option 1 now, so MODEM73 can be tried with VarAC's broadcast functions and
the link (status, `SN`, `BITRATE`, launcher) is in place; then option 3 when MODEM73's ARQ
is out.** Ask the developer first (step 1, section 9): if ARQ is close, its interface
decides how the link should be built.

## 8. Questions this adds for the MODEM73 developer

1. Will ARQ sessions come with a way to call a station by callsign and be told when it
   answers, and will session data use the KISS port, the control port, or a new port?
2. Would a CQ or presence frame with a callsign and a slot number (like VarAC's
   `CQFRAME <call>-<n>`) fit MODEM73's plans, for example as part of the presence tone?
3. Is there a way to tell a frame sent by another MODEM73 KISS program from one sent by
   VarAC through the mux, other than looking at the payload?
