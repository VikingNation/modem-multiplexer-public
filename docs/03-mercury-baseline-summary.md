# Modem multiplexer: design part 3, Mercury baseline results

> **Callsigns in this document are placeholders.** The tests used two real stations; their calls
> are shown as N0CALL and N1CALL, other stations heard on the air as N2CALL-N6CALL, and grid
> squares as JJ00AA/JJ00AB. Message lengths, byte counts and hex quoted here are from the original
> traffic (5-character calls), so a few differ by one from what the placeholders would give.
> The captures and logs referred to (`data/`, `logs/`) are kept locally and are not in this repository.

Run on 2026-11-22, using the tests in [`02-varac-baseline-tests.md`](02-varac-baseline-tests.md). That file's results sheet (section 5) has the detail for each test.

| | |
|---|---|
| **Software** | VarAC V16.1.8 (two instances, N0CALL and N1CALL) and Mercury 1.9.24 (`mercury-ui`), both on default settings (listen mode DATAC3, `busy_detect = false`) |
| **Bench** | Voicemeeter loopback with noise at -30 dBFS, faders at 0 dB unless stated. That's a clean link, with SN about 16-18 on control frames and 8-10 on data frames |
| **Recording** | `modem-mux -c mux.baseline.toml` with every fix-up off; logs in `logs/baseline/*-20261122-050755.jsonl` |
| **Tests done** | A1, A2, A5-A7; B1, B2; C1-C3, C6, C7, C9-C13; D1-D8; E1, E2, E4-E8 (E7 request only) |
| **Tests skipped** | A3 (no radio), A4 (no option in VarAC), A8 (`busy_detect` off) |
| **Tests still open** | the P3 tests; the third-station tests (E7 replies, C14 relay); C11 with longer steps; D3 at -15 dB |

## 1. How VarAC uses the modem

This is what VarAC sends for each function. It's the reference for every modem we compare.

| Function | Port | What goes on the wire |
|---|---|---|
| Start-up | cmd | `BW500`, `CHAT ON`, `LISTEN ON`, `IGNOREKISSDCD ON`, `LISTEN CQ`, `VERSION`, `MYCALL <call> <call>-T`, `TUNE ?` ×2-3, all sent without waiting for replies |
| Bandwidth | cmd | `BW500` / `BW2300` / `BW2750` only |
| CQ | cmd | `CQFRAME <call>-<slot> 500`, sent twice 10 s apart. The SSID is the QSY slot |
| Beacon | cmd | `CQFRAME <call>-9 500`. VarAC also beacons on a timer: both stations beaconed in the same millisecond at 22:44:20 |
| Connect | cmd | `CONNECT <me> <them>` |
| Disconnect | cmd | `DISCONNECT`, once per click (28 in D6) |
| Abort | cmd | `ABORT` |
| Cancel a send (probably) | cmd | `CLEANTXBUFFER`, repeated: 20 times in 10 s when Mercury answered `WRONG` |
| Chat | data | `NN text`. **`NN` counts UTF-16 units**: an emoji counts 2, `é` and `—` count 1 |
| Typing indicator (probably) | data | `&IT&`, sent before some typed messages, not every one |
| Signal report | data | On connect, the called station sends `de <call> <R+nn> <S:V>` and the caller `de <call> <R+nn>`. Repeated about every 10 min. `R+nn` = the modem's last `SN` |
| Locator | data | `<LOC:grid>` |
| Inquiry | data | `<INFO>` → `<NAME:…><QTH:…><LOC:…>`; `<VER>` → `VarAC V16.1.8`. Answered automatically in 0.7-1.5 s |
| Idle timeout | data | `<IE>` from both sides after about 5 min idle, then `DISCONNECT` |
| File | data | `<SF:name.VarAC_gzip\|size\|MD5>` → `<SFRD>` → `<SFB>`+base64(gzip) → `<SFOK>` |
| VMail | data | `<SM><SBJ:…><MSG:…>` → `<SMR>` (receipt). With no receipt, VarAC re-sends it on the next connection |
| VMail pending notice | KISS | UI frame **addressed to the station** (not `ALL`), text `<SMP>`, sent when that station's beacon is heard |
| Ping | cmd + data | `CONNECT <me> <them>-T` → the other station answers `<R+nn>` only → the caller disconnects. About 27 s |
| Broadcast | KISS | `0x01`, AX.25 UI to `ALL`, **18-byte header** (8-byte address fields), at most 150 characters |
| Pathfinder | KISS | Broadcast with the text `^<call>` |

VarAC never sent `LISTEN OFF`, `COMPRESSION`, `ENCRYPTION`, `P2P SESSION` or `WINLINK SESSION`. It sent no `CLEANTXBUFFER` after a disconnect (on 2026-11-17 it sent VARA two).

## 2. What worked on Mercury

- **Every function reached the other station.** Chat, long messages, emoji, files (SHA-256 identical, including binary with `0x00`/`0xC0`), VMail, inquiries, ping, CQ, beacon, broadcast and pathfinder.
- **The start-up and bandwidth commands were answered within 20 ms.** `TUNE ?` → `TUNE -15`.
- **`IAMALIVE` comes every 60 s**, timed from when VarAC connects. **This build sends no `0x00` keepalives** (the 2026-11-17 build did).
- **A disconnect by the sending station delivers its queued data first** (D3: 1849 B sent over 78 s, then `DISCONNECTED`).
- **`ABORT` is accepted:** `DISCONNECTED` within 2 ms on the station that aborted.
- **Mercury remembers MYCALL between VarAC connections.** It sends `REGISTERED` before VarAC asks.
- **Broadcasts arrive byte-exact with command `0x01`,** even before the receiving station has sent one. The old "can't receive until I transmit" bug is gone.

## 3. Differences and problems

**P1 means data is lost or VarAC is told something wrong.**

| # | What | Tests | Pri |
|---|---|---|---|
| M1 | **The other station's data is lost when one side disconnects.** Mercury only finishes the disconnecting station's own queue. The other station's queue is dropped, and **its `BUFFER` goes to 0 as if delivered** (D4: 1849 B, of which at most one 120 B frame was sent). Data that arrives at the station that disconnected isn't passed to VarAC either | D4, D6, C12, 2026-11-21 | P1 |
| M2 | **`BUFFER` doesn't count down.** It stays at the full size, repeated about every 50 s (once it showed a partial `858`), then 0. VarAC's "% complete" sits at 0 % for the whole send | C7, C10, D8 | P2 |
| M3 | **`CLEANTXBUFFER` is answered `WRONG`,** so the send carries on, and VarAC retries 20 times | D8 | P2 |
| M4 | **A broadcast is cut to one frame**: 105 characters on DATAC3 (77 on MFSK500). VarAC allows 150. No error to either side | E2 | P2 |
| M5 | **No `BUSY`, and no holding off on a busy channel.** A CALL sent over the other station's CQ was lost | B2, A8 | P2 |
| M6 | **Slow first message after connect:** about 25-43 s when VarAC's write misses the called station's first frame. Idle sessions slow their polls to about every 60 s, so a message after a quiet spell can wait up to a minute | B2, C1, D2, C10 | P3 |
| M7 | **The other station learns of a disconnect late:** 15-19 s normally, **44.5 s after an `ABORT`**. The link-loss timeout is 240 s (called station) and 260 s (caller), with no warning to VarAC | D1, D2, D7, D8 | P3 |
| M8 | **A cancelled call is still transmitted.** `DISCONNECTED` comes at once, but the CALL frame still goes out, and the other station gets `PENDING` … `DISCONNECTED` without ever `CONNECTED` | D6 | P3 |
| M9 | **On a one-way path the called station repeats `PENDING` every 20 s** and answers with 26 s MFSK500 transmissions that nobody hears. Its final `CANCELPENDING` comes 28 s after the caller has given up | C2 | P3 |
| M10 | **Formats:** `BITRATE (n) xxx BPS` with no RX/TX and one line per frame (up to 7 in a row); `SN` reads about 8 points lower on data frames than control frames, so VarAC's `<R+nn>` jumps between about 8 and 18 | C7, all | P3 |
| M11 | **Speed didn't step down** in 30-60 s at -25 dB (it stayed at 321 bps, with one resend). Longer steps are needed to see it | C11 | open |
| M12 | **The caller is told `CONNECTED` 4.6 s before the called station.** Unanswered calls run for 233 s | C1, C2 | info |

**VarAC behaviour that matters for any modem:**
- **V1. It doesn't notice a modem closing normally** (TCP FIN) until it next sends something. It does notice a reset (A6).
- **V2. It sends `CQFRAME`, which isn't in the VARA command list.** `<SMP>` notices depend on hearing beacons.
- **V3. It re-sends a whole aborted message** on the next connection to that station (D7 → D8).

## 4. Mux fixes these call for

> As planned on 2026-11-22. The current list, with status, is [`01-mercury-varac-fixups.md`](01-mercury-varac-fixups.md), section 3.
> **M1 changed on 2026-11-29:** VARA also drops the other station's queue on a disconnect (D4), but never reports it as delivered. So the first fix is to keep Mercury's false `BUFFER 0` from VarAC. Holding the receiving station's `DISCONNECT` would go beyond VARA, and is optional.

| Fix | For | What |
|---|---|---|
| **Loss warning** (replaces SuspectDrain) | M1 | Count data frames as they're keyed (one `BITRATE` line per frame at `PTT ON`, ≤120 B each on DATAC3). When Mercury says `BUFFER 0` but far fewer bytes went on the air than were queued, warn "up to N bytes may not have been delivered". Drop the old SuspectDrain check, which gave false alarms in D1b and D3 |
| **F16** BUFFER estimate | M2 | Give VarAC a `BUFFER` that counts down, from the same frame count. Never below 1 until Mercury's real `BUFFER 0` |
| **F12** CLEANTXBUFFER | M3 | When Mercury answers `WRONG`, reply `CLEANTXBUFFER FAILED` (or `BUFFEREMPTY` if nothing is queued), so VarAC stops retrying |
| **F17** long broadcasts | M4 | Warn whenever a broadcast is longer than one frame, assuming DATAC3 when the mode is unknown. Splitting it would need VarAC to join the pieces (untested) |
| **F18** VarAC gone | (2026-11-23) | Mercury answers calls with no VarAC attached, because it keeps MYCALL and LISTEN ON. Send `LISTEN OFF` when VarAC's command connection closes |
| **F15** modem closed | V1 | Reset VarAC's connections instead of closing them normally, so VarAC reconnects by itself |
| **Status** | B1, E4 | A `PENDING` after VarAC's own `CQFRAME` is a CQ or beacon going out, not an incoming call |
| **F2** | C7, C9 | Count VarAC's `NN` in UTF-16 units |
| **Docs** | E1 | MFSK500 fits 77 characters (18-byte header), not 79 |
| Later | M1 | **First:** hold back a `BUFFER 0` that the frame count shows is false. Optional: hold the receiving station's `DISCONNECT` while data is still arriving. Ask Mercury upstream for a `BUFFER` countdown, for draining both queues, and for `CLEANTXBUFFER` |

## 5. What to check on VARA

> **The VARA run is complete (2026-12-02).** The final answers are in [`04-vara-baseline-summary.md`](04-vara-baseline-summary.md), section 5. The table below is as it stood before D8.

Answers so far, from the VARA rows in part 2 (4.8.9 up to D3, 4.9.2 from D4). Still to run: D8, E1, E2, E4-E8 and A6.

| Check | Tests | Answer |
|---|---|---|
| Does VARA deliver the other station's queue? | D4, D5, D6, C12 | **No** (D4: 1919 of 2005 B lost; D5: 37 of 209 B lost), but `BUFFER` stays at the undelivered count. The station that asks to disconnect does have its own queue sent first (D3, D6), unless the other side disconnected first (D5). In C12 nothing was queued at the disconnect |
| Does `BUFFER` count down? | C7, C10, C11 | **Yes**, as frames are acknowledged, in 43 B steps on mode 4 |
| `CLEANTXBUFFER` reply | D8 | Not run. VarAC sent none in D1-D7 |
| Are 150 characters sent in full? | E2 | Not run |
| `PENDING` and `BUSY` around CQs and broadcasts | B1, E1 | CQ (B1): `OK` + `PENDING` + `PTT ON` + `BUSY ON`, then `CANCELPENDING` + `BUSY OFF`. A KISS `<SMP>` also gets `PENDING`/`CANCELPENDING` (C13). E1 not run |
| How long until the other station is told | D7, D8 | `DISCONNECT`: 2.9 s after the asking side (D1), but 54 s in C12 and 65 s in C10. `ABORT` (D7): 13.6 s and 16.3 s. Lost link (D8) not run |
| How often `PENDING` repeats | C2 | Not tested: on VARA, C2 called a station that doesn't exist |
| VARA closing | A6 | Not run |
| `BITRATE`/`SN` format, and `<R+nn>` | All | `BITRATE (4)  88 bps TX` / `RX`. `SN` is about the same on data and control frames, so `<R+nn>` was +13 to +19 on a good link (+04 in D1 and -02 in C12 were poor links) |
