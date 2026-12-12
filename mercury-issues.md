# Mercury + VarAC interoperability: issues found

> **Callsigns in this document are placeholders.** The tests used two real stations; their calls
> are shown as N0CALL and N1CALL, other stations heard on the air as N2CALL-N6CALL, and grid
> squares as JJ00AA/JJ00AB. Message lengths, byte counts and hex quoted here are from the original
> traffic (5-character calls), so a few differ by one from what the placeholders would give.
> The captures and logs referred to (`data/`, `logs/`) are kept locally and are not in this repository.

Test bench: two Mercury instances in Voicemeeter loopback.
- N0CALL: `C:\Program Files\MercuryHF`, TCP 8300/8301, KISS 8100
- N1CALL: `C:\Program Files\MercuryHF-Instance2`, TCP 8400/8401, KISS 8101
- AWGN from `vara-reset-audio\Start-NoiseGenerator.ps1` on VM IN 3, held at -30 dBFS.
- Signal level set with the modem strips' faders (VM IN 1 = N1CALL TX, VM IN 2 = N0CALL TX).

Captures and decoded transcripts (`.txt`) are in `data/`.

---

## 1. Lost frames during disconnect are never resent; queued data is dropped and reported as sent

**Seen:** 2026-11-17, `data/20261117_n0call_to_n1call_mercury_loopback_awgn-30_fader-15.1.pcapng`
(noise -30 dBFS, both modem faders at -15.1 dB, Mercury SN about 7.5 on control and about 4.6 on data frames)

**What happened** (times in seconds from the start of the capture):

| t | Event |
|---|---|
| 143.6 | N1CALL VarAC queues `14 RR.  73 <DISC>` on 8401 (`BUFFER 17`) |
| 155.1 | N1CALL VarAC sends `DISCONNECT` while 17 bytes are still unsent |
| 157.9 | N0CALL VarAC sends `DISCONNECT` |
| 158.4 | N1CALL transmits the data frame (`BITRATE (3)`) |
| 162.3 | N0CALL reports `BITRATE (3) 321 BPS`, `SN 2.9`, but **no payload reaches 8301** (decode failure) |
| 164.2 | N0CALL transmits a reply. **N1CALL never decodes it** (no `SN` line) |
| 167.9 to 198.0 | **30 s with neither modem transmitting**. This matches `[arq] disconnect_drain_timeout_s = 30` |
| 181.6, 197.7, 203.5 | VarAC sends `DISCONNECT` again (it gets `OK`, nothing happens) |
| 185.7 | N0CALL VarAC queues `2 73` (`BUFFER 4`), which is never sent |
| 202.4 | N1CALL reports **`BUFFER 0` although the 17 bytes were never delivered** |
| 204.2 / 204.4 | `DISCONNECTED` on both sides |

**Result:** both final messages are lost: N1CALL's `RR. 73 <DISC>` and N0CALL's `2 73`.

**Problems:**
1. Once `DISCONNECT` has been requested, a lost frame is not resent. The link stalls until the drain timer runs out.
   During the QSO, by contrast, a missed frame is recovered: the sender resends after about 10 s (124.8 s, then 138.6 s in the same capture).
2. When the drain timer runs out, untransmitted data is thrown away, but `BUFFER 0` is still reported.
   VarAC (or any client) cannot tell whether its data was delivered or discarded.
3. Repeated `DISCONNECT` commands get `OK` but have no visible effect.

**Seen only on a weak link.** At -3.1 dB (SN about 16) the disconnect completed in 7.3 s with no loss.

**Seen again at -36.4 dB** (`data/..._fader-sweep-from-30.6.pcapng`, times in seconds from the start of that capture).
Only one side disconnected this time, and the other side's routine check-in rescued it.
- 1018.2: N1CALL's VarAC sends `DISCONNECT` 0.15 s after `BUFFER 0`, after its message ending in `<DISC>` was delivered.
  So VarAC's `<DISC>` handling works.
- 1019.2 to 1045.9: N1CALL's disconnect frame (31 BPS, 26.7 s) is **never decoded by N0CALL**, and **N1CALL does not resend it**.
- 1073.7: N0CALL, still connected as far as it knows, sends its routine check-in after a long silence.
  Only then does N1CALL send the disconnect frame again (1101.8 to 1128.5). `DISCONNECTED` follows at 1131.5 / 1132.0.
- Total: **114 s** from `DISCONNECT` to `DISCONNECTED`. The operator pressed Disconnect on N0CALL at 1125.7.
  That was probably not needed: the second disconnect frame was already being sent and was decoded 3.5 s later.

So the problem is the same in both runs: the station that is disconnecting never resends its own disconnect frame.
If the other side also stops checking in (both sides sent `DISCONNECT`, as in the -15.1 dB run), the link stalls until `disconnect_drain_timeout_s` runs out.

**To try:** set `disconnect_drain_timeout_s` to about 10 and repeat at -15.1 dB to see whether this changes.
Worth reporting to the Mercury developers.

---

## 2. `0x00` keepalive bytes on the data port during a connected session

Mercury writes a single `0x00` byte to the data port (8301/8401) **whenever it has been idle for 30 s, even while connected**.
It does the same on the command port (8300/8400): a bare `0x00` with no CR.

- In the -15.1 dB capture: N0CALL's data port at 153.7 s (30.0 s after its last data), N1CALL's at 173.6 s and 183.7 s, all while connected.
- 1.0 s after a `0x00` at 203.6 s, N1CALL's VarAC sent an empty `0 ` message on 8401. It may have misread the null byte. Seen once; not confirmed.
- VARA never sends these. VarAC's data port uses a length-prefixed `NN text` format, so a stray byte can corrupt it.

**Fix in the multiplexer:** remove bare `0x00` bytes from Mercury's output on both ports before passing it to VarAC.

- In the -18.2 dB capture, `0x00` bytes reached the data ports four times while connected: 277.4 s (N0CALL), 291.6 s (N1CALL), 307.4 s (N0CALL) and 321.6 s (N1CALL).
  This happened during a quiet stretch of the chat.

---

## 3. Data queued while disconnected is held and sent in the next session

**Seen:** 2026-11-17, between the -15.1 dB and -18.2 dB captures.

- At the end of the -15.1 dB run, 0.4 s *after* `DISCONNECTED`, N1CALL's VarAC wrote `0 ` (2 bytes) to 8401, and Mercury replied `BUFFER 2`.
- In the -18.2 dB capture (taken about 27 minutes later), N1CALL reports `BUFFER 2` 1 s after the new `CONNECTED` (206.5 s).
  VarAC wrote nothing to 8401 in this capture before that.
- Those 2 bytes were sent over the air and delivered to N0CALL's VarAC as `0 ` at 234.9 s.

So Mercury does not clear its send buffer on disconnect, or it accepts data while disconnected, and that data leaks into the next QSO.
VarAC may also be involved: N0CALL's VarAC sent `2 73` 0.9 s after `CONNECTED` (201.7 s), the same text it queued during the failed disconnect in the -15.1 dB run.
That may have been typed again by hand; not confirmed.

**Fix in the multiplexer:** clear Mercury's send buffer (or drop writes to the data port) whenever no session is connected.

---

## 4. Speed selection: each direction picks its own speed, and the two differed on an equal path

**Seen:** 2026-11-17, `data/20261117_n0call_to_n1call_mercury_loopback_awgn-30_fader-24.4.pcapng`
(noise -30 dBFS, both faders at -24.4 dB, so the signal is equally weak in both directions)

Speeds seen: `BITRATE (16) 30 BPS` (call), `(15) 68 BPS`, `(4) 87 BPS`, `(3) 321 BPS`.

| Direction | Data frames | Speeds used | SN at the receiver (data frames) |
|---|---|---|---|
| N0CALL (caller) to N1CALL | 13 | **Only 15 and 4, all session.** Never 321 BPS | 15: -0.7 average (-3.6 to 0.9); 4: -0.4 average (-1.9 to 0.4) |
| N1CALL (called station) to N0CALL | 12 | 15 and 4 for its first 2 frames, then **3 (321 BPS) from 103 s to the end**, 10 of 10 decoded | 3: -0.7 average (-1.0 to -0.4) |

- **Starting speed follows signal strength.** The SN at connect was 0.5 to 1.2 here, versus 4.4 or more in every earlier run.
  Both stations opened with the robust speeds here. In earlier runs they used 321 BPS from the start.
- **Moving back up to 321 BPS was not caused by the signal getting stronger.** The faders didn't change and the path is the same both ways.
  The SN reported on control frames was the same in both directions (0.5 vs 0.6), and the same on data frames (-0.5 vs -0.5).
  N1CALL stepped up after 2 frames and stayed up with no losses. N0CALL never stepped up.
  So 321 BPS worked at this level, and the caller's robust speeds were unnecessary.
- **Pattern on the N0CALL side:** speed 15 frames carry at most 24 bytes. Longer messages go as one speed-15 frame and then speed-4 frames with the rest.
  Short messages (`&IT&`, `<DISC>`) go as one speed-4 frame.
  This makes N0CALL's messages slower: 25 to 41 s for messages longer than 24 bytes, versus about 17.5 s for N1CALL's at 321 BPS.
- **Messages split across frames reach VarAC in pieces on the data port** (for example `30 Jason sending message` and then ` 1 to Jim`).
  VarAC reassembled them correctly using the length prefix.
- **Not yet known:** why the caller never stepped up. It could be a different rule for the caller and the called station, or speed decisions driven by the receiver's feedback.
  The TCP ports can't show this. Mercury is open source, so its speed-selection code can answer it.
  To test it without the code: repeat at -24.4 dB with **N1CALL calling N0CALL**. If the step-up follows the role (called station steps up), the called side's speed should rise and the caller's should not.

---

## 5. Differences on the command port that VarAC tolerates

- `BITRATE (n) xxx BPS`: one space, uppercase, no ` RX`/` TX` suffix. Mercury's level numbers (3, 16, 103) mean different speeds from VARA's.
- No `BUSY ON/OFF` (`[channel] busy_detect = false` in both INIs).
- No `UNENCRYPTED LINK`.
- No `SN` reports outside a session.
- `SN` doesn't move one-for-one with the real signal-to-noise ratio.
  Lowering the faders by 12 dB lowered SN by about 9 dB on control frames and about 4 dB on data frames.

---

## 6. Broadcasts (KISS port): sent at Mercury's fastest speed, no BUSY, no received frames seen

Captures: `20261117_BROADCAST_Message.pcapng` (VARA, on air),
`20261117_n2call_varac_with_mercury_no_connection.pcapng` and `…_no_connection7082.pcapng` (Mercury, on air).

**VarAC sends a broadcast as one KISS frame on port 8100 and nothing else.**
It sends no TNC command on 8300 and nothing on 8301.
The frame is the same with both modems: KISS command byte `0x01`, then an AX.25 UI frame from N0CALL to `ALL` (control `03`, PID `F0`), then the text.

```
C0 01 | 82 98 98 40 40 40 60 (ALL) | 9C 60 86 82 98 98 61 (N0CALL) | 03 F0 | text | C0
```

**VARA's reply on 8300 to a 29-character broadcast:**

```
18:45:44.813  VarAC→8100  KISS "It's almost VarAC Wednesday!"
18:45:44.869  PENDING / PTT ON / BUSY ON
18:45:46.247  BITRATE (2)  41 bps TX
18:45:51.271  BITRATE (2)  41 bps TX
18:45:56.296  PTT OFF
18:45:56.311  CANCELPENDING
18:45:56.321  BUSY OFF
```

VARA was on the air for 11.4 s.

**Mercury's reply was the same for all 5 broadcasts (37–47 characters):**

```
19:04:44.698  VarAC→8100  KISS "This is a test of broadcast using Mercury modem"
19:04:44.929  BITRATE (3) 321 BPS / PTT ON
19:04:48.826  PTT OFF
```

| Time | Text | KISS to PTT ON | On air |
|---|---|---|---|
| 19:04:44 | This is a test of broadcast using Mercury modem | 230 ms | 3.9 s |
| 19:08:28 | Testing Mercury anyone hear?  DE N0CALL | 190 ms | 3.8 s |
| 19:11:19 | This is a test of beacon with Mercury | 110 ms | 3.9 s |
| 19:28:03 | This is a test on 7.082MHz broadcast Mercury | 220 ms | 3.9 s |
| 19:39:52 | This is a broadcast test using Mercury modem | 120 ms | 3.8 s |

**Differences:**
- **Speed.** Mercury sends every broadcast at `BITRATE (3) 321 BPS`.
  - That is the speed it uses for data on a good path. The sweep above shows 321 BPS needs about +5 dB SNR or better.
  - VARA sent at level 2 (41 bps), which is slower but much more robust.
  - So a Mercury broadcast reaches only stations with a strong signal. The ARQ links in the sweep kept working down to about -5 dB.
  - The INI has no setting for broadcast speed. Broadcasts go out at Mercury's listen mode, which defaults to DATAC3. The `MODE` control-port command changes it, and 1.9.24 has it. The design uses this to switch to MFSK500 (F14 in `docs/01-mercury-varac-fixups.md`).
- **Status lines.**
  - Mercury sends no `BUSY ON/OFF` and no `PENDING`/`CANCELPENDING` around its own broadcast. VARA brackets its transmission with both.
  - VarAC sent Mercury's broadcasts anyway, so it doesn't need these lines to transmit.
- **Receiving.** None of the Mercury captures has a frame from Mercury's 8100 to VarAC, so we haven't seen Mercury deliver a received broadcast.
  - VARA delivers one like this:
    ```
    18:45:16.380  BUSY ON
    18:45:17.700  BITRATE (2)  41 bps RX
    18:45:22.833  SN 2.4
    18:45:22.853  8100→VarAC  C0 02 "20OFM05PKN2CALL     " C0
    18:45:24.231  BUSY OFF
    ```
  - Note the KISS command byte `0x02`, not `0x01`. The payload is a short text code containing the sender's call, not an AX.25 frame.
  - If VarAC only shows broadcasts that arrive in that form, broadcasts received through Mercury may not appear.
  - **To test:** one Mercury station broadcasts while the other receives, with the capture running on the receiving side's 8100.

---

## SNR threshold runs (noise -30 dBFS)

| Fader (both strips) | Connect | SN control / data | Mid-QSO frames missed | Messages lost | Notes |
|---|---|---|---|---|---|
| 0 dB (noise probably -22 dBFS; not confirmed) | OK | 13.2 / 7.9 | 1 | 0 | VarAC sent `DISCONNECT` twice; data was still being drained |
| -3.1 dB | OK | 16.3 / 8.9 | 0 | 0 | Clean disconnect in 7.3 s |
| -15.1 dB | OK | 7.5 / 4.6 | 2, plus 1 data frame that failed to decode | 2, both at disconnect | Issue 1 |
| -18.2 dB | OK (8.9 s) | 4.2 / 4.2 (control as low as -3.9) | 2 (both data frames, both resent OK) | 0 | Delivery 5 to 37 s; clean disconnect in 11 s; issue 3 seen |
| -21.2 dB | OK (8.9 s) | 4.1 / 2.8 | 0 | 0 | Delivery 4 to 25 s; clean disconnect in 19 s; no data carried over from the last session |
| -24.4 dB | OK (8.8 s) | 0.5 / -0.5 | 2 of 80 (both resent OK) | 0 of 19 messages | **Speed changes seen (see issue 4)**; delivery 5 to 41 s; clean disconnect in 7.7 s |
| -30.6 dB | OK (9.0 s) | -5.3 / -7.4 (lowest -8.0) | 0 | 0 of 8 messages | Every data frame at `BITRATE (103) 31 BPS` (26.7 s each), both directions; delivery 27 to 40 s; disconnect 31 s (the final frame also went at 103). File: `..._fader-sweep-from-30.6.pcapng` (one capture for the whole sweep) |
| -36.4 dB | OK (N0CALL 8.8 s, N1CALL 36.5 s) | -8.6 / -12.9 | 1 (N1CALL's disconnect frame) | 0 of 5 messages | All data frames at 103 (31 BPS); delivery 27 to 90 s, with 34 to 36 s waits when data was queued just as the turn passed; `<DISC>` disconnect took 114 s (see issue 1); only just usable |
| -37.9 dB | **Barely: 256 s to connect** (N1CALL 284 s), close to `call_max_s = 300` | -8.7 (first call) / -14.4 (-14.2 to -14.7) | 0 once connected. During the connect, N0CALL missed N1CALL's replies twice | **1 of 6** (N1CALL's `<DISC>`, dropped at disconnect with `BUFFER 0` reported; issue 1) | N1CALL heard N0CALL's first call and replied, but N0CALL could not decode the reply. It took 3 rounds of 26.7 s calls at speed 103 to connect. Delivery 27 to 141 s. Disconnect 90 s. **The operator pressed Disconnect on both stations, but the link was already closing** |
| -39.5 dB | **FAIL** | not detected | n/a | n/a | Same as -42.6 dB: N1CALL showed no `SN` and no `PENDING`. N0CALL called at speeds 16 and 103, then **gave up on its own after 233 s** (`DISCONNECTED`). **The break is between -36.4 and -39.5 dB** |
| -42.6 dB | **FAIL** | not detected | n/a | n/a | N1CALL showed no `SN` and no `PENDING` at all. N0CALL made 2 short calls at `(16) 30 BPS`, then 26.7 s transmissions at `(103)` alternating with short calls. This is **the same pattern as the failed on-air attempts to N2CALL**. The break is between -36.4 and -42.6 dB |

**Observations so far:**
- Up to -21.2 dB, Mercury used `BITRATE (3) 321 BPS` for every data frame (SN 16 down to 2.7).
  At -24.4 dB it switched to slower, more robust speeds. See issue 4.
  (After the -21.2 dB run this note said Mercury never changes speed. That was wrong.)
  VARA adapts too: levels 4 to 6 and back to 5 in the good on-air QSO.
- The frames missed at -15.1 and -18.2 dB were not detected at all (no `SN` line on the receiving side).
  At -21.2 dB, data frames at SN 2.7 to 2.9 all decoded.
  With only 4 to 7 data frames per run, the misses look random rather than a sharp SNR limit. More frames per level are needed to measure the threshold.
- How long a station waits before its routine check-in depends on the speed.
  It's about 10 s at 321 BPS and about 34 to 36 s at 31 BPS (`BITRATE (103)`).
  Data queued just after a station's turn has passed waits that long, so at 31 BPS a short message can take 90 s.
- `BITRATE (103) 31 BPS` is the slowest, most robust data speed.
  The 27 s transmissions at speed 103 in the failed on-air attempts to N2CALL were most likely calls Mercury had switched to that speed after getting no answer.
- Between about SN 4 and SN 0, Mercury's `SN` reading changed much less than the faders did (3 dB of fader gave 1.4 dB on data frames).
  Below that it tracks the faders again: data-frame SN was -12.9 at -36.4 dB and -14.4 at -37.9 dB, 1.5 dB for 1.5 dB.
  (After the -36.4 dB run this note said -13 was probably Mercury's lowest reportable SN. That was wrong.)

## Conclusion of the sweep (noise -30 dBFS, both faders equal)

| Range | Behaviour |
|---|---|
| 0 to -21 dB | 321 BPS; delivery 4 to 25 s; occasional missed frames are resent |
| -24 dB | Robust speeds (68 / 87 BPS, plus 321 BPS one way); delivery 5 to 41 s |
| -30.6 dB | 31 BPS only; 0 frames lost; delivery 27 to 40 s. **Practical limit** |
| -36.4 dB | Connects in 9 to 37 s; delivery up to 90 s; disconnect up to 114 s. Only just usable |
| -37.9 dB | Connect takes about 4.5 minutes and only just beats the 300 s call limit. **Edge** |
| -39.5 dB and below | **The call is not detected at all.** Same pattern as the on-air failure to N2CALL |

- **The connect fails before the data does.** Once connected at -37.9 dB, every frame at 31 BPS decoded (SN about -14.4).
  But the calls and their replies need several tries at that level, and below about -39 dB the first call isn't detected at all.
- In Mercury's SN units, the edge is about **SN -8.7 on the 30 BPS call** and **SN -14.5 on 31 BPS data**.
- `call_max_s` (300) caps how long a connect can take. At -37.9 dB it took 256 s, so a lower `call_max_s` would make this level fail.
- Issue 1 (data dropped at disconnect but reported as sent) happened again at -37.9 dB, with no frames missed at all.
  So it isn't caused only by lost frames. When both sides disconnect, data still waiting to be sent is thrown away.

## True SNR calibration (measured 2026-11-17 23:21 with `Measure-BusLevel.ps1`)

Recorded with both faders at 0 dB and the noise generator at -30 dBFS.
Recordings are in `recordings/bus_VM_OUT_B2_20261117-232108.wav` and `recordings/bus_VM_OUT_B1_20261117-232316.wav`.

| | N0CALL to N1CALL (VM OUT B2) | N1CALL to N0CALL (VM OUT B1) |
|---|---|---|
| Mercury signal level | -17.1 dBFS RMS (peak -7.6) | -17.4 dBFS RMS (peak -8.5) |
| Occupied band (99% of power) | 1172 to 1840 Hz (668 Hz) | 1137 to 1875 Hz (738 Hz) |
| Noise, whole band | -35.0 dBFS | -34.9 dBFS |
| Noise in 2.5 kHz / 500 Hz | -43.6 / -54.1 dBFS | -42.4 / -53.1 dBFS |
| SNR at 0 dB fader, 2.5 kHz / 500 Hz | 26.5 / 37.0 dB | 24.9 / 35.6 dB |

- The noise reaches the buses at **-35 dBFS, not -30**. Cause: the Windows playback volume (mmsys.cpl) for VM IN 1, VM IN 2 and VM IN 3 is **94% on all three**.
  Here that works out to about -5 dB, and the Voicemeeter strip faders were at 0 dB.
  Signal and noise are both reduced by the same amount, so **the SNR figures below are unaffected**.
  Mercury's real output is therefore about -12 dBFS RMS. The -17 dBFS above was measured after the Windows volume.
  Keep all three devices at the same volume; changing one alone shifts this table by however much it changed.
- N1CALL to N0CALL is about 1.6 dB weaker than the other direction at the same fader setting.
- SNR at any fader setting = SNR at 0 dB + fader (Voicemeeter mixes in floating point, so this scales exactly).

![Mercury data speed vs. true SNR](mercury-snr-vs-rate.svg)

Each marker is the data speed Mercury used in one test run, for one direction.
"No connect" means the call was not detected.
The shaded band is the edge, where connecting takes about 4.5 minutes or fails.
Open the SVG in a browser and hover over a marker to see its fader setting and SNR.

**Sweep results as true SNR (2.5 kHz; add about 10.5 dB for 500 Hz):**

| Faders | JSJ to BWA | BWA to JSJ | Mercury's own SN reading (call or control frames) | Result |
|---|---|---|---|---|
| -3.1 dB | +23.4 | +21.8 | 16.3 | Good, 321 BPS |
| -15.1 dB | +11.4 | +9.8 | 7.5 | Works, a few frames missed |
| -18.2 dB | +8.3 | +6.7 | 4.2 | Works |
| -21.2 dB | +5.3 | +3.7 | 4.1 | Works, 321 BPS |
| -24.4 dB | +2.1 | +0.5 | 0.5 | Switches to slower speeds |
| -30.6 dB | -4.1 | -5.7 | -5.3 | **Practical limit** (31 BPS, no losses) |
| -36.4 dB | -9.9 | -11.5 | -8.6 | Barely usable |
| -37.9 dB | -11.4 | -13.0 | -8.7 | **Edge** (about 4.5 min to connect) |
| -39.5 dB | -13.0 | -14.6 | not heard | Fails |
| -42.6 dB | -16.1 | -17.7 | not heard | Fails |

- **Mercury connects down to about -11 to -13 dB SNR (2.5 kHz) and fails below that.** It works without problems down to about -4 to -6 dB.
- **Mercury's `SN` reading is close to the real SNR in 2.5 kHz** (within about 1.5 dB) from +5 down to -12 dB.
  It reads low on strong signals (16 at a real +22 dB).
- At -24.4 dB, N1CALL stepped up to 321 BPS even though its path was the weaker one (+0.5 vs +2.1 dB).
  More evidence that the speed step-up (issue 4) isn't based on signal strength.
