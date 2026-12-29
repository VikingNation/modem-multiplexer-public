//! ARDOP's own host interface for another program: Winlink Express (RMS Express) connects to the
//! mux as if it were ARDOP_Win (`host_port`, usually 8200, and the port after it).
//! Plan and captures: dev-notes/winlink-ardop-plan.md.
//!
//! Nothing is translated: whole command lines and whole data records go through as they came.
//! One program has the modem at a time:
//!
//! - **Taking over.** The mux first reads the settings Winlink Express is about to change. What
//!   Express sends meanwhile waits.
//! - **`CLOSE`**, at the end of an Express session, would close ARDOP: the mux answers it itself.
//! - **Handing back.** Nobody keys the radio for Express any more, so a call or session still up is
//!   aborted and a Morse ID not yet started is dropped. Once ARDOP is quiet the settings are put
//!   back, and VarAC has the modem again.

use crate::ardop_speed::Speed;
use crate::core::{CoreStatus, Port, State};
use std::time::{Duration, Instant};

/// Settings that would outlast an Express session, in the order they are put back. ARDOP's width,
/// callsign and LISTEN come back with VarAC's setup, and the rest with `Ardop::opened`.
const SAVE: [&str; 6] = ["RADIOCTRL", "DRIVELEVEL", "CWID", "AUTOBREAK", "ENCRYPTION", "CODEC"];
/// The longest wait for the answers to those questions.
const SAVE_MAX: Duration = Duration::from_secs(5);
/// The longest wait for ARDOP to go quiet when handing back.
const RETURN_MAX: Duration = Duration::from_secs(30);
/// After an ABORT ARDOP can still transmit (4.2 s later on the bench, 2026-12-22).
const ABORT_TAIL: Duration = Duration::from_secs(6);
/// Time between `STATE` questions while waiting for quiet.
const ASK_EVERY: Duration = Duration::from_millis(500);
/// A command line longer than this isn't one (ARDOP's own limit).
const MAX_LINE: usize = 65_535;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// VarAC's side has the modem.
    Free,
    /// Express is connected; the settings are being read.
    Saving,
    Owned,
    /// Express has gone; waiting for ARDOP to be quiet.
    Returning,
}

/// What a call produced.
#[derive(Debug, Default, PartialEq)]
pub struct HostOut {
    pub to_modem: Vec<(Port, Vec<u8>)>,
    pub to_host: Vec<(Port, Vec<u8>)>,
    pub notes: Vec<String>,
    /// Close Express's connections (after `to_host`).
    pub close: bool,
    /// The modem is VarAC's again (after `to_modem`).
    pub done: bool,
}

impl HostOut {
    fn modem_line(&mut self, l: &str) {
        self.to_modem.push((Port::Cmd, format!("{l}\r").into_bytes()));
    }
}

/// What the status page shows of Express's session, read from the lines that pass.
#[derive(Debug, Default)]
struct View {
    mycall: Option<String>,
    /// The station called or connected to, and the width.
    other: Option<String>,
    bw: Option<String>,
    /// Express called (or else was called).
    called: bool,
    /// An incoming call's own target callsign.
    target: Option<String>,
    sn: Option<f64>,
    bitrate: Option<String>,
    queued: u64,
    busy: bool,
    listening: bool,
    version: Option<String>,
    heard: Option<Instant>,
    speed: Speed,
}

#[derive(Debug)]
pub struct ArdopHost {
    phase: Phase,
    /// `STATE` answers still to come; the last one ends the wait for the mux's own replies.
    state_due: usize,
    saved: Vec<(&'static str, String)>,
    /// The phase ends by itself at this time.
    until: Option<Instant>,
    /// Returning: not quiet before this time, and when to ask next.
    not_before: Option<Instant>,
    ask_at: Option<Instant>,
    /// What Express sent while the settings were read.
    waiting: Vec<(Port, Vec<u8>)>,
    host_line: Vec<u8>,
    host_data: Vec<u8>,
    modem_line: Vec<u8>,
    modem_data: Vec<u8>,
    ptt: bool,
    /// A call or session is up, or one is coming in.
    active: bool,
    state: State,
    view: View,
}

/// Whole CR-terminated lines from the front of `buf`, each with its CR.
fn take_lines(buf: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    while let Some(pos) = buf.iter().position(|&c| c == b'\r') {
        v.push(buf.drain(..=pos).collect());
    }
    if buf.len() > MAX_LINE {
        buf.clear();
    }
    v
}

/// Whole records (2-byte big-endian length, then that many bytes) from the front of `buf`. A part
/// of one is never passed on: if the sender then left, all that follows would be misread.
fn take_records(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    let mut end = 0;
    while let Some(h) = buf.get(end..end + 2) {
        let next = end + 2 + u16::from_be_bytes([h[0], h[1]]) as usize;
        if next > buf.len() {
            break;
        }
        end = next;
    }
    (end > 0).then(|| buf.drain(..end).collect())
}

fn words(raw: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(raw).split_whitespace().map(str::to_ascii_uppercase).collect()
}

impl Default for ArdopHost {
    fn default() -> Self {
        Self::new()
    }
}

impl ArdopHost {
    pub fn new() -> Self {
        Self {
            phase: Phase::Free,
            state_due: 0,
            saved: Vec::new(),
            until: None,
            not_before: None,
            ask_at: None,
            waiting: Vec::new(),
            host_line: Vec::new(),
            host_data: Vec::new(),
            modem_line: Vec::new(),
            modem_data: Vec::new(),
            ptt: false,
            active: false,
            state: State::Idle,
            view: View::default(),
        }
    }

    /// The modem isn't VarAC's now.
    pub fn has_modem(&self) -> bool {
        self.phase != Phase::Free
    }
    /// Express is connected.
    pub fn connected(&self) -> bool {
        matches!(self.phase, Phase::Saving | Phase::Owned)
    }
    #[cfg(test)]
    fn ptt(&self) -> bool {
        self.has_modem() && self.ptt
    }
    /// The caller first, as VARA has it: `<caller> <called> <bandwidth>`.
    fn link(&self) -> Option<String> {
        if !matches!(self.state, State::Connected | State::Disconnecting) {
            return None;
        }
        let v = &self.view;
        let (other, me) = (v.other.as_deref()?, v.target.as_ref().or(v.mycall.as_ref()).map_or("?", String::as_str));
        let (a, b) = if v.called { (me, other) } else { (other, me) };
        Some(format!("{a} {b} {}", v.bw.as_deref().unwrap_or("")).trim_end().to_string())
    }

    /// While Express has modem `m`, the station's status is that of its session. The core sees
    /// that modem as not connected and itself as idle.
    pub fn show(&self, s: &mut CoreStatus, m: usize, now: Instant) {
        if !self.has_modem() {
            return;
        }
        let v = &self.view;
        s.state = self.state;
        s.link = self.link();
        s.sn = v.sn;
        s.bitrate = v.bitrate.clone();
        s.ptt = self.ptt;
        s.queued = v.queued;
        s.queued_shown = None;
        s.cq = false;
        s.modem_silent = false;
        s.modem_rx_ago = v.heard.map(|t| now.saturating_duration_since(t).as_secs_f64());
        if v.mycall.is_some() {
            s.mycall = v.mycall.clone();
        }
        if let Some(row) = s.modems.get_mut(m) {
            row.connected = true;
            row.version = v.version.clone();
            row.busy = v.busy;
            row.ptt = self.ptt;
            row.session = self.state != State::Idle;
            row.silent = false;
            row.listening = v.listening;
            row.sn = v.sn;
            row.rx_ago = s.modem_rx_ago;
        }
    }

    fn ended(&mut self, o: &mut HostOut) {
        if let (Some(l), true) = (self.link(), self.has_modem()) {
            o.notes.push(format!("Winlink Express's session ended: {l}"));
        }
        self.active = false;
        self.state = State::Idle;
        self.view.other = None;
        self.view.bw = None;
        self.view.target = None;
        self.view.queued = 0;
    }

    /// Express's command connection opened and the station is free. `state_asked`: the mux's last
    /// `STATE` hasn't been answered yet.
    pub fn take(&mut self, now: Instant, state_asked: bool, version: Option<String>) -> HostOut {
        *self = Self::new();
        self.view.version = version;
        self.phase = Phase::Saving;
        self.until = Some(now + SAVE_MAX);
        self.state_due = 1 + usize::from(state_asked);
        let mut o = HostOut::default();
        for s in SAVE {
            o.modem_line(s);
        }
        // Its answer comes after all the others.
        o.modem_line("STATE");
        o
    }

    /// Bytes from Express.
    pub fn from_host(&mut self, port: Port, bytes: &[u8], now: Instant) -> HostOut {
        let mut o = HostOut::default();
        if !self.connected() {
            return o;
        }
        match port {
            Port::Cmd => {
                self.host_line.extend_from_slice(bytes);
                for raw in take_lines(&mut self.host_line) {
                    let w = words(&raw);
                    match w.first().map(String::as_str) {
                        None => continue,
                        Some("CLOSE") => {
                            o.to_host.push((Port::Cmd, b"CLOSE\r".to_vec()));
                            self.give_back(now, "Winlink Express closed its session", &mut o);
                            return o;
                        }
                        Some("ARQCALL" | "BURSTCALL") => {
                            self.active = true;
                            if self.state == State::Idle {
                                self.state = State::Calling;
                                self.view.called = true;
                                self.view.other = w.get(1).cloned();
                            }
                        }
                        Some("MYCALL") if w.len() > 1 => self.view.mycall = w.get(1).cloned(),
                        Some("DISCONNECT" | "ABORT") if self.state != State::Idle => self.state = State::Disconnecting,
                        _ => {}
                    }
                    self.pass(Port::Cmd, raw, &mut o);
                }
            }
            Port::Data => {
                self.host_data.extend_from_slice(bytes);
                if let Some(r) = take_records(&mut self.host_data) {
                    self.pass(Port::Data, r, &mut o);
                }
            }
            Port::Kiss => {}
        }
        o
    }

    fn pass(&mut self, port: Port, bytes: Vec<u8>, o: &mut HostOut) {
        if self.phase == Phase::Saving {
            self.waiting.push((port, bytes));
        } else {
            o.to_modem.push((port, bytes));
        }
    }

    /// Express's command connection closed without a `CLOSE`.
    pub fn host_gone(&mut self, now: Instant) -> HostOut {
        let mut o = HostOut::default();
        if self.connected() {
            self.give_back(now, "Winlink Express's connection closed", &mut o);
        }
        o
    }

    /// The operator's Force disconnect; a second press, while disconnecting, aborts.
    pub fn force_disconnect(&mut self) -> HostOut {
        let mut o = HostOut::default();
        if self.phase == Phase::Owned && self.active {
            o.modem_line(if self.state == State::Disconnecting { "ABORT" } else { "DISCONNECT" });
            self.state = State::Disconnecting;
        }
        o
    }

    /// The connection to ARDOP is gone, and its session and settings with it.
    pub fn modem_lost(&mut self) {
        *self = Self::new();
    }

    fn give_back(&mut self, now: Instant, why: &str, o: &mut HostOut) {
        // Never sent: Express left before the settings were read.
        let untouched = self.phase == Phase::Saving;
        self.phase = Phase::Returning;
        self.until = Some(now + RETURN_MAX);
        self.not_before = None;
        self.ask_at = None;
        self.waiting.clear();
        self.host_line.clear();
        self.host_data.clear();
        o.close = true;
        o.notes.push(why.to_string());
        if !untouched {
            if self.active {
                o.modem_line("ABORT");
                o.notes.push("its call or session was still up: aborted".into());
                self.not_before = Some(now + ABORT_TAIL);
                self.state = State::Disconnecting;
            }
            for l in ["LISTEN FALSE", "PURGEBUFFER", "CWID FALSE"] {
                o.modem_line(l);
            }
        }
        self.ask_state(o);
    }

    fn ask_state(&mut self, o: &mut HostOut) {
        self.state_due += 1;
        self.ask_at = None;
        o.modem_line("STATE");
    }

    fn start(&mut self, o: &mut HostOut) {
        self.phase = Phase::Owned;
        self.until = None;
        o.to_modem.append(&mut self.waiting);
    }

    fn finish(&mut self, o: &mut HostOut) {
        for (k, v) in std::mem::take(&mut self.saved) {
            // FALSE is how they already are, or how Express leaves them.
            if !(matches!(k, "RADIOCTRL" | "CODEC") && v == "FALSE") {
                o.modem_line(&format!("{k} {v}"));
            }
        }
        *self = Self::new();
        o.done = true;
    }

    /// Bytes from ARDOP while VarAC doesn't have it.
    pub fn from_modem(&mut self, port: Port, bytes: &[u8], now: Instant) -> HostOut {
        let mut o = HostOut::default();
        match port {
            Port::Cmd => {
                self.modem_line.extend_from_slice(bytes);
                for raw in take_lines(&mut self.modem_line) {
                    self.modem_says(raw, now, &mut o);
                    if o.done {
                        break;
                    }
                }
            }
            Port::Data => {
                self.modem_data.extend_from_slice(bytes);
                if let Some(r) = take_records(&mut self.modem_data) {
                    if self.phase == Phase::Owned {
                        o.to_host.push((Port::Data, r));
                    }
                }
            }
            Port::Kiss => {}
        }
        o
    }

    fn modem_says(&mut self, raw: Vec<u8>, now: Instant, o: &mut HostOut) {
        let w = words(&raw);
        let first = w.get(1).map_or("", String::as_str);
        let linked = matches!(self.state, State::Connected | State::Disconnecting) && self.view.bw.is_some();
        self.view.heard = Some(now);
        match w.first().map_or("", String::as_str) {
            "PTT" => {
                self.ptt = first == "TRUE";
                if let Some(b) = self.view.speed.ptt(self.ptt, now) {
                    self.view.bitrate = Some(b);
                }
            }
            "BUSY" => self.view.busy = first == "TRUE",
            "BUFFER" => self.view.queued = first.parse().unwrap_or(0),
            "SN" => {
                if let Ok(n) = first.trim_end_matches("DB").parse::<f64>() {
                    self.view.sn = Some(n);
                }
            }
            "SPEED" => {
                if let Some(b) = self.view.speed.report(String::from_utf8_lossy(&raw).trim()) {
                    self.view.bitrate = Some(b);
                }
            }
            "MYCALL" if first == "NOW" && w.len() > 2 => self.view.mycall = w.get(2).cloned(),
            "LISTEN" if first == "NOW" => self.view.listening = w.get(2).is_some_and(|x| x == "TRUE"),
            "VERSION" if w.len() > 1 => self.view.version = Some(format!("VERSION {first}")),
            "TARGET" => self.view.target = w.get(1).cloned(),
            "CONNECTED" if w.len() > 1 => {
                self.active = true;
                if self.state != State::Calling {
                    self.view.called = false;
                }
                self.state = State::Connected;
                self.view.other = w.get(1).cloned();
                self.view.bw = w.get(2).cloned();
                if let Some(l) = self.link() {
                    o.notes.push(format!("Winlink Express's session: {l}"));
                }
            }
            // The Burst Mode width, a few seconds into the session.
            "BW" if self.state == State::Connected && first.parse::<u32>().is_ok() => self.view.bw = w.get(1).cloned(),
            "PENDING" => {
                self.active = true;
                if self.state == State::Idle {
                    self.state = State::Answering;
                }
            }
            "CANCELPENDING" if !linked && self.state != State::Calling => self.ended(o),
            "DISCONNECTED" => self.ended(o),
            "NEWSTATE" => {
                if matches!(first, "DISC" | "OFFLINE") {
                    self.ended(o);
                } else {
                    self.active = true;
                }
            }
            // The call was refused.
            "FAULT" if !linked && w.iter().any(|x| x.ends_with("ARQCALL") || x.ends_with("BURSTCALL")) => self.ended(o),
            "STATE" if self.phase != Phase::Owned => {
                self.state_due = self.state_due.saturating_sub(1);
                if self.state_due > 0 {
                    return;
                }
                if self.phase == Phase::Saving {
                    self.start(o);
                } else if !self.ptt && matches!(first, "DISC" | "OFFLINE") && self.not_before.is_none_or(|t| now >= t) {
                    self.finish(o);
                } else {
                    self.ask_at = Some(now + ASK_EVERY);
                }
                return;
            }
            k if self.phase == Phase::Saving => {
                let known = SAVE.iter().find(|s| **s == k);
                let real = k != "ENCRYPTION" || matches!(first, "OFF" | "RANDOM" | "FIXED");
                if let (Some(k), true, 2) = (known, real, w.len()) {
                    if !self.saved.iter().any(|(s, _)| s == k) {
                        self.saved.push((k, first.to_string()));
                    }
                }
            }
            _ => {}
        }
        if self.phase == Phase::Owned {
            o.to_host.push((Port::Cmd, raw));
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        [self.until, self.ask_at].into_iter().flatten().min()
    }

    pub fn tick(&mut self, now: Instant) -> HostOut {
        let mut o = HostOut::default();
        if self.until.is_some_and(|t| now >= t) {
            if self.phase == Phase::Saving {
                o.notes.push("ARDOP didn't give all its settings: they may not be put back".into());
                self.start(&mut o);
            } else {
                o.notes.push("ARDOP didn't go quiet in 30 s after Winlink Express: VarAC gets it anyway".into());
                self.finish(&mut o);
            }
        } else if self.ask_at.is_some_and(|t| now >= t) {
            self.ask_state(&mut o);
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(v: &[(Port, Vec<u8>)]) -> String {
        v.iter().filter(|(p, _)| *p == Port::Cmd).map(|(_, b)| String::from_utf8_lossy(b).replace('\r', "|")).collect()
    }
    fn cmd(s: &str) -> Vec<u8> {
        s.replace('|', "\r").into_bytes()
    }
    const SETTINGS: &str = "RADIOCTRL FALSE|DRIVELEVEL 70|CWID FALSE|AUTOBREAK TRUE|ENCRYPTION OFF|CODEC TRUE|STATE DISC|";

    fn owned(t: Instant) -> ArdopHost {
        let mut h = ArdopHost::new();
        assert_eq!(text(&h.take(t, false, None).to_modem), "RADIOCTRL|DRIVELEVEL|CWID|AUTOBREAK|ENCRYPTION|CODEC|STATE|");
        let o = h.from_modem(Port::Cmd, &cmd(SETTINGS), t);
        assert!(o.to_host.is_empty(), "the mux's own answers aren't Express's");
        assert!(h.connected());
        h
    }

    /// Winlink Express 1.8.6.13's start-up, as captured 2026-12-28.
    #[test]
    fn express_start_up_waits_for_the_settings_then_passes() {
        let t = Instant::now();
        let mut h = ArdopHost::new();
        h.take(t, true, None);
        assert!(h.from_host(Port::Cmd, b"INITIALIZE\r", t).to_modem.is_empty());
        // The answer to the STATE asked before is not the end of the settings.
        assert!(h.from_modem(Port::Cmd, b"STATE DISC\r", t).to_modem.is_empty());
        assert_eq!(text(&h.from_modem(Port::Cmd, &cmd(SETTINGS), t).to_modem), "INITIALIZE|");
        let start = "RADIOCTRL FALSE|PROTOCOLMODE ARQ|ARQBW 2000MAX|ARQBW 2400MAX|ARQTIMEOUT 90|DRIVELEVEL 90|MYCALL N0CALL|\
                     CWID TRUE|ENCRYPTION OFF|AUTOBREAK TRUE|LISTEN TRUE|VERSION|WINLINK-HF|CODEC TRUE|";
        assert_eq!(text(&h.from_host(Port::Cmd, &cmd(start), t).to_modem), start);
        let answers = "INITIALIZE|LISTEN NOW  TRUE|BUSY FALSE|";
        assert_eq!(text(&h.from_modem(Port::Cmd, &cmd(answers), t).to_host), answers, "byte for byte, two spaces too");
    }

    #[test]
    fn close_is_answered_here_and_the_settings_come_back() {
        let t = Instant::now();
        let mut h = owned(t);
        h.from_host(Port::Cmd, b"DRIVELEVEL 90\rCWID TRUE\r", t);
        h.from_modem(Port::Cmd, b"DRIVELEVEL NOW 90\rCWID NOW TRUE\r", t);
        let o = h.from_host(Port::Cmd, b"CLOSE\r", t);
        assert_eq!(text(&o.to_host), "CLOSE|");
        assert!(o.close && !o.done);
        assert_eq!(text(&o.to_modem), "LISTEN FALSE|PURGEBUFFER|CWID FALSE|STATE|", "never CLOSE; no session to abort");
        // Still sending its Morse ID: wait for the end of it.
        let o = h.from_modem(Port::Cmd, b"PTT TRUE\rCWID NOW FALSE\rSTATE DISC\r", t);
        assert!(!o.done && o.to_host.is_empty() && h.ptt());
        assert!(h.tick(t + Duration::from_millis(100)).to_modem.is_empty());
        let later = t + Duration::from_secs(1);
        assert_eq!(text(&h.tick(later).to_modem), "STATE|");
        let o = h.from_modem(Port::Cmd, b"PTT FALSE\rSTATE DISC\r", later);
        assert!(o.done && !h.has_modem());
        assert_eq!(text(&o.to_modem), "DRIVELEVEL 70|CWID FALSE|AUTOBREAK TRUE|ENCRYPTION OFF|CODEC TRUE|");
        assert_eq!(h.next_deadline(), None);
    }

    /// The user's own on-air session of 2026-12-28 (calls changed): the page shows it as any other.
    #[test]
    fn the_session_is_shown_like_varacs() {
        use crate::config::Fixups;
        use crate::core::{Core, Modem, ModemSpec};
        let spec = |n: &str| ModemSpec { name: n.into(), modem: Some(Modem::Other), fx: Fixups::default(), listen: true };
        let core = Core::with_modems(Fixups::default(), vec![spec("VARA"), spec("ARDOP")], 0);
        let t = Instant::now();
        let show = |h: &ArdopHost| {
            let mut s = core.status(t);
            h.show(&mut s, 1, t);
            s
        };
        let mut h = owned(t);
        h.from_host(Port::Cmd, b"MYCALL N0CALL\r", t);
        h.from_modem(Port::Cmd, &cmd("MYCALL NOW N0CALL|LISTEN NOW  TRUE|VERSION ARDOP_WIN_1.9.5.622 ARQCALLMAX=30|"), t);
        let s = show(&h);
        assert_eq!((s.state, s.link, s.mycall.as_deref()), (State::Idle, None, Some("N0CALL")));
        assert!(s.modems[1].connected && s.modems[1].listening && !s.modems[1].session && !s.modems[0].connected);
        assert_eq!(s.modems[1].version.as_deref(), Some("VERSION ARDOP_WIN_1.9.5.622"));
        h.from_host(Port::Cmd, b"ARQCALL N1CALL 10\r", t);
        assert_eq!((show(&h).state, show(&h).link), (State::Calling, None));
        let o = h.from_modem(Port::Cmd, &cmd("NEWSTATE ISS|PTT TRUE|PTT FALSE|CONNECTED N1CALL 2000|"), t);
        assert_eq!(o.notes, ["Winlink Express's session: N0CALL N1CALL 2000"]);
        h.from_modem(Port::Cmd, &cmd("BW 2400|SN 3.4|BUFFER 86|PTT TRUE|"), t);
        h.from_modem(Port::Cmd, b"SPEED 4/N/2400 TX BURST QPSK OFDM | 11 B PAYLOAD | RATE 1616/6480 | LDPC 2/2 | 444 BPS\r", t);
        let s = show(&h);
        assert_eq!((s.state, s.link.as_deref()), (State::Connected, Some("N0CALL N1CALL 2400")));
        assert_eq!((s.sn, s.queued, s.ptt), (Some(3.4), 86, true));
        assert_eq!(s.bitrate.as_deref(), Some("BITRATE (4)  444 bps TX"));
        assert!(s.modems[1].session && s.modems[1].ptt && !s.modems[0].session);
        assert_eq!(text(&h.force_disconnect().to_modem), "DISCONNECT|");
        assert_eq!(show(&h).state, State::Disconnecting);
        assert_eq!(text(&h.force_disconnect().to_modem), "ABORT|");
        let o = h.from_modem(Port::Cmd, &cmd("PTT FALSE|DISCONNECTED|NEWSTATE DISC|"), t);
        assert_eq!(o.notes, ["Winlink Express's session ended: N0CALL N1CALL 2400"], "once");
        assert_eq!((show(&h).state, show(&h).link, show(&h).queued), (State::Idle, None, 0));
        // An incoming call: the caller first.
        h.from_modem(Port::Cmd, &cmd("PENDING|"), t);
        assert_eq!(show(&h).state, State::Answering);
        h.from_modem(Port::Cmd, &cmd("TARGET N0CALL-5|NEWSTATE IRS|CONNECTED N2CALL 500|"), t);
        assert_eq!(show(&h).link.as_deref(), Some("N2CALL N0CALL-5 500"));
    }

    #[test]
    fn express_lost_in_a_session_aborts_it() {
        let t = Instant::now();
        let mut h = owned(t);
        h.from_host(Port::Cmd, b"ARQCALL N1CALL 10\r", t);
        h.from_modem(Port::Cmd, b"NEWSTATE ISS\rCONNECTED N1CALL 2000\r", t);
        assert_eq!(h.view.other.as_deref(), Some("N1CALL"));
        let o = h.host_gone(t);
        assert_eq!(text(&o.to_modem), "ABORT|LISTEN FALSE|PURGEBUFFER|CWID FALSE|STATE|");
        // Quiet now, but it can still transmit: not yet.
        assert!(!h.from_modem(Port::Cmd, b"ABORT\rDISCONNECTED\rSTATE DISC\r", t).done);
        let later = t + ABORT_TAIL;
        assert_eq!(text(&h.tick(later).to_modem), "STATE|");
        assert!(h.from_modem(Port::Cmd, b"STATE DISC\r", later).done);
    }

    #[test]
    fn a_refused_or_failed_call_leaves_nothing_to_abort() {
        let t = Instant::now();
        for answer in ["FAULT ARQCALL MODEM IS NOT IDLE|", "NEWSTATE ISS|STATUS CONNECT TO N1CALL FAILED!|NEWSTATE DISC|"] {
            let mut h = owned(t);
            h.from_host(Port::Cmd, b"ARQCALL N1CALL 10\r", t);
            assert_eq!(text(&h.from_modem(Port::Cmd, &cmd(answer), t).to_host), answer);
            assert!(!text(&h.host_gone(t).to_modem).contains("ABORT"), "{answer}");
        }
    }

    #[test]
    fn only_whole_lines_and_records_pass() {
        let t = Instant::now();
        let mut h = owned(t);
        assert!(h.from_host(Port::Data, &[0, 3, b'A'], t).to_modem.is_empty());
        let o = h.from_host(Port::Data, &[b'\r', b'C', 0, 1, b'D', 0], t);
        assert_eq!(o.to_modem, [(Port::Data, vec![0, 3, b'A', b'\r', b'C', 0, 1, b'D'])]);
        assert!(h.from_modem(Port::Data, &[0, 5, b'A', b'R'], t).to_host.is_empty());
        assert_eq!(h.from_modem(Port::Data, b"Qhi", t).to_host, [(Port::Data, b"\0\x05ARQhi".to_vec())]);
        assert!(h.from_host(Port::Cmd, b"ARQC", t).to_modem.is_empty());
        assert_eq!(text(&h.from_host(Port::Cmd, b"ALL N1CALL 10\r", t).to_modem), "ARQCALL N1CALL 10|");
    }

    #[test]
    fn a_silent_modem_holds_nobody_for_good() {
        let t = Instant::now();
        let mut h = ArdopHost::new();
        h.take(t, false, None);
        h.from_host(Port::Cmd, b"INITIALIZE\r", t);
        assert_eq!(text(&h.tick(t + SAVE_MAX).to_modem), "INITIALIZE|");
        h.host_gone(t);
        assert!(h.tick(t + RETURN_MAX).done);
        assert!(!h.has_modem() && h.next_deadline().is_none());
    }

    #[test]
    fn leaving_before_the_settings_are_read_changes_nothing() {
        let t = Instant::now();
        let mut h = ArdopHost::new();
        h.take(t, false, None);
        h.from_host(Port::Cmd, b"INITIALIZE\r", t);
        assert_eq!(text(&h.host_gone(t).to_modem), "STATE|");
        // Two STATEs are out: the first is the end of the settings.
        assert!(!h.from_modem(Port::Cmd, b"STATE DISC\r", t).done);
        assert!(h.from_modem(Port::Cmd, b"STATE DISC\r", t).done);
    }
}
