# MODEM73: test plan

> **Callsigns in this document are placeholders**, as in docs/02: the two bench stations are
> N0CALL and N1CALL.

Issue [#3](https://github.com/VikingNation/modem-multiplexer-public/issues/3), step 3: how to
test MODEM73 for use with VarAC through the mux, based on the VarAC baseline tests
([docs/02](../02-varac-baseline-tests.md)) and the cross walk
([`command-crosswalk.md`](command-crosswalk.md)). Steps 4-6 run it: on the bench, then on
the air with the MODEM73 developer.

Status: draft, 2026-12-14. Nothing has been run yet.

## 1. Why this plan differs from the other modems' runs

Mercury, VARA and Data2G were each tested by putting the mux, with every fix-up off, between
VarAC and the modem and recording both ends (docs/02, section 2). **That can't be done with
MODEM73 yet:**

- VarAC only starts with a VARA command port, and MODEM73 has none (crosswalk, section 2).
  So VarAC can't be pointed at MODEM73 directly, even to record it.
- The mux has no MODEM73 link yet: it opens command, data and KISS ports and speaks VARA's
  text lines (crosswalk, section 2).

So the plan has two halves:

1. **MODEM73 on its own (groups P, K, S),** driven by a small test client over its KISS and
   control ports. This checks what steps 1 and 2 read from the source, before any mux code
   is written, and gives the numbers the link needs (timings, sizes, status lines).
2. **VarAC through the mux (groups V, T),** once a first MODEM73 link exists (option 1 in the
   crosswalk, section 7: KISS traffic only). These are the docs/02 tests that can work, plus
   checks that the ones that can't (CQ, calls) fail cleanly.

Then group **R** repeats the key tests on the air with the MODEM73 developer (step 4).

## 2. Bench and recording

| | |
|---|---|
| **MODEM73** | The Windows port (modem73-win, v2.5.0 or later), one per station, headless (`--headless`), each with its own `--config` file, KISS port, control port and sound devices. Note the version from `get_ui_state`. If the Windows port misbehaves, repeat the failing test with upstream MODEM73 under WSL, as its README recommends, to tell a port problem from a MODEM73 one |
| **Ports** | Suggested (any free ports will do): N0CALL KISS 18104, control 18173; N1CALL KISS 18105, control 18174 (`-p` and `--control-port`) |
| **Audio** | The Voicemeeter loopback used for the other modems: N0CALL VM OUT B1 in / VM IN 2 out, N1CALL VM OUT B2 / VM IN 1. Noise generator at -30 dBFS unless the test says otherwise. Faders at 0 dB |
| **PTT** | `--ptt none` on the bench (no radio). On the air (group R), the station's own PTT |
| **Mode** | MODEM73's default (OFDM QPSK 1/2, normal frames) unless the test says otherwise. CSMA on (default, `threshold`) |
| **Groups P, K, S** | **The test client** (prerequisite, section 3) logs every byte on both KISS ports and every control-port message, with millisecond timestamps, to `logs/modem73/<UTC>.jsonl` in the mux's log format, so the logs can be read the same way. Also keep MODEM73's console output (`-v`) |
| **Groups V, T** | The mux with the MODEM73 link, recording as in docs/02 (`logs/baseline/`), **with control-port messages in the traffic log** (a requirement on the link) |
| **Notes for each test** | As docs/02: test ID, local start time, what each window showed, screenshots of anything unusual |

## 3. Prerequisites

1. **Test client** for groups K and S. It has to: connect to a MODEM73's KISS and control
   ports; send a given KISS frame (any command byte, from a hex file or a recorded VarAC
   frame); send control commands; poll `get_status` every 100 ms; and log everything as
   above. A small addition to the mux (a `--modem73-probe` mode) or a separate script; to be
   decided when it's built.
2. **VarAC frames to send:** copied byte for byte from the baseline logs:
   the E1 broadcast (VARA run, 41 B), the E2 150-character broadcast (171 B), the C13 `<SMP>`
   notice (26 B), the E7 Pathfinder request `^N1CALL` (25 B) and its `«R-02»` reply.
3. **For groups V and T:** the MODEM73 link (crosswalk option 1), built in step 6 far enough
   to answer VarAC's start-up and carry KISS frames, with every MODEM73 fix-up switchable
   (as `mux.baseline*.toml` turns the others off).
4. **For group R:** a second station run by the MODEM73 developer (or another tester), and a
   peer-to-peer frequency agreed in advance (section 8).

## 4. Group P: setting up (each station on its own)

| ID | Test | Steps | Look for | Pass if | Pri |
|---|---|---|---|---|---|
| P1 | Runs headless on Windows | Start one MODEM73 with `--headless`, its ports and sound devices | Start-up messages; KISS and control ports listening | Both ports answer within 10 s; no errors | P1 |
| P2 | Two on one PC | Start N0CALL's and N1CALL's, each with its own `--config`, ports and devices | Whether either takes the other's settings file, ports or devices | Both run; each keeps its own settings after a restart | P1 |
| P3 | Control port basics | `get_status`, `get_config`, `get_ui_state` | Every field in `modem73-commands.md` 4.2, including the undocumented `tx_queue` and `version` | All present; record the version | P1 |
| P4 | Settings from the command line | Start with `--callsign`, a mode and `--tx-level`, then `get_config` | Whether the command line wins over the settings file | Values match the command line | P2 |

## 5. Group K: KISS port (test client, both stations)

| ID | Test | Steps | TX side | RX side | Pass if | Pri |
|---|---|---|---|---|---|---|
| K1 | Data frame `0x00` | N0CALL sends the E1 payload as `C0 00 … C0` | Time from frame to `ptt_on` true, time on air, `tx_queue` | Frame on KISS: command byte, payload, time after the sender's PTT off | **Byte-exact, command `0x00`**; times recorded | P1 |
| K2 | **VarAC's `0x01` frame** | N0CALL sends the E1 frame exactly as VarAC does, `C0 01 … C0` | Whether anything is keyed; MODEM73's console | Anything received | **Confirms the crosswalk: nothing sent, no error** (if it *is* sent, the rewrite isn't needed) | P1 |
| K3 | `0x02` frame | As K2 with `C0 02 … C0` | As K2 | As K2 | As K2 | P3 |
| K4 | VarAC's longest broadcast | Send the 171-byte E2 frame (as `0x00`) in: OFDM default; ROBUST `RDM-1200`; ROBUST `RDM-1200S` with fragmentation off; the same with fragmentation on | Frames on air, time on air | Bytes received | Complete in the first two and the last; **cut to 170 B in the third** (as the source says), with only a console warning | P1 |
| K5 | Directed frames and UTF-8 | Send the C13 `<SMP>` and E7 `«R-02»` frames | | | Byte-exact (UTF-8 intact) | P1 |
| K6 | Back-to-back frames | Send 5 different frames at once | `tx_queue` counting down, one keydown or several, total time | Order and completeness | All 5, in order | P2 |
| K7 | Every mode family | Repeat K1 with TX set to an OFDM, a ROBUST and an MFSK mode (`set_config`); N1CALL left on its default | Time on air for each | Whether N1CALL decodes each without changing its own mode | All three received (the receiver decodes every family at once) | P1 |
| K8 | Two KISS clients | Connect a second client to N1CALL's KISS port, then K1 | | Whether both clients get the frame | Both do (the mux and another program could share a MODEM73) | P3 |
| K9 | MODEM73's own text message | Send a message from MODEM73's own UI on N0CALL (TUI, not headless) | | What N1CALL's KISS client gets | Record the bytes (`M73:<call>:<text>`): the link has to keep these from VarAC | P2 |
| K10 | Probe | Send a probe from N0CALL (`send_probe`) | | KISS client and control events on N1CALL | **No KISS frame, but an `rx_frame` event** (the source says so) | P3 |
| K11 | Weak signal | K1 with N1CALL's input fader stepped down until frames are lost, in an OFDM and a ROBUST mode | | `rx_frame` SNR of the last good frames; what a lost frame gives (nothing? an event?) | Record the SNR where each mode fails | P2 |

## 6. Group S: control port as the source of VarAC's status lines

These give the numbers the link needs to make `PTT`, `BUSY`, `SN`, `BITRATE` and
`PENDING`/`BUFFER` lines (crosswalk, section 4).

| ID | Test | Steps | Look for | Pass if | Pri |
|---|---|---|---|---|---|
| S1 | PTT from `ptt_on` | During K1, poll `get_status` every 100 ms; record the audio on the loopback at the same time | Delay between the audio starting/stopping and `ptt_on` changing | Within 200 ms (good enough for VarAC's `PTT` lines) | P1 |
| S2 | `rx_frame` before the KISS frame | During K1/K6, on N1CALL | Order and gap between each `rx_frame` event and its KISS frame; `seq`; `snr`, `mode` | **Event always first**, so the link can send `SN` before the frame | P1 |
| S3 | `channel_state` as BUSY | On N1CALL: (a) noise only for 5 min; (b) N0CALL's MODEM73 sending; (c) a VARA signal; (d) a Data2G signal; (e) voice or a tone | When `channel_state` is `"rx"`, and for how long | `"rx"` for (b); record (a), (c)-(e): VARA's own `BUSY` fires on noise (docs/02 A5), so compare | P1 |
| S4 | `tx_queue` | During K6 | Count at each poll | Counts down to 0 as frames go | P2 |
| S5 | Mode names for `BITRATE` | During K7 | `mode` strings in `rx_frame`; `modulation`/`code_rate`/mode in `get_config` | Every mode named; make the table for `BITRATE` levels (as F21 for Data2G) | P2 |
| S6 | Settings changes | `set_config` a mode while idle; then while sending | `config_changed` event; whether a frame in progress is affected | Event sent; frame in progress unaffected | P3 |
| S7 | Connections lost | Close and reopen the test client's control and KISS connections; then restart MODEM73 under the client | Whether MODEM73 keeps running; what the client sees; frames received while it was gone | MODEM73 unaffected; the client can reconnect at once | P2 |

## 7. Group V: VarAC through the mux (needs the MODEM73 link)

The docs/02 tests that the crosswalk (section 6) says can work, with the expected result from
it, and the ones it says can't, to make sure they fail cleanly. **Run first with the link's
fix-ups off** (recording only, as the other modems' baselines), **then on**.

| ID | docs/02 test | Expected (crosswalk) | Look for | Pass if | Pri |
|---|---|---|---|---|---|
| V-A1 | VarAC connects to the modem | Emulated start-up | Every start-up command and the mux's reply; `REGISTERED`, `VERSION` | VarAC starts with no error and shows the modem ready | P1 |
| V-A2 | Bandwidth change | `OK` | `BW…`; whether MODEM73's mode changes (if the link maps it) | No error | P2 |
| V-A5 | Idle 5 minutes | `IAMALIVE` from the mux; `BUSY` from `channel_state` | Lines to VarAC while idle | No false `BUSY` storm; VarAC stays connected | P2 |
| V-A6 | MODEM73 restarts under VarAC | Link reconnects | What VarAC sees; how long until the modem is back | VarAC carries on without a restart | P2 |
| V-A7 | VarAC restarts | Link replays its state | VarAC's start-up again | As A1 | P3 |
| V-A8 | Busy channel | `BUSY` from `channel_state`; MODEM73's CSMA | Whether a broadcast waits | No transmission over the other signal | P2 |
| V-E1 | Broadcast | `0x01` → `0x00` to MODEM73, `0x00` → `0x01` back | Frame both ends, `SN`, `BITRATE`, timing | **Shown on the other VarAC, byte-exact**; also try with the RX rewrite off, to learn whether VarAC accepts `0x00` | P1 |
| V-E2 | Longest broadcast | Complete in most modes | As K4, through VarAC | All 150 characters shown (or the mux's warning, in `S` modes without fragmentation) | P1 |
| V-E7 | Pathfinder | Request yes; reply to test | Whether N1CALL's VarAC answers with `«R-nn»`, with and without the link's `SN` | Request shown; **record whether the reply comes** (VARA: yes; Mercury: no) | P1 |
| V-E8 | Frame after VarAC reconnects | Delivered | As docs/02 | Shown | P2 |
| V-C13n | VMail-waiting notice | `<SMP>` is a KISS frame | Notice shown on N0CALL. (The pick-up needs a connect: do it on another modem in trimode, T4) | Notice shown | P2 |
| V-B1 | **CQ** | **Can't work** (`CQFRAME`) | What the link replies; what VarAC shows; whether anything is keyed | **Fails cleanly:** VarAC shows an error or nothing, doesn't hang, nothing keyed | P1 |
| V-C1 | **Call** | **Can't work** (`CONNECT`) | As V-B1; how long VarAC waits before giving up | As V-B1 | P1 |
| V-E4 | **Beacon** | **Can't work** (`CQFRAME`) | As V-B1 | As V-B1 | P2 |
| V-E5 | **Ping** | **Can't work** (connect to `-T`) | As V-B1 | As V-B1 | P2 |

## 8. Group T: trimode (MODEM73 with the other modems, through the mux)

| ID | Test | Steps | Look for | Pass if | Pri |
|---|---|---|---|---|---|
| T1 | MODEM73 listening beside VARA (or Data2G) | Both stations run VARA and MODEM73; VARA is the TX modem. N0CALL's MODEM73 is made to send a broadcast (TX modem switched, or the test client) | N1CALL's VarAC | The MODEM73 broadcast is shown on N1CALL while VARA stays ready | P1 |
| T2 | No keying over another modem | During a VARA (or Data2G) QSO between the two stations, queue a MODEM73 frame on N0CALL | Whether MODEM73 waits (CSMA) or keys over the QSO; also the mux's own TX hold-off | **No MODEM73 keydown during the QSO** | P1 |
| T3 | MODEM73 as the TX modem | Pick MODEM73 as TX on the status page; send a broadcast, then a CQ and a call | Where each goes: the broadcast on MODEM73; the CQ and call refused, or sent on another modem (as decided in step 5) | Matches the step 5 decision; nothing hangs | P1 |
| T4 | VMail notice and pick-up across modems | Park a VMail on N1CALL for N0CALL; the notice goes out on MODEM73, the pick-up connect on VARA | Notice and pick-up | Both work | P3 |
| T5 | Another program's traffic | A third MODEM73 (or N0CALL's TUI) sends `M73:` text messages and non-AX.25 frames | N1CALL's VarAC | **Not shown in VarAC** (filtered by the link) | P2 |

## 9. Group R: on the air with the MODEM73 developer (step 4)

**Peer-to-peer only,** with another operator, on an authorized frequency **away from the
Winlink RMS gateway and ACDS sub-bands**, as the ARSFI asks (see the user guide).

| ID | Test | Look for | Pri |
|---|---|---|---|
| R1 | K1 and K7 over the air: one frame each way in an OFDM, a ROBUST and an MFSK mode | Delivery, SNR (`rx_frame`), time on air; which modes the path supports | P1 |
| R2 | Interop: the developer on upstream MODEM73 (Linux), this station on the Windows port | Frames both ways, byte-exact | P1 |
| R3 | V-E1 and V-E2 with VarAC through the mux at this end; at the other end, VarAC through the mux too if the developer can, otherwise a KISS client receiving the frames | Delivery, what each end shows | P1 |
| R4 | V-E7 Pathfinder, if both ends run VarAC | Reply or not | P2 |
| R5 | Questions from steps 1 and 2 (`modem73-commands.md` 9, `command-crosswalk.md` 8) | The developer's answers, especially on ARQ | P1 |

## 10. Order of a run

1. **Bench, MODEM73 only:** P1-P4; K1, K2, K4, K5, K7; S1, S2, S3; then K6, K9, K11, S4, S5,
   S7; the P3 tests if there's time. About 2-3 hours.
2. **Review (step 5):** results against the crosswalk; confirm option 1 or change it; list
   the link's fix-ups.
3. **Bench, VarAC through the mux:** V-A1, V-A5, V-A2; V-E1, V-E2, V-E7, V-E8; V-B1, V-C1,
   V-E4, V-E5; then T1, T2, T3, T5. Fix-ups off first, then on. About 2 hours.
4. **On the air (step 4):** R1-R5, arranged with the developer.

## 11. Results sheet

Recorded as in docs/02 (section 5), one row per test run, in a results document for MODEM73
(as `03`, `04` and `07` are for the other modems).

| ID | Version | When (local), logs | What happened | Matches the crosswalk? | Detail (timings, bytes, lines) | Follow-up |
|---|---|---|---|---|---|---|
| | | | | | | |

## 12. What the results decide

- **K2** decides whether the KISS command-byte rewrite is needed (the crosswalk's biggest
  "translate").
- **K4/V-E2** decide whether the link warns about long broadcasts (as F17 for Mercury) or
  asks for MODEM73's fragmentation to be on.
- **S1-S5** decide how the link makes `PTT`, `BUSY`, `SN`, `BITRATE` and `BUFFER`, and how
  often it polls.
- **V-E1 with the RX rewrite off** decides whether VarAC accepts `0x00` frames.
- **V-E7** decides whether the link's `SN` is worth having for Pathfinder.
- **T2** decides whether MODEM73's CSMA is enough beside other modems, or the mux has to hold
  MODEM73's sends itself.
- **V-B1/V-C1/T3** decide what VarAC is told when it tries a CQ or a call on MODEM73.
- **R5** decides whether to wait for MODEM73's ARQ (crosswalk option 3) before going further.
