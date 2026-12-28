//! The modem side of a station: one modem connection, with the fix-ups that belong to that
//! modem rather than to the session (Mercury's F1, F2, F7, F12, F14, F16, F17 and the M1 frame
//! count), its line framing, its identity from `VERSION` (X1/X7), and its health (F13).
//! No I/O; the station (`Core`) drives it.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::{line, secs, text, Event, Modem, Out, Port};
use crate::bitrate::{self, Bitrate, Dir};
use crate::config::{Fixups, LevelMap, VersionReply};
use crate::framing::DataFilter;
use crate::modes;

/// One of our own commands whose reply is still to be swallowed.
pub(super) struct OwnCommand {
    /// Given up on after this.
    expires: Instant,
    /// F24: it is `BCAST MODE`, whose WRONG is worth a warning.
    broadcast_mode: bool,
}

/// How long a reply to one of our own commands is waited for before giving up on swallowing it.
const SWALLOW_WINDOW: Duration = Duration::from_secs(5);
/// F14: quiet time on VarAC's command port before the listen mode is checked.
const MODE_SETTLE: Duration = Duration::from_secs(2);
/// F14: time between `MODE <n>` and the query that confirms it.
const MODE_RECHECK: Duration = Duration::from_secs(1);
/// F14: `MODE <n>` attempts per check before giving up until the next one.
const MODE_MAX_SETS: u32 = 2;
/// BITRATE lines this close before `PTT ON` describe the frames being keyed.
const BURST_WINDOW: Duration = Duration::from_millis(500);
/// Data written this recently may not have reached Mercury when it says BUFFER 0.
const WRITE_SETTLE: Duration = Duration::from_secs(1);

/// Bytes of VarAC data one Mercury frame carries, by BITRATE level code (payload minus
/// Mercury's 6-byte header; DATAC3 measured at 120 B in the baseline). None = unknown.
fn frame_bytes(level: u32) -> Option<u64> {
    match level {
        16 => Some(0), // DATAC16 control frames carry no data
        1 => Some(504),
        3 => Some(120),
        4 => Some(48),
        15 => Some(24),
        17 => Some(1178),
        25 => Some(1177),
        // MFSK500/MFSK2K (103/104) carry both control and data frames at the floor, so a
        // keydown at these levels may hold no data at all (seen 2026-11-23). Unknown.
        _ => None,
    }
}

/// The modem side: one per modem connection. Line framing, the modem's identity and health
/// (F13), and the Mercury fix-ups (F1, F2, F7, F12, F14, F16, F17, the M1 frame count).
pub(super) struct Link {
    /// Index in the station's modem list (tags what this link sends and reports).
    pub(super) id: usize,
    /// The modem's name from the config (e.g. "VARA"), for logs and the status page.
    pub(super) name: String,
    /// The modem's type from the config; None = learn it from `VERSION` (old configs).
    pub(super) configured: Option<Modem>,
    /// The modem's last answer to `VERSION`.
    pub(super) version: Option<String>,
    /// What the client is told when it asks for the version (`[version]`).
    pub(super) version_reply: VersionReply,
    /// The version the modem's program file gives, for Mercury, whose answer isn't its own.
    pub(super) program_version: Option<String>,
    /// It can't send a broadcast during a session (`Core::hold_kiss_in_session`).
    pub(super) kiss_waits: bool,
    /// The modem's last `BUSY ON`/`BUSY OFF` (3.4: combined over all modems for VarAC).
    pub(super) busy: bool,
    /// Fix-ups for this modem.
    pub(super) fx: Fixups,
    pub(super) modem_line: Vec<u8>,
    /// Last `BUFFER n` from Mercury.
    pub(super) queued: u64,
    /// Bytes VarAC wrote to the data port since CONNECTED.
    pub(super) app_bytes: u64,
    /// Replies to our own commands that are still to be swallowed, in the order sent.
    pub(super) swallow: VecDeque<OwnCommand>,
    /// The mux's own `VERSION` questions still to be answered (expiry times): the answer is
    /// kept for the status and configuration pages and not passed to VarAC.
    pub(super) own_version_queries: VecDeque<Instant>,
    /// VarAC's `VERSION` questions to this modem not yet answered: their answers go to VarAC.
    pub(super) app_version_queries: u32,
    pub(super) ptt: bool,
    pub(super) pending_bitrate: Option<(Bitrate, String, Instant)>,
    pub(super) last_bitrate: Option<String>,
    /// Last BITRATE line from Mercury, as received.
    pub(super) bitrate_seen: Option<String>,
    pub(super) data: DataFilter,
    pub(super) sn: Option<f64>,
    /// Mercury's command connection is open.
    pub(super) modem_link: bool,
    pub(super) last_modem_rx: Option<Instant>,
    pub(super) modem_silent: bool,
    /// F14: listen mode last reported by Mercury.
    pub(super) listen_mode: Option<(i32, String)>,
    /// F14: when to query Mercury's listen mode next.
    pub(super) mode_check_at: Option<Instant>,
    /// F14: a `MODE` query is out; its reply is swallowed.
    pub(super) mode_query_until: Option<Instant>,
    pub(super) mode_sets: u32,
    /// F14: Mercury answered WRONG to `MODE`; don't try again on this connection.
    pub(super) mode_unsupported: bool,
    /// Estimated bytes of VarAC data keyed onto the air since CONNECTED (or the last BUFFER 0).
    pub(super) tx_sent_est: u64,
    /// False once a frame of unknown size was keyed; reset at the next BUFFER 0.
    pub(super) tx_est_valid: bool,
    /// BITRATE lines seen just before the next `PTT ON`: count, level, time of the last one.
    pub(super) tx_burst: (u64, u32, Option<Instant>),
    /// Data writes from VarAC in the last WRITE_SETTLE (time, bytes).
    pub(super) recent_writes: VecDeque<(Instant, u64)>,
    /// F16: the BUFFER value VarAC was last given while an estimate was in use.
    pub(super) buffer_shown: Option<u64>,
    /// F25: the text length VarAC put in front of the message it is sending (None: not known),
    /// and how many bytes of that message are still to come.
    text_len: Option<u64>,
    text_left: usize,
    /// F12: VarAC CLEANTXBUFFERs whose replies are still to come.
    pub(super) clean_replies: u32,
    /// X1/X6: the modem, from its answer to VERSION.
    pub(super) modem: Modem,
    /// M1: when BUFFER last went from N > 0 to 0 in this session, N, and whether the frame
    /// count already settled it (confirmed sent, or already warned about).
    pub(super) last_drain: Option<(Instant, u64, bool)>,
    /// F23: `HAND CANCEL` went to Data2G on this connection (it then sends REF lines).
    pub(super) refs_asked: bool,
    /// F23: SNR and time of the last burst Data2G decoded (its last REF line).
    pub(super) ref_sn: Option<(f64, Instant)>,
    /// F23: VarAC has been given `ref_sn` already.
    pub(super) ref_sn_sent: bool,
    /// F23: a CQFRAME, PENDING, CONNECTED or KISS frame went to VarAC without an SN; a REF
    /// line until then is given at once (in case Data2G sends the REF after the line).
    pub(super) sn_wanted_until: Option<Instant>,
    /// F24: `BCAST MODE` went to Data2G on this connection.
    pub(super) broadcast_mode_sent: bool,
    /// F24: VarAC sent a `BCAST` command itself, so it gets Data2G's `BCAST` lines.
    pub(super) app_bcast: bool,
}

/// F23: a REF line this old is another burst's, not the one a CQFRAME/PENDING/KISS frame is from.
const REF_FRESH: Duration = Duration::from_millis(2000);
/// F23: how long after such a line a late REF line is still taken as its SN.
const REF_LATE: Duration = Duration::from_millis(1000);

/// F23: `REF id end offset snr [LOST]` -> snr, for a burst Data2G decoded (not LOST, a number).
pub(super) fn ref_snr(t: &str) -> Option<f64> {
    let mut w = t.split_whitespace();
    if w.next()? != "REF" {
        return None;
    }
    let snr: f64 = w.nth(3)?.parse().ok()?;
    if w.next().is_some() || !snr.is_finite() {
        return None; // LOST (or something new after the snr)
    }
    Some(snr)
}

impl Link {
    pub(super) fn new(id: usize, name: String, configured: Option<Modem>, fx: Fixups) -> Self {
        let data = DataFilter::new(
            fx.strip_data_keepalive,
            Duration::from_secs_f64(fx.keepalive_quiet_secs.max(0.0)),
            fx.strip_lone_keepalive_in_message,
        );
        Self {
        id,
        name,
        configured,
        version: None,
        version_reply: VersionReply::default(),
        program_version: None,
        kiss_waits: false,
        busy: false,
        fx,
        modem_line: Vec::new(),
        queued: 0,
        app_bytes: 0,
        swallow: VecDeque::new(),
        own_version_queries: VecDeque::new(),
        app_version_queries: 0,
        ptt: false,
        pending_bitrate: None,
        last_bitrate: None,
        bitrate_seen: None,
        data,
        sn: None,
        modem_link: false,
        last_modem_rx: None,
        modem_silent: false,
        listen_mode: None,
        mode_check_at: None,
        mode_query_until: None,
        mode_sets: 0,
        mode_unsupported: false,
        tx_sent_est: 0,
        tx_est_valid: true,
        tx_burst: (0, 0, None),
        recent_writes: VecDeque::new(),
        buffer_shown: None,
        text_len: None,
        text_left: 0,
        clean_replies: 0,
        modem: configured.unwrap_or(Modem::Unknown),
        last_drain: None,
        refs_asked: false,
        ref_sn: None,
        ref_sn_sent: false,
        sn_wanted_until: None,
        broadcast_mode_sent: false,
        app_bcast: false,
        }
    }

    /// X1/X7: Mercury's fix-ups (frame count for the M1 loss check and F16, F14's listen mode,
    /// F17's broadcast length) only fit Mercury. Before `VERSION` is answered the modem is
    /// unknown and treated as Mercury, as before X1.
    pub(super) fn is_mercury(&self) -> bool {
        matches!(self.modem, Modem::Mercury | Modem::Unknown)
    }
    pub(super) fn counts_frames(&self) -> bool {
        self.is_mercury()
    }
    /// Bytes VarAC wrote more than WRITE_SETTLE ago (Mercury has certainly read them).
    pub(super) fn settled_app_bytes(&mut self, now: Instant) -> u64 {
        while self.recent_writes.front().is_some_and(|w| now.duration_since(w.0) > WRITE_SETTLE) {
            self.recent_writes.pop_front();
        }
        let recent: u64 = self.recent_writes.iter().map(|w| w.1).sum();
        self.app_bytes.saturating_sub(recent)
    }
    /// F16: what VarAC should see as BUFFER, given Mercury's figure.
    pub(super) fn buffer_estimate(&self, real: u64) -> u64 {
        if real == 0 || !self.tx_est_valid {
            return real;
        }
        self.app_bytes.saturating_sub(self.tx_sent_est).clamp(1, real)
    }
    /// Count the frames of a keydown from the BITRATE lines just before it (one per frame).
    pub(super) fn count_burst(&mut self, now: Instant, in_session: bool, out: &mut Vec<Out>) {
        let (n, level, at) = std::mem::take(&mut self.tx_burst);
        if n == 0 || !at.is_some_and(|t| now.duration_since(t) <= BURST_WINDOW) {
            return;
        }
        match frame_bytes(level) {
            Some(b) => self.tx_sent_est += n * b,
            None => self.tx_est_valid = false,
        }
        if self.fx.estimate_buffer && self.counts_frames() && in_session && self.queued > 0 {
            let shown = self.buffer_estimate(self.queued);
            if shown < self.buffer_shown.unwrap_or(self.queued) {
                self.buffer_shown = Some(shown);
                out.push(Out::ModemEvent(self.id, Event::BufferEstimated { real: self.queued, shown }));
                if !self.hold_buffer(shown) {
                    out.push(Out::ToApp(Port::Cmd, line(&format!("BUFFER {shown}"))));
                }
            }
        }
    }
    pub(super) fn mode_target(&self) -> Option<i32> {
        // X7: F14 is Mercury's only (the status page showed "want MFSK500" on VARA and Data2G).
        (self.fx.broadcast_mode >= 0 && self.is_mercury()).then_some(self.fx.broadcast_mode)
    }
    /// F14: start a fresh listen-mode check after a quiet spell.
    pub(super) fn start_mode_check(&mut self, now: Instant) {
        if self.mode_target().is_some() && self.modem_link && !self.mode_unsupported && self.is_mercury() {
            self.mode_sets = 0;
            self.mode_check_at = Some(now + MODE_SETTLE);
        }
    }
    /// F14: handle Mercury's answer to our `MODE` query.
    pub(super) fn mode_reply(&mut self, now: Instant, t: &str, idle: bool, out: &mut Vec<Out>) {
        let mut w = t.split_whitespace().skip(1);
        let index: i32 = w.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
        let name = w.next().unwrap_or("UNKNOWN").to_string();
        if self.listen_mode.as_ref().map(|m| m.0) != Some(index) {
            out.push(Out::ModemEvent(self.id, Event::ListenMode { index, name: name.clone() }));
        }
        self.listen_mode = Some((index, name.clone()));
        let Some(target) = self.mode_target() else { return };
        if index == target {
            return;
        }
        if !idle {
            return; // retried after the session
        }
        if self.mode_sets < MODE_MAX_SETS {
            self.mode_sets += 1;
            out.push(Out::ModemEvent(self.id, Event::ListenModeSet { index: target }));
            self.send_own_command(now, &format!("MODE {target}"), out);
            self.mode_check_at = Some(now + MODE_RECHECK);
        } else {
            out.push(Out::ModemEvent(self.id, Event::ListenModeFailed(format!(
                "Mercury is still on {index} {name} after MODE {target}"
            ))));
        }
    }
    /// Mercury's command connection was (re)opened.
    pub(super) fn opened(&mut self, now: Instant) {
        self.modem_line.clear();
        self.swallow.clear();
        self.own_version_queries.clear();
        self.app_version_queries = 0;
        self.pending_bitrate = None;
        self.clean_replies = 0;
        self.modem = self.configured.unwrap_or(Modem::Unknown);
        self.modem_link = true;
        self.modem_silent = false;
        self.last_modem_rx = Some(now);
        self.listen_mode = None;
        self.mode_query_until = None;
        self.mode_unsupported = false;
        self.refs_asked = false;
        self.broadcast_mode_sent = false;
        self.ref_sn = None;
        self.ref_sn_sent = false;
        self.sn_wanted_until = None;
        self.start_mode_check(now);
    }

    /// F23: ask Data2G for REF lines (once per connection, once it's known to be Data2G).
    pub(super) fn ask_refs(&mut self, now: Instant, out: &mut Vec<Out>) {
        if self.fx.data2g_snr && self.modem == Modem::Data2G && self.modem_link && !self.refs_asked {
            self.refs_asked = true;
            self.send_own_command(now, "HAND CANCEL", out);
            out.push(Out::ModemEvent(self.id, Event::Data2gSnrOn));
        }
    }

    /// F24: have Data2G send KISS broadcasts in the mode wanted (once per connection, once it's
    /// known to be Data2G). Port 0 is the KISS port VarAC uses.
    pub(super) fn set_broadcast_mode(&mut self, now: Instant, out: &mut Vec<Out>) {
        let mode = self.fx.data2g_broadcast_mode.clone();
        if !mode.is_empty() && self.modem == Modem::Data2G && self.modem_link && !self.broadcast_mode_sent {
            self.broadcast_mode_sent = true;
            self.send_own_command(now, &format!("BCAST MODE 0 {mode}"), out);
            if let Some(own) = self.swallow.back_mut() {
                own.broadcast_mode = true;
            }
            out.push(Out::ModemEvent(self.id, Event::Data2gBroadcastMode { mode }));
        }
    }

    /// F23: before a CQFRAME, PENDING, CONNECTED or KISS frame goes to VarAC: the SN of the
    /// burst it came in (Data2G's last REF line, if recent and not given yet).
    pub(super) fn sn_before(&mut self, now: Instant, out: &mut Vec<Out>) {
        if !self.fx.data2g_snr || self.modem != Modem::Data2G {
            return;
        }
        match self.ref_sn {
            Some((snr, at)) if !self.ref_sn_sent && now.saturating_duration_since(at) <= REF_FRESH => {
                self.ref_sn_sent = true;
                out.push(Out::ToApp(Port::Cmd, line(&format!("SN {snr:.1}"))));
            }
            _ => self.sn_wanted_until = Some(now + REF_LATE),
        }
    }
    /// Mercury's command connection closed.
    pub(super) fn closed(&mut self) {
        self.modem_link = false;
        self.busy = false;
        self.ptt = false;
        self.modem_silent = false;
        self.mode_check_at = None;
        self.mode_query_until = None;
    }
    pub(super) fn silence_deadline(&self) -> Option<Instant> {
        if !self.modem_link || self.modem_silent {
            return None;
        }
        Some(self.last_modem_rx? + secs(self.fx.modem_silence_warn_secs)?)
    }
    /// Ask the modem for its version (every modem, when the mux connects to it).
    pub(super) fn ask_version(&mut self, now: Instant, out: &mut Vec<Out>) {
        out.push(Out::ToModem(self.id, Port::Cmd, line("VERSION")));
        self.own_version_queries.push_back(now + SWALLOW_WINDOW);
    }

    /// A `VERSION` answer arrived: true if it answers one of the mux's own questions (and
    /// VarAC isn't waiting for one), so it isn't passed to VarAC.
    fn version_answer_is_ours(&mut self, now: Instant) -> bool {
        while self.own_version_queries.front().is_some_and(|&e| e < now) {
            self.own_version_queries.pop_front();
        }
        if self.app_version_queries > 0 {
            self.app_version_queries -= 1;
            return false;
        }
        self.own_version_queries.pop_front().is_some()
    }

    pub(super) fn send_own_command(&mut self, now: Instant, cmd: &str, out: &mut Vec<Out>) {
        out.push(Out::ToModem(self.id, Port::Cmd, line(cmd)));
        self.swallow.push_back(OwnCommand { expires: now + SWALLOW_WINDOW, broadcast_mode: false });
    }
    pub(super) fn flush_bitrate(&mut self, dir: Dir, out: &mut Vec<Out>) {
        let Some((br, original, _)) = self.pending_bitrate.take() else { return };
        // F21: Data2G's levels are its own (1-21 at 500 Hz), not Mercury's to renumber.
        let map = if self.modem == Modem::Data2G { LevelMap::Mercury } else { self.fx.bitrate_level_map };
        let new = bitrate::format(br, dir, map);
        if self.modem == Modem::Data2G {
            self.bitrate_seen = Some(new.clone());
        }
        if self.fx.bitrate_dedupe && self.last_bitrate.as_deref() == Some(new.as_str()) {
            return;
        }
        let fix = if self.modem == Modem::Data2G { "F21" } else { "F7" };
        out.push(Out::ModemEvent(self.id, Event::BitrateRewritten { fix, from: original, to: new.clone() }));
        out.push(Out::ToApp(Port::Cmd, line(&new)));
        self.last_bitrate = Some(new);
    }
    /// The oldest of our own commands still waiting for its reply, taken off the list.
    pub(super) fn take_swallow(&mut self, now: Instant) -> Option<OwnCommand> {
        while let Some(own) = self.swallow.pop_front() {
            if own.expires >= now {
                return Some(own);
            }
        }
        None
    }

    /// The modem-side part of ending a session.
    pub(super) fn end_session(&mut self) {
        self.app_bytes = 0;
        self.data.reset();
        self.tx_sent_est = 0;
        self.tx_est_valid = true;
        self.recent_writes.clear();
        self.buffer_shown = None;
        self.text_len = None;
        self.text_left = 0;
        self.last_drain = None;
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        [
            self.silence_deadline(),
            self.pending_bitrate.as_ref().map(|p| p.2),
            self.swallow.front().map(|o| o.expires),
            self.mode_check_at,
            self.mode_query_until,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// F14: let VarAC finish its own commands first; a bandwidth change starts a new check.
    pub(super) fn app_command_seen(&mut self, now: Instant, word: &str) {
        if word.starts_with("BW") {
            self.start_mode_check(now);
        } else if self.mode_check_at.is_some() {
            self.mode_check_at = Some(now + MODE_SETTLE);
        }
        if word.eq_ignore_ascii_case("BCAST") {
            self.app_bcast = true; // F24
        }
    }

    /// F12: VarAC sent CLEANTXBUFFER; its answer is to come.
    pub(super) fn app_cleantxbuffer(&mut self) {
        if self.fx.answer_cleantxbuffer {
            self.clean_replies += 1;
        }
    }

    /// Bytes from the modem's command port: health (F13), keepalives (F1), and complete lines.
    pub(super) fn feed_cmd(&mut self, now: Instant, bytes: &[u8], out: &mut Vec<Out>) -> Vec<Vec<u8>> {
        if !bytes.is_empty() {
            self.last_modem_rx = Some(now);
            if self.modem_silent {
                self.modem_silent = false;
                out.push(Out::ModemEvent(self.id, Event::ModemHeard));
            }
        }
        let mut removed = 0;
        for &b in bytes {
            if b == 0 && self.fx.strip_cmd_keepalive {
                removed += 1;
            } else {
                self.modem_line.push(b);
            }
        }
        if removed > 0 {
            out.push(Out::ModemEvent(self.id, Event::KeepaliveRemoved { port: Port::Cmd, count: removed }));
        }
        let mut lines = Vec::new();
        while let Some(pos) = self.modem_line.iter().position(|&c| c == b'\r') {
            lines.push(self.modem_line.drain(..=pos).collect());
        }
        lines
    }

    /// The modem-side handling of one line from the modem, before the station sees it:
    /// F7, the frame count, F14, replies to our own commands, F12. Returns the line's text, or
    /// None if it was dealt with here.
    pub(super) fn pre_line(&mut self, now: Instant, raw: &[u8], in_session: bool, idle: bool, out: &mut Vec<Out>) -> Option<String> {
        let t = text(raw);

        // F7: a held BITRATE is TX if Mercury keys up next, otherwise RX.
        if self.pending_bitrate.is_some() {
            let dir = if t == "PTT ON" { Dir::Tx } else { Dir::Rx };
            self.flush_bitrate(dir, out);
        }

        if t.is_empty() {
            if !self.fx.strip_cmd_keepalive {
                out.push(Out::ToApp(Port::Cmd, raw.to_vec()));
            }
            return None;
        }

        // F23: Data2G's REF lines (and any HAND line) are for the mux only.
        if self.fx.data2g_snr && self.modem == Modem::Data2G && (t.starts_with("REF ") || t.starts_with("HAND ")) {
            if let Some(snr) = ref_snr(&t) {
                self.sn = Some(snr);
                self.ref_sn = Some((snr, now));
                self.ref_sn_sent = false;
                let late = self.sn_wanted_until.take().is_some_and(|u| now <= u);
                // In a session VARA gives an SN with each frame heard: so does this, at once.
                if in_session || late {
                    self.ref_sn_sent = true;
                    out.push(Out::ToApp(Port::Cmd, line(&format!("SN {snr:.1}"))));
                }
            }
            return None;
        }

        // F24: after our BCAST MODE, Data2G reports each broadcast it hears (`BCAST 0 HEARD`,
        // `BCAST * MISSED`...), lines VARA never sends. Only the answer to BCAST OPEN is a reply.
        let bcast_port = self.modem == Modem::Data2G && t.starts_with("BCAST PORT ");
        if self.broadcast_mode_sent && !self.app_bcast && !bcast_port && t.starts_with("BCAST ") {
            return None;
        }

        // Frame counting (M1 loss check, F16): Mercury sends one BITRATE line per frame
        // right before keying a data burst.
        if t.starts_with("BITRATE") {
            if let (Some(br), false) = (bitrate::parse(&t), self.ptt) {
                let (n, _, at) = self.tx_burst;
                let n = if at.is_some_and(|a| now.duration_since(a) <= BURST_WINDOW) { n } else { 0 };
                self.tx_burst = (n + 1, br.level, Some(now));
            }
        } else if t == "PTT ON" {
            self.count_burst(now, in_session, out);
        } else {
            self.tx_burst = (0, 0, None);
        }

        // F14: answer to our MODE query.
        if t.starts_with("MODE ") {
            if self.mode_query_until.take().is_some() {
                out.push(Out::ModemEvent(self.id, Event::ReplySwallowed(t.clone())));
                self.mode_reply(now, &t, idle, out);
                return None;
            }
            // X7: only Mercury's MODE lines are its listen mode (Data2G sends `MODE <submode>`).
            let mut w = t.split_whitespace().skip(1);
            if let (true, Some(i), Some(n)) = (self.is_mercury(), w.next().and_then(|v| v.parse().ok()), w.next()) {
                self.listen_mode = Some((i, n.to_string()));
            }
        }
        if t == "WRONG" && self.mode_query_until.is_some() && self.swallow.is_empty() {
            self.mode_query_until = None;
            self.mode_unsupported = true;
            out.push(Out::ModemEvent(self.id, Event::ReplySwallowed(t)));
            out.push(Out::ModemEvent(self.id, Event::ListenModeFailed(
                "Mercury answered WRONG to MODE (needs Mercury 1.9.20 or later)".into(),
            )));
            return None;
        }

        let is_reply = t == "OK"
            || t == "WRONG"
            || t == "BUSY"
            || t.starts_with("CLEANTXBUFFER")
            || t == "BUFFEREMPTY"
            || bcast_port;
        if let Some(own) = is_reply.then(|| self.take_swallow(now)).flatten() {
            if own.broadcast_mode && t == "WRONG" {
                let mode = self.fx.data2g_broadcast_mode.clone();
                out.push(Out::ModemEvent(self.id, Event::Data2gBroadcastRefused { mode }));
            }
            out.push(Out::ModemEvent(self.id, Event::ReplySwallowed(t)));
            return None;
        }

        // F12: Mercury's answer to VarAC's CLEANTXBUFFER.
        if self.clean_replies > 0 && (t == "OK" || t == "WRONG" || t.starts_with("CLEANTXBUFFER")) {
            self.clean_replies -= 1;
            if t == "WRONG" {
                let r = if self.queued == 0 { "CLEANTXBUFFER BUFFEREMPTY" } else { "CLEANTXBUFFER FAILED" };
                out.push(Out::ModemEvent(self.id, Event::CleanTxBufferAnswered(r)));
                out.push(Out::ToApp(Port::Cmd, line(r)));
                return None;
            }
        }

        if t.starts_with("BITRATE") {
            self.bitrate_seen = Some(t.clone());
        }
        Some(t)
    }

    /// The modem said CONNECTED.
    pub(super) fn connected(&mut self) {
        self.queued = 0;
        self.last_bitrate = None;
        self.bitrate_seen = None;
    }

    /// `BUFFER n` (already stored in `queued`; `prev` is the one before): F16's estimate and
    /// M1's check that what was acknowledged went on the air. Sends VarAC the BUFFER line.
    pub(super) fn buffer(&mut self, now: Instant, n: u64, prev: u64, raw: Vec<u8>, in_session: bool, out: &mut Vec<Out>) {
        let mut shown = n;
        if n > 0 {
            if self.fx.estimate_buffer && self.counts_frames() && in_session {
                shown = self.buffer_estimate(n);
                self.buffer_shown = Some(shown);
            }
        } else if in_session {
            // M1: everything acknowledged. Did it all actually go on the air?
            let settled = self.settled_app_bytes(now);
            // Frames counted: either they cover the data (confirmed sent) or they don't
            // (warn now). Uncounted (MFSK floor): decide if the other side closes at once.
            let mut settled_case = false;
            if prev > 0 && self.tx_est_valid && self.counts_frames() {
                settled_case = true;
                if settled > self.tx_sent_est {
                    let missing = settled - self.tx_sent_est;
                    out.push(Out::ModemEvent(self.id, Event::UnsentAcked { missing, queued: prev }));
                }
            }
            if prev > 0 && self.counts_frames() {
                self.last_drain = Some((now, prev, settled_case));
            }
            self.tx_sent_est = settled;
            self.tx_est_valid = true;
            self.buffer_shown = None;
        }
        if shown != n {
            out.push(Out::ModemEvent(self.id, Event::BufferEstimated { real: n, shown }));
        }
        if self.hold_buffer(shown) {
            return;
        }
        out.push(Out::ToApp(Port::Cmd, if shown != n { line(&format!("BUFFER {shown}")) } else { raw }));
    }

    /// F25: is this `BUFFER n` one VarAC can't make sense of? Never `BUFFER 0`.
    fn hold_buffer(&self, n: u64) -> bool {
        self.fx.hold_full_buffer && n > 0 && self.text_len.is_some_and(|len| n >= len)
    }

    /// F25: VarAC writes `<text length> <text>`, a long message in several writes. The length
    /// counts characters, so accents make the text longer in bytes.
    pub(super) fn note_text(&mut self, mut bytes: &[u8]) {
        let whole = text_header(bytes).is_some_and(|(head, len)| head as u64 + len == bytes.len() as u64);
        if self.text_left > 0 && !whole {
            // More of the message before; another may follow it in the same write.
            let more = self.text_left.min(bytes.len());
            self.text_left -= more;
            bytes = &bytes[more..];
        } else {
            self.text_len = None;
            self.text_left = 0;
        }
        while let Some((head, len)) = text_header(bytes) {
            self.text_len = Some(len);
            let end = usize::try_from(len).unwrap_or(usize::MAX).saturating_add(head);
            self.text_left = end.saturating_sub(bytes.len());
            bytes = &bytes[end.min(bytes.len())..];
        }
    }

    /// Lines the station has no part in: SN, PTT, BITRATE (F7), VERSION (X1/X7), and the rest.
    pub(super) fn other_line(&mut self, now: Instant, t: String, raw: Vec<u8>, out: &mut Vec<Out>) {
        let mut words = t.split_whitespace();
        match words.next().unwrap_or("") {
            "SN" => {
                self.sn = words.next().and_then(|w| w.parse().ok());
                out.push(Out::ToApp(Port::Cmd, raw));
            }
            "PTT" => {
                self.ptt = t == "PTT ON";
                out.push(Out::ToApp(Port::Cmd, raw));
            }
            "BITRATE" if self.fx.rewrite_bitrate => match bitrate::parse(&t) {
                Some(br) => {
                    let wait = Duration::from_millis(self.fx.bitrate_hold_ms);
                    self.pending_bitrate = Some((br, t, now + wait));
                }
                None => out.push(Out::ToApp(Port::Cmd, raw)),
            },
            // F21: Data2G says `MODE <name>` before each frame it sends (then PTT ON) or has
            // heard (then BUSY OFF). VARA says `BITRATE (n) r bps TX/RX` instead.
            "MODE" if self.modem == Modem::Data2G && self.fx.data2g_bitrate => {
                let name = words.next().unwrap_or("");
                if let Some((level, rate)) = crate::data2g_modes::rate(name) {
                    let wait = Duration::from_millis(self.fx.bitrate_hold_ms);
                    self.pending_bitrate = Some((Bitrate { level, rate }, t, now + wait));
                } else if !crate::data2g_modes::known(name) {
                    out.push(Out::ToApp(Port::Cmd, raw)); // a mode we don't know: as it came
                }
            }
            _ => {
                if t.starts_with("VARA version") || t.starts_with("VERSION") {
                    // X1/X7: VARA answers "VERSION VARA HF v4.9.2"; Mercury "VARA version 4.9.0
                    // registered"; Data2G "VERSION Data2G <version>".
                    self.note_version(&t);
                    self.set_broadcast_mode(now, out); // F24, if VERSION just said Data2G
                    self.ask_refs(now, out); // F23, the same
                    if !self.is_mercury() {
                        // X7: no F14 listen-mode checks on other modems.
                        self.mode_check_at = None;
                        self.listen_mode = None;
                    } else if self.mode_check_at.is_none() && self.mode_query_until.is_none() {
                        // A check skipped while the modem was unknown runs now.
                        self.start_mode_check(now);
                    }
                    out.push(Out::ModemEvent(self.id, Event::Version(t.clone())));
                    if self.version_answer_is_ours(now) {
                        return; // the mux asked: for the pages only
                    }
                    if let Some(to) = self.version_for_app(&t) {
                        out.push(Out::ToApp(Port::Cmd, line(&to)));
                        out.push(Out::ModemEvent(self.id, Event::VersionRewritten { from: t, to }));
                        return;
                    }
                }
                out.push(Out::ToApp(Port::Cmd, raw));
            }
        }
    }

    /// The line the client gets instead of the modem's `VERSION` answer `t`; None = `t` as it is.
    fn version_for_app(&self, t: &str) -> Option<String> {
        match &self.version_reply {
            VersionReply::Own => None,
            // F22
            VersionReply::AsBefore => {
                let to = self.fx.version_to_app.trim();
                let ours = self.modem == Modem::Data2G || self.is_mercury();
                (!to.is_empty() && ours && t != to).then(|| to.to_string())
            }
            // Genuine VARA, whatever its type in the config.
            VersionReply::Compatible(_) if t.starts_with("VERSION VARA ") => None,
            VersionReply::Compatible(v) => Some(format!("VERSION VARA {v} compatible ({})", self.name_and_version(t))),
        }
    }

    /// The modem's own name and version, from its `VERSION` answer.
    fn name_and_version(&self, t: &str) -> String {
        if t.starts_with("VARA version") {
            // Mercury always says "VARA version 4.9.0 registered": its real version is in its
            // program ("Rhizomatica Mercury Version 1.9.24 (git 1b13fab1)"), if the mux has that.
            let number = self.program_version.as_deref().and_then(|p| {
                p.split_whitespace().find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
            });
            return number.map_or("Mercury".into(), |n| format!("Mercury {n}"));
        }
        let own = t.strip_prefix("VERSION").unwrap_or(t).trim();
        let number_only = own.trim_start_matches(['v', 'V']).starts_with(|c: char| c.is_ascii_digit());
        match own {
            "" => self.name.clone(),
            _ if number_only => format!("{} {own}", self.name),
            _ => own.to_string(),
        }
    }

    /// X1/X7: the modem's `VERSION` answer names it, unless the config already does.
    fn note_version(&mut self, t: &str) {
        self.version = Some(t.to_string());
        if self.configured.is_none() {
            self.modem = Modem::from_version(t);
        }
    }

    /// A line from a modem that isn't the station's active one (phase 1: not the TX modem).
    /// It goes only to the traffic log; its `VERSION` answer is kept for the status page.
    pub(super) fn inactive_line(&mut self, now: Instant, t: &str, out: &mut Vec<Out>) {
        if let Some(v) = t.strip_prefix("SN ") {
            // For the status page: what this modem hears while another one is active.
            self.sn = v.trim().parse().ok();
        } else if t.starts_with("VARA version") || t.starts_with("VERSION") {
            self.note_version(t);
            self.set_broadcast_mode(now, out); // F24
            self.ask_refs(now, out); // F23
            self.version_answer_is_ours(now);
            out.push(Out::ModemEvent(self.id, Event::Version(t.to_string())));
        }
    }

    /// VarAC data on its way to the modem (for the frame count).
    pub(super) fn count_app_data(&mut self, now: Instant, n: u64) {
        self.app_bytes += n;
        self.recent_writes.push_back((now, n));
    }

    pub(super) fn modem_data(&mut self, now: Instant, bytes: &[u8]) -> Vec<Out> {
        let r = self.data.filter(now, bytes);
        let mut out = Vec::new();
        if r.keepalives_removed > 0 {
            out.push(Out::ModemEvent(self.id, Event::KeepaliveRemoved { port: Port::Data, count: r.keepalives_removed }));
        }
        if let Some(byte) = r.framing_lost {
            out.push(Out::ModemEvent(self.id, Event::DataFramingLost { byte }));
        }
        if !r.bytes.is_empty() {
            out.push(Out::ToApp(Port::Data, r.bytes));
        }
        out
    }

    /// F17: a KISS data frame of `len` bytes from VarAC.
    pub(super) fn check_broadcast(&mut self, len: usize, out: &mut Vec<Out>) {
        // X6/X7: only Mercury cuts a broadcast off; VARA splits it into frames.
        if !self.is_mercury() {
            return;
        }
        // F17: Mercury sends a broadcast as one frame; assume its default DATAC3 if the
        // listen mode is unknown.
        let mode = self.listen_mode.as_ref().map(|m| m.0).or(self.mode_target()).or(Some(1));
        if let Some((idx, max)) = mode.and_then(|i| Some((i, modes::max_broadcast_payload(i)?))) {
            if len > max {
                let name = modes::name(idx).unwrap_or("?").to_string();
                out.push(Out::ModemEvent(self.id, Event::BroadcastTooLong { bytes: len, max, mode: name }));
            }
        }
    }

    /// Timers that come before the station's (F7, reply expiry).
    pub(super) fn tick_early(&mut self, now: Instant, out: &mut Vec<Out>) {
        if self.pending_bitrate.as_ref().is_some_and(|p| p.2 <= now) {
            let dir = if self.ptt { Dir::Tx } else { Dir::Rx };
            self.flush_bitrate(dir, out);
        }
        while self.swallow.front().is_some_and(|o| o.expires <= now) {
            self.swallow.pop_front();
        }
    }

    /// Timers that come after the station's (F14, F13).
    pub(super) fn tick_late(&mut self, now: Instant, idle: bool, out: &mut Vec<Out>) {
        if self.mode_query_until.is_some_and(|t| t <= now) {
            self.mode_query_until = None;
            out.push(Out::ModemEvent(self.id, Event::ListenModeFailed("no answer to MODE query".into())));
        }

        if self.mode_check_at.is_some_and(|t| t <= now) {
            self.mode_check_at = None;
            // Only while idle; otherwise the next DISCONNECTED starts a new check.
            // Only once VERSION says Mercury: the modem link now comes up before VarAC asks.
            if idle && self.modem_link && self.mode_query_until.is_none() && self.modem == Modem::Mercury {
                out.push(Out::ToModem(self.id, Port::Cmd, line("MODE")));
                self.mode_query_until = Some(now + SWALLOW_WINDOW);
            }
        }

        if self.silence_deadline().is_some_and(|t| t <= now) {
            self.modem_silent = true;
            let secs = self.last_modem_rx.map_or(0, |t| now.duration_since(t).as_secs());
            out.push(Out::ModemEvent(self.id, Event::ModemSilent { secs }));
        }
    }
}

/// VarAC's `<text length> ` in front of a message: the bytes it takes, and the length.
fn text_header(b: &[u8]) -> Option<(usize, u64)> {
    let digits = b.iter().take(9).take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || b.get(digits) != Some(&b' ') {
        return None;
    }
    let len = std::str::from_utf8(&b[..digits]).ok()?.parse().ok()?;
    Some((digits + 1, len))
}
