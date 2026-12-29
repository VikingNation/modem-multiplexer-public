//! The ARDOP driver: translates between the VARA host interface that `Core` speaks and ARDOP's
//! (ARDOP_Win from Winlink Express, and ardopcf). Plan: dev-notes/ardop-driver-plan.md.
//!
//! It sits between `Core` and an ARDOP modem's two TCP connections, so `Core` sees a VARA-style
//! modem (kind `Other`, no fix-ups):
//!
//! - **Command port.** Lines end in CR on both. VarAC's commands become ARDOP's (`LISTEN ON` ->
//!   `LISTEN TRUE`, `CONNECT A B` -> `ARQCALL B n`, `BW500` -> `ARQBW 500MAX`, ...), and each
//!   gets exactly one VARA reply (`OK`, or `WRONG` for one ARDOP has no equivalent of), made
//!   here, because `Core` counts replies to its own commands. ARDOP's own replies (`LISTEN now
//!   TRUE`, `FAULT ...`) are swallowed. ARDOP's notices become VARA's (`PTT TRUE` -> `PTT ON`,
//!   `CONNECTED B 500` -> `CONNECTED A B 500`, a failed call -> `DISCONNECTED`).
//! - **Data port.** ARDOP frames its data: to the TNC a 2-byte big-endian length then the
//!   bytes; from the TNC a 2-byte length (counting a 3-byte type: `ARQ`, `FEC`, `IDF`, `ERR`),
//!   the type, then the bytes. Only `ARQ` data (the connected session) reaches VarAC.
//! - **Keepalive.** VARA says `IAMALIVE` every 60 s and VarAC drops its connection after 300 s
//!   without one (seen on the bench 2026-12-22, in the middle of a session). ARDOP has no such
//!   line: the proxy asks `STATE` every minute, and ARDOP's answer becomes the `IAMALIVE`, so a
//!   hung ARDOP still goes quiet.
//! - **LISTEN waits for the end of a call or session.** ARDOP_Win ends a session on the spot,
//!   without telling the other station, when `LISTEN FALSE` follows `DISCONNECT`.
//! - **CQs, beacons and broadcasts** go out as ARDOP FEC transmissions in a format of the mux's own
//!   (`src/ardop_fec.rs`): only a station running this mux with ARDOP shows them. Core sees what
//!   VARA would say: `PENDING` when one is accepted, `CANCELPENDING` when it is off the air.

use crate::ardop_fec::{kiss_wire, Message, Reassembler};
use crate::ardop_speed::Speed;
use crate::core::Port;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How often the proxy asks ARDOP for its state (`Ardop::ask_alive`): VARA's IAMALIVE interval.
pub const ALIVE_SECS: u64 = 60;
/// Seconds without data after which ARDOP ends a session (ARQTIMEOUT; its own default, 120, ended
/// a chat on the bench 2026-12-22 while VarAC waits 5 minutes). 240 is ARDOP's documented most.
/// The other station's ARDOP has its own: the shorter one ends the session.
pub const IDLE_SECS: u32 = 240;
/// Call repeats for an outgoing call (ARQCALL: ARDOP_Win takes 2-30, ardopcf 2-15; BURSTCALL 1-30).
pub const CALL_REPEATS: u32 = 10;
/// FEC modes, 500 Hz wide or less as VarAC's calling channels are. A CQ fits one 32-byte frame.
const CQ_MODE: &str = "4FSK.500.100S";
const KISS_MODE: &str = "4FSK.500.100";
/// A broadcast that hasn't ended by then is given up: a busy channel holds it.
const FEC_MAX: Duration = Duration::from_secs(90);
/// Broadcasts waiting for the one going out.
const FEC_QUEUE: usize = 8;
/// The most data bytes in one frame to the TNC.
const MAX_FRAME: usize = 1024;

/// What a call into the translator produced.
#[derive(Debug, Default, PartialEq)]
pub struct Translated {
    /// Bytes for the ARDOP modem, on its own (wire) format.
    pub to_modem: Vec<(Port, Vec<u8>)>,
    /// Bytes for `Core`, in VARA's format, as if the modem had sent them.
    pub to_core: Vec<(Port, Vec<u8>)>,
    /// Lines for the log.
    pub notes: Vec<String>,
}

impl Translated {
    fn modem_line(&mut self, l: &str) {
        self.to_modem.push((Port::Cmd, cr(l)));
    }
    fn core_line(&mut self, l: &str) {
        self.to_core.push((Port::Cmd, cr(l)));
    }
    /// Data for the TNC, in its frames.
    fn modem_data(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(MAX_FRAME) {
            let mut f = Vec::with_capacity(chunk.len() + 2);
            f.extend_from_slice(&(chunk.len() as u16).to_be_bytes());
            f.extend_from_slice(chunk);
            self.to_modem.push((Port::Data, f));
        }
    }
}

fn cr(l: &str) -> Vec<u8> {
    let mut v = l.as_bytes().to_vec();
    v.push(b'\r');
    v
}

#[derive(Debug, Clone, PartialEq)]
enum Session {
    Idle,
    /// We called this station (ARQCALL).
    Calling(String),
    /// A station is calling us (PENDING).
    Answering,
    Connected,
}

/// A broadcast on its way out.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fec {
    /// The data was sent to the TNC; its BUFFER line comes next.
    Loading,
    /// FECSEND TRUE was sent.
    Asked,
    /// ARDOP is in its FECSEND state.
    Sending,
}

/// One ARDOP modem's translator. Its state follows the modem's connections: `opened` when the
/// command connection (re)opens.
#[derive(Debug)]
pub struct Ardop {
    mycall: Option<String>,
    /// The callsign an incoming call is for (ARDOP's `TARGET`): ours, or one of MYAUX.
    target: Option<String>,
    session: Session,
    /// The last PTT and BUSY passed to Core: ARDOP_Win repeats `PTT FALSE` about every 2 s
    /// while idle, and VARA reports only changes.
    ptt: Option<bool>,
    busy: Option<bool>,
    /// Partial lines.
    core_line: Vec<u8>,
    modem_line: Vec<u8>,
    /// Partial frames from the TNC's data port.
    data_in: Vec<u8>,
    /// Call with BURSTCALL when the TNC has it (`burst_call` in the configuration). Only a
    /// station with Burst Mode can answer such a call.
    burst: bool,
    /// The TNC's VERSION line had `BURSTCALL=1`.
    has_burst: bool,
    /// The call going out is a BURSTCALL.
    burst_out: bool,
    /// The LISTEN to send when the call or session is over.
    listen_after: Option<bool>,
    /// STATE was asked; its answer is the IAMALIVE.
    asked_alive: bool,
    /// VarAC's DISCONNECT went out while our call was unanswered.
    cancelling: bool,
    /// VarAC's last width is BW2750: 2400 Hz where the TNC has it. Kept when the TNC restarts.
    widest: bool,
    speed: Speed,
    /// The broadcast going out, and since when.
    fec: Option<(Fec, Instant)>,
    fec_queue: VecDeque<Message>,
    /// Core was told PENDING for our broadcasts, and not yet CANCELPENDING.
    broadcasting: bool,
    /// VarAC's call, waiting for our broadcast to end.
    call_held: Option<String>,
    heard: Reassembler,
}

impl Default for Ardop {
    fn default() -> Self {
        Self::new()
    }
}

impl Ardop {
    pub fn new() -> Self {
        Self::with_burst(false)
    }

    /// `burst`: call with BURSTCALL instead of ARQCALL when the TNC has it.
    pub fn with_burst(burst: bool) -> Self {
        Self {
            mycall: None,
            target: None,
            session: Session::Idle,
            ptt: None,
            busy: None,
            core_line: Vec::new(),
            modem_line: Vec::new(),
            data_in: Vec::new(),
            burst,
            has_burst: false,
            burst_out: false,
            listen_after: None,
            asked_alive: false,
            cancelling: false,
            widest: false,
            speed: Speed::new(),
            fec: None,
            fec_queue: VecDeque::new(),
            broadcasting: false,
            call_held: None,
            heard: Reassembler::default(),
        }
    }

    /// Core's CQ or broadcast. In a session ARDOP can't send one (Core holds KISS frames then).
    fn broadcast(&mut self, m: Message, t: &mut Translated) {
        let why = if self.session != Session::Idle {
            "a call or session is on"
        } else if self.fec_queue.len() >= FEC_QUEUE {
            "too many are waiting"
        } else {
            self.fec_queue.push_back(m);
            if !std::mem::replace(&mut self.broadcasting, true) {
                t.core_line("PENDING");
            }
            return self.next_broadcast(t);
        };
        t.notes.push(format!("CQ or broadcast not transmitted: {why}"));
        if !self.broadcasting {
            t.core_line("CANCELPENDING");
        }
    }

    /// Nothing on the air: the next broadcast, or, after the last, a call that waited.
    fn next_broadcast(&mut self, t: &mut Translated) {
        if self.fec.is_some() {
            return;
        }
        if let Some(m) = self.fec_queue.pop_front() {
            t.modem_line(&format!("FECMODE {}", if matches!(m, Message::Cq(_)) { CQ_MODE } else { KISS_MODE }));
            t.modem_data(&m.pack());
            self.fec = Some((Fec::Loading, Instant::now()));
            return;
        }
        if std::mem::take(&mut self.broadcasting) {
            t.core_line("CANCELPENDING");
        }
        if let Some(call) = self.call_held.take() {
            t.modem_line(&call);
        }
    }

    /// The broadcast going out failed.
    fn broadcast_failed(&mut self, why: &str, t: &mut Translated) {
        if let Some((state, _)) = self.fec.take() {
            if state != Fec::Loading {
                t.modem_line("FECSEND FALSE");
            }
            t.modem_line("PURGEBUFFER");
            t.notes.push(format!("CQ or broadcast not transmitted: {why}"));
            self.next_broadcast(t);
        }
    }

    /// Forget all broadcasts. Core isn't told.
    fn drop_broadcasts(&mut self) -> bool {
        self.fec = None;
        self.fec_queue.clear();
        self.call_held = None;
        std::mem::take(&mut self.broadcasting)
    }

    /// A line from ARDOP about our broadcast. True if it was one.
    fn broadcast_notice(&mut self, l: &str, word: &str, first: Option<&str>, t: &mut Translated) -> bool {
        let Some((state, since)) = self.fec else { return false };
        match (word, first) {
            ("BUFFER", n) => {
                if state == Fec::Loading && n != Some("0") {
                    self.fec = Some((Fec::Asked, since));
                    t.modem_line("FECSEND TRUE");
                }
            }
            ("NEWSTATE", Some("FECSEND")) => self.fec = Some((Fec::Sending, since)),
            ("NEWSTATE", Some("DISC")) if state == Fec::Sending => {
                self.fec = None;
                self.next_broadcast(t);
            }
            ("FAULT", _) if l.to_ascii_uppercase().contains("FEC") => self.broadcast_failed(&format!("ARDOP: {l}"), t),
            _ => return false,
        }
        true
    }

    /// No call, session or broadcast, and nothing half received: another program may take the modem.
    pub fn is_idle(&self) -> bool {
        self.session == Session::Idle
            && self.fec.is_none()
            && self.fec_queue.is_empty()
            && self.call_held.is_none()
            && self.ptt != Some(true)
            && self.modem_line.is_empty()
            && self.data_in.is_empty()
    }

    /// A `STATE` of ours hasn't been answered yet.
    pub fn state_asked(&self) -> bool {
        self.asked_alive
    }

    /// Every `ALIVE_SECS` while the command connection is open: ask ARDOP for its state.
    pub fn ask_alive(&mut self) -> Translated {
        self.asked_alive = true;
        let mut t = Translated::default();
        t.modem_line("STATE");
        if self.fec.is_some_and(|(_, since)| since.elapsed() > FEC_MAX) {
            self.broadcast_failed("ARDOP didn't finish it (is the channel busy?)", &mut t);
        }
        t
    }

    /// Back to idle: send the LISTEN that waited for it.
    fn idle(&mut self, t: &mut Translated) {
        self.cancelling = false;
        self.session = Session::Idle;
        self.burst_out = false;
        if let Some(on) = self.listen_after.take() {
            t.modem_line(if on { "LISTEN TRUE" } else { "LISTEN FALSE" });
        }
    }

    fn listen(&mut self, on: bool, t: &mut Translated) {
        if matches!(self.session, Session::Calling(_) | Session::Connected) {
            self.listen_after = Some(on);
            t.notes.push(format!("LISTEN {} waits for the end of the session", if on { "ON" } else { "OFF" }));
        } else {
            t.modem_line(if on { "LISTEN TRUE" } else { "LISTEN FALSE" });
        }
    }

    /// The command connection opened: what the TNC needs before anything else. `INITIALIZE`
    /// first (ardopcf requires it), connected mode, and SN reports (ARDOP_Win has them; ardopcf
    /// answers FAULT, which is swallowed).
    pub fn opened(&mut self) -> Translated {
        self.session = Session::Idle;
        self.target = None;
        self.ptt = None;
        self.busy = None;
        self.speed.reset();
        self.has_burst = false;
        self.burst_out = false;
        self.listen_after = None;
        self.asked_alive = false;
        self.core_line.clear();
        self.modem_line.clear();
        self.drop_broadcasts();
        self.heard = Reassembler::default();
        let mut t = Translated::default();
        // SPEEDREPORT (ARDOP_Win): see `ardop_speed.rs`.
        for l in ["INITIALIZE", "PROTOCOLMODE ARQ", "SNREPORT TRUE", "SPEEDREPORT TRUE"] {
            t.modem_line(l);
        }
        t.modem_line(&format!("ARQTIMEOUT {IDLE_SECS}"));
        // Broadcasts heard while waiting for calls, and ours: sent once, with no ID frame before
        // them (the callsign is in the message).
        for l in ["MONITOR TRUE", "FECREPEATS 0", "FECID FALSE"] {
            t.modem_line(l);
        }
        // MYCALL again, if VarAC gave it before the TNC restarted (Core replays it too, but
        // only while VarAC is connected).
        if let Some(c) = &self.mycall {
            t.modem_line(&format!("MYCALL {c}"));
        }
        t
    }

    /// A connection to the modem closed.
    pub fn closed(&mut self, port: Port) {
        match port {
            Port::Cmd => {
                self.modem_line.clear();
                self.session = Session::Idle;
                self.listen_after = None;
                self.asked_alive = false;
                self.drop_broadcasts();
            }
            Port::Data => self.data_in.clear(),
            Port::Kiss => {}
        }
    }

    /// Bytes `Core` sends to the modem.
    pub fn from_core(&mut self, port: Port, bytes: &[u8]) -> Translated {
        match port {
            Port::Cmd => {
                let mut t = Translated::default();
                self.core_line.extend_from_slice(bytes);
                while let Some(pos) = self.core_line.iter().position(|&c| c == b'\r') {
                    let raw: Vec<u8> = self.core_line.drain(..=pos).collect();
                    let l = String::from_utf8_lossy(&raw[..raw.len() - 1]).trim().to_string();
                    if !l.is_empty() {
                        self.command(&l, &mut t);
                    }
                }
                t
            }
            Port::Data => {
                let mut t = Translated::default();
                t.modem_data(bytes);
                t
            }
            // One whole frame (Core splits them). KISS settings mean nothing to ARDOP.
            Port::Kiss => {
                let mut t = Translated::default();
                if let Some(m) = Message::kiss(bytes) {
                    self.broadcast(m, &mut t);
                }
                t
            }
        }
    }

    /// One VARA command from `Core`.
    fn command(&mut self, l: &str, t: &mut Translated) {
        let mut w = l.split_whitespace();
        let word = w.next().unwrap_or("").to_ascii_uppercase();
        let args: Vec<&str> = w.collect();
        let reply = match word.as_str() {
            "MYCALL" => match args.first() {
                Some(c) => {
                    self.mycall = Some(c.to_string());
                    t.modem_line(&format!("MYCALL {c}"));
                    // VarAC's second callsign (its -T call) answers calls too.
                    if args.len() > 1 {
                        t.modem_line(&format!("MYAUX {}", args[1..].join(",")));
                    }
                    "OK"
                }
                None => "WRONG",
            },
            "LISTEN" => match args.first().map(|a| a.to_ascii_uppercase()) {
                Some(a) if a == "ON" => {
                    self.listen(true, t);
                    "OK"
                }
                Some(a) if a == "OFF" => {
                    self.listen(false, t);
                    "OK"
                }
                _ => "WRONG",
            },
            // CONNECT <from> <to> [VIA ...]: ARDOP calls from MYCALL.
            "CONNECT" => match args.get(1) {
                Some(to) => {
                    self.session = Session::Calling(to.to_string());
                    self.burst_out = self.burst && self.has_burst;
                    if self.burst && !self.has_burst {
                        t.notes.push("this ARDOP has no BURSTCALL: ordinary call".into());
                    }
                    let call = if self.burst_out { "BURSTCALL" } else { "ARQCALL" };
                    let line = format!("{call} {to} {CALL_REPEATS}");
                    if self.fec.is_some() {
                        t.notes.push("the call waits for the end of our broadcast".into());
                        self.call_held = Some(line);
                    } else {
                        t.modem_line(&line);
                    }
                    "OK"
                }
                None => "WRONG",
            },
            "DISCONNECT" if self.call_held.take().is_some() => {
                t.core_line("OK");
                return self.ended("the call was cancelled before it went out", t);
            }
            "DISCONNECT" => {
                self.cancelling = matches!(self.session, Session::Calling(_));
                t.modem_line("DISCONNECT");
                "OK"
            }
            "ABORT" => {
                t.modem_line("ABORT");
                t.core_line("OK");
                if self.fec.is_some() {
                    t.modem_line("PURGEBUFFER");
                }
                if self.drop_broadcasts() {
                    t.core_line("CANCELPENDING");
                }
                // ARDOP's ABORT ends the session at once and may say nothing more: tell Core
                // the way VARA does. A DISCONNECTED from ARDOP after this is swallowed.
                if self.session != Session::Idle {
                    self.idle(t);
                    t.core_line("DISCONNECTED");
                    t.notes.push("ABORT: session ended".into());
                }
                return;
            }
            // VARA's widths onto ARDOP's, never wider than VarAC asked for. Only an ARDOP_Win with
            // Burst Mode has 2400 Hz; ardopcf stops at 2000.
            "BW500" => {
                self.widest = false;
                t.modem_line("ARQBW 500MAX");
                "OK"
            }
            "BW2300" | "BW2750" => {
                self.widest = word == "BW2750";
                t.modem_line(if self.widest && self.has_burst { "ARQBW 2400MAX" } else { "ARQBW 2000MAX" });
                "OK"
            }
            "CLEANTXBUFFER" => {
                t.modem_line("PURGEBUFFER");
                "OK"
            }
            // The answer comes from ARDOP (VERSION ...), with no OK, as from VARA.
            "VERSION" => {
                t.modem_line("VERSION");
                return;
            }
            // VARA settings with no ARDOP meaning: accepted, nothing sent.
            "CHAT" | "IGNOREKISSDCD" | "COMPRESSION" | "PUBLIC" | "P2P" | "WINLINK" => "OK",
            "CQFRAME" => match Message::cq(&args.join(" ")) {
                Some(m) => {
                    t.core_line("OK");
                    return self.broadcast(m, t);
                }
                None => "WRONG",
            },
            _ => {
                t.notes.push(format!("no ARDOP equivalent of {l}: answered WRONG"));
                "WRONG"
            }
        };
        t.core_line(reply);
    }

    /// Bytes from the modem.
    /// `now`: when the bytes were read (it times ARDOP's transmissions).
    pub fn from_modem(&mut self, port: Port, bytes: &[u8], now: Instant) -> Translated {
        let mut t = Translated::default();
        match port {
            Port::Cmd => {
                self.modem_line.extend_from_slice(bytes);
                while let Some(pos) = self.modem_line.iter().position(|&c| c == b'\r') {
                    let raw: Vec<u8> = self.modem_line.drain(..=pos).collect();
                    let l = String::from_utf8_lossy(&raw[..raw.len() - 1]).trim().to_string();
                    if !l.is_empty() {
                        self.notice(&l, now, &mut t);
                    }
                }
            }
            Port::Data => {
                self.data_in.extend_from_slice(bytes);
                while self.data_in.len() >= 2 {
                    let size = u16::from_be_bytes([self.data_in[0], self.data_in[1]]) as usize;
                    if self.data_in.len() < size + 2 {
                        break;
                    }
                    let frame: Vec<u8> = self.data_in.drain(..size + 2).collect();
                    if size < 3 {
                        t.notes.push(format!("ARDOP data frame too short ({size} bytes): dropped"));
                        continue;
                    }
                    let kind = String::from_utf8_lossy(&frame[2..5]).to_ascii_uppercase();
                    let data = frame[5..].to_vec();
                    match kind.as_str() {
                        "ARQ" => t.to_core.push((Port::Data, data)),
                        "FEC" => match self.heard.feed(&data, now) {
                            Ok(Some(Message::Cq(c))) => t.core_line(&format!("CQFRAME {c}")),
                            Ok(Some(Message::Kiss(k))) => t.to_core.push((Port::Kiss, kiss_wire(&k))),
                            Ok(None) => {}
                            Err(e) => t.notes.push(e),
                        },
                        _ => t.notes.push(format!("ARDOP {kind} data ({} bytes) not passed to VarAC", data.len())),
                    }
                }
            }
            Port::Kiss => {}
        }
        t
    }

    /// The call failed or ended: VarAC is told once.
    fn ended(&mut self, why: &str, t: &mut Translated) {
        if self.session != Session::Idle {
            self.idle(t);
            t.core_line("DISCONNECTED");
        }
        t.notes.push(why.to_string());
    }

    /// One line from ARDOP's command port.
    fn notice(&mut self, l: &str, now: Instant, t: &mut Translated) {
        let mut w = l.split_whitespace();
        let word = w.next().unwrap_or("").to_ascii_uppercase();
        let args: Vec<&str> = w.collect();
        let first = args.first().map(|a| a.to_ascii_uppercase());
        // The answer to `ask_alive`: "STATE DISC".
        if word == "STATE" && std::mem::take(&mut self.asked_alive) {
            return t.core_line("IAMALIVE");
        }
        // A reply to a setting: "LISTEN now TRUE".
        if first.as_deref() == Some("NOW") {
            return;
        }
        if self.broadcast_notice(l, &word, first.as_deref(), t) {
            return;
        }
        match word.as_str() {
            "PTT" | "BUSY" => {
                let on = match first.as_deref() {
                    Some("TRUE") => true,
                    Some("FALSE") => false,
                    _ => return t.notes.push(format!("ARDOP: {l}")),
                };
                let last = if word == "PTT" { &mut self.ptt } else { &mut self.busy };
                if *last != Some(on) {
                    *last = Some(on);
                    t.core_line(&format!("{word} {}", if on { "ON" } else { "OFF" }));
                }
                if word == "PTT" {
                    if let Some(b) = self.speed.ptt(on, now) {
                        t.core_line(&b);
                    }
                }
            }
            "BUFFER" => t.core_line(&format!("BUFFER {}", args.first().unwrap_or(&"0"))),
            "PENDING" => {
                if self.session == Session::Idle {
                    self.session = Session::Answering;
                }
                t.core_line("PENDING");
            }
            "CANCELPENDING" => {
                if self.session == Session::Answering {
                    self.session = Session::Idle;
                }
                t.core_line("CANCELPENDING");
            }
            "TARGET" => self.target = args.first().map(|c| c.to_string()),
            // CONNECTED <other station> <bw> [VIA ...]. VARA names the caller first.
            "CONNECTED" => {
                let (Some(other), Some(bw)) = (args.first(), args.get(1)) else {
                    return t.notes.push(format!("ARDOP: {l} (not understood)"));
                };
                let me = self.mycall.clone().unwrap_or_default();
                let line = match std::mem::replace(&mut self.session, Session::Connected) {
                    Session::Calling(_) => format!("CONNECTED {me} {other} {bw}"),
                    _ => format!("CONNECTED {other} {} {bw}", self.target.take().unwrap_or(me)),
                };
                t.core_line(&line);
            }
            "DISCONNECTED" => self.ended("ARDOP: DISCONNECTED", t),
            "REJECTEDBW" | "REJECTEDBUSY" => self.ended(&format!("ARDOP: {l}"), t),
            "STATUS" => {
                let u = l.to_ascii_uppercase();
                // An unanswered call: "CONNECT TO <call> FAILED!" or "END ARQ CALL" (ardopcf
                // sends the second when the call sign was valid).
                let failed = u.contains("FAILED") || u.contains("REJECTED") || u.contains("END ARQ CALL");
                if failed && matches!(self.session, Session::Calling(_)) {
                    self.ended(&format!("ARDOP: {l}"), t);
                } else {
                    t.notes.push(format!("ARDOP: {l}"));
                }
            }
            "SPEED" => {
                if let Some(b) = self.speed.report(l) {
                    t.core_line(&b);
                }
            }
            // SN reports (SNREPORT TRUE): "SN 5" or "SN 5dB".
            "SN" => {
                let v: String = args.first().unwrap_or(&"").chars().filter(|c| c.is_ascii_digit() || *c == '-' || *c == '.').collect();
                if v.parse::<f64>().is_ok() {
                    t.core_line(&format!("SN {v}"));
                }
            }
            // "VERSION ARDOP_WIN_1.9.4.612 ARQCALLMAX=30 ..." (ARDOP_Win) or "VERSION
            // ardopcf_1.0.4.1.2": the program and version, without the capability words.
            "VERSION" => {
                let had = self.has_burst;
                self.has_burst = args.iter().any(|a| a.eq_ignore_ascii_case("BURSTCALL=1"));
                // BW2750 came before this was known (the TNC restarted under VarAC).
                if self.widest && self.has_burst && !had && self.session == Session::Idle {
                    t.modem_line("ARQBW 2400MAX");
                }
                let v = args.first().unwrap_or(&"?");
                let named = v.to_ascii_uppercase().contains("ARDOP");
                t.core_line(&if named { format!("VERSION {v}") } else { format!("VERSION ARDOP {v}") });
            }
            // ARDOP refused the Burst call before it began: an ordinary call instead, once.
            "FAULT" if self.burst_out && first.as_deref() == Some("BURSTCALL") => {
                self.burst_out = false;
                t.notes.push(format!("ARDOP: {l}; ordinary call instead"));
                if let Session::Calling(to) = &self.session {
                    let call = format!("ARQCALL {to} {CALL_REPEATS}");
                    t.modem_line(&call);
                }
            }
            "FAULT" => t.notes.push(format!("ARDOP: {l}")),
            // ARDOP has no session to end, so no DISCONNECTED follows. A call still coming in
            // (Answering) goes on, and ARDOP reports how it ends.
            // Our unanswered call was cancelled: ARDOP_Win says this and DISCONNECT NOW TRUE, but
            // no DISCONNECTED (bench, 2026-12-23).
            "NEWSTATE" if self.cancelling && first.as_deref() == Some("DISC") && matches!(self.session, Session::Calling(_)) => {
                self.ended("ARDOP: call cancelled", t)
            }
            "DISCONNECT" if first.as_deref() == Some("IGNORED") && self.session != Session::Answering => {
                self.ended("ARDOP: DISCONNECT IGNORED (no session)", t)
            }
            // Echoes of our commands, and notices VarAC has no use for.
            "INITIALIZE" | "ARQCALL" | "BURSTCALL" | "ABORT" | "DD" | "DISCONNECT" | "PROTOCOLMODE" | "LISTEN" | "MYCALL" | "MYAUX"
            | "ARQBW" | "PURGEBUFFER" | "SNREPORT" | "SPEEDREPORT" | "ARQTIMEOUT" | "NEWSTATE" | "STATE" | "INPUTPEAKS" | "PING" | "PINGACK"
            | "PINGREPLY" | "BW" | "ENCRYPTION" | "ENCRYPTED" => {}
            _ => t.notes.push(format!("ARDOP: {l}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[(Port, Vec<u8>)], port: Port) -> Vec<String> {
        v.iter()
            .filter(|(p, _)| *p == port)
            .flat_map(|(_, b)| String::from_utf8_lossy(b).split('\r').filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>())
            .collect()
    }
    fn core(a: &mut Ardop, s: &str) -> Translated {
        a.from_core(Port::Cmd, format!("{s}\r").as_bytes())
    }
    fn modem(a: &mut Ardop, s: &str) -> Translated {
        a.from_modem(Port::Cmd, format!("{s}\r").as_bytes(), Instant::now())
    }

    #[test]
    fn start_up() {
        let mut a = Ardop::new();
        assert_eq!(lines(&a.opened().to_modem, Port::Cmd), ["INITIALIZE", "PROTOCOLMODE ARQ", "SNREPORT TRUE", "SPEEDREPORT TRUE", "ARQTIMEOUT 240", "MONITOR TRUE", "FECREPEATS 0", "FECID FALSE"]);
        core(&mut a, "MYCALL N0CALL");
        // Reconnected: MYCALL again.
        assert_eq!(lines(&a.opened().to_modem, Port::Cmd).last().unwrap(), "MYCALL N0CALL");
    }

    #[test]
    fn varac_commands_one_reply_each() {
        let mut a = Ardop::new();
        let cases: &[(&str, &[&str], &str)] = &[
            ("MYCALL N0CALL N0CALL-T", &["MYCALL N0CALL", "MYAUX N0CALL-T"], "OK"),
            ("LISTEN ON", &["LISTEN TRUE"], "OK"),
            ("LISTEN OFF", &["LISTEN FALSE"], "OK"),
            ("BW500", &["ARQBW 500MAX"], "OK"),
            ("BW2300", &["ARQBW 2000MAX"], "OK"),
            ("BW2750", &["ARQBW 2000MAX"], "OK"),
            ("CLEANTXBUFFER", &["PURGEBUFFER"], "OK"),
            ("CHAT ON", &[], "OK"),
            ("IGNOREKISSDCD ON", &[], "OK"),
            ("CQFRAME N0CALL-9", &[], "WRONG"),
            ("TUNE ?", &[], "WRONG"),
            ("DISCONNECT", &["DISCONNECT"], "OK"),
        ];
        for (cmd, to_modem, reply) in cases {
            let t = core(&mut a, cmd);
            assert_eq!(lines(&t.to_modem, Port::Cmd), *to_modem, "{cmd}");
            assert_eq!(lines(&t.to_core, Port::Cmd), [*reply], "{cmd}");
        }
        // VERSION: the answer is ARDOP's, in VARA's wording, with no OK.
        let t = core(&mut a, "VERSION");
        assert_eq!(lines(&t.to_modem, Port::Cmd), ["VERSION"]);
        assert!(t.to_core.is_empty());
        // As ARDOP_Win 1.9.4.612 answered on the bench PC (2026-12-21), and ardopcf.
        let t = modem(&mut a, "VERSION ARDOP_WIN_1.9.4.612 ARQCALLMAX=30 CALLREADY=1 NEWCHANNEL=1");
        assert_eq!(lines(&t.to_core, Port::Cmd), ["VERSION ARDOP_WIN_1.9.4.612"]);
        let t = modem(&mut a, "VERSION 1.0.4.1.2");
        assert_eq!(lines(&t.to_core, Port::Cmd), ["VERSION ARDOP 1.0.4.1.2"]);
        // Two commands in one write, and a line split across writes.
        let t = a.from_core(Port::Cmd, b"LISTEN ON\rBW5");
        assert_eq!(lines(&t.to_core, Port::Cmd), ["OK"]);
        let t = a.from_core(Port::Cmd, b"00\r");
        assert_eq!(lines(&t.to_modem, Port::Cmd), ["ARQBW 500MAX"]);
    }

    #[test]
    fn widest_bandwidth_only_where_ardop_has_it() {
        const BURST: &str = "VERSION ARDOP_WIN_1.9.4.612 ARQCALLMAX=30 BURSTCALL=1 BURSTCALLMAX=30";
        let sent = |t: Translated| lines(&t.to_modem, Port::Cmd);
        // The version known first, as at VarAC's start-up.
        let mut a = Ardop::new();
        assert!(sent(modem(&mut a, BURST)).is_empty());
        assert_eq!(sent(core(&mut a, "BW2750")), ["ARQBW 2400MAX"]);
        assert!(sent(modem(&mut a, BURST)).is_empty(), "sent already");
        assert_eq!(sent(core(&mut a, "BW2300")), ["ARQBW 2000MAX"]);
        // The width first: 2000 Hz until the version is known, also after a restart of the TNC.
        let mut a = Ardop::new();
        assert_eq!(sent(core(&mut a, "BW2750")), ["ARQBW 2000MAX"]);
        assert_eq!(sent(modem(&mut a, BURST)), ["ARQBW 2400MAX"]);
        a.opened();
        assert_eq!(sent(modem(&mut a, BURST)), ["ARQBW 2400MAX"]);
        // VarAC chose a narrower one since; and TNCs without 2400 Hz.
        core(&mut a, "BW500");
        a.opened();
        assert!(sent(modem(&mut a, BURST)).is_empty());
        for v in ["VERSION ardopcf_1.0.4.1.2", "VERSION ARDOP_WIN_1.8.0.0 ARQCALLMAX=30"] {
            let mut a = Ardop::new();
            modem(&mut a, v);
            assert_eq!(sent(core(&mut a, "BW2750")), ["ARQBW 2000MAX"], "{v}");
            assert!(sent(modem(&mut a, v)).is_empty(), "{v}");
        }
    }

    #[test]
    fn ardop_replies_are_swallowed() {
        let mut a = Ardop::new();
        // As ARDOP_Win 1.9.4.612 answered (upper-case NOW, a double space, DISCONNECT IGNORED).
        for l in ["LISTEN NOW FALSE", "LISTEN NOW  TRUE", "PROTOCOLMODE NOW ARQ", "SNREPORT NOW TRUE", "ARQTIMEOUT NOW 240", "SPEEDREPORT NOW TRUE", "MYAUX NOW N0CALL-T",
            "ARQBW NOW 500MAX", "PURGEBUFFER", "STATE OFFLINE", "NEWSTATE OFFLINE", "DISCONNECT IGNORED", "LISTEN now TRUE", "MYCALL now N0CALL", "ARQCALL N1CALL 10", "INITIALIZE", "NEWSTATE DISC", "ABORT", "INPUTPEAKS -3 4"] {
            assert!(modem(&mut a, l).to_core.is_empty(), "{l}");
        }
        let t = modem(&mut a, "FAULT SNREPORT not recognized");
        assert!(t.to_core.is_empty());
        assert_eq!(t.notes.len(), 1);
    }

    /// ARDOP ended a session nobody typed in (bench, 2026-12-23): VarAC is told once, and a
    /// refused ARQTIMEOUT is only noted.
    #[test]
    fn idle_timeout() {
        let mut a = Ardop::new();
        let t = modem(&mut a, "FAULT ARQTIMEOUT 240 out of range");
        assert!(t.to_core.is_empty() && t.to_modem.is_empty());
        assert_eq!(t.notes.len(), 1);
        core(&mut a, "CONNECT N1CALL N0CALL");
        modem(&mut a, "CONNECTED N0CALL 500");
        assert!(modem(&mut a, "STATUS BURST STREAM FAILURE: NO DATA FOR 240 SECONDS (ARQTIMEOUT)").to_core.is_empty());
        assert_eq!(lines(&modem(&mut a, "DISCONNECTED").to_core, Port::Cmd), ["DISCONNECTED"]);
    }

    #[test]
    fn notices_become_varas() {
        let mut a = Ardop::new();
        for (from, to) in [("PTT TRUE", "PTT ON"), ("PTT FALSE", "PTT OFF"), ("BUSY TRUE", "BUSY ON"), ("BUSY FALSE", "BUSY OFF"), ("BUFFER 120", "BUFFER 120"), ("SN 7", "SN 7"), ("SN -3dB", "SN -3")] {
            assert_eq!(lines(&modem(&mut a, from).to_core, Port::Cmd), [to], "{from}");
        }
    }

    #[test]
    fn ptt_and_busy_only_when_they_change() {
        let mut a = Ardop::new();
        // ARDOP_Win says PTT FALSE about every 2 s while idle: VarAC hears it once.
        assert_eq!(lines(&modem(&mut a, "PTT FALSE").to_core, Port::Cmd), ["PTT OFF"]);
        assert!(modem(&mut a, "PTT FALSE").to_core.is_empty());
        assert_eq!(lines(&modem(&mut a, "PTT TRUE").to_core, Port::Cmd), ["PTT ON"]);
        assert!(modem(&mut a, "PTT TRUE").to_core.is_empty());
        assert_eq!(lines(&modem(&mut a, "BUSY TRUE").to_core, Port::Cmd), ["BUSY ON"]);
        assert!(modem(&mut a, "BUSY TRUE").to_core.is_empty());
        // A reconnected TNC: its first PTT counts again.
        a.opened();
        assert_eq!(lines(&modem(&mut a, "PTT TRUE").to_core, Port::Cmd), ["PTT ON"]);
    }

    #[test]
    fn outgoing_call() {
        let mut a = Ardop::new();
        core(&mut a, "MYCALL N0CALL");
        let t = core(&mut a, "CONNECT N0CALL N1CALL");
        assert_eq!(lines(&t.to_modem, Port::Cmd), [format!("ARQCALL N1CALL {CALL_REPEATS}")]);
        assert_eq!(lines(&t.to_core, Port::Cmd), ["OK"]);
        assert_eq!(lines(&modem(&mut a, "CONNECTED N1CALL 500").to_core, Port::Cmd), ["CONNECTED N0CALL N1CALL 500"]);
        assert_eq!(lines(&modem(&mut a, "DISCONNECTED").to_core, Port::Cmd), ["DISCONNECTED"]);
        // A second DISCONNECTED (idle) is swallowed.
        assert!(modem(&mut a, "DISCONNECTED").to_core.is_empty());
    }

    #[test]
    fn failed_calls_are_disconnected_once() {
        for fail in ["REJECTEDBUSY N1CALL", "REJECTEDBW N1CALL", "STATUS CONNECT TO N1CALL FAILED!", "STATUS END ARQ CALL", "STATUS ARQ CONNECTION REJECTED BY N1CALL"] {
            let mut a = Ardop::new();
            core(&mut a, "MYCALL N0CALL");
            core(&mut a, "CONNECT N0CALL N1CALL");
            assert_eq!(lines(&modem(&mut a, fail).to_core, Port::Cmd), ["DISCONNECTED"], "{fail}");
            assert!(modem(&mut a, "DISCONNECTED").to_core.is_empty(), "{fail}");
        }
        // A STATUS line while idle is only logged.
        let mut a = Ardop::new();
        let t = modem(&mut a, "STATUS CONNECT TO N1CALL FAILED!");
        assert!(t.to_core.is_empty());
    }

    #[test]
    fn incoming_call() {
        let mut a = Ardop::new();
        core(&mut a, "MYCALL N0CALL N0CALL-T");
        assert!(modem(&mut a, "TARGET N0CALL-T").to_core.is_empty());
        assert_eq!(lines(&modem(&mut a, "PENDING").to_core, Port::Cmd), ["PENDING"]);
        assert_eq!(lines(&modem(&mut a, "CONNECTED N1CALL 2000").to_core, Port::Cmd), ["CONNECTED N1CALL N0CALL-T 2000"]);
        // No TARGET: our MYCALL.
        modem(&mut a, "DISCONNECTED");
        modem(&mut a, "PENDING");
        assert_eq!(lines(&modem(&mut a, "CONNECTED N2CALL 500").to_core, Port::Cmd), ["CONNECTED N2CALL N0CALL 500"]);
    }

    #[test]
    fn abort_ends_the_session_once() {
        let mut a = Ardop::new();
        core(&mut a, "MYCALL N0CALL");
        core(&mut a, "CONNECT N0CALL N1CALL");
        let t = core(&mut a, "ABORT");
        assert_eq!(lines(&t.to_modem, Port::Cmd), ["ABORT"]);
        assert_eq!(lines(&t.to_core, Port::Cmd), ["OK", "DISCONNECTED"]);
        assert!(modem(&mut a, "DISCONNECTED").to_core.is_empty());
        // Idle: just OK.
        assert_eq!(lines(&core(&mut a, "ABORT").to_core, Port::Cmd), ["OK"]);
    }

    /// DISCONNECT when ARDOP has no session to end: it answers DISCONNECT IGNORED and nothing
    /// more, so VarAC is told here.
    #[test]
    fn ignored_disconnect_ends_the_call_once() {
        let mut s = Station::new();
        s.varac("MYCALL N0CALL N0CALL-T");
        assert_eq!(s.varac("CONNECT N0CALL N1CALL"), ["OK"]);
        assert_eq!(s.varac("DISCONNECT"), ["OK"]);
        assert_eq!(s.tnc(Port::Cmd, b"DISCONNECT IGNORED\r"), ["DISCONNECTED"]);
        assert!(s.tnc(Port::Cmd, b"DISCONNECT IGNORED\rDISCONNECTED\r").is_empty());
        // A call coming in goes on: ARDOP says how it ends.
        let mut a = Ardop::new();
        modem(&mut a, "PENDING");
        assert!(modem(&mut a, "DISCONNECT IGNORED").to_core.is_empty());
        // ARDOP took the DISCONNECT (ardopcf): its own DISCONNECTED ends the call.
        let mut a = Ardop::new();
        core(&mut a, "CONNECT N0CALL N1CALL");
        core(&mut a, "DISCONNECT");
        for l in ["DISCONNECT NOW TRUE", "STATUS INITIATING ARQ DISCONNECT"] {
            assert!(modem(&mut a, l).to_core.is_empty(), "{l}");
        }
        assert_eq!(lines(&modem(&mut a, "DISCONNECTED").to_core, Port::Cmd), ["DISCONNECTED"]);
    }

    /// Bench, 2026-12-23: VarAC waited 150 s, for the watchdog, after cancelling a call.
    #[test]
    fn cancelled_call_ends_at_once() {
        let mut s = Station::new();
        s.varac("MYCALL N0CALL N0CALL-T");
        s.varac("CONNECT N0CALL N1CALL");
        assert!(s.tnc(Port::Cmd, b"NEWSTATE ISS\r").is_empty());
        assert_eq!(s.varac("DISCONNECT"), ["OK"]);
        assert_eq!(s.tnc(Port::Cmd, b"NEWSTATE DISC\rDISCONNECT NOW TRUE\r"), ["DISCONNECTED"]);
        // Once, also if ARDOP says it after all; and the next call is a new one.
        assert!(s.tnc(Port::Cmd, b"DISCONNECTED\r").is_empty());
        s.varac("CONNECT N0CALL N1CALL");
        assert!(s.tnc(Port::Cmd, b"NEWSTATE DISC\r").is_empty(), "not cancelled: the STATUS line ends it");
        assert_eq!(s.tnc(Port::Cmd, b"STATUS CONNECT TO N1CALL FAILED!\r"), ["DISCONNECTED"]);
        // Answered just as it was cancelled: the session's own DISCONNECTED ends it.
        s.varac("CONNECT N0CALL N1CALL");
        s.varac("DISCONNECT");
        s.tnc(Port::Cmd, b"CONNECTED N1CALL 500\r");
        assert!(s.tnc(Port::Cmd, b"NEWSTATE DISC\r").is_empty());
        assert_eq!(s.tnc(Port::Cmd, b"DISCONNECTED\r"), ["DISCONNECTED"]);
    }

    /// VarAC went away in a session: LISTEN FALSE after DISCONNECT made ARDOP_Win drop the link
    /// without telling the other station (bench, 2026-12-22).
    #[test]
    fn listen_waits_for_the_end_of_the_session() {
        let mut a = Ardop::new();
        core(&mut a, "CONNECT N0CALL N1CALL");
        modem(&mut a, "CONNECTED N1CALL 500");
        assert_eq!(lines(&core(&mut a, "DISCONNECT").to_modem, Port::Cmd), ["DISCONNECT"]);
        let t = core(&mut a, "LISTEN OFF");
        assert!(t.to_modem.is_empty());
        assert_eq!(lines(&t.to_core, Port::Cmd), ["OK"]);
        let t = modem(&mut a, "DISCONNECTED");
        assert_eq!(lines(&t.to_modem, Port::Cmd), ["LISTEN FALSE"]);
        assert_eq!(lines(&t.to_core, Port::Cmd), ["DISCONNECTED"]);
        // Sent once. The last one wins; ABORT releases it too.
        assert!(modem(&mut a, "DISCONNECTED").to_modem.is_empty());
        core(&mut a, "CONNECT N0CALL N1CALL");
        core(&mut a, "LISTEN OFF");
        core(&mut a, "LISTEN ON");
        assert_eq!(lines(&core(&mut a, "ABORT").to_modem, Port::Cmd), ["ABORT", "LISTEN TRUE"]);
        // A call still coming in: LISTEN FALSE goes at once (ARDOP_Win answers CANCELPENDING).
        modem(&mut a, "PENDING");
        assert_eq!(lines(&core(&mut a, "LISTEN OFF").to_modem, Port::Cmd), ["LISTEN FALSE"]);
        // A new connection to ARDOP starts clean.
        core(&mut a, "CONNECT N0CALL N1CALL");
        core(&mut a, "LISTEN OFF");
        a.closed(Port::Cmd);
        a.opened();
        assert!(modem(&mut a, "DISCONNECTED").to_modem.is_empty());
    }

    #[test]
    fn varac_leaving_a_session_through_core() {
        let mut s = Station::new();
        s.varac("MYCALL N0CALL N0CALL-T");
        s.varac("LISTEN ON");
        s.varac("CONNECT N0CALL N1CALL");
        s.tnc(Port::Cmd, b"CONNECTED N1CALL 500\r");
        s.wire.clear();
        let outs = s.core.app_cmd_closed(s.t0);
        s.run(outs);
        assert_eq!(s.wire, ["DISCONNECT"]);
        s.tnc(Port::Cmd, b"DISCONNECT NOW TRUE\rDISCONNECTED\r");
        assert_eq!(s.wire, ["DISCONNECT", "LISTEN FALSE"]);
    }

    /// VarAC drops its connection after 300 s without IAMALIVE.
    #[test]
    fn state_answer_is_iamalive() {
        let mut s = Station::new();
        s.varac("MYCALL N0CALL N0CALL-T");
        // Not asked: nothing for VarAC.
        assert!(s.tnc(Port::Cmd, b"STATE DISC\r").is_empty());
        assert_eq!(lines(&s.a.ask_alive().to_modem, Port::Cmd), ["STATE"]);
        assert_eq!(s.tnc(Port::Cmd, b"STATE DISC\r"), ["IAMALIVE"]);
        assert!(s.tnc(Port::Cmd, b"STATE DISC\r").is_empty(), "once for each question");
        // In a session too.
        s.varac("CONNECT N0CALL N1CALL");
        s.tnc(Port::Cmd, b"CONNECTED N1CALL 500\r");
        s.a.ask_alive();
        assert_eq!(s.tnc(Port::Cmd, b"STATE ISS\r"), ["IAMALIVE"]);
    }

    #[test]
    fn burst_calls() {
        const V: &str = "VERSION ARDOP_WIN_1.9.4.612 ARQCALLMAX=30 BURSTCALL=1 BURSTCALLMAX=30";
        let called = |a: &mut Ardop| lines(&core(a, "CONNECT N0CALL N1CALL").to_modem, Port::Cmd);
        // Off by default, whatever the TNC has.
        let mut a = Ardop::new();
        modem(&mut a, V);
        assert_eq!(called(&mut a), [format!("ARQCALL N1CALL {CALL_REPEATS}")]);
        // On: only with a TNC that has it.
        let mut a = Ardop::with_burst(true);
        assert_eq!(called(&mut a), [format!("ARQCALL N1CALL {CALL_REPEATS}")]);
        let mut a = Ardop::with_burst(true);
        modem(&mut a, V);
        assert_eq!(called(&mut a), [format!("BURSTCALL N1CALL {CALL_REPEATS}")]);
        assert!(modem(&mut a, "BURSTCALL N1CALL 10").to_core.is_empty(), "the echo");
        assert_eq!(lines(&modem(&mut a, "CONNECTED N1CALL 500").to_core, Port::Cmd), ["CONNECTED  N1CALL 500"]);
        modem(&mut a, "DISCONNECTED");
        // Refused by ARDOP: an ordinary call, once, and VarAC isn't told.
        called(&mut a);
        let t = modem(&mut a, "FAULT BURSTCALL requires ARQBW 2400MAX, 2000MAX, 1000MAX or 500MAX");
        assert_eq!(lines(&t.to_modem, Port::Cmd), [format!("ARQCALL N1CALL {CALL_REPEATS}")]);
        assert!(t.to_core.is_empty());
        assert!(modem(&mut a, "FAULT BURSTCALL modem is not idle").to_modem.is_empty());
    }

    /// Core and the translator wired as the proxy's actor wires them: Core's output to the
    /// modem goes through the translator, whose replies go back into Core.
    struct Station {
        core: crate::core::Core,
        a: Ardop,
        t0: std::time::Instant,
        /// What went to VarAC (command port, lines) and to ARDOP (wire, command lines).
        app: Vec<String>,
        wire: Vec<String>,
        app_data: Vec<u8>,
        app_kiss: Vec<u8>,
        /// What went to ARDOP's data port, without its framing.
        wire_data: Vec<Vec<u8>>,
    }

    impl Station {
        fn new() -> Self {
            use crate::config::Fixups;
            use crate::core::{Core, Modem, ModemSpec};
            let fx = Fixups::default();
            let spec = ModemSpec { name: "ARDOP".into(), modem: Some(Modem::Other), fx: fx.clone(), listen: true };
            let mut s = Station { core: Core::with_modems(fx, vec![spec], 0), a: Ardop::new(), t0: std::time::Instant::now(), app: vec![], wire: vec![], app_data: vec![], app_kiss: vec![], wire_data: vec![] };
            s.core.hold_kiss_in_session(0);
            s.wire.extend(lines(&s.a.opened().to_modem, Port::Cmd));
            let outs = s.core.modem_cmd_opened(0, s.t0);
            s.run(outs);
            s
        }
        fn run(&mut self, outs: Vec<crate::core::Out>) {
            use crate::core::Out;
            let mut q: std::collections::VecDeque<Out> = outs.into();
            while let Some(o) = q.pop_front() {
                match o {
                    Out::ToApp(Port::Cmd, b) => self.app.extend(lines(&[(Port::Cmd, b)], Port::Cmd)),
                    Out::ToApp(Port::Data, b) => self.app_data.extend(b),
                    Out::ToApp(Port::Kiss, b) => self.app_kiss.extend(b),
                    Out::ToModem(_, p, b) => {
                        let t = self.a.from_core(p, &b);
                        self.sent(&t);
                        for (p, r) in t.to_core {
                            q.extend(match p {
                                Port::Cmd => self.core.modem_cmd(0, self.t0, &r),
                                Port::Kiss => self.core.modem_kiss(0, self.t0, &r),
                                _ => self.core.modem_data(0, self.t0, &r),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        fn sent(&mut self, t: &Translated) {
            self.wire.extend(lines(&t.to_modem, Port::Cmd));
            self.wire_data.extend(t.to_modem.iter().filter(|(p, _)| *p == Port::Data).map(|(_, b)| b[2..].to_vec()));
        }
        fn varac_kiss(&mut self, b: &[u8]) -> Vec<String> {
            self.app.clear();
            let outs = self.core.app_kiss(self.t0, b);
            self.run(outs);
            std::mem::take(&mut self.app)
        }
        /// ARDOP hears this, one FEC frame of 64 bytes at a time.
        fn hears(&mut self, b: &[u8]) -> Vec<String> {
            let framed = b.chunks(64).flat_map(|c| [&((c.len() + 3) as u16).to_be_bytes()[..], b"FEC", c].concat()).collect::<Vec<u8>>();
            self.tnc(Port::Data, &framed)
        }
        fn varac(&mut self, l: &str) -> Vec<String> {
            self.app.clear();
            let outs = self.core.app_cmd(self.t0, format!("{l}\r").as_bytes());
            self.run(outs);
            std::mem::take(&mut self.app)
        }
        fn tnc(&mut self, port: Port, b: &[u8]) -> Vec<String> {
            self.app.clear();
            let t = self.a.from_modem(port, b, self.t0);
            self.sent(&t);
            for (p, r) in t.to_core {
                let outs = match p {
                    Port::Cmd => self.core.modem_cmd(0, self.t0, &r),
                    Port::Kiss => self.core.modem_kiss(0, self.t0, &r),
                    _ => self.core.modem_data(0, self.t0, &r),
                };
                self.run(outs);
            }
            std::mem::take(&mut self.app)
        }
    }

    #[test]
    fn varac_session_through_core() {
        let mut s = Station::new();
        // The mux's own VERSION question at start-up: answered by ARDOP, not passed to VarAC.
        assert!(s.wire.contains(&"VERSION".to_string()));
        assert!(s.tnc(Port::Cmd, b"VERSION ARDOP_WIN_1.9.4.612 ARQCALLMAX=30\r").is_empty());
        let _ = s.varac("VERSION"); // VarAC's own question is VarAC's
        assert_eq!(s.tnc(Port::Cmd, b"VERSION ARDOP_WIN_1.9.4.612 WINLINK=1\r"), ["VERSION ARDOP_WIN_1.9.4.612"]);
        // VarAC's start-up, as recorded from VarAC: one reply to each.
        for (cmd, reply) in [("BW500", "OK"), ("CHAT ON", "OK"), ("LISTEN ON", "OK"), ("IGNOREKISSDCD ON", "OK"), ("MYCALL N0CALL N0CALL-T", "OK"), ("TUNE ?", "WRONG")] {
            assert_eq!(s.varac(cmd), [reply], "{cmd}");
        }
        assert!(s.wire.contains(&"MYCALL N0CALL".to_string()) && s.wire.contains(&"LISTEN TRUE".to_string()));
        // ARDOP's own replies reach nobody.
        assert!(s.tnc(Port::Cmd, b"LISTEN now TRUE\rMYCALL now N0CALL\r").is_empty());
        // A call out.
        assert_eq!(s.varac("CONNECT N0CALL N1CALL"), ["OK"]);
        assert!(s.wire.iter().any(|l| l.starts_with("ARQCALL N1CALL ")));
        assert_eq!(s.tnc(Port::Cmd, b"PTT TRUE\rPTT FALSE\r"), ["PTT ON", "PTT OFF"]);
        let got = s.tnc(Port::Cmd, b"CONNECTED N1CALL 500\r");
        assert!(got.iter().any(|l| l == "CONNECTED N0CALL N1CALL 500"), "{got:?}");
        // Data both ways.
        let outs = s.core.app_data(s.t0, b"hi there");
        s.wire.clear();
        s.run(outs);
        s.tnc(Port::Data, b"\x00\x05ARQok");
        assert_eq!(s.app_data, b"ok");
        // ARDOP's speed report reaches VarAC as VARA's.
        let got = s.tnc(Port::Cmd, b"SPEED 4/N/500 RX BURST 256-ARY OFDM | 470 B PAYLOAD | RATE 4208/6480 | LDPC 3/3\r");
        assert_eq!(got, ["BITRATE (4)  1790 bps RX"]);
        // The other station hangs up.
        let got = s.tnc(Port::Cmd, b"DISCONNECTED\r");
        assert!(got.iter().any(|l| l == "DISCONNECTED"), "{got:?}");
        // VarAC calls again and gives up: ABORT gets OK, then DISCONNECTED, once.
        assert_eq!(s.varac("CONNECT N0CALL N2CALL"), ["OK"]);
        let got = s.varac("ABORT");
        assert_eq!(got.iter().filter(|l| *l == "OK").count(), 1, "{got:?}");
        assert_eq!(got.iter().filter(|l| *l == "DISCONNECTED").count(), 1, "{got:?}");
        assert!(s.tnc(Port::Cmd, b"ABORT\rDISCONNECTED\r").is_empty());
    }

    /// VarAC's broadcast frame, with an escaped byte in the text.
    fn broadcast_frame() -> Vec<u8> {
        let mut f = vec![0xC0, 0x01];
        f.extend([0x82, 0x98, 0x98, 0x40, 0x40, 0x40, 0x40, 0x60, 0x9C, 0x60, 0x86, 0x82, 0x98, 0x98, 0x40, 0x61, 0x03, 0xF0]);
        f.extend([b'x'; 150]);
        f.extend([0xDB, 0xDC, 0xC0]);
        f
    }

    /// As ARDOP_Win 1.9.5.621 answered on the bench (2026-12-26).
    const FEC_ONE_KEYDOWN: &[u8] = b"NEWSTATE FECSEND\rFECSEND NOW TRUE\rPTT TRUE\rPTT FALSE\rBUFFER 0\rNEWSTATE DISC\rPTT FALSE\r";

    #[test]
    fn cq_and_broadcast_from_one_station_to_the_other() {
        let (mut a, mut b) = (Station::new(), Station::new());
        for s in [&mut a, &mut b] {
            s.varac("MYCALL N0CALL");
            s.varac("LISTEN ON");
        }
        // A CQ: what VarAC sees is what VARA would say.
        a.wire.clear();
        assert_eq!(a.varac("CQFRAME N0CALL-1 500"), ["OK", "PENDING"]);
        assert_eq!(a.wire, [format!("FECMODE {CQ_MODE}")]);
        assert_eq!(a.wire_data.len(), 1);
        assert!(a.wire_data[0].len() <= 32, "one frame");
        assert!(a.tnc(Port::Cmd, b"FECMODE NOW 4FSK.500.100S\rBUFFER 21\r").is_empty());
        assert_eq!(a.wire.last().unwrap(), "FECSEND TRUE");
        assert_eq!(a.tnc(Port::Cmd, FEC_ONE_KEYDOWN), ["PTT ON", "PTT OFF", "CANCELPENDING"]);
        assert_eq!(b.hears(&a.wire_data[0].clone()), ["CQFRAME N0CALL-1 500"]);
        // A broadcast, over several frames.
        assert_eq!(a.varac_kiss(&broadcast_frame()), ["PENDING"]);
        a.tnc(Port::Cmd, b"BUFFER 180\r");
        assert_eq!(a.wire.last().unwrap(), "FECSEND TRUE");
        assert_eq!(a.tnc(Port::Cmd, FEC_ONE_KEYDOWN), ["PTT ON", "PTT OFF", "CANCELPENDING"]);
        b.hears(&a.wire_data[1].clone());
        assert_eq!(b.app_kiss, broadcast_frame());
        // Neither left anything behind: an incoming call is a call, and BUFFER is VarAC's again.
        assert_eq!(a.tnc(Port::Cmd, b"PENDING\r"), ["PENDING"]);
        assert_eq!(a.core.status(a.t0).state, crate::core::State::Answering);
    }

    #[test]
    fn broadcasts_go_one_at_a_time_and_a_call_waits_for_them() {
        let mut s = Station::new();
        s.varac("MYCALL N0CALL");
        assert_eq!(s.varac("CQFRAME N0CALL-1 500"), ["OK", "PENDING"]);
        assert!(s.varac_kiss(&broadcast_frame()).is_empty(), "PENDING once");
        assert_eq!(s.wire_data.len(), 1);
        s.tnc(Port::Cmd, b"BUFFER 21\r");
        assert_eq!(s.varac("CONNECT N0CALL N1CALL"), ["OK"]);
        assert!(!s.wire.iter().any(|l| l.starts_with("ARQCALL")));
        assert_eq!(s.tnc(Port::Cmd, FEC_ONE_KEYDOWN), ["PTT ON", "PTT OFF"]);
        assert_eq!(s.wire_data.len(), 2, "the second one");
        s.tnc(Port::Cmd, b"BUFFER 180\r");
        assert_eq!(s.tnc(Port::Cmd, FEC_ONE_KEYDOWN), ["PTT ON", "PTT OFF", "CANCELPENDING"]);
        assert_eq!(s.wire.last().unwrap(), &format!("ARQCALL N1CALL {CALL_REPEATS}"));
        // In the session a broadcast is held by Core until it is over.
        s.tnc(Port::Cmd, b"CONNECTED N1CALL 500\r");
        s.varac_kiss(&broadcast_frame());
        assert_eq!(s.wire_data.len(), 2);
        // A call that never went out ends at once.
        let mut s = Station::new();
        s.varac("CQFRAME N0CALL-1 500");
        s.varac("CONNECT N0CALL N1CALL");
        let got = s.varac("ABORT");
        assert_eq!(got.iter().filter(|l| *l == "DISCONNECTED").count(), 1, "{got:?}");
        assert!(got.contains(&"CANCELPENDING".to_string()), "{got:?}");
        s.tnc(Port::Cmd, b"NEWSTATE DISC\rBUFFER 0\r");
        assert!(!s.wire.iter().any(|l| l.starts_with("ARQCALL")));
    }

    #[test]
    fn a_broadcast_ardop_does_not_send_is_reported() {
        // Refused.
        let mut a = Ardop::new();
        core(&mut a, "CQFRAME N0CALL-1 500");
        modem(&mut a, "BUFFER 21");
        let t = modem(&mut a, "FAULT StartFEC failed for FECSEND TRUE.");
        assert_eq!(lines(&t.to_core, Port::Cmd), ["CANCELPENDING"]);
        assert_eq!(lines(&t.to_modem, Port::Cmd), ["FECSEND FALSE", "PURGEBUFFER"]);
        assert!(t.notes[0].contains("not transmitted"), "{:?}", t.notes);
        // Never finished: the channel stayed busy.
        core(&mut a, "CQFRAME N0CALL-1 500");
        assert_eq!(lines(&a.ask_alive().to_modem, Port::Cmd), ["STATE"]);
        a.fec = a.fec.map(|(s, t)| (s, t.checked_sub(FEC_MAX + Duration::from_secs(1)).unwrap()));
        let t = a.ask_alive();
        assert_eq!(lines(&t.to_core, Port::Cmd), ["CANCELPENDING"]);
        assert!(t.notes[0].contains("not transmitted"));
        // During a session: not at all.
        modem(&mut a, "CONNECTED N1CALL 500");
        let t = core(&mut a, "CQFRAME N0CALL-1 500");
        assert_eq!(lines(&t.to_core, Port::Cmd), ["OK", "CANCELPENDING"]);
        assert!(t.to_modem.is_empty() && t.notes[0].contains("not transmitted"));
    }

    #[test]
    fn data_framing_both_ways() {
        let mut a = Ardop::new();
        let t = a.from_core(Port::Data, b"hello");
        assert_eq!(t.to_modem, [(Port::Data, b"\x00\x05hello".to_vec())]);
        // Long writes are split into frames.
        let big = vec![b'x'; MAX_FRAME + 10];
        let t = a.from_core(Port::Data, &big);
        assert_eq!(t.to_modem.len(), 2);
        assert_eq!(&t.to_modem[1].1[..2], &[0, 10]);
        // From the TNC: length counts the type; frames split across reads; FEC is dropped.
        let mut wire = b"\x00\x08ARQhello".to_vec();
        wire.extend_from_slice(b"\x00\x06FECabc\x00\x05ARQ");
        wire.extend_from_slice(b"h");
        let t1 = a.from_modem(Port::Data, &wire[..7], Instant::now());
        assert!(t1.to_core.is_empty());
        let t2 = a.from_modem(Port::Data, &wire[7..], Instant::now());
        assert_eq!(t2.to_core, [(Port::Data, b"hello".to_vec())]);
        assert_eq!(t2.notes.len(), 1, "FEC frame noted");
        let t3 = a.from_modem(Port::Data, b"i", Instant::now());
        assert_eq!(t3.to_core, [(Port::Data, b"hi".to_vec())]);
    }
}
