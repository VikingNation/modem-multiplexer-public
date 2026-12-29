//! Session state machine and command/data fix-ups, with no I/O.
//!
//! The proxy feeds in bytes from each side and calls `tick` when `next_deadline` passes.
//! Each call returns what to write where, plus events for the log. Fix-up IDs (F1..F18, X1..)
//! refer to docs/01-mercury-varac-fixups.md.
//!
//! `Core` is the station: the VarAC side and the session (`Station`), driving one or more
//! modem links (`link::Link`) that hold the modem-side fix-ups. With several modems
//! (docs/05-multi-modem-plan.md, phase 1) the TX modem carries calls, CQs and broadcasts and
//! listens; the others are kept at `LISTEN OFF` and only their `BUSY` and `PTT` reach VarAC.

use std::collections::VecDeque;
use std::fmt;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::config::Fixups;
use crate::modes::{self, KissFrame, KissSplitter};

mod link;
use link::Link;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Port {
    Cmd,
    Data,
    Kiss,
}

impl fmt::Display for Port {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Port::Cmd => "cmd",
            Port::Data => "data",
            Port::Kiss => "kiss",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum State {
    Idle,
    Calling,
    Answering,
    Connected,
    Disconnecting,
}

/// Which modem is behind the multiplexer, from its answer to `VERSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Modem {
    Unknown,
    /// Mercury answers `VARA version 4.9.0 registered`.
    Mercury,
    /// VARA answers `VERSION VARA HF v4.9.2`.
    Vara,
    /// Data2G answers `VERSION Data2G <version>`.
    Data2G,
    /// Any other answer: a VARA-style modem with no Mercury fix-ups.
    Other,
}

impl Modem {
    /// X7: name the modem from its `VERSION` answer. Only Mercury's own wording counts as Mercury.
    pub fn from_version(t: &str) -> Modem {
        if t.starts_with("VARA version") {
            Modem::Mercury
        } else if t.starts_with("VERSION VARA") {
            Modem::Vara
        } else if t.starts_with("VERSION Data2G") {
            Modem::Data2G
        } else {
            Modem::Other
        }
    }

}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    State { from: State, to: State },
    KeepaliveRemoved { port: Port, count: usize },
    DataFramingLost { byte: u8 },
    /// F3: VarAC's DISCONNECT is being held because Mercury still has data queued.
    /// F3: `queued` is the modem's last BUFFER; 0 means it hasn't yet reported VarAC's last data.
    DisconnectHeld { queued: u64 },
    /// F3: the held DISCONNECT went to Mercury.
    DisconnectReleased { reason: &'static str },
    /// F5: a repeated DISCONNECT was answered locally.
    DuplicateDisconnect,
    /// F3: the link closed with data still queued in Mercury.
    DataLoss { queued: u64 },
    /// M1: Mercury reported BUFFER 0, but far fewer bytes went on the air than VarAC queued.
    UnsentAcked { missing: u64, queued: u64 },
    /// M1: the other station closed the link right after Mercury reported the last bytes sent.
    DrainThenClosed { queued: u64, secs: f64 },
    /// F16: VarAC was given an estimated BUFFER instead of Mercury's.
    BufferEstimated { real: u64, shown: u64 },
    /// F12: Mercury rejected CLEANTXBUFFER; VarAC got this reply instead.
    CleanTxBufferAnswered(&'static str),
    /// F4: VarAC wrote data while no link was up.
    IdleDataDropped { bytes: usize, state: State },
    /// F4/U4: Mercury reported queued data VarAC did not write in this session.
    LeakedBuffer { queued: u64 },
    /// F5: no DISCONNECTED arrived in time.
    WatchdogFired,
    /// X3: VarAC opened a new command connection in the middle of a session.
    SessionReset { state: State },
    /// VarAC's command connection closed in the middle of a session; the mux aborts it.
    /// X9: `cmd` is what the mux sends for it (DISCONNECT once a link is up, else ABORT).
    AppGone { state: State, cmd: &'static str },
    /// F8: an outgoing call ran past the connect timeout.
    ConnectTimeout,
    /// The operator asked for a disconnect from the web UI.
    ForcedDisconnect { closed_locally: bool },
    /// F5: VarAC's ABORT did not work in Mercury, so the session was closed locally.
    AbortFallback { reason: &'static str },
    /// F13: nothing from Mercury's command port for this long.
    ModemSilent { secs: u64 },
    /// F13: Mercury is talking again.
    ModemHeard,
    /// A reply to a command the multiplexer sent itself was not passed to VarAC.
    ReplySwallowed(String),
    /// F7 (Mercury's BITRATE) or F21 (Data2G's MODE lines): `fix` names which.
    BitrateRewritten { fix: &'static str, from: String, to: String },
    Version(String),
    /// F22 or `[version]`: a modem's `VERSION` answer, sent to VarAC in other words.
    VersionRewritten { from: String, to: String },
    /// F23: `HAND CANCEL` sent to Data2G so it reports each burst's SNR (`REF` lines).
    Data2gSnrOn,
    /// F24: `BCAST MODE` sent to Data2G, so KISS broadcasts go out in this mode.
    Data2gBroadcastMode { mode: String },
    /// F24: Data2G answered WRONG to it.
    Data2gBroadcastRefused { mode: String },
    /// F14: Mercury reported its listen mode.
    ListenMode { index: i32, name: String },
    /// F14: the multiplexer sent `MODE <index>`.
    ListenModeSet { index: i32 },
    /// F14: the listen mode could not be set or read.
    ListenModeFailed(String),
    /// A KISS data frame from VarAC (payload bytes after the command byte).
    Broadcast { bytes: usize },
    /// K2: a KISS frame waits, because another modem than the TX modem has the session.
    BroadcastHeld { bytes: usize, waiting: usize },
    /// K2: held KISS frames go to the TX modem.
    HeldBroadcastsSent { frames: usize },
    /// K2: a held KISS frame that is not sent.
    BroadcastDropped { bytes: usize, reason: &'static str },
    /// F14: a KISS frame longer than one broadcast frame; Mercury will cut it off.
    BroadcastTooLong { bytes: usize, max: usize, mode: String },
    /// Phase 1: the TX modem changed (names).
    TxModemChanged { from: String, to: String },
    /// Phase 1: a TX modem change waits for the session to end.
    TxModemPending { to: String },
    /// A modem's command connection dropped while it held the session; VarAC is told
    /// DISCONNECTED.
    SessionModemLost { modem: String },
    /// VarAC called while the modem that would place the call isn't connected; the call was
    /// not sent and VarAC is told DISCONNECTED.
    CallNotSent { modem: String },
    /// VarAC's call, CQ or beacon while another program has the station.
    HeldNotSent { what: &'static str },
    /// VarAC's setup sent again to a modem that (re)connected (number of lines).
    SetupReplayed { modem: String, lines: usize },
    /// 3.5: a second modem keyed while another one was keyed; it is aborted.
    SecondModemKeyed { modem: String },
    /// 3.5: PTT ON lasted this long with no PTT OFF; VarAC was sent PTT OFF.
    PttStuck { secs: u64 },
    /// Phase 1: a modem other than the TX modem reported an incoming call; ignored.
    CallOnOtherModem { modem: String },
    /// Phase 3: a call came in on this modem, which takes the session; the others stop listening.
    CallTaken { modem: String, tx: bool },
    /// Phase 3: the multiplexer turned a modem's listening on or off.
    ListenSet { modem: String, on: bool },
    /// F19/M3: VarAC's ABORT was sent to Data2G as DISCONNECT, so the other station is told.
    AbortAsDisconnect { modem: String },
    /// F19/M3: no DISCONNECTED came after that DISCONNECT in time; the real ABORT went out.
    /// The ABORT after F19's or F20's DISCONNECT: `fix` names which sent the DISCONNECT.
    AbortAfterDisconnect { fix: &'static str },
    /// F20/M4: nothing heard from the other station for this long; the link is closed.
    DeadLink { secs: u64 },
    /// M2: the modem that held the session keyed (`on`) or unkeyed after it ended, `secs` after
    /// its `DISCONNECTED`; the other modems wait until it has been quiet for the guard time.
    SessionTail { modem: String, on: bool, secs: f64 },
    /// M6: VarAC's CQ/beacon is over without a `CANCELPENDING` (Data2G sends none: its
    /// `PTT OFF` ends it), or the mark was cleared after `CQ_OUT_MAX` (`timed_out`).
    CqOver { modem: String, secs: f64, timed_out: bool },
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Event::State { from, to } => write!(f, "state {from:?} -> {to:?}"),
            Event::KeepaliveRemoved { port, count } => write!(f, "removed {count} keepalive 0x00 on {port}"),
            Event::DataFramingLost { byte } => {
                write!(f, "data port no longer matches VarAC framing (byte 0x{byte:02x}); lone-read rule only")
            }
            Event::DisconnectHeld { queued: 0 } => {
                write!(f, "F3 holding DISCONNECT: the modem hasn't reported VarAC's last data sent")
            }
            Event::DisconnectHeld { queued } => {
                write!(f, "F3 holding DISCONNECT: the modem has {queued} bytes queued")
            }
            Event::DisconnectReleased { reason } => write!(f, "F3 DISCONNECT sent to the modem ({reason})"),
            Event::DuplicateDisconnect => write!(f, "F5 repeated DISCONNECT answered locally"),
            Event::DataLoss { queued } => {
                write!(f, "DATA LOSS: link closed with {queued} bytes still queued in the modem")
            }
            Event::UnsentAcked { missing, queued } => write!(
                f,
                "POSSIBLE DATA LOSS: Mercury reported BUFFER 0 (was {queued}), but about {missing} bytes never went on the air; they may not have been delivered"
            ),
            Event::DrainThenClosed { queued, secs } => write!(
                f,
                "POSSIBLE DATA LOSS: the other station closed the link {secs:.1} s after Mercury reported the last {queued} bytes sent; they may not have been delivered"
            ),
            Event::BufferEstimated { real, shown } => {
                write!(f, "F16 BUFFER {real} from Mercury shown to VarAC as {shown}")
            }
            Event::CleanTxBufferAnswered(r) => {
                write!(f, "F12 Mercury rejected CLEANTXBUFFER; VarAC told {r:?}")
            }
            Event::IdleDataDropped { bytes, state } => {
                write!(f, "F4 dropped {bytes} bytes VarAC wrote while {state:?}")
            }
            Event::LeakedBuffer { queued } => {
                write!(f, "F4 the modem reports {queued} bytes queued that VarAC did not write this session")
            }
            Event::WatchdogFired => write!(f, "F5 disconnect watchdog fired; session closed"),
            Event::SessionReset { state } => {
                write!(f, "X3 VarAC reconnected while {state:?}; session state cleared")
            }
            Event::AppGone { state, cmd } => write!(f, "VarAC went away while {state:?}; sending {cmd}"),
            Event::ConnectTimeout => write!(f, "F8 connect timeout; sending DISCONNECT"),
            Event::ForcedDisconnect { closed_locally: false } => write!(f, "operator forced DISCONNECT"),
            Event::AbortFallback { reason } => {
                write!(f, "F5 ABORT fallback ({reason}); session closed locally")
            }
            Event::ModemSilent { secs } => write!(
                f,
                "F13 nothing from the modem for {secs} s (IAMALIVE is due every 60 s); is it running and is its audio working?"
            ),
            Event::ModemHeard => write!(f, "F13 the modem is responding again"),
            Event::ForcedDisconnect { closed_locally: true } => {
                write!(f, "operator forced disconnect; session closed without waiting for the modem")
            }
            Event::ReplySwallowed(l) => write!(f, "reply to multiplexer's own command not passed on: {l:?}"),
            Event::BitrateRewritten { fix, from, to } => write!(f, "{fix} {from:?} -> {to:?}"),
            Event::Version(v) => write!(f, "modem version: {v}"),
            Event::VersionRewritten { from, to } => write!(f, "F22 {from:?} sent to VarAC as {to:?}"),
            Event::Data2gSnrOn => write!(
                f,
                "F23 Data2G: HAND CANCEL sent so it reports each burst's SNR (REF lines); VarAC gets them as SN"
            ),
            Event::Data2gBroadcastMode { mode } => write!(f, "F24 Data2G: asked to send broadcasts in {mode}"),
            Event::Data2gBroadcastRefused { mode } => write!(
                f,
                "F24 Data2G answered WRONG to broadcast mode {mode}: its broadcasts stay in its own mode, which may be wider than 500 Hz. Check data2g_broadcast_mode: is it one of Data2G's modes, and within Data2G's --kiss-bw?"
            ),
            Event::ListenMode { index, name } => write!(f, "F14 Mercury's listen mode is {index} {name}"),
            Event::ListenModeSet { index } => write!(
                f,
                "F14 setting Mercury's listen mode to {index} ({})",
                modes::name(*index).unwrap_or("?")
            ),
            Event::ListenModeFailed(why) => write!(f, "F14 listen mode not set: {why}"),
            Event::Broadcast { bytes } => write!(f, "KISS broadcast from VarAC, {bytes} bytes"),
            Event::BroadcastHeld { bytes, waiting } => {
                write!(f, "K2 KISS broadcast of {bytes} bytes waits for the session to end ({waiting} waiting)")
            }
            Event::HeldBroadcastsSent { frames } => write!(f, "K2 the session is over: {frames} held KISS broadcast(s) sent now"),
            Event::BroadcastDropped { bytes, reason } => write!(f, "K2 held KISS broadcast of {bytes} bytes not sent: {reason}"),
            Event::BroadcastTooLong { bytes, max, mode } => write!(
                f,
                "F14 broadcast of {bytes} bytes is longer than {mode}'s {max}; Mercury will cut it off"
            ),
            Event::TxModemChanged { from, to } => write!(f, "TX modem {from} -> {to}"),
            Event::TxModemPending { to } => write!(f, "TX modem will change to {to} when this session ends"),
            Event::SessionModemLost { modem } => {
                write!(f, "modem {modem} dropped during the session; VarAC told DISCONNECTED")
            }
            Event::HeldNotSent { what } => write!(f, "VarAC's {what} not sent: Winlink Express has the station until its ARDOP session is closed"),
            Event::CallNotSent { modem } => {
                write!(f, "call not sent: {modem} isn't connected to the mux (is it running, and on the mux's ports?); VarAC told DISCONNECTED")
            }
            Event::SetupReplayed { modem, lines } => {
                write!(f, "VarAC's setup ({lines} lines) sent to {modem}")
            }
            Event::SecondModemKeyed { modem } => {
                write!(f, "{modem} keyed while another modem was keyed; sending it ABORT")
            }
            Event::PttStuck { secs } => {
                write!(f, "PTT ON for {secs} s with no PTT OFF; VarAC sent PTT OFF to unkey the radio")
            }
            Event::CallOnOtherModem { modem } => {
                write!(f, "{modem} reported a call but isn't the TX modem; sent it ABORT and LISTEN OFF")
            }
            Event::CallTaken { modem, tx } => {
                let note = if *tx { "" } else { " (not the TX modem)" };
                write!(f, "call came in on {modem}{note}; the other modems stop listening")
            }
            Event::ListenSet { modem, on } => write!(f, "{modem}: LISTEN {}", if *on { "ON" } else { "OFF" }),
            Event::AbortAsDisconnect { modem } => {
                write!(f, "F19 {modem}: VarAC's ABORT sent as DISCONNECT so the other station is told")
            }
            Event::AbortAfterDisconnect { fix } => write!(f, "{fix}: no DISCONNECTED after the DISCONNECT; ABORT sent"),
            Event::DeadLink { secs } => {
                write!(f, "F20: nothing heard from the other station for {secs} s; link taken as dead, DISCONNECT sent")
            }
            Event::SessionTail { modem, on: true, secs } => {
                write!(f, "M2 {modem}: on the air {secs:.1} s after the session ended; the other modems wait")
            }
            Event::SessionTail { modem, on: false, secs } => {
                write!(f, "M2 {modem}: off the air {secs:.1} s after the session ended; the other modems listen after the guard time")
            }
            Event::CqOver { modem, secs, timed_out: false } => {
                write!(f, "M6 {modem}: our CQ/beacon is off the air after {secs:.1} s (PTT OFF; it sends no CANCELPENDING); the other modems listen after the guard time")
            }
            Event::CqOver { modem, secs, timed_out: true } => {
                write!(f, "M6 {modem}: our CQ/beacon/broadcast had no end from the modem after {secs:.0} s; the other modems listen again")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    ToApp(Port, Vec<u8>),
    /// To the modem with this index in the station's list.
    ToModem(usize, Port, Vec<u8>),
    Event(Event),
    /// An event about one modem (index in the station's list).
    ModemEvent(usize, Event),
}

#[derive(Debug, Clone, Serialize)]
pub struct CoreStatus {
    pub state: State,
    pub sn: Option<f64>,
    /// Last BITRATE line sent to VarAC.
    pub bitrate: Option<String>,
    pub ptt: bool,
    /// Last `BUFFER n` from Mercury.
    pub queued: u64,
    /// `<caller> <called> <bandwidth>` from CONNECTED.
    pub link: Option<String>,
    pub mycall: Option<String>,
    pub disconnect_held: bool,
    pub data_framed: bool,
    /// F13: Mercury's command port has gone quiet.
    pub modem_silent: bool,
    /// Seconds since anything arrived from Mercury's command port (None = not connected).
    #[serde(skip)]
    pub modem_rx_ago: Option<f64>,
    /// F14: listen mode as last reported by Mercury, e.g. "12 MFSK500".
    pub listen_mode: Option<String>,
    /// F14: the listen mode the multiplexer keeps Mercury on (None = off).
    pub listen_mode_target: Option<String>,
    /// A CQ, beacon or KISS broadcast VarAC asked for is going out.
    pub cq: bool,
    /// The modem, from its answer to VERSION. (`modem` is the instance's address.)
    #[serde(rename = "modem_type")]
    pub modem: Modem,
    /// F16: the BUFFER VarAC was last shown, when it differs from Mercury's.
    pub queued_shown: Option<u64>,
    /// Every modem of the station (phase 1).
    pub modems: Vec<ModemStatus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModemStatus {
    pub name: String,
    #[serde(rename = "modem_type")]
    pub modem: Modem,
    pub connected: bool,
    pub version: Option<String>,
    pub busy: bool,
    pub ptt: bool,
    /// Carries calls, CQs and broadcasts.
    pub tx: bool,
    /// Holds the current session.
    pub session: bool,
    pub silent: bool,
    /// Phase 2: chosen as the next TX modem, taking over when the session ends.
    pub pending_tx: bool,
    /// Listening for calls: the TX modem, with VarAC connected and its `LISTEN ON`.
    pub listening: bool,
    /// Last `SN` this modem reported.
    pub sn: Option<f64>,
    /// Seconds since anything arrived on this modem's command port (None = not connected).
    #[serde(skip)]
    pub rx_ago: Option<f64>,
    /// Unix time of the same, filled in by the proxy for the web UI.
    pub last_rx: Option<f64>,
}

/// 3.5: longest PTT ON before VarAC is told PTT OFF anyway.
const PTT_LIMIT: Duration = Duration::from_secs(120);

/// How long after CONNECTED a non-zero BUFFER counts as leaked data, if VarAC wrote nothing.
const LEAK_WINDOW: Duration = Duration::from_secs(3);
/// How long a synthetic DISCONNECTED suppresses Mercury's own late one.
const SUPPRESS_WINDOW: Duration = Duration::from_secs(600);
/// M1: a link closed by the other station this soon after BUFFER went to 0 is suspicious.
/// A normal close after delivery takes 13-19 s (baseline D1/D2); the losses were 1.6-2.3 s.
const DRAIN_CLOSE_WINDOW: Duration = Duration::from_secs(5);
/// X2: a PENDING from the TX modem this soon after VarAC's own KISS frame is the modem sending it,
/// not an incoming call. VARA waits for a clear channel first: 0.04-0.77 s mostly, 2.5 s once
/// (2026-12-26).
const KISS_PENDING_WINDOW: Duration = Duration::from_secs(10);
/// X8: after BUFFER 0 during an F3 hold, wait this long for VarAC's next piece before sending
/// DISCONNECT. VarAC writes a long message in pieces, each after the modem's BUFFER 0
/// (VARA 2026-12-05: 1.7-2.1 s later).
const SETTLE_AFTER_DRAIN: Duration = Duration::from_secs(5);
/// X8: VarAC wrote data the modem hasn't reported yet (VARA reports BUFFER only after its
/// first frame: 7.7-7.8 s on 2026-12-05). Hold this long for the report before sending DISCONNECT.
const UNREPORTED_WAIT: Duration = Duration::from_secs(15);


/// The VarAC side: one per station. The session state machine and the fix-ups that concern
/// the session as a whole (F3 hold, F5 watchdog and ABORT, F8, X2, X3).
struct Station {
    state: State,
    app_line: Vec<u8>,
    connected_at: Option<Instant>,
    /// DISCONNECT has been sent to Mercury this session.
    disconnect_sent: bool,
    /// F3: deadline for a held DISCONNECT (restarted whenever the data makes progress, X8).
    held_until: Option<Instant>,
    /// X8: the held DISCONNECT goes out at this time unless VarAC writes more or the modem
    /// reports data queued.
    settle_until: Option<Instant>,
    /// X8: VarAC wrote data this session that the modem hasn't yet reported sent (BUFFER 0).
    unreported: bool,
    /// X9: VarAC's command connection closed; nothing more will come from it.
    app_gone: bool,
    /// F5: watchdog deadline.
    watchdog: Option<Instant>,
    /// F8: connect deadline.
    connect_deadline: Option<Instant>,
    suppress_disconnected_until: Option<Instant>,
    link: Option<String>,
    mycall: Option<String>,
    /// F5: VarAC sent ABORT; the next OK/WRONG from Mercury is its answer.
    abort_reply_pending: bool,
    abort_deadline: Option<Instant>,
    /// F19: VarAC's ABORT went to Data2G as DISCONNECT; the real ABORT goes at this time.
    abort_as_disconnect: Option<Instant>,
    /// Which fix-up armed `abort_as_disconnect`: "F19" (VarAC's ABORT) or "F20" (dead link).
    abort_by: &'static str,
    /// F20: the last sign of the other station in this session (CONNECTED, BUSY ON, data).
    heard_at: Option<Instant>,
    /// A CQ/beacon (`CQFRAME`) or KISS broadcast from VarAC is going out; its PENDING is not a call.
    cq_out: bool,
    /// X2: VarAC's last KISS data frame; a PENDING right after it is the modem sending it.
    kiss_sent_at: Option<Instant>,
}

/// A modem behind a station: name, type from the config (None = from `VERSION`), fix-ups.
pub struct ModemSpec {
    pub name: String,
    pub modem: Option<Modem>,
    pub fx: Fixups,
    /// Phase 3: answer calls on this modem too, when it isn't the TX modem.
    pub listen: bool,
}

/// A station: the VarAC side and its session, and the modem links behind it.
pub struct Core {
    fx: Fixups,
    st: Station,
    links: Vec<Link>,
    /// The TX modem: calls, CQs, broadcasts, and the only one listening (phase 1).
    tx: usize,
    /// A TX change asked for during a session, applied when it ends.
    pending_tx: Option<usize>,
    /// The modem holding the session (phase 1: always the TX modem).
    session: Option<usize>,
    /// VarAC's command connection is open.
    app_up: bool,
    /// VarAC's setup commands, latest per setting, in order: sent to every modem, and again
    /// to a modem that (re)connects.
    setup: Vec<(String, Vec<u8>)>,
    /// 3.4/3.5: what VarAC was last told.
    busy_out: bool,
    ptt_out: bool,
    ptt_since: Option<Instant>,
    /// Phase 3: per modem, answer calls when it isn't the TX modem (config `listen`).
    listen: Vec<bool>,
    /// Phase 3: the last LISTEN the multiplexer sent each modem (None = unknown: send again).
    listen_sent: Vec<Option<bool>>,
    /// Phase 3: after a session, the modems listen again from this time (guard for the last ACK).
    relisten_guard: Duration,
    relisten_at: Option<Instant>,
    /// Phase 3: a session (or call) was up at the last check; its end starts the guard time.
    was_in_use: bool,
    /// Phase 3: VarAC's CQ, beacon or broadcast is going out: the other modems are paused
    /// until the TX modem unkeys (or this time).
    bcast_until: Option<Instant>,
    bcast_keyed: bool,
    /// K1: our broadcast has just unkeyed; another keydown before this time is more of it.
    bcast_reopen_until: Option<Instant>,
    /// K4: whole KISS frames from VarAC's byte stream.
    kiss_in: KissSplitter,
    /// K2: KISS frames held during another modem's session, oldest first.
    kiss_held: VecDeque<(Instant, KissFrame)>,
    /// K2: frames wait for a session that is still up.
    kiss_wait_session: bool,
    /// K2: that session has ended; the guard time is over at this time.
    kiss_guard_until: Option<Instant>,
    /// M6: when VarAC's CQ/beacon or KISS broadcast (`cq_out`) started.
    cq_at: Option<Instant>,
    /// Another program (Winlink Express) has the station: VarAC can't call or broadcast, and no
    /// modem listens (`Core::hold`).
    held: bool,
    /// VarAC's call wasn't sent (its modem isn't connected): it gets DISCONNECTED at this time.
    refused_call: Option<Instant>,
    /// Phase 3: KISS frames recently passed to VarAC, so one heard by two modems goes once.
    kiss_recent: Vec<(Instant, Vec<u8>)>,
    /// M2: the modem that held the last session (or call).
    last_session: Option<usize>,
    /// M2: that modem may still be on the air after the session ended.
    tail: Option<Tail>,
}

/// M2 (docs/07, G5): Data2G keeps transmitting after `DISCONNECTED` (2.7-5 s keydowns that
/// start up to about 5 s after it, on both stations). Until the modem that held the session
/// has gone quiet, the other modems don't listen again, so none of them answers a call while
/// the radio is still keyed.
struct Tail {
    modem: usize,
    /// When the session ended.
    ended: Instant,
    /// The other modems wait at least until this time (Data2G: `DATA2G_TAIL` after the end).
    wait_until: Instant,
    /// It is keyed now.
    keyed: bool,
}

impl Tail {
    /// After this a keydown is no longer taken for the session's tail, and a stuck PTT no
    /// longer holds the other modems.
    fn cap(&self) -> Instant {
        self.ended + TAIL_MAX
    }
}

/// Phase 3: default time after a session before the modems listen again.
const RELISTEN_GUARD: Duration = Duration::from_secs(3);
/// Phase 3: longest pause of the other modems for one CQ, beacon or broadcast of ours.
const BCAST_PAUSE: Duration = Duration::from_secs(60);
/// K2: at most this many KISS frames are held, each at most this long.
const KISS_HELD_MAX: usize = 16;
const KISS_HELD_FOR: Duration = Duration::from_secs(600);
/// Phase 3: a KISS frame heard by two modems within this time is passed once.
const KISS_DEDUPE: Duration = Duration::from_secs(2);
/// M2: after a Data2G session the other modems wait at least this long (its last keydown
/// started up to 5 s after `DISCONNECTED` in baseline D1-D6), and then until it is quiet.
const DATA2G_TAIL: Duration = Duration::from_secs(8);
/// M6: the longest VarAC's CQ/beacon or KISS broadcast is taken to be on the air with no end
/// from the modem; after it the other modems listen again (bench 2026-12-12: a Data2G CQ, which
/// has no CANCELPENDING, kept them off for good).
const CQ_OUT_MAX: Duration = Duration::from_secs(120);
/// M2: the longest a session's tail is watched for.
const TAIL_MAX: Duration = Duration::from_secs(30);
/// A call that can't be placed is ended this long after VarAC's CONNECT. An answer in the same
/// millisecond leaves VarAC's button on DISCONNECT (bench, 2026-12-25 16:26).
const REFUSED_CALL_DELAY: Duration = Duration::from_secs(2);

fn secs(s: f64) -> Option<Duration> {
    (s > 0.0).then(|| Duration::from_secs_f64(s))
}

fn text(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).trim_matches(|c| c == '\r' || c == '\n' || c == ' ').to_string()
}

/// F23: Data2G sends a burst's `REF` after the line it caused (bench, 2026-12-12:
/// `CQFRAME N0CALL-2 500|REF 65 5520.64 -0.0 13.3|BUSY OFF`); VARA sends its `SN` before.
/// Move each REF ahead of the CQFRAME, PENDING or CONNECTED just before it in the same read.
fn ref_first(lines: &mut Vec<Vec<u8>>) {
    let key = |l: &[u8]| {
        let t = text(l);
        let w = t.split_whitespace().next().unwrap_or("").to_string();
        matches!(w.as_str(), "CQFRAME" | "PENDING" | "CONNECTED")
    };
    let mut j = 0;
    while j < lines.len() {
        if text(&lines[j]).starts_with("REF ") {
            // The nearest earlier key line with no REF between.
            let mut i = j;
            while i > 0 && !text(&lines[i - 1]).starts_with("REF ") {
                i -= 1;
                if key(&lines[i]) {
                    let r = lines.remove(j);
                    lines.insert(i, r);
                    break;
                }
            }
        }
        j += 1;
    }
}

fn line(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(b'\r');
    v
}


impl Core {
    /// A station with one modem whose type is learnt from `VERSION` (the old config format).
    pub fn new(fx: Fixups) -> Self {
        let spec = ModemSpec { name: "modem".into(), modem: None, fx: fx.clone(), listen: true };
        Self::with_modems(fx, vec![spec], 0)
    }

    /// A station with these modems; `tx` is the index of the TX modem.
    pub fn with_modems(fx: Fixups, modems: Vec<ModemSpec>, tx: usize) -> Self {
        assert!(!modems.is_empty() && tx < modems.len());
        let listen: Vec<bool> = modems.iter().map(|m| m.listen).collect();
        let n = modems.len();
        let links = modems.into_iter().enumerate().map(|(i, m)| Link::new(i, m.name, m.modem, m.fx)).collect();
        Self {
            fx: fx.clone(),
            st: Station {
                state: State::Idle,
                app_line: Vec::new(),
                connected_at: None,
                disconnect_sent: false,
                held_until: None,
                settle_until: None,
                unreported: false,
                app_gone: false,
                watchdog: None,
                connect_deadline: None,
                suppress_disconnected_until: None,
                link: None,
                mycall: None,
                abort_reply_pending: false,
                abort_deadline: None,
                abort_as_disconnect: None,
                abort_by: "F19",
                heard_at: None,
                cq_out: false,
                kiss_sent_at: None,
            },
            links,
            tx,
            pending_tx: None,
            session: None,
            app_up: false,
            setup: Vec::new(),
            busy_out: false,
            ptt_out: false,
            ptt_since: None,
            listen,
            listen_sent: vec![None; n],
            relisten_guard: RELISTEN_GUARD,
            relisten_at: None,
            was_in_use: false,
            bcast_until: None,
            bcast_keyed: false,
            bcast_reopen_until: None,
            kiss_in: KissSplitter::default(),
            kiss_held: VecDeque::new(),
            kiss_wait_session: false,
            kiss_guard_until: None,
            cq_at: None,
            held: false,
            refused_call: None,
            kiss_recent: Vec::new(),
            last_session: None,
            tail: None,
        }
    }

    /// Phase 3: time after a session before the modems listen again (config `relisten_guard_secs`).
    pub fn set_relisten_guard(&mut self, secs: f64) {
        self.relisten_guard = Duration::from_secs_f64(secs.max(0.0));
    }

    /// `[version]`: what the client is told for each modem's `VERSION`.
    pub fn set_version_replies(&mut self, replies: &[crate::config::VersionReply]) {
        for (l, r) in self.links.iter_mut().zip(replies) {
            l.version_reply = r.clone();
        }
    }

    /// The version modem `m`'s program file gives (Mercury's real one).
    pub fn set_program_version(&mut self, m: usize, v: String) {
        self.links[m].program_version = Some(v);
    }

    /// Phase 3 is on: several modems, and one besides the TX modem answers calls. Otherwise the
    /// station works as in phase 1 (and a one-modem station exactly as before).
    fn trimode(&self) -> bool {
        self.links.len() > 1 && (0..self.links.len()).any(|m| m != self.tx && self.listen[m])
    }

    /// VarAC's own listening switch (its last `LISTEN ON/OFF`).
    fn app_listen_on(&self) -> bool {
        self.app_up && self.setup.iter().any(|(k, r)| k == "LISTEN" && text(r).eq_ignore_ascii_case("LISTEN ON"))
    }

    /// Phase 3, 3.3: should modem `m` be listening (guard time and broadcast pause aside)?
    fn should_listen(&self, m: usize) -> bool {
        self.app_listen_on()
            && !self.held
            && self.links[m].modem_link
            && (m == self.tx || self.listen[m])
            && self.st.state == State::Idle
            && !(self.st.cq_out && m != self.tx)
    }

    /// Phase 3: the guard time after a session, or our CQ/broadcast on the air: a modem that
    /// isn't listening waits before it starts (one that is, keeps on).
    fn waiting_to_listen(&self, m: usize, now: Instant) -> bool {
        self.relisten_at.is_some_and(|t| now < t)
            || (m != self.tx && self.bcast_until.is_some_and(|t| now < t))
            || self.tail.as_ref().is_some_and(|t| m != t.modem && now < t.cap() && (t.keyed || now < t.wait_until))
    }

    /// M2: how long the other modems wait after a session on this modem, keyed or not.
    fn tail_wait(&self, m: usize) -> Duration {
        if self.links[m].modem == Modem::Data2G { DATA2G_TAIL } else { Duration::ZERO }
    }

    /// M2: a PTT change on modem `m`. A keydown of the modem that held the session, soon
    /// after it ended and not for anything of VarAC's, is its tail: the others stop listening
    /// until it has unkeyed and the guard time has passed.
    fn tail_ptt(&mut self, m: usize, on: bool, now: Instant, out: &mut Vec<Out>) {
        let ours = self.st.state != State::Idle || self.st.cq_out || self.bcast_until.is_some();
        let Some(t) = self.tail.as_mut().filter(|t| t.modem == m && now < t.cap()) else { return };
        let secs = now.duration_since(t.ended).as_secs_f64();
        let modem = self.links[m].name.clone();
        if on && !t.keyed && !ours {
            t.keyed = true;
            out.push(Out::Event(Event::SessionTail { modem, on: true, secs }));
            self.quiet_others(m, now, out);
        } else if !on && t.keyed {
            t.keyed = false;
            out.push(Out::Event(Event::SessionTail { modem, on: false, secs }));
            let at = now + self.relisten_guard;
            self.relisten_at = Some(self.relisten_at.map_or(at, |r| r.max(at)));
        }
    }

    fn send_listen(&mut self, m: usize, on: bool, now: Instant, out: &mut Vec<Out>) {
        self.links[m].send_own_command(now, if on { "LISTEN ON" } else { "LISTEN OFF" }, out);
        self.listen_sent[m] = Some(on);
        out.push(Out::Event(Event::ListenSet { modem: self.links[m].name.clone(), on }));
    }

    /// Phase 3: `LISTEN OFF` at once to every connected modem but `keep` that may be listening.
    fn quiet_others(&mut self, keep: usize, now: Instant, out: &mut Vec<Out>) {
        for m in 0..self.links.len() {
            if m != keep && self.links[m].modem_link && self.listen_sent[m] != Some(false) {
                self.send_listen(m, false, now, out);
            }
        }
    }

    /// Forget the guard time, broadcast pause and session tail that have passed. They are in
    /// `next_deadline`: one left in the past would make the station loop spin.
    fn expire_listen_timers(&mut self, now: Instant) {
        if self.tail.as_ref().is_some_and(|t| now >= t.cap()) {
            self.tail = None;
        }
        if let Some(t) = self.tail.as_mut().filter(|t| now >= t.wait_until) {
            t.wait_until = t.ended; // passed: from here only a keydown holds the others
        }
        if self.relisten_at.is_some_and(|t| now >= t) {
            self.relisten_at = None;
        }
        if self.bcast_until.is_some_and(|t| now >= t) {
            self.bcast_until = None;
            self.bcast_keyed = false;
        }
    }

    /// Phase 3: bring every modem's listening in line with `should_listen`. The session modem
    /// is left alone.
    fn reconcile_listen(&mut self, now: Instant, out: &mut Vec<Out>) {
        // M6: a CQ/beacon or broadcast mark the modem never ended doesn't keep the others off.
        if self.st.cq_out {
            if let Some(t) = self.cq_at.filter(|&t| now.duration_since(t) >= CQ_OUT_MAX) {
                self.st.cq_out = false;
                self.cq_at = None;
                let secs = now.duration_since(t).as_secs_f64();
                out.push(Out::Event(Event::CqOver { modem: self.lkr().name.clone(), secs, timed_out: true }));
            }
        }
        if !self.trimode() {
            // A change of TX modem can end trimode while these run.
            self.expire_listen_timers(now);
            return;
        }
        let in_use = self.st.state != State::Idle;
        if in_use {
            self.relisten_at = None;
            self.tail = None;
        } else if self.was_in_use {
            self.relisten_at = Some(now + self.relisten_guard);
            self.tail = self.last_session.map(|m| Tail {
                modem: m,
                ended: now,
                wait_until: now + self.tail_wait(m),
                keyed: self.links[m].ptt,
            });
        }
        self.was_in_use = in_use;
        self.expire_listen_timers(now);
        for m in 0..self.links.len() {
            if self.session == Some(m) {
                continue;
            }
            if !self.links[m].modem_link {
                self.listen_sent[m] = None;
                continue;
            }
            let want = self.should_listen(m)
                && (!self.waiting_to_listen(m, now) || self.listen_sent[m] == Some(true));
            if self.listen_sent[m] != Some(want) {
                self.send_listen(m, want, now, out);
            }
        }
    }

    /// The modem the session's traffic goes to: the session modem, or the TX modem when idle.
    fn act(&self) -> usize {
        self.session.unwrap_or(self.tx)
    }
    fn lk(&mut self) -> &mut Link {
        let a = self.act();
        &mut self.links[a]
    }
    fn lkr(&self) -> &Link {
        &self.links[self.act()]
    }

    pub fn modem_names(&self) -> Vec<String> {
        self.links.iter().map(|l| l.name.clone()).collect()
    }

    pub fn is_tx(&self, m: usize) -> bool {
        self.tx == m
    }

    /// Phase 1/2: make `name` the TX modem: at once when idle, otherwise when the session ends.
    pub fn set_tx_modem(&mut self, now: Instant, name: &str) -> Result<Vec<Out>, String> {
        let Some(m) = self.links.iter().position(|l| l.name.eq_ignore_ascii_case(name)) else {
            return Err(format!("no modem named {name:?}; modems: {}", self.modem_names().join(", ")));
        };
        let mut out = Vec::new();
        if self.st.state == State::Idle {
            self.pending_tx = None;
            self.switch_tx(now, m, &mut out);
            self.reconcile_listen(now, &mut out);
        } else if m != self.tx {
            self.pending_tx = Some(m);
            out.push(Out::Event(Event::TxModemPending { to: self.links[m].name.clone() }));
        } else {
            self.pending_tx = None;
        }
        Ok(out)
    }

    /// Nothing of VarAC's is up or on the air on any modem: another program may take the station.
    pub fn can_hold(&self, now: Instant) -> bool {
        self.st.state == State::Idle
            && !self.st.cq_out
            && self.refused_call.is_none()
            && self.bcast_until.is_none()
            && self.kiss_guard_until.is_none()
            && self.kiss_held.is_empty()
            && !self.st.kiss_sent_at.is_some_and(|t| now.duration_since(t) <= KISS_PENDING_WINDOW)
            && !self.links.iter().any(|l| l.ptt)
    }

    /// Another program takes the station (`can_hold` first), or gives it back. Its modem's link is
    /// closed before and opened again after, by the caller.
    pub fn hold(&mut self, now: Instant, on: bool) -> Vec<Out> {
        let mut out = Vec::new();
        if self.held == on {
            return out;
        }
        self.held = on;
        // Broadcasts VarAC wrote meanwhile go out after the guard time.
        self.kiss_guard_until = (!on && !self.kiss_held.is_empty()).then(|| now + self.relisten_guard);
        if !self.trimode() && self.links[self.tx].modem_link && self.app_listen_on() {
            let tx = self.tx;
            self.links[tx].send_own_command(now, if on { "LISTEN OFF" } else { "LISTEN ON" }, &mut out);
        }
        self.after(now, &mut out);
        out
    }

    fn switch_tx(&mut self, now: Instant, m: usize, out: &mut Vec<Out>) {
        if m == self.tx {
            return;
        }
        let old = std::mem::replace(&mut self.tx, m);
        out.push(Out::Event(Event::TxModemChanged {
            from: self.links[old].name.clone(),
            to: self.links[m].name.clone(),
        }));
        if self.trimode() {
            // Phase 3: `reconcile_listen` sets both.
            self.listen_sent[old] = None;
            self.listen_sent[m] = None;
            return;
        }
        // Only the TX modem listens: the old one stops, the new one takes VarAC's LISTEN.
        if self.links[old].modem_link {
            self.links[old].send_own_command(now, "LISTEN OFF", out);
        }
        if self.links[m].modem_link && !self.held {
            let listen = self.setup.iter().find(|(k, _)| k == "LISTEN").map(|(_, r)| text(r));
            if let Some(l) = listen {
                self.links[m].send_own_command(now, &l, out);
            }
        }
    }

    /// Phase 3, 3.3: VarAC's CQ, beacon or broadcast is going out on the TX modem: the others
    /// stop listening until it has unkeyed.
    fn pause_for_broadcast(&mut self, now: Instant, out: &mut Vec<Out>) {
        if self.trimode() && self.st.state == State::Idle {
            self.bcast_until = Some(now + BCAST_PAUSE);
            self.bcast_keyed = false;
            let tx = self.tx;
            self.quiet_others(tx, now, out);
        }
    }

    /// After each input: a TX change that waited for the session takes effect once idle.
    fn after(&mut self, now: Instant, out: &mut Vec<Out>) {
        if self.st.state == State::Idle {
            if let Some(m) = self.pending_tx.take() {
                self.switch_tx(now, m, out);
            }
        }
        let send = !self.track_kiss_wait(now) && !self.held && self.kiss_free_at().is_some_and(|t| now >= t);
        self.drop_old_kiss(now, out);
        if send {
            self.kiss_guard_until = None;
            if !self.kiss_held.is_empty() {
                // Before `reconcile_listen`, so the other modems don't start listening now.
                self.pause_for_broadcast(now, out);
            }
        }
        self.reconcile_listen(now, out);
        if send && !self.kiss_held.is_empty() {
            out.push(Out::Event(Event::HeldBroadcastsSent { frames: self.kiss_held.len() }));
            for (_, f) in std::mem::take(&mut self.kiss_held) {
                self.send_kiss(now, f, out);
            }
        }
    }

    /// K2: follow the sessions KISS frames wait for: one on another modem than the TX modem, or
    /// any that starts while frames are held. True if it has just ended (the guard time starts).
    fn track_kiss_wait(&mut self, now: Instant) -> bool {
        if self.st.state != State::Idle {
            self.kiss_wait_session = self.act() != self.tx || !self.kiss_held.is_empty();
            self.kiss_guard_until = None;
            return false;
        }
        let ended = std::mem::take(&mut self.kiss_wait_session);
        if ended {
            self.kiss_guard_until = Some(now + self.relisten_guard);
        }
        ended
    }

    /// K2: when KISS frames may go out again: after the guard time and the session's tail (M2).
    fn kiss_free_at(&self) -> Option<Instant> {
        let tail = self.tail.as_ref().map(|t| if t.keyed { t.cap() } else { t.wait_until });
        self.kiss_guard_until.map(|g| [self.relisten_at, tail].into_iter().flatten().fold(g, Instant::max))
    }

    /// K2: must a KISS frame wait now? A session on the TX modem itself doesn't hold it: the
    /// modem does its own waiting, except ARDOP.
    fn kiss_must_wait(&self) -> bool {
        if self.held {
            true
        } else if self.st.state == State::Idle {
            self.kiss_wait_session || self.kiss_guard_until.is_some()
        } else {
            self.act() != self.tx || self.links[self.tx].kiss_waits
        }
    }

    /// Modem `m` can't send a broadcast during a session of its own (ARDOP): hold them.
    pub fn hold_kiss_in_session(&mut self, m: usize) {
        self.links[m].kiss_waits = true;
    }

    fn drop_old_kiss(&mut self, now: Instant, out: &mut Vec<Out>) {
        while self.kiss_held.front().is_some_and(|(t, _)| now >= *t + KISS_HELD_FOR) {
            self.drop_held_kiss("it waited 10 minutes", out);
        }
    }

    /// Drop the oldest held frame.
    fn drop_held_kiss(&mut self, reason: &'static str, out: &mut Vec<Out>) {
        if let Some((_, f)) = self.kiss_held.pop_front() {
            out.push(Out::Event(Event::BroadcastDropped { bytes: f.data_len().unwrap_or(0), reason }));
        }
    }

    /// VarAC is gone: nothing it left waiting goes out without it.
    fn drop_all_held_kiss(&mut self, out: &mut Vec<Out>) {
        while !self.kiss_held.is_empty() {
            self.drop_held_kiss("VarAC's connection closed", out);
        }
    }

    /// The key a setup command is remembered under: a later one with the same key replaces it.
    fn setup_key(t: &str) -> String {
        let mut w = t.split_whitespace();
        let first = w.next().unwrap_or("").to_ascii_uppercase();
        match (first.as_str(), w.next()) {
            ("LISTEN", Some(x)) if x.eq_ignore_ascii_case("CQ") => "LISTEN CQ".into(),
            (b, _) if b.starts_with("BW") => "BW".into(),
            _ => first,
        }
    }

    /// 3.1: a setup command from VarAC goes to every connected modem. The active modem's reply
    /// reaches VarAC; the others' are swallowed. `LISTEN ON/OFF` only goes to the TX modem
    /// (phase 1: the others stay at LISTEN OFF). Remembered for modems that connect later.
    fn setup_line(&mut self, now: Instant, t: &str, raw: Vec<u8>, out: &mut Vec<Out>) {
        let key = Self::setup_key(t);
        match self.setup.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = raw.clone(),
            None => self.setup.push((key.clone(), raw.clone())),
        }
        let act = self.act();
        let trimode = self.trimode();
        if self.held && key == "LISTEN" {
            // Remembered; the modems get it when the station is VarAC's again.
            out.push(Out::ToApp(Port::Cmd, line("OK")));
            return;
        }
        for m in 0..self.links.len() {
            if m == act {
                out.push(Out::ToModem(m, Port::Cmd, raw.clone()));
                if trimode && key == "LISTEN" {
                    self.listen_sent[m] = Some(t.eq_ignore_ascii_case("LISTEN ON"));
                }
            } else if self.links[m].modem_link && key != "LISTEN" {
                self.links[m].send_own_command(now, t, out);
                // Mercury starts listening again after one of these (bench 2026-12-08: its
                // Mercury answered a call after VarAC's MYCALL/LISTEN CQ): repeat LISTEN OFF,
                // or with phase 3 whatever it should be (sent by `reconcile_listen`).
                if key == "MYCALL" || key == "LISTEN CQ" {
                    if trimode {
                        self.listen_sent[m] = None;
                    } else {
                        self.links[m].send_own_command(now, "LISTEN OFF", out);
                    }
                }
                // K3: CHAT ON turns Aether's listening on too: LISTEN OFF again if it was off.
                if t.eq_ignore_ascii_case("CHAT ON") {
                    if !trimode {
                        self.links[m].send_own_command(now, "LISTEN OFF", out);
                    } else if self.listen_sent[m] == Some(false) {
                        self.listen_sent[m] = None;
                    }
                }
            }
        }
        // With more than one modem VarAC can stay connected while its modem is down: answer for it.
        if (self.links.len() > 1 || self.held) && !self.links[act].modem_link {
            out.push(Out::ToApp(Port::Cmd, line("OK")));
        }
    }

    /// 3.4/3.5: `BUSY` and `PTT` combined over every modem: ON when the first goes on, OFF when
    /// the last goes off. With one modem the line passes as it came.
    fn relay_combined(&mut self, now: Instant, busy: bool, raw: Vec<u8>, out: &mut Vec<Out>) {
        let any = self.links.iter().any(|l| if busy { l.busy } else { l.ptt });
        let (word, last) = if busy { ("BUSY", &mut self.busy_out) } else { ("PTT", &mut self.ptt_out) };
        let changed = any != *last;
        *last = any;
        if !busy && changed {
            self.ptt_since = any.then_some(now);
        }
        if self.links.len() == 1 {
            out.push(Out::ToApp(Port::Cmd, raw));
        } else if changed {
            out.push(Out::ToApp(Port::Cmd, line(&format!("{word} {}", if any { "ON" } else { "OFF" }))));
        }
    }

    /// One modem's command connection closed or the modem is gone: its BUSY and PTT no longer count.
    fn drop_contributions(&mut self, now: Instant, out: &mut Vec<Out>) {
        if self.links.len() == 1 {
            return; // VarAC's connection goes too (F15)
        }
        for busy in [true, false] {
            let any = self.links.iter().any(|l| if busy { l.busy } else { l.ptt });
            let last = if busy { self.busy_out } else { self.ptt_out };
            if last && !any {
                let word = if busy { "BUSY OFF" } else { "PTT OFF" };
                self.relay_combined(now, busy, line(word), out);
            }
        }
    }

    fn in_session(&self) -> bool {
        matches!(self.st.state, State::Connected | State::Disconnecting)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn state(&self) -> State {
        self.st.state
    }

    /// Snapshot for the web UI.
    pub fn status(&self, now: Instant) -> CoreStatus {
        let listen_on = self.app_listen_on();
        let trimode = self.trimode();
        CoreStatus {
            state: self.st.state,
            sn: self.lkr().sn,
            bitrate: if self.fx.rewrite_bitrate { self.lkr().last_bitrate.clone() } else { self.lkr().bitrate_seen.clone() },
            ptt: self.lkr().ptt,
            queued: self.lkr().queued,
            link: self.st.link.clone(),
            mycall: self.st.mycall.clone(),
            disconnect_held: self.st.held_until.is_some(),
            data_framed: self.lkr().data.is_framed(),
            modem_silent: self.lkr().modem_silent,
            modem_rx_ago: self.lkr().last_modem_rx
                .filter(|_| self.lkr().modem_link)
                .map(|t| now.saturating_duration_since(t).as_secs_f64()),
            listen_mode: self.lkr().listen_mode.as_ref().map(|(i, n)| format!("{i} {n}")),
            listen_mode_target: self.lkr().mode_target()
                .map(|i| format!("{i} {}", modes::name(i).unwrap_or("?"))),
            cq: self.st.cq_out,
            modem: self.lkr().modem,
            queued_shown: self.lkr().buffer_shown.filter(|&b| b != self.lkr().queued),
            modems: self
                .links
                .iter()
                .enumerate()
                .map(|(i, l)| ModemStatus {
                    name: l.name.clone(),
                    modem: l.modem,
                    connected: l.modem_link,
                    version: l.version.clone(),
                    busy: l.busy,
                    ptt: l.ptt,
                    tx: i == self.tx,
                    session: self.session == Some(i),
                    silent: l.modem_silent,
                    pending_tx: self.pending_tx == Some(i),
                    listening: if trimode {
                        l.modem_link && self.listen_sent[i] == Some(true)
                    } else {
                        i == self.tx && l.modem_link && listen_on
                    },
                    sn: l.sn,
                    rx_ago: l.last_modem_rx
                        .filter(|_| l.modem_link)
                        .map(|t| now.saturating_duration_since(t).as_secs_f64()),
                    last_rx: None,
                })
                .collect(),
        }
    }

    /// Operator request: disconnect now. The first press sends DISCONNECT (or releases a held
    /// one); a press while already disconnecting closes the session locally, like the watchdog.
    pub fn force_disconnect(&mut self, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        match self.st.state {
            State::Idle => {}
            State::Disconnecting if self.st.held_until.is_none() => {
                out.push(Out::Event(Event::ForcedDisconnect { closed_locally: true }));
                self.close_locally(now, &mut out, true);
            }
            _ => {
                out.push(Out::Event(Event::ForcedDisconnect { closed_locally: false }));
                self.release_disconnect(now, "operator", &mut out);
                self.st.connect_deadline = None;
                self.set_state(State::Disconnecting, &mut out);
            }
        }
        self.track_kiss_wait(now);
        out
    }

    /// Close the session without waiting for Mercury, and tell VarAC it is over.
    fn close_locally(&mut self, now: Instant, out: &mut Vec<Out>, may_send_abort: bool) {
        if may_send_abort && (self.fx.watchdog_send_abort || self.st.app_gone) {
            self.lk().send_own_command(now, "ABORT", out);
        }
        if self.lk().queued > 0 {
            out.push(Out::Event(Event::DataLoss { queued: self.lk().queued }));
        }
        let held = self.act();
        self.end_session();
        self.set_state(State::Idle, out);
        self.st.suppress_disconnected_until = Some(now + SUPPRESS_WINDOW);
        out.push(Out::ToApp(Port::Cmd, line("DISCONNECTED")));
        self.links[held].start_mode_check(now);
    }

    /// VarAC's command connection was (re)opened: forget partial lines, and (X3) any session
    /// left over from the old connection. Otherwise its state lingers: with F5 on, a left-over
    /// "DISCONNECT sent" would make the mux answer VarAC's next DISCONNECT itself.
    pub fn app_cmd_reset(&mut self, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        self.st.app_line.clear();
        self.refused_call = None;
        self.st.app_gone = false;
        self.app_up = true;
        // A new VarAC connection sends its setup again.
        self.setup.clear();
        for l in &mut self.links {
            l.app_bcast = false; // F24
        }
        // A new VarAC hasn't sent a CQ or broadcast (the modem link may have stayed up).
        self.st.cq_out = false;
        self.st.kiss_sent_at = None;
        if self.st.state != State::Idle {
            out.push(Out::Event(Event::SessionReset { state: self.st.state }));
            let held = self.act();
            self.end_session();
            self.st.link = None;
            self.st.suppress_disconnected_until = None;
            self.set_state(State::Idle, &mut out);
            self.links[held].start_mode_check(now);
        }
        self.drop_all_held_kiss(&mut out);
        self.track_kiss_wait(now);
        out
    }

    /// VarAC's command connection closed while the modem stays connected. A session still up
    /// is ended, so it isn't left on the air with nobody behind it, and (F18) the modem stops
    /// answering calls. Whatever this sends VarAC goes nowhere.
    ///
    /// X9: a link that is up gets a DISCONNECT, as if VarAC had pressed Disconnect: the data
    /// already queued still goes out (F3) and the other station is told the link is over.
    /// ABORT only drops it here, and the other station's VARA waited 60 s for it (2026-12-05).
    /// A call not yet connected is aborted. If the modem never closes the link, the F5
    /// watchdog sends ABORT (whatever `watchdog_send_abort` says, as nobody else can).
    pub fn app_cmd_closed(&mut self, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        self.st.app_line.clear();
        self.refused_call = None;
        self.st.app_gone = true;
        let cmd = match self.st.state {
            State::Idle => None,
            State::Connected | State::Disconnecting => Some("DISCONNECT"),
            State::Calling | State::Answering => Some("ABORT"),
        };
        if let Some(cmd) = cmd {
            out.push(Out::Event(Event::AppGone { state: self.st.state, cmd }));
            out.extend(self.app_cmd(now, format!("{cmd}\r").as_bytes()));
        }
        // Phase 3: `reconcile_listen` (in `after`) turns every modem's listening off.
        if self.fx.listen_off_when_app_gone && !self.trimode() {
            let act = self.act();
            for m in 0..self.links.len() {
                // The active modem always (as before: its link state isn't tracked in replays
                // of old logs); the others only if connected.
                if m == act || self.links[m].modem_link {
                    self.links[m].send_own_command(now, "LISTEN OFF", &mut out);
                }
            }
        }
        self.app_up = false;
        self.setup.clear();
        self.drop_all_held_kiss(&mut out);
        self.after(now, &mut out);
        out
    }

    /// A modem's command connection was (re)opened. With no VarAC, (F18) it is told
    /// `LISTEN OFF`. With VarAC connected, its setup is sent again, so a modem restarting
    /// doesn't need VarAC to reconnect; a modem that isn't the TX modem is kept at LISTEN OFF.
    pub fn modem_cmd_opened(&mut self, m: usize, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        if m == self.act() {
            self.st.abort_reply_pending = false;
            self.st.cq_out = false;
            self.st.kiss_sent_at = None;
        }
        self.links[m].opened(now);
        let trimode = self.trimode();
        let listen_off = !trimode && (m != self.tx || !self.app_up || self.held);
        // F24: before VarAC's setup, so a BCAST MODE of VarAC's own would win.
        self.links[m].set_broadcast_mode(now, &mut out);
        if self.app_up && !self.setup.is_empty() {
            let lines: Vec<String> = self
                .setup
                .iter()
                // Phase 3: LISTEN comes from `reconcile_listen`, after the setup.
                .filter(|(k, _)| !(k == "LISTEN" && (m != self.tx || trimode || self.held)))
                .map(|(_, r)| text(r))
                .collect();
            for l in &lines {
                self.links[m].send_own_command(now, l, &mut out);
            }
            out.push(Out::Event(Event::SetupReplayed { modem: self.links[m].name.clone(), lines: lines.len() }));
        }
        if listen_off && (self.fx.listen_off_when_app_gone || self.app_up) {
            self.links[m].send_own_command(now, "LISTEN OFF", &mut out);
        }
        // Every modem, the TX modem too: the answer is for the status and configuration pages
        // and isn't passed to VarAC (unless VarAC asked as well).
        self.links[m].ask_version(now, &mut out);
        self.links[m].ask_refs(now, &mut out);
        if trimode {
            self.listen_sent[m] = None;
            self.reconcile_listen(now, &mut out);
        }
        out
    }

    /// A modem's command connection closed. If it held the session, VarAC is told it is over.
    pub fn modem_cmd_closed(&mut self, m: usize, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        self.links[m].closed();
        if self.links.len() > 1 && self.session == Some(m) && self.st.state != State::Idle {
            out.push(Out::Event(Event::SessionModemLost { modem: self.links[m].name.clone() }));
            self.close_locally(now, &mut out, false);
        }
        self.drop_contributions(now, &mut out);
        self.after(now, &mut out);
        out
    }


    pub fn next_deadline(&self) -> Option<Instant> {
        let ptt = self.ptt_since.map(|t| t + PTT_LIMIT);
        [
            self.st.held_until,
            self.st.settle_until,
            self.st.watchdog,
            self.st.connect_deadline,
            self.st.abort_deadline,
            self.st.abort_as_disconnect,
            self.dead_link_at(),
            ptt,
            self.relisten_at,
            self.bcast_until,
            self.refused_call,
            self.kiss_free_at(),
            self.kiss_held.front().map(|(t, _)| *t + KISS_HELD_FOR),
            self.tail.as_ref().map(|t| if !t.keyed && t.wait_until > t.ended { t.wait_until } else { t.cap() }),
        ]
            .into_iter()
            .chain(self.links.iter().map(|l| l.next_deadline()))
            .flatten()
            .min()
    }

    fn set_state(&mut self, to: State, out: &mut Vec<Out>) {
        // Phase 1: a session is always on the TX modem; it ends when the station is idle.
        if to == State::Idle && self.session.is_some() {
            self.last_session = self.session;
        }
        self.session = if to == State::Idle { None } else { Some(self.session.unwrap_or(self.tx)) };
        if self.st.state != to {
            out.push(Out::Event(Event::State { from: self.st.state, to }));
            self.st.state = to;
        }
    }


    fn start_watchdog(&mut self, now: Instant) {
        self.st.watchdog = secs(self.fx.disconnect_watchdog_secs).map(|d| now + d);
    }

    /// X4: the modem is still sending queued data after a DISCONNECT, so give it the full
    /// watchdog time again (VARA took 235-302 s to drain 2 kB in baseline D3).
    fn watchdog_progress(&mut self, now: Instant) {
        if self.st.watchdog.is_some() && self.st.state == State::Disconnecting {
            self.start_watchdog(now);
        }
    }

    /// X8: the held data is moving (BUFFER fell, or VarAC wrote more), so the F3 hold time
    /// counts again from now. A 2 kB message took 235-302 s on VARA (baseline D3).
    fn hold_progress(&mut self, now: Instant) {
        if let (Some(_), Some(hold)) = (self.st.held_until, secs(self.fx.hold_disconnect_secs)) {
            self.st.held_until = Some(now + hold);
        }
    }

    fn release_disconnect(&mut self, now: Instant, reason: &'static str, out: &mut Vec<Out>) {
        self.st.held_until = None;
        self.st.settle_until = None;
        out.push(Out::Event(Event::DisconnectReleased { reason }));
        // VarAC already got its OK when the DISCONNECT was held.
        self.lk().send_own_command(now, "DISCONNECT", out);
        self.st.disconnect_sent = true;
        self.start_watchdog(now);
    }

    /// After an ABORT went to the modem (VarAC's, or F19's): the session is closing; F5 watches
    /// for the modem's answer.
    fn abort_sent(&mut self, now: Instant, out: &mut Vec<Out>) {
        if self.st.state != State::Idle {
            self.st.disconnect_sent = true;
            self.st.connect_deadline = None;
            self.start_watchdog(now);
            self.set_state(State::Disconnecting, out);
            if let Some(d) = secs(self.fx.abort_fallback_secs) {
                self.st.abort_reply_pending = true;
                self.st.abort_deadline = Some(now + d);
            }
        }
    }

    /// F20: when a Data2G link counts as dead if nothing more is heard: while connected and no
    /// DISCONNECT has gone out yet (none sent, or F3 still holding one).
    fn dead_link_at(&self) -> Option<Instant> {
        let watching = matches!(self.st.state, State::Connected | State::Disconnecting)
            && !self.st.disconnect_sent
            && self.lkr().modem == Modem::Data2G;
        let d = secs(self.fx.dead_link_secs)?;
        self.st.heard_at.filter(|_| watching).map(|t| t + d)
    }

    fn end_session(&mut self) {
        self.st.connected_at = None;
        self.st.disconnect_sent = false;
        self.st.held_until = None;
        self.st.settle_until = None;
        self.st.unreported = false;
        self.st.watchdog = None;
        self.st.connect_deadline = None;
        self.st.abort_reply_pending = false;
        self.st.abort_deadline = None;
        self.st.abort_as_disconnect = None;
        self.st.heard_at = None;
        self.lk().end_session();
    }

    // ------------------------------------------------------------------ command port

    pub fn app_cmd(&mut self, now: Instant, bytes: &[u8]) -> Vec<Out> {
        let mut out = Vec::new();
        self.st.app_line.extend_from_slice(bytes);
        while let Some(pos) = self.st.app_line.iter().position(|&c| c == b'\r') {
            let raw: Vec<u8> = self.st.app_line.drain(..=pos).collect();
            self.handle_app_line(now, raw, &mut out);
        }
        self.after(now, &mut out);
        out
    }

    fn handle_app_line(&mut self, now: Instant, raw: Vec<u8>, out: &mut Vec<Out>) {
        let t = text(&raw);
        let word = t.split_whitespace().next().unwrap_or("");
        for l in &mut self.links {
            l.app_command_seen(now, word);
        }
        match word {
            "CONNECT" if self.held || !self.lkr().modem_link => {
                // Nothing would place this call or ever answer it: end it here, so VarAC isn't
                // left calling. The other modems keep listening.
                out.push(Out::Event(if self.held {
                    Event::HeldNotSent { what: "call" }
                } else {
                    Event::CallNotSent { modem: self.lkr().name.clone() }
                }));
                out.push(Out::ToApp(Port::Cmd, line("OK")));
                self.end_session();
                self.set_state(State::Idle, out);
                self.refused_call = Some(now + REFUSED_CALL_DELAY);
            }
            "DISCONNECT" | "ABORT" if self.held || self.refused_call.is_some() || !self.lkr().modem_link => {
                // No modem to answer it. VarAC may think a call is still going out (it did after
                // a call made while it had no connection to the mux itself): tell it there is none.
                self.refused_call = None;
                out.push(Out::ToApp(Port::Cmd, line("OK")));
                self.end_session();
                self.set_state(State::Idle, out);
                out.push(Out::ToApp(Port::Cmd, line("DISCONNECTED")));
            }
            "CONNECT" => {
                self.refused_call = None;
                self.end_session();
                self.st.suppress_disconnected_until = None;
                if self.fx.clean_tx_buffer {
                    self.lk().send_own_command(now, "CLEANTXBUFFER", out);
                }
                if self.trimode() {
                    // 3.3: the other modems stop listening before the TX modem calls.
                    let act = self.act();
                    self.quiet_others(act, now, out);
                }
                out.push(Out::ToModem(self.act(), Port::Cmd, raw));
                self.st.connect_deadline = secs(self.fx.connect_timeout_secs).map(|d| now + d);
                self.set_state(State::Calling, out);
            }
            "DISCONNECT" => {
                let active = matches!(
                    self.st.state,
                    State::Calling | State::Answering | State::Connected | State::Disconnecting
                );
                if self.fx.dedupe_disconnect && (self.st.disconnect_sent || self.st.held_until.is_some()) {
                    out.push(Out::Event(Event::DuplicateDisconnect));
                    out.push(Out::ToApp(Port::Cmd, line("OK")));
                    return;
                }
                // F3/X8: hold while the modem has data queued, or hasn't yet reported VarAC's
                // last write. Every modem, so Mercury drains like VARA does on its own.
                let hold = secs(self.fx.hold_disconnect_secs);
                let pending = self.lk().queued > 0 || self.st.unreported;
                if let (Some(hold), State::Connected, true) = (hold, self.st.state, pending) {
                    out.push(Out::Event(Event::DisconnectHeld { queued: self.lk().queued }));
                    out.push(Out::ToApp(Port::Cmd, line("OK")));
                    self.st.held_until = Some(now + hold);
                    self.st.settle_until = (self.lk().queued == 0).then(|| now + UNREPORTED_WAIT);
                    self.set_state(State::Disconnecting, out);
                    return;
                }
                out.push(Out::ToModem(self.act(), Port::Cmd, raw));
                if active {
                    self.st.disconnect_sent = true;
                    self.st.connect_deadline = None;
                    self.start_watchdog(now);
                    self.set_state(State::Disconnecting, out);
                }
            }
            "ABORT" => {
                self.st.held_until = None;
                self.st.settle_until = None;
                // F19: a link is up on Data2G and no DISCONNECT has gone out yet (none sent, or
                // F3 still holds it): send DISCONNECT, which Data2G tells the other station.
                // A second ABORT, or one after the DISCONNECT went out, passes as it is.
                let linked = matches!(self.st.state, State::Connected | State::Disconnecting);
                if let (true, false, true, Some(d)) = (
                    linked,
                    self.st.disconnect_sent,
                    self.lkr().modem == Modem::Data2G,
                    secs(self.fx.abort_as_disconnect_secs),
                ) {
                    out.push(Out::Event(Event::AbortAsDisconnect { modem: self.lkr().name.clone() }));
                    out.push(Out::ToApp(Port::Cmd, line("OK")));
                    self.lk().send_own_command(now, "DISCONNECT", out);
                    self.st.disconnect_sent = true;
                    self.st.abort_as_disconnect = Some(now + d);
                    self.st.abort_by = "F19";
                    self.start_watchdog(now);
                    self.set_state(State::Disconnecting, out);
                    return;
                }
                self.st.abort_as_disconnect = None;
                out.push(Out::ToModem(self.act(), Port::Cmd, raw));
                self.abort_sent(now, out);
            }
            "MYCALL" => {
                self.st.mycall = t.split_whitespace().nth(1).map(str::to_string);
                self.setup_line(now, &t, raw, out);
            }
            "CQFRAME" if self.held => {
                out.push(Out::Event(Event::HeldNotSent { what: "CQ or beacon" }));
                out.push(Out::ToApp(Port::Cmd, line("OK")));
                out.push(Out::ToApp(Port::Cmd, line("CANCELPENDING")));
            }
            "CQFRAME" => {
                self.st.cq_out = true;
                self.cq_at = Some(now);
                self.pause_for_broadcast(now, out);
                out.push(Out::ToModem(self.act(), Port::Cmd, raw));
            }
            "CLEANTXBUFFER" => {
                self.lk().app_cleantxbuffer();
                out.push(Out::ToModem(self.act(), Port::Cmd, raw));
            }
            // 3.1: VERSION goes to the TX modem only; VarAC names it in its <VER> reply.
            "VERSION" => {
                self.lk().app_version_queries += 1;
                out.push(Out::ToModem(self.act(), Port::Cmd, raw));
            }
            _ => self.setup_line(now, &t, raw, out),
        }
    }

    pub fn modem_cmd(&mut self, m: usize, now: Instant, bytes: &[u8]) -> Vec<Out> {
        let mut out = Vec::new();
        let mut lines = self.links[m].feed_cmd(now, bytes, &mut out);
        if self.links[m].fx.data2g_snr && self.links[m].modem == Modem::Data2G {
            ref_first(&mut lines);
        }
        for raw in lines {
            // A call coming in: VarAC's own call that wasn't sent ends first.
            if self.refused_call.is_some() && matches!(text(&raw).split_whitespace().next(), Some("PENDING" | "CONNECTED")) {
                self.end_refused_call(&mut out);
            }
            self.handle_modem_line(m, now, raw, &mut out);
        }
        self.after(now, &mut out);
        out
    }

    fn end_refused_call(&mut self, out: &mut Vec<Out>) {
        if self.refused_call.take().is_some() {
            out.push(Out::ToApp(Port::Cmd, line("DISCONNECTED")));
        }
    }

    fn handle_modem_line(&mut self, m: usize, now: Instant, raw: Vec<u8>, out: &mut Vec<Out>) {
        // A modem that heard a call just before its LISTEN OFF: refused below, not VarAC's.
        if self.held && text(&raw) == "PENDING" {
            self.other_modem_line(m, now, raw, out);
            return;
        }
        if m != self.act() {
            // Phase 3, 3.3: a call on a listening modem while idle: it takes the session.
            let call = text(&raw) == "PENDING";
            if call
                && self.trimode()
                && self.st.state == State::Idle
                && !self.st.cq_out
                && self.listen_sent[m] == Some(true)
            {
                self.session = Some(m);
                out.push(Out::Event(Event::CallTaken { modem: self.links[m].name.clone(), tx: false }));
                self.quiet_others(m, now, out);
                // The caller's SN came just before, while this modem wasn't the active one.
                if let Some(sn) = self.links[m].sn {
                    out.push(Out::ToApp(Port::Cmd, line(&format!("SN {sn:.1}"))));
                    self.links[m].ref_sn_sent = true; // F23: not again before the PENDING
                }
            } else {
                self.other_modem_line(m, now, raw, out);
                return;
            }
        }
        let idle = self.st.state == State::Idle;
        let in_session = self.in_session();
        let Some(t) = self.lk().pre_line(now, &raw, in_session, idle, out) else { return };
        if t == "PTT ON" && self.lk().queued > 0 {
            self.watchdog_progress(now);
        }
        if let Some(on) = t.strip_prefix("PTT ").map(|v| v == "ON") {
            self.lk().ptt = on;
            // K1: a modem may send one broadcast in several keydowns (Aether from beta.21: 25 s
            // each). Another one within the guard time is more of it: the others stay paused.
            if on {
                let more = self.bcast_reopen_until.take().is_some_and(|t| now < t);
                if more && self.st.state == State::Idle && self.trimode() && m == self.tx {
                    self.bcast_until = Some(now + BCAST_PAUSE);
                    self.quiet_others(m, now, out);
                }
            }
            self.tail_ptt(m, on, now, out);
            // M6: Data2G sends VarAC's CQ/beacon with PTT ON/OFF only, no PENDING/CANCELPENDING:
            // its PTT OFF is the end of it.
            if !on && self.st.cq_out && self.st.state == State::Idle && self.lk().modem == Modem::Data2G {
                self.st.cq_out = false;
                let secs = self.cq_at.take().map_or(0.0, |t| now.duration_since(t).as_secs_f64());
                out.push(Out::Event(Event::CqOver { modem: self.lk().name.clone(), secs, timed_out: false }));
                if self.trimode() {
                    let at = now + self.relisten_guard;
                    self.relisten_at = Some(self.relisten_at.map_or(at, |r| r.max(at)));
                }
            }
            if self.bcast_until.is_some() {
                if on {
                    self.bcast_keyed = true;
                    // K1: the longest pause counts from the last keydown.
                    self.bcast_until = Some(now + BCAST_PAUSE);
                } else if self.bcast_keyed {
                    // Phase 3: our broadcast is off the air; listen again after the guard time.
                    self.bcast_until = None;
                    self.bcast_keyed = false;
                    self.relisten_at = Some(now + self.relisten_guard);
                    self.bcast_reopen_until = self.relisten_at;
                }
            }
            self.relay_combined(now, false, raw, out);
            return;
        }
        if let Some(on) = t.strip_prefix("BUSY ").map(|v| v == "ON") {
            self.lk().busy = on;
            if on && self.st.heard_at.is_some() {
                self.st.heard_at = Some(now);
            }
            self.relay_combined(now, true, raw, out);
            return;
        }

        // F5: Mercury's answer to VarAC's ABORT.
        if self.st.abort_reply_pending && (t == "OK" || t == "WRONG") {
            self.st.abort_reply_pending = false;
            if t == "WRONG" {
                out.push(Out::ToApp(Port::Cmd, line("OK")));
                out.push(Out::Event(Event::AbortFallback { reason: "Mercury answered WRONG" }));
                self.close_locally(now, out, false);
                return;
            }
        }

        let mut words = t.split_whitespace();
        let word = words.next().unwrap_or("");
        // F23: VARA gives an `SN` just before these; Data2G's comes from its last REF line.
        if matches!(word, "CQFRAME" | "PENDING" | "CONNECTED") {
            self.lk().sn_before(now, out);
        }
        match word {
            "CONNECTED" => {
                self.end_session();
                self.st.connected_at = Some(now);
                self.st.heard_at = Some(now);
                self.st.link = Some(t["CONNECTED".len()..].trim().to_string());
                self.lk().connected();
                self.set_state(State::Connected, out);
                if self.fx.send_unencrypted_link {
                    out.push(Out::ToApp(Port::Cmd, line("UNENCRYPTED LINK")));
                }
                out.push(Out::ToApp(Port::Cmd, raw));
            }
            "DISCONNECTED" => {
                if let Some(until) = self.st.suppress_disconnected_until.take() {
                    if now <= until {
                        out.push(Out::Event(Event::ReplySwallowed(t)));
                        return;
                    }
                }
                if self.lk().queued > 0 && matches!(self.st.state, State::Connected | State::Disconnecting) {
                    out.push(Out::Event(Event::DataLoss { queued: self.lk().queued }));
                } else if let (false, true, Some((at, queued, false))) =
                    (self.st.disconnect_sent, self.in_session(), self.lk().last_drain)
                {
                    let gap = now.duration_since(at);
                    if gap <= DRAIN_CLOSE_WINDOW {
                        out.push(Out::Event(Event::DrainThenClosed { queued, secs: gap.as_secs_f64() }));
                    }
                }
                // The modem that held the session (with phase 3 not always the TX modem).
                let held = self.act();
                self.end_session();
                self.set_state(State::Idle, out);
                self.st.link = None;
                if self.fx.clean_tx_buffer {
                    self.links[held].send_own_command(now, "CLEANTXBUFFER", out);
                }
                out.push(Out::ToApp(Port::Cmd, raw));
                self.links[held].start_mode_check(now);
            }
            "BUFFER" => {
                let n: u64 = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
                let prev = std::mem::replace(&mut self.lk().queued, n);
                if n < prev {
                    self.watchdog_progress(now);
                }
                if n > 0 {
                    let fresh = self.st.connected_at.is_some_and(|t| now.duration_since(t) <= LEAK_WINDOW);
                    if (self.st.state == State::Connected && fresh && self.lk().app_bytes == 0)
                        || self.st.state == State::Idle
                    {
                        out.push(Out::Event(Event::LeakedBuffer { queued: n }));
                    }
                }
                let in_session = self.in_session();
                self.lk().buffer(now, n, prev, raw, in_session, out);
                if n == 0 {
                    self.st.unreported = false;
                }
                // X8: don't send the held DISCONNECT the moment the queue empties: VarAC writes
                // its next piece only after this BUFFER 0. Wait a little for it.
                if self.st.held_until.is_some() {
                    self.st.settle_until = (n == 0).then(|| now + SETTLE_AFTER_DRAIN);
                    if n < prev {
                        self.hold_progress(now);
                    }
                }
            }
            "PENDING" => {
                // The modem also says PENDING while VarAC's own CQ or beacon goes out, and (VARA,
                // X2) while it sends VarAC's KISS broadcast.
                let own = self.act() == self.tx && self.st.kiss_sent_at.take().is_some_and(|t| now.duration_since(t) <= KISS_PENDING_WINDOW);
                if own {
                    self.st.cq_out = true;
                    self.cq_at = Some(now);
                }
                if self.st.state == State::Idle && !self.st.cq_out {
                    self.set_state(State::Answering, out);
                    if self.trimode() && self.act() == self.tx {
                        out.push(Out::Event(Event::CallTaken { modem: self.lkr().name.clone(), tx: true }));
                        let act = self.act();
                        self.quiet_others(act, now, out);
                    }
                }
                out.push(Out::ToApp(Port::Cmd, raw));
            }
            "CANCELPENDING" => {
                if self.st.cq_out {
                    self.st.cq_out = false;
                } else if self.st.state == State::Answering {
                    self.set_state(State::Idle, out);
                }
                out.push(Out::ToApp(Port::Cmd, raw));
            }
            _ => self.lk().other_line(now, t, raw, out),
        }
    }

    /// A line from a modem that isn't the active one: its BUSY and PTT count (3.4, 3.5); the
    /// rest only goes to the log. Phase 1 keeps it at LISTEN OFF, so a call there is a fault.
    fn other_modem_line(&mut self, m: usize, now: Instant, raw: Vec<u8>, out: &mut Vec<Out>) {
        let Some(t) = self.links[m].pre_line(now, &raw, false, true, out) else { return };
        if let Some(on) = t.strip_prefix("PTT ").map(|v| v == "ON") {
            if on && self.links.iter().enumerate().any(|(i, l)| i != m && l.ptt) {
                out.push(Out::Event(Event::SecondModemKeyed { modem: self.links[m].name.clone() }));
                self.links[m].send_own_command(now, "ABORT", out);
            }
            self.links[m].ptt = on;
            self.tail_ptt(m, on, now, out);
            self.relay_combined(now, false, raw, out);
        } else if let Some(on) = t.strip_prefix("BUSY ").map(|v| v == "ON") {
            self.links[m].busy = on;
            self.relay_combined(now, true, raw, out);
        } else if self.trimode() && t.starts_with("CQFRAME ") {
            // 3.2: CQs and beacons heard in any mode reach VarAC (F23: with Data2G's SN).
            self.links[m].sn_before(now, out);
            out.push(Out::ToApp(Port::Cmd, raw));
        } else if t == "PENDING" {
            // VarAC can't see this call, so don't let the modem answer it: ABORT, then LISTEN OFF.
            out.push(Out::Event(Event::CallOnOtherModem { modem: self.links[m].name.clone() }));
            self.links[m].send_own_command(now, "ABORT", out);
            self.links[m].send_own_command(now, "LISTEN OFF", out);
        } else {
            self.links[m].inactive_line(now, &t, out);
        }
    }

    // ------------------------------------------------------------------ data port

    pub fn app_data(&mut self, now: Instant, bytes: &[u8]) -> Vec<Out> {
        let link_up = self.st.state == State::Connected
            || (self.st.state == State::Disconnecting && self.st.held_until.is_some());
        if self.fx.drop_idle_data && !link_up {
            return vec![Out::Event(Event::IdleDataDropped { bytes: bytes.len(), state: self.st.state })];
        }
        self.lk().count_app_data(now, bytes.len() as u64);
        self.lk().note_text(bytes);
        if self.in_session() {
            self.st.unreported = true;
        }
        // X8: VarAC is still writing its message: keep holding the DISCONNECT.
        if self.st.held_until.is_some() {
            self.hold_progress(now);
            self.st.settle_until = (self.lk().queued == 0).then(|| now + UNREPORTED_WAIT);
        }
        vec![Out::ToModem(self.act(), Port::Data, bytes.to_vec())]
    }

    /// Data from a modem: only the active one's reaches VarAC (3.2).
    pub fn modem_data(&mut self, m: usize, now: Instant, bytes: &[u8]) -> Vec<Out> {
        if m != self.act() {
            return Vec::new();
        }
        if self.st.heard_at.is_some() {
            self.st.heard_at = Some(now);
        }
        self.lk().modem_data(now, bytes)
    }

    // ------------------------------------------------------------------ KISS port (whole frames)

    pub fn app_kiss(&mut self, now: Instant, bytes: &[u8]) -> Vec<Out> {
        let mut out = Vec::new();
        for f in self.kiss_in.feed(bytes) {
            // K2: never key the TX modem over another modem's session. Settings don't key.
            if let Some(len) = f.data_len().filter(|_| self.kiss_must_wait()) {
                if self.kiss_held.len() >= KISS_HELD_MAX {
                    self.drop_held_kiss("too many are waiting", &mut out);
                }
                self.kiss_held.push_back((now, f));
                out.push(Out::Event(Event::BroadcastHeld { bytes: len, waiting: self.kiss_held.len() }));
                continue;
            }
            // K4: only what goes on the air pauses the other modems.
            if f.data_len().is_some() && self.st.state == State::Idle {
                self.pause_for_broadcast(now, &mut out);
            }
            self.send_kiss(now, f, &mut out);
        }
        out
    }

    /// 3.1: KISS frames go to the TX modem.
    fn send_kiss(&mut self, now: Instant, f: KissFrame, out: &mut Vec<Out>) {
        let tx = self.tx;
        if let Some(len) = f.data_len() {
            out.push(Out::Event(Event::Broadcast { bytes: len }));
            self.st.kiss_sent_at = Some(now);
            self.links[tx].check_broadcast(len, out);
        }
        out.push(Out::ToModem(tx, Port::Kiss, f.raw));
    }

    /// VarAC's KISS connection was (re)opened: forget a frame the old one left unfinished.
    pub fn app_kiss_opened(&mut self) {
        self.kiss_in = KissSplitter::default();
    }

    /// KISS frames from a modem: phase 1 passes the TX modem's only; phase 3 every modem's,
    /// a frame heard by two modems within 2 s passed once.
    pub fn modem_kiss(&mut self, m: usize, now: Instant, bytes: &[u8]) -> Vec<Out> {
        if !self.trimode() {
            if m != self.tx {
                return Vec::new();
            }
            let mut out = Vec::new();
            self.links[m].sn_before(now, &mut out); // F23
            out.push(Out::ToApp(Port::Kiss, bytes.to_vec()));
            return out;
        }
        self.kiss_recent.retain(|(t, _)| now.saturating_duration_since(*t) <= KISS_DEDUPE);
        if self.kiss_recent.iter().any(|(_, b)| b == bytes) {
            return vec![Out::Event(Event::ReplySwallowed(format!(
                "KISS frame from {} already passed on ({} bytes)",
                self.links[m].name,
                bytes.len()
            )))];
        }
        self.kiss_recent.push((now, bytes.to_vec()));
        let mut out = Vec::new();
        self.links[m].sn_before(now, &mut out); // F23
        out.push(Out::ToApp(Port::Kiss, bytes.to_vec()));
        out
    }

    // ------------------------------------------------------------------ timers

    pub fn tick(&mut self, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        for l in &mut self.links {
            l.tick_early(now, &mut out);
        }

        if self.refused_call.is_some_and(|t| t <= now) {
            self.end_refused_call(&mut out);
        }

        if self.st.settle_until.is_some_and(|t| t <= now) && self.st.held_until.is_some() {
            let reason = if self.lk().queued == 0 && !self.st.unreported {
                "buffer empty"
            } else {
                "no BUFFER report from the modem"
            };
            self.release_disconnect(now, reason, &mut out);
        }
        if self.st.held_until.is_some_and(|t| t <= now) {
            self.release_disconnect(now, "hold time ran out", &mut out);
        }

        if self.st.connect_deadline.is_some_and(|t| t <= now) {
            self.st.connect_deadline = None;
            if self.st.state == State::Calling {
                out.push(Out::Event(Event::ConnectTimeout));
                self.lk().send_own_command(now, "DISCONNECT", &mut out);
                self.st.disconnect_sent = true;
                self.start_watchdog(now);
                self.set_state(State::Disconnecting, &mut out);
            }
        }

        if let Some(at) = self.dead_link_at().filter(|&t| t <= now) {
            let quiet = self.st.heard_at.map_or(0, |h| at.duration_since(h).as_secs());
            out.push(Out::Event(Event::DeadLink { secs: quiet }));
            self.st.held_until = None;
            self.st.settle_until = None;
            self.lk().send_own_command(now, "DISCONNECT", &mut out);
            self.st.disconnect_sent = true;
            // Data2G may try to send its disconnect frame for a long time (D8: 77 s): ABORT
            // after F19's time (15 s if F19 is off), which closes it at once.
            let wait = secs(self.fx.abort_as_disconnect_secs).unwrap_or(Duration::from_secs(15));
            self.st.abort_as_disconnect = Some(now + wait);
            self.st.abort_by = "F20";
            self.start_watchdog(now);
            self.set_state(State::Disconnecting, &mut out);
        }

        if self.st.abort_as_disconnect.is_some_and(|t| t <= now) {
            self.st.abort_as_disconnect = None;
            if self.st.state != State::Idle {
                out.push(Out::Event(Event::AbortAfterDisconnect { fix: self.st.abort_by }));
                self.lk().send_own_command(now, "ABORT", &mut out);
                self.abort_sent(now, &mut out);
            }
        }

        if self.st.abort_deadline.is_some_and(|t| t <= now) {
            self.st.abort_deadline = None;
            self.st.abort_reply_pending = false;
            if self.st.state != State::Idle {
                out.push(Out::Event(Event::AbortFallback { reason: "no DISCONNECTED after ABORT" }));
                self.close_locally(now, &mut out, false);
            }
        }

        if self.st.watchdog.is_some_and(|t| t <= now) {
            self.st.watchdog = None;
            if self.st.state == State::Disconnecting {
                out.push(Out::Event(Event::WatchdogFired));
                self.close_locally(now, &mut out, true);
            }
        }

        // 3.5: a modem that crashed while keyed mustn't leave the radio keyed.
        if self.ptt_since.is_some_and(|t| t + PTT_LIMIT <= now) {
            let secs = self.ptt_since.map_or(0, |t| now.duration_since(t).as_secs());
            self.ptt_since = None;
            self.ptt_out = false;
            for l in &mut self.links {
                l.ptt = false;
            }
            out.push(Out::Event(Event::PttStuck { secs }));
            out.push(Out::ToApp(Port::Cmd, line("PTT OFF")));
        }

        let act = self.act();
        let idle = self.st.state == State::Idle;
        for (i, l) in self.links.iter_mut().enumerate() {
            // F14 may set a Mercury's listen mode whenever it holds no session.
            l.tick_late(now, idle || i != act, &mut out);
        }
        self.after(now, &mut out);
        out
    }
}

// ====================================================================== tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::VersionReply;

    struct Bench {
        core: Core,
        t0: Instant,
    }

    impl Bench {
        fn new() -> Self {
            Self::with(Fixups::default())
        }
        fn with(fx: Fixups) -> Self {
            let mut core = Core::new(fx);
            // The modem is there, without the lines the mux sends when it connects.
            core.links[0].modem_link = true;
            Self { core, t0: Instant::now() }
        }
        fn at(&self, s: f64) -> Instant {
            self.t0 + Duration::from_secs_f64(s)
        }
        fn app(&mut self, s: f64, cmd: &str) -> Vec<Out> {
            let t = self.at(s);
            self.core.app_cmd(t, format!("{cmd}\r").as_bytes())
        }
        fn mdm(&mut self, s: f64, lines: &[&str]) -> Vec<Out> {
            let t = self.at(s);
            let bytes: String = lines.iter().map(|l| format!("{l}\r")).collect();
            self.core.modem_cmd(0, t, bytes.as_bytes())
        }
        fn tick(&mut self, s: f64) -> Vec<Out> {
            let t = self.at(s);
            self.core.tick(t)
        }
        /// VarAC is connected and the modem's command connection opens (the old flow).
        fn open_modem(&mut self, s: f64) -> Vec<Out> {
            let t = self.at(s);
            self.core.app_cmd_reset(t);
            self.core.modem_cmd_opened(0, t)
        }
        fn connect(&mut self) {
            self.app(0.0, "CONNECT N0CALL N1CALL");
            self.mdm(1.0, &["OK"]);
            self.mdm(9.0, &["SN 4.4", "CONNECTED N0CALL N1CALL 500"]);
            assert_eq!(self.core.state(), State::Connected);
        }
    }

    fn to_app(out: &[Out]) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Out::ToApp(Port::Cmd, b) => Some(text(b)),
                _ => None,
            })
            .collect()
    }
    fn to_modem(out: &[Out]) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Out::ToModem(_, Port::Cmd, b) => Some(text(b)),
                _ => None,
            })
            .collect()
    }
    fn has(out: &[Out], f: impl Fn(&Event) -> bool) -> bool {
        out.iter().any(|o| matches!(o, Out::Event(e) | Out::ModemEvent(_, e) if f(e)))
    }

    #[test]
    fn f1_cmd_keepalive_removed() {
        let mut b = Bench::new();
        let out = b.core.modem_cmd(0, b.at(0.0), &[0]);
        assert!(to_app(&out).is_empty());
        let out = b.core.modem_cmd(0, b.at(1.0), b"PTT \x00ON\r");
        assert_eq!(to_app(&out), ["PTT ON"]);
    }

    /// Winlink Express has the only modem: VarAC gets an answer to everything, nothing goes out,
    /// and its settings and LISTEN come back afterwards.
    #[test]
    fn held_station_with_one_modem() {
        let mut b = Bench::new();
        b.open_modem(0.0);
        b.app(0.1, "MYCALL N0CALL");
        b.app(0.2, "LISTEN ON");
        assert!(b.core.can_hold(b.at(1.0)));
        let t = b.at(1.0);
        b.core.modem_cmd_closed(0, t);
        assert!(to_modem(&b.core.hold(t, true)).is_empty(), "its link is closed");
        assert_eq!(to_app(&b.app(2.0, "BW500")), ["OK"]);
        assert_eq!(to_app(&b.app(2.1, "LISTEN ON")), ["OK"]);
        assert_eq!(to_app(&b.app(3.0, "CONNECT N0CALL N1CALL")), ["OK"]);
        assert_eq!(to_app(&b.tick(5.1)), ["DISCONNECTED"]);
        let out = b.app(6.0, "CQFRAME N0CALL 500");
        assert_eq!(to_app(&out), ["OK", "CANCELPENDING"]);
        assert!(to_modem(&out).is_empty() && has(&out, |e| matches!(e, Event::HeldNotSent { .. })));
        let t = b.at(10.0);
        let mut out = b.core.modem_cmd_opened(0, t);
        assert!(!to_modem(&out).contains(&"LISTEN ON".to_string()), "not while held");
        out.extend(b.core.hold(t, false));
        let sent = to_modem(&out);
        assert!(sent.contains(&"MYCALL N0CALL".to_string()) && sent.contains(&"BW500".to_string()), "{sent:?}");
        assert_eq!(sent.last().unwrap(), "LISTEN ON");
        assert_eq!(b.core.next_deadline().filter(|&d| d <= t), None, "no timer left in the past");
    }

    #[test]
    fn no_hold_while_varac_uses_the_station() {
        let mut b = Bench::new();
        b.open_modem(0.0);
        b.connect();
        assert!(!b.core.can_hold(b.at(10.0)));
        let mut b = Bench::new();
        b.open_modem(0.0);
        b.app(1.0, "CQFRAME N0CALL 500");
        assert!(!b.core.can_hold(b.at(1.1)));
        let mut b = Bench::new();
        b.mdm(1.0, &["PTT ON"]);
        assert!(!b.core.can_hold(b.at(1.1)));
    }

    /// Two modems, both listening: the other one stops, refuses a late call, and listens again.
    #[test]
    fn held_station_with_two_modems() {
        let spec = |n: &str| ModemSpec { name: n.into(), modem: Some(Modem::Other), fx: Fixups::default(), listen: true };
        let mut c = Core::with_modems(Fixups::default(), vec![spec("VARA"), spec("ARDOP")], 0);
        let t = Instant::now();
        let s = |x: u64| t + Duration::from_secs(x);
        c.app_cmd_reset(t);
        c.modem_cmd_opened(0, t);
        c.modem_cmd_opened(1, t);
        c.app_cmd(t, b"MYCALL N0CALL\rLISTEN ON\r");
        c.app_kiss_opened();
        c.modem_cmd_closed(1, s(10));
        assert_eq!(to_modem(&c.hold(s(10), true)), ["LISTEN OFF"]);
        let late = c.modem_cmd(0, s(11), b"PENDING\r");
        assert!(to_app(&late).is_empty(), "VarAC isn't told of a call it can't have");
        assert_eq!(to_modem(&late)[..2], ["ABORT", "LISTEN OFF"]);
        let out = c.app_cmd(s(12), b"CONNECT N0CALL N1CALL\r");
        assert!(to_modem(&out).is_empty(), "not on VARA either");
        // A broadcast waits, and no timer spins meanwhile.
        let kiss = [&[0xC0, 0x00][..], b"hello", &[0xC0]].concat();
        let out = c.app_kiss(s(13), &kiss);
        assert!(!out.iter().any(|o| matches!(o, Out::ToModem(_, Port::Kiss, _))));
        c.tick(s(20));
        assert!(c.next_deadline().is_none_or(|d| d > s(20)));
        c.modem_cmd_opened(1, s(30));
        assert!(to_modem(&c.hold(s(30), false)).contains(&"LISTEN ON".to_string()));
        let out = c.tick(s(34));
        assert!(out.iter().any(|o| matches!(o, Out::ToModem(0, Port::Kiss, _))), "sent after the guard time");
    }

    #[test]
    fn passthrough_is_byte_exact() {
        let mut b = Bench::new();
        let out = b.core.modem_cmd(0, b.at(0.0), b"SN 4.4\rPENDING\r");
        assert_eq!(
            out.iter().filter_map(|o| if let Out::ToApp(_, v) = o { Some(v.clone()) } else { None }).collect::<Vec<_>>(),
            vec![b"SN 4.4\r".to_vec(), b"PENDING\r".to_vec()]
        );
        let out = b.core.app_cmd(b.at(1.0), b"MYCALL N0CALL\rLISTEN ON\r");
        assert_eq!(to_modem(&out), ["MYCALL N0CALL", "LISTEN ON"]);
    }

    #[test]
    fn partial_lines_are_buffered() {
        let mut b = Bench::new();
        assert!(b.core.modem_cmd(0, b.at(0.0), b"CONNEC").is_empty());
        let out = b.core.modem_cmd(0, b.at(0.1), b"TED N0CALL N1CALL 500\r");
        assert_eq!(to_app(&out), ["CONNECTED N0CALL N1CALL 500"]);
    }

    #[test]
    fn states_follow_a_call() {
        let mut b = Bench::new();
        b.connect();
        b.mdm(20.0, &["BUFFER 0"]);
        let out = b.app(30.0, "DISCONNECT");
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        assert_eq!(b.core.state(), State::Disconnecting);
        b.mdm(30.0, &["OK"]);
        b.mdm(35.0, &["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
    }

    #[test]
    fn answering_side() {
        let mut b = Bench::new();
        b.mdm(0.0, &["SN 4.4", "PENDING"]);
        assert_eq!(b.core.state(), State::Answering);
        b.mdm(10.0, &["SN 4.7", "CONNECTED N0CALL N1CALL 500"]);
        assert_eq!(b.core.state(), State::Connected);
    }

    /// The -15.1 dB capture: N1CALL queued "14 RR.  73 <DISC>" then VarAC sent DISCONNECT
    /// with BUFFER 17 outstanding, three times. Mercury later said BUFFER 0 and the data never arrived.
    #[test]
    fn f3_f5_disconnect_held_until_buffer_empty() {
        let mut b = Bench::new();
        b.connect();
        b.core.app_data(b.at(143.6), b"14 RR.  73 <DISC>");
        b.mdm(143.9, &["BUFFER 17"]);

        let out = b.app(155.1, "DISCONNECT");
        assert!(to_modem(&out).is_empty(), "held, not forwarded");
        assert_eq!(to_app(&out), ["OK"]);
        assert!(has(&out, |e| matches!(e, Event::DisconnectHeld { queued: 17 })));

        let out = b.app(197.7, "DISCONNECT");
        assert!(to_modem(&out).is_empty());
        assert_eq!(to_app(&out), ["OK"]);
        assert!(has(&out, |e| *e == Event::DuplicateDisconnect));

        let out = b.mdm(202.4, &["BUFFER 0"]);
        assert_eq!(to_app(&out), ["BUFFER 0"]);
        assert!(to_modem(&out).is_empty(), "X8: waits for VarAC's next piece");
        assert_eq!(b.core.next_deadline(), Some(b.at(207.4)));
        let out = b.tick(207.4);
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        assert!(has(&out, |e| *e == Event::DisconnectReleased { reason: "buffer empty" }));
        // Mercury's OK to our DISCONNECT must not reach VarAC: it already had one.
        let out = b.mdm(207.5, &["OK"]);
        assert!(to_app(&out).is_empty());

        let out = b.mdm(210.0, &["PTT OFF", "DISCONNECTED"]);
        assert_eq!(to_app(&out), ["PTT OFF", "DISCONNECTED"]);
        assert!(!has(&out, |e| matches!(e, Event::DataLoss { .. })));
    }

    #[test]
    fn f3_hold_times_out() {
        let mut b = Bench::new();
        b.connect();
        b.mdm(10.0, &["BUFFER 40"]);
        b.app(20.0, "DISCONNECT");
        let deadline = b.core.next_deadline().unwrap();
        assert_eq!(deadline, b.at(140.0));
        let out = b.tick(140.0);
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        let out = b.mdm(150.0, &["DISCONNECTED"]);
        assert!(has(&out, |e| matches!(e, Event::DataLoss { queued: 40 })));
    }

    /// VarAC writes `n` bytes of chat at `s` seconds, and Mercury reads them in.
    fn send(b: &mut Bench, s: f64, n: usize) {
        let t = b.at(s);
        b.core.app_data(t, &vec![b'x'; n]);
        b.mdm(s + 0.01, &[&format!("BUFFER {n}")]);
    }
    fn burst(b: &mut Bench, s: f64, frames: usize) -> Vec<Out> {
        let mut lines = vec!["BITRATE (3) 321 BPS"; frames];
        lines.push("PTT ON");
        b.mdm(s, &lines)
    }
    /// What VarAC was sent, without the BITRATE lines that always pass through.
    fn no_br(out: &[Out]) -> Vec<String> {
        to_app(out).into_iter().filter(|l| !l.starts_with("BITRATE")).collect()
    }

    #[test]
    fn m1_buffer_zero_with_unsent_data_warns() {
        // Baseline D4: 1849 B queued, one frame keyed, then Mercury says BUFFER 0.
        let mut b = Bench::new();
        b.connect();
        send(&mut b, 10.0, 1849);
        burst(&mut b, 20.0, 1);
        b.mdm(24.0, &["PTT OFF"]);
        let out = b.mdm(30.0, &["BUFFER 0"]);
        assert!(has(&out, |e| matches!(e, Event::UnsentAcked { missing: 1729, queued: 1849 })));
    }

    #[test]
    fn m1_no_warning_when_frames_cover_the_data() {
        // Baseline D3/D1b: enough frames went out; the old SuspectDrain fired here wrongly.
        let mut b = Bench::with(Fixups { hold_disconnect_secs: 0.0, ..Fixups::default() });
        b.connect();
        send(&mut b, 10.0, 1849);
        b.app(11.0, "DISCONNECT");
        for (i, n) in [1, 7, 7, 2, 1].iter().enumerate() {
            burst(&mut b, 20.0 + 30.0 * i as f64, *n);
            b.mdm(24.0 + 30.0 * i as f64, &["PTT OFF"]);
        }
        let out = b.mdm(200.0, &["BUFFER 0"]);
        assert!(!has(&out, |e| matches!(e, Event::UnsentAcked { .. })));
        // A short report in one frame, then BUFFER 0: fine too.
        send(&mut b, 210.0, 18);
        burst(&mut b, 211.0, 1);
        assert!(!has(&b.mdm(220.0, &["BUFFER 0"]), |e| matches!(e, Event::UnsentAcked { .. })));
    }

    #[test]
    fn m1_peer_closes_right_after_drain() {
        // 2026-11-23 19:58-20:00: N1CALL's 24 B report, BUFFER 0, DISCONNECTED 1.6 s later
        // because N0CALL had aborted. The keydown before it was an MFSK500 handshake frame.
        let mut b = Bench::new();
        b.connect();
        b.core.app_data(b.at(10.0), &[b'x'; 24]);
        b.mdm(10.3, &["BITRATE (103) 31 BPS", "PTT ON"]);
        b.mdm(11.0, &["BUFFER 24"]);
        b.mdm(37.0, &["PTT OFF"]);
        let out = b.mdm(60.0, &["PTT ON", "BUFFER 0"]);
        assert!(!has(&out, |e| matches!(e, Event::UnsentAcked { .. })), "MFSK frames are not counted");
        let out = b.mdm(61.6, &["PTT OFF", "DISCONNECTED"]);
        assert!(has(&out, |e| matches!(e, Event::DrainThenClosed { queued: 24, .. })));
    }

    #[test]
    fn m1_ping_reply_then_close_is_quiet() {
        // Baseline E5: the pinged station's `<R+16>` goes out in a DATAC3 frame, and the
        // pinging station disconnects 2.2 s after BUFFER 0. The frame count confirms it was sent.
        let mut b = Bench::new();
        b.connect();
        send(&mut b, 10.0, 8);
        burst(&mut b, 10.5, 1);
        b.mdm(14.0, &["PTT OFF"]);
        b.mdm(19.0, &["BUFFER 0"]);
        assert!(!has(&b.mdm(21.2, &["DISCONNECTED"]), |e| matches!(e, Event::DrainThenClosed { .. })));
    }

    #[test]
    fn m1_normal_close_after_delivery_is_quiet() {
        // Baseline D1, N1CALL's side: BUFFER 0, then the other station's DISCONNECTED 13 s later.
        let mut b = Bench::new();
        b.connect();
        send(&mut b, 10.0, 24);
        burst(&mut b, 11.0, 1);
        b.mdm(15.0, &["PTT OFF"]);
        b.mdm(30.0, &["BUFFER 0"]);
        assert!(!has(&b.mdm(43.0, &["DISCONNECTED"]), |e| matches!(e, Event::DrainThenClosed { .. })));
        // And never when this side asked to disconnect.
        b.connect();
        send(&mut b, 50.0, 24);
        burst(&mut b, 51.0, 1);
        b.mdm(55.0, &["PTT OFF"]);
        b.app(56.0, "DISCONNECT");
        b.mdm(57.0, &["BUFFER 0"]);
        assert!(!has(&b.mdm(58.0, &["DISCONNECTED"]), |e| matches!(e, Event::DrainThenClosed { .. })));
    }

    #[test]
    fn m1_fresh_write_not_counted_against_a_stale_buffer_zero() {
        let mut b = Bench::new();
        b.connect();
        b.core.app_data(b.at(10.0), &[b'x'; 500]);
        let out = b.mdm(10.2, &["BUFFER 0"]);
        assert!(!has(&out, |e| matches!(e, Event::UnsentAcked { .. })));
    }

    #[test]
    fn rx_bitrate_is_not_a_transmitted_frame() {
        let mut b = Bench::new();
        b.connect();
        send(&mut b, 10.0, 300);
        b.mdm(12.0, &["BITRATE (3) 321 BPS", "SN 9.6"]); // a frame received
        b.mdm(13.0, &["PTT ON"]); // our ACK, no data
        let out = b.mdm(30.0, &["BUFFER 0"]);
        assert!(has(&out, |e| matches!(e, Event::UnsentAcked { missing: 300, .. })));
    }

    #[test]
    fn f16_buffer_counts_down() {
        let mut b = Bench::new();
        b.connect();
        send(&mut b, 10.0, 1849);
        let out = burst(&mut b, 20.0, 7);
        assert_eq!(no_br(&out), ["BUFFER 1009", "PTT ON"]);
        b.mdm(45.0, &["PTT OFF"]);
        // Mercury repeats its full figure; VarAC keeps seeing the estimate.
        assert_eq!(to_app(&b.mdm(60.0, &["BUFFER 1849"])), ["BUFFER 1009"]);
        let out = burst(&mut b, 70.0, 7);
        assert_eq!(no_br(&out), ["BUFFER 169", "PTT ON"]);
        b.mdm(95.0, &["PTT OFF"]);
        // Never 0 before Mercury says so.
        assert_eq!(no_br(&burst(&mut b, 100.0, 7)), ["BUFFER 1", "PTT ON"]);
        b.mdm(115.0, &["PTT OFF"]);
        assert_eq!(to_app(&b.mdm(120.0, &["BUFFER 0"])), ["BUFFER 0"]);
        assert_eq!(b.core.status(b.at(121.0)).queued_shown, None);
    }

    #[test]
    fn f16_off_passes_buffer_through() {
        let mut b = Bench::with(Fixups { estimate_buffer: false, ..Fixups::default() });
        b.connect();
        send(&mut b, 10.0, 1849);
        assert_eq!(no_br(&burst(&mut b, 20.0, 7)), ["PTT ON"]);
        assert_eq!(to_app(&b.mdm(60.0, &["BUFFER 1849"])), ["BUFFER 1849"]);
    }

    #[test]
    fn f12_cleantxbuffer_rejected_by_mercury() {
        let mut b = Bench::new();
        b.connect();
        send(&mut b, 10.0, 500);
        assert_eq!(to_modem(&b.app(11.0, "CLEANTXBUFFER")), ["CLEANTXBUFFER"]);
        assert_eq!(to_app(&b.mdm(11.1, &["WRONG"])), ["CLEANTXBUFFER FAILED"]);
        b.mdm(20.0, &["BUFFER 0"]);
        b.app(21.0, "CLEANTXBUFFER");
        assert_eq!(to_app(&b.mdm(21.1, &["WRONG"])), ["CLEANTXBUFFER BUFFEREMPTY"]);
        // A Mercury that supports it answers for itself.
        b.app(22.0, "CLEANTXBUFFER");
        assert_eq!(to_app(&b.mdm(22.1, &["CLEANTXBUFFER OK"])), ["CLEANTXBUFFER OK"]);
    }

    #[test]
    fn cq_pending_is_not_an_incoming_call() {
        // Baseline B1/E4.
        let mut b = Bench::new();
        b.app(0.0, "CQFRAME N0CALL-9 500");
        let out = b.mdm(0.01, &["OK", "PENDING", "PTT ON"]);
        assert_eq!(to_app(&out), ["OK", "PENDING", "PTT ON"]);
        assert_eq!(b.core.state(), State::Idle);
        assert!(b.core.status(b.at(1.0)).cq);
        b.mdm(3.7, &["PTT OFF", "CANCELPENDING"]);
        assert!(!b.core.status(b.at(4.0)).cq);
        // A real call afterwards still shows.
        b.mdm(10.0, &["SN 16.0", "PENDING"]);
        assert_eq!(b.core.state(), State::Answering);
    }

    #[test]
    fn f17_long_broadcast_warned_without_known_mode() {
        let mut b = Bench::with(Fixups { broadcast_mode: -1, ..Fixups::default() });
        let mut f = vec![0xC0, 0x01];
        f.extend(vec![b'x'; 18 + 150]);
        f.push(0xC0);
        let out = b.core.app_kiss(b.at(0.0), &f);
        assert!(has(&out, |e| matches!(e, Event::BroadcastTooLong { bytes: 168, max: 123, .. })));
    }

    #[test]
    fn f4_idle_data_dropped_and_leak_detected() {
        let mut b = Bench::new();
        let out = b.core.app_data(b.at(0.0), b"0 ");
        assert!(has(&out, |e| matches!(e, Event::IdleDataDropped { bytes: 2, .. })));
        assert!(!out.iter().any(|o| matches!(o, Out::ToModem(..))));

        b.connect();
        let out = b.mdm(10.0, &["BUFFER 2"]);
        assert!(has(&out, |e| matches!(e, Event::LeakedBuffer { queued: 2 })));

        let out = b.core.app_data(b.at(12.0), b"2 73");
        assert_eq!(out, vec![Out::ToModem(0, Port::Data, b"2 73".to_vec())]);
    }

    #[test]
    fn f4_clean_tx_buffer_reply_swallowed() {
        let mut b = Bench::with(Fixups { clean_tx_buffer: true, ..Fixups::default() });
        let out = b.app(0.0, "CONNECT N0CALL N1CALL");
        assert_eq!(to_modem(&out), ["CLEANTXBUFFER", "CONNECT N0CALL N1CALL"]);
        assert!(to_app(&b.mdm(0.1, &["OK"])).is_empty(), "reply to CLEANTXBUFFER");
        assert_eq!(to_app(&b.mdm(0.1, &["OK"])), ["OK"], "reply to CONNECT");
    }

    #[test]
    fn f5_watchdog_closes_session() {
        let mut b = Bench::new();
        b.connect();
        b.mdm(10.0, &["BUFFER 0"]);
        b.app(20.0, "DISCONNECT");
        b.mdm(20.0, &["OK"]);
        let out = b.tick(170.0);
        assert!(has(&out, |e| *e == Event::WatchdogFired));
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
        // Mercury's own late DISCONNECTED is not passed on a second time.
        assert!(to_app(&b.mdm(200.0, &["DISCONNECTED"])).is_empty());
    }

    fn rewrite_on() -> Fixups {
        Fixups { rewrite_bitrate: true, ..Fixups::default() }
    }

    #[test]
    fn f7_off_by_default_passes_spec_format() {
        let mut b = Bench::new();
        b.connect();
        let out = b.mdm(10.0, &["BITRATE (3) 321 BPS", "PTT ON"]);
        assert_eq!(to_app(&out), ["BITRATE (3) 321 BPS", "PTT ON"]);
        assert_eq!(b.core.status(b.at(10.0)).bitrate.as_deref(), Some("BITRATE (3) 321 BPS"));
    }

    #[test]
    fn f7_bitrate_rewritten_with_direction() {
        let mut b = Bench::with(rewrite_on());
        b.connect();
        let out = b.mdm(10.0, &["BITRATE (3) 321 BPS", "PTT ON"]);
        assert_eq!(to_app(&out), ["BITRATE (3)  321 bps TX", "PTT ON"]);
        let out = b.mdm(20.0, &["PTT OFF"]);
        assert_eq!(to_app(&out), ["PTT OFF"]);
        let out = b.mdm(25.0, &["BITRATE (3) 321 BPS", "SN 2.9"]);
        assert_eq!(to_app(&out), ["BITRATE (3)  321 bps RX", "SN 2.9"]);
        // identical line again: suppressed
        let out = b.mdm(35.0, &["BITRATE (3) 321 BPS", "SN 2.7"]);
        assert_eq!(to_app(&out), ["SN 2.7"]);
    }

    #[test]
    fn f7_bitrate_resolved_by_later_read_or_timer() {
        let mut b = Bench::with(rewrite_on());
        // At CONNECT, PTT ON came 113 ms after BITRATE in a separate read.
        b.app(0.0, "CONNECT N0CALL N1CALL");
        let out = b.mdm(0.0, &["OK", "BITRATE (16) 30 BPS"]);
        assert_eq!(to_app(&out), ["OK"]);
        let out = b.mdm(0.113, &["PTT ON"]);
        assert_eq!(to_app(&out), ["BITRATE (16)  30 bps TX", "PTT ON"]);

        let out = b.mdm(5.0, &["BITRATE (103) 31 BPS"]);
        assert!(to_app(&out).is_empty());
        let out = b.tick(5.25);
        assert_eq!(to_app(&out), ["BITRATE (103)  31 bps TX"], "PTT still on");
    }

    #[test]
    fn f8_connect_timeout() {
        let mut b = Bench::with(Fixups { connect_timeout_secs: 90.0, ..Fixups::default() });
        b.app(0.0, "CONNECT N0CALL N1CALL");
        b.mdm(0.0, &["OK"]);
        let out = b.tick(90.0);
        assert!(has(&out, |e| *e == Event::ConnectTimeout));
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        assert!(to_app(&b.mdm(90.1, &["OK"])).is_empty());
        assert_eq!(to_app(&b.mdm(95.0, &["DISCONNECTED"])), ["DISCONNECTED"]);
    }

    #[test]
    fn force_disconnect_twice_closes_locally() {
        let mut b = Bench::new();
        b.connect();
        let out = b.core.force_disconnect(b.at(20.0));
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        assert!(to_app(&b.mdm(20.1, &["OK"])).is_empty());
        let out = b.core.force_disconnect(b.at(30.0));
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
        assert!(b.core.force_disconnect(b.at(31.0)).is_empty());
    }

    #[test]
    fn status_tracks_link_and_sn() {
        let mut b = Bench::new();
        b.app(0.0, "MYCALL N0CALL");
        b.connect();
        let s = b.core.status(b.at(10.0));
        assert_eq!(s.link.as_deref(), Some("N0CALL N1CALL 500"));
        assert_eq!(s.sn, Some(4.4));
        assert_eq!(s.mycall.as_deref(), Some("N0CALL"));
        assert!(s.modems[0].session, "the status page names this modem under the link");
    }

    #[test]
    fn f5_abort_rejected_by_mercury_is_emulated() {
        let mut b = Bench::new();
        b.connect();
        assert_eq!(to_modem(&b.app(20.0, "ABORT")), ["ABORT"]);
        let out = b.mdm(20.1, &["WRONG"]);
        assert_eq!(to_app(&out), ["OK", "DISCONNECTED"]);
        assert!(has(&out, |e| matches!(e, Event::AbortFallback { .. })));
        assert_eq!(b.core.state(), State::Idle);
        assert!(to_app(&b.mdm(40.0, &["DISCONNECTED"])).is_empty(), "late DISCONNECTED suppressed");
    }

    #[test]
    fn f5_abort_without_disconnected_times_out() {
        let mut b = Bench::new();
        b.connect();
        b.app(20.0, "ABORT");
        assert_eq!(to_app(&b.mdm(20.1, &["OK"])), ["OK"]);
        assert_eq!(b.core.next_deadline(), Some(b.at(50.0)));
        let out = b.tick(50.0);
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert!(!to_modem(&out).contains(&"ABORT".to_string()));
    }

    #[test]
    fn f5_abort_that_works_passes_through() {
        let mut b = Bench::with(Fixups { broadcast_mode: -1, modem_silence_warn_secs: 0.0, ..Fixups::default() });
        b.connect();
        b.app(20.0, "ABORT");
        b.mdm(20.1, &["OK"]);
        let out = b.mdm(21.0, &["DISCONNECTED"]);
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert_eq!(b.core.next_deadline(), None);
    }

    #[test]
    fn f13_modem_silence_warned_once_and_cleared() {
        let mut b = Bench::with(Fixups { broadcast_mode: -1, ..Fixups::default() });
        b.open_modem(0.0);
        b.mdm(60.0, &["IAMALIVE"]);
        assert_eq!(b.core.next_deadline(), Some(b.at(210.0)));
        let out = b.tick(210.0);
        assert!(has(&out, |e| matches!(e, Event::ModemSilent { secs: 150 })));
        assert!(b.core.status(b.at(210.0)).modem_silent);
        assert!(b.tick(300.0).is_empty(), "warn once");
        let out = b.core.modem_cmd(0, b.at(320.0), &[0]);
        assert!(has(&out, |e| *e == Event::ModemHeard));
        assert!(!b.core.status(b.at(320.0)).modem_silent);
        b.core.modem_cmd_closed(0, b.at(330.0));
        assert_eq!(b.core.next_deadline(), None);
    }

    /// VarAC's startup as captured on 2026-11-17, then the F14 check.
    fn startup(b: &mut Bench) {
        startup_answer(b, "VARA version 4.9.0 registered", "VERSION VARA HF v4.9.3"); // F22
    }

    /// VarAC's startup, with the modem's answer to `VERSION`.
    fn startup_with(b: &mut Bench, version: &str) {
        startup_answer(b, version, version);
    }

    /// VarAC's startup: the modem answers `version`, VarAC is given `to_app`.
    fn startup_answer(b: &mut Bench, version: &str, to_app_line: &str) {
        b.open_modem(0.0);
        for (i, c) in ["VERSION", "MYCALL N0CALL N0CALL-T", "LISTEN ON", "CHAT ON", "BW500"].iter().enumerate() {
            let out = b.app(0.1 * i as f64, c);
            assert_eq!(to_modem(&out), vec![c.to_string()]);
            if i == 0 {
                assert_eq!(to_app(&b.mdm(0.05, &[version])), [to_app_line]);
            }
        }
    }

    #[test]
    fn f14_waits_until_the_modem_is_known_to_be_mercury() {
        // The modem link now comes up before VarAC: no MODE to a modem that hasn't said
        // what it is (VARA answered WRONG to it on the bench, 2026-12-04).
        let mut b = Bench::new();
        b.open_modem(0.0);
        assert!(to_modem(&b.tick(5.0)).is_empty());
        // VarAC connects and asks; Mercury answers; the check runs after VarAC's setup.
        b.app(10.0, "VERSION");
        b.mdm(10.05, &["VARA version 4.9.0 registered"]);
        assert_eq!(to_modem(&b.tick(12.1)), ["MODE"]);
    }

    #[test]
    fn f14_listen_mode_set_after_startup_and_replies_hidden() {
        let mut b = Bench::new();
        startup(&mut b);
        assert!(b.tick(2.0).is_empty(), "waits for VarAC to go quiet");
        assert_eq!(b.core.next_deadline(), Some(b.at(2.4)));
        assert_eq!(to_modem(&b.tick(2.4)), vec!["MODE"]);
        let out = b.mdm(2.5, &["MODE 1 DATAC3"]);
        assert!(to_app(&out).is_empty());
        assert_eq!(to_modem(&out), vec!["MODE 12"]);
        assert!(has(&out, |e| matches!(e, Event::ListenModeSet { index: 12 })));
        assert!(to_app(&b.mdm(2.6, &["OK"])).is_empty(), "OK to our MODE 12 is hidden");
        assert_eq!(to_modem(&b.tick(3.5)), vec!["MODE"]);
        let out = b.mdm(3.6, &["MODE 12 MFSK500"]);
        assert!(to_app(&out).is_empty() && to_modem(&out).is_empty());
        assert_eq!(b.core.status(b.at(4.0)).listen_mode.as_deref(), Some("12 MFSK500"));
        assert!(b.core.links[0].mode_check_at.is_none() && b.core.links[0].mode_query_until.is_none());
    }

    #[test]
    fn f14_rechecked_after_session_and_gives_up() {
        let mut b = Bench::new();
        startup(&mut b);
        b.tick(2.4);
        b.mdm(2.5, &["MODE 12 MFSK500"]);
        b.connect();
        b.mdm(20.0, &["DISCONNECTED"]);
        assert_eq!(to_modem(&b.tick(22.0)), vec!["MODE"]);
        assert_eq!(to_modem(&b.mdm(22.1, &["MODE 1 DATAC3"])), vec!["MODE 12"]);
        b.mdm(22.2, &["BUSY"]);
        b.tick(23.1);
        assert_eq!(to_modem(&b.mdm(23.2, &["MODE 1 DATAC3"])), vec!["MODE 12"]);
        b.mdm(23.3, &["BUSY"]);
        b.tick(24.2);
        let out = b.mdm(24.3, &["MODE 1 DATAC3"]);
        assert!(to_modem(&out).is_empty());
        assert!(has(&out, |e| matches!(e, Event::ListenModeFailed(_))));
    }

    #[test]
    fn f14_old_mercury_without_mode() {
        let mut b = Bench::new();
        startup(&mut b);
        b.tick(2.4);
        let out = b.mdm(2.5, &["WRONG"]);
        assert!(to_app(&out).is_empty());
        assert!(has(&out, |e| matches!(e, Event::ListenModeFailed(_))));
        b.mdm(10.0, &["DISCONNECTED"]);
        assert!(b.core.links[0].mode_check_at.is_none(), "not retried on this connection");
    }

    #[test]
    fn f14_off_leaves_mercury_alone() {
        let mut b = Bench::with(Fixups { broadcast_mode: -1, ..Fixups::default() });
        startup(&mut b);
        assert_eq!(b.core.next_deadline(), Some(b.at(150.05)), "only the F13 timer (from the VERSION answer)");
    }

    #[test]
    fn f14_long_broadcast_warned_and_passed_through() {
        let mut b = Bench::new();
        let mut f = vec![0xC0, 0x01];
        f.extend(vec![b'x'; 96]);
        f.push(0xC0);
        let out = b.core.app_kiss(b.at(0.0), &f);
        assert!(has(&out, |e| matches!(e, Event::BroadcastTooLong { bytes: 96, max: 95, .. })));
        assert!(out.iter().any(|o| matches!(o, Out::ToModem(_, Port::Kiss, v) if *v == f)));
        f[50] = b'y';
        f.truncate(60);
        f.push(0xC0);
        let out = b.core.app_kiss(b.at(1.0), &f);
        assert!(has(&out, |e| matches!(e, Event::Broadcast { bytes: 58 })));
        assert!(!has(&out, |e| matches!(e, Event::BroadcastTooLong { .. })));
    }

    #[test]
    fn f8_off_by_default() {
        let mut b = Bench::new();
        b.app(0.0, "CONNECT N0CALL N1CALL");
        assert_eq!(b.core.next_deadline(), None);
    }

    // ---------------------------------------------------------------- X1-X6 (VARA run)

    fn vara(b: &mut Bench) {
        b.app(0.0, "VERSION");
        b.mdm(0.05, &["VERSION VARA HF v4.9.2"]);
        assert_eq!(b.core.status(b.at(0.1)).modem, Modem::Vara);
    }

    #[test]
    fn x1_modem_detected_from_version() {
        let mut b = Bench::new();
        assert_eq!(b.core.status(b.at(0.0)).modem, Modem::Unknown);
        b.mdm(0.1, &["VARA version 4.9.0 registered"]);
        assert_eq!(b.core.status(b.at(0.2)).modem, Modem::Mercury);
        vara(&mut b);
        // A new modem connection forgets it until VarAC asks again.
        b.open_modem(1.0);
        assert_eq!(b.core.status(b.at(1.1)).modem, Modem::Unknown);
    }

    #[test]
    fn x1_no_loss_warning_or_estimate_on_vara() {
        // Baseline E6 on VARA: a 47 B INFO reply in 2 frames (43 B at mode 4, then 4 B at
        // mode 3); VARA counts BUFFER down itself. The mux warned "POSSIBLE DATA LOSS".
        let mut b = Bench::new();
        vara(&mut b);
        b.connect();
        b.core.app_data(b.at(10.0), &[b'x'; 47]);
        let out = b.mdm(12.0, &["BITRATE (4)  88 bps TX", "PTT ON"]);
        assert_eq!(no_br(&out), ["PTT ON"], "no F16 estimate on VARA");
        b.mdm(17.0, &["PTT OFF"]);
        let out = b.mdm(18.0, &["BUFFER 4", "BITRATE (3)  61 bps TX", "PTT ON"]);
        assert_eq!(no_br(&out), ["BUFFER 4", "PTT ON"]);
        b.mdm(23.0, &["PTT OFF"]);
        let out = b.mdm(24.0, &["BUFFER 0"]);
        assert!(!has(&out, |e| matches!(e, Event::UnsentAcked { .. })));
        // Nor DrainThenClosed when the other side closes right after.
        let out = b.mdm(25.0, &["DISCONNECTED"]);
        assert!(!has(&out, |e| matches!(e, Event::DrainThenClosed { .. })));
    }

    /// F25: the BUFFER lines VarAC gets for the modem's, after these writes.
    fn f25(b: &mut Bench, writes: &[&[u8]], buffers: &[u64]) -> Vec<String> {
        b.connect();
        for (i, w) in writes.iter().enumerate() {
            b.core.app_data(b.at(10.0 + i as f64 / 10.0), w);
        }
        let mut got = Vec::new();
        for (i, n) in buffers.iter().enumerate() {
            let out = b.mdm(12.0 + i as f64, &[&format!("BUFFER {n}")]);
            got.extend(to_app(&out).into_iter().filter(|l| l.starts_with("BUFFER")));
            assert_eq!(b.core.status(b.at(12.0 + i as f64)).queued, *n, "the mux keeps the modem's figure");
        }
        got
    }

    #[test]
    fn f25_a_buffer_larger_than_the_text_is_held() {
        // Bench 2026-12-26 15:08:37, ARDOP: 22 characters, 25 bytes, BUFFER 25 until all was sent.
        let chat: &[u8] = b"22 de N0CALL <R+11> <S:V>";
        let long = [b"27349 ".as_slice(), &[b'x'; 16378]].concat();
        let rest = vec![b'y'; 27349 - 16378];
        let accents = "14 test \u{e9} \u{fc} 73 \u{1f600}".as_bytes().to_vec();
        let both = b"4 &IT&22 de N0CALL <R+11> <S:V>".to_vec();
        let cases: [(&str, Vec<&[u8]>, &[u64], &[&str]); 9] = [
            ("chat", vec![chat], &[25, 25, 23, 22, 21, 6, 0], &["BUFFER 21", "BUFFER 6", "BUFFER 0"]),
            ("only 0", vec![chat], &[25, 0], &["BUFFER 0"]),
            ("a file in pieces", vec![&long, &rest], &[27355, 16384, 0], &["BUFFER 16384", "BUFFER 0"]),
            ("chat after half a file", vec![&long, chat], &[25, 0], &["BUFFER 0"]),
            ("chat after a file in pieces", vec![&long, &rest, chat], &[25, 3, 0], &["BUFFER 3", "BUFFER 0"]),
            ("accents", vec![&accents], &[21, 13, 0], &["BUFFER 13", "BUFFER 0"]),
            ("two in one write", vec![&both], &[31, 25, 20, 0], &["BUFFER 20", "BUFFER 0"]),
            ("no length", vec![b"hello there"], &[11, 0], &["BUFFER 11", "BUFFER 0"]),
            ("nothing written", vec![], &[17, 0], &["BUFFER 17", "BUFFER 0"]),
        ];
        for modem in [Modem::Other, Modem::Data2G, Modem::Vara] {
            for (what, writes, buffers, want) in &cases {
                let mut b = Bench::new();
                b.core.links[0].modem = modem;
                assert_eq!(f25(&mut b, writes, buffers), *want, "{what}, {modem:?}");
            }
        }
        let mut b = Bench { core: Core::new(Fixups { hold_full_buffer: false, ..Fixups::default() }), t0: Instant::now() };
        b.core.links[0].modem = Modem::Other;
        assert_eq!(f25(&mut b, &[chat], &[25, 0]), ["BUFFER 25", "BUFFER 0"], "switched off");
    }

    #[test]
    fn f25_holding_the_buffer_keeps_the_disconnect_waiting() {
        // F3 goes by the modem's own figure, which VarAC wasn't shown.
        let mut b = Bench::new();
        b.core.links[0].modem = Modem::Other;
        assert!(f25(&mut b, &[b"22 de N0CALL <R+11> <S:V>"], &[25]).is_empty());
        assert!(to_modem(&b.app(13.0, "DISCONNECT")).is_empty(), "held: 25 bytes are still queued");
    }

    #[test]
    fn x2_pending_after_own_kiss_frame_is_not_a_call() {
        // Baseline E7 on VARA: PENDING|PTT ON|BUSY ON 0.04 s after VarAC's KISS frame.
        let mut b = Bench::new();
        vara(&mut b);
        let mut f = vec![0xC0, 0x01];
        f.extend(vec![b'x'; 25]);
        f.push(0xC0);
        b.core.app_kiss(b.at(10.0), &f);
        b.mdm(10.04, &["PENDING", "PTT ON", "BUSY ON"]);
        assert_eq!(b.core.state(), State::Idle);
        assert!(b.core.status(b.at(11.0)).cq);
        b.mdm(22.3, &["PTT OFF", "CANCELPENDING", "BUSY OFF"]);
        assert!(!b.core.status(b.at(23.0)).cq);
        // A real call later still shows.
        b.mdm(40.0, &["PENDING"]);
        assert_eq!(b.core.state(), State::Answering);
    }

    #[test]
    fn x2_vara_may_wait_before_it_sends_a_broadcast() {
        // Bench 2026-12-26 15:34:38: PENDING came 2.5 s after the frame and showed as a call.
        for wait in [2.5, 9.9] {
            let mut b = trimode_bench();
            b.core.app_kiss(b.at(10.0), &[0xC0, 0x01, b'x', b'y', 0xC0]);
            let out = mdm_n(&mut b, 0, 10.0 + wait, &["PENDING", "PTT ON", "BUSY ON"]);
            assert!(!has(&out, |e| matches!(e, Event::CallTaken { .. })), "{wait}");
            assert_eq!(b.core.state(), State::Idle);
            assert!(b.core.status(b.at(21.0)).cq);
            mdm_n(&mut b, 0, 31.0, &["PTT OFF", "CANCELPENDING", "BUSY OFF"]);
            assert!(!b.core.status(b.at(32.0)).cq);
            // A call in that time is still taken once it connects.
            b.core.app_kiss(b.at(40.0), &[0xC0, 0x01, b'x', b'y', 0xC0]);
            mdm_n(&mut b, 0, 44.0, &["PENDING"]);
            mdm_n(&mut b, 0, 50.0, &["CONNECTED N1CALL N0CALL 500"]);
            assert_eq!(b.core.state(), State::Connected);
        }
    }

    #[test]
    fn x2_a_call_on_another_modem_after_a_broadcast_is_a_call() {
        // The TX modem said no PENDING; the other one listens again once it has unkeyed.
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        b.core.app_kiss(b.at(10.0), &[0xC0, 0x01, b'x', b'y', 0xC0]);
        mdm_n(&mut b, 0, 10.1, &["PTT ON"]);
        mdm_n(&mut b, 0, 12.0, &["PTT OFF"]);
        b.tick(15.1);
        let out = mdm_n(&mut b, 1, 16.0, &["PENDING"]);
        assert!(has(&out, |e| matches!(e, Event::CallTaken { tx: false, .. })));
        assert_eq!(b.core.state(), State::Answering);
    }

    #[test]
    fn x2_late_pending_after_kiss_is_a_call() {
        // Mercury sends no PENDING for a broadcast: a call a minute later must still show.
        let mut b = Bench::new();
        let f = [0xC0, 0x01, b'x', b'y', 0xC0];
        b.core.app_kiss(b.at(0.0), &f);
        b.mdm(60.0, &["PENDING"]);
        assert_eq!(b.core.state(), State::Answering);
    }

    #[test]
    fn x3_reconnect_clears_the_session() {
        // Baseline D2 on VARA: VarAC reconnected while the mux still said Disconnecting; with
        // F5 the left-over "DISCONNECT sent" would have answered the next DISCONNECT locally.
        let mut b = Bench::new();
        b.connect();
        b.mdm(10.0, &["BUFFER 0"]);
        b.app(20.0, "DISCONNECT");
        assert_eq!(b.core.state(), State::Disconnecting);
        let out = b.core.app_cmd_reset(b.at(30.0));
        assert!(has(&out, |e| matches!(e, Event::SessionReset { state: State::Disconnecting })));
        assert_eq!(b.core.state(), State::Idle);
        assert_eq!(b.core.status(b.at(30.0)).link, None);
        // The next session's DISCONNECT goes to the modem.
        b.connect();
        assert_eq!(to_modem(&b.app(60.0, "DISCONNECT")), ["DISCONNECT"]);
        // A reconnect while idle changes nothing.
        b.mdm(65.0, &["DISCONNECTED"]);
        assert!(b.core.app_cmd_reset(b.at(70.0)).is_empty());
    }

    #[test]
    fn x4_watchdog_waits_while_data_drains() {
        // Baseline D3 on VARA: DISCONNECT before the first BUFFER, then 5 min of sending.
        let mut b = Bench::with(Fixups { hold_disconnect_secs: 0.0, ..Fixups::default() });
        vara(&mut b);
        b.connect();
        b.core.app_data(b.at(10.0), &[b'x'; 2007]);
        assert_eq!(to_modem(&b.app(15.0, "DISCONNECT")), ["DISCONNECT"]);
        let mut q: u64 = 1964;
        let mut t = 18.0;
        while q > 0 {
            b.mdm(t, &[&format!("BUFFER {q}"), "BITRATE (4)  88 bps TX", "PTT ON"]);
            b.mdm(t + 5.0, &["PTT OFF"]);
            assert!(b.tick(t + 5.5).is_empty(), "watchdog fired at {t} s while draining");
            q = q.saturating_sub(43);
            t += 6.0;
        }
        assert!(t > 15.0 + 150.0, "the drain outlasts one watchdog period");
        b.mdm(t, &["BUFFER 0"]);
        let out = b.mdm(t + 5.0, &["PTT OFF", "DISCONNECTED"]);
        assert_eq!(to_app(&out), ["PTT OFF", "DISCONNECTED"]);
        // Once nothing is moving, it fires as before.
        b.connect();
        b.app(t + 20.0, "DISCONNECT");
        assert!(has(&b.tick(t + 170.0), |e| *e == Event::WatchdogFired));
    }

    #[test]
    fn x5_abort_fallback_outlasts_varas_abort() {
        // Baseline D7 on VARA: DISCONNECTED 13.6 s after ABORT.
        let mut b = Bench::new();
        b.connect();
        b.app(20.0, "ABORT");
        b.mdm(20.1, &["OK"]);
        assert!(b.tick(33.6).is_empty());
        assert_eq!(to_app(&b.mdm(33.6, &["DISCONNECTED"])), ["DISCONNECTED"]);
    }

    #[test]
    fn x7_data2g_and_unknown_modems_are_not_mercury() {
        assert_eq!(Modem::from_version("VARA version 4.9.0 registered"), Modem::Mercury);
        assert_eq!(Modem::from_version("VERSION VARA HF v4.9.2"), Modem::Vara);
        assert_eq!(Modem::from_version("VERSION Data2G 0.4.1"), Modem::Data2G);
        assert_eq!(Modem::from_version("VERSION SomethingElse 1.0"), Modem::Other);
    }

    /// VarAC's startup against Data2G, which answers `VERSION Data2G …` (F22: VARA's wording).
    fn data2g(b: &mut Bench) {
        startup_answer(b, "VERSION Data2G 0.4.1", "VERSION VARA HF v4.9.3");
        assert_eq!(b.core.status(b.at(0.7)).modem, Modem::Data2G);
    }

    #[test]
    fn x7_no_listen_mode_check_on_data2g() {
        let mut b = Bench::new();
        data2g(&mut b);
        assert!(b.core.links[0].mode_check_at.is_none(), "F14 check cancelled once Data2G answers");
        assert!(to_modem(&b.tick(5.0)).is_empty(), "no MODE query to Data2G");
        // A bandwidth change doesn't start one either.
        b.app(6.0, "BW2300");
        assert!(to_modem(&b.tick(10.0)).is_empty());
        // Data2G's own `MODE <submode>` after PTT ON goes to VarAC and isn't a listen mode.
        let out = b.mdm(11.0, &["PTT ON", "MODE MFSK8"]);
        assert_eq!(to_app(&out), ["PTT ON", "MODE MFSK8"]);
        assert!(b.core.status(b.at(11.1)).listen_mode.is_none());
    }

    #[test]
    fn x7_no_frame_count_or_broadcast_warning_on_data2g() {
        let mut b = Bench::new();
        data2g(&mut b);
        b.connect();
        b.core.app_data(b.at(10.0), &[b'x'; 47]);
        let out = b.mdm(12.0, &["BITRATE (4)  88 bps TX", "PTT ON"]);
        assert_eq!(no_br(&out), ["PTT ON"], "no F16 estimate on Data2G");
        let mut f = vec![0xC0, 0x00];
        f.extend(vec![b'x'; 200]);
        f.push(0xC0);
        let out = b.core.app_kiss(b.at(20.0), &f);
        assert!(!has(&out, |e| matches!(e, Event::BroadcastTooLong { .. })));
    }

    #[test]
    fn x7_status_json_keeps_the_address_and_the_type_apart() {
        let b = Bench::new();
        let v = serde_json::to_value(b.core.status(b.at(0.0))).unwrap();
        assert_eq!(v["modem_type"], "Unknown");
        assert!(v.get("modem").is_none(), "`modem` is the instance's address");
    }

    #[test]
    fn varac_gone_mid_session_aborts_and_stops_listening() {
        let mut b = Bench::with(Fixups { listen_off_when_app_gone: true, ..Fixups::default() });
        b.open_modem(0.0);
        b.connect();
        b.mdm(15.0, &["BUFFER 0"]);
        let out = b.core.app_cmd_closed(b.at(20.0));
        assert!(has(&out, |e| matches!(e, Event::AppGone { state: State::Connected, cmd: "DISCONNECT" })));
        assert_eq!(to_modem(&out), ["DISCONNECT", "LISTEN OFF"]);
        assert_eq!(b.core.state(), State::Disconnecting);
        // The modem's replies go nowhere, and the session ends when it says so.
        b.mdm(20.5, &["OK", "OK"]);
        b.mdm(22.0, &["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
        // VarAC comes back: nothing left over.
        assert!(b.core.app_cmd_reset(b.at(30.0)).is_empty());
    }

    /// X8, 2026-12-05 run 2 on VARA: VarAC wrote a 2 kB message in 209 B pieces, each ~2 s
    /// after the modem's BUFFER 0. The DISCONNECT went out at the first BUFFER 0 and F4
    /// dropped the next piece. Now the hold lasts until VarAC stops writing.
    #[test]
    fn x8_hold_lasts_while_varac_writes_in_pieces() {
        let mut b = Bench::new();
        vara(&mut b);
        b.connect();
        b.core.app_data(b.at(10.0), &[b'x'; 209]);
        b.mdm(17.7, &["BUFFER 166"]);
        let out = b.app(20.0, "DISCONNECT");
        assert!(to_modem(&out).is_empty());
        assert_eq!(to_app(&out), ["OK"]);
        b.mdm(25.0, &["BUFFER 80"]);
        assert!(to_modem(&b.mdm(39.0, &["BUFFER 0"])).is_empty());
        // VarAC's next piece, 2 s after BUFFER 0: forwarded, and the hold goes on.
        let out = b.core.app_data(b.at(41.0), &[b'y'; 209]);
        assert!(out.iter().any(|o| matches!(o, Out::ToModem(_, Port::Data, d) if d.len() == 209)));
        assert!(to_modem(&b.tick(46.0)).is_empty(), "no DISCONNECT while the piece is unreported");
        b.mdm(48.7, &["BUFFER 166"]);
        assert!(to_modem(&b.tick(56.1)).is_empty());
        b.mdm(70.0, &["BUFFER 0"]);
        assert!(to_modem(&b.tick(74.9)).is_empty());
        let out = b.tick(75.0);
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        assert!(!has(&out, |e| matches!(e, Event::IdleDataDropped { .. })));
    }

    /// X8, 2026-12-05 run 1 on VARA: VarAC's 6 B "is typing" notice was still going out when
    /// Disconnect was pressed, so its DISCONNECT came before the message (2006 B, written
    /// after the modem's BUFFER 0). It went straight to the modem and F4 dropped the message.
    #[test]
    fn x8_disconnect_before_the_modem_reports_the_data() {
        let mut b = Bench::new();
        vara(&mut b);
        b.connect();
        b.mdm(15.0, &["BUFFER 0"]);
        b.core.app_data(b.at(20.0), b"&IT&");
        let out = b.app(22.0, "DISCONNECT");
        assert!(to_modem(&out).is_empty(), "held: the modem hasn't reported VarAC's last data");
        assert!(has(&out, |e| matches!(e, Event::DisconnectHeld { queued: 0 })));
        b.mdm(27.8, &["BUFFER 0"]);
        let out = b.core.app_data(b.at(29.5), &[b'z'; 2006]);
        assert!(out.iter().any(|o| matches!(o, Out::ToModem(_, Port::Data, d) if d.len() == 2006)));
        b.mdm(37.0, &["BUFFER 1964"]);
        b.mdm(300.0, &["BUFFER 0"]);
        assert_eq!(to_modem(&b.tick(305.0)), ["DISCONNECT"]);
    }

    /// X8: a modem that never reports BUFFER for VarAC's last write doesn't hold the
    /// DISCONNECT for the full hold time.
    #[test]
    fn x8_no_report_releases_after_the_wait() {
        let mut b = Bench::new();
        b.connect();
        b.mdm(15.0, &["BUFFER 0"]);
        b.core.app_data(b.at(20.0), b"73");
        b.app(21.0, "DISCONNECT");
        assert!(to_modem(&b.tick(35.9)).is_empty());
        let out = b.tick(36.0);
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        assert!(has(&out, |e| *e == Event::DisconnectReleased { reason: "no BUFFER report from the modem" }));
    }

    /// X8: nothing written and nothing queued: DISCONNECT goes straight out, as before.
    #[test]
    fn x8_nothing_pending_disconnects_at_once() {
        let mut b = Bench::new();
        b.connect();
        b.core.app_data(b.at(10.0), b"73");
        b.mdm(18.0, &["BUFFER 0"]);
        assert_eq!(to_modem(&b.app(30.0, "DISCONNECT")), ["DISCONNECT"]);
    }

    /// X9, 2026-12-05 test 5: N1CALL's VarAC closed mid-transfer and the mux sent ABORT; the
    /// other station's VARA only gave up 60 s later. Now a DISCONNECT, held while data is
    /// queued, and an ABORT from the watchdog if the modem never closes the link.
    #[test]
    fn x9_varac_gone_with_data_queued_disconnects_after_the_drain() {
        let mut b = Bench::new();
        vara(&mut b);
        b.connect();
        b.core.app_data(b.at(10.0), &[b'x'; 73]);
        b.mdm(17.0, &["BUFFER 30"]);
        let out = b.core.app_cmd_closed(b.at(20.0));
        assert!(has(&out, |e| matches!(e, Event::AppGone { cmd: "DISCONNECT", .. })));
        assert_eq!(to_modem(&out), ["LISTEN OFF"], "DISCONNECT held while 30 B are queued");
        b.mdm(23.0, &["BUFFER 0"]);
        assert_eq!(to_modem(&b.tick(28.0)), ["DISCONNECT"]);
        // The modem never closes: the watchdog aborts, as VarAC can't.
        let out = b.tick(28.0 + 150.0);
        assert!(has(&out, |e| *e == Event::WatchdogFired));
        assert_eq!(to_modem(&out), ["ABORT"]);
    }

    #[test]
    fn x9_varac_gone_while_calling_aborts() {
        let mut b = Bench::new();
        b.app(0.0, "CONNECT N0CALL N1CALL");
        let out = b.core.app_cmd_closed(b.at(3.0));
        assert!(has(&out, |e| matches!(e, Event::AppGone { state: State::Calling, cmd: "ABORT" })));
        assert_eq!(to_modem(&out), ["ABORT", "LISTEN OFF"]);
    }

    #[test]
    fn varac_gone_while_idle_only_stops_listening() {
        let mut b = Bench::with(Fixups { listen_off_when_app_gone: true, ..Fixups::default() });
        b.core.modem_cmd_opened(0, b.at(0.0));
        let out = b.core.app_cmd_closed(b.at(1.0));
        assert_eq!(to_modem(&out), ["LISTEN OFF"]);
        assert!(to_app(&b.mdm(1.1, &["OK"])).is_empty(), "its OK is ours");
        // F18 off: nothing at all.
        let mut b = Bench::with(Fixups { listen_off_when_app_gone: false, ..Fixups::default() });
        b.core.modem_cmd_opened(0, b.at(0.0));
        assert!(b.core.app_cmd_closed(b.at(1.0)).is_empty());
        assert_eq!(to_modem(&b.core.modem_cmd_opened(0, b.at(1.0))), ["VERSION"], "only the version question");
    }

    #[test]
    fn tx_modem_version_asked_and_kept_from_varac() {
        let mut b = Bench::with(Fixups::default());
        assert!(to_modem(&b.core.modem_cmd_opened(0, b.at(0.0))).contains(&"VERSION".to_string()));
        // The mux's question: the answer is noted, not passed to VarAC.
        let out = b.mdm(0.1, &["VERSION VARA HF v4.9.3"]);
        assert!(to_app(&out).is_empty(), "{out:?}");
        assert_eq!(b.core.status(b.at(0.2)).modems[0].version.as_deref(), Some("VERSION VARA HF v4.9.3"));
        // VarAC's own question is answered as before.
        b.app(1.0, "VERSION");
        assert_eq!(to_app(&b.mdm(1.1, &["VERSION VARA HF v4.9.3"])), ["VERSION VARA HF v4.9.3"]);
        // Both at once: one answer each way, VarAC's first.
        b.core.modem_cmd_closed(0, b.at(2.0));
        b.core.modem_cmd_opened(0, b.at(3.0));
        b.app(3.01, "VERSION");
        assert_eq!(to_app(&b.mdm(3.1, &["VERSION VARA HF v4.9.3"])), ["VERSION VARA HF v4.9.3"]);
        assert!(to_app(&b.mdm(3.2, &["VERSION VARA HF v4.9.3"])).is_empty());
        // A late answer, after the mux stopped waiting, goes to VarAC.
        b.core.modem_cmd_closed(0, b.at(4.0));
        b.core.modem_cmd_opened(0, b.at(5.0));
        assert_eq!(to_app(&b.mdm(60.0, &["VERSION VARA HF v4.9.3"])), ["VERSION VARA HF v4.9.3"]);
    }

    #[test]
    fn modem_up_before_varac_is_told_to_stop_listening() {
        let mut b = Bench::with(Fixups { listen_off_when_app_gone: true, ..Fixups::default() });
        assert_eq!(to_modem(&b.core.modem_cmd_opened(0, b.at(0.0))), ["LISTEN OFF", "VERSION"]);
    }


    // ------------------------------------------------------------------ phase 1: several modems

    /// A station with VARA (0, the TX modem) and Mercury (1), both connected, VarAC connected.
    fn two_modems() -> Bench {
        let fx = Fixups { broadcast_mode: -1, ..Fixups::default() };
        let specs = vec![
            ModemSpec { name: "VARA".into(), modem: Some(Modem::Vara), fx: fx.clone(), listen: false },
            ModemSpec { name: "Mercury".into(), modem: Some(Modem::Mercury), fx: fx.clone(), listen: false },
        ];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        let t = b.at(0.0);
        b.core.modem_cmd_opened(0, t);
        b.core.modem_cmd_opened(1, t);
        b.core.modem_cmd(0, b.at(0.01), b"OK\r");
        b.core.modem_cmd(1, b.at(0.01), b"OK\r");
        b.core.app_cmd_reset(b.at(0.1));
        b
    }
    fn to_modem_n(out: &[Out], m: usize) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Out::ToModem(i, Port::Cmd, b) if *i == m => Some(text(b)),
                _ => None,
            })
            .collect()
    }
    fn mdm_n(b: &mut Bench, m: usize, s: f64, lines: &[&str]) -> Vec<Out> {
        let t = b.at(s);
        let bytes: String = lines.iter().map(|l| format!("{l}\r")).collect();
        b.core.modem_cmd(m, t, bytes.as_bytes())
    }

    #[test]
    fn p1_modem_up_without_varac_is_kept_quiet_and_asked_its_version() {
        let fx = Fixups::default();
        let specs = vec![
            ModemSpec { name: "VARA".into(), modem: Some(Modem::Vara), fx: fx.clone(), listen: false },
            ModemSpec { name: "Mercury".into(), modem: Some(Modem::Mercury), fx: fx.clone(), listen: false },
        ];
        let mut c = Core::with_modems(fx, specs, 0);
        let t = Instant::now();
        // Every modem is asked its version, the TX modem too.
        assert_eq!(to_modem_n(&c.modem_cmd_opened(0, t), 0), ["LISTEN OFF", "VERSION"]);
        assert_eq!(to_modem_n(&c.modem_cmd_opened(1, t), 1), ["LISTEN OFF", "VERSION"]);
        // Mercury's answer goes to the status page, not to VarAC.
        let out = c.modem_cmd(1, t, b"OK\rVARA version 4.9.0 registered\r");
        assert!(to_app(&out).is_empty());
        assert_eq!(c.status(t).modems[1].version.as_deref(), Some("VARA version 4.9.0 registered"));
    }

    #[test]
    fn p1_setup_goes_to_every_modem_and_listen_only_to_the_tx_modem() {
        let mut b = two_modems();
        let out = b.app(1.0, "MYCALL N0CALL");
        assert_eq!(to_modem_n(&out, 0), ["MYCALL N0CALL"]);
        assert_eq!(to_modem_n(&out, 1), ["MYCALL N0CALL", "LISTEN OFF"], "LISTEN OFF repeated");
        let out = b.app(1.05, "LISTEN CQ");
        assert_eq!(to_modem_n(&out, 0), ["LISTEN CQ"]);
        assert_eq!(to_modem_n(&out, 1), ["LISTEN CQ", "LISTEN OFF"], "LISTEN OFF repeated");
        // Only the TX modem's reply reaches VarAC.
        assert_eq!(to_app(&mdm_n(&mut b, 0, 1.1, &["OK"])), ["OK"]);
        assert!(to_app(&mdm_n(&mut b, 1, 1.1, &["OK"])).is_empty());
        let out = b.app(2.0, "LISTEN ON");
        assert_eq!(to_modem_n(&out, 0), ["LISTEN ON"]);
        assert!(to_modem_n(&out, 1).is_empty(), "Mercury stays at LISTEN OFF");
        // A setting Mercury rejects is logged, not shown to VarAC.
        let out = b.app(3.0, "CHAT ON");
        assert_eq!(to_modem_n(&out, 1), ["CHAT ON", "LISTEN OFF"], "K3");
        assert!(to_app(&mdm_n(&mut b, 1, 3.1, &["WRONG"])).is_empty());
        // VERSION: the TX modem only.
        let out = b.app(4.0, "VERSION");
        assert_eq!(to_modem_n(&out, 0), ["VERSION"]);
        assert!(to_modem_n(&out, 1).is_empty());
    }

    #[test]
    fn p1_busy_and_ptt_combined_over_the_modems() {
        let mut b = two_modems();
        assert_eq!(to_app(&mdm_n(&mut b, 0, 1.0, &["BUSY ON"])), ["BUSY ON"]);
        assert!(to_app(&mdm_n(&mut b, 1, 1.5, &["BUSY ON"])).is_empty(), "already on");
        assert!(to_app(&mdm_n(&mut b, 0, 2.0, &["BUSY OFF"])).is_empty(), "Mercury still busy");
        assert_eq!(to_app(&mdm_n(&mut b, 1, 2.5, &["BUSY OFF"])), ["BUSY OFF"]);
        // PTT from a modem that isn't the TX modem still keys the radio (3.5).
        assert_eq!(to_app(&mdm_n(&mut b, 1, 3.0, &["PTT ON"])), ["PTT ON"]);
        assert_eq!(to_app(&mdm_n(&mut b, 1, 4.0, &["PTT OFF"])), ["PTT OFF"]);
        // A modem whose link drops while busy stops counting.
        mdm_n(&mut b, 1, 5.0, &["BUSY ON"]);
        let out = b.core.modem_cmd_closed(1, b.at(6.0));
        assert_eq!(to_app(&out), ["BUSY OFF"]);
    }

    #[test]
    fn p1_second_modem_keying_is_aborted() {
        let mut b = two_modems();
        mdm_n(&mut b, 0, 1.0, &["PTT ON"]);
        let out = mdm_n(&mut b, 1, 1.2, &["PTT ON"]);
        assert!(has(&out, |e| matches!(e, Event::SecondModemKeyed { modem } if modem == "Mercury")));
        assert_eq!(to_modem_n(&out, 1), ["ABORT"]);
        assert!(to_app(&out).is_empty(), "PTT is already on");
        assert!(to_app(&mdm_n(&mut b, 1, 1.5, &["PTT OFF"])).is_empty(), "VARA still keyed");
        assert_eq!(to_app(&mdm_n(&mut b, 0, 2.0, &["PTT OFF"])), ["PTT OFF"]);
    }

    #[test]
    fn p1_ptt_stuck_is_released() {
        let mut b = two_modems();
        mdm_n(&mut b, 1, 10.0, &["PTT ON"]);
        assert_eq!(b.core.next_deadline(), Some(b.at(130.0)));
        let out = b.tick(130.0);
        assert!(has(&out, |e| matches!(e, Event::PttStuck { secs: 120 })));
        assert_eq!(to_app(&out), ["PTT OFF"]);
        assert!(to_app(&mdm_n(&mut b, 1, 140.0, &["PTT OFF"])).is_empty());
    }

    #[test]
    fn p1_session_on_the_tx_modem_only() {
        let mut b = two_modems();
        let out = b.app(1.0, "CONNECT N0CALL N1CALL");
        assert_eq!(to_modem_n(&out, 0), ["CONNECT N0CALL N1CALL"]);
        assert!(to_modem_n(&out, 1).is_empty());
        // The other modem's lines only go to the log.
        assert!(to_app(&mdm_n(&mut b, 1, 2.0, &["SN 5.0", "BITRATE (3) 321 BPS", "IAMALIVE"])).is_empty());
        let out = mdm_n(&mut b, 1, 2.5, &["PENDING"]);
        assert!(has(&out, |e| matches!(e, Event::CallOnOtherModem { .. })));
        assert_eq!(to_modem_n(&out, 1), ["ABORT", "LISTEN OFF"], "the call is refused");
        assert!(to_app(&out).is_empty());
        assert_eq!(b.core.state(), State::Calling);
        assert_eq!(to_app(&mdm_n(&mut b, 0, 9.0, &["CONNECTED N0CALL N1CALL 500"])), ["CONNECTED N0CALL N1CALL 500"]);
        // Data both ways only with the session modem.
        let out = b.core.app_data(b.at(10.0), b"\x00\x02hi");
        assert!(out.iter().any(|o| matches!(o, Out::ToModem(0, Port::Data, _))));
        assert!(b.core.modem_data(1, b.at(11.0), b"\x00\x02xx").is_empty());
        assert!(!b.core.modem_data(0, b.at(11.0), b"\x00\x02ok").is_empty());
        assert!(b.core.status(b.at(11.0)).modems[0].session);
    }

    #[test]
    fn p1_kiss_to_and_from_the_tx_modem() {
        let mut b = two_modems();
        let out = b.core.app_kiss(b.at(1.0), &[0xC0, 0x00, b'x', 0xC0]);
        assert!(out.iter().any(|o| matches!(o, Out::ToModem(0, Port::Kiss, _))));
        assert!(!out.iter().any(|o| matches!(o, Out::ToModem(1, _, _))));
        assert!(b.core.modem_kiss(1, b.at(2.0), &[0xC0, 0x00, b'y', 0xC0]).is_empty());
        assert_eq!(b.core.modem_kiss(0, b.at(2.0), &[0xC0, 0x00, b'z', 0xC0]).len(), 1);
    }

    #[test]
    fn p1_tx_modem_switch_when_idle_moves_the_listening() {
        let mut b = two_modems();
        assert!(!b.core.status(b.at(0.5)).modems[0].listening, "no LISTEN ON from VarAC yet");
        b.app(1.0, "LISTEN ON");
        mdm_n(&mut b, 1, 1.5, &["SN 12.5"]);
        let st = b.core.status(b.at(1.6));
        assert!(st.modems[0].listening && !st.modems[1].listening, "only the TX modem listens");
        assert_eq!(st.modems[1].sn, Some(12.5), "each modem's own SN");
        assert!(st.modems[1].rx_ago.unwrap() < 0.2);
        let out = b.core.set_tx_modem(b.at(2.0), "mercury").unwrap();
        let st = b.core.status(b.at(2.0));
        assert!(!st.modems[0].listening && st.modems[1].listening);
        assert!(has(&out, |e| matches!(e, Event::TxModemChanged { .. })));
        assert_eq!(to_modem_n(&out, 0), ["LISTEN OFF"]);
        assert_eq!(to_modem_n(&out, 1), ["LISTEN ON"]);
        // Both replies are ours.
        assert!(to_app(&mdm_n(&mut b, 0, 2.1, &["OK"])).is_empty());
        assert!(to_app(&mdm_n(&mut b, 1, 2.1, &["OK"])).is_empty());
        assert_eq!(to_modem_n(&b.app(3.0, "CONNECT N0CALL N1CALL"), 1), ["CONNECT N0CALL N1CALL"]);
        assert!(b.core.set_tx_modem(b.at(4.0), "Data2G").is_err());
    }

    #[test]
    fn p1_tx_modem_switch_during_a_session_waits_for_its_end() {
        let mut b = two_modems();
        b.app(1.0, "LISTEN ON");
        b.app(2.0, "CONNECT N0CALL N1CALL");
        mdm_n(&mut b, 0, 9.0, &["CONNECTED N0CALL N1CALL 500"]);
        let out = b.core.set_tx_modem(b.at(10.0), "Mercury").unwrap();
        assert!(has(&out, |e| matches!(e, Event::TxModemPending { .. })));
        assert!(to_modem_n(&out, 0).is_empty() && to_modem_n(&out, 1).is_empty());
        let st = b.core.status(b.at(10.0));
        assert!(st.modems[0].tx && !st.modems[0].pending_tx);
        assert!(!st.modems[1].tx && st.modems[1].pending_tx, "shown as the next TX modem");
        mdm_n(&mut b, 0, 20.0, &["BUFFER 0"]);
        b.app(21.0, "DISCONNECT");
        let out = mdm_n(&mut b, 0, 28.0, &["DISCONNECTED"]);
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert!(has(&out, |e| matches!(e, Event::TxModemChanged { .. })));
        assert_eq!(to_modem_n(&out, 1), ["LISTEN ON"]);
        assert!(b.core.status(b.at(28.0)).modems[1].tx);
        assert!(!b.core.status(b.at(28.0)).modems[1].pending_tx);
    }

    #[test]
    fn p1_a_modem_that_reconnects_gets_varacs_setup() {
        let mut b = two_modems();
        for c in ["MYCALL N0CALL", "LISTEN ON", "BW500", "CHAT ON", "BW2300"] {
            b.app(1.0, c);
        }
        b.core.modem_cmd_closed(1, b.at(5.0));
        let out = b.core.modem_cmd_opened(1, b.at(8.0));
        // Latest bandwidth, no LISTEN ON for a modem that isn't TX, then its LISTEN OFF.
        assert_eq!(to_modem_n(&out, 1), ["MYCALL N0CALL", "BW2300", "CHAT ON", "LISTEN OFF", "VERSION"]);
        assert!(has(&out, |e| matches!(e, Event::SetupReplayed { lines: 3, .. })));
        // The TX modem coming back gets LISTEN ON again; its replies don't reach VarAC.
        b.core.modem_cmd_closed(0, b.at(9.0));
        let out = b.core.modem_cmd_opened(0, b.at(12.0));
        assert_eq!(to_modem_n(&out, 0), ["MYCALL N0CALL", "LISTEN ON", "BW2300", "CHAT ON", "VERSION"]);
        assert!(to_app(&mdm_n(&mut b, 0, 12.1, &["OK", "OK", "OK", "OK", "VERSION VARA HF v4.9.3"])).is_empty());
        // While the TX modem is down, VarAC's setup is answered by the mux.
        b.core.modem_cmd_closed(0, b.at(13.0));
        assert_eq!(to_app(&b.app(14.0, "BW500")), ["OK"]);
    }

    #[test]
    fn call_on_a_modem_that_is_not_connected_ends_at_once() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        b.core.modem_cmd_closed(0, b.at(2.0));
        for s in [3.0, 6.0] {
            let out = b.app(s, "CONNECT N0CALL N1CALL");
            assert_eq!(to_app(&out), ["OK"]);
            assert!(to_app(&b.tick(s + 1.9)).is_empty(), "not at once: VarAC's button would stay on DISCONNECT");
            assert_eq!(to_app(&b.tick(s + 2.0)), ["DISCONNECTED"]);
            assert!(to_app(&b.tick(s + 2.1)).is_empty(), "once");
            assert!(to_modem(&out).is_empty(), "nothing sent, and the other modem keeps listening");
            assert!(has(&out, |e| matches!(e, Event::CallNotSent { modem } if modem == "VARA")));
            assert_eq!(b.core.state(), State::Idle);
        }
        assert_eq!(tm_listening(&b, 8.2), [false, true]);
        // Disconnect pressed within the 2 s: answered at once, and only once.
        b.app(9.0, "CONNECT N0CALL N1CALL");
        assert_eq!(to_app(&b.app(9.5, "DISCONNECT")), ["OK", "DISCONNECTED"]);
        assert!(to_app(&b.tick(11.5)).is_empty());
        // The other modem still answers a call within the 2 s; VarAC's own ends first.
        b.app(12.0, "CONNECT N0CALL N1CALL");
        assert_eq!(to_app(&mdm_n(&mut b, 1, 12.5, &["PENDING"])), ["DISCONNECTED", "PENDING"]);
        assert_eq!(b.core.state(), State::Answering);
        mdm_n(&mut b, 1, 13.0, &["CANCELPENDING"]);
        // The first modem calls again once it is back.
        b.core.modem_cmd_opened(0, b.at(20.0));
        let out = b.app(21.0, "CONNECT N0CALL N1CALL");
        assert!(to_modem_n(&out, 0).contains(&"CONNECT N0CALL N1CALL".to_string()));
        assert_eq!(b.core.state(), State::Calling);
    }

    #[test]
    fn disconnect_and_abort_are_answered_while_the_modem_is_not_connected() {
        for cmd in ["DISCONNECT", "ABORT"] {
            let mut b = trimode_bench();
            b.app(1.0, "LISTEN ON");
            b.core.modem_cmd_closed(0, b.at(2.0));
            let out = b.app(3.0, cmd);
            assert_eq!(to_app(&out), ["OK", "DISCONNECTED"], "{cmd}");
            assert!(to_modem(&out).is_empty(), "{cmd}");
            assert_eq!(b.core.state(), State::Idle);
            assert_eq!(tm_listening(&b, 3.1), [false, true]);
        }
    }

    #[test]
    fn call_before_the_only_modem_ever_connected_ends_at_once() {
        let mut b = Bench { core: Core::new(Fixups::default()), t0: Instant::now() };
        b.core.app_cmd_reset(b.at(0.0));
        let out = b.app(1.0, "CONNECT N0CALL N1CALL");
        assert_eq!(to_app(&out), ["OK"]);
        assert!(to_modem(&out).is_empty());
        assert_eq!(b.core.state(), State::Idle);
        assert_eq!(b.core.next_deadline(), Some(b.at(3.0)));
        assert_eq!(to_app(&b.tick(3.0)), ["DISCONNECTED"]);
    }

    #[test]
    fn p1_session_modem_dropping_tells_varac() {
        let mut b = two_modems();
        b.app(1.0, "CONNECT N0CALL N1CALL");
        mdm_n(&mut b, 0, 9.0, &["CONNECTED N0CALL N1CALL 500"]);
        let out = b.core.modem_cmd_closed(0, b.at(20.0));
        assert!(has(&out, |e| matches!(e, Event::SessionModemLost { .. })));
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
    }

    #[test]
    fn p1_varac_leaving_quiets_every_modem() {
        let mut b = two_modems();
        let out = b.core.app_cmd_closed(b.at(1.0));
        assert_eq!(to_modem_n(&out, 0), ["LISTEN OFF"]);
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"]);
    }

    #[test]
    fn x6_no_broadcast_length_warning_on_vara() {
        // Baseline E2 on VARA: 150 characters went out in 4 frames, byte-exact.
        let mut b = Bench::new();
        vara(&mut b);
        let mut f = vec![0xC0, 0x01];
        f.extend(vec![b'x'; 18 + 150]);
        f.push(0xC0);
        let out = b.core.app_kiss(b.at(1.0), &f);
        assert!(has(&out, |e| matches!(e, Event::Broadcast { bytes: 168 })));
        assert!(!has(&out, |e| matches!(e, Event::BroadcastTooLong { .. })));
    }

    // ------------------------------------------------------------------ phase 3: Trimode

    /// VARA (TX) and Mercury, both listening (phase 3), VarAC connected with MYCALL and LISTEN ON.
    fn trimode_bench() -> Bench {
        let fx = Fixups { broadcast_mode: -1, ..Fixups::default() };
        let specs = vec![
            ModemSpec { name: "VARA".into(), modem: Some(Modem::Vara), fx: fx.clone(), listen: true },
            ModemSpec { name: "Mercury".into(), modem: Some(Modem::Mercury), fx: fx.clone(), listen: true },
        ];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        let t = b.at(0.0);
        b.core.modem_cmd_opened(0, t);
        b.core.modem_cmd_opened(1, t);
        // Replies to the multiplexer's own LISTEN OFF (no VarAC yet) and VERSION.
        mdm_n(&mut b, 0, 0.01, &["OK"]);
        mdm_n(&mut b, 1, 0.01, &["OK", "VARA version 4.9.0 registered"]);
        b.core.app_cmd_reset(b.at(0.1));
        b.app(0.2, "MYCALL N0CALL");
        mdm_n(&mut b, 0, 0.21, &["OK"]);
        mdm_n(&mut b, 1, 0.21, &["OK"]);
        b
    }
    fn tm_listening(b: &Bench, s: f64) -> Vec<bool> {
        b.core.status(b.at(s)).modems.iter().map(|m| m.listening).collect()
    }

    #[test]
    fn p3_every_modem_listens_when_varac_says_listen_on() {
        let mut b = trimode_bench();
        assert_eq!(tm_listening(&b, 0.3), [false, false], "no LISTEN ON from VarAC yet");
        let out = b.app(1.0, "LISTEN ON");
        assert_eq!(to_modem_n(&out, 0), ["LISTEN ON"], "VarAC's own, to the TX modem");
        assert_eq!(to_modem_n(&out, 1), ["LISTEN ON"], "the other modem listens too");
        assert_eq!(tm_listening(&b, 1.0), [true, true]);
        // Only the TX modem's reply reaches VarAC.
        assert_eq!(to_app(&mdm_n(&mut b, 0, 1.1, &["OK"])), ["OK"]);
        assert!(to_app(&mdm_n(&mut b, 1, 1.1, &["OK"])).is_empty());
        // VarAC's LISTEN OFF: every modem stops.
        let out = b.app(2.0, "LISTEN OFF");
        assert_eq!(to_modem_n(&out, 0), ["LISTEN OFF"]);
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"]);
    }

    #[test]
    fn p3_a_call_on_the_other_modem_takes_the_session() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        let out = mdm_n(&mut b, 1, 5.0, &["SN 17.8", "PENDING"]);
        assert!(has(&out, |e| matches!(e, Event::CallTaken { tx: false, .. })));
        assert_eq!(to_modem_n(&out, 0), ["LISTEN OFF"], "the TX modem stops listening at once");
        assert!(to_modem_n(&out, 1).is_empty(), "the answering modem is left alone");
        assert_eq!(to_app(&out), ["SN 17.8", "PENDING"]);
        assert_eq!(b.core.state(), State::Answering);
        // Its PTT keys the radio; the session's lines come from it.
        assert_eq!(to_app(&mdm_n(&mut b, 1, 5.5, &["PTT ON"])), ["PTT ON"]);
        mdm_n(&mut b, 1, 9.0, &["PTT OFF"]);
        let out = mdm_n(&mut b, 1, 14.0, &["CONNECTED N1CALL N0CALL 500"]);
        assert_eq!(to_app(&out), ["CONNECTED N1CALL N0CALL 500"]);
        let st = b.core.status(b.at(14.0));
        assert!(st.modems[1].session && st.modems[0].tx && !st.modems[0].session);
        // Data both ways goes to and from the session modem.
        let out = b.core.app_data(b.at(15.0), b"\x00\x02hi");
        assert!(out.iter().any(|o| matches!(o, Out::ToModem(1, Port::Data, _))));
        assert!(!b.core.modem_data(1, b.at(16.0), b"\x00\x02ok").is_empty());
        assert!(b.core.modem_data(0, b.at(16.0), b"\x00\x02xx").is_empty());
        // A second call, on VARA, during the session is refused and VarAC doesn't see it.
        let out = mdm_n(&mut b, 0, 20.0, &["PENDING"]);
        assert!(to_app(&out).is_empty());
        assert_eq!(to_modem_n(&out, 0), ["ABORT", "LISTEN OFF"]);
        // DISCONNECT goes to the session modem (once it has sent VarAC's data: F3/X8).
        mdm_n(&mut b, 1, 25.0, &["BUFFER 0"]);
        assert_eq!(to_modem_n(&b.app(30.0, "DISCONNECT"), 1), ["DISCONNECT"]);
        let out = mdm_n(&mut b, 1, 35.0, &["DISCONNECTED"]);
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
        assert!(to_modem_n(&out, 0).is_empty(), "guard time: not yet");
        // After the guard time both listen again; the next call goes out on the TX modem.
        let out = b.core.tick(b.at(38.1));
        assert_eq!(to_modem_n(&out, 0), ["LISTEN ON"]);
        assert_eq!(tm_listening(&b, 38.1), [true, true]);
        assert_eq!(to_modem_n(&b.app(40.0, "CONNECT N0CALL N1CALL"), 0), ["CONNECT N0CALL N1CALL"]);
    }

    /// VARA and Data2G (TX), both listening (phase 3), VarAC connected with MYCALL and LISTEN ON
    /// at 1 s: the bench of item 3 (2026-12-12), N0CALL with Data2G picked.
    fn vara_data2g_bench() -> Bench {
        let fx = Fixups { broadcast_mode: -1, data2g_snr: false, ..Fixups::default() };
        let specs = vec![
            ModemSpec { name: "VARA".into(), modem: Some(Modem::Vara), fx: fx.clone(), listen: true },
            ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true },
        ];
        let mut b = Bench { core: Core::with_modems(fx, specs, 1), t0: Instant::now() };
        let t = b.at(0.0);
        b.core.modem_cmd_opened(0, t);
        b.core.modem_cmd_opened(1, t);
        mdm_n(&mut b, 0, 0.01, &["OK", "VERSION VARA HF v4.9.3"]);
        mdm_n(&mut b, 1, 0.01, &["OK", "VERSION Data2G 1.0.0-beta1"]);
        b.core.app_cmd_reset(b.at(0.1));
        b.app(0.2, "MYCALL N0CALL");
        mdm_n(&mut b, 0, 0.21, &["OK"]);
        mdm_n(&mut b, 1, 0.21, &["OK"]);
        b.app(1.0, "LISTEN ON");
        assert_eq!(tm_listening(&b, 1.0), [true, true]);
        b
    }

    #[test]
    fn m6_data2g_cq_ends_on_its_ptt_off_and_the_other_modems_answer_again() {
        // Bench 2026-12-12 (A5): after a CQ on Data2G (no PENDING/CANCELPENDING, only PTT) the
        // CQ mark never cleared, so N0CALL's VARA stayed at LISTEN OFF and missed four calls.
        let mut b = vara_data2g_bench();
        let out = b.app(5.0, "CQFRAME N0CALL-2 500");
        assert_eq!(to_modem_n(&out, 1), ["CQFRAME N0CALL-2 500"]);
        assert_eq!(to_modem_n(&out, 0), ["LISTEN OFF"], "VARA pauses while our CQ is on the air");
        mdm_n(&mut b, 1, 5.1, &["MODE n10-qpsk-r1/3", "PTT ON"]);
        let out = mdm_n(&mut b, 1, 9.0, &["PTT OFF"]);
        assert!(has(&out, |e| matches!(e, Event::CqOver { timed_out: false, .. })), "Data2G's PTT OFF ends the CQ");
        assert!(to_modem_n(&b.tick(11.0), 0).is_empty(), "guard time: not yet");
        assert_eq!(to_modem_n(&b.tick(12.1), 0), ["LISTEN ON"], "VARA listens again after the guard time");
        assert_eq!(tm_listening(&b, 12.1), [true, true]);
        // VarAC's second CQ frame, 10 s after the first: the same again.
        assert_eq!(to_modem_n(&b.app(15.0, "CQFRAME N0CALL-2 500"), 0), ["LISTEN OFF"]);
        mdm_n(&mut b, 1, 15.1, &["PTT ON"]);
        mdm_n(&mut b, 1, 19.0, &["PTT OFF"]);
        assert_eq!(to_modem_n(&b.tick(22.1), 0), ["LISTEN ON"]);
        // A call on VARA (A5: N1CALL calling on VARA) is answered.
        let out = mdm_n(&mut b, 0, 30.0, &["PENDING"]);
        assert!(has(&out, |e| matches!(e, Event::CallTaken { tx: false, .. })), "VARA takes the call");
        assert_eq!(to_app(&out), ["PENDING"]);
        assert_eq!(b.core.state(), State::Answering);
    }

    #[test]
    fn m6_data2g_ptt_off_outside_a_cq_is_not_a_cq_end() {
        let mut b = vara_data2g_bench();
        // Data2G calls (VarAC's CONNECT): its PTT OFF is not the end of a CQ.
        b.app(5.0, "CONNECT N0CALL N1CALL");
        mdm_n(&mut b, 1, 5.1, &["PTT ON"]);
        let out = mdm_n(&mut b, 1, 8.0, &["PTT OFF"]);
        assert!(!has(&out, |e| matches!(e, Event::CqOver { .. })));
        // VARA's own CQ ends with CANCELPENDING as before, with no M6 event.
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        b.app(5.0, "CQFRAME N0CALL-2 500");
        mdm_n(&mut b, 0, 5.1, &["OK", "PENDING", "PTT ON"]);
        let out = mdm_n(&mut b, 0, 10.0, &["PTT OFF", "CANCELPENDING"]);
        assert!(!has(&out, |e| matches!(e, Event::CqOver { .. })));
        assert_eq!(to_app(&out), ["PTT OFF", "CANCELPENDING"]);
        assert_eq!(to_modem_n(&b.tick(13.1), 1), ["LISTEN ON"], "Mercury listens again after the guard time");
    }

    #[test]
    fn m6_a_cq_the_modem_never_ends_stops_holding_the_others_after_two_minutes() {
        // A modem that says PENDING for our CQ but never CANCELPENDING (or a CQ whose end was
        // missed): the other modems listen again after CQ_OUT_MAX.
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        b.app(5.0, "CQFRAME N0CALL-2 500");
        mdm_n(&mut b, 0, 5.1, &["OK", "PENDING", "PTT ON"]);
        mdm_n(&mut b, 0, 10.0, &["PTT OFF"]);
        assert!(to_modem_n(&b.tick(60.0), 1).is_empty(), "still taken as our CQ");
        assert_eq!(tm_listening(&b, 60.0), [true, false]);
        let out = b.tick(125.1);
        assert!(has(&out, |e| matches!(e, Event::CqOver { timed_out: true, .. })));
        assert_eq!(to_modem_n(&out, 1), ["LISTEN ON"]);
        // And a call is answered again.
        let out = mdm_n(&mut b, 1, 130.0, &["PENDING"]);
        assert!(has(&out, |e| matches!(e, Event::CallTaken { tx: false, .. })));
    }

    /// One Data2G behind VarAC, connected at 9 s.
    fn data2g_connected() -> Bench {
        let fx = Fixups::default();
        let specs = vec![ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true }];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VERSION Data2G 1.0.0-beta1"]);
        b.connect();
        b
    }

    #[test]
    fn x7_no_broadcast_mode_target_on_vara_or_data2g() {
        // The status page showed "Broadcast mode ? (want MFSK500)" on VARA and Data2G cards.
        let b = data2g_connected();
        assert_eq!(b.core.status(b.at(10.0)).listen_mode_target, None);
        let mut b = Bench::new();
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VERSION VARA HF v4.9.2"]);
        assert_eq!(b.core.status(b.at(1.0)).listen_mode_target, None);
        let mut b = Bench::new();
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VARA version 4.9.0 registered"]);
        assert!(b.core.status(b.at(1.0)).listen_mode_target.is_some(), "Mercury keeps F14");
    }

    #[test]
    fn f21_data2g_mode_lines_become_bitrate() {
        // Baseline lines: "MODE n10-qpsk-r1/3" + "PTT ON" when sending, "MODE n10-64l-r3/4" +
        // "BUSY OFF" when a frame was heard, ACK frames at n10-ack-4f.
        let mut b = data2g_connected();
        let out = b.mdm(20.0, &["MODE n10-qpsk-r1/3", "PTT ON"]);
        assert_eq!(to_app(&out), ["BITRATE (13)  214 bps TX", "PTT ON"]);
        assert!(has(&out, |e| matches!(e, Event::BitrateRewritten { fix: "F21", .. })), "logged as F21's");
        b.mdm(22.0, &["PTT OFF"]);
        assert_eq!(to_app(&b.mdm(25.0, &["MODE n10-64l-r3/4", "BUSY OFF"])), ["BITRATE (20)  1459 bps RX", "BUSY OFF"]);
        assert_eq!(to_app(&b.mdm(28.0, &["MODE n10-ack-4f", "PTT ON"])), ["PTT ON"], "ACK frames: no BITRATE");
        b.mdm(29.0, &["PTT OFF"]);
        assert_eq!(to_app(&b.mdm(30.0, &["MODE n10-64l-r3/4", "BUSY OFF"])), ["BUSY OFF"], "same as the last one");
        assert_eq!(to_app(&b.mdm(31.0, &["MODE n99-new"])), ["MODE n99-new"], "unknown: as it came");
        // A MODE line with nothing after it: RX once the hold time has passed.
        assert!(to_app(&b.mdm(40.0, &["MODE fsk8w50-r1/2"])).is_empty());
        assert_eq!(to_app(&b.tick(40.3)), ["BITRATE (3)  38 bps RX"]);
        assert_eq!(b.core.status(b.at(41.0)).bitrate.as_deref(), Some("BITRATE (3)  38 bps RX"));
    }

    // ---------------------------------------------------------------- F23 (Data2G SNR)

    /// One Data2G (type from the config), idle, its command link open and its version known.
    fn data2g_idle(fx: Fixups) -> Bench {
        let specs = vec![ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true }];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VERSION Data2G 1.0.0-beta1"]);
        b
    }

    #[test]
    fn f23_ref_snr_parses_decoded_bursts_only() {
        use super::link::ref_snr;
        assert_eq!(ref_snr("REF 7 1234.56 -0.8 12.3"), Some(12.3));
        assert_eq!(ref_snr("REF 8 1240.10 0.0 -3.5"), Some(-3.5));
        assert_eq!(ref_snr("REF 9 1250.00 1.2 4.0 LOST"), None, "heard, not decoded");
        assert_eq!(ref_snr("REF 10 1250.00 0.0 nan LOST"), None);
        assert_eq!(ref_snr("REF 11 1250.00 0.0 nan"), None, "not a number");
        assert_eq!(ref_snr("REF 12 1250.00"), None, "too short");
        assert_eq!(ref_snr("HAND END"), None);
    }

    #[test]
    fn f23_hand_cancel_sent_to_data2g_only_and_its_ok_kept() {
        // Configured Data2G: asked when the command link opens; the OK isn't passed on.
        let fx = Fixups::default();
        let specs = vec![ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true }];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        let out = b.open_modem(0.0);
        assert!(to_modem(&out).contains(&"HAND CANCEL".to_string()));
        assert!(has(&out, |e| matches!(e, Event::Data2gSnrOn)));
        // Two own commands out (VERSION's answer is kept by its own rule, HAND CANCEL's OK here).
        assert!(to_app(&b.mdm(0.01, &["VERSION Data2G 1.0.0-beta1", "OK"])).is_empty());

        // Type learnt from VERSION (old config): asked once VERSION says Data2G, not before.
        let mut b = Bench::new();
        let out = b.open_modem(0.0);
        assert!(!to_modem(&out).contains(&"HAND CANCEL".to_string()));
        let out = b.mdm(0.05, &["VERSION Data2G 1.0.0-beta1"]);
        assert_eq!(to_modem(&out), ["BCAST MODE 0 n10-qpsk-r1/5", "HAND CANCEL"]);
        assert!(to_modem(&b.mdm(0.06, &["VERSION Data2G 1.0.0-beta1"])).is_empty(), "once per connection");

        // VARA and Mercury: never.
        for v in ["VERSION VARA HF v4.9.3", "VARA version 4.9.0 registered"] {
            let mut b = Bench::new();
            b.open_modem(0.0);
            assert!(to_modem(&b.mdm(0.05, &[v])).is_empty(), "{v}");
        }

        // Off: no HAND CANCEL, and REF lines (should any come) pass as they are.
        let mut b = data2g_idle(Fixups { data2g_snr: false, ..Fixups::default() });
        assert!(!to_modem(&b.open_modem(1.0)).contains(&"HAND CANCEL".to_string()));
        assert_eq!(to_app(&b.mdm(2.0, &["REF 1 10.0 0.0 12.0"])), ["REF 1 10.0 0.0 12.0"]);
    }

    // ---------------------------------------------------------------- F24 (Data2G broadcast mode)

    const F24: &str = "BCAST MODE 0 n10-qpsk-r1/5";

    fn f24_sent(out: &[Out]) -> usize {
        to_modem(out).iter().filter(|l| l.starts_with("BCAST")).count()
    }

    #[test]
    fn f24_broadcast_mode_sent_once_per_connection() {
        let mut b = data2g_idle(Fixups::default());
        // Data2G's answers: BCAST MODE's OK, VERSION, HAND CANCEL's OK. VarAC sees none of them.
        let out = b.open_modem(10.0);
        assert_eq!(f24_sent(&out), 1);
        assert!(to_modem(&out).contains(&F24.to_string()));
        let out = b.mdm(10.1, &["OK", "VERSION Data2G 1.0.0-beta1", "OK"]);
        assert!(to_app(&out).is_empty(), "{:?}", to_app(&out));
        assert_eq!(f24_sent(&out), 0, "VERSION doesn't send it again");
        // VarAC connects, changes bandwidth and broadcasts: still once.
        b.core.app_cmd_reset(b.at(20.0));
        assert_eq!(f24_sent(&b.app(20.1, "BW2300")), 0);
        assert_eq!(to_app(&b.mdm(20.2, &["OK"])), ["OK"], "VarAC's own answer");
        assert_eq!(f24_sent(&b.core.app_kiss(b.at(21.0), &[0xC0, 0x00, b'x', 0xC0])), 0);
        // Data2G restarts: again, before VarAC's setup. One reply to VarAC per command of its own.
        b.core.modem_cmd_closed(0, b.at(30.0));
        let out = b.core.modem_cmd_opened(0, b.at(32.0));
        assert_eq!(to_modem(&out)[..2], [F24, "BW2300"]);
        assert_eq!(f24_sent(&out), 1);
        b.app(32.05, "CHAT ON");
        let n = to_modem(&out).len(); // every one answered OK, but VERSION with its line
        let mut lines = vec!["OK"; n - 1];
        lines.push("VERSION Data2G 1.0.0-beta1");
        lines.push("OK");
        assert_eq!(to_app(&b.mdm(32.1, &lines)), ["OK"], "CHAT ON's only");
    }

    #[test]
    fn f24_wrong_is_kept_from_varac_and_warned_about() {
        let mut b = data2g_idle(Fixups::default());
        b.open_modem(10.0);
        let out = b.mdm(10.1, &["WRONG", "VERSION Data2G 1.0.0-beta1", "OK"]);
        assert!(to_app(&out).is_empty(), "{:?}", to_app(&out));
        assert!(has(&out, |e| matches!(e, Event::Data2gBroadcastRefused { mode } if mode == "n10-qpsk-r1/5")));
        // A WRONG to VarAC's own command (TUNE ?) is VarAC's, with no warning.
        b.core.app_cmd_reset(b.at(20.0));
        b.app(20.1, "TUNE ?");
        let out = b.mdm(20.2, &["WRONG"]);
        assert_eq!(to_app(&out), ["WRONG"]);
        assert!(!has(&out, |e| matches!(e, Event::Data2gBroadcastRefused { .. })));
    }

    #[test]
    fn f24_bcast_lines_kept_from_varac_unless_it_asked() {
        let heard = ["BCAST 0 HEARD 12.5 mode=qpsk-r1/5", "BCAST * MISSED qpsk-r1/5 3", "BCAST 0 LOST 1"];
        let mut b = data2g_idle(Fixups::default());
        b.mdm(0.02, &["OK"]);
        b.core.app_cmd_reset(b.at(20.0));
        assert!(to_app(&b.mdm(20.1, &heard)).is_empty());
        // VarAC uses BCAST itself (it doesn't today): it gets the answer and the lines.
        assert_eq!(to_modem(&b.app(21.0, "BCAST OPEN TEST")), ["BCAST OPEN TEST"]);
        assert_eq!(to_app(&b.mdm(21.1, &["BCAST PORT 1"])), ["BCAST PORT 1"]);
        assert_eq!(to_app(&b.mdm(22.0, &heard)), heard);
        // Data2G restarts: BCAST OPEN is sent again by the mux, so its answer is the mux's.
        b.core.modem_cmd_closed(0, b.at(30.0));
        assert_eq!(to_modem(&b.core.modem_cmd_opened(0, b.at(32.0)))[..2], [F24, "BCAST OPEN TEST"]);
        assert!(to_app(&b.mdm(32.1, &["OK", "BCAST PORT 1", "VERSION Data2G 1.0.0-beta1", "OK"])).is_empty());
        // A new VarAC hasn't asked.
        b.core.app_cmd_reset(b.at(40.0));
        assert!(to_app(&b.mdm(40.1, &heard)).is_empty());
    }

    #[test]
    fn f24_only_data2g_and_off_when_empty() {
        for kind in [Modem::Vara, Modem::Mercury, Modem::Other, Modem::Data2G] {
            let mode = if kind == Modem::Data2G { "" } else { "n10-qpsk-r1/5" };
            let fx = Fixups { data2g_broadcast_mode: mode.into(), ..Fixups::default() };
            let specs = vec![ModemSpec { name: "M".into(), modem: Some(kind), fx: fx.clone(), listen: true }];
            let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
            assert_eq!(f24_sent(&b.open_modem(0.0)), 0, "{kind:?}");
            assert_eq!(f24_sent(&b.mdm(0.1, &["VERSION something"])), 0, "{kind:?}");
        }
        // Off: Data2G's BCAST lines, should any come, pass as they are.
        let mut b = data2g_idle(Fixups { data2g_broadcast_mode: String::new(), ..Fixups::default() });
        assert_eq!(to_app(&b.mdm(2.0, &["BCAST 0 LOST 1"])), ["BCAST 0 LOST 1"]);
        // With several modems, only Data2G gets it, whichever is the TX modem.
        let mut b = vara_data2g_bench();
        let t = b.at(300.0);
        assert!(to_modem_n(&b.core.modem_cmd_opened(0, t), 0).iter().all(|l| !l.starts_with("BCAST")));
        assert!(to_modem_n(&b.core.modem_cmd_opened(1, t), 1).contains(&F24.to_string()));
    }

    #[test]
    fn f23_cq_heard_gets_the_snr_of_its_burst() {
        let mut b = data2g_idle(Fixups::default());
        // REF first, then the CQFRAME: VarAC gets SN, CQFRAME (as from VARA); REF kept back.
        let out = b.mdm(5.0, &["REF 1 100.0 0.4 12.34", "CQFRAME N1CALL-2 500"]);
        assert_eq!(to_app(&out), ["SN 12.3", "CQFRAME N1CALL-2 500"]);
        assert_eq!(b.core.status(b.at(5.1)).modems[0].sn, Some(12.34), "status page");
        // Idle, a REF on its own (another station's burst) gives VarAC nothing.
        assert!(to_app(&b.mdm(8.0, &["REF 2 103.0 0.0 6.0"])).is_empty());
        // A REF too old (3 s) isn't this CQ's.
        assert_eq!(to_app(&b.mdm(11.0, &["CQFRAME N1CALL-2 500"])), ["CQFRAME N1CALL-2 500"]);
        // As Data2G 1.0.0-beta1 sends it (bench, 2026-12-12): the REF after the CQFRAME, in
        // the same read. VarAC still gets SN first.
        let out = b.mdm(15.0, &["CQFRAME N0CALL-2 500", "REF 65 5520.64 -0.0 13.3", "BUSY OFF"]);
        assert_eq!(to_app(&out), ["SN 13.3", "CQFRAME N0CALL-2 500", "BUSY OFF"]);
        // REF after the CQFRAME in a later read (within 1 s): its SN follows at once.
        assert_eq!(to_app(&b.mdm(20.0, &["CQFRAME N2CALL-2 500"])), ["CQFRAME N2CALL-2 500"]);
        assert_eq!(to_app(&b.mdm(20.3, &["REF 3 120.0 0.0 -4.5"])), ["SN -4.5"]);
        // ... but not 1 s or more later.
        b.mdm(30.0, &["CQFRAME N2CALL-2 500"]);
        assert!(to_app(&b.mdm(31.5, &["REF 4 131.0 0.0 3.0"])).is_empty());
        // LOST bursts and HAND lines never reach VarAC.
        assert!(to_app(&b.mdm(40.0, &["REF 5 140.0 0.0 2.0 LOST", "HAND END"])).is_empty());
    }

    #[test]
    fn f23_call_and_session_frames_get_sn() {
        let mut b = data2g_idle(Fixups::default());
        // Called: the call burst's REF, then PENDING; then the CONNECTED after the next burst.
        let out = b.mdm(5.0, &["REF 1 100.0 0.0 15.0", "PENDING", "BUSY ON"]);
        assert_eq!(to_app(&out), ["SN 15.0", "PENDING", "BUSY ON"]);
        let out = b.mdm(8.0, &["REF 2 103.0 0.0 14.0", "CONNECTED N1CALL N0CALL 500", "BUSY OFF"]);
        assert_eq!(to_app(&out), ["SN 14.0", "CONNECTED N1CALL N0CALL 500", "BUSY OFF"]);
        // In the session every decoded burst gives an SN at once, as VARA's frames do.
        let out = b.mdm(12.0, &["MODE n10-64l-r3/4", "REF 3 107.0 0.0 13.5", "BUSY OFF"]);
        // BITRATE then SN, the order Mercury (like VARA) gives them in ("BITRATE (3) 321 BPS|SN 10.8").
        assert_eq!(to_app(&out), ["BITRATE (20)  1459 bps RX", "SN 13.5", "BUSY OFF"]);
        assert!(to_app(&b.mdm(15.0, &["REF 4 110.0 0.0 1.0 LOST"])).is_empty());

        // Data2G's own order (REF after the line, same read): VarAC still gets SN first.
        let mut b = data2g_idle(Fixups::default());
        let out = b.mdm(5.0, &["PENDING", "REF 1 100.0 0.0 15.0", "BUSY ON"]);
        assert_eq!(to_app(&out), ["SN 15.0", "PENDING", "BUSY ON"]);
        let out = b.mdm(8.0, &["CONNECTED N1CALL N0CALL 500", "REF 2 103.0 0.0 14.0", "BUSY OFF"]);
        assert_eq!(to_app(&out), ["SN 14.0", "CONNECTED N1CALL N0CALL 500", "BUSY OFF"]);
    }

    #[test]
    fn f23_kiss_frame_gets_the_snr_of_its_burst() {
        let mut b = data2g_idle(Fixups::default());
        let frame = [0xC0, 0x01, b'h', b'i', 0xC0];
        b.mdm(5.0, &["REF 1 100.0 0.0 9.9"]);
        let out = b.core.modem_kiss(0, b.at(5.1), &frame);
        assert_eq!(to_app(&out), ["SN 9.9"]);
        let pos_sn = out.iter().position(|o| matches!(o, Out::ToApp(Port::Cmd, _))).unwrap();
        let pos_kiss = out.iter().position(|o| matches!(o, Out::ToApp(Port::Kiss, _))).unwrap();
        assert!(pos_sn < pos_kiss, "SN first, as VARA");
        // The same REF isn't given twice.
        assert!(to_app(&b.core.modem_kiss(0, b.at(5.2), &frame)).is_empty());
    }

    #[test]
    fn f22_vara_and_other_modems_answer_unchanged() {
        // F22 is for Mercury and Data2G only: VARA's own answer (any version, HF or FM) and an
        // unknown modem's reach VarAC exactly as they came.
        for (modem, answer) in [
            (Some(Modem::Vara), "VERSION VARA HF v4.9.2"),
            (Some(Modem::Vara), "VERSION VARA FM v4.4.3"),
            (None, "VERSION VARA HF v4.8.9"),
            (Some(Modem::Other), "VERSION SomethingElse 1.0"),
        ] {
            let fx = Fixups::default();
            let specs = vec![ModemSpec { name: "M".into(), modem, fx: fx.clone(), listen: true }];
            let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
            b.open_modem(0.0);
            b.mdm(0.01, &["OK", answer]); // the mux's own question
            b.app(1.0, "VERSION");
            let out = b.mdm(1.1, &[answer]);
            assert_eq!(to_app(&out), [answer], "{modem:?}");
            assert!(!out.iter().any(|o| matches!(o, Out::ModemEvent(_, Event::VersionRewritten { .. }))));
        }
    }

    /// What VarAC gets when it asks a modem that answers `answer`.
    fn version_told(modem: Option<Modem>, reply: VersionReply, program: Option<&str>, answer: &str) -> String {
        let fx = Fixups::default();
        let specs = vec![ModemSpec { name: "My modem".into(), modem, fx: fx.clone(), listen: true }];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        b.core.set_version_replies(&[reply]);
        if let Some(p) = program {
            b.core.set_program_version(0, p.into());
        }
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", answer]); // the mux's own question
        b.app(1.0, "VERSION");
        let told = to_app(&b.mdm(1.1, &[answer]));
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(b.core.status(b.at(1.2)).modems[0].version.as_deref(), Some(answer), "the status page keeps its own");
        told[0].clone()
    }

    const MERCURY: &str = "VARA version 4.9.0 registered";

    #[test]
    fn version_vara_compatible() {
        let hf = || VersionReply::Compatible("HF v4.9.3".into());
        let told = |m, a| version_told(Some(m), hf(), None, a);
        assert_eq!(told(Modem::Data2G, "VERSION Data2G 1.0.0-beta1"), "VERSION VARA HF v4.9.3 compatible (Data2G 1.0.0-beta1)");
        assert_eq!(told(Modem::Other, "VERSION Aether HF 0.3.0-beta.18"), "VERSION VARA HF v4.9.3 compatible (Aether HF 0.3.0-beta.18)");
        assert_eq!(told(Modem::Other, "VERSION ARDOP_WIN_1.9.5.621"), "VERSION VARA HF v4.9.3 compatible (ARDOP_WIN_1.9.5.621)");
        // An answer with only a number gets the modem's name in the config.
        assert_eq!(told(Modem::Other, "VERSION 1.2"), "VERSION VARA HF v4.9.3 compatible (My modem 1.2)");
        assert_eq!(told(Modem::Other, "VERSION"), "VERSION VARA HF v4.9.3 compatible (My modem)");
        let fm = VersionReply::Compatible("FM v4.4.3".into());
        assert_eq!(version_told(Some(Modem::Other), fm, None, "VERSION Some FM 1.0"), "VERSION VARA FM v4.4.3 compatible (Some FM 1.0)");
        // Mercury's real version comes from its program; without it, only its name.
        let p = Some("Rhizomatica Mercury Version 1.9.24 (git 1b13fab1)");
        assert_eq!(version_told(Some(Modem::Mercury), hf(), p, MERCURY), "VERSION VARA HF v4.9.3 compatible (Mercury 1.9.24)");
        assert_eq!(version_told(None, hf(), None, MERCURY), "VERSION VARA HF v4.9.3 compatible (Mercury)");
    }

    #[test]
    fn version_own_and_genuine_vara() {
        for (m, a) in [(Modem::Mercury, MERCURY), (Modem::Data2G, "VERSION Data2G 1.0.0-beta1"), (Modem::Other, "VERSION Aether HF 0.3.0-beta.18")] {
            assert_eq!(version_told(Some(m), VersionReply::Own, None, a), a);
        }
        for a in ["VERSION VARA HF v4.9.2", "VERSION VARA FM v4.4.3"] {
            for m in [Some(Modem::Vara), None, Some(Modem::Other)] {
                for r in [VersionReply::Own, VersionReply::Compatible("HF v4.9.3".into()), VersionReply::AsBefore] {
                    assert_eq!(version_told(m, r, None, a), a);
                }
            }
        }
    }

    #[test]
    fn f22_data2g_version_in_varas_words() {
        // VarAC asks; Data2G's answer reaches it in VARA's wording, and the log says so.
        let fx = Fixups::default();
        let specs = vec![ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true }];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VERSION Data2G 1.0.0-beta1"]); // the mux's own question: not passed on
        b.app(1.0, "VERSION");
        let out = b.mdm(1.1, &["VERSION Data2G 1.0.0-beta1"]);
        assert_eq!(to_app(&out), ["VERSION VARA HF v4.9.3"]);
        assert!(out.iter().any(|o| matches!(o, Out::ModemEvent(_, Event::VersionRewritten { .. }))));
        // The status page keeps Data2G's own words.
        assert_eq!(b.core.status(b.at(1.2)).modems[0].version.as_deref(), Some("VERSION Data2G 1.0.0-beta1"));

        // Off: as it came.
        let fx = Fixups { version_to_app: String::new(), ..Fixups::default() };
        let specs = vec![ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true }];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VERSION Data2G 1.0.0-beta1"]);
        b.app(1.0, "VERSION");
        assert_eq!(to_app(&b.mdm(1.1, &["VERSION Data2G 1.0.0-beta1"])), ["VERSION Data2G 1.0.0-beta1"]);
    }

    #[test]
    fn f21_off_or_with_varas_level_map() {
        let fx = Fixups { data2g_bitrate: false, ..Fixups::default() };
        let specs = vec![ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true }];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        b.open_modem(0.0);
        assert_eq!(to_app(&b.mdm(1.0, &["MODE n10-qpsk-r1/3", "PTT ON"])), ["MODE n10-qpsk-r1/3", "PTT ON"]);
        // F7's VARA renumbering (4 -> 3) is Mercury's: Data2G's level 4 stays 4.
        let fx = Fixups { bitrate_level_map: crate::config::LevelMap::Vara, ..Fixups::default() };
        let specs = vec![ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true }];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        b.open_modem(0.0);
        assert_eq!(to_app(&b.mdm(1.0, &["MODE fsk8r50-r1/3", "PTT ON"])), ["BITRATE (4)  50 bps TX", "PTT ON"]);
    }

    #[test]
    fn f20_a_link_with_nothing_heard_for_60_s_is_closed() {
        // Baseline D7 on Data2G: after N0CALL's local ABORT, N1CALL kept keying every 8-13 s
        // with no BUSY (nothing heard) for 62 s.
        let mut b = data2g_connected();
        for s in [35.0, 65.0, 95.0] {
            b.mdm(s, &["BUSY ON"]);
            b.mdm(s + 0.4, &["BUSY OFF", "PTT ON"]);
            b.mdm(s + 1.9, &["PTT OFF"]);
        }
        assert!(!has(&b.tick(120.0), |e| matches!(e, Event::DeadLink { .. })), "keepalives heard");
        // Only our own keydowns from here: they don't count.
        for s in [105.0, 118.0, 131.0, 144.0] {
            b.mdm(s, &["PTT ON"]);
            b.mdm(s + 2.0, &["PTT OFF"]);
        }
        assert!(b.tick(154.9).is_empty());
        assert_eq!(b.core.next_deadline(), Some(b.at(155.0)));
        let out = b.tick(155.0);
        assert!(has(&out, |e| matches!(e, Event::DeadLink { secs: 60 })));
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        assert!(to_app(&out).is_empty(), "VarAC hears of it from the modem's DISCONNECTED");
        assert_eq!(b.core.state(), State::Disconnecting);
        // Data2G keeps trying to send its disconnect frame: ABORT after 15 s.
        let out = b.tick(170.0);
        assert_eq!(to_modem(&out), ["ABORT"]);
        assert!(has(&out, |e| matches!(e, Event::AbortAfterDisconnect { fix: "F20" })), "logged as F20's");
        assert_eq!(to_app(&b.mdm(170.002, &["DISCONNECTED", "OK"])), ["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
        assert!(b.tick(300.0).is_empty(), "no watch while idle");
    }

    #[test]
    fn f20_data_counts_as_heard_and_disconnected_ends_it() {
        let mut b = data2g_connected();
        b.core.modem_data(0, b.at(60.0), b"\x00\x02hi");
        assert!(!has(&b.tick(100.0), |e| matches!(e, Event::DeadLink { .. })));
        assert!(has(&b.tick(120.0), |e| matches!(e, Event::DeadLink { .. })));
        assert_eq!(to_app(&b.mdm(125.0, &["DISCONNECTED"])), ["DISCONNECTED"]);
        assert!(to_modem(&b.tick(140.0)).is_empty(), "closed: no ABORT");
    }

    #[test]
    fn f20_not_on_other_modems_or_when_off() {
        let mut b = Bench::new();
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VERSION VARA HF v4.9.2"]);
        b.connect();
        assert!(!has(&b.tick(200.0), |e| matches!(e, Event::DeadLink { .. })), "VARA gives up by itself");
        let mut b = Bench::with(Fixups { dead_link_secs: 0.0, ..Fixups::default() });
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VERSION Data2G 1.0.0-beta1"]);
        b.connect();
        assert!(!has(&b.tick(200.0), |e| matches!(e, Event::DeadLink { .. })));
    }

    #[test]
    fn f19_abort_goes_to_data2g_as_disconnect() {
        // Baseline D7 on Data2G: ABORT closed only its own side; the other stayed up 61-90 s.
        let mut b = data2g_connected();
        let out = b.app(20.0, "ABORT");
        assert!(has(&out, |e| matches!(e, Event::AbortAsDisconnect { .. })));
        assert_eq!(to_app(&out), ["OK"], "VarAC is answered at once");
        assert_eq!(to_modem(&out), ["DISCONNECT"]);
        assert_eq!(b.core.state(), State::Disconnecting);
        assert!(to_app(&b.mdm(20.01, &["OK"])).is_empty(), "the reply to our DISCONNECT");
        let out = b.mdm(26.0, &["DISCONNECTED"]);
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
        assert!(to_modem(&b.tick(40.0)).is_empty(), "no ABORT afterwards");
    }

    #[test]
    fn f19_real_abort_when_disconnect_does_nothing() {
        let mut b = data2g_connected();
        b.app(20.0, "ABORT");
        assert!(to_modem(&b.tick(34.9)).is_empty());
        let out = b.tick(35.0);
        assert!(has(&out, |e| matches!(e, Event::AbortAfterDisconnect { fix: "F19" })));
        assert_eq!(to_modem(&out), ["ABORT"]);
        // Data2G's ABORT closes at once (D7: DISCONNECTED + OK in 2 ms).
        let out = b.mdm(35.002, &["DISCONNECTED", "OK"]);
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
    }

    #[test]
    fn f19_a_second_abort_passes_at_once() {
        let mut b = data2g_connected();
        b.app(20.0, "ABORT");
        let out = b.app(22.0, "ABORT");
        assert!(!has(&out, |e| matches!(e, Event::AbortAsDisconnect { .. })));
        assert_eq!(to_modem(&out), ["ABORT"]);
        assert!(!has(&b.tick(35.0), |e| matches!(e, Event::AbortAfterDisconnect { .. })), "replaced by the real ABORT");
    }

    #[test]
    fn f19_abort_ends_an_f3_hold_with_disconnect() {
        let mut b = data2g_connected();
        b.core.app_data(b.at(15.0), b"\x00\x05hello");
        b.mdm(15.1, &["BUFFER 7"]);
        b.app(16.0, "DISCONNECT");
        let out = b.app(18.0, "ABORT");
        assert_eq!(to_modem(&out), ["DISCONNECT"], "the operator doesn't want to wait for the data");
    }

    #[test]
    fn f19_not_while_calling_or_off() {
        let mut b = data2g_connected();
        b.mdm(10.0, &["DISCONNECTED"]);
        b.app(11.0, "CONNECT N0CALL N1CALL");
        assert_eq!(to_modem(&b.app(12.0, "ABORT")), ["ABORT"], "nothing to tell before a link is up");
        let mut b = Bench::with(Fixups { abort_as_disconnect_secs: 0.0, ..Fixups::default() });
        b.open_modem(0.0);
        b.mdm(0.01, &["OK", "VERSION Data2G 1.0.0-beta1"]);
        b.connect();
        assert_eq!(to_modem(&b.app(20.0, "ABORT")), ["ABORT"]);
    }

    /// VARA (TX) and Data2G, both listening, VarAC at LISTEN ON; a call on Data2G connected
    /// and closed by the other station at 30 s.
    fn data2g_session_ended() -> Bench {
        let fx = Fixups { broadcast_mode: -1, ..Fixups::default() };
        let specs = vec![
            ModemSpec { name: "VARA".into(), modem: Some(Modem::Vara), fx: fx.clone(), listen: true },
            ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: true },
        ];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        let t = b.at(0.0);
        b.core.modem_cmd_opened(0, t);
        b.core.modem_cmd_opened(1, t);
        b.core.app_cmd_reset(b.at(0.1));
        b.app(0.2, "MYCALL N0CALL");
        b.app(1.0, "LISTEN ON");
        mdm_n(&mut b, 1, 5.0, &["PENDING"]);
        mdm_n(&mut b, 1, 8.0, &["CONNECTED N1CALL N0CALL 500"]);
        let out = mdm_n(&mut b, 1, 30.0, &["DISCONNECTED"]);
        assert_eq!(to_app(&out), ["DISCONNECTED"]);
        assert_eq!(b.core.state(), State::Idle);
        b
    }

    #[test]
    fn m2_others_wait_while_data2g_transmits_after_the_session() {
        // Baseline D1 on Data2G: it keyed 5.0 s right after its DISCONNECTED.
        let mut b = data2g_session_ended();
        let out = mdm_n(&mut b, 1, 30.1, &["PTT ON"]);
        assert!(has(&out, |e| matches!(e, Event::SessionTail { on: true, .. })));
        assert_eq!(to_app(&out), ["PTT ON"], "VarAC still sees the keydown");
        assert!(to_modem_n(&b.core.tick(b.at(33.1)), 0).is_empty(), "the 3 s guard alone would have let VARA listen");
        let out = mdm_n(&mut b, 1, 35.1, &["PTT OFF"]);
        assert!(has(&out, |e| matches!(e, Event::SessionTail { on: false, .. })));
        assert!(to_modem_n(&out, 0).is_empty());
        assert!(to_modem_n(&b.core.tick(b.at(38.0)), 0).is_empty(), "the guard counts from the PTT OFF");
        assert_eq!(b.core.next_deadline(), Some(b.at(35.1) + RELISTEN_GUARD));
        assert_eq!(to_modem_n(&b.core.tick(b.at(38.2)), 0), ["LISTEN ON"]);
    }

    #[test]
    fn m2_a_late_tail_stops_the_others_again() {
        // D1: the side told second keyed 2.6 s about 4.7 s after its DISCONNECTED; here later
        // than the 8 s wait, when VARA already listens again.
        let mut b = data2g_session_ended();
        assert!(to_modem_n(&b.core.tick(b.at(33.1)), 0).is_empty(), "Data2G: at least 8 s");
        assert_eq!(b.core.next_deadline(), Some(b.at(30.0) + DATA2G_TAIL));
        assert_eq!(to_modem_n(&b.core.tick(b.at(38.0)), 0), ["LISTEN ON"]);
        let out = mdm_n(&mut b, 1, 40.0, &["PTT ON"]);
        assert_eq!(to_modem_n(&out, 0), ["LISTEN OFF"], "stops while Data2G is keyed");
        mdm_n(&mut b, 1, 42.6, &["PTT OFF"]);
        assert!(to_modem_n(&b.core.tick(b.at(45.5)), 0).is_empty());
        assert_eq!(to_modem_n(&b.core.tick(b.at(45.7)), 0), ["LISTEN ON"]);
        // After TAIL_MAX a keydown is something else and doesn't stop the others.
        let out = mdm_n(&mut b, 1, 61.0, &["PTT ON"]);
        assert!(!has(&out, |e| matches!(e, Event::SessionTail { .. })));
        assert!(to_modem_n(&out, 0).is_empty());
    }

    #[test]
    fn m2_a_stuck_tail_holds_the_others_only_until_tail_max() {
        let mut b = data2g_session_ended();
        mdm_n(&mut b, 1, 31.0, &["PTT ON"]);
        assert!(to_modem_n(&b.core.tick(b.at(50.0)), 0).is_empty());
        assert_eq!(b.core.next_deadline(), Some(b.at(30.0) + TAIL_MAX));
        assert_eq!(to_modem_n(&b.core.tick(b.at(60.0)), 0), ["LISTEN ON"]);
    }

    #[test]
    fn m2_varacs_own_transmission_is_not_a_tail() {
        // VarAC calls out on VARA right after the Data2G session: the others are quieted by
        // the call, and Data2G's state isn't touched by VARA's PTT.
        let mut b = data2g_session_ended();
        b.app(31.0, "CONNECT N0CALL N1CALL");
        let out = mdm_n(&mut b, 0, 31.5, &["PTT ON"]);
        assert!(!has(&out, |e| matches!(e, Event::SessionTail { .. })));
        assert!(b.core.tail.is_none(), "a new call ends the watch");
    }

    #[test]
    fn p3_a_call_on_the_tx_modem_quiets_the_others() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        let out = mdm_n(&mut b, 0, 5.0, &["PENDING"]);
        assert!(has(&out, |e| matches!(e, Event::CallTaken { tx: true, .. })));
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"]);
        assert_eq!(to_app(&out), ["PENDING"]);
        // The caller gives up: back to idle, and listening after the guard.
        let out = mdm_n(&mut b, 0, 20.0, &["CANCELPENDING"]);
        assert_eq!(b.core.state(), State::Idle);
        assert!(to_modem_n(&out, 1).is_empty());
        assert_eq!(to_modem_n(&b.core.tick(b.at(23.1)), 1), ["LISTEN ON"]);
    }

    #[test]
    fn p3_our_call_goes_out_on_the_tx_modem_after_the_others_stop_listening() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        let out = b.app(2.0, "CONNECT N0CALL N1CALL");
        let order: Vec<(usize, String)> = out
            .iter()
            .filter_map(|o| match o {
                Out::ToModem(i, Port::Cmd, r) => Some((*i, text(r))),
                _ => None,
            })
            .collect();
        assert_eq!(order, [(1, "LISTEN OFF".to_string()), (0, "CONNECT N0CALL N1CALL".to_string())]);
        // A call heard on Mercury meanwhile is refused.
        let out = mdm_n(&mut b, 1, 3.0, &["PENDING"]);
        assert!(to_app(&out).is_empty());
    }

    #[test]
    fn p3_our_cq_or_broadcast_pauses_the_other_modems() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        let out = b.app(2.0, "CQFRAME N0CALL-9 500");
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"]);
        assert_eq!(to_modem_n(&out, 0), ["CQFRAME N0CALL-9 500"]);
        mdm_n(&mut b, 0, 2.2, &["PENDING", "PTT ON"]);
        let out = mdm_n(&mut b, 0, 7.7, &["PTT OFF", "CANCELPENDING"]);
        assert!(to_modem_n(&out, 1).is_empty(), "guard time after our transmission");
        assert_eq!(to_modem_n(&b.core.tick(b.at(10.8)), 1), ["LISTEN ON"]);
        // A KISS broadcast too.
        let out = b.core.app_kiss(b.at(20.0), &[0xC0, 0x00, b'h', b'i', 0xC0]);
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"]);
        mdm_n(&mut b, 0, 20.1, &["PTT ON"]);
        mdm_n(&mut b, 0, 31.0, &["PTT OFF"]);
        assert_eq!(to_modem_n(&b.core.tick(b.at(34.1)), 1), ["LISTEN ON"]);
        assert_eq!(b.core.state(), State::Idle);
    }

    // ---------------------------------------------------- K1-K4 (dev-notes/aether-kiss-plan.md)

    const KF: [u8; 6] = [0xC0, 0x01, b'h', b'i', b'!', 0xC0];

    fn kiss_to(out: &[Out], m: usize) -> Vec<Vec<u8>> {
        out.iter()
            .filter_map(|o| match o {
                Out::ToModem(i, Port::Kiss, b) if *i == m => Some(b.clone()),
                _ => None,
            })
            .collect()
    }

    /// Trimode, both listening, and a call that Mercury (not the TX modem) has answered.
    fn session_on_the_other_modem() -> Bench {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        mdm_n(&mut b, 1, 5.0, &["PENDING"]);
        mdm_n(&mut b, 1, 8.0, &["CONNECTED N1CALL N0CALL 500"]);
        assert_eq!(b.core.state(), State::Connected);
        b
    }

    #[test]
    fn k1_a_broadcast_in_two_keydowns_keeps_the_others_paused() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        assert_eq!(to_modem_n(&b.core.app_kiss(b.at(20.0), &KF), 1), ["LISTEN OFF"]);
        mdm_n(&mut b, 0, 20.1, &["PTT ON"]);
        mdm_n(&mut b, 0, 44.1, &["PTT OFF"]);
        // The second keydown, 2 s later: no LISTEN ON at the end of the first one's guard time.
        assert!(to_modem_n(&mdm_n(&mut b, 0, 46.1, &["PTT ON"]), 1).is_empty());
        assert!(to_modem_n(&b.core.tick(b.at(47.2)), 1).is_empty(), "still keyed");
        assert!(to_modem_n(&b.core.tick(b.at(54.0)), 1).is_empty(), "still keyed");
        mdm_n(&mut b, 0, 55.0, &["PTT OFF"]);
        assert!(to_modem_n(&b.core.tick(b.at(57.9)), 1).is_empty(), "guard time");
        assert_eq!(to_modem_n(&b.core.tick(b.at(58.1)), 1), ["LISTEN ON"]);
        // Later keydowns are not part of it.
        assert!(to_modem_n(&mdm_n(&mut b, 0, 60.0, &["PTT ON"]), 1).is_empty());
        assert_eq!(b.core.bcast_until, None);
    }

    #[test]
    fn k1_the_longest_pause_counts_from_the_last_keydown() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        b.core.app_kiss(b.at(20.0), &KF);
        // The modem waits 50 s for a clear channel, then keys for 20 s: past 60 s from the frame.
        mdm_n(&mut b, 0, 70.0, &["PTT ON"]);
        assert!(to_modem_n(&b.core.tick(b.at(81.0)), 1).is_empty(), "keyed");
        assert_eq!(b.core.next_deadline(), Some(b.at(130.0)));
        // Its PTT OFF never comes: the others listen again 60 s after the keydown.
        assert_eq!(to_modem_n(&b.core.tick(b.at(130.0)), 1), ["LISTEN ON"]);
    }

    #[test]
    fn k1_a_call_after_a_broadcast_is_not_more_of_it() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        b.core.app_kiss(b.at(20.0), &KF);
        mdm_n(&mut b, 0, 20.1, &["PTT ON"]);
        mdm_n(&mut b, 0, 26.0, &["PTT OFF"]);
        b.app(27.0, "CONNECT N0CALL N1CALL");
        mdm_n(&mut b, 0, 27.2, &["PTT ON"]);
        assert_eq!(b.core.bcast_until, None);
    }

    #[test]
    fn k2_a_frame_waits_for_another_modems_session_and_its_guard_time() {
        let mut b = session_on_the_other_modem();
        let out = b.core.app_kiss(b.at(20.0), &KF);
        assert!(kiss_to(&out, 0).is_empty() && kiss_to(&out, 1).is_empty());
        assert!(has(&out, |e| matches!(e, Event::BroadcastHeld { bytes: 3, waiting: 1 })));
        assert!(!has(&out, |e| matches!(e, Event::Broadcast { .. })), "counted when it is sent");
        // A setting doesn't key: it passes at once.
        let p = [0xC0, 0x02, 63, 0xC0];
        assert_eq!(kiss_to(&b.core.app_kiss(b.at(21.0), &p), 0), [p.to_vec()]);
        let out = mdm_n(&mut b, 1, 30.0, &["DISCONNECTED"]);
        assert!(kiss_to(&out, 0).is_empty());
        // One more in the guard time waits too, and goes out after the first.
        let second = [0xC0, 0x00, b'2', 0xC0];
        assert!(kiss_to(&b.core.app_kiss(b.at(31.0), &second), 0).is_empty());
        assert!(kiss_to(&b.core.tick(b.at(32.9)), 0).is_empty());
        assert_eq!(b.core.next_deadline(), Some(b.at(33.0)));
        let out = b.core.tick(b.at(33.0));
        assert_eq!(kiss_to(&out, 0), [KF.to_vec(), second.to_vec()]);
        assert!(has(&out, |e| matches!(e, Event::HeldBroadcastsSent { frames: 2 })));
        assert_eq!(to_modem_n(&out, 0), ["LISTEN ON"], "the TX modem");
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"], "the other one, on since before its session, stops for the broadcast");
        // Its PENDING (VARA) is the broadcast, not a call.
        mdm_n(&mut b, 0, 33.1, &["PENDING", "PTT ON"]);
        assert_eq!(b.core.state(), State::Idle);
        mdm_n(&mut b, 0, 39.0, &["PTT OFF", "CANCELPENDING"]);
        assert_eq!(to_modem_n(&b.core.tick(b.at(42.1)), 1), ["LISTEN ON"]);
        // Nothing waits any more.
        assert_eq!(kiss_to(&b.core.app_kiss(b.at(50.0), &KF), 0), [KF.to_vec()]);
    }

    #[test]
    fn k2_waits_until_the_session_modem_has_unkeyed() {
        let mut b = session_on_the_other_modem();
        b.core.app_kiss(b.at(20.0), &KF);
        mdm_n(&mut b, 1, 30.0, &["DISCONNECTED", "PTT ON"]);
        assert!(kiss_to(&b.core.tick(b.at(33.1)), 0).is_empty(), "Mercury is still keyed");
        assert!(b.core.next_deadline().unwrap() > b.at(33.1), "no busy loop");
        mdm_n(&mut b, 1, 35.0, &["PTT OFF"]);
        assert!(kiss_to(&b.core.tick(b.at(37.9)), 0).is_empty());
        assert_eq!(kiss_to(&b.core.tick(b.at(38.0)), 0).len(), 1);
    }

    #[test]
    fn k2_a_session_on_the_tx_modem_holds_nothing() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        mdm_n(&mut b, 0, 5.0, &["PENDING", "CONNECTED N1CALL N0CALL 500"]);
        assert_eq!(kiss_to(&b.core.app_kiss(b.at(20.0), &KF), 0), [KF.to_vec()]);
        mdm_n(&mut b, 0, 30.0, &["DISCONNECTED"]);
        assert_eq!(kiss_to(&b.core.app_kiss(b.at(31.0), &KF), 0).len(), 1, "nor its guard time, as before");
    }

    #[test]
    fn k2_a_call_out_in_the_guard_time_comes_first() {
        let mut b = session_on_the_other_modem();
        b.core.app_kiss(b.at(20.0), &KF);
        mdm_n(&mut b, 1, 30.0, &["DISCONNECTED"]);
        b.app(31.0, "CONNECT N0CALL N1CALL");
        assert!(kiss_to(&b.core.tick(b.at(35.0)), 0).is_empty());
        mdm_n(&mut b, 0, 40.0, &["DISCONNECTED"]);
        assert_eq!(kiss_to(&b.core.tick(b.at(43.0)), 0).len(), 1);
    }

    #[test]
    fn k2_limits_16_frames_and_10_minutes() {
        let mut b = session_on_the_other_modem();
        let frame = |i: u8| [0xC0, 0x00, i, 0xC0];
        for i in 0..16 {
            b.core.app_kiss(b.at(20.0 + f64::from(i)), &frame(i));
        }
        let out = b.core.app_kiss(b.at(40.0), &frame(16));
        assert!(has(&out, |e| matches!(e, Event::BroadcastDropped { reason: "too many are waiting", .. })));
        // Frame 0 is gone. Frames 1 to 15 have waited 10 minutes at 621 to 635 s, frame 16 at 640 s.
        let out = b.core.tick(b.at(621.0));
        assert!(has(&out, |e| matches!(e, Event::BroadcastDropped { reason: "it waited 10 minutes", .. })));
        assert_eq!(b.core.next_deadline(), Some(b.at(622.0)));
        mdm_n(&mut b, 1, 630.5, &["DISCONNECTED"]);
        assert_eq!(kiss_to(&b.core.tick(b.at(633.5)), 0), [frame(14).to_vec(), frame(15).to_vec(), frame(16).to_vec()]);
    }

    #[test]
    fn k2_a_frame_goes_to_the_tx_modem_of_the_moment_it_is_sent() {
        let mut b = session_on_the_other_modem();
        b.core.app_kiss(b.at(20.0), &KF);
        b.core.set_tx_modem(b.at(21.0), "Mercury").unwrap();
        mdm_n(&mut b, 1, 30.0, &["DISCONNECTED"]);
        let out = b.core.tick(b.at(33.0));
        assert_eq!((kiss_to(&out, 0).len(), kiss_to(&out, 1).len()), (0, 1));
    }

    #[test]
    fn k2_dropped_when_varac_leaves() {
        let mut b = session_on_the_other_modem();
        b.core.app_kiss(b.at(20.0), &KF);
        let out = b.core.app_cmd_closed(b.at(21.0));
        assert!(has(&out, |e| matches!(e, Event::BroadcastDropped { reason: "VarAC's connection closed", .. })));
        mdm_n(&mut b, 1, 30.0, &["DISCONNECTED"]);
        assert!(kiss_to(&b.core.tick(b.at(40.0)), 0).is_empty());
    }

    #[test]
    fn k2_sent_after_a_session_closed_by_the_operator() {
        let mut b = session_on_the_other_modem();
        b.core.app_kiss(b.at(20.0), &KF);
        b.core.force_disconnect(b.at(25.0));
        b.core.force_disconnect(b.at(26.0));
        assert_eq!(b.core.state(), State::Idle);
        let due = b.core.next_deadline().unwrap();
        assert!(due <= b.at(29.0), "a timer is set");
        // Run the timers as the proxy does.
        let mut sent = 0;
        while let Some(t) = b.core.next_deadline().filter(|&t| t < b.at(60.0)) {
            sent += kiss_to(&b.core.tick(t), 0).len();
            if sent > 0 {
                break;
            }
        }
        assert_eq!(sent, 1);
    }

    #[test]
    fn k3_listen_off_again_after_chat_on() {
        let mut b = trimode_bench();
        // VarAC isn't listening yet: Mercury is told LISTEN OFF again after CHAT ON.
        assert_eq!(to_modem_n(&b.app(1.0, "CHAT ON"), 1), ["CHAT ON", "LISTEN OFF"]);
        b.app(2.0, "LISTEN ON");
        assert_eq!(to_modem_n(&b.app(3.0, "CHAT ON"), 1), ["CHAT ON"], "it should listen");
        // During a session on Mercury, the TX modem must stay quiet.
        mdm_n(&mut b, 1, 5.0, &["PENDING", "CONNECTED N1CALL N0CALL 500"]);
        assert_eq!(to_modem_n(&b.app(6.0, "CHAT ON"), 0), ["CHAT ON", "LISTEN OFF"]);
        assert!(!to_modem_n(&b.app(7.0, "CHAT OFF"), 0).contains(&"LISTEN OFF".to_string()));
    }

    #[test]
    fn k3_without_trimode_the_other_modem_stays_off() {
        let fx = Fixups { broadcast_mode: -1, ..Fixups::default() };
        let spec = |n: &str, listen| ModemSpec { name: n.into(), modem: Some(Modem::Vara), fx: fx.clone(), listen };
        let mut b = Bench { core: Core::with_modems(fx.clone(), vec![spec("A", true), spec("B", false)], 0), t0: Instant::now() };
        b.core.modem_cmd_opened(0, b.at(0.0));
        b.core.modem_cmd_opened(1, b.at(0.0));
        b.core.app_cmd_reset(b.at(0.1));
        let out = b.app(1.0, "CHAT ON");
        assert_eq!(to_modem_n(&out, 0), ["CHAT ON"]);
        assert_eq!(to_modem_n(&out, 1), ["CHAT ON", "LISTEN OFF"]);
    }

    #[test]
    fn k4_settings_dont_pause_the_others_and_ackmode_does() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        let settings = [0xC0, 0x01, 50, 0xC0, 0xC0, 0x02, 63, 0xC0, 0xC0, 0x03, 10, 0xC0];
        let out = b.core.app_kiss(b.at(2.0), &settings);
        assert!(to_modem_n(&out, 1).is_empty());
        assert!(!has(&out, |e| matches!(e, Event::Broadcast { .. })));
        assert_eq!(kiss_to(&out, 0).concat(), settings, "passed on unchanged");
        let ack = [0xC0, 0x0C, 0, 1, b'x', b'y', 0xC0];
        let out = b.core.app_kiss(b.at(3.0), &ack);
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"]);
        assert!(has(&out, |e| matches!(e, Event::Broadcast { bytes: 2 })));
        assert_eq!(kiss_to(&out, 0), [ack.to_vec()]);
    }

    #[test]
    fn k4_a_frame_cut_in_two_pauses_once_and_goes_out_whole() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        assert!(b.core.app_kiss(b.at(2.0), &KF[..3]).is_empty());
        let out = b.core.app_kiss(b.at(2.1), &KF[3..]);
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"]);
        assert_eq!(kiss_to(&out, 0), [KF.to_vec()]);
        // A new KISS connection doesn't finish the old one's frame.
        b.core.app_kiss(b.at(3.0), &KF[..3]);
        b.core.app_kiss_opened();
        assert_eq!(kiss_to(&b.core.app_kiss(b.at(4.0), &KF), 0), [KF.to_vec()]);
    }

    // -------------------------------------------------- timers that must not stay in the past

    /// The TX modem A doesn't listen when it isn't the TX modem; B does. Trimode with A as the
    /// TX modem, but not with B.
    fn trimode_until_b_is_tx() -> Bench {
        let fx = Fixups { broadcast_mode: -1, ..Fixups::default() };
        let spec = |n: &str, listen| ModemSpec { name: n.into(), modem: Some(Modem::Vara), fx: fx.clone(), listen };
        let mut b = Bench { core: Core::with_modems(fx.clone(), vec![spec("A", false), spec("B", true)], 0), t0: Instant::now() };
        b.core.modem_cmd_opened(0, b.at(0.0));
        b.core.modem_cmd_opened(1, b.at(0.0));
        b.core.app_cmd_reset(b.at(0.1));
        b.app(0.2, "MYCALL N0CALL");
        b.app(1.0, "LISTEN ON");
        b
    }

    /// Run the timers as the proxy does, up to `until`: a timer left in the past would make the
    /// station loop spin.
    fn run_timers(b: &mut Bench, until: f64) {
        while let Some(t) = b.core.next_deadline().filter(|&t| t <= b.at(until)) {
            b.core.tick(t);
            let next = b.core.next_deadline();
            assert!(next.is_none_or(|n| n > t), "the timer at {:?} stays in the past", t.duration_since(b.t0));
        }
    }

    #[test]
    fn no_stale_guard_time_after_a_tx_change() {
        let mut b = trimode_until_b_is_tx();
        mdm_n(&mut b, 0, 5.0, &["PENDING"]);
        mdm_n(&mut b, 0, 10.0, &["CANCELPENDING"]);
        assert!(b.core.relisten_at.is_some() && b.core.tail.is_some());
        b.core.set_tx_modem(b.at(11.0), "B").unwrap();
        assert!(!b.core.trimode());
        run_timers(&mut b, 200.0);
    }

    #[test]
    fn no_stale_broadcast_pause_after_a_tx_change() {
        let mut b = trimode_until_b_is_tx();
        b.app(5.0, "CQFRAME N0CALL-9 500");
        assert!(b.core.bcast_until.is_some());
        b.core.set_tx_modem(b.at(6.0), "B").unwrap();
        run_timers(&mut b, 200.0);
    }

    #[test]
    fn no_stale_session_tail_after_a_tx_change() {
        let mut b = trimode_until_b_is_tx();
        mdm_n(&mut b, 0, 5.0, &["PENDING"]);
        mdm_n(&mut b, 0, 10.0, &["CANCELPENDING", "PTT ON"]);
        run_timers(&mut b, 20.0);
        assert!(b.core.relisten_at.is_none() && b.core.tail.as_ref().is_some_and(|t| t.keyed));
        b.core.set_tx_modem(b.at(20.0), "B").unwrap();
        run_timers(&mut b, 200.0);
    }

    #[test]
    fn no_timer_stays_in_the_past_whatever_the_order() {
        // Every mix of events, in a repeatable random order.
        let mut seed = 1u32;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as usize % n
        };
        let modem = ["PENDING", "CANCELPENDING", "CONNECTED N1CALL N0CALL 500", "DISCONNECTED", "PTT ON", "PTT OFF",
            "BUSY ON", "BUSY OFF", "BUFFER 0", "BUFFER 50", "BITRATE (3) 321 BPS", "OK", "WRONG"];
        let app = ["LISTEN ON", "LISTEN OFF", "CONNECT N0CALL N1CALL", "DISCONNECT", "ABORT", "CQFRAME N0CALL-9 500", "CHAT ON", "BW500"];
        let kinds = [Modem::Vara, Modem::Mercury, Modem::Data2G];
        for _ in 0..300 {
            let fx = Fixups::default();
            let specs = (0..2 + pick(2))
                .map(|i| ModemSpec { name: format!("m{i}"), modem: Some(kinds[pick(3)]), fx: fx.clone(), listen: pick(2) == 0 })
                .collect::<Vec<_>>();
            let n = specs.len();
            let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
            for m in 0..n {
                b.core.modem_cmd_opened(m, b.at(0.0));
            }
            b.core.app_cmd_reset(b.at(0.1));
            b.app(0.2, "LISTEN ON");
            let mut s = 1.0;
            for _ in 0..80 {
                s += [0.1, 0.7, 2.0, 5.0, 40.0][pick(5)];
                run_timers(&mut b, s);
                let (m, t) = (pick(n), b.at(s));
                match pick(12) {
                    0..=5 => drop(mdm_n(&mut b, m, s, &[modem[pick(modem.len())]])),
                    6 | 7 => drop(b.app(s, app[pick(app.len())])),
                    8 => drop(b.core.app_kiss(t, &KF)),
                    9 => drop(b.core.set_tx_modem(t, &format!("m{m}"))),
                    10 => drop(b.core.app_data(t, b"\x00\x02hi")),
                    _ => match pick(4) {
                        0 => drop(b.core.force_disconnect(t)),
                        1 => {
                            b.core.modem_cmd_closed(m, t);
                            b.core.modem_cmd_opened(m, t);
                        }
                        2 => {
                            b.core.app_cmd_closed(t);
                            b.core.app_cmd_reset(t);
                        }
                        _ => {}
                    },
                }
            }
            run_timers(&mut b, s + 2000.0);
        }
    }

    #[test]
    fn p3_cq_frames_and_kiss_heard_on_any_modem_reach_varac_once() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        assert_eq!(to_app(&mdm_n(&mut b, 1, 2.0, &["CQFRAME N1CALL-9 500"])), ["CQFRAME N1CALL-9 500"]);
        let f = [0xC0, 0x00, b'x', b'y', 0xC0];
        assert_eq!(b.core.modem_kiss(1, b.at(3.0), &f).len(), 1, "from the other modem");
        let out = b.core.modem_kiss(0, b.at(3.5), &f);
        assert!(!out.iter().any(|o| matches!(o, Out::ToApp(..))), "same frame from the second modem");
        assert_eq!(b.core.modem_kiss(0, b.at(6.0), &f).len(), 1, "a repeat later is new");
    }

    #[test]
    fn p3_a_reconnecting_modem_gets_the_setup_then_listens() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        b.core.modem_cmd_closed(1, b.at(2.0));
        assert_eq!(tm_listening(&b, 2.0), [true, false]);
        let out = b.core.modem_cmd_opened(1, b.at(4.0));
        assert_eq!(to_modem_n(&out, 1), ["MYCALL N0CALL", "VERSION", "LISTEN ON"]);
        assert_eq!(tm_listening(&b, 4.0), [true, true]);
    }

    #[test]
    fn p3_varac_leaving_stops_every_modem_listening() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        let out = b.core.app_cmd_closed(b.at(2.0));
        assert_eq!(to_modem_n(&out, 0), ["LISTEN OFF"]);
        assert_eq!(to_modem_n(&out, 1), ["LISTEN OFF"]);
        // And a call heard then is not taken.
        assert!(to_app(&mdm_n(&mut b, 1, 3.0, &["PENDING"])).is_empty());
    }

    #[test]
    fn p3_tx_switch_keeps_both_listening_and_moves_calls() {
        let mut b = trimode_bench();
        b.app(1.0, "LISTEN ON");
        let out = b.core.set_tx_modem(b.at(2.0), "Mercury").unwrap();
        assert!(has(&out, |e| matches!(e, Event::TxModemChanged { .. })));
        assert_eq!(tm_listening(&b, 2.0), [true, true], "both still listen");
        assert_eq!(to_modem_n(&b.app(3.0, "CONNECT N0CALL N1CALL"), 1), ["CONNECT N0CALL N1CALL"]);
    }

    #[test]
    fn p3_a_modem_with_listen_off_stays_quiet() {
        let fx = Fixups { broadcast_mode: -1, ..Fixups::default() };
        let specs = vec![
            ModemSpec { name: "VARA".into(), modem: Some(Modem::Vara), fx: fx.clone(), listen: true },
            ModemSpec { name: "Mercury".into(), modem: Some(Modem::Mercury), fx: fx.clone(), listen: true },
            ModemSpec { name: "Data2G".into(), modem: Some(Modem::Data2G), fx: fx.clone(), listen: false },
        ];
        let mut b = Bench { core: Core::with_modems(fx, specs, 0), t0: Instant::now() };
        for m in 0..3 {
            b.core.modem_cmd_opened(m, b.at(0.0));
        }
        b.core.app_cmd_reset(b.at(0.1));
        let out = b.app(1.0, "LISTEN ON");
        assert_eq!(to_modem_n(&out, 1), ["LISTEN ON"]);
        assert!(to_modem_n(&out, 2).is_empty(), "already at LISTEN OFF");
        assert_eq!(tm_listening(&b, 1.0), [true, true, false]);
    }
}
