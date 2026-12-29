//! Configuration file (TOML). See `mux.example.toml` (one station) and `mux.multi.toml`
//! (two stations on one PC, for bench testing).
//!
//! Two formats: `[[instance]]` (one modem per VarAC, the original) and `[[station]]` with a
//! `[[station.modem]]` list (several modems behind one VarAC, docs/05). Both become `Station`s.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub log: LogConfig,
    #[serde(default)]
    pub web: WebConfig,
    /// Fix-up settings used by every instance unless the instance overrides them.
    #[serde(default)]
    pub fixups: Fixups,
    /// What the client is told when it asks a modem that isn't VARA for its `VERSION`.
    #[serde(default)]
    pub version: VersionConfig,
    /// The check for a new version of the mux.
    #[serde(default)]
    pub updates: UpdatesConfig,
    #[serde(rename = "instance", default)]
    pub instances: Vec<Instance>,
    #[serde(rename = "station", default)]
    pub stations: Vec<StationCfg>,
}

/// The modem's type, which picks its fix-ups (docs/05, section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModemType {
    /// Learn it from the modem's answer to `VERSION` (the old config format).
    Auto,
    Vara,
    Mercury,
    Data2g,
    /// Any other modem with VARA's TCP interface: no Mercury fix-ups.
    GenericVara,
    /// ARDOP (ARDOP_Win or ardopcf), through the translator in `src/ardop.rs`.
    Ardop,
}

impl ModemType {
    pub fn modem(self) -> Option<crate::core::Modem> {
        use crate::core::Modem;
        match self {
            ModemType::Auto => None,
            ModemType::Vara => Some(Modem::Vara),
            ModemType::Mercury => Some(Modem::Mercury),
            ModemType::Data2g => Some(Modem::Data2G),
            // The translator makes ARDOP look like a VARA-style modem with no fix-ups.
            ModemType::GenericVara | ModemType::Ardop => Some(Modem::Other),
        }
    }
}

/// HF or FM: which list the VARA version a modem is compatible with comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Band {
    Hf,
    Fm,
}

impl ModemType {
    /// The band of a modem whose `band` isn't set. None: it can't be told from the type (Aether,
    /// for one, has the same program for both).
    pub fn usual_band(self) -> Option<Band> {
        match self {
            ModemType::Mercury | ModemType::Data2g | ModemType::Ardop => Some(Band::Hf),
            ModemType::Vara | ModemType::GenericVara | ModemType::Auto => None,
        }
    }
}

/// VARA HF releases to choose from, newest first. Only versions seen: installed on the bench or
/// as the VARA author's setup file. Add new ones here.
pub const VARA_HF_VERSIONS: [&str; 4] = ["4.9.3", "4.9.2", "4.9.1", "4.8.9"];
/// VARA FM releases to choose from, as above.
pub const VARA_FM_VERSIONS: [&str; 5] = ["4.4.3", "4.4.2", "4.4.1", "4.4.0", "4.3.9"];

/// `[version] answer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum VersionAnswer {
    /// Each modem's own answer, as it came.
    Modem,
    /// `VERSION VARA HF vx.y.z compatible (<modem name and version>)`, or `VARA FM`: VARA's own
    /// three words first, which is what VarAC reads (F22).
    VaraCompatible,
}

/// `[version]`: the answer to the client's `VERSION`. Without `answer`, `version_to_app` (F22)
/// decides, as before this setting existed. Genuine VARA always gives its own answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct VersionConfig {
    pub answer: Option<VersionAnswer>,
    /// The VARA HF version HF modems are said to be compatible with.
    pub vara_hf: Option<String>,
    /// The VARA FM version for FM modems.
    pub vara_fm: Option<String>,
}

/// What becomes of one modem's answer to the client's `VERSION`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum VersionReply {
    /// No `[version] answer`: F22 decides.
    #[default]
    AsBefore,
    Own,
    /// Compatible with this VARA, in VARA's own words: "HF v4.9.3" or "FM v4.4.3".
    Compatible(String),
}

fn yes() -> bool {
    true
}

/// One VarAC-facing port set with one or more modems behind it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationCfg {
    pub name: String,
    /// A disabled station stays in the file but isn't run. Default true.
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "localhost")]
    pub listen_host: String,
    /// VarAC's command port (VARA default 8300). The data port is this + 1.
    pub listen_cmd_port: u16,
    /// VarAC's KISS port (VARA default 8100). Omit to disable.
    pub listen_kiss_port: Option<u16>,
    /// The modem for calls, CQs, beacons and broadcasts (a modem's `name`). Default: the first
    /// enabled one.
    pub tx_modem: Option<String>,
    /// Phase 3: time after a session (or our CQ/broadcast) before the modems listen again.
    /// Default 3 s.
    pub relisten_guard_secs: Option<f64>,
    /// Per-station override of the global `[fixups]` table (whole table).
    pub fixups: Option<Fixups>,
    /// The radio's frequency, for the status page.
    pub rig: Option<RigCfg>,
    #[serde(rename = "modem")]
    pub modems: Vec<ModemCfg>,
}

/// The program the radio's frequency is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RigType {
    #[default]
    None,
    /// FLRIG's XML-RPC server.
    Flrig,
    /// A running Hamlib `rigctld`.
    Hamlib,
}

/// `[station.rig]`: where the radio's frequency and mode are read (never set).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct RigCfg {
    #[serde(rename = "type")]
    pub kind: RigType,
    pub host: String,
    /// None: the program's usual port.
    pub port: Option<u16>,
    pub poll_secs: f64,
}

impl Default for RigCfg {
    fn default() -> Self {
        Self { kind: RigType::None, host: localhost(), port: None, poll_secs: 2.0 }
    }
}

impl RigCfg {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(if self.kind == RigType::Hamlib { 4532 } else { 12345 })
    }

    pub fn check(&self) -> Result<()> {
        if self.host.trim().is_empty() || self.host.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/') {
            bail!("the radio's address {:?} is not a host name or address", self.host);
        }
        if self.port == Some(0) {
            bail!("the radio's port must be from 1 to 65535");
        }
        if !(1.0..=60.0).contains(&self.poll_secs) {
            bail!("the time between readings of the radio (poll_secs) must be from 1 to 60 seconds");
        }
        Ok(())
    }
}

/// `[updates]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UpdatesConfig {
    /// Look for a new version at start and once a day.
    pub check: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { check: true }
    }
}

/// A modem behind a station.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModemCfg {
    pub name: String,
    #[serde(rename = "type", default = "auto")]
    pub kind: ModemType,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Phase 3: answer calls in this mode too when it isn't the TX modem (the TX modem always
    /// follows VarAC's LISTEN). Default true.
    #[serde(default = "yes")]
    pub listen: bool,
    #[serde(default = "localhost")]
    pub host: String,
    /// The modem's command port. The data port is this + 1 unless `data_port` is set.
    pub cmd_port: u16,
    pub data_port: Option<u16>,
    pub kiss_port: Option<u16>,
    /// Where the modem's program is and its arguments (passed as written). With
    /// `start_with_mux` the mux starts it at start-up unless its command port answers; the
    /// status page's Start button starts it on request (phase 5, `launcher.rs`).
    pub program: Option<String>,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub start_with_mux: bool,
    /// Data2G only: before the mux starts the program, take `input_device` and
    /// `output_device` out of the Data2G config file named by `--config` in `args`, so
    /// Data2G starts with no sound devices and they are picked by hand. A workaround for
    /// Data2G hanging at start-up on a sound device that misbehaves (seen with VB-Audio
    /// loopback cables). Default false: the sound devices are left alone.
    #[serde(default)]
    pub clear_sound_devices: bool,
    /// ARDOP only: call with ARDOP_Win's Burst call (`BURSTCALL`), which starts in Burst Mode.
    /// Quicker, but only a station whose ARDOP has Burst Mode can answer. Default false: an
    /// ordinary call, which any ARDOP answers and which changes to Burst Mode if both have it.
    #[serde(default)]
    pub burst_call: bool,
    /// ARDOP only: Winlink Express (RMS Express) may use this modem, through this port of the
    /// mux's (its usual ARDOP port is 8200) and the one after it. While it is connected VarAC
    /// can't call and no modem answers calls (`src/ardop_host.rs`). Default: off.
    #[serde(default)]
    pub host_port: Option<u16>,
    /// The modem's own settings file, for the configuration page's "Set its ports" button,
    /// when it isn't the catalog's usual one: Aether's second radio, for example
    /// (`%APPDATA%\aether-hf\radios\2\station.toml`). `%NAME%` is an environment variable.
    #[serde(default)]
    pub settings_file: Option<String>,
    /// "hf" or "fm": which VARA version `[version] answer = "vara-compatible"` names for it.
    /// Default: HF for Mercury, Data2G and ARDOP; other types must then say. Not used for VARA.
    #[serde(default)]
    pub band: Option<Band>,
    /// This modem's fix-ups (whole table); default: the station's.
    pub fixups: Option<Fixups>,
}

fn auto() -> ModemType {
    ModemType::Auto
}

impl ModemCfg {
    pub fn data_port(&self) -> u16 {
        self.data_port.unwrap_or(self.cmd_port + 1)
    }
}

/// A station as the proxy runs it, from either config format.
#[derive(Debug, Clone)]
pub struct Station {
    pub name: String,
    pub listen_host: String,
    pub listen_cmd_port: u16,
    pub listen_kiss_port: Option<u16>,
    /// Session fix-ups (F3, F5, F8, …).
    pub fixups: Fixups,
    /// Enabled modems only, each with its fix-ups resolved.
    pub modems: Vec<(ModemCfg, Fixups)>,
    /// Index of the TX modem in `modems`.
    pub tx: usize,
    /// Phase 3: `relisten_guard_secs` (None = the default).
    pub relisten_guard_secs: Option<f64>,
    /// Per modem in `modems`: what the client is told when it asks for its `VERSION`.
    pub version_replies: Vec<VersionReply>,
    /// The radio to read, unless its type is "none".
    pub rig: Option<RigCfg>,
}

impl Station {
    pub fn listen_data_port(&self) -> u16 {
        self.listen_cmd_port + 1
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LogConfig {
    /// Directory for the traffic logs (one JSONL file per instance per run).
    pub dir: PathBuf,
    /// Write every byte in and out to the traffic log.
    pub traffic: bool,
    /// Console log filter, for example "info" or "modem_mux=debug".
    pub level: String,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self { dir: PathBuf::from("logs"), traffic: true, level: "info".into() }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WebConfig {
    /// Serve the status page.
    pub enabled: bool,
    /// Address for the status page. Phones use the switches below; another address here is always
    /// open (only the pairing page, unless paired), and the page is served on 127.0.0.1 as well.
    pub listen: String,
    /// More host names (or name:port) other PCs may open the pages by, besides the address.
    pub allowed_hosts: Vec<String>,
    /// The pages' colour scheme: "system" (follow Windows), "light", "dark" or "night" (red).
    /// Another device may have its own, in a cookie.
    pub theme: String,
    /// Paired phones and tablets may connect over the home network.
    pub local_network: bool,
    /// Paired phones and tablets may connect over Tailscale. Not in the file: only if `listen` is
    /// a Tailscale address (`WebConfig::tailscale`).
    pub tailscale: Option<bool>,
}

/// The colour schemes the pages have.
pub const THEMES: [&str; 4] = ["system", "light", "dark", "night"];

impl WebConfig {
    /// The colour scheme to use: one the file names that the pages don't have (an old or
    /// mistyped one) is "system", so it never stops the mux from starting.
    pub fn theme(&self) -> &str {
        if THEMES.contains(&self.theme.as_str()) { &self.theme } else { "system" }
    }

    /// Whether Tailscale is allowed. A file from before the switch, whose `listen` is this PC's
    /// Tailscale address (100.64.0.0/10), stays on.
    pub fn tailscale(&self) -> bool {
        self.tailscale.unwrap_or_else(|| {
            let host = self.listen.rsplit_once(':').map_or(self.listen.as_str(), |(h, _)| h);
            host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64)
        })
    }
}

impl Default for WebConfig {
    fn default() -> Self {
        Self { enabled: true, listen: "127.0.0.1:8088".into(), allowed_hosts: Vec::new(), theme: "system".into(), local_network: true, tailscale: None }
    }
}

/// One VarAC-facing port set, connected to one modem.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub name: String,
    #[serde(default = "localhost")]
    pub listen_host: String,
    /// VarAC's command port (VARA default 8300). The data port is this + 1.
    pub listen_cmd_port: u16,
    /// VarAC's KISS port (VARA default 8100). Omit to disable.
    pub listen_kiss_port: Option<u16>,
    #[serde(default = "localhost")]
    pub modem_host: String,
    /// Mercury's `arq_tcp_base_port`. The data port is this + 1.
    pub modem_cmd_port: u16,
    /// Mercury's `broadcast_tcp_port`.
    pub modem_kiss_port: Option<u16>,
    /// Per-instance override of the global `[fixups]` table (whole table).
    pub fixups: Option<Fixups>,
}

fn localhost() -> String {
    "127.0.0.1".into()
}

impl Instance {
    pub fn listen_data_port(&self) -> u16 {
        self.listen_cmd_port + 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LevelMap {
    /// Keep Mercury's speed numbers (16, 103, 15, 4, 3).
    Mercury,
    /// Renumber data speeds 1..4 in order of increasing speed (103->1, 15->2, 4->3, 3->4).
    Vara,
}

/// Switches for each fix-up. IDs refer to docs/01-mercury-varac-fixups.md.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Fixups {
    /// F1: remove 0x00 keepalive bytes from Mercury's command port.
    pub strip_cmd_keepalive: bool,
    /// F2: remove 0x00 keepalive bytes from Mercury's data port at VarAC message boundaries.
    pub strip_data_keepalive: bool,
    /// F2: also drop a 0x00 that arrives alone, after this much data-port silence, inside a message.
    pub strip_lone_keepalive_in_message: bool,
    /// F2: quiet time before a lone 0x00 is treated as a keepalive (Mercury uses 30 s).
    pub keepalive_quiet_secs: f64,
    /// F3: hold VarAC's DISCONNECT while Mercury still has data queued, for at most this long. 0 = off.
    pub hold_disconnect_secs: f64,
    /// F4: drop data VarAC writes while no link is up.
    pub drop_idle_data: bool,
    /// F4: send CLEANTXBUFFER to Mercury after DISCONNECTED and before CONNECT (untested on Mercury).
    pub clean_tx_buffer: bool,
    /// F5: forward only the first DISCONNECT per session; answer repeats with OK.
    pub dedupe_disconnect: bool,
    /// F5: if no DISCONNECTED arrives this long after DISCONNECT, close the session. 0 = off.
    pub disconnect_watchdog_secs: f64,
    /// F5: send ABORT to Mercury when the watchdog fires (untested on Mercury).
    pub watchdog_send_abort: bool,
    /// F5: after VarAC's ABORT, close the session locally if Mercury answers WRONG or no
    /// DISCONNECTED arrives within this time. 0 = off.
    pub abort_fallback_secs: f64,
    /// F7: rewrite BITRATE lines into VARA 4.9's format with RX/TX. Off by default: Mercury's
    /// format is the one in the VARA spec.
    pub rewrite_bitrate: bool,
    /// F7: speed-level numbering.
    pub bitrate_level_map: LevelMap,
    /// F7: suppress a BITRATE line identical to the previous one.
    pub bitrate_dedupe: bool,
    /// F7: how long to wait for the line after BITRATE that decides RX or TX.
    pub bitrate_hold_ms: u64,
    /// F8: give up on an outgoing call after this long. 0 = off (Mercury's call_max_s applies).
    pub connect_timeout_secs: f64,
    /// F10: send "UNENCRYPTED LINK" before CONNECTED, as VARA does.
    pub send_unencrypted_link: bool,
    /// F13: warn when Mercury's command port has been silent this long (it sends IAMALIVE
    /// every 60 s). 0 = off.
    pub modem_silence_warn_secs: f64,
    /// F14: listen mode to keep Mercury on while idle; KISS broadcasts are sent at it.
    /// 12 = MFSK500 (slowest, most robust). -1 = leave Mercury's mode alone.
    pub broadcast_mode: i32,
    /// F16: give VarAC a BUFFER that counts down while Mercury sends, estimated from the data
    /// frames Mercury keys (Mercury's own BUFFER stays at the full size until all is acknowledged).
    pub estimate_buffer: bool,
    /// F12: when Mercury answers VarAC's CLEANTXBUFFER with WRONG, reply
    /// `CLEANTXBUFFER FAILED` (or `BUFFEREMPTY` if nothing is queued), as the VARA spec does.
    pub answer_cleantxbuffer: bool,
    /// F15: when the modem closes a connection, reset VarAC's side (TCP RST) instead of closing
    /// it normally. VarAC doesn't notice a normal close until it next sends something, but it
    /// reconnects by itself after a reset (baseline A6).
    pub reset_app_on_modem_close: bool,
    /// F18: when VarAC's command connection closes, send `LISTEN OFF` to Mercury first.
    /// Mercury keeps MYCALL and LISTEN ON with no client attached and would otherwise answer
    /// calls for a station nobody is operating. VarAC's start-up turns LISTEN ON again.
    pub listen_off_when_app_gone: bool,
    /// F19 (docs/07, M3): Data2G's ABORT is local only (the other station stays connected for
    /// 60-90 s), so during a Data2G session VarAC's ABORT is sent as DISCONNECT, and the real
    /// ABORT follows only if no DISCONNECTED comes within this time. 0 = off.
    pub abort_as_disconnect_secs: f64,
    /// F20 (docs/07, M4): Data2G raises BUSY at every frame it hears from the other station
    /// (at least every 37 s in a live session, keepalives included). After this long with no
    /// BUSY and no data in a Data2G session, the link is taken as dead: DISCONNECT, then ABORT
    /// (Data2G kept a one-sided link for 60-90 s or more, G10/G11). 0 = off.
    pub dead_link_secs: f64,
    /// F21 (docs/07, M5): turn Data2G's `MODE <name>` lines into VARA's `BITRATE (n) r bps
    /// TX/RX` (level and nominal rate from its mode table), and drop its ACK modes' lines.
    pub data2g_bitrate: bool,
    /// F22: VarAC only reads VARA's own `VERSION` wording (`VERSION VARA HF v4.9.3`). Data2G's
    /// `VERSION Data2G 1.0.0-beta1`, even with a `v` added, gives "Failed to read VARA version"
    /// at every start, and Mercury's `VARA version 4.9.0 registered` is ignored. Data2G's and
    /// Mercury's answers go to VarAC as this line instead. Empty = off (passed as they came).
    pub version_to_app: String,
    /// F23 (docs/07 G2): Data2G sends no `SN` lines, so VarAC has no signal reports, ping or
    /// Pathfinder SNR. It does report each heard burst's SNR as `REF id end offset snr` once
    /// a client has sent a HAND command: the mux sends `HAND CANCEL` (does nothing, always
    /// OK), keeps the `REF` lines from VarAC and gives it VARA's `SN snr` instead.
    pub data2g_snr: bool,
    /// F24: the mode Data2G sends KISS broadcasts in. Its own default, `qpsk-r1/5`, is 1200 Hz
    /// wide whatever VarAC's bandwidth; `n10-qpsk-r1/5` is 500 Hz. Sent as `BCAST MODE 0 <mode>`
    /// each time the mux connects to Data2G, which forgets it when the connection closes.
    /// Empty = off (Data2G's own choice).
    pub data2g_broadcast_mode: String,
    /// F25: don't give VarAC a `BUFFER n` with n not smaller than the text it is sending. VarAC
    /// seems to colour (text length - n) characters as sent, and logs an overflow each second
    /// when that is negative: n counts its framing too. VARA first reports BUFFER once some of
    /// the text is across, so VarAC manages without. The mux itself still uses the modem's n.
    pub hold_full_buffer: bool,
}

impl Default for Fixups {
    fn default() -> Self {
        Self {
            strip_cmd_keepalive: true,
            strip_data_keepalive: true,
            strip_lone_keepalive_in_message: true,
            keepalive_quiet_secs: 25.0,
            hold_disconnect_secs: 120.0,
            drop_idle_data: true,
            clean_tx_buffer: false,
            dedupe_disconnect: true,
            disconnect_watchdog_secs: 150.0,
            watchdog_send_abort: false,
            abort_fallback_secs: 30.0,
            rewrite_bitrate: false,
            bitrate_level_map: LevelMap::Mercury,
            bitrate_dedupe: true,
            bitrate_hold_ms: 250,
            connect_timeout_secs: 0.0,
            send_unencrypted_link: false,
            modem_silence_warn_secs: 150.0,
            broadcast_mode: 12,
            estimate_buffer: true,
            answer_cleantxbuffer: true,
            reset_app_on_modem_close: true,
            listen_off_when_app_gone: true,
            abort_as_disconnect_secs: 15.0,
            dead_link_secs: 60.0,
            data2g_bitrate: true,
            version_to_app: "VERSION VARA HF v4.9.3".into(),
            data2g_snr: true,
            data2g_broadcast_mode: "n10-qpsk-r1/5".into(),
            hold_full_buffer: true,
        }
    }
}

impl Config {
    /// No stations: the mux serves only its pages, for the setup wizard (no config file yet).
    pub fn setup() -> Self {
        toml::from_str("").expect("an empty config parses")
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        if self.instances.is_empty() && self.stations.is_empty() {
            bail!("config has no [[station]] (or [[instance]]) entries");
        }
        let mut names = std::collections::HashSet::new();
        for st in &self.stations {
            if st.name.trim().is_empty() {
                bail!("a station has no name");
            }
            if !names.insert(st.name.to_ascii_lowercase()) {
                bail!("two stations are named {:?}", st.name);
            }
            if let Some(r) = &st.rig {
                r.check().with_context(|| format!("station {}", st.name))?;
            }
            self.check_station(st)?;
        }
        if self.instances.is_empty() && !self.stations.iter().any(|s| s.enabled) {
            bail!("no station is enabled; enable at least one");
        }
        Self::check_fixups("[fixups]", &self.fixups)?;
        for i in &self.instances {
            if let Some(fx) = &i.fixups {
                Self::check_fixups(&format!("instance {}", i.name), fx)?;
            }
        }
        let mut ports = std::collections::HashSet::new();
        for i in &self.instances {
            let mut listen = vec![i.listen_cmd_port, i.listen_data_port()];
            listen.extend(i.listen_kiss_port);
            for p in listen {
                if !ports.insert((i.listen_host.clone(), p)) {
                    bail!("instance {}: listen port {} is used twice", i.name, p);
                }
            }
            let same_host = i.listen_host == i.modem_host;
            let same_cmd = i.listen_cmd_port == i.modem_cmd_port;
            let same_kiss = i.listen_kiss_port.is_some() && i.listen_kiss_port == i.modem_kiss_port;
            if same_host && (same_cmd || same_kiss) {
                bail!(
                    "instance {}: listen and modem ports are the same; move Mercury's ports in its INI",
                    i.name
                );
            }
            if i.listen_kiss_port.is_some() != i.modem_kiss_port.is_some() {
                bail!("instance {}: set both listen_kiss_port and modem_kiss_port, or neither", i.name);
            }
        }
        self.check_ports()?;
        self.check_version()?;
        Ok(())
    }

    /// "VARA compatible" needs a known VARA version for each band an enabled modem uses.
    fn check_version(&self) -> Result<()> {
        if self.version.answer != Some(VersionAnswer::VaraCompatible) {
            return Ok(());
        }
        // A version that is given must be a real one, even if no modem needs it now.
        for (key, given, list) in [
            ("vara_hf", &self.version.vara_hf, &VARA_HF_VERSIONS[..]),
            ("vara_fm", &self.version.vara_fm, &VARA_FM_VERSIONS[..]),
        ] {
            if let Some(v) = given.as_deref().filter(|v| !v.is_empty() && !list.contains(v)) {
                bail!("[version] {key} = {v:?} is not a version the multiplexer knows; use one of: {}", list.join(", "));
            }
        }
        for st in self.all_stations() {
            for (m, _) in st.modems.iter().filter(|(m, _)| m.kind != ModemType::Vara) {
                let who = format!("{} modem {}", st.name, m.name);
                let Some(band) = Self::band_of(m) else {
                    bail!("{who}: say whether it is an HF or an FM modem (band = \"hf\" or \"fm\"); the VARA compatible version answer needs it");
                };
                if self.compatible_version(band).is_none() {
                    let (name, key) = match band {
                        Band::Hf => ("VARA HF", "vara_hf"),
                        Band::Fm => ("VARA FM", "vara_fm"),
                    };
                    bail!("pick the {name} version for the VARA compatible answer ([version] {key}); {who} needs it");
                }
            }
        }
        Ok(())
    }

    /// The modem's band. The old `[[instance]]` format can't say, and is taken as HF.
    fn band_of(m: &ModemCfg) -> Option<Band> {
        m.band.or(m.kind.usual_band())
    }

    fn compatible_version(&self, band: Band) -> Option<&str> {
        let v = match band {
            Band::Hf => &self.version.vara_hf,
            Band::Fm => &self.version.vara_fm,
        };
        v.as_deref().filter(|v| !v.is_empty())
    }

    fn version_reply(&self, m: &ModemCfg) -> VersionReply {
        match self.version.answer {
            None => VersionReply::AsBefore,
            Some(VersionAnswer::Modem) => VersionReply::Own,
            Some(VersionAnswer::VaraCompatible) if m.kind == ModemType::Vara => VersionReply::Own,
            Some(VersionAnswer::VaraCompatible) => {
                let told = |b| {
                    let name = if b == Band::Fm { "FM" } else { "HF" };
                    self.compatible_version(b).map(|v| VersionReply::Compatible(format!("{name} v{v}")))
                };
                Self::band_of(m).and_then(told).unwrap_or(VersionReply::Own)
            }
        }
    }

    fn check_fixups(name: &str, fx: &Fixups) -> Result<()> {
        if fx.broadcast_mode != -1 && !crate::modes::is_runtime_mode(fx.broadcast_mode) {
            bail!(
                "{name}: broadcast_mode = {} is not a mode Mercury can switch to; use -1 or one of: {}",
                fx.broadcast_mode,
                crate::modes::list()
            );
        }
        // It goes into a command line: one word, nothing that could end the line or add to it.
        let mode = &fx.data2g_broadcast_mode;
        if !mode.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '/' | '.' | '_')) {
            bail!("{name}: data2g_broadcast_mode = {mode:?} is not a Data2G mode name; use one like \"n10-qpsk-r1/5\", or \"\" for off");
        }
        Ok(())
    }

    pub fn fixups_for(&self, inst: &Instance) -> Fixups {
        inst.fixups.clone().unwrap_or_else(|| self.fixups.clone())
    }

    fn check_station(&self, st: &StationCfg) -> Result<()> {
        if let Some(fx) = &st.fixups {
            Self::check_fixups(&format!("station {}", st.name), fx)?;
        }
        let enabled: Vec<&ModemCfg> = st.modems.iter().filter(|m| m.enabled).collect();
        if enabled.is_empty() {
            bail!("station {}: no enabled modem", st.name);
        }
        let mut names = std::collections::HashSet::new();
        for m in &st.modems {
            if !names.insert(m.name.to_ascii_lowercase()) {
                bail!("station {}: two modems are named {:?}", st.name, m.name);
            }
            if let Some(p) = m.host_port {
                if m.kind != ModemType::Ardop {
                    bail!("station {} modem {}: host_port is for an ARDOP modem only", st.name, m.name);
                }
                if p == 0 || p == u16::MAX {
                    bail!("station {} modem {}: host_port must be from 1 to 65534", st.name, m.name);
                }
            }
            if let Some(fx) = &m.fixups {
                Self::check_fixups(&format!("station {} modem {}", st.name, m.name), fx)?;
            }
        }
        if let Some(tx) = &st.tx_modem {
            if !enabled.iter().any(|m| m.name.eq_ignore_ascii_case(tx)) {
                bail!("station {}: tx_modem = {tx:?} is not an enabled modem", st.name);
            }
        }
        Ok(())
    }

    /// No port used twice, by VarAC's side or any modem's (same host).
    fn check_ports(&self) -> Result<()> {
        let mut used: std::collections::HashMap<(String, u16), String> = std::collections::HashMap::new();
        for st in self.all_stations() {
            let mut ports = vec![(st.listen_host.clone(), st.listen_cmd_port, format!("{} VarAC command", st.name))];
            ports.push((st.listen_host.clone(), st.listen_data_port(), format!("{} VarAC data", st.name)));
            if let Some(k) = st.listen_kiss_port {
                ports.push((st.listen_host.clone(), k, format!("{} VarAC KISS", st.name)));
            }
            for (m, _) in &st.modems {
                let who = format!("{} modem {}", st.name, m.name);
                ports.push((m.host.clone(), m.cmd_port, format!("{who} command")));
                ports.push((m.host.clone(), m.data_port(), format!("{who} data")));
                if let Some(k) = m.kiss_port {
                    ports.push((m.host.clone(), k, format!("{who} KISS")));
                }
                if let Some(p) = m.host_port {
                    ports.push((st.listen_host.clone(), p, format!("{who} Winlink Express command")));
                    ports.push((st.listen_host.clone(), p + 1, format!("{who} Winlink Express data")));
                }
            }
            for (host, port, who) in ports {
                if let Some(other) = used.insert((host, port), who.clone()) {
                    bail!("port {port} is used twice: {other} and {who}");
                }
            }
        }
        Ok(())
    }

    /// Every enabled station, from either format, with only the enabled modems.
    pub fn all_stations(&self) -> Vec<Station> {
        let mut out = Vec::new();
        for i in &self.instances {
            let fx = self.fixups_for(i);
            let modem = ModemCfg {
                name: "modem".into(),
                kind: ModemType::Auto,
                enabled: true,
                listen: true,
                host: i.modem_host.clone(),
                cmd_port: i.modem_cmd_port,
                data_port: None,
                kiss_port: i.modem_kiss_port,
                program: None,
                args: String::new(),
                start_with_mux: false,
                clear_sound_devices: false,
                burst_call: false,
                host_port: None,
                settings_file: None,
                band: Some(Band::Hf),
                fixups: None,
            };
            let version_replies = vec![self.version_reply(&modem)];
            out.push(Station {
                name: i.name.clone(),
                listen_host: i.listen_host.clone(),
                listen_cmd_port: i.listen_cmd_port,
                listen_kiss_port: i.listen_kiss_port,
                fixups: fx.clone(),
                modems: vec![(modem, fx)],
                tx: 0,
                relisten_guard_secs: None,
                version_replies,
                rig: None,
            });
        }
        for st in self.stations.iter().filter(|s| s.enabled) {
            let fx = st.fixups.clone().unwrap_or_else(|| self.fixups.clone());
            let modems: Vec<(ModemCfg, Fixups)> = st
                .modems
                .iter()
                .filter(|m| m.enabled)
                .map(|m| (m.clone(), m.fixups.clone().unwrap_or_else(|| fx.clone())))
                .collect();
            let tx = st
                .tx_modem
                .as_ref()
                .and_then(|n| modems.iter().position(|(m, _)| m.name.eq_ignore_ascii_case(n)))
                .unwrap_or(0);
            let version_replies = modems.iter().map(|(m, _)| self.version_reply(m)).collect();
            out.push(Station {
                name: st.name.clone(),
                listen_host: st.listen_host.clone(),
                listen_cmd_port: st.listen_cmd_port,
                listen_kiss_port: st.listen_kiss_port,
                fixups: fx,
                modems,
                tx,
                relisten_guard_secs: st.relisten_guard_secs,
                version_replies,
                rig: st.rig.clone().filter(|r| r.kind != RigType::None),
            });
        }
        out
    }

    /// The traffic log folder: `[log] dir`, a relative one taken from the configuration file's
    /// folder (not the current folder, which is whatever program started the mux).
    pub fn log_dir(&self, config_path: &Path) -> PathBuf {
        if self.log.dir.is_absolute() {
            return self.log.dir.clone();
        }
        let base = std::path::absolute(config_path).unwrap_or_else(|_| config_path.to_path_buf());
        base.parent().map(|d| d.join(&self.log.dir)).unwrap_or_else(|| self.log.dir.clone())
    }
}

/// The environment variable that names the configuration file when `-c` isn't given.
pub const CONFIG_ENV: &str = "MUX_CONFIG";
/// The configuration file's name when none is given.
pub const DEFAULT_FILE: &str = "mux.toml";
/// The folder in `%APPDATA%` for the configuration when none is given.
pub const PROFILE_DIR: &str = "modem-mux";

/// Where the configuration file came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSource {
    /// `-c FILE`.
    Arg,
    /// The `MUX_CONFIG` environment variable.
    Env,
    /// `mux.toml` next to `modem-mux.exe`.
    ExeDir,
    /// `%APPDATA%\modem-mux\mux.toml` (made by the setup wizard if it isn't there).
    Profile,
}

impl ConfigSource {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Arg => "given with -c",
            Self::Env => "from MUX_CONFIG",
            Self::ExeDir => "next to modem-mux.exe",
            Self::Profile => "in your profile folder",
        }
    }
}

/// The configuration file to use, never from the current folder unless given as a relative
/// name (with `-c` or `MUX_CONFIG`): `-c FILE`, else `MUX_CONFIG`, else `mux.toml` next to the
/// program if it is there, else `%APPDATA%\modem-mux\mux.toml`. The result is absolute.
pub fn choose_config_path(
    arg: Option<&Path>,
    env: Option<&std::ffi::OsStr>,
    exe: Option<&Path>,
    appdata: Option<&Path>,
) -> (PathBuf, ConfigSource) {
    let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    if let Some(p) = arg {
        return (abs(p), ConfigSource::Arg);
    }
    if let Some(e) = env.filter(|e| !e.to_string_lossy().trim().is_empty()) {
        let s = e.to_string_lossy();
        return (abs(Path::new(s.trim().trim_matches('"'))), ConfigSource::Env);
    }
    let beside = exe.and_then(Path::parent).filter(|d| !d.as_os_str().is_empty()).map(|d| d.join(DEFAULT_FILE));
    if let Some(b) = beside.as_ref().filter(|b| b.is_file()) {
        return (abs(b), ConfigSource::ExeDir);
    }
    if let Some(a) = appdata.filter(|a| !a.as_os_str().is_empty()) {
        return (abs(&a.join(PROFILE_DIR).join(DEFAULT_FILE)), ConfigSource::Profile);
    }
    // No %APPDATA% (not Windows, or a stripped environment): next to the program.
    (abs(&beside.unwrap_or_else(|| PathBuf::from(DEFAULT_FILE))), ConfigSource::ExeDir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mux-cfgpath-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn config_path_order() {
        let exe_dir = tmp_dir("exe");
        let exe = exe_dir.join("modem-mux.exe");
        let appdata = tmp_dir("appdata");
        let profile = appdata.join(PROFILE_DIR).join(DEFAULT_FILE);
        // Nothing given and no mux.toml beside the program: the profile folder.
        let (p, s) = choose_config_path(None, None, Some(&exe), Some(&appdata));
        assert_eq!((p, s), (profile.clone(), ConfigSource::Profile));
        // An empty MUX_CONFIG counts as not set.
        let (_, s) = choose_config_path(None, Some("  ".as_ref()), Some(&exe), Some(&appdata));
        assert_eq!(s, ConfigSource::Profile);
        // mux.toml beside the program wins over the profile folder.
        std::fs::write(exe_dir.join(DEFAULT_FILE), "").unwrap();
        let (p, s) = choose_config_path(None, None, Some(&exe), Some(&appdata));
        assert_eq!((p, s), (exe_dir.join(DEFAULT_FILE), ConfigSource::ExeDir));
        // MUX_CONFIG wins over that (quotes taken off), and -c over everything.
        let env_file = appdata.join("station.toml");
        let quoted = format!("\"{}\"", env_file.display());
        let (p, s) = choose_config_path(None, Some(quoted.as_ref()), Some(&exe), Some(&appdata));
        assert_eq!((p, s), (env_file.clone(), ConfigSource::Env));
        let arg = exe_dir.join("other.toml");
        let (p, s) = choose_config_path(Some(&arg), Some(env_file.as_os_str()), Some(&exe), Some(&appdata));
        assert_eq!((p, s), (arg, ConfigSource::Arg));
        // A relative -c is made absolute (from the current folder).
        let (p, _) = choose_config_path(Some(Path::new("rel.toml")), None, None, None);
        assert!(p.is_absolute() && p.ends_with("rel.toml"), "{}", p.display());
        let _ = std::fs::remove_dir_all(&exe_dir);
        let _ = std::fs::remove_dir_all(&appdata);
    }

    #[test]
    fn log_dir_follows_the_config_file() {
        let mut cfg = Config::setup();
        let base = std::env::temp_dir().join("cfgdir");
        assert_eq!(cfg.log_dir(&base.join("mux.toml")), base.join("logs"));
        let abs = std::env::temp_dir().join("elsewhere");
        cfg.log.dir = abs.clone();
        assert_eq!(cfg.log_dir(&base.join("mux.toml")), abs);
    }

    #[test]
    fn example_config_parses() {
        // Normal use: one station.
        let cfg: Config = toml::from_str(include_str!("../mux.example.toml")).unwrap();
        cfg.validate().unwrap();
        let st = cfg.all_stations();
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].listen_data_port(), 8301);
        assert_eq!(st[0].modems.len(), 1, "Mercury and Data2G are there but off");
        assert_eq!(st[0].modems[0].0.kind, ModemType::Vara);
        assert_eq!(cfg.stations[0].modems.len(), 3);
    }

    #[test]
    fn data2g_sound_devices_kept_by_default() {
        let base = "[[station]]\nname='A'\nlisten_cmd_port=8300\n[[station.modem]]\nname='D'\ntype='data2g'\ncmd_port=18500\n";
        let cfg: Config = toml::from_str(base).unwrap();
        assert!(!cfg.stations[0].modems[0].clear_sound_devices);
        let cfg: Config = toml::from_str(&format!("{base}clear_sound_devices=true\n")).unwrap();
        assert!(cfg.stations[0].modems[0].clear_sound_devices);
        assert!(!cfg.stations[0].modems[0].burst_call);
        let cfg: Config = toml::from_str(&format!("{base}burst_call=true\n")).unwrap();
        assert!(cfg.stations[0].modems[0].burst_call);
    }

    #[test]
    fn host_port_is_for_ardop_and_clashes_are_found() {
        let cfg = |kind: &str, cmd: u16, host: u16| -> Result<()> {
            toml::from_str::<Config>(&format!(
                "[[station]]\nname='A'\nlisten_cmd_port=8300\n[[station.modem]]\nname='M'\ntype='{kind}'\ncmd_port={cmd}\nhost_port={host}\n"
            ))
            .unwrap()
            .validate()
        };
        cfg("ardop", 18900, 8200).unwrap();
        assert!(cfg("vara", 18900, 8200).unwrap_err().to_string().contains("ARDOP modem only"));
        // ARDOP itself still on 8200, and VarAC's port taken by the data port.
        assert!(cfg("ardop", 8200, 8200).unwrap_err().to_string().contains("8200 is used twice"));
        assert!(cfg("ardop", 18900, 8299).unwrap_err().to_string().contains("8300 is used twice"));
        assert!(cfg("ardop", 18900, 65535).is_err() && cfg("ardop", 18900, 0).is_err());
    }

    #[test]
    fn winlink_ardop_config_parses() {
        let cfg: Config = toml::from_str(include_str!("../mux.winlink-ardop.toml")).unwrap();
        cfg.validate().unwrap();
        let st = cfg.all_stations();
        assert_eq!((st.len(), st[0].modems[0].0.host_port), (1, Some(8200)));
    }

    #[test]
    fn loopback_and_baseline_configs_parse() {
        for text in [
            include_str!("../mux.loopback.toml"),
            include_str!("../mux.baseline.toml"),
            include_str!("../mux.baseline-data2g.toml"),
        ] {
            let cfg: Config = toml::from_str(text).unwrap();
            cfg.validate().unwrap();
            assert!(cfg.instances.is_empty());
            assert_eq!(cfg.all_stations().len(), 2);
        }
    }

    #[test]
    fn old_instance_format_still_read() {
        let cfg: Config = toml::from_str(
            "[[instance]]\nname='A'\nlisten_cmd_port=8300\nlisten_kiss_port=8100\nmodem_cmd_port=18300\nmodem_kiss_port=18100\n",
        )
        .unwrap();
        cfg.validate().unwrap();
        let st = cfg.all_stations();
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].modems[0].0.kind, ModemType::Auto);
        assert_eq!(st[0].modems[0].0.data_port(), 18301);
    }

    #[test]
    fn multi_modem_config_parses() {
        let cfg: Config = toml::from_str(include_str!("../tests/fixtures/multi-vara-mercury.toml")).unwrap();
        cfg.validate().unwrap();
        let st = cfg.all_stations();
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].modems.len(), 2);
        assert_eq!(st[0].modems[1].0.kind, ModemType::Mercury);
        assert_eq!(st[0].modems[1].0.data_port(), 18501);
        assert_eq!(st[0].tx, 0);
    }

    #[test]
    fn bench_multi_config_parses() {
        // The bench file itself, whatever modems it has now.
        let cfg: Config = toml::from_str(include_str!("../mux.multi.toml")).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.all_stations().len(), 2);
    }

    #[test]
    fn bench_ardop_config_parses() {
        // Read, not included: the private bench configs aren't in the public copy of the source.
        let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).ok();
        let Some(text) = read("mux.bench-ardop.toml") else { return };
        let cfg: Config = toml::from_str(&text).unwrap();
        cfg.validate().unwrap();
        let st = cfg.all_stations();
        let got: Vec<_> = st.iter().map(|s| (s.name.as_str(), s.listen_cmd_port, s.modems[0].0.cmd_port, s.modems[0].0.data_port())).collect();
        assert_eq!(got, [("N0CALL", 8300, 18900, 18901), ("N1CALL", 8400, 19000, 19001)]);
        for s in &st {
            let m = &s.modems[0].0;
            assert_eq!((s.modems.len(), m.kind, m.kiss_port, m.start_with_mux), (1, ModemType::Ardop, None, false));
            // ARDOP_Win listens on the port in the arguments.
            assert_eq!(m.args, format!("TCPIP {} 127.0.0.1", m.cmd_port));
        }
        // No modem port of another bench config.
        let ours: Vec<u16> = st.iter().flat_map(|s| [s.modems[0].0.cmd_port, s.modems[0].0.data_port()]).collect();
        for text in [
            "mux.loopback.toml",
            "mux.multi.toml",
            "mux.baseline.toml",
            "mux.baseline-data2g.toml",
            "mux.baseline-aether.toml",
            "mux.bench-merc-d2g.toml",
            "mux.bench-trimode.toml",
        ]
        .into_iter()
        .filter_map(read)
        {
            let other: Config = toml::from_str(&text).unwrap();
            for (m, _) in other.all_stations().iter().flat_map(|s| &s.modems) {
                for p in [Some(m.cmd_port), Some(m.data_port()), m.kiss_port].into_iter().flatten() {
                    assert!(!ours.contains(&p), "port {p} is {}'s", m.name);
                }
            }
        }
    }

    fn station(extra: &str, modems: &str) -> Result<Config> {
        let text = format!("[[station]]
name='S'
listen_cmd_port=8300
{extra}
{modems}");
        let cfg: Config = toml::from_str(&text)?;
        cfg.validate()?;
        Ok(cfg)
    }
    const TWO: &str = "[[station.modem]]
name='A'
cmd_port=18300
[[station.modem]]
name='B'
type='mercury'
cmd_port=18500
";

    #[test]
    fn station_checks() {
        // tx_modem picks the TX modem; default the first enabled one.
        assert_eq!(station("tx_modem='b'", TWO).unwrap().all_stations()[0].tx, 1);
        assert_eq!(station("", TWO).unwrap().all_stations()[0].tx, 0);
        assert!(station("tx_modem='C'", TWO).is_err(), "unknown TX modem");
        // A disabled modem isn't run, and can't be the TX modem.
        let dis = TWO.replace("name='A'", "name='A'
enabled=false");
        assert_eq!(station("", &dis).unwrap().all_stations()[0].modems.len(), 1);
        assert!(station("tx_modem='A'", &dis).is_err());
        // Ports: a modem's data port (cmd + 1) can't be another modem's command port.
        let clash = TWO.replace("18500", "18301");
        assert!(station("", &clash).is_err());
        assert!(station("", &TWO.replace("18300", "8300")).is_err(), "VarAC's own port");
        assert!(station("", &TWO.replace("name='B'", "name='a'")).is_err(), "same name");
        assert!(station("", "").is_err(), "no modem");
    }

    #[test]
    fn disabled_station_not_run() {
        let two = |a: &str, b: &str| -> Result<Config> {
            let text = format!(
                "[[station]]\nname='A'\n{a}\nlisten_cmd_port=8300\n[[station.modem]]\nname='V'\ncmd_port=18300\n\
                 [[station]]\nname='{b}'\nlisten_cmd_port=8400\n[[station.modem]]\nname='V'\ncmd_port=18400\n"
            );
            let cfg: Config = toml::from_str(&text)?;
            cfg.validate()?;
            Ok(cfg)
        };
        let st = two("enabled=false", "B").unwrap().all_stations();
        assert_eq!(st.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["B"]);
        assert!(two("", "a").is_err(), "same name");
        let none = "[[station]]\nname='A'\nenabled=false\nlisten_cmd_port=8300\n[[station.modem]]\nname='V'\ncmd_port=18300\n";
        let cfg: Config = toml::from_str(none).unwrap();
        assert!(cfg.validate().is_err(), "no enabled station");
    }

    #[test]
    fn same_ports_rejected() {
        let cfg: Config = toml::from_str(
            "[[instance]]\nname='x'\nlisten_cmd_port=8300\nmodem_cmd_port=8300\n",
        )
        .unwrap();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn bad_broadcast_mode_rejected() {
        let cfg: Config = toml::from_str(
            "[fixups]\nbroadcast_mode=8\n[[instance]]\nname='x'\nlisten_cmd_port=8300\nmodem_cmd_port=18300\n",
        )
        .unwrap();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn data2g_broadcast_mode_is_one_word_or_empty() {
        let load = |mode: &str| {
            let text = format!("[fixups]\ndata2g_broadcast_mode={mode}\n[[instance]]\nname='x'\nlisten_cmd_port=8300\nmodem_cmd_port=18300\n");
            toml::from_str::<Config>(&text).unwrap()
        };
        for good in ["''", "'n10-qpsk-r1/5'", "'qpsk-r1/5'"] {
            assert!(load(good).validate().is_ok(), "{good}");
        }
        for bad in ["' '", "'AUTO n10-qpsk-r1/5'", "'n10-qpsk-r1/5 '", r#""n10-qpsk-r1/5\rABORT""#, r#""n10\u0000""#, "'n10-qpsk-r1/5\u{e9}'"] {
            assert!(load(bad).validate().is_err(), "{bad}");
        }
        assert_eq!(Fixups::default().data2g_broadcast_mode, "n10-qpsk-r1/5");
    }

    #[test]
    fn f24_off_in_the_baseline_configs_and_on_in_the_example() {
        for (file, mode) in [
            ("mux.baseline.toml", ""),
            ("mux.baseline-data2g.toml", ""),
            ("mux.baseline-aether.toml", ""),
            ("mux.example.toml", "n10-qpsk-r1/5"),
        ] {
            let c = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap();
            assert_eq!(c.fixups.data2g_broadcast_mode, mode, "{file}");
        }
    }

    /// One station, its modems given as `(type, extra lines)`.
    fn with_version(version: &str, modems: &[(&str, &str)]) -> Result<Config> {
        let mut t = format!("{version}\n[[station]]\nname = \"N0CALL\"\nlisten_cmd_port = 8300\n");
        for (i, (kind, extra)) in modems.iter().enumerate() {
            t += &format!("[[station.modem]]\nname = \"M{i}\"\ntype = \"{kind}\"\ncmd_port = {}\n{extra}\n", 18300 + 100 * i);
        }
        let c: Config = toml::from_str(&t)?;
        c.validate()?;
        Ok(c)
    }

    #[test]
    fn version_answer_needs_a_version_for_each_band() {
        let refused = |v: &str, m: &[(&str, &str)]| with_version(v, m).unwrap_err().to_string();
        const COMPAT: &str = "[version]\nanswer = \"vara-compatible\"\n";
        let all = [("vara", ""), ("mercury", ""), ("generic-vara", "band = \"fm\"")];
        // None picked, only one of the two, one that doesn't exist, an FM version for HF.
        assert!(refused(COMPAT, &all).contains("pick the VARA HF version"));
        assert!(refused(&format!("{COMPAT}vara_hf = \"\""), &all).contains("pick the VARA HF version"));
        assert!(refused(&format!("{COMPAT}vara_hf = \"4.9.3\""), &all).contains("pick the VARA FM version"));
        assert!(refused(&format!("{COMPAT}vara_hf = \"4.4.3\""), &all).contains("not a version"));
        assert!(refused(&format!("{COMPAT}vara_hf = \"4.9.3\"\nvara_fm = \"9.9.9\""), &all).contains("not a version"));
        // HF or FM must be said when the type doesn't tell.
        assert!(refused(&format!("{COMPAT}vara_hf = \"4.9.3\""), &[("generic-vara", "")]).contains("HF or an FM"));
        assert!(with_version("[version]\nanswer = \"other\"", &all).is_err());

        let c = with_version(&format!("{COMPAT}vara_hf = \"4.9.3\"\nvara_fm = \"4.4.3\""), &all).unwrap();
        let hf = VersionReply::Compatible("HF v4.9.3".into());
        let fm = VersionReply::Compatible("FM v4.4.3".into());
        assert_eq!(c.all_stations()[0].version_replies, [VersionReply::Own, hf, fm]);
        // Only what the enabled modems need: FM alone, VARA alone, a disabled HF modem.
        with_version(&format!("{COMPAT}vara_fm = \"4.4.3\""), &[("generic-vara", "band = \"fm\""), ("mercury", "enabled = false")]).unwrap();
        with_version(COMPAT, &[("vara", "")]).unwrap();
    }

    #[test]
    fn version_answer_own_or_not_set() {
        let m = [("mercury", ""), ("generic-vara", "")];
        let own = with_version("[version]\nanswer = \"modem\"", &m).unwrap();
        assert_eq!(own.all_stations()[0].version_replies, [VersionReply::Own, VersionReply::Own]);
        let old = with_version("", &m).unwrap();
        assert_eq!(old.all_stations()[0].version_replies, [VersionReply::AsBefore, VersionReply::AsBefore]);
    }
}
