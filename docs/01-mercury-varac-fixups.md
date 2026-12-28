# Modem multiplexer: design part 1, Mercury fix-ups for VarAC

> **Callsigns in this document are placeholders.** The tests used two real stations; their calls
> are shown as N0CALL and N1CALL, other stations heard on the air as N2CALL-N6CALL, and grid
> squares as JJ00AA/JJ00AB. Message lengths, byte counts and hex quoted here are from the original
> traffic (5-character calls), so a few differ by one from what the placeholders would give.
> The captures and logs referred to (`data/`, `logs/`) are kept locally and are not in this repository.

Status: **master list** of the Mercury fix-ups and open mux bugs, updated 2026-11-29. VARA baseline done through D7 (D8, E1, E2, E4-E8 and A6 to go). **D1-D3 and earlier ran on VARA 4.8.9, D4 onward on 4.9.2.**
Test results: [`02-varac-baseline-tests.md`](02-varac-baseline-tests.md) (section 5). Problems M1-M12: [`03-mercury-baseline-summary.md`](03-mercury-baseline-summary.md) (section 3), mapped to fixes in section 3.2. VARA results and problems R1-R7: [`04-vara-baseline-summary.md`](04-vara-baseline-summary.md).
Evidence: [`../mercury-issues.md`](../mercury-issues.md) and the captures in [`../data/`](../data/) (2026-11-17)
Spec: [`VARA Protocol Native TNC Commands.pdf`](VARA%20Protocol%20Native%20TNC%20Commands.pdf) (EA5HVK, 10 Oct 2025). Reviewed 2026-11-19; see section 10.

## 1. Purpose

VarAC was written for VARA HF and speaks VARA's TCP interface: a command port, a data port and a KISS port.
The Mercury HF modem copies that interface closely enough for VarAC to connect, chat and disconnect.
But the 2026-11-17 captures show differences that lose data, hide the channel state or confuse VarAC.

The multiplexer sits between VarAC and the modem. Its first job, and the scope of this document, is to make Mercury behave like VARA as far as VarAC can tell.
Switching between several modems (VARA, Mercury and others) behind one set of VarAC ports is a later phase (section 8).

## 2. Where the multiplexer sits

```
 VarAC                    modem multiplexer                       Mercury
 ------------------       ----------------------------------      ------------------
 cmd   -> :8300   <--->   cmd adapter   (line-based, CR)   <--->  :18300 (arq_tcp_base_port)
 data  -> :8301   <--->   data adapter  (byte stream)      <--->  :18301 (base + 1)
 KISS  -> :8100   <--->   KISS adapter  (C0-framed)        <--->  :18100 (broadcast_tcp_port)
                          session state machine + event log
```

- VarAC keeps its usual ports. Mercury moves to new ports through its INI (`arq_tcp_base_port`, `broadcast_tcp_port`).
  18300/18301/18100 are placeholders. The second instance (N1CALL: 8400/8401/8101) gets its own set.
- One **session state machine** watches both directions on all three ports. Most fixes need to know whether a link is up, a call is in progress, or data is queued.
- Every byte in and out is logged with a timestamp, so a bad session can be replayed later (section 7).

### Session states (as seen on the command port)

| State | Entered on | Left on |
|---|---|---|
| `IDLE` | Start; `DISCONNECTED` | VarAC `CONNECT` (to `CALLING`); Mercury `PENDING` (to `ANSWERING`) |
| `CALLING` | VarAC `CONNECT` | `CONNECTED` (to `CONNECTED`); `DISCONNECTED` (to `IDLE`) |
| `ANSWERING` | Mercury `PENDING` | `CONNECTED`; `CANCELPENDING` (to `IDLE`) |
| `CONNECTED` | `CONNECTED <a> <b> <bw>` | VarAC `DISCONNECT` (to `DISCONNECTING`); Mercury `DISCONNECTED` |
| `DISCONNECTING` | VarAC `DISCONNECT` | `DISCONNECTED` (to `IDLE`) |

The adapter also tracks: the last `BUFFER n` from Mercury, the bytes VarAC has written on the data port since the last `BUFFER 0`, and PTT state.

## 3. Fix-up summary

### 3.1 Fix-ups F1-F18

Priority: **P1** = data loss or a wrong result, needed before on-air use. **P2** = VarAC is missing information it uses. **P3** = cosmetic or low risk.

| ID | Port | Problem with Mercury | Multiplexer fix | Pri |
|---|---|---|---|---|
| F1 | cmd | Bare `0x00` byte every 30 s when quiet, no CR | Remove all `0x00` bytes | P1 |
| F2 | data | Bare `0x00` byte every 30 s when quiet, **including mid-QSO** | Remove `0x00` only where a VarAC message would start | P1 |
| F3 | data | Data still queued at disconnect is discarded, yet `BUFFER 0` is reported | Hold VarAC's `DISCONNECT` until the buffer empties (capped); log any loss | P1 |
| F4 | data | Data written while disconnected is sent in the next QSO | Drop data-port writes outside `CONNECTED`, and clear Mercury's buffer at session start/end | P1 |
| F5 | cmd | Repeated `DISCONNECT` gets `OK` and does nothing; a lost disconnect frame isn't resent, so disconnects stall (7-114 s). `ABORT` works (D7) | Forward only the first `DISCONNECT`; answer repeats locally; watchdog; emulate `ABORT` if Mercury rejects it | P2 |
| F6 | cmd | No `BUSY ON/OFF` | Enable Mercury's `busy_detect`, or detect busy from audio | P2 |
| F7 | cmd | `BITRATE` matches the spec but not what VARA 4.9 actually sends (no RX/TX suffix) | Optional rewrite to VARA 4.9's format | P3 |
| F8 | cmd | An unanswered call runs for about 233 s (limit 300) | Optional connect timeout | P2 |
| F9 | cmd | No `PENDING`/`CANCELPENDING` while a KISS broadcast is sent | **Dropped:** the spec defines `PENDING` as a connect request detected | - |
| F10 | cmd | No `UNENCRYPTED LINK` before `CONNECTED` | Optionally generate it | P3 |
| F11 | cmd | `VERSION` returns `VARA version 4.9.0 registered` | Pass through, and log the real Mercury version separately | P3 |
| F12 | cmd | VarAC sends `CLEANTXBUFFER` (seen after `DISCONNECTED` with VARA); Mercury answers `WRONG` (D8) | Answer VarAC `BUFFEREMPTY` or `FAILED` when Mercury says `WRONG` | P1 |
| F13 | cmd | No equivalent of `MISSING SOUNDCARD`; a hung Mercury is silent | Warn if no `IAMALIVE` (spec: every 60 s) for 150 s | P2 |
| F14 | cmd, KISS | KISS broadcasts go out at the listen mode, DATAC3 by default (`BITRATE (3) 321 BPS`, about +5 dB SNR needed). VARA used 41 bps | Send `MODE 12` (MFSK500, the slowest) when idle, and keep it set | P2 |
| F15 | all | When the modem closes normally, VarAC doesn't notice until it next sends something (A6) | Reset VarAC's connections so it reconnects | P2 |
| F16 | cmd | `BUFFER` stays at the full size during a send, so VarAC's % doesn't move (C7, C10) | Give VarAC an estimate that counts down with the frames sent | P2 |
| F17 | KISS | A broadcast longer than one frame is cut off with no error (E2) | Warn. Splitting it isn't done | P2 |
| F18 | cmd | Mercury answers calls with no VarAC attached | Send `LISTEN OFF` when VarAC's command connection closes | P2 |

Status and defaults, as in `mux.example.toml`:

| ID | Setting (default) | Status |
|---|---|---|
| F1, F2 | `strip_cmd_keepalive`, `strip_data_keepalive` (on) | Built. The 2026-11-22 Mercury build sent no `0x00` |
| F3 | `hold_disconnect_secs` (120) | Built. See M1 for what it doesn't cover |
| F4 | `drop_idle_data` (on), `clean_tx_buffer` (off) | Built. Leave the second off: Mercury rejects `CLEANTXBUFFER` |
| F5 | `dedupe_disconnect` (on), `disconnect_watchdog_secs` (150), `watchdog_send_abort` (off), `abort_fallback_secs` (30) | Built. X3, X4 and X5 fixed 2026-12-02 |
| F6 | none | **Not built.** `busy_detect = true` is untested |
| F7 | `rewrite_bitrate` (off) | Built, optional |
| F8 | `connect_timeout_secs` (0 = off) | Built, optional |
| F9, F11 | none | Dropped / pass through |
| F10 | `send_unencrypted_link` (off) | Built, optional |
| F12 | `answer_cleantxbuffer` (on) | Built, checked by replay. Live check open |
| F13 | `modem_silence_warn_secs` (150) | Built, warning only |
| F14 | `broadcast_mode` (12) | Built. Not tested on the air |
| F15 | `reset_app_on_modem_close` (on) | Built, worked once on the bench. Since 2026-12-03 (multi-modem phase 0) the mux keeps its own connection to each modem port and reconnects it every 2 s; when one drops, VarAC's connection on that port is reset as before. Not yet checked on the bench |
| F16 | `estimate_buffer` (on) | Built, worked live on Mercury. **Wrong on VARA: X1** |
| F17 | always on | Built, warning only |
| F18 | `listen_off_when_app_gone` (on) | Built, checked on the bench. Since 2026-12-03 the modem stays connected after VarAC leaves: the mux sends `LISTEN OFF` (and `ABORT` first if a session is up), and also sends `LISTEN OFF` when it connects to the modem with no VarAC there, which covers mux start-up. Not yet checked on the bench |
| F19 | `abort_as_disconnect_secs` (15) | Built 2026-12-11, **passed on the bench 2026-12-12** (docs/07 section 6). Data2G only: see F19 below and docs/07 (G10, M3) |
| F20 | `dead_link_secs` (60) | Built 2026-12-11, **passed on the bench 2026-12-12** (docs/07 section 6). Data2G only: see F20 below and docs/07 (G11, M4) |
| F21 | `data2g_bitrate` (on) | Built 2026-12-11, **passed on the bench 2026-12-12** (docs/07 section 6). Data2G only: see F21 below and docs/07 (G3, G4, M5) |
| F22 | `version_to_app` (`VERSION VARA HF v4.9.3`) | Built 2026-12-12, **passed on the bench 2026-12-12** with Data2G and with Mercury. Data2G and Mercury: see F22 below and docs/07 (G15) |
| F23 | `data2g_snr` (on) | Built 2026-12-12, **passed on the bench 2026-12-12** (CQ, call, ping, Pathfinder). Data2G only: see F23 below and docs/07 (G2, G17) |
| F24 | `data2g_broadcast_mode` (`n10-qpsk-r1/5`) | Built 2026-12-23. **Bench 2026-12-23: works** (`dev-notes/data2g-500hz-broadcast.md`). Data2G only: see F24 below |
| F25 | `hold_full_buffer` (on) | Built 2026-12-26, **passed on the bench 2026-12-26** with ARDOP, Data2G, Aether and Mercury. Every modem: a `BUFFER n` with n not smaller than the text VarAC is sending isn't passed to it; `BUFFER 0` always is. VarAC otherwise logs "Unable to color sent text ... overflow" each second (its count of sent characters would be negative). The mux keeps using the modem's own figure. Replayed over the recorded sessions, 2,758 of 2,763 warnings would be gone; no text length was known for the other 5. VARA is unchanged: it never reported more than the text. For VarAC's author: `dev-notes/varac-buffer-report.md` |

### 3.2 Baseline problems and their fixes

M1-M12 are described in part 3, section 3. The VARA column is what VARA did in the tests run so far.

| # | Problem | Fix | State | VARA |
|---|---|---|---|---|
| M1 | The other station's queue is lost on disconnect and reported as sent | Loss warnings (`UnsentAcked`, `DrainThenClosed`); F3 for this station's own queue | **Open.** Only warned. **First:** hold back Mercury's `BUFFER 0` while the frame count shows data never went on the air (release it after a short cap, so a wrong count can't stall VarAC). Optional, beyond VARA: hold the receiving station's `DISCONNECT` while data is arriving | D3: own queue delivered in full, 2006 B over 3 min 55 s. Other station's queue: **also dropped** (D4 on 4.9.2: 1919 of 2005 B), but `BUFFER` stayed at 1919, with no false `BUFFER 0`. D5: the sender's own `DISCONNECT` doesn't save the queue once the other side has disconnected |
| M2 | `BUFFER` doesn't count down | F16 | Fixed (estimate) | Counts down itself (C7, C10, C11) |
| M3 | `CLEANTXBUFFER` answered `WRONG` | F12 | Fixed | D8 to run |
| M4 | Broadcast cut to one frame | F17 | **Open.** Only warned | E2 to run |
| M5 | No `BUSY` | F6 | **Open** | `BUSY ON`/`OFF` about every 20-70 s, 1.4-1.5 s each, on noise alone (A5) |
| M6 | Slow first message after connect | None | Upstream | Reports usually 7-8 s each (B2, C1); slower in C12 |
| M7 | Other station told late of a disconnect, abort or lost link | None | Upstream | 2.9 s after the asking side (D1), but 54 s in C12 and 65 s in C10. After an `ABORT`: 13.6 s and 16.3 s (D7). Lost link: D8 to run |
| M8 | Cancelled call still transmitted | None | Upstream | C3 (already answered): VARA finishes the link, then closes it properly |
| M9 | Repeated `PENDING` on a one-way path | None | Upstream | Not tested |
| M10 | `BITRATE`/`SN` formats | F7 for `BITRATE`; none for `SN` | `SN` open | `SN` about the same on data and control frames (C6) |
| M11 | Speed didn't step down at -25 dB | None | Open, needs longer steps | C11: hardly changed either (mode 4, some mode 3) |
| M12 | `CONNECTED` timing; unanswered call runs 233 s | F8 for the call length | Optional, off | Callee told first by 0.8-0.9 s (B2, C1); gives up after 52.7 s (C2) |

### 3.3 Mux bugs to fix

Found in the VARA run. Fix after the run, because it needs a mux restart.

| # | Bug | Found | Effect | Fix |
|---|---|---|---|---|
| X1 | The frame count (`frame_bytes`) only knows Mercury's modes, and the warning names Mercury | C7, C10, D3 on VARA | False "POSSIBLE DATA LOSS". From the code: with `estimate_buffer` on, F16 would also count VARA's 43 B mode-4 frames as 48 B and its mode-3 frames as 120 B, and show VarAC too low a `BUFFER` | Turn the loss check and F16 off once the modem has reported a falling non-zero `BUFFER`. Name the modem correctly. **Fixed 2026-12-02:** the mux reads the modem from its `VERSION` answer (`VERSION VARA HF …` = VARA, `VARA version … registered` = Mercury) and skips the frame count (`UnsentAcked`, `DrainThenClosed`, F16) on VARA. Messages that can come from either modem now say "the modem". Unit test `x1_*`; replay of the 2026-12-02 logs: no false warnings |
| X2 | A `PENDING` around VarAC's own KISS send shows as "Answering" | C13 on VARA (7.6 s) | Status only. Already handled for CQ and beacon | Treat a `PENDING` right after VarAC's KISS frame as "sending". **Fixed 2026-12-02:** a `PENDING` from the TX modem within 10 s (2 s until 2026-12-26: VARA once waited 2.5 s) of VarAC's own KISS frame counts as sending (status "sending CQ / beacon / broadcast"). Mercury sends none, so a later `PENDING` is still a call. Unit tests `x2_*`. **Checked on the bench** 2026-12-03 04:04 UTC (VARA 4.9.2, `mux.baseline.toml`): during N0CALL's broadcast the status page showed it as sending for 6.5 s while the state stayed Idle; N1CALL stayed Idle. Logs `baseline/*-20261203-035322` |
| X3 | Session state survives a VarAC reconnect (`app_cmd_reset` only clears partial lines) | D2 on VARA: status stayed "Disconnecting" until the next `CONNECTED` | **More than status.** From the code, not tested: with `dedupe_disconnect` on, a left-over "DISCONNECT sent" flag makes the mux answer the next `DISCONNECT` itself and not forward it, until a `CONNECT`, `CONNECTED`, `DISCONNECTED` or the F5 watchdog clears it. F15's reset causes exactly this kind of reconnect | End the session and go to Idle when a new modem command connection opens. **Fixed 2026-12-02:** a new VarAC command connection ends any session (event `SessionReset`) and goes to Idle. Unit test `x3_*` |
| X4 | The F5 watchdog counts from the `DISCONNECT` and ignores data still draining | From the code and the D3 timing, not tested | If VarAC disconnects before the modem reports a `BUFFER`, F3 doesn't hold, and after 150 s the mux tells VarAC `DISCONNECTED` while data is still going out (D3 on VARA took 235 s). A 2 kB queue on a slow Mercury link could hit it too, after the 120 s hold | Restart the watchdog whenever `BUFFER` falls or a data frame is keyed. **Fixed 2026-12-02:** the watchdog restarts when `BUFFER` falls or the modem keys up with data queued. Unit test `x4_*`; replay of D3 (302 s drain): no watchdog |
| X5 | `abort_fallback_secs` (10 s) is shorter than VARA takes to end an abort | D7 on VARA: 13.6 s. From the code, not tested with fix-ups on | The mux would close the session itself at 10 s and tell VarAC `DISCONNECTED` 3.6 s early, while VARA still has the link up. Harmless on Mercury (2 ms) | Raise it to about 30 s, or make it start from the end of the current keydown. **Fixed 2026-12-02:** default raised to 30 s (`mux.toml`, `mux.example.toml`). Unit test `x5_*` |
| X6 | The F17 "broadcast too long" warning fires whatever the modem | E2 on VARA: `F14 broadcast of 168 bytes is longer than DATAC3's 123; Mercury will cut it off` on each 150-character broadcast | False warning: VARA sent all 150 characters (4 frames) and delivered them byte-exact | Only warn when the modem is Mercury (from `VERSION`), as for X1. **Fixed 2026-12-02:** no warning when the modem is VARA. Unit test `x6_*` |
| X7 | The X1 fix treats any modem that isn't VARA as Mercury; F14 runs on any modem | From the code, 2026-12-02, while planning part 5 | Data2G (`VERSION Data2G …`) would get Mercury's frame count (false loss warnings, false F16 `BUFFER`), F14's `MODE` queries, and F14 would read Data2G's `MODE <submode>` lines as Mercury's listen mode | Treat only `VARA version … registered` as Mercury; anything else is "other", with no Mercury fix-ups. Later, take the type from the config ([`05`](05-multi-modem-plan.md), section 2.1). **Fixed 2026-12-03:** the modem is Mercury, VARA, Data2G or "other" from its `VERSION` answer; Mercury's fix-ups (frame count, F16, F14, F17) run only on Mercury (or before `VERSION` is answered). Also fixed: X1 had added a second `modem` key to the status JSON, so the page showed "→ Mercury Vara" instead of the modem's address; the type is now `modem_type`, and the page names the modem it's talking to |
| X8 | F3 sent the held `DISCONNECT` at the first `BUFFER 0`, and passed it straight on when the modem hadn't yet reported VarAC's last data. VarAC writes a long message in pieces (209 B), each about 2 s after the modem's `BUFFER 0`, so F4 then dropped the rest | Bench 2026-12-05 on VARA with `mux.toml` (X4 check, a 2 kB message and Disconnect): try 1, Disconnect pressed 2 s after Send while VarAC's 6 B `&IT&` was still going out: its `DISCONNECT` came before the message and F4 dropped all 2006 B; try 2: lines 1-3 of 29 delivered, the next piece dropped | **Data loss caused by the mux**, on any modem. Without the fix-ups (baseline D3) VARA got the whole message and sent it before closing | Make every modem drain like VARA does, with VarAC's pieces too. **Fixed 2026-12-05:** F3 also holds while the modem hasn't reported VarAC's last write (wait up to 15 s for the report); after `BUFFER 0` it waits 5 s for VarAC's next piece, and a new piece keeps the hold going; the hold time (`hold_disconnect_secs`) restarts whenever `BUFFER` falls or VarAC writes. Unit tests `x8_*`; replay of the 2026-12-05 logs: both tries held, nothing dropped. **Checked on the bench** 2026-12-05 17:44-17:50 UTC (VARA 4.9.2, `mux.toml`): late press, `DISCONNECT` held 4 min with 1981 B queued, sent 5 s after `BUFFER 0`, all 2024 B delivered byte-exact; early press (6 s after `&IT&`, before the message), held "not reported", and the 2006 B message that followed went to the modem |
| X9 | When VarAC's connection closed mid-session (phase 0), the mux sent `ABORT`, which drops the link at this end only | Bench 2026-12-05 (test 5): N1CALL's VarAC closed during a transfer; N1CALL's VARA closed in 3 s, but N0CALL's VARA kept trying and gave up 60 s later with 123 B queued ("DATA LOSS", a real one) | The other station hangs for a minute and loses what was queued | **Fixed 2026-12-05:** a link that is up gets a `DISCONNECT` as if VarAC had pressed Disconnect (held by F3 while data is queued, so it drains first); a call not yet connected gets `ABORT`. If the modem never closes the link, the F5 watchdog sends `ABORT` even with `watchdog_send_abort = false`, since VarAC can't. Unit tests `x9_*`. **Bench 2026-12-05 17:50 UTC:** the mux sent `DISCONNECT` as designed and N1CALL's VARA closed in 3.4 s, but its disconnect frame collided with N0CALL's next data frame (VARA problem R8, [`04`](04-vara-baseline-summary.md)), so N0CALL still gave up only after 64 s, losing 1834 B. Nothing more the mux can do here |

Things the multiplexer **cannot** fix are listed in section 6 and need to go to the Mercury developers.

## 4. Fix-ups in detail

### F1. Remove `0x00` from the command port (P1)
- **Seen:** every capture. Mercury sends one `0x00` byte, with no CR, when the command port has been quiet for 30 s. VARA never does.
- **Fix:** the command port is CR-terminated text, so remove every `0x00` byte before line parsing. Never forward an empty line.
- **Risk:** none; `0x00` is never valid in a command.
- **Test:** replay `..._fader-sweep-from-30.6.pcapng`. VarAC's side should receive no `0x00`, and every other byte unchanged.

### F2. Remove `0x00` from the data port, at message boundaries only (P1)
- **Seen:** -15.1 dB capture, 153.7 s (N0CALL) and 173.6 / 183.7 s (N1CALL), while connected, exactly 30 s after the last data. Within 1 s of one at 203.6 s, VarAC sent an empty `0 ` message, possibly in reaction.
- **Why not strip every `0x00`:** the data port carries VarAC's own data. Chat is length-prefixed text (`NN text`). File transfers may be binary and could legitimately contain `0x00`.
- **Fix:** track VarAC's framing in the Mercury-to-VarAC stream: a decimal length, a space, then that many bytes. At a message boundary (where a length digit is expected), drop any `0x00`. Inside a message, pass every byte through.
- **Open:** confirm VarAC's framing for file transfers and other non-chat traffic before relying on it. If the framing isn't known, fall back to dropping a `0x00` that arrives **alone in its own TCP read** after at least 25 s of silence. That is the signature of Mercury's keepalive.
- **Test:** all captures with mid-QSO keepalives. Compare VarAC's received stream with Mercury's, minus the keepalive bytes. Also build a synthetic stream containing a binary message with embedded `0x00`, which must come through unchanged.

### F3. Don't let queued data be dropped at disconnect (P1)
- **Seen:**
  - -15.1 dB: N1CALL's `RR. 73 <DISC>` and N0CALL's `73` were never delivered. N1CALL then reported `BUFFER 0`.
  - -37.9 dB: N1CALL's `<DISC>` was discarded with `BUFFER 0`, with no frames lost.
- **Cause:** when `DISCONNECT` arrives while data is queued (and the other side is also disconnecting), Mercury drains for up to `disconnect_drain_timeout_s` and then throws the rest away. It still reports `BUFFER 0`, so VarAC believes the data was sent.
- **Fix:**
  1. When VarAC sends `DISCONNECT` while the last `BUFFER` was above 0, **hold** the `DISCONNECT`, reply `OK` to VarAC, and forward it once Mercury reports `BUFFER 0` or the hold time runs out.
     The default hold is 120 s, enough for about three 31 BPS frame exchanges. Make it configurable.
  2. If `DISCONNECTED` arrives while the tracked buffer was above 0 and no `BUFFER 0` came while still connected, **log a data-loss event** with the byte count. VarAC has no message for this, so the log and the multiplexer's UI are where it shows.
- **Spec:** `DISCONNECT` means "disconnect the link, once the TX buffer is empty", and `BUFFER` is sent "when VARA adds data to queue or removes acked bytes". So `BUFFER 0` means delivered, and F3 restores documented VARA behaviour. Mercury breaks both (U2).
- **Note:** VarAC itself sends `DISCONNECT` 0.15-0.7 s after `BUFFER 0` when its own `<DISC>` is delivered, so in a normal disconnect the hold never triggers.
- **Baseline 2026-11-22:** on a clean link Mercury drains the disconnecting station's own queue first (D3: 1849 B, 78 s). Still lost: the **other** station's queue (D4, D6, C12), and data VarAC writes after its own `DISCONNECT` (D6). See M1. F3 can't help with either.
- **Baseline, VARA:** D3 delivered all 2006 B after the `DISCONNECT`. See X4 for the watchdog.
- **Test:** replay the -15.1 dB disconnect: the hold should trigger and the loss should be logged. On the bench: queue a message, then disconnect immediately at -15 dB, and check it arrives.

### F4. Stop data leaking into the next QSO (P1)
- **Seen:** at the end of the -15.1 dB run, VarAC wrote `0 ` (2 bytes) after `DISCONNECTED`. Mercury reported `BUFFER 2` 1 s after the next `CONNECTED`, 27 minutes later, and delivered those bytes to the new QSO.
- **Fix:**
  1. Drop VarAC data-port writes while not `CONNECTED`, and log them.
  2. Clear Mercury's send buffer on `DISCONNECTED` and just before forwarding `CONNECT`, if Mercury supports `CLEANTXBUFFER`.
     The spec lists `CLEANTXBUFFER` with three replies (see F12). **Mercury answers `WRONG`** (D8), so `clean_tx_buffer` stays off.
     On 2026-11-17 VarAC sent it to VARA after `DISCONNECTED`. In the baseline runs it hasn't (VARA D1 included). It did send it to Mercury in D8.
  3. If Mercury reports `BUFFER n > 0` right after `CONNECTED` when VarAC has written nothing, log it as leaked data.
- **Open:** does VARA drop or queue data written while disconnected? VarAC may rely on that behaviour (for example, writing before `CONNECTED` arrives). Check with a VARA capture before choosing between dropping and holding until `CONNECTED`.
- **Test:** bench test: write to 8301 while idle, then connect. Nothing should reach the other station.

### F5. Make disconnects predictable (P2)
- **Seen:**
  - -15.1 dB: a 30 s stall; `DISCONNECT` was sent 3 times.
  - -36.4 dB: 114 s. The disconnect frame was lost and not resent until the other side checked in.
  - -37.9 dB: 90 s, with two `DISCONNECT` from each side.
  - You pressed Disconnect by hand twice.
- **What the multiplexer can do:**
  1. Forward only the **first** `DISCONNECT` per session. Answer repeats with `OK` locally.
  2. **Watchdog:** if no `DISCONNECTED` arrives within a set time (default 150 s), force the session closed. Send Mercury's `ABORT` (accepted, D7; `watchdog_send_abort` is off by default). Otherwise tell VarAC `DISCONNECTED` and reset the multiplexer's state.
  3. Recommend a lower `disconnect_drain_timeout_s` (about 10 s) once F3 holds data in the multiplexer instead. To be confirmed by a bench test.
  4. **`ABORT` from VarAC** (spec: "disconnect the link immediately, dirty disconnect"). Forward it. If Mercury answers `WRONG`, or no `DISCONNECTED` arrives within about 10 s, close the session locally and send VarAC `DISCONNECTED`.
- **Baseline:** Mercury answers `ABORT` with `OK` + `DISCONNECTED` within 2 ms, but the other station was told only 44.5 s later (D7). VarAC sends about one `DISCONNECT` per click (28 in D6). VARA answers a repeat with `OK` and nothing changes (D3).
- **Bugs:** X3, X4 and X5 (section 3.3). VARA takes 13.6 s to end an `ABORT` (D7).
- **Limit:** the missing resend of the disconnect frame is inside Mercury's ARQ protocol (section 6, U1).

### F6. Report a busy channel (P2)
- **Seen:** VARA sends `BUSY ON/OFF` continuously. Mercury never does with `busy_detect = false`, the default in both INIs. VarAC uses BUSY to avoid calling or beaconing over other stations. The [Mercury Ascending page](https://n0call.net/software/mercury-ascending) notes the same problem from on-air use.
- **Fix, in order:**
  1. Set `[channel] busy_detect = true` and capture whether Mercury then sends `BUSY ON/OFF` lines. If it does, nothing more is needed apart from checking the timing against VARA.
     The INI already has `busy_threshold_db`, `busy_hysteresis_db`, `busy_on_debounce_ms` and `busy_hang_ms`.
  2. If not, detect busy in the multiplexer from the receive audio: in-band energy against the noise floor, using the same capture method as `Measure-BusLevel.ps1`. Send `BUSY ON` / `BUSY OFF` with hysteresis.
- **Correction (2026-11-19):** the VARA capture shows `OK | PTT ON | BUSY ON` and `PTT OFF | DISCONNECTED | BUSY OFF`. So VARA does report BUSY around its own link activity, not only for other stations. Match VARA's timing on the bench instead of assuming either way.
- **VARA baseline (A5):** idle on noise alone, VARA sends `BUSY ON`/`OFF` pairs about every 20-70 s, each lasting 1.4-1.5 s, and VarAC sends nothing in reply.
- **Test:** inject a third-party signal (a voice clip or another modem) on the bench and compare BUSY timing with VARA's.

### F7. Rewrite `BITRATE` into VARA 4.9's format (P3, revised 2026-11-19)
- **Spec:** `BITRATE (SL) value BPS`, which is exactly what Mercury sends. VARA 4.9 sends `BITRATE (6)  270 bps TX` instead. So Mercury follows the spec and VARA departs from it.
- **Change:** lowered to P3. Default the rewrite to **off**, and turn it on only if VarAC is seen to handle the two formats differently (speed display, statistics).
- **Seen:** VARA sends `BITRATE (6)  270 bps TX` (two spaces, lowercase `bps`, RX/TX). Mercury sends `BITRATE (3) 321 BPS` (one space, uppercase, no direction), and also sends it repeatedly while receiving.
- **Fix:** rewrite to `BITRATE (<n>)  <rate> bps <RX|TX>`.
  - **Direction:** `TX` if Mercury's next line in the same burst is `PTT ON`; `RX` if it comes with an `SN` line, as on a received frame.
  - **Rate:** keep Mercury's real rate.
  - **Level number:** leave Mercury's number at first (3, 4, 15, 16, 103). **Open:** does VarAC use the level number (for speed statistics or display)? If so, map the data speeds to a VARA-like 1..n order of increasing speed (103 to 1, 15 to 2, 4 to 3, 3 to 4). Speed 16 (30 BPS) is only used for calls.
  - Pass repeated identical `BITRATE` lines through at most once per state change.
- **Test:** replay the -24.4 dB capture, which has all speeds and both directions.

### F8. Optional connect timeout (P2)
- **Seen:** an unanswered call runs until Mercury gives up (`DISCONNECTED` after about 233 s; `call_max_s = 300`). Per the Mercury Ascending notes, VARA gives up after about 15 tries and sends a CW ID. VarAC shows "still trying" the whole time. Measured in C2: VARA keyed 17 times and gave up after 52.7 s.
- **Trade-off:** at the weak-signal edge (-37.9 dB) the connect only succeeded after 256 s, so a short timeout would turn marginal connects into failures.
- **Fix:** a configurable connect timeout, **off by default**. When set, send `DISCONNECT` to Mercury when it expires and give VarAC a `DISCONNECTED`. The CW ID is out of scope; Mercury has no CW keyer.

### F9. `PENDING` / `CANCELPENDING` around KISS broadcasts (dropped 2026-11-19)
- **Spec:** `PENDING` means "a Connect Request has been detected", so the host can hold scanning. Generating it for our own broadcasts would misuse it. VARA's behaviour here is undocumented and VarAC worked without it, so this is dropped.
- **Seen:** while sending a KISS broadcast, VARA reports `PENDING`, `BUSY ON` and `BITRATE … TX`, then `CANCELPENDING`. Mercury reports only `BITRATE` and `PTT`.
- **Fix:** when a KISS frame from VarAC is followed by `PTT ON`, send `PENDING`; after `PTT OFF`, send `CANCELPENDING`.
  Only add this if VarAC is found to depend on it. It worked without it in testing.
- **VARA baseline (C13):** VARA did wrap VarAC's KISS send in `PENDING`/`CANCELPENDING`, whatever the spec says. F9 stays dropped, because VarAC works without it on Mercury. The mux's own handling is X2.

### F10. `UNENCRYPTED LINK` (P3)
- VARA sent it with its first connect-handshake transmission, about 5 s before `CONNECTED`. Mercury never does. The spec also lists `ENCRYPTED LINK`, `ENCRYPTION DISABLED` and `ENCRYPTION READY`; none were seen. VarAC worked without it. Generate it before forwarding `CONNECTED` only if VarAC is found to need it (for example, for a link-status icon).

### F11. `VERSION` (P3)
- Mercury answers `VERSION` with `VARA version 4.9.0 registered`. Pass it through unchanged, since VarAC may check it. Record Mercury's real version in the multiplexer's log and UI.

### F12. Answer VarAC's `CLEANTXBUFFER` the VARA way (P1, added 2026-11-19)
- **Seen:** with VARA, VarAC sent `CLEANTXBUFFER` twice, 2.7 s after `DISCONNECTED` (good-QSO capture, 381.958 s and 382.014 s). VARA answered `CLEANTXBUFFER BUFFEREMPTY` both times.
- **Spec:** "Erase the transmission buffer, in case of transmission have not started yet". The replies are `BUFFEREMPTY`, `FAILED` ("unable to erase the TX buffer at this moment") or `OK` ("TX buffer erased"). The PDF prints them without the space, but VARA sends `CLEANTXBUFFER BUFFEREMPTY`.
- **Mercury (D8, 2026-11-22):** answers `WRONG`, and the send carries on. VarAC retried 20 times in 10 s.
- **Fix (built):** when Mercury answers `WRONG`, VarAC gets `CLEANTXBUFFER BUFFEREMPTY` if the last `BUFFER` was 0, otherwise `CLEANTXBUFFER FAILED`. Any other reply passes through. The mux never makes up an `OK`.
- **Checked:** replay of D8. **Open:** whether VarAC stops retrying after `FAILED` (live), and VARA's reply in D8.

### F13. Modem health from `IAMALIVE` (P2, added 2026-11-19)
- **Spec:** `IAMALIVE` every 60 s, and `MISSING SOUNDCARD` when the USB sound card driver crashes. Mercury sends `IAMALIVE` every 60 s, as specified, but has no sound-card report.
- **Fix:** mark the modem unresponsive in the log and on the status page if no `IAMALIVE` (or any command-port traffic) arrives for 150 s while connected.
  This can't detect a sound-card failure while Mercury itself keeps running. That needs U8.

### F14. Send broadcasts at the slowest mode (P2, added 2026-11-20)
**Evidence:**
- On air, all 5 of Mercury's broadcasts went out at `BITRATE (3) 321 BPS` (DATAC3), each taking 3.8-3.9 s. VARA sent its broadcast at `BITRATE (2) 41 bps`, taking 11.4 s. See `mercury-issues.md` section 6.
- The SNR sweep shows 321 BPS needs about +5 dB. So a Mercury broadcast only reaches stations with a strong signal.

**What Mercury offers** (`docs/TNC.md` and `docs/MODES.md` in the Rhizomatica source, commit 855f361):
- Broadcasts are sent and received at the **listen mode**: the payload mode Mercury sits on while no session is up. It defaults to `-m 1`, DATAC3.
- `MODE <index>` sets the listen mode at runtime, and `MODE` reports it (`MODE 12 MFSK500`).
  - Mercury replies `OK`; `BUSY` if a session is up; `WRONG` for an index that can't be switched at runtime.
  - The setting holds until Mercury restarts.
  - The installed 1.9.24 has the command. Its exe contains the `MODE -1 UNKNOWN` reply string.
- The INI has no listen-mode setting. Only the `-m` startup option and `MODE` can change it.
- It doesn't change ARQ sessions: each session still starts at the speed its connect SNR supports.

Modes that can be switched at runtime, slowest first:

| `MODE` | Mode | Width | Frame | Max VarAC text¹ | On air² | Decodes at |
|---|---|---|---|---|---|---|
| **12** | **MFSK500** | 500 Hz | 98 B | 77 chars | ~26 s | 90 % at -14.1 dB AWGN, -10.4 dB moderate fading |
| 11 | MFSK | 1000 Hz | 98 B | 77 chars | ~13.5 s | 50 % at -11.2 dB AWGN |
| 7 | DATAC15 | 187 Hz | 30 B | 9 chars | 3.7 s | 70 % at -7 dB |
| 3 | DATAC4 | 250 Hz | 54 B | 33 chars | 5.2 s | 90 % at -4 dB |
| 1 | DATAC3 (default) | 562 Hz | 126 B | 105 chars | 3.2 s | 74 % at 0 dB |

¹ The frame size, minus 3 bytes of Mercury header and length, minus VarAC V16's 18-byte AX.25 header (two 8-byte addresses, control and PID; 16 bytes in the 2026-11-17 captures). 105 was measured in E2. **Mercury doesn't split broadcasts across frames.** Anything longer is cut off.
² Each frame is padded to full size, so every broadcast takes this long however short the text.

**Fix:** set MFSK500 (`MODE 12`) for each instance and keep it set.
- **When to check:** 2 s after VarAC's command port goes quiet, at these points:
  - when the modem command connection opens, so after VarAC's startup commands
  - after each `DISCONNECTED`, including one the mux generates itself
  - after VarAC sends any `BW…` command, in case changing bandwidth resets the listen mode
- **How:** only while Idle.
  - Query with `MODE`. If Mercury isn't on the target mode, send `MODE 12`, then query again 1 s later.
  - After 2 tries, warn, and wait for the next check.
  - If Mercury answers `WRONG` to the query, it is older than 1.9.20. Warn once, and don't try again until Mercury's connection reopens.
- **Hide the replies:** Mercury's replies (`OK`, `MODE …`, `BUSY`, `WRONG`) are swallowed with the same logic as F5/F12, so VarAC never sees them.
- **Warn about long broadcasts.** If a KISS `0x01` frame from VarAC is longer than the mode's frame minus 3 bytes, log a warning that Mercury will cut it off. Still pass it through.
- **Show it on the status page:** the listen mode reported by Mercury, and a counter of broadcasts that will be cut off.
- **Config:** `broadcast_mode = 12`. Use `-1` to leave Mercury's mode alone. Any runtime-switchable index from the table is allowed.

**Things to check before going on air:**
1. **Hearing each other.** Mercury decodes broadcasts at its own listen mode.
   - `TNC.md` says MFSK and MFSK500 are also the call-listening modes, "heard by a station with `LISTEN ON`", whatever its listen mode. But it says this about station messages (KISS `0x03`), not VarAC's `0x01` broadcasts.
   - If `0x01` broadcasts aren't covered, every station on the net needs the same mode. A mux station on MFSK500 wouldn't hear DATAC3 broadcasts from stock Mercury users, and they wouldn't hear it.
   - MONITOR mode decodes every mode, but it reports on the command port, not on KISS.
2. **Length.** 77 characters of text is the limit (VarAC V16's AX.25 header is 18 bytes, measured 2026-11-22). VarAC itself allows 150.
   - The test broadcasts were 37-47 characters, so they fit.
   - Anything from 78 to 150 characters is cut off (F17 warns).
3. **Airtime.** About 26 s per broadcast, compared with 11.4 s for VARA and 3.9 s for DATAC3 now.
   - MFSK (`MODE 11`) halves this, but it is 1 kHz wide, twice VarAC's 500 Hz channel.
   - DATAC4 (`MODE 3`) takes 5.2 s and works to about -4 dB, but it fits only 33 characters.

### F15. Reset VarAC when the modem closes (P2, added 2026-11-22)
- **Seen (A6):** Mercury closed and the mux closed VarAC's 3 connections normally (FIN). VarAC left them half-closed and sent nothing. It reconnected only after the operator changed the bandwidth, which wrote to the dead socket. A reset is noticed (54-68 s).
- **Fix (built):** when the modem closes a connection, close VarAC's side with a reset. `reset_app_on_modem_close`.
- **Checked:** fake-modem test, and once on the bench (2026-11-23). **Open:** repeat by restarting a Mercury window, and fix X3 first.

### F16. Make `BUFFER` count down (P2, added 2026-11-22)
- **Seen (C7, C10):** Mercury repeats the full `BUFFER` about every 50 s, then 0. VARA lowers it as frames are acknowledged (C7: 43 B steps), and that drives VarAC's %.
- **Fix (built):** count data frames as they're keyed (one `BITRATE` line per frame before `PTT ON`) and give VarAC the remaining bytes, never below 1 until Mercury's real `BUFFER 0`. `estimate_buffer`.
- **Limits:** it counts frames sent, not acknowledged. MFSK frames aren't counted, so there's no estimate while they're in use. **Must be off for a modem that counts down itself (X1).**
- **Checked:** replay of C7, and live (a 237 B file: 241, 121, 1, 0).

### F17. Broadcasts longer than one frame (P2, added 2026-11-22)
- **Seen (E2):** VarAC allows 150 characters. Mercury sent one DATAC3 frame and delivered 105. The rest was dropped, with no error to either side.
- **Fix (partly built):** warn when a broadcast is longer than the listen mode's frame, assuming DATAC3 when the mode is unknown. Splitting it would need VarAC to join the pieces, which is untested.

### F18. Don't let Mercury answer calls without VarAC (P2, added 2026-11-23)
- **Seen:** Mercury answered a call while N1CALL's VarAC wasn't connected, because it keeps MYCALL and `LISTEN ON`.
- **Fix (built):** send `LISTEN OFF` when VarAC's command connection closes. VarAC sends `LISTEN ON` when it comes back. `listen_off_when_app_gone`.
- **Checked:** fake-modem test and bench (2026-11-23). **Limit:** doesn't help if VarAC is already gone when the mux starts.

### Loss warnings (M1, always on)
- **`UnsentAcked`:** Mercury says `BUFFER 0`, but fewer bytes were keyed than VarAC wrote.
- **`DrainThenClosed`:** the other station closes the link within 5 s of `BUFFER 0`, and the frame count can't confirm the data went out.
- They replace SuspectDrain, which gave false alarms. Replay of the Mercury logs: every warning is a real loss. On VARA, `UnsentAcked` is false (X1).

### F19. Send VarAC's ABORT to Data2G as DISCONNECT (added 2026-12-11, docs/07 M3)
- **Problem (docs/07, G10):** Data2G answers `ABORT` with `DISCONNECTED` and `OK` in 2 ms and sends nothing on the air, so the other station stays connected for 60-90 s. VARA's `ABORT` tells the other side (13.6 s in baseline D7).
- **Fix (built):** while a link is up on Data2G and no `DISCONNECT` has gone out yet (none sent, or F3 still holding it), VarAC's `ABORT` is answered `OK` by the mux and sent to Data2G as `DISCONNECT`, which Data2G tells the other station. If no `DISCONNECTED` comes within `abort_as_disconnect_secs` (15 s), the real `ABORT` follows, watched by F5's `abort_fallback_secs`. A second `ABORT` from VarAC, an `ABORT` after the `DISCONNECT` went out, or one before a link is up (a call being cancelled) passes as it is. Other modems: unchanged. Log: `F19 <modem>: VarAC's ABORT sent as DISCONNECT …`.

### F20. Close a Data2G link when nothing is heard from the other station (added 2026-12-11, docs/07 M4)
- **Problem (docs/07, G10, G11):** a Data2G station whose partner has gone (a local `ABORT` on the other side, or a one-way path) stays connected for 60-90 s or more; in D8 one side never gave up. VARA gives up in about a minute on both sides.
- **What "heard" means:** Data2G raises `BUSY ON` at the end of every frame it hears from the other station. In the baseline sessions the longest gap was 37 s (keepalive frames every 25-30 s); in D7, the station left alone went 62 s with no `BUSY` while it kept keying every 8-13 s. Its own keydowns don't raise `BUSY`.
- **Fix (built):** in a Data2G session, the last `CONNECTED`, `BUSY ON` from the session modem or data from it counts as heard. After `dead_link_secs` (60 s) with none, while no `DISCONNECT` has gone out (F3 may be holding one), the mux sends `DISCONNECT`, and `ABORT` after F19's `abort_as_disconnect_secs` (default 15 s; 15 s also when F19 is off) if no `DISCONNECTED` came; Data2G's `ABORT` closes at once. VarAC is told by the modem's own `DISCONNECTED`. Other modems: unchanged. Log: `F20: nothing heard from the other station for 60 s; …`.

### F21. VARA-style `BITRATE` from Data2G's `MODE` lines (added 2026-12-11, docs/07 M5)
- **Problem (docs/07, G3, G4):** Data2G sends no `BITRATE`, so VarAC shows no speed; instead it sends `MODE <name>` before every frame it sends (then `PTT ON`) or has heard (then `BUSY OFF`), a line VARA never sends.
- **Fix (built):** `src/data2g_modes.rs` holds Data2G's 54 modes from `data2g-host --list-modes` (1.0.0-beta1): name, bandwidth, bytes per block, blocks per full frame, airtime. The rate is a full frame's payload over its airtime (nominal, before compression and turnarounds: 256-QAM 1953 bps, `n10-qpsk-r1/3` 214 bps, `fsk8w50-r1/2` 38 bps). The level is the rank by rate among the modes a session of that width can use, 1-21 at 500 Hz. A `MODE` line becomes `BITRATE (n)  r bps TX` or `RX` through F7's direction logic (TX if `PTT ON` follows, otherwise RX), repeats are dropped (`bitrate_dedupe`), F7's VARA renumbering is not applied to Data2G's levels, ACK modes' lines are dropped, and a mode not in the table passes as it came. The status page shows the last `BITRATE`. If a new Data2G version changes its modes, regenerate the table from `--list-modes`.

### F22. VARA's version wording for Data2G and Mercury (added 2026-12-12, docs/07 G15)
- **Problem:** VarAC only reads VARA's own `VERSION` answer (`VERSION VARA HF v4.9.3`, `VERSION VARA FM v4.4.3`): it logs the words after `VERSION` (`VARA version: VARA HF v4.9.3`) and seems to need VARA's three words. Data2G answers `VERSION Data2G 1.0.0-beta1`, and VarAC logs `Error: Failed to read VARA version: Index was outside the bounds of the array.`: both bench VarACs at every start with Data2G as the TX modem (24 of 24), never with VARA. VarAC carried on working (calls, chat, Abort, disconnects). Mercury answers `VARA version 4.9.0 registered`, which VarAC ignores (no version logged, no error).
- **First try (2026-12-12), not enough:** a `v` before Data2G's number (`VERSION Data2G v1.0.0-beta1`). VarAC logged `VARA version: Data2G v1.0.0-beta1` and the same error.
- **Fix (built):** when Data2G or Mercury answers VarAC's `VERSION`, VarAC is told `version_to_app`, by default `VERSION VARA HF v4.9.3`, the current VARA HF's own answer (operator's decision). VarAC then doesn't know which modem it is; the status page and the traffic log show the modem's own answer, and the log says `F22 "VERSION Data2G 1.0.0-beta1" sent to VarAC as "VERSION VARA HF v4.9.3"`. VARA's own answer passes as it is. Answers to the mux's own `VERSION` question aren't passed on. Off: `version_to_app = ""`. Tests `f22_*`.
- **Bench, 2026-12-12 (logs `logs/N*-20261212-163951.jsonl`):** VarAC restarted with Data2G as TX at 11:41:33 local. The mux logged `F22 "VERSION Data2G 1.0.0-beta1" sent to VarAC as "VERSION VARA HF v4.9.3"`; VarAC logged `VARA version: VARA HF v4.9.3` and **no "Failed to read VARA version"**. **Mercury as TX** (N0CALL, 11:45:56): `F22 "VARA version 4.9.0 registered" sent to VarAC as "VERSION VARA HF v4.9.3"`; VarAC (V16.1.8) logged `VARA version: VARA HF v4.9.3`, no error, and the call to N1CALL that followed worked.
- **What VARA sends** (from the mux logs, bytes as logged): VarAC's `VERSION\r` is answered with one line, `VERSION VARA HF v4.9.3\r` (`56 45 52 53 49 4f 4e 20 56 41 52 41 20 48 46 20 76 34 2e 39 2e 33 0d`); 68 answers passed to VarAC (v4.8.9 ×27, v4.9.2 ×32, v4.9.3 ×9), all in that form. The `OK` after it in the stream is the answer to VarAC's next command, `MYCALL`. VARA FM's answer hasn't been captured byte for byte (VarAC logs `VARA FM v4.4.3`). F22's line is the same bytes as VARA 4.9.3's.
- **Not F22: VarAC's "Unable to read data from KISS stream of VARA modem"** with a "Thread was being aborted" stack, seen at the same restart. VarAC closes the command and data links when it disconnects from the modem, but not the KISS link (the mux saw no KISS close); when it reconnects it stops the old KISS reader, and logs that. The new KISS link came up and stayed up. VarAC has logged it 46 times on this PC since 2026-11-10, before the mux existed and with VARA alone. Harmless.
- **Upstream:** a VarAC that accepted other modems' versions would make this unneeded.

### F23. VARA-style `SN` from Data2G's `REF` lines (added 2026-12-12, docs/07 G2)
- **Problem (docs/07, G2):** Data2G sends no `SN` lines, so VarAC's QSOs carry no `<R+nn>` report, ping (E5) gets no answer and Pathfinder replies `R+00`.
- **What Data2G offers** ([arq.md](https://github.com/arodland/Data2G/blob/master/docs/arq.md) §9, [broadcast.md](https://github.com/arodland/Data2G/blob/master/docs/broadcast.md) §5): every burst it hears becomes `REF id end offset snr` (snr the pilot SNR, dB in 2500 Hz; `… snr LOST` for one heard but not decoded), sent only to a command client that has sent `DATA2G ON` or a `HAND` command. `SN` is a question (`SN snr` for the session's last decoded burst, `WRONG` outside a session). `DATA2G ON` would also change `BUFFER`, `CLEANTXBUFFER` and `DISCONNECTED`, so it isn't used. 1.0.0-beta1 has `REF`, `HAND` and `SN` (strings in `data2g-host.exe`), not yet `RXMODE`.
- **Fix (built):** once the modem is known to be Data2G (from the config, or its `VERSION`), the mux sends `HAND CANCEL` once per connection (it stops a waiting Hand, of which there is none; always `OK`, which isn't passed on). Then:
  - each `REF` line is kept from VarAC (as is any `HAND` line); a decoded burst's snr is remembered and shown on the status page;
  - **in a session** VarAC gets `SN snr` at once for each decoded burst, as VARA gives one per frame heard (after a held `BITRATE`, the order Mercury and VARA use);
  - **before `CQFRAME`, `PENDING`, `CONNECTED`** and each **KISS frame** passed to VarAC, it gets the `SN` of the last decoded burst if that came in the last 2 s and hasn't been given yet; if not, a `REF` arriving within 1 s after the line is given at once (in case Data2G sends it second);
  - `LOST` bursts give no `SN`. The traffic log keeps the `REF` lines as Data2G sent them.
  - **Order (bench, 2026-12-12):** Data2G 1.0.0-beta1 sends the `REF` *after* the line it caused, in the same read (`CQFRAME N0CALL-2 500|REF 65 5520.64 -0.0 13.3|BUSY OFF`); VARA sends `SN` before. The mux moves a `REF` ahead of the `CQFRAME`, `PENDING` or `CONNECTED` just before it in the same read, so VarAC gets `SN 13.3` then `CQFRAME`. The first test showed `REF` lines arrive after `HAND CANCEL`, and SNR 13.2-13.3 on this bench (one CQ 41.7).
- **Not done:** KISS `REFS ON` (pairs a `REF` with its broadcast frames on the KISS port; needs the mux to take Data2G's SetHardware frames out of the KISS stream); asking `SN` as a fallback.
- **Bench, 2026-12-12** (Mercury + Data2G per station, Data2G as TX, -30 dB AWGN; logs `logs/N*-20261212-171547.jsonl`). Off: `data2g_snr = false`. Tests `f23_*`.
  - **CQ** (12:22:37, 12:22:47): N1CALL's VarAC got `SN 41.8` / `SN 13.3` before each `CQFRAME N0CALL-2 500` and **listed the CQ with its SNR** (operator).
  - **Call** N1CALL → N0CALL (12:27:09-12:29:08): `SN` before `CONNECTED` on both sides, then one per burst heard. **Reports exchanged:** N0CALL sent `de N0CALL <R+48>` (from `SN 47.5` at its `CONNECTED`), N1CALL sent `de N1CALL <R+13>` (from `SN 13.4`, the first data burst). VarAC showed the SNR (operator).
  - **Ping** N0CALL → `N1CALL-T` (12:31:01-12:31:23): N1CALL's VarAC answered `<R+51>` (from `SN 50.6` at `CONNECTED`) and N0CALL closed the link: **ping works** (it didn't without `SN`, docs/07 E5).
  - **Pathfinder** N0CALL → N1CALL (12:35:30-12:35:58): N1CALL's VarAC got the request (KISS) with `SN 51.3` and answered `R+51` by KISS; N0CALL got the answer with `SN 51.6`. **Pathfinder reports a real SNR** (it said `R+00` without `SN`). At N1CALL the `REF` came just after the KISS frame (they're separate connections), so the SN followed it in the same instant (the 1 s late rule); VarAC still used it.
  - **The numbers jump (G17, Data2G's):** on the same steady bench, bursts read in two groups: **40-51 dB** for the call, its answer, CQs after a quiet spell, `DISC` and the bursts after it; **4-14 dB** for data and ACK bursts and the second CQ of a pair. So the `<R+nn>` VarAC sends depends on which burst came last: +48 and +51 from the call bursts, +13 from a data burst. VARA read +15 to +24 on this bench. The mux passes Data2G's numbers as they are.
  - **Fader test** (0, -10, -20 dB on both transmit strips, docs/07 section 6): the readings didn't follow the signal level. The same bursts read the same to 0.1 dB at every setting, and `n10-64l-r3/4` bursts decoded at a reported 5.1-5.4 dB, below that mode's 8.75 dB threshold. Data2G's measurement, not the bench's levels.

### F24. Data2G broadcasts within 500 Hz (added 2026-12-23)
- **Problem:** Data2G sends KISS broadcasts in `qpsk-r1/5`, 1200 Hz wide, whatever VarAC's bandwidth: `BW500` sets the width of sessions only. Seen on the bench 2026-12-12 with VarAC on `BW500` (docs/07 E1, E2). CQs and beacons are not affected: `CQFRAME` carries its own width.
- **What Data2G offers** ([broadcast.md](https://github.com/arodland/Data2G/blob/master/docs/broadcast.md) §5, and the 1.0.0-beta1 source): `BCAST MODE 0 <mode>` on the command port sets the mode of KISS port 0, the one VarAC uses. It answers `OK`, or `WRONG` for a mode it doesn't have or one wider than its `--kiss-bw`. It goes back to the start-up mode when the command client disconnects. In every release since 0.1.0.
- **Fix (built):** once the modem is known to be Data2G, the mux sends `BCAST MODE 0 n10-qpsk-r1/5` (500 Hz) once per connection, before VarAC's setup. The answer isn't passed on; `WRONG` gives a warning in the log.
- **Data2G's `BCAST` lines:** after any `BCAST` command, Data2G reports the broadcasts it hears (`BCAST 0 HEARD`, `BCAST * MISSED`, `BCAST 0 LOST`). VARA sends no such lines, so they are kept from VarAC (the traffic log has them). If VarAC ever sends a `BCAST` command itself, it gets its answers and these lines.
- **Start-up argument:** the setup wizard and `Start-Data2G.ps1` also give Data2G `--kiss-bw 500`, so it refuses wider broadcast modes. They leave it out if the arguments have `--kiss-bw` or `--broadcast-mode` already, or if Data2G's settings file saves a broadcast mode (Data2G doesn't start its modem with one wider than `--kiss-bw`).
- **The mux's setting wins** over a `--broadcast-mode` argument or a mode saved in Data2G's settings file, since it is sent once Data2G is running.
- **A wider mode:** with `data2g_broadcast_mode = "qpsk-r1/5"` take `--kiss-bw 500` out of the arguments too, or Data2G answers `WRONG`. `""` = off.
- **Cost:** a 150-character broadcast takes 14.2 s, against 6.9 s at `qpsk-r1/5`. Two in a row stay under VarAC's 25 s PTT limit: VarAC sends the second 12-13 s after the first, and Data2G released PTT between them (bench 2026-12-23), though its documentation says queued ones share one transmission.
- **Other stations:** Data2G's documentation says it decodes every mode whatever its own broadcast mode, so stations with Data2G's defaults should hear these. Confirmed on the bench 2026-12-23 (1.0.0-beta1 at both ends).
- Tests `f24_*`.

## 5. Pass through unchanged
These matched VARA, or VarAC handled them correctly:
- `CONNECT`, `CONNECTED <a> <b> <bw>` (same format), `PENDING`, `CANCELPENDING`, `DISCONNECTED`, `PTT ON/OFF`, `IAMALIVE`, `SN x.x`, and `OK` replies to startup commands.
- VarAC's startup commands, as sent to Mercury: `VERSION`, `MYCALL N0CALL N0CALL-T`, `LISTEN ON`, `CHAT ON`, `BW500`, `TUNE ?` (Mercury answers `TUNE -15`).
  It also sends `LISTEN CQ` and `IGNOREKISSDCD ON`, which aren't in the spec. Mercury answers `OK`, so pass them through.
- Mercury sends `REGISTERED N0CALL` / `REGISTERED N0CALL-T`, which the spec defines as "call sign registered in VARA". Pass through (see section 10).
- **Long messages split across frames:** Mercury delivers them in pieces (24-byte pieces at 68 BPS). It's one TCP stream and VarAC reassembles them correctly.
- **KISS frames from VarAC:** VarAC uses command byte `0x01` (`C0 01 … C0`), not the usual `0x00`. Both modems accept it, so pass it through byte for byte.
- **KISS frames received by Mercury:** delivered byte-exact with command `0x01` (E1, E8), including directed frames such as `<SMP>` (C13). No translation needed. The E1 tests were DATAC3 to DATAC3; mixed listen modes are still untested (F14).

## 6. Upstream issues for the Mercury developers
These are inside Mercury and can only be worked around:

| ID | Issue | Evidence | Multiplexer workaround |
|---|---|---|---|
| U1 | The station disconnecting never resends a lost disconnect frame. The link stalls until the other side checks in or the drain timer runs out | -15.1 dB (30 s stall), -36.4 dB (114 s) | F5 watchdog |
| U2 | Data still queued at disconnect is discarded, while `BUFFER 0` is reported | -15.1 dB, -37.9 dB; D4, D6, C12 (M1). A clean-link disconnect drains its own side (D3) | F3, loss warnings |
| U3 | `0x00` keepalive on the command and data ports | All 2026-11-17 captures; not seen in the 2026-11-22 build | F1, F2 |
| U4 | The send buffer isn't cleared between sessions | -15.1 dB to -18.2 dB | F4 |
| U5 | Speed step-up doesn't follow SNR. At -24.4 dB, N1CALL went up to 321 BPS on the weaker path while N0CALL stayed at 68/87 BPS all session | -24.4 dB | None |
| U6 | `BITRATE` format differs from VARA | All captures | F7 |
| U7 | No BUSY reports with default settings | All captures | F6 |
| U8 | No `MISSING SOUNDCARD` (or other report) when the audio device fails | Spec; your sound-card problems on 2026-11-17 | F13 (partial) |
| U9 | `CLEANTXBUFFER` is answered `WRONG`. (`ABORT` is accepted) | D8, D7 | F12 |
| U10 | `BUFFER` doesn't count down during a send | C7, C10 (M2) | F16 |
| U11 | A broadcast longer than one frame is cut, with no error | E2 (M4) | F17 (warning) |
| U12 | The other station learns late of a disconnect (15-19 s), an abort (44.5 s) or a lost link (240-260 s) | D1, D2, D7, D8 (M7) | None |
| U13 | A cancelled call is still transmitted | D6 (M8) | None |
| U14 | On a one-way path `PENDING` repeats every 20 s, with 26 s MFSK500 answers | C2 (M9) | None |
| U15 | `SN` reads about 8 points lower on data frames than on control frames | C7 (M10) | None |
| U16 | The first message after connect can wait 25-43 s, and idle polls slow to about 60 s | B2, C1, D2, C10 (M6) | None |
| U17 | Calls are answered with no client attached | 2026-11-23 | F18 |

## 7. Test approach
1. **Replay tests from the captures.** Turn each `.pcapng` into two byte streams per port (Mercury to VarAC, and VarAC to Mercury), with timings. A test harness plays Mercury's side into the multiplexer, plays VarAC's side into it, and compares what comes out with what is expected for each fix.
   The decoded `.txt` transcripts in `data/` make the expected results easy to read.
2. **Bench tests on the loopback setup** (two instances, Voicemeeter, noise generator at -30 dBFS, faders moved together), with packet capture on both the VarAC side and the Mercury side of the multiplexer:
   - -3 dB (clean link): connect, chat, disconnect. The output should match a VARA session line for line, apart from known differences.
   - -15 dB with an immediate disconnect: tests F3 and F5.
   - Writing while idle: tests F4.
   - A third-party signal on the channel: tests F6.
   - -37.9 dB (edge): makes sure the multiplexer doesn't break a marginal connect.
   - Broadcasts (F14):
     - First set N0CALL to `MODE 12` and leave N1CALL on DATAC3 with `LISTEN ON`. Then set both to `MODE 12`.
     - In each case, send N0CALL's broadcast and check whether N1CALL's 8100 delivers it, and with which command byte.
     - Step the faders down to find the lowest SNR that still decodes.
     - Send an 80-character broadcast to see the cut-off.
3. **A VARA reference capture** for the open questions. Needed for F4 (behaviour while disconnected), F6 (BUSY timing), F7 (whether VarAC uses the level number) and `CLEANTXBUFFER`.

## 8. Later: switching between modems
**Planned in [`05-multi-modem-plan.md`](05-multi-modem-plan.md) (2026-12-02).** The first outline, kept for reference:
- One VarAC-facing port set, with several modems behind it (VARA HF, Mercury, others), each with its own adapter.
- Choosing a modem: per call, by station or band, or by trying one and falling back to another.
- Listening: both modems can listen for calls at once, and the multiplexer passes VarAC the first `PENDING`. But both would need the same audio input, and only one can transmit. How to share the audio and PTT is the main open question.

## 9. Open questions
1. ~~VarAC's data-port framing for file transfers~~ **Answered (C10):** files are base64 of gzip in `NN text` messages (`<SF:`/`<SFRD>`/`<SFB>`/`<SFOK>`, or `<SFFA>` on a checksum failure). No raw binary.
2. ~~What Mercury replies to `CLEANTXBUFFER` and `ABORT`~~ **Answered (D7, D8):** `WRONG`, and `OK` + `DISCONNECTED`.
   Still open: when VarAC sends `CLEANTXBUFFER`, and whether it accepts `FAILED` (F12).
3. Whether `busy_detect = true` makes Mercury send `BUSY ON/OFF` (F6).
4. Whether VarAC uses the `BITRATE` level number (F7).
5. What VARA does with data written while disconnected (F4).
6. ~~Implementation language~~ **Decided 2026-11-19: Rust** (tokio), a single `modem-mux.exe` with a TOML config. See [`../README.md`](../README.md).
   Still open: how it is packaged with Mercury Ascending.
7. Whether a station on DATAC3 hears an MFSK500 broadcast (F14). VarAC's maximum broadcast length is probably 150 characters (E2).
8. Which fix-ups should be off for VARA. `mux.example.toml` is for Mercury. X1 covers F16; F14's `MODE` command is untested on VARA.

## 10. Spec review: VARA Protocol Native TNC Commands (10 Oct 2025)

The spec was compared with this plan and with the captures on 2026-11-19.

| Spec item | Plan before | Change |
|---|---|---|
| `DISCONNECT`: disconnect "once the TX buffer is empty" | F3 hold | No code change. F3 now cites the spec: it restores documented behaviour |
| `BUFFER`: sent when data is queued or **acked** bytes removed | F3 loss detection | Confirms `BUFFER 0` means delivered. Mercury's `BUFFER 0` on discard breaks the spec (U2) |
| `ABORT`: immediate "dirty" disconnect | Forwarded, untested | F5 item 4: emulate if Mercury rejects it |
| `CLEANTXBUFFER` with replies `BUFFEREMPTY` / `FAILED` / `OK` | F4 option, off | **New F12 (P1).** VarAC uses it; Mercury's reply is unknown |
| `BITRATE (SL) value BPS` | F7 rewrite, P2, on | **F7 lowered to P3, default off.** Mercury matches the spec; VARA 4.9 doesn't |
| `PENDING` = connect request detected | F9 (P3) | **F9 dropped** |
| `BUSY ON/OFF` | F6 | Note corrected: VARA reports BUSY during its own link activity too |
| `IAMALIVE` every 60 s; `MISSING SOUNDCARD` | Pass through | **New F13** (health warning) and **U8** |
| `UNENCRYPTED LINK` / `ENCRYPTED LINK` / `ENCRYPTION ...` | F10 | Timing corrected: about 5 s before `CONNECTED` |
| `REGISTERED Call`, `LINK REGISTERED` / `UNREGISTERED` | Not covered | Pass through. Mercury claims `REGISTERED` and "VARA version 4.9.0 registered". The mux won't add or alter registration lines, and logs the real modem identity separately (F11) |
| `CQFRAME` | Not covered | Not seen in the 2026-11-17 captures. **Corrected 2026-11-22:** VarAC V16 sends CQ and beacon as `CQFRAME` (Mercury: B1, E4; VARA: B1, C13). Pass through |
| `COMPRESSION`, `WINLINK SESSION` / `P2P SESSION`, `TUNE`, `LISTEN OFF` | Pass through | No change. Not sent by VarAC in the captures except `TUNE ?` |
| `LISTEN ON/OFF` drops a connection if sent mid-QSO | Not covered | No change. Note it if a session ever ends right after a `LISTEN` command |
| Not in the spec: `LISTEN CQ`, `IGNOREKISSDCD ON` (VarAC) | - | Pass through. Mercury answers `OK` |
| KISS port | - | The spec doesn't cover KISS. Section 5 still stands |

**Implemented 2026-11-19:**
- F7 rewrite now defaults to off; the status page shows the BITRATE line as received.
- F5 `ABORT` fallback: `abort_fallback_secs`, 30 s (10 s until 2026-12-02, X5). A `WRONG` reply is answered `OK` to VarAC and the session is closed locally.
- F13 silence warning: `modem_silence_warn_secs`, 150 s.

**Implemented 2026-11-22**, from the Mercury baseline (part 3, [`03-mercury-baseline-summary.md`](03-mercury-baseline-summary.md)):
- F12: `answer_cleantxbuffer`.
- F15: `reset_app_on_modem_close`.
- F16: `estimate_buffer`.
- The loss check: `UnsentAcked` replaces SuspectDrain.
- F2 counts UTF-16 units.
- CQ/beacon `PENDING` no longer shows as an incoming call.
- F17: broadcasts longer than one frame are warned about, assuming DATAC3 when the mode is unknown.
- `--replay <log>` runs a recorded traffic log through the fix-ups.
- F18 (`listen_off_when_app_gone`), added 2026-11-23: Mercury answered a call while N1CALL's VarAC wasn't connected, because it keeps MYCALL and LISTEN ON. The mux now sends `LISTEN OFF` when VarAC's command connection closes.

**Implemented 2026-11-20:** F14 (`broadcast_mode`, default 12 MFSK500), as described in section 4.
- Tested with a fake Mercury: VarAC's startup, then `MODE`, `MODE 12`, `MODE`. VarAC saw none of the replies.
- An 85-character broadcast (101 bytes) was flagged as too long.
- Not yet tested on the air. See the F14 checks.

F12 is checked by replay; its live check is still open.
