# Modem multiplexer: design part 4, VARA baseline results

> **Callsigns in this document are placeholders.** The tests used two real stations; their calls
> are shown as N0CALL and N1CALL, and a station that doesn't exist as N9CALL. Message lengths and
> byte counts quoted here are from the original traffic (5-character calls), so a few differ by one
> from what the placeholders would give.
> The captures and logs referred to (`data/`, `logs/`) are kept locally and are not in this repository.

Run from 2026-11-23 to 2026-12-02, using the tests in [`02-varac-baseline-tests.md`](02-varac-baseline-tests.md). That file's results sheet (section 5) has the detail for each test, in the rows marked **VARA HF**. The Mercury run is summarised in [`03-mercury-baseline-summary.md`](03-mercury-baseline-summary.md).

**VARA HF is the reference.** VarAC was written for it, so what VARA does here is what every other modem behind the multiplexer should look like to VarAC.

| | |
|---|---|
| **Software** | VarAC V16.1.8 (two instances, N0CALL and N1CALL). **VARA HF v4.8.9** for A1-D3, **v4.9.2** from D4 (both stations), with D1 and D3 repeated on 4.9.2 to tie the two together. Both unregistered, default settings, 500 Hz bandwidth |
| **Bench** | Voicemeeter loopback with noise at -30 dBFS, faders at 0 dB unless stated. A clean link: VARA's `SN` about 15-24 on both data and control frames |
| **Recording** | `modem-mux -c mux.baseline.toml` with every fix-up off; logs `logs/baseline/*-20261124-044645`, `*-20261126-034915`, `*-20261126-045105`, `*-20261126-145946`, `*-20261129-142039`, `*-20261203-014605`, `*-20261203-024917` |
| **Tests done** | A1, A2, A5, A7; B1, B2; C1-C3, C6, C7, C9-C13; D1-D8; E1, E2, E4-E8; D1 and D3 again on 4.9.2 |
| **Tests skipped** | **A6**: restarting VARA hangs the Windows Audio service and takes the virtual sound cards down. A3 and A4 as on Mercury (no radio; no option in VarAC) |
| **Tests still open** | A8 (needs a third signal); the third-station tests (C14 relay); the P3 tests (E3, E9); D3 at -15 dB; data written **after** a `DISCONNECT` (D6 didn't cover it) |

## 1. How VarAC uses the modem

VarAC talks to VARA exactly as it talks to Mercury: the commands, data tags and KISS frames in [`03`, section 1](03-mercury-baseline-summary.md#1-how-varac-uses-the-modem) are the same. Differences seen only in the VARA run:

| What | Seen | Notes |
|---|---|---|
| **No `TUNE ?`** at start-up | A1, A7, every start-up | VarAC sent `TUNE ?` to Mercury, never to VARA |
| **No `CLEANTXBUFFER`** at all | whole run | Not after a disconnect, not during a send. So it isn't needed to cancel a send on VARA |
| **`<VER>` reply names the modem** | E6 | `VarAC V16.1.8 / VARA HF v4.9.2` (Mercury: `VarAC V16.1.8`). VarAC takes it from `VERSION` |
| **A Pathfinder's target answers** | E7 | KISS UI frame **addressed to the requesting station**, text `«R-nn»` (the last `SN`), sent 10 s after hearing `^<call>`. Shown in VarAC's Broadcast section. No reply on Mercury, perhaps because Mercury gives no `SN` with a KISS frame |
| **File transfer failure reply** | C10 | `<SFFA>` when VarAC's MD5 doesn't match (never needed on Mercury) |
| **An undelivered report is sent again** | D1 (4.9.2) | A link that dropped before `de N1CALL <R+25> <S:V>` arrived: on the next connection VarAC sent it together with the new report |
| **A parked VMail goes in the same write as the report** | C13 | `99 de N1CALL <R+16> <S:V>\r\n<SM>…`, 0.2 s after `CONNECTED` (Mercury: 34 s later, separately) |
| **INFO sent without its closing `>`** | E6 | `5 <INFO` once; the other station ignored it, the operator sent `<INFO>` again. Cause unknown (typed or a VarAC bug) |

## 2. How VARA behaves, compared with Mercury

| Area | VARA HF (reference) | Mercury 1.9.24 | Tests |
|---|---|---|---|
| Start-up replies | `OK` ×6 and `VERSION VARA HF v4.9.2` in 0.3-0.5 s, mixed with `BUSY ON/OFF`. Then `REGISTERED` and `ENCRYPTION DISABLED` 5 s later, unprompted. `REGISTERED` carries the callsigns (`REGISTERED <call> <call>-T`) only when the call is registered; a bare `REGISTERED` means it isn't. No `BUFFER 0` | `VARA version 4.9.0 registered`, `REGISTERED <call>` + `<call>-T` at once, a `BUFFER 0`; all in 20 ms | A1 |
| Idle | `IAMALIVE` every 60 s. **`BUSY ON`/`OFF` every 20-70 s on bench noise**, each `ON` 1.4-1.5 s | `IAMALIVE` every 60 s; no `BUSY` ever | A5 |
| VarAC reconnects | VARA closes the data port 2 ms after VarAC's cmd connection closes; sends `BUSY ON` + `PTT OFF` to the new client at once. **A link that dropped meanwhile isn't reported** to the new client | Keeps MYCALL, sends `REGISTERED` at once; keeps the data port open | A7, D2, E8 |
| Bandwidth | `OK` in 20-50 ms | `OK` in 1 ms | A2 |
| CQ and beacon | `CQFRAME` accepted: `OK`, `PENDING`, `PTT ON`, `BUSY ON`, `BITRATE (1)  18 bps TX`, **5.5 s on air**, `CANCELPENDING`. RX: `SN` + `CQFRAME <call>-<ssid> 500` 0.3-0.5 s after the sender's PTT off | Same `CQFRAME` both ways; 3.7 s on air, no `BITRATE`, no `BUSY` | B1, E4 |
| Connect | Caller `CONNECTED` 8.6-9.5 s after `CONNECT`; **the called station is told 0.8-1.2 s first**. Both get `UNENCRYPTED LINK`; the called station also `LINK UNREGISTERED`, or `LINK REGISTERED` on both when the caller is registered | The caller is told 4.6 s **before** the called station | B2, C1 |
| Unanswered call | Gives up after **53 s** (16 short CALLs), `DISCONNECTED` with no `DISCONNECT` from VarAC | 233 s, with 27 s MFSK500 keydowns | C2 |
| Call cancelled early | VARA **finishes the link** if the other side already answered: the called station gets `CONNECTED`, the caller never does, then both `DISCONNECTED` | Drops the call locally in 2 ms | C3 |
| Chat | Byte-exact, **median about 11 s** per message (7-18 s). One data keydown of 4.4 s per frame | Byte-exact, median 14 s | C6, C9 |
| Speed (500 Hz) | **All of this run was on unregistered links** (see R5). `BITRATE (4)  88 bps` most of the time, 43 B frames (two per keydown when it can), `(3)  61 bps` 34 B frames on a poor patch. **Never above mode 4**, even at SN +17. 2 kB in 240-250 s (**≈65 bps net**) | `(3) 321 BPS` DATAC3, 120 B frames, ≈160 bps net | C7, C11 |
| Low SN | Stays at mode 4/3 down to SN -10; 2774 B in 448 s (≈50 bps) through the noise steps, byte-exact | Stayed at 321 bps; one `<SFRD>` lost at about -25 dB | C11 |
| `BUFFER` | **Counts down as frames are acknowledged**, in 43 B steps. No non-zero value for short writes; `BUFFER 0` 0.1-1.4 s after the other side has the data | Stays at the full size, then 0 (late: 5-16 s after delivery) | B2, C6, C7 |
| `SN` | About the same on data and control frames, so VarAC's `<R+nn>` is steady (+13 to +25 on the bench) | About 8 lower on data frames; `<R+nn>` jumps | C6, all |
| `BITRATE` | `BITRATE (n)  xx bps TX` / `RX`, one per frame | `BITRATE (n) xxx BPS`, no RX/TX | all |
| Disconnect, nothing queued | **The side that asked is told first**: 7.7-9.9 s, the other side 2.9-3.0 s later | 15.1 s, the other side 0.25 s first | D1, D5 |
| Disconnect with own data queued | **Sends it all first** (2 kB: 3 min 55 s on 4.8.9, about 5 min on 4.9.2), then `DISCONNECTED` | Same on a clean link (78 s for half of 1.8 kB) | D3 |
| The other station's queue | **Dropped** when the other side disconnects (D4: 1919 of 2005 B; D5: 37 of 209 B), **but `BUFFER` stays at the undelivered count**: no false `BUFFER 0` | Dropped, **and reported `BUFFER 0` as if delivered** (M1) | D4, D5 |
| Repeated `DISCONNECT` | Each answered `OK` in under 7 ms; no effect (35 presses in D6). The queued report still went out | 28 presses; both reports lost, then a stray `CONNECT` | D6 |
| `ABORT` | `OK` in 30 ms; finishes the current keydown, sends no more, `DISCONNECTED` **13.6 s** later, the other side 2.8 s after. The rest of the queue is dropped and `BUFFER` stays at it | `DISCONNECTED` in 2 ms locally; the other side 44.5 s later, with frames still arriving | D7 |
| Link lost | Both sides give up **about 65 s** after the last frame, 80 ms apart | 240 s and 260 s, 26 s apart | D8 |
| Queue after a session | Cleared: nothing carried into the next session | Leaked once (U4) | D5 |
| Broadcast | `PENDING`, `PTT ON`, `BUSY ON`, `BITRATE (2)  41 bps TX`, then `CANCELPENDING`. **6.5-11.7 s on air** for 37-52 B frames. RX: byte-exact, command `0x01`, 0.3-0.6 s after PTT off. Delivered on the first frame after VarAC reconnects | One frame, 3.8 s on air, no `PENDING`/`BUSY` | E1, E8 |
| Long broadcast | **150 characters in 4 frames, 19 s, complete** | Cut to one frame: 105 characters on DATAC3 (M4) | E2 |
| Ping | Connect to `<call>-T`, automatic `6 <R+21>`, caller disconnects 0.12 s after it arrives; **24.6 s** in all | Same, 27 s | E5 |
| Inquiry | `<VER>` 15.7 s round trip, `<INFO>` 21.6 s (reply split into 2 frames) | 16.4 s and 20.2 s | E6 |
| Pathfinder | Request at `BITRATE (1)  18 bps`, 12.3 s on air; the target answers (section 1) | 3.8 s; no answer | E7 |

## 3. Problems found in VARA

**P1 means data is lost or VarAC is told something wrong.** These are VARA's own; the multiplexer shouldn't copy them.

| # | What | Tests | Pri |
|---|---|---|---|
| R1 | **Corrupted data after a speed change.** A two-frame mode-4 keydown isn't acknowledged, VARA re-sends at mode 3, and **one 77 B delivery holds a copy of the following data instead of the lost 43 B frame**. The length is right, so neither VarAC nor the mux can see it. VarAC's MD5 caught it for a file (`<SFFA>`); **a chat message is shown with the damage** (D3: lines 8-9 of the message). Seen once on 4.8.9 and once on 4.9.2, both at SN 13-15 | C10, D3 (4.9.2 run 1) | P1 |
| R2 | **A link can stall and be dropped on one side only.** For 60 s the stations swap short keydowns with no data, then one VARA drops the link by itself. **The other side isn't told for 54-65 s** and VarAC keeps writing into the dead link (VarAC re-sent that data on the next connection, so nothing was lost) | C10, C12, D3 (4.9.2 run 1: 57 s) | P2 |
| R3 | **The other station's queue is dropped on a disconnect**, as on Mercury, but VARA keeps the true `BUFFER`, so VarAC can tell. Data still in flight when the other side asks to disconnect is lost | D4, D5 | P2 |
| R4 | **A broadcast can be lost with no sign at either end.** The sender gets its usual `CANCELPENDING`; the receiver gets `BITRATE … RX` with no `SN` and no frame (heard, not decoded). 2 of 4 on the first E1 try, possibly with VARA's registration window open | E1 | P3 |
| R5 | **Slow on 500 Hz when the link is unregistered.** It never went above mode 4 (88 bps), even at SN +17: 2 kB takes about 4 min, 2.5× Mercury. **This is the unregistered limit, not VARA's own:** every link in the baseline was `LINK UNREGISTERED`; a registered link (a registered station calling, 2026-12-08) ran at mode 6, 270 bps, both ways. The speed comparisons with Mercury hold for unregistered VARA only | C7, C11 | info |
| R6 | **The unregistered version's nag window spoils tests.** It cost two tries each in E1 and E2 | E1, E2 | bench |
| R7 | **VARA doesn't tell a new VarAC connection about a link that dropped meanwhile** | D2 | P3 |
| R8 | **A disconnect from the receiving station can collide with the sender's next frame.** N1CALL's VARA keyed its disconnect 0.15 s after its own acknowledgement, in the slot where N0CALL sends next (N0CALL keyed 0.3 s later); it called the link closed after 3.3 s without an answer. N0CALL never heard it, re-sent every 4 s and gave up after 64 s with 1834 B queued. Seen once (2026-12-05, mux X9 check, 4.9.2); not yet tried without the mux (VarAC's own Disconnect on the receiving side) | X9 check | P2 |

**Bench note:** on 2026-12-02 two calls in a row failed in the N1CALL → N0CALL direction (D1 on 4.9.2), and E7 showed low `SN` (-1.5 to 8.2). Restarting Voicemeeter's audio engine has fixed chopped audio before; check it first if calls fail one way.

## 4. What this means for the multiplexer

| Item | What | Status |
|---|---|---|
| **X1** | The Mercury frame count (loss warning, F16) gave false "POSSIBLE DATA LOSS" on VARA. The mux now reads the modem from `VERSION` and skips it on VARA | Fixed 2026-12-02 |
| **X2** | A `PENDING` around VarAC's own KISS send showed as "Answering" | Fixed; checked live on VARA |
| **X3** | Session state survived a VarAC reconnect (R7 makes this matter) | Fixed |
| **X4** | The disconnect watchdog (150 s) was shorter than VARA's 4-5 min drain | Fixed: restarts while data drains |
| **X5** | `abort_fallback_secs` (10 s) was shorter than VARA's 13.6 s abort | Fixed: 30 s |
| **X6** | "Broadcast too long" warned on VARA, which sends 150 characters in full | Fixed |
| **X8** | F3 released the held `DISCONNECT` at the first `BUFFER 0` (or didn't hold before the modem reported VarAC's write), and F4 dropped VarAC's next piece of a long message | Fixed 2026-12-05; checked live on VARA (a 2 kB message, byte-exact, both an early and a late Disconnect) |
| **X9** | VarAC closing mid-session made the mux send `ABORT`, leaving the other station hanging 60 s | Fixed 2026-12-05 (`DISCONNECT` instead); live, the mux part worked but R8 still left the sender hanging |
| **M1 (Mercury)** | VARA also drops the other station's queue (R3), so the Mercury fault is only the **false `BUFFER 0`**. Hold that back; holding the receiving station's `DISCONNECT` would go beyond VARA | Open |
| **F3 on VARA** | VARA already drains before closing (D3), and its drain outlasted F3's 120 s hold | Decided 2026-12-05: keep F3 on every modem so VarAC's pieces aren't cut off (X8); the hold time now restarts while data moves |
| **What Mercury should look like** | From this run: `BUFFER` counting down (F16), `BUSY` (F6), `UNENCRYPTED LINK`/`LINK UNREGISTERED` (F10), the called station told first, both sides told of a disconnect within about 3 s, a lost link given up in about a minute | See [`01`, section 3](01-mercury-varac-fixups.md) |
| **Long messages** | R1 can't be detected from the length or from `BUFFER`. A checksum on long chat messages (as VarAC does for files) is the only way; that would be a VarAC change, not a mux one | Idea |

## 5. Answers to the questions in part 3

These close [`03`, section 5](03-mercury-baseline-summary.md#5-what-to-check-on-vara).

| Check | Answer |
|---|---|
| Does VARA deliver the other station's queue? | **No** (D4, D5), but `BUFFER` stays at the undelivered count. The station that asks to disconnect has its own queue sent first (D3, D6) |
| Does `BUFFER` count down? | **Yes**, in 43 B steps on mode 4 (C7, C10, C11) |
| `CLEANTXBUFFER` reply | Never needed: VarAC sent none to VARA in the whole run |
| Are 150 characters sent in full? | **Yes**, in 4 frames (E2) |
| `PENDING` and `BUSY` around CQs and broadcasts | Both get `PENDING` … `CANCELPENDING` with `BUSY ON/OFF` (B1, E1, E4, E7), and so does a directed KISS frame such as `<SMP>` (C13) |
| How long until the other station is told | `DISCONNECT`: 2.9-3.0 s after the asking side; but 54-65 s when one side dropped a stalled link (C10, C12, D3). `ABORT`: 2.8 s after the aborting side. Lost link: both together, about 65 s (D8) |
| How often `PENDING` repeats | Not tested on a one-way path (C2 called a station that doesn't exist) |
| VARA closing | Not run (A6 skipped) |
| `BITRATE`/`SN` format, and `<R+nn>` | `BITRATE (4)  88 bps TX` / `RX`, one per frame. `SN` is the same on data and control frames, so `<R+nn>` is steady |
