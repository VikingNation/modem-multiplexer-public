# MODEM73: TCP, KISS and control commands

Issue [#3](https://github.com/VikingNation/modem-multiplexer-public/issues/3), step 1: what
MODEM73 offers a program that drives it, read from its source, for the cross walk to VARA's
TNC/KISS interface (step 2, `command-crosswalk.md`).

## 1. Sources

| What | Where | Version read |
|---|---|---|
| MODEM73 (Linux, macOS) | [RFnexus/modem73](https://github.com/RFnexus/modem73) | `master` at `af5babb`, 2026-12-03 (merge of `dev2.5.5`; latest release v2.5.0, 2026-11-02) |
| MODEM73 for Windows | [RFnexus/modem73-win](https://github.com/RFnexus/modem73-win) | `cadc35d`, 2026-11-02, release v2.5.0 ("parity: 2.5.0") |
| Control port spec | `CONTROL_PORT.md` in both repos | as above |

Files read: `kiss_tnc.hh` (KISS parser, config defaults, fragmentation), `kiss_tnc_impl.hh`
(KISS server, TX queue, RX delivery), `kiss_tnc.cc` (command line, control port handlers),
`CONTROL_PORT.md`, `README.md`, `docs/CHANGELOG.md`. Nothing was built or run: everything
below is from the source and its docs, and is to be confirmed on the bench (step 4).

The Windows build is a separate port that its README calls **experimental** ("uses LLM
assisted tooling for porting modem73 to Win32"); it recommends upstream MODEM73 under WSL
for stability when serial PTT isn't needed. Its interfaces are the same as upstream v2.5.0.

## 2. Summary

- **MODEM73 is a KISS modem, not a VARA-style TNC.** It has two TCP ports: a **KISS port**
  (default 8001) that carries data frames, and a **JSON control port** (default 8073) for
  status and settings. There is no text command port and no data port.
- **No connected (ARQ) mode.** There is nothing like VARA's `CONNECT`, `DISCONNECT`,
  `ABORT`, `LISTEN` or `MYCALL`: every frame is a one-way broadcast with no
  acknowledgement or retry. The 2.5.0 changelog says an "integrated ARQ system" is
  coming; it isn't in the code read here.
- **VarAC's KISS frames would be dropped.** VarAC sends KISS frames with command byte
  `0x01` (docs/01, section on KISS frames). MODEM73 follows standard KISS, where `0x01` is
  TXDELAY: it ignores the frame without an error. Only `0x00` frames are transmitted.
- **Status comes from the control port**, not from lines on a command port: channel state
  (idle/TX/RX), PTT, and the SNR, mode and size of every decoded frame.
- **Every mode is received at once.** The receiver decodes OFDM, ROBUST and MFSK frames
  whatever mode is set for TX, so one MODEM73 hears every other MODEM73 station.

## 3. KISS port

### 3.1 Connection

| Item | Value | Option |
|---|---|---|
| Port | 8001 | `-p`, `--port` |
| Bind address | `0.0.0.0` (all interfaces) | `--bind` |
| Clients | up to 16 at once; each received frame goes to every client | |

### 3.2 Framing

Standard KISS: `FEND` (`C0`) … `FEND`, with `FESC` (`DB`) escapes `TFEND` (`DC`) and
`TFESC` (`DD`). Frames over 65,536 bytes are discarded by the parser. The first byte is split
into the port (high nibble, **ignored**) and the command (low nibble).

### 3.3 Commands from the client

| Command byte (low nibble) | Standard KISS meaning | What MODEM73 does |
|---|---|---|
| `0x00` | Data | **Transmits the payload** (see 3.4) |
| `0x01` | TXDELAY | Nothing (accepted and ignored; TX delay is set in MODEM73's own config) |
| `0x02` | P (persistence) | Nothing |
| `0x03` | SLOTTIME | Nothing |
| `0x04` | TXTAIL | Nothing |
| `0x05` | FULLDUPLEX | Nothing; logs "KISS full duplex request ignored" |
| `0x06` | SETHW | Nothing |
| `0x0F` | Return | Nothing (MODEM73's constant for it is `0xFF`, so `0x0F` falls through as an unknown command, logged only with `-v`) |

There are no replies or acknowledgements on the KISS port: a client can't tell from it
whether or when a frame was sent.

### 3.4 Sending (data frames)

- The payload is queued for TX as it is. MODEM73 adds no AX.25 or other header that the
  far end's KISS client sees.
- **Size limit:** the current mode's frame payload minus 2 bytes. OFDM frames carry 256 to
  6,144 bytes depending on modulation, rate and frame size; ROBUST modes 512 bytes (510 B
  MTU) or, for the `S` short-frame modes, 172 bytes (170 B MTU).
- **Larger payloads:** with fragmentation on (`fragmentation_enabled`), MODEM73 splits them
  into several frames, each with a 5-byte header (`F3`, packet ID ×2, sequence, flags), and
  the receiver reassembles them before delivery. **With fragmentation off, the payload is
  cut to the limit** with only a warning on MODEM73's console.
- **Channel access:** CSMA is on by default (`csma_enabled = true`, busy = any audio over
  the threshold). A queued frame waits for a clear channel; `--no-csma` sends at once.
  Other CSMA modes: `sync` (busy = a modem signal only) and `ranked` (stations take turns).

### 3.5 Receiving

- Each decoded frame (or reassembled packet) is sent to every KISS client as
  `C0 00 <payload> C0`: **command byte `0x00`, port 0**.
- Frames MODEM73 uses itself are not all passed on: **probe and probe-reply frames are
  not delivered** to KISS clients. Its text-message frames (`M73:<call>:<text>`) are shown
  in its own UI **and** delivered.
- Just before each delivery the control port sends an `rx_frame` event with that frame's
  SNR, mode and size (4.3), so a client of both ports can match them up. **Probe frames
  also get an `rx_frame` event** although they aren't delivered, so the events and the
  KISS frames don't always pair one to one.

## 4. Control port

### 4.1 Connection and wire format

| Item | Value | Option |
|---|---|---|
| Port | 8073 (`0` turns it off) | `--control-port` |
| Bind address | `127.0.0.1` | `--control-bind` |
| Format | each message is a **4-byte big-endian length** then that many bytes of **JSON** | |

### 4.2 Commands

| Command | Request | Reply / effect |
|---|---|---|
| `get_status` | `{"cmd":"get_status"}` | Channel state and counters (table below) |
| `get_config` | `{"cmd":"get_config"}` | All settings: callsign, modem type and mode, CSMA, TX drive, fragmentation, … |
| `set_config` | `{"cmd":"set_config", <fields>}` | Changes only the fields given (any `get_config` field). `{"ok":true}` / `{"ok":false}` |
| `rigctl` | `{"cmd":"rigctl","command":"F"}` | Passes the command to rigctld; returns its reply |
| `tx` | `{"cmd":"tx","data":"<base64>","oper_mode":-1}` | Sends a payload, as a KISS data frame would. `oper_mode` overrides the OFDM mode for this frame (`-1` = current). `{"ok":true,"size":n}` |
| `send_beacon` | `{"cmd":"send_beacon"}` | Queues one presence tone (station ID for CSMA's ranked mode) |
| `rx_frame_history` | `{"cmd":"rx_frame_history","limit":64,"since_seq":0}` | Recent decoded frames, newest first, same fields as `rx_frame` plus `age_s` |

`get_status` fields that matter to the mux:

| Field | Meaning | Nearest VARA line |
|---|---|---|
| `channel_state` | `"idle"`, `"tx"` or `"rx"` | `BUSY ON/OFF` (rx), `PTT ON/OFF` (tx) |
| `ptt_on` | PTT keyed now | `PTT ON/OFF` |
| `last_snr` | SNR of the last decoded frame (dB) | `SN` |
| `client_count` | KISS clients connected | none |
| `audio_connected`, `rigctl_connected` | health of the sound device and rigctld | none |
| `occupancy_pct`, `population` | channel use (CSMA on) and stations heard in 300 s | none |

Others: frame and error counters, BER.

**Not in `CONTROL_PORT.md`, found in the source** (`control_port.hh`, `kiss_tnc.cc`):

- `get_status` also returns **`tx_queue`**: the number of frames waiting to be sent. That is
  the nearest thing to VARA's `BUFFER` (frames, not bytes).
- Further commands: `send_probe`, `reconnect_audio`, `subscribe` / `unsubscribe` (streams
  for the terminal UI, such as settings and logs; `rx_frame` and `config_changed` events
  don't need them), **`get_ui_state`** (which includes **`version`**, the build's version
  string), `set_ui_settings`, `list_audio_devices`, `alc_tune`, `reset_stats` and `restart`.
  Being undocumented, these may change between versions.

### 4.3 Events (sent unasked to every control client)

| Event | When | Fields |
|---|---|---|
| `config_changed` | any setting changes | |
| `rx_frame` | a frame was decoded, just before it goes to the KISS clients | `seq`, `time`, `snr`, `ber_pct`, `level_db`, `size`, `reassembled`, `modem` (`ofdm`/`robust`/`mfsk`), `mode` (e.g. `QPSK 1/2 N`, `RDM-600`), and the mode's details |

There is no event for TX start/end, PTT or the TX queue: the mux would poll `get_status` for those.

## 5. Command line (for starting it from the mux)

| Option | Meaning | Default |
|---|---|---|
| `-h`, `--headless` | no terminal UI | UI on |
| `-p`, `--port`; `--bind` | KISS port and address | 8001, `0.0.0.0` |
| `--control-port`; `--control-bind` | control port and address | 8073, `127.0.0.1` |
| `-c`, `--callsign` | station callsign (sent in each frame's header) | `N0CALL` |
| `-d`; `--input-device`; `--output-device` | sound devices (`--list-audio` lists them) | system default |
| `--modem ofdm\|mfsk\|robust`, `-m`, `-r`, `--robust-mode`, `--mfsk-mode` | TX mode | OFDM QPSK 1/2, normal frames |
| `--ptt none\|rigctl\|vox\|com\|cm108\|hamlib` and their options | PTT | none |
| `--tx-level` | TX audio, 5-100 % | 100 |
| `--csma-mode`, `--no-csma`, … | channel access | threshold |
| `--config FILE` | settings file | Linux `~/.config/modem73/settings`; Windows `%APPDATA%\modem73\settings` |

Several MODEM73s on one PC (one per callsign, as the mux runs other modems) need their own
KISS and control ports and, presumably, their own `--config` file.

## 6. Modes

| Family | Use | Rates | Bandwidth |
|---|---|---|---|
| **OFDM** (from aicodix COFDMTV) | FM, good HF paths | BPSK to QAM4096, code rates 1/4-5/6: about 790 bps to over 13 kbps | 2400 Hz |
| **ROBUST** (RDM) | fading HF (40/80 m NVIS) | RDM-1200 1150 bps down to RDMN-150 149 bps; `S` short-frame variants | 2400 Hz, or 600 Hz for RDMN |
| **MFSK** | weak signal, backup | MFSK-8, -16, -32, -32R | |

## 7. What VARA's TNC interface has and MODEM73 doesn't

The step 2 cross walk goes through these one by one. In outline, MODEM73 has no:

- **Text command port**, so none of VarAC's commands: `VERSION`, `MYCALL`, `LISTEN ON/OFF`,
  `LISTEN CQ`, `CHAT ON`, `BW…`, `IGNOREKISSDCD`, `TUNE`, `CLEANTXBUFFER`.
- **Connected sessions**: `CONNECT`, `CONNECTED`, `DISCONNECT`, `DISCONNECTED`, `ABORT`,
  and no data port for session data.
- **CQ frames**: VarAC's CQ and beacon are `CQFRAME <call>-<n> <bw>` on the command port
  (docs/02, B1 and E4), not KISS.
- **Status lines**: `PENDING`/`CANCELPENDING`, `BUSY`, `PTT`, `BUFFER`, `SN`, `BITRATE`,
  `IAMALIVE`, `REGISTERED`. Most have a control-port equivalent (4.2) the mux could turn
  into these lines.

## 8. First conclusions for the mux

To be worked out in steps 2 and 5; recorded here while the source is fresh:

1. **VarAC's broadcasts could work through MODEM73** if the mux rewrites the KISS command
   byte: VarAC's `0x01` to `0x00` going to MODEM73, and `0x00` to `0x01` coming back (if
   VarAC needs it; to test). That covers broadcasts (E1/E2), Pathfinder (E7) and the VMail
   `<SMP>` notice (C13), which are KISS frames from VarAC.
2. **CQs, beacons and QSOs can't, as things stand.** They need `CQFRAME` and connected
   sessions, which MODEM73 doesn't have. The mux would have to provide them itself (its own
   CQ frames, and an ARQ layer over KISS) or wait for MODEM73's ARQ.
3. **Signal reports and status are available** from the control port (`rx_frame`'s SNR,
   `get_status`'s channel state and PTT), so the mux could give VarAC `SN`, `BUSY` and `PTT`
   lines for MODEM73 as it does for Data2G (F23).
4. **Broadcast length:** VarAC sends up to 171-byte KISS frames (docs/02, E2). That fits
   every OFDM mode and the 510-byte ROBUST modes, but not the 170-byte `S` modes unless
   fragmentation is on; otherwise MODEM73 cuts the frame (as Mercury does, F17).
5. **Windows:** the mux runs on Windows, where MODEM73 is the experimental port. Running it
   under WSL is the developer's recommendation; the mux would then reach it over TCP like a
   modem on another computer.

## 9. Questions for the MODEM73 developer

1. Is the ARQ system still planned, and when? What interface will it have (a VARA-style
   command port, or control-port commands)?
2. Would MODEM73 accept KISS command `0x01` as data (VarAC's choice), or should the mux
   rewrite it?
3. Could the control port send an event when a frame starts and ends transmitting (PTT),
   so the mux doesn't have to poll `get_status` for `ptt_on` and `tx_queue`? Can the
   undocumented `tx_queue` field and `get_ui_state`'s `version` be relied on?
4. Is the Windows port expected to keep parity with upstream, and is it suitable for
   on-air testing, or should Windows users use WSL?
5. Can two instances run on one PC with separate `--config` files, ports and sound devices
   (the mux's two-station bench)?
