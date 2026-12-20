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
}

impl ModemType {
    pub fn modem(self) -> Option<crate::core::Modem> {
        use crate::core::Modem;
        match self {
            ModemType::Auto => None,
            ModemType::Vara => Some(Modem::Vara),
            ModemType::Mercury => Some(Modem::Mercury),
            ModemType::Data2g => Some(Modem::Data2G),
            ModemType::GenericVara => Some(Modem::Other),
        }
    }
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
    #[serde(rename = "modem")]
    pub modems: Vec<ModemCfg>,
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
    /// The modem's own settings file, for the configuration page's "Set its ports" button,
    /// when it isn't the catalog's usual one: Aether's second radio, for example
    /// (`%APPDATA%\aether-hf\radios\2\station.toml`). `%NAME%` is an environment variable.
    #[serde(default)]
    pub settings_file: Option<String>,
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
    /// Address for the status page. Keep it on 127.0.0.1 unless you want other PCs to see it.
    pub listen: String,
    /// The pages' colour scheme: "system" (follow Windows), "light", "dark" or "night" (red).
    pub theme: String,
}

/// The colour schemes the pages have.
pub const THEMES: [&str; 4] = ["system", "light", "dark", "night"];

impl WebConfig {
    /// The colour scheme to use: one the file names that the pages don't have (an old or
    /// mistyped one) is "system", so it never stops the mux from starting.
    pub fn theme(&self) -> &str {
        if THEMES.contains(&self.theme.as_str()) { &self.theme } else { "system" }
    }
}

impl Default for WebConfig {
    fn default() -> Self {
        Self { enabled: true, listen: "127.0.0.1:8088".into(), theme: "system".into() }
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
        Ok(())
    }

    fn check_fixups(name: &str, fx: &Fixups) -> Result<()> {
        if fx.broadcast_mode != -1 && !crate::modes::is_runtime_mode(fx.broadcast_mode) {
            bail!(
                "{name}: broadcast_mode = {} is not a mode Mercury can switch to; use -1 or one of: {}",
                fx.broadcast_mode,
                crate::modes::list()
            );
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
                settings_file: None,
                fixups: None,
            };
            out.push(Station {
                name: i.name.clone(),
                listen_host: i.listen_host.clone(),
                listen_cmd_port: i.listen_cmd_port,
                listen_kiss_port: i.listen_kiss_port,
                fixups: fx.clone(),
                modems: vec![(modem, fx)],
                tx: 0,
                relisten_guard_secs: None,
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
            out.push(Station {
                name: st.name.clone(),
                listen_host: st.listen_host.clone(),
                listen_cmd_port: st.listen_cmd_port,
                listen_kiss_port: st.listen_kiss_port,
                fixups: fx,
                modems,
                tx,
                relisten_guard_secs: st.relisten_guard_secs,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
