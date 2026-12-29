//! Shared status for the web UI: a snapshot per instance, a ring buffer of events,
//! and a control channel back into each instance's actor.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::mpsc;

use crate::core::{CoreStatus, Event, State};

const MAX_EVENTS: usize = 2000;

pub fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// What the web pages ask of a station. `by`: who asked, for the traffic log.
#[derive(Debug, Clone)]
pub enum Control {
    ForceDisconnect { by: String },
    /// Make this modem (by name) the TX modem; waits for the end of a session.
    SetTxModem { modem: String, by: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Debug,
    Info,
    Warn,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub seq: u64,
    pub t: f64,
    pub inst: String,
    pub level: Level,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Connections {
    pub cmd: bool,
    pub data: bool,
    pub kiss: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counters {
    pub sessions: u64,
    pub keepalives: u64,
    pub disconnects_held: u64,
    pub duplicate_disconnects: u64,
    pub idle_drops: u64,
    pub idle_drop_bytes: u64,
    pub bitrate_rewrites: u64,
    pub data_loss: u64,
    pub data_loss_bytes: u64,
    pub unsent_acked: u64,
    pub buffer_estimates: u64,
    pub cleantxbuffer_answers: u64,
    pub leaks: u64,
    pub watchdogs: u64,
    pub connect_timeouts: u64,
    pub forced: u64,
    pub abort_fallbacks: u64,
    pub modem_silent: u64,
    pub broadcasts: u64,
    pub broadcasts_too_long: u64,
    pub listen_mode_failures: u64,
}

impl Counters {
    pub fn observe(&mut self, e: &Event) {
        match e {
            Event::State { to: State::Connected, .. } => self.sessions += 1,
            Event::KeepaliveRemoved { count, .. } => self.keepalives += *count as u64,
            Event::DisconnectHeld { .. } => self.disconnects_held += 1,
            Event::DuplicateDisconnect => self.duplicate_disconnects += 1,
            Event::IdleDataDropped { bytes, .. } => {
                self.idle_drops += 1;
                self.idle_drop_bytes += *bytes as u64;
            }
            Event::BitrateRewritten { .. } => self.bitrate_rewrites += 1,
            Event::DataLoss { queued } => {
                self.data_loss += 1;
                self.data_loss_bytes += queued;
            }
            Event::UnsentAcked { .. } | Event::DrainThenClosed { .. } => self.unsent_acked += 1,
            Event::BufferEstimated { .. } => self.buffer_estimates += 1,
            Event::CleanTxBufferAnswered(_) => self.cleantxbuffer_answers += 1,
            Event::LeakedBuffer { .. } => self.leaks += 1,
            Event::WatchdogFired => self.watchdogs += 1,
            Event::ConnectTimeout => self.connect_timeouts += 1,
            Event::ForcedDisconnect { .. } => self.forced += 1,
            Event::AbortFallback { .. } => self.abort_fallbacks += 1,
            Event::ModemSilent { .. } => self.modem_silent += 1,
            Event::Broadcast { .. } => self.broadcasts += 1,
            Event::BroadcastTooLong { .. } => self.broadcasts_too_long += 1,
            Event::ListenModeFailed(_) => self.listen_mode_failures += 1,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceStatus {
    pub name: String,
    pub listen: String,
    pub modem: String,
    pub has_kiss: bool,
    #[serde(flatten)]
    pub core: CoreStatus,
    pub state_since: f64,
    /// VarAC's connections to the mux.
    pub connections: Connections,
    /// The mux's connections to the modem (kept open whether VarAC is there or not).
    pub modem_links: Connections,
    pub counters: Counters,
    pub version: Option<String>,
    /// Unix time of the last bytes from Mercury's command port.
    pub modem_last_rx: Option<f64>,
    /// The radio, if one is set up (`rig::run` keeps it up to date).
    pub rig: Option<crate::rig::RigStatus>,
    /// Winlink Express's port to an ARDOP modem, if one is set up.
    pub host: Option<HostStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostStatus {
    /// The modem's name.
    pub modem: String,
    pub listen: String,
    /// Winlink Express is connected. Its session is then in `core`, like one of VarAC's.
    pub connected: bool,
    /// It has gone, and VarAC gets the modem once that is quiet.
    pub returning: bool,
}

impl InstanceStatus {
    /// `core.ptt` is only the modem in use; another one may be answering a call.
    fn keyed(&self) -> bool {
        self.core.ptt || self.core.modems.iter().any(|m| m.ptt)
    }
}

struct Inner {
    order: Vec<String>,
    instances: HashMap<String, InstanceStatus>,
    controls: HashMap<String, mpsc::UnboundedSender<Control>>,
    events: VecDeque<LogEntry>,
    next_seq: u64,
    /// When shutting down began (unix seconds): the status pages show "Closed for business".
    closing: Option<f64>,
}

pub struct Hub {
    inner: Mutex<Inner>,
    started: f64,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                order: Vec::new(),
                instances: HashMap::new(),
                controls: HashMap::new(),
                events: VecDeque::new(),
                next_seq: 1,
                closing: None,
            }),
            started: unix_now(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The radio's latest reading, for the status page.
    pub fn set_rig(&self, station: &str, rig: crate::rig::RigStatus) {
        if let Some(s) = self.lock().instances.get_mut(station) {
            s.rig = Some(rig);
        }
    }

    /// Whether any modem of this callsign, or of another one on the same radio, is transmitting now.
    pub fn transmitting(&self, station: &str) -> bool {
        let g = self.lock();
        let at = |s: &InstanceStatus| s.rig.as_ref().map(|r| r.at.clone());
        let radio = g.instances.get(station).and_then(at);
        g.instances.values().any(|s| s.keyed() && (s.name == station || (radio.is_some() && at(s) == radio)))
    }

    /// Whether any callsign is transmitting now.
    pub fn any_transmitting(&self) -> bool {
        self.lock().instances.values().any(InstanceStatus::keyed)
    }

    pub fn register(
        &self,
        status: InstanceStatus,
    ) -> mpsc::UnboundedReceiver<Control> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut g = self.lock();
        let name = status.name.clone();
        if !g.order.contains(&name) {
            g.order.push(name.clone());
        }
        g.instances.insert(name.clone(), status);
        g.controls.insert(name, tx);
        rx
    }

    pub fn update(&self, name: &str, f: impl FnOnce(&mut InstanceStatus)) {
        if let Some(s) = self.lock().instances.get_mut(name) {
            f(s);
        }
    }

    pub fn push(&self, inst: &str, level: Level, text: String) {
        let mut g = self.lock();
        let seq = g.next_seq;
        g.next_seq += 1;
        g.events.push_back(LogEntry { seq, t: unix_now(), inst: inst.to_string(), level, text });
        while g.events.len() > MAX_EVENTS {
            g.events.pop_front();
        }
    }

    pub fn events_after(&self, after: u64, limit: usize) -> Vec<LogEntry> {
        let g = self.lock();
        let mut v: Vec<LogEntry> = g.events.iter().filter(|e| e.seq > after).cloned().collect();
        if v.len() > limit {
            v.drain(..v.len() - limit);
        }
        v
    }

    /// The mux is shutting down: say so in the status, so the pages know it wasn't a crash.
    pub fn set_closing(&self) {
        self.lock().closing.get_or_insert_with(unix_now);
    }

    pub fn snapshot(&self) -> serde_json::Value {
        let g = self.lock();
        let instances: Vec<&InstanceStatus> = g.order.iter().filter_map(|n| g.instances.get(n)).collect();
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "commit": env!("MUX_GIT_COMMIT"),
            "commit_date": env!("MUX_GIT_DATE"),
            "started": self.started,
            "now": unix_now(),
            "closing": g.closing,
            "instances": instances,
        })
    }

    /// A modem's connection state and its answer to `VERSION`, as the mux sees it now.
    pub fn modem_state(&self, station: &str, modem: &str) -> Option<(bool, Option<String>)> {
        let g = self.lock();
        let m = g.instances.get(station)?.core.modems.iter().find(|m| m.name == modem)?;
        Some((m.connected, m.version.clone()))
    }

    pub fn has_modem(&self, station: &str, modem: &str) -> bool {
        self.lock().instances.get(station).is_some_and(|s| s.core.modems.iter().any(|m| m.name.eq_ignore_ascii_case(modem)))
    }

    /// Returns false if there is no such instance.
    pub fn control(&self, name: &str, c: Control) -> bool {
        match self.lock().controls.get(name) {
            Some(tx) => tx.send(c).is_ok(),
            None => false,
        }
    }
}
