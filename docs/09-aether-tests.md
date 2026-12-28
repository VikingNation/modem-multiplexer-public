# Modem multiplexer: design part 9, Aether tests

> **Callsigns in this document are placeholders.** The tests use two real stations, shown as
> N0CALL and N1CALL. The logs and captures referred to are kept locally and are not in this repository.

Aether HF 0.3.0-beta.18 behind VarAC V16.1.8, through the mux, on the Voicemeeter bench. Same method as the
Mercury, VARA and Data2G baselines ([`02`](02-varac-baseline-tests.md) has the full test descriptions;
**VARA HF is the reference**, [`04`](04-vara-baseline-summary.md)). Three parts:

- **Part 1, baseline:** Aether alone on each station, every fix-up off (`mux.baseline-aether.toml`), so the
  logs show what Aether itself does with VarAC's commands.
- **Part 2, Aether set-up through the mux:** "Set its ports" with Aether's radios, and the wrong-station guard.
- **Part 3, Trimode:** VARA and Aether on the same station with the normal fix-ups (`mux.toml`).

## 1. Bench

| | N0CALL | N1CALL |
|---|---|---|
| Aether settings | `%APPDATA%\aether-hf\station.toml` (first radio) | `%APPDATA%\aether-hf\radios\3\station.toml` (radio 3) |
| Aether command / data / KISS | 18400 / 18401 / 18101 | 18600 / 18601 / 18103 |
| Aether control (panel ↔ daemon) | 8515 | 8525 |
| VarAC → mux | 8300 / 8301 / 8100 | 8400 / 8401 / 8101 |
| Sound in / out | VM OUT B1 / VM IN 2 | VM OUT B2 / VM IN 1 |

- **Start-up order:** close Elgato; Windows Audio running; Voicemeeter engine restarted; start the mux by
  double-clicking `Start-Mux-WebUI.bat` (never from Claude's shell); start Aether (both radios); start both VarACs.
  If Windows Audio crashes when the second Aether opens its card, see `utils-sound-card/README.md`.
- **Noise:** none, unless the test says otherwise. Faders at 0 dB.
- **Bandwidth:** VarAC's bandwidth is sent to Aether as it is. Note it for each test (500 or 2300 Hz).

## 2. What is recorded

| Recording | Where | What it shows |
|---|---|---|
| Mux traffic logs | `logs/baseline/<call>-<UTC>.jsonl` (part 1), `logs/<call>-<UTC>.jsonl` (parts 2-3) | Every byte between VarAC, the mux and Aether, both stations, millisecond times |
| Aether's own logs | `%APPDATA%\aether-hf\aetherd.log`, `radios\3\aetherd.log` (and `logs\`) | What Aether heard, decoded, keyed, and why |
| Aether's recordings | `%APPDATA%\aether-hf\recordings\`, `radios\3\recordings\` | **The audio of every session**, both sides (WAV, frames counted and decoded). No separate audio capture is needed |
| Packet capture | `captures/aether-<UTC>/` | `loopback.pcapng` (the TNC ports above and Aether's control ports), `internet.pcapng` (all Wi-Fi traffic), `endpoints.csv` (every internet connection Aether, VarAC, VARA or the mux opened) |
| Operator notes | the results sheet below | Test ID, local start time, what each VarAC showed, screenshots of anything odd |

The packet capture holds all of this PC's traffic: keep it local.

## 3. Part 1: baseline (`mux.baseline-aether.toml`)

Run in this order. Each step is about 2-5 minutes. P1 = core QSO path, P2 = used often, P3 = occasional.

| # | ID | Test | Steps | Look for | Pri |
|---|---|---|---|---|---|
| 1 | A1 | VarAC connects | Mux started, Aether up, then start VarAC | Start-up commands and every reply; `VERSION` answer; `REGISTERED` | P1 |
| 2 | A5 | Idle 5 minutes | Leave both idle | `IAMALIVE` interval; any `BUSY`, `SN`, `BUFFER` while idle | P2 |
| 3 | A2 | Bandwidth | VarAC: 500 → 2300 → 2750 → 500 | `BW…` replies; what Aether does with 2750 | P2 |
| 4 | B1 | Call CQ | N0CALL: Call CQ | Command used, PTT, time on air; N1CALL: `CQFRAME`, `SN`, listed in VarAC | P1 |
| 5 | B2 | Answer the CQ | N1CALL answers B1's CQ | `PENDING` → `CONNECTED` on both; time to connect | P1 |
| 6 | C6 | Chat | 3 short messages each way | Bytes identical both ways; `BUFFER` counts down to 0 | P1 |
| 7 | C9 | Tags, special text | `<R+nn>`, emoji / non-ASCII | Bytes identical, UTF-8 intact | P2 |
| 8 | D1 | Caller disconnects | N0CALL: Disconnect | `DISCONNECTED` on both; timing; closing IDs | P1 |
| 9 | C1 | Connect, answered | N0CALL connects to N1CALL (repeat 3 times) | Time to connect; **does N0CALL miss the first answer again** (seen 2026-12-19: 33 s late) | P1 |
| 10 | C7 | Long message | 2-3 kB text each way | Complete, in order; speed steps | P1 |
| 11 | C11 | Speed changes | During C7, faders down 15 dB, then back | `BITRATE` and `SN` follow the level | P2 |
| 12 | D2 | Called station disconnects | N1CALL: Disconnect | As D1 | P1 |
| 13 | C10 | File transfer | 2 kB and 20 kB files each way (`tests/c10/`) | Files complete; VarAC's success message; time | P1 |
| 14 | D3 | Disconnect with data queued | Send 2 kB, press Disconnect at once | Queued data delivered first? `BUFFER`, RX bytes | P1 |
| 15 | D4 | Disconnect while the other sends | N1CALL disconnects while N0CALL's reply is on its way | N1CALL still gets the bytes? | P1 |
| 16 | D5 | Both disconnect at once | Both press Disconnect within 1 s | Final state on both | P2 |
| 17 | D6 | Repeated Disconnect | Disconnect 3 times quickly | Replies to the repeats | P2 |
| 18 | D7 | Abort | VarAC's Abort | `ABORT` reply; how fast; does the other side know | P2 |
| 19 | D8 | Link lost | During chat, pull N0CALL's transmit fader down | How long each side takes to give up | P1 |
| 20 | C2 | Connect, not answered | N1CALL's Aether closed (or fader down), N0CALL calls | Retries, how it ends | P1 |
| 21 | C3 | Cancel a call | N0CALL calls, Disconnect before the answer | `DISCONNECTED` timing; a `PENDING` left on N1CALL? | P1 |
| 22 | E1 | Broadcast | N0CALL: broadcast message | KISS frame identical on N1CALL; how VarAC shows it | P1 |
| 23 | E2 | Longest broadcast | VarAC's longest broadcast | Complete or cut | P2 |
| 24 | E4 | Beacon | N0CALL: beacon | Contents, listed on N1CALL | P2 |
| 25 | E5 | Ping | N1CALL pings N0CALL | Automatic reply, timing | P1 |
| 26 | E6 | Inquiry | In a session, `<INFO>` / `<VER>` | Automatic reply | P1 |
| 27 | E7 | Pathfinder | N0CALL: pathfinder | Request on N1CALL | P1 |
| 28 | E8 | Frame right after VarAC reconnects | Restart N1CALL's VarAC; N0CALL broadcasts first | First frame shown? | P2 |
| 29 | C12 | VMail by direct connect | N0CALL sends a VMail to N1CALL | Stored, notice shown | P2 |
| 30 | C13 | VMail pick-up | N1CALL has VMail for N0CALL; N0CALL connects | Downloaded automatically | P2 |
| 31 | A6 | Aether restarts under VarAC | Close and restart N1CALL's Aether radio | VarAC reconnects? What it re-sends | P2 |
| 32 | A7 | VarAC restarts under Aether | Close and restart N1CALL's VarAC | Aether keeps `MYCALL` / listen state? | P3 |
| 33 | AE1 | Aether's internet traffic | Whole run, from the packet capture | Every connection Aether opens (update check, `send_to_project` recordings?), when, how much | P2 |

## 4. Part 2: Aether set-up through the mux (`mux.toml`)

| # | ID | Test | Steps | Pass |
|---|---|---|---|---|
| 34 | AE2 | Set its ports, second radio | Aether closed. N1CALL's Aether card: Settings file `radios\3\station.toml`, **Set Aether's ports**, **Write these** | Radio 3's file gets the card's ports and N1CALL, with a dated backup; Aether starts on them |
| 35 | AE3 | Wrong-station guard | N1CALL's card pointed at `aether-hf\station.toml` (N0CALL's), Set Aether's ports | Refused (409); the page lists N0CALL's and N1CALL's files with **Use this** |
| 36 | AE4 | Orphaned radio | A card pointed at a `radios\<n>` folder that isn't in `radios.json` | Today: written without a warning (2026-12-19). Should warn |
| 37 | AE5 | Aether running | Set Aether's ports while Aether runs | The page says to close it first |

## 5. Part 3: Trimode, VARA + Aether (`mux.toml`, normal fix-ups)

| # | ID | Test | Steps | Pass |
|---|---|---|---|---|
| 38 | T1 | Start-up | VARA and Aether on both stations, then VarAC | Both modems connected on the status page; VarAC sees the TX modem's `VERSION` |
| 39 | T2 | Call on each modem | TX modem Aether, then VARA; N0CALL calls N1CALL each way | Answered on the modem it came in on, whatever N1CALL's TX modem; the other modem quiet for the session, listening again after the guard time |
| 40 | T3 | CQ on each modem | CQ from VARA, then Aether | Heard on the other station on either modem; listed with SNR |
| 41 | T4 | Broadcast on each modem | Broadcast from each | Delivered byte-exact |
| 42 | T5 | No PTT on the wrong modem | Throughout | Only the session modem keys |
| 43 | T6 | F22 for Aether? | Aether as TX modem from start-up | VarAC's log: any "Failed to read VARA version" (Aether answers `VERSION Aether HF …`, not VARA's wording). If so, beta item 10 |

## 6. Results sheet

| # | ID | Local time | BW | Result | Notes |
|---|---|---|---|---|---|
| 1 | A1 | 21:39:57 (N0CALL), 21:39:59 (N1CALL); logs `baseline/*-20261220-023938` | 500 | **Passed, one problem** | VarAC sent `BW500`, `CHAT ON`, `LISTEN ON`, `IGNOREKISSDCD ON`, `LISTEN CQ`, `VERSION`, `MYCALL x x-T`; Aether answered `OK` ×6 and `VERSION Aether HF 0.3.0-beta.18`, all within 2-6 ms. Unlike VARA: no `REGISTERED` / `ENCRYPTION DISABLED` at start-up (Aether sends `REGISTERED x` at connect), no `TUNE ?` from VarAC at start-up. **Both VarACs logged "Failed to read VARA version: Input string was not in a correct format"**, as with Data2G (G15): VarAC wants VARA's wording. F22 would fix it, but F22 is Mercury and Data2G only today (beta item 10). Answers T6 |
| 2 | A5 | 21:39:59-21:46:30, same logs | 500 | **Passed (no noise on the bench)** | Only `IAMALIVE`, **every 10.0 s** on both stations (VARA: every 60 s; Data2G: 60 s), 39 each, passed to VarAC. Nothing else on any port: no `BUSY`, `SN`, `BUFFER`, data or KISS; VarAC sent nothing. Aether's own logs show no busy detection either (no noise, so this proves nothing about `BUSY`: repeat with AWGN as A5b). Packet capture: no Aether connections while idle (but see AE1: it uploads after every session); VarAC opened its own (HTTPS to 34.149.87.45 and two IPv6 servers at 21:40) |
| 3 | A2 | 21:47:42-21:48:09 (N0CALL), same logs | 500 → 2300 → 2750 → 500 | **Passed, one difference** | Each `BW…` answered `OK` in 4-7 ms; VarAC re-sent nothing else; N1CALL untouched. Aether's log: 500 → 2300 and 2300 → 500 applied. **`BW2750` answered `OK` but ignored:** Aether logged no change and stayed at 2300 Hz, so VarAC shows 2750 while Aether runs 2300. Aether has no 2750 mode; `WRONG` (or a log line) would be clearer. To report to Aether |
| 4 | B1 | 21:50:30, 21:50:40 (N0CALL) | 500 | **Passed** | VarAC sent `CQFRAME N0CALL-1 500` twice, 10 s apart; `OK` in 2-5 ms, 5.7 s on air each. N1CALL: `BUSY ON`, then `SN 16` + `CQFRAME N0CALL-1 500` both times, `BUSY OFF`. Aether sends no end-of-CQ line, so the mux's M6 timer ran out after 122 s (an event only; one modem) |
| 5 | B2 | 21:51:04 (N1CALL) | 500 | **Passed** | N1CALL `CONNECT N1CALL N0CALL`, one call (6.7 s on air); N0CALL `BUSY ON`, `SN 13`, `PENDING`, then `CONNECTED` 7.7 s after the `CONNECT`, N1CALL 8.7 s. **No missed answer this time.** Both: `REGISTERED x`, `ENCRYPTION DISABLED`, `LINK REGISTERED` (VARA: bare `REGISTERED`); VarAC `TUNE ?` → `TUNE -12`. 36 → 934 bps (mode 13) |
| 6 | C6 | 21:51:45-21:52:53 | 500 | **Passed** | 3 messages each way plus VarAC's `&IT&` turns: N0CALL → N1CALL 8 frames, N1CALL → N0CALL 6 frames, **byte-identical**. `BUFFER n` 0.1-0.5 s after each write, `BUFFER 0` 4-11 s later (when acknowledged); about 2.5-3 s from send to arrival. `SN` 8-19 |
| 7 | C9 | 21:53:10 (`test é ü 73 😀`), 21:51:12 (`<R+18> <S:V>`), 21:53:24 (`<INFO>` answered with `<NAME…><QTH…><LOC…>`) | 500 | **Passed** | UTF-8 intact: `c3 a9`, `c3 bc`, `f0 9f 98 80` arrived as sent. Tags arrived as sent; VarAC logged NAME, QTH and LOCATOR. N1CALL's VarAC logged its known "Unable to color sent text in the 'currently sending' section" ×4 at 21:53:32-35 while sending the 47-byte reply |
| 8 | D1 | 21:54:46 (N0CALL) | 500 | **Passed** | `DISCONNECT` → `OK` (1 ms) → `DISCONNECTED` on N0CALL in 8.1 s, N1CALL in 13.3 s. Each sent its closing Morse ID before its `DISCONNECTED`; N0CALL then heard N1CALL's ID as `BUSY ON/OFF` (21:54:56-55:01), after its own `DISCONNECTED`. Nothing from VarAC after it (no `CLEANTXBUFFER`). **Idle session:** with nothing to send, both stations key about 0.75 s every ~10 s (link turns), 21:53:36-54:46 |
| 9 | C1 | 21:59:19 (N0CALL) | 500 | **Passed** (1 of 3) | One call. N1CALL `PENDING` 1.9 s and `CONNECTED` 2.2 s after the `CONNECT`; N0CALL `CONNECTED` 6.9 s. No missed answer. 1040 bps (mode 14) from the start on N0CALL |
| 10 | C7 | 21:59:57-22:00:27 | 500 | **Passed both ways** (N1CALL → N0CALL at 22:03:59, 26 s) | `tests/c10/c10-text-2000.txt`, 2005 bytes N0CALL → N1CALL, **byte-identical**, in 16 pieces of 134 bytes (one of 129), 30 s (about 535 bps of text at 1040 bps). `BUFFER` counted down 2005 → 1201 → 397 → 0, like VARA. Two 4-s gaps where the link turned around |
| 11 | C11 | during C7 | 500 | **Not conclusive** | No `BITRATE` change and no 15 dB drop in `SN` (N1CALL read 17-32 during the message, 15 on the link turns). The bench has no noise, so pulling a fader scales the signal with nothing to compare it to: Aether's level reads -200 dBFS (digital silence) between frames and its AGC follows the level (radio gain -1 to -69 dB). Same as Data2G's fader test. **Repeat with AWGN** (C11b). Also: Aether's `SN` is higher on data frames (28-32) than on link turns (14-19), as Data2G's G17 |
| 12 | D2 | 22:00:45 (N1CALL) | 500 | **Passed** | `DISCONNECT` → `OK` (1 ms); `DISCONNECTED` on N1CALL in 9.0 s, N0CALL in 14.4 s; each sent its ID first; N1CALL then heard N0CALL's ID as `BUSY ON/OFF` after its own `DISCONNECTED`. Same as D1 the other way |
| 13 | C10 | 22:05:36-22:14:58 | 500 | **Passed** | `c10-binary-2048.bin` both ways (VarAC gzip + base64, 2774 bytes on the data port, about 55 s each) and `c10-binary-20480.bin` N0CALL → N1CALL (27,355 bytes, 5 min 45 s, about 630 bps of payload at 934-1040 bps). VarAC's `<SF:…>`, `<SFB>`, `<SFRD>`, `<SFOK>` exchange all through; checksums matched; VarAC: "File … received" and "File successfully sent" each time. **Whole session byte-identical**: N0CALL → N1CALL 32,348 bytes, N1CALL → N0CALL 4,937. `BUFFER` counted down in steps of 720-804 bytes |
| 14 | D3 | 22:16:20 (N0CALL) | 500 | **Passed** | 2 kB text, `DISCONNECT` 1.7 s later (`OK` in 1 ms). **Aether sent everything first**: N1CALL got all 2005 bytes by 22:16:49, `BUFFER 0` at 22:16:51, then `DISCONNECTED` on N1CALL 22:16:58 and N0CALL 22:17:03, 41.5 s after the `DISCONNECT`. No mux hold needed (fix-ups off) |
| 15 | D4 | 22:19:22 (N0CALL sends 2 kB), 22:19:32 (N1CALL Disconnect) | 500 | **Passed, as VARA** | N1CALL got 6 pieces (804 of 2005 bytes) up to 2.4 s after its `DISCONNECT`, then `DISCONNECTED` in 10.8 s; N0CALL `DISCONNECTED` 18.5 s after N1CALL (VARA: 3 s). **The rest (1201 B) dropped and N0CALL's `BUFFER` stayed at 1201**, no false `BUFFER 0` (as VARA). After this VarAC re-sent the undelivered message in 205-byte pieces at each later connect (D5-D8), one piece per acknowledgement |
| 16 | D5 | 22:20:29 (N1CALL), 22:20:31 (N0CALL), 2.3 s apart | 500 | **Passed** | Both `OK`; N0CALL's queued 209-byte piece delivered first (`BUFFER 0`); `DISCONNECTED` N1CALL 22:20:41, N0CALL 22:20:46. A piece VarAC wrote after its `DISCONNECT` was dropped with no `BUFFER` (VarAC sent it again next session) |
| 17 | D6 | 22:21:14-22:21:15 (N0CALL ×3) | 500 | **Passed, as VARA** | Each `DISCONNECT` → `OK` in 1 ms, no effect; queued piece delivered; `DISCONNECTED` N1CALL 22:21:32, N0CALL 22:21:38 (23.6 s) |
| 18 | D7 | 22:22:25 (N0CALL Abort) | 500 | **Passed, slower than VARA; one leak** | `ABORT` → `OK` at once. **N1CALL told: `DISCONNECTED` 16.7 s later** (operator: "about 15 s"); N0CALL 22.4 s (VARA 13.6 s, other side 2.8 s after). Queue dropped (N1CALL got 106 of 209 B), `BUFFER` stayed at 209 (as VARA). **The aborted 209 bytes were still in Aether at the next connect**: `BUFFER 209` right after `CONNECTED`, then `BUFFER 0` 0.12 s later (not sent; the mux logged F4 "209 bytes queued that VarAC did not write"). VARA clears its queue between sessions |
| 19 | D8 | strip 2 (N0CALL transmit) down at about 22:24:50; N0CALL disconnected 22:26:43 | 500 | **Passed on N0CALL; N1CALL told 75 s late** | N1CALL last heard N0CALL 22:24:45. **N0CALL:** kept trying, stepped down 827 → 539 → 296 → 190 → 112 → 54 → 36 bps, `BUFFER 209` repeated every 50 s, Aether "no response" at 22:26:38, `DISCONNECTED` 22:26:43 (113 s after last hearing N1CALL; VARA about 65 s) with `DATA LOSS 209` (correct). **N1CALL:** Aether logged "disconnected: link timeout" at 22:26:44 but **told the host only at 22:27:59, 75 s later** (194 s after last hearing N0CALL): first its recording stopped (+30 s), then it uploaded a 19.9 MB debug zip to the Aether project (+30 s, 6 s upload), then its Morse ID, then `DISCONNECTED`. The same 75 s chain in C2. Meanwhile VarAC showed a live connection. To report to Aether |
| 20 | C2 | 22:30:28 (N0CALL calls; strip 1, N1CALL's transmit, down) | 500 | **Passed on N0CALL; N1CALL one-sided** | **N0CALL:** two calls (22:30:28, 22:30:58), Aether "no answer", `DISCONNECTED` with no `DISCONNECT` from VarAC at 22:31:12 (43.7 s; VARA 53 s). Then its Morse ID **16 s after `DISCONNECTED`** (22:31:28-33), when VarAC thinks the channel is free (as Data2G G5). **N1CALL** (it could still hear N0CALL) answered: `CONNECTED` 22:30:36 with nobody there, link timeout 22:32:12, `DISCONNECTED` to VarAC 22:33:27 (171 s), `DATA LOSS 25` (its greeting) |
| 21 | C3 | 22:33:47 (N0CALL calls), 22:33:53 Disconnect | 500 | **FAILED: one-sided connection** | N0CALL's Disconnect 5.5 s into its first call: Aether "aborted" locally, `DISCONNECTED` in 6 ms, nothing sent. **N1CALL had already heard the call** (22:33:49) and answered: `CONNECTED` 22:33:55, a connection with nobody there for **141 s**: Aether's link timeout at 22:35:01, then the same 75 s chain (recording stop, 12.7 MB upload, ID) before `DISCONNECTED` at 22:36:16, by itself (no `DISCONNECT` from VarAC in the log), `DATA LOSS 49`. VARA finishes the link and closes both sides. Then N0CALL's Morse ID 24 s after its `DISCONNECTED`. **Queue leaks again:** N0CALL's `DATA LOSS 209` here was the piece left from D8; N1CALL's new session began with `BUFFER 25` left from C2 (F4). N1CALL's VarAC: "PTT is ON for too long (25 seconds). Turning PTT OFF" at 22:33:55 |
| 22 | E1 | 22:37:56 (N0CALL) | 500 | **Passed** | KISS frame (AX.25 UI to `ALL`, 32 bytes) delivered **byte-identical** on N1CALL 11.8 s later; VarAC showed "broadcast 1 73" |
| 23 | E2 | 22:38:38 (N0CALL) | 500 | **Delivered complete, but one keydown of 32.8 s** | `tests/x6-broadcast-150.txt` (168-byte frame) delivered **byte-identical**, all 150 characters, 33.5 s later (VARA: 4 frames, 19 s; Mercury cut it). **Aether sent it in one 32.8 s keydown** (over its own `max_key_s = 30`): **N0CALL's VarAC logged "PTT is ON for too long (25 seconds). Turning PTT OFF"** at 22:39:03. On a real radio VarAC would unkey about 8 s before the end and the broadcast would be lost; the bench audio doesn't follow PTT, so it arrived here |
| 24 | E4 | 22:39:28 (N1CALL), 22:39:56 (N0CALL) | 500 | **Passed** | `CQFRAME <call>-9 500` → `OK`; heard on the other station as `CQFRAME <call>-9 500` 6 s later, with `BUSY ON/OFF` around it. VarAC: "Sending beacons every 15 minutes". Aether sends no end-of-beacon line (the mux's M6 timer ran out, event only) |
| 25 | E5 | 22:40:20 (N1CALL pings) | 500 | **Passed, one wrong `BUFFER`** | N1CALL `CONNECT N1CALL N0CALL-T`, `CONNECTED` 8.7 s; N0CALL's VarAC "Incoming PING", replied `<R+18>`; N1CALL "Report Received: 18" and disconnected; closed in 7-12 s. **N0CALL's `BUFFER 8` never went to 0 though N1CALL had the reply**, so the mux logged a false `DATA LOSS 8`. **Queue leaks at connect again:** N0CALL `BUFFER 209` (still D8's piece, through C3 and two more sessions), N1CALL `BUFFER 49` (C3's) |
| 26 | E6 | 22:41:02-22:43:21 (N0CALL connects) | 500 | **Passed** | `<VER>` answered automatically: "VarAC V16.1.8 / Aether HF 0.3.0-beta.18"; `<INFO>` answered with NAME, QTH, LOC; both logged by VarAC. Clean disconnect (12 s) |
| 27 | E7 | 22:43:34 (N0CALL) | 500 | **Passed** | KISS `^N1CALL` delivered byte-identical in 6.3 s; N1CALL's VarAC waited its random 27 s and sent the path reply `<R+17>` by KISS, delivered byte-identical to N0CALL 12.2 s later |
| 28 | E8 | 22:56:15 N1CALL's VarAC closed, 22:56:48 back; 22:57:16 N0CALL broadcasts | 500 | **Passed** | N1CALL's first frame after the restart, "E8 test" (KISS, 25 bytes), delivered byte-identical in 6.3 s and shown by VarAC. N1CALL had sent nothing first |
| 29 | C12 | 22:48:55 (N0CALL, connected) | 500 | **Passed** | `<SM><SBJ:C12 test><MSG:…>` (96 bytes) delivered byte-identical in 7.8 s; N1CALL's VarAC "Incoming VMail" and answered `<SMR>` by itself |
| 30 | C13 | 22:50:37 (N0CALL connects; VMail waiting on N1CALL) | 500 | **Passed** | N1CALL's VarAC sent its greeting and the waiting VMail (135 bytes) as soon as it connected; N0CALL "Incoming VMail", `<SMR>` back. **Also (22:53):** N1CALL heard N0CALL's beacon and sent VarAC's VMail-waiting notice `<SMP>` by KISS, holding it while the channel was busy ("remains in the queue until the frequency is cleared"), so Aether's `BUSY` works for VarAC; N0CALL then connected and got the VMail. Session byte-identical: 167 and 340 data bytes, 26 KISS bytes |
| 31 | A6 | | | | |
| 32 | A7 | same as E8 | 500 | **Passed** | Aether kept running with no host for 33 s (no error in its log; the baseline mux sends it nothing, so it kept listening). VarAC's start-up set the same as A1, every reply within 1 ms; "Failed to read VARA version" again. Whether Aether answers a call while no host is attached was not tried |
| 33 | AE1 | whole run | | **Found: Aether uploads every session** | `[record] send_to_project = true` in both `station.toml`. About 1 min after each session ends, each radio logs "debug: sending the session with <call> to the Aether project as aether-<call>-<time>-debug.zip" and uploads it over HTTPS (IPv6, Google servers `2607:f8b0:…`, `2001:4860:…`). **15 uploads 21:28-22:33, 7.5-81 MB each, about 372 MB in all** (N0CALL 174 MB, N1CALL 198 MB); the 20 kB file session was 81 MB per radio. The zips hold the session (its recording, at least; `aetherd.log` names them). Nothing else seen: no update check in this run. Packet capture `captures/aether-20261220-023316/` |
| 34 | AE2 | | | | |
| 35 | AE3 | | | | |
| 36 | AE4 | | | | |
| 37 | AE5 | | | | |
| 38 | T1 | | | | |
| 39 | T2 | | | | |
| 40 | T3 | | | | |
| 41 | T4 | | | | |
| 42 | T5 | | | | |
| 43 | T6 | | | | |

### Again with Aether 0.3.0-beta.28, 2026-12-25

Both stations on beta.28, VarAC V16.1.8, beta4 development builds of the mux. The table above is for beta.18.

| What | Result with beta.28 |
|---|---|
| E1, E2, E7 (broadcast, longest broadcast, path finder) | **Passed.** E2 is now two keydowns, 21.7 s and 11.0 s, less than 0.3 s apart (beta.18: one of 32.8 s, over VarAC's 25 s limit) |
| Calls | **Passed** on Aether and on VARA beside it. VARA stays at `LISTEN OFF` through a long Aether broadcast |
| `VERSION` (A1, T6) | With **Version answer** set to **VARA compatible**, VarAC reads the answer without an error |
| D8 (told of a lost link 75 s late), C3 (cancelled call leaves the other station connected) | **Not tried again** |
| The other tests | Not run again |

So Aether with VarAC stayed "Works, with known issues" in `catalog/validation.json` (until 2026-12-27, when the operator marked it validated; the notes stay).

Earlier result (not part of this run): the first Aether-to-Aether call through the mux, 2026-12-20 02:26 UTC
with `mux.toml`, passed with a 33 s late connect.
