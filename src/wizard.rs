//! The setup wizard (`/wizard`, docs/05 section 7.6). From a callsign and the modem programs
//! to put behind it, it plans a station with free ports, writes those ports into the modems'
//! own settings files (VARA.ini, mercury.ini; Data2G gets a settings file per callsign, a copy
//! of its data2g.conf, given with --config; ARDOP_Win TNC.ini) and adds the station to the mux's file. Every file
//! it changes is backed up first.
//!
//! Other modems come from the modem catalog (docs/08): any `generic-vara` modem there can be
//! picked, and its ports and callsign are written as its catalog entry says (`modemsettings.rs`,
//! the same as Set its ports on the configuration page). A modem that serves several callsigns
//! with a settings file each (Aether's radios) gets a file no other callsign of the
//! configuration holds.

use std::collections::HashSet;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::{Band, Config, Fixups, ModemType, VersionAnswer, VersionConfig, VARA_FM_VERSIONS, VARA_HF_VERSIONS};
use crate::settings::{self, ModemForm, StationForm};

/// A callsign, upper-cased: a prefix of 1 to 3 letters and digits with at least one letter,
/// the call area digit, then 1 to 4 letters (N0CALL, VE3XYZ, 2E0ABC, 9A1AA, 3DA0XY).
pub fn callsign(s: &str) -> Result<String> {
    let c = s.trim().to_ascii_uppercase();
    if c.is_empty() {
        bail!("enter your callsign");
    }
    if let Some(bad) = c.chars().find(|ch| !ch.is_ascii_alphanumeric()) {
        bail!("{c}: a callsign has only letters and digits (not {bad:?}; leave out /P, -1 and the like)");
    }
    if !(3..=7).contains(&c.len()) {
        bail!("{c}: a callsign has 3 to 7 letters and digits");
    }
    // The call area digit is the last digit: only letters follow it.
    let Some(i) = c.rfind(|ch: char| ch.is_ascii_digit()) else {
        bail!("{c}: a callsign has a digit in it, like the 0 in N0CALL");
    };
    let (prefix, suffix) = (&c[..i], &c[i + 1..]);
    if suffix.is_empty() || suffix.len() > 4 {
        bail!("{c}: after the call area digit come 1 to 4 letters (N0CALL)");
    }
    if prefix.is_empty() || prefix.len() > 3 || !prefix.chars().any(|ch| ch.is_ascii_alphabetic()) {
        bail!("{c}: before the call area digit comes a prefix of 1 to 3 characters with a letter in it (K, VE, 2E)");
    }
    Ok(c)
}

#[derive(Debug, Clone, Deserialize)]
pub struct WizardReq {
    pub callsign: String,
    /// The mux configuration file to save in: a new one, or one to add the station to.
    /// Relative names are next to the running mux's file.
    #[serde(default)]
    pub file: String,
    pub modems: Vec<WizardModem>,
    /// Set the station up again if the file has one of this name.
    #[serde(default)]
    pub replace: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WizardModem {
    #[serde(rename = "type")]
    pub kind: ModemType,
    pub program: String,
    #[serde(default)]
    pub start_with_mux: bool,
    /// A modem from the catalog (driver generic-vara), by its id.
    #[serde(default)]
    pub catalog_id: Option<String>,
    /// For a catalog modem: the settings file the user picked (an Aether radio's). Empty: the
    /// wizard picks one.
    #[serde(default)]
    pub settings_file: Option<String>,
    /// HF or FM: asked for a modem whose type doesn't tell (Aether).
    #[serde(default)]
    pub band: Option<Band>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub callsign: String,
    /// The configuration file it is saved in (full path), and whether it is a new file.
    pub file: String,
    pub new_file: bool,
    /// The file has a station of this name already: applying replaces it (keeping its ports).
    pub exists: bool,
    /// The ports VarAC is to use: the mux listens on them.
    pub varac_cmd_port: u16,
    pub varac_data_port: u16,
    pub varac_kiss_port: u16,
    pub modems: Vec<PlanModem>,
    /// The file's version answer after applying, in words.
    pub version: String,
    #[serde(skip)]
    version_cfg: VersionConfig,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanModem {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ModemType,
    pub program: String,
    pub cmd_port: u16,
    pub data_port: u16,
    /// None: ARDOP has no KISS port.
    pub kiss_port: Option<u16>,
    pub args: String,
    pub start_with_mux: bool,
    /// The modem's own settings file the wizard changes, and the changes (empty: none needed).
    pub file: Option<String>,
    pub changes: Vec<Change>,
    /// Why the wizard can't do it, and what to do by hand instead.
    pub manual: Option<String>,
    /// Something to know that needs nothing done now.
    pub note: Option<String>,
    /// `file` is new: made from this one (Data2G's usual settings), with `changes`.
    pub copy_from: Option<String>,
    /// A modem from the catalog, by its id.
    pub catalog_id: Option<String>,
    /// A catalog modem's settings file, when it isn't the catalog's usual one (saved in the
    /// mux's file as the modem's `settings_file`).
    pub settings_file: Option<String>,
    /// A catalog modem's settings files found (its usual one and those of the same name below
    /// it, such as Aether's radios), to pick from.
    pub choices: Vec<FileChoice>,
    /// HF or FM, for a modem whose type doesn't tell.
    pub band: Option<Band>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileChoice {
    pub file: String,
    /// The callsign the file holds now.
    pub call: Option<String>,
    /// Another station of the configuration whose file it is.
    pub taken_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    pub key: String,
    pub old: Option<String>,
    pub new: String,
}

fn type_label(k: ModemType) -> &'static str {
    match k {
        ModemType::Vara => "VARA",
        ModemType::Mercury => "Mercury",
        ModemType::Data2g => "Data2G",
        ModemType::Ardop => "ARDOP",
        ModemType::GenericVara => "Modem",
        ModemType::Auto => "Modem",
    }
}

/// Whether something on this PC has the port: it can't be bound, or it answers.
pub fn port_in_use(p: u16) -> bool {
    let any = SocketAddr::from(([0, 0, 0, 0], p));
    let lo = SocketAddr::from(([127, 0, 0, 1], p));
    TcpListener::bind(any).is_err()
        || TcpListener::bind(lo).is_err()
        || TcpStream::connect_timeout(&lo, Duration::from_millis(100)).is_ok()
}

/// Ports for one more modem, the way the wizard picks them: a command port from 18300 in steps of
/// 100 (its data port, command + 1, free too), and a KISS port from 18100. `used`: the ports the
/// configuration (as edited on the page) already gives out.
pub fn free_modem_ports(used: &HashSet<u16>, in_use: &dyn Fn(u16) -> bool) -> Option<(u16, u16)> {
    let free = |p: u16| !used.contains(&p) && !in_use(p);
    let cmd = (0..100u16).map(|i| 18300 + 100 * i).find(|&c| free(c) && free(c + 1))?;
    let kiss = (0..200u16).map(|i| 18100 + i).find(|&k| k != cmd && k != cmd + 1 && free(k))?;
    Some((cmd, kiss))
}

/// The ports the file's stations use (VarAC's and the modems'), and the status page's.
fn used_ports(cfg: &Config, skip: Option<&str>) -> HashSet<u16> {
    let mut used = HashSet::new();
    for st in cfg.stations.iter().filter(|s| Some(s.name.as_str()) != skip) {
        used.extend([st.listen_cmd_port, st.listen_cmd_port.wrapping_add(1)]);
        used.extend(st.listen_kiss_port);
        for m in &st.modems {
            used.extend([m.cmd_port, m.data_port()]);
            used.extend(m.kiss_port);
            used.extend(m.host_port.into_iter().flat_map(|p| [p, p.wrapping_add(1)]));
        }
    }
    if let Some(p) = cfg.web.listen.rsplit_once(':').and_then(|(_, p)| p.parse().ok()) {
        used.insert(p);
    }
    used
}

/// Where a modem program keeps its settings: VARA.exe -> VARA.ini, VARAFM.exe -> VARAFM.ini,
/// Mercury (mercury.exe, mercury-ui.exe) -> mercury.ini, next to the program. Data2G ->
/// data2g.conf next to the program if there is one (a portable copy), else the user's
/// %LOCALAPPDATA%\Data2G\data2g.conf.
fn settings_file(kind: ModemType, program: &Path) -> Option<PathBuf> {
    let dir = program.parent()?;
    match kind {
        ModemType::Vara => Some(dir.join(format!("{}.ini", program.file_stem()?.to_string_lossy()))),
        ModemType::Mercury => Some(dir.join("mercury.ini")),
        ModemType::Ardop => Some(dir.join("ARDOP_Win TNC.ini")),
        ModemType::Data2g => {
            let own = dir.join("data2g.conf");
            if own.is_file() {
                return Some(own);
            }
            std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Data2G").join("data2g.conf")).or(Some(own))
        }
        _ => None,
    }
}

/// The Data2G settings file of one callsign, in the folder of Data2G's usual file `base`.
fn data2g_conf(base: &Path, call: &str) -> PathBuf {
    base.parent().unwrap_or(Path::new("")).join(format!("data2g-{call}-modem-mux.conf"))
}

/// ARDOP_Win.exe, also with its version in the name (ARDOP_Win.1.9.4.612.exe).
fn is_ardop_win(program: &Path) -> bool {
    program.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("ardop_win"))
}

/// Winlink Express installs ARDOP_Win in its own folder and uses it from there.
fn in_winlink_folder(program: &Path) -> bool {
    program.parent().is_some_and(|d| d.join("RMS Express.exe").is_file())
}

/// The section of the settings file that holds the ports.
fn ini_section(kind: ModemType) -> &'static str {
    match kind {
        ModemType::Vara => "Setup",
        ModemType::Data2g => "General",
        ModemType::Ardop => "ARDOP_Win TNC",
        _ => "main",
    }
}

fn same_path(a: &str, b: &str) -> bool {
    let n = |s: &str| s.trim().replace('/', "\\").to_ascii_lowercase();
    n(a) == n(b)
}

/// The configuration file to save in, from the name the user gave: ends in .toml, in a folder
/// that is there; a relative name is next to `base` (the running mux's file).
pub fn target(file: &str, base: &Path) -> Result<PathBuf> {
    let f = file.trim().trim_matches('"').trim();
    if f.is_empty() {
        bail!("enter the name of the file to save the configuration in (for example mux.toml)");
    }
    let p = PathBuf::from(f);
    if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")) {
        bail!("{f}: a configuration file's name ends in .toml (for example mux.toml)");
    }
    let p = if p.is_absolute() {
        p
    } else {
        base.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_default().join(p)
    };
    let p = std::path::absolute(&p).with_context(|| format!("{f}: not a usable file name"))?;
    if p.is_dir() {
        bail!("{} is a folder: give a file name ending in .toml", p.display());
    }
    if !p.parent().is_some_and(Path::is_dir) {
        bail!("{}: its folder isn't there", p.display());
    }
    Ok(p)
}

/// The file's configuration: empty if it isn't there yet. Not validated (it may have no
/// station yet); the result of the edit is.
fn load_target(p: &Path) -> Result<Config> {
    if !p.exists() {
        return Ok(Config::setup());
    }
    let text = std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?;
    toml::from_str(&text).with_context(|| format!("{} is not a configuration file the mux can read", p.display()))
}

/// A new configuration file, before its first station.
fn new_file_text(web_listen: &str) -> String {
    format!(
        "# modem-mux configuration, made by the setup wizard. Change it on the configuration page\n\
         # (http://{web_listen}/config) or here. Start the mux with it:\n\
         #   modem-mux.exe -c <this file>\n\
         \n\
         [log]\n\
         dir = \"logs\"          # traffic logs, one JSONL file per station per run\n\
         traffic = true\n\
         level = \"info\"\n\
         \n\
         [web]\n\
         enabled = true\n\
         listen = \"{web_listen}\"   # status page: http://{web_listen}\n"
    )
    .replace('\n', "\r\n")
}

/// The plan, checking ports with `in_use`. `base` is the running mux's configuration file.
pub fn plan_with(base: &Path, req: &WizardReq, in_use: &dyn Fn(u16) -> bool) -> Result<Plan> {
    let call = callsign(&req.callsign)?;
    let path = target(&req.file, base)?;
    if req.modems.is_empty() {
        bail!("pick at least one modem");
    }
    // The catalog modems picked, from the catalog in use (with the user's own changes).
    let catalog: Vec<crate::catalog::CatalogModem> = if req.modems.iter().any(|m| m.catalog_id.is_some()) {
        crate::catalog::state(base).modems.into_iter().map(|e| e.modem).collect()
    } else {
        Vec::new()
    };
    let entry = |m: &WizardModem| m.catalog_id.as_deref().and_then(|id| catalog.iter().find(|e| e.id == id));
    let mut kinds = HashSet::new();
    for m in &req.modems {
        let label = match &m.catalog_id {
            Some(id) => {
                let e = entry(m).with_context(|| format!("{id} isn't a modem in the catalog"))?;
                if e.driver != ModemType::GenericVara {
                    bail!("{}: the wizard sets it up as VARA, Mercury, Data2G or ARDOP", e.name);
                }
                e.name.clone()
            }
            None if matches!(m.kind, ModemType::Vara | ModemType::Mercury | ModemType::Data2g | ModemType::Ardop) => type_label(m.kind).to_string(),
            None => bail!("the wizard sets up VARA, Mercury, Data2G, ARDOP and the modems in the catalog"),
        };
        if !kinds.insert(label.to_lowercase()) {
            bail!("one {label} per callsign");
        }
        let p = m.program.trim();
        if p.is_empty() {
            bail!("pick the {label} program");
        }
        if !Path::new(p).is_file() {
            bail!("{label}: {p} is not there");
        }
        // ardopcf takes its port and sound devices on the command line and has no settings file.
        if m.kind == ModemType::Ardop && !is_ardop_win(Path::new(p)) {
            bail!("ARDOP: the wizard sets up ARDOP_Win.exe. Add another ARDOP, such as ardopcf, on the configuration page");
        }
    }
    let cfg = load_target(&path)?;
    if !cfg.instances.is_empty() {
        bail!("{} uses the old [[instance]] format: pick another file", path.display());
    }
    let old = cfg.stations.iter().find(|s| s.name.eq_ignore_ascii_case(&call));
    // A program folder serves one station: another station's copy can't be moved. Not Data2G:
    // each callsign has its own settings file (--config), so one copy serves them all. Nor a
    // catalog modem marked shared (Aether: a radio for each callsign).
    for m in req.modems.iter().filter(|m| m.kind != ModemType::Data2g && !entry(m).is_some_and(|e| e.shared)) {
        for st in cfg.stations.iter().filter(|s| Some(s.name.as_str()) != old.map(|o| o.name.as_str())) {
            if let Some(o) = st.modems.iter().find(|o| o.program.as_deref().is_some_and(|p| same_path(p, &m.program))) {
                bail!(
                    "{} is {}'s {} already. Each callsign needs its own copy of the program, in its own folder (copy the folder, e.g. C:\\VARA to C:\\VARA-{call}).",
                    m.program.trim(),
                    st.name,
                    o.name
                );
            }
        }
    }
    let mut used = used_ports(&cfg, old.map(|s| s.name.as_str()));
    let free = |p: u16, used: &HashSet<u16>| !used.contains(&p) && !in_use(p);

    // VarAC's ports: a station being set up again keeps them (VarAC points there already).
    let pick_varac = |used: &HashSet<u16>| {
        (0..50u16)
            .map(|i| (8300 + 100 * i, 8100 + i))
            .find(|&(c, k)| free(c, used) && free(c + 1, used) && free(k, used))
    };
    let (vc, vk) = match old {
        Some(s) => {
            let k = s.listen_kiss_port.or_else(|| (0..50u16).map(|i| 8100 + i).find(|&k| free(k, &used)));
            (s.listen_cmd_port, k.context("no free port for VarAC's KISS port")?)
        }
        None => pick_varac(&used).context("no free ports for VarAC from 8300")?,
    };
    used.extend([vc, vc + 1, vk]);

    // Mercury's own page (ui_port) must differ between copies.
    let other_ui: HashSet<u16> = cfg
        .stations
        .iter()
        .flat_map(|s| &s.modems)
        .filter(|m| m.kind == ModemType::Mercury)
        .filter_map(|m| m.program.as_deref())
        .filter(|p| !req.modems.iter().any(|r| same_path(p, &r.program)))
        .filter_map(|p| settings_file(ModemType::Mercury, Path::new(p)))
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .filter_map(|t| ini_get(&t, "main", "ui_port").and_then(|v| v.parse().ok()))
        .collect();

    let mut modems = Vec::new();
    for m in &req.modems {
        let cat = entry(m);
        let name = cat.map_or_else(|| type_label(m.kind).to_string(), |e| e.name.clone());
        let program = m.program.trim().to_string();
        let prev = old.and_then(|s| s.modems.iter().find(|o| if cat.is_some() { o.name.eq_ignore_ascii_case(&name) } else { o.kind == m.kind }));
        let cmd = match prev {
            Some(p) => p.cmd_port,
            None => (0..100u16)
                .map(|i| 18300 + 100 * i)
                .find(|&c| free(c, &used) && free(c + 1, &used))
                .context("no free modem ports from 18300")?,
        };
        used.extend([cmd, cmd + 1]);
        let kiss = match prev.and_then(|p| p.kiss_port) {
            _ if m.kind == ModemType::Ardop => None,
            Some(k) => Some(k),
            None => Some( (0..200u16).map(|i| 18100 + i).find(|&k| free(k, &used)).context("no free KISS port from 18100")?),
        };
        used.extend(kiss);
        let mut pm = PlanModem {
            name: name.clone(),
            kind: m.kind,
            program: program.clone(),
            cmd_port: cmd,
            data_port: cmd + 1,
            kiss_port: kiss,
            args: String::new(),
            start_with_mux: m.start_with_mux,
            file: None,
            changes: Vec::new(),
            manual: None,
            note: None,
            copy_from: None,
            catalog_id: None,
            settings_file: None,
            choices: Vec::new(),
            band: None,
        };
        if let Some(e) = cat {
            pm.kind = e.driver;
            pm.band = m.band.or_else(|| prev.and_then(|p| p.band));
            if pm.band.is_none() {
                bail!("choose HF or FM for {name}");
            }
            pm.catalog_id = Some(e.id.clone());
            let chosen = m.settings_file.as_deref().map(str::trim).filter(|f| !f.is_empty()).map(str::to_string);
            let chosen = chosen.or_else(|| prev.and_then(|p| p.settings_file.clone()));
            plan_catalog(&mut pm, e, &call, chosen.as_deref(), &cfg, old.map(|s| s.name.as_str()));
            modems.push(pm);
            continue;
        }
        let kind = m.kind;
        // Data2G: a settings file of its own per callsign, beside Data2G's usual data2g.conf,
        // given with --config when the mux starts it. A new one starts as a copy of that file.
        let mut copy_from: Option<PathBuf> = None;
        let file = match kind {
            ModemType::Data2g => {
                let base = settings_file(kind, Path::new(&program)).with_context(|| format!("{program}: no folder"))?;
                let own = data2g_conf(&base, &call);
                if !own.is_file() {
                    copy_from = Some(base);
                }
                // The ports go in the file only, as for VARA and Mercury.
                pm.args = format!("--config \"{}\"", own.display());
                let stem = Path::new(&program).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                if stem.contains("web") {
                    // data2g-web's own page is on 8400 unless told otherwise.
                    let w = (0..50u16).map(|i| 8480 + i).find(|&w| free(w, &used)).context("no free port for Data2G's web page")?;
                    used.insert(w);
                    pm.args.push_str(&format!(" --web-port {w}"));
                }
                own
            }
            _ => settings_file(kind, Path::new(&program)).with_context(|| format!("{program}: no folder"))?,
        };
        let kiss = kiss.unwrap_or_default(); // not used for ARDOP
        let section = ini_section(kind);
        let mut want: Vec<(&str, String)> = match kind {
            ModemType::Vara => vec![("TCP Command Port", cmd.to_string()), ("KISS Port", kiss.to_string())],
            ModemType::Data2g => vec![("command_port", cmd.to_string()), ("kiss_port", kiss.to_string()), ("mycall", call.clone())],
            ModemType::Ardop => vec![("TCPIP Port", cmd.to_string())],
            _ => vec![("arq_tcp_base_port", cmd.to_string()), ("broadcast_tcp_port", kiss.to_string())],
        };
        pm.file = Some(file.display().to_string());
        pm.copy_from = copy_from.as_ref().map(|f| f.display().to_string());
        let by_hand = match kind {
            ModemType::Vara => format!("in {name}'s Settings, VARA Setup: TCP command port {cmd}, KISS port {kiss}"),
            ModemType::Ardop => format!("in ARDOP_Win's TNC setup: TCPIP Port# {cmd}"),
            _ => format!("in mercury.ini, [main]: arq_tcp_base_port = {cmd}, broadcast_tcp_port = {kiss}"),
        };
        if kind == ModemType::Data2g {
            pm.note = Some(format!(
                "The mux starts Data2G with --config, so this callsign's Data2G keeps its settings in {}. Data2G started from its own shortcut uses its usual settings file instead.",
                file.display()
            ));
        }
        if kind == ModemType::Ardop {
            // On the command line too: without it, every ARDOP_Win also listens on port 8517.
            pm.args = format!("TCPIP {cmd} 127.0.0.1");
            if in_winlink_folder(Path::new(&program)) {
                pm.note = Some(
                    "This is Winlink Express's own ARDOP_Win, and its port will be changed: Winlink Express may no longer reach it. To keep Winlink Express as it is, copy ARDOP_Win.exe to a folder of its own (for example C:\\ARDOP), start the copy once to set its sound card, close it, then go back and pick the copy.".into(),
                );
            }
        }
        let text = match &copy_from {
            Some(src) => std::fs::read_to_string(src).ok(),
            None => std::fs::read_to_string(&file).ok(),
        };
        if kind == ModemType::Data2g {
            let before = prev.map_or("", |p| p.args.as_str());
            pm.args.push_str(&kiss_width_args(before, text.as_deref().unwrap_or(""), &cfg.fixups.data2g_broadcast_mode));
        }
        match text {
            None if kind == ModemType::Data2g => {
                pm.manual = Some(format!(
                    "Data2G's settings file {} isn't there to copy for {call}. Run Data2G, set it up (sound card, rig) and save its settings so it creates the file, close it, then press Check again.",
                    copy_from.as_deref().unwrap_or(&file).display()
                ));
            }
            None => {
                pm.manual = Some(format!(
                    "{} isn't there yet: start {name} once and close it, then run the wizard again; or set {by_hand}.",
                    file.display()
                ));
            }
            Some(text) => {
                let mut running_ports: Vec<u16> =
                    want.iter().filter_map(|(k, _)| ini_get(&text, section, k)?.parse().ok()).take(1).collect();
                if kind == ModemType::Mercury {
                    let ui: Option<u16> = ini_get(&text, "main", "ui_port").and_then(|v| v.parse().ok());
                    running_ports.extend(ui);
                    if ui.is_none_or(|u| other_ui.contains(&u)) {
                        let u = (0..100u16)
                            .map(|i| 10000 + i)
                            .find(|&u| !other_ui.contains(&u) && free(u, &used))
                            .context("no free port for Mercury's ui_port")?;
                        used.insert(u);
                        want.push(("ui_port", u.to_string()));
                    }
                }
                let (_, changes) = ini_set(&text, section, &want);
                // A running modem writes its settings back when it closes, undoing ours. (A new
                // copy isn't any running modem's file.)
                if copy_from.is_none() && !changes.is_empty() && running_ports.iter().any(|&p| in_use(p)) {
                    let by_hand = if kind == ModemType::Data2g {
                        format!("in Data2G's Settings: callsign {call}, command port {cmd}, KISS port {kiss}")
                    } else {
                        by_hand.clone()
                    };
                    pm.manual = Some(format!(
                        "{name} looks to be running (port {} answers). Close it and press Check again: it saves its settings when it closes, which would undo the change. Or set {by_hand}.",
                        running_ports.iter().find(|&&p| in_use(p)).copied().unwrap_or_default()
                    ));
                }
                pm.changes = changes;
            }
        }
        modems.push(pm);
    }
    let (version_cfg, version) = version_plan(&cfg, old.map(|s| s.name.as_str()), &modems);
    Ok(Plan {
        callsign: call,
        file: path.display().to_string(),
        new_file: !path.exists(),
        exists: old.is_some(), varac_cmd_port: vc, varac_data_port: vc + 1, varac_kiss_port: vk, modems, version, version_cfg })
}

/// F24: what Data2G's arguments say about the width of its KISS broadcasts: ` --kiss-bw 500`.
/// The user's own `--kiss-bw` and `--broadcast-mode` (in `before`, the arguments so far) are kept
/// instead. Nothing if the settings file saves a broadcast mode, since Data2G doesn't start its
/// modem with a saved mode wider than `--kiss-bw`, or if the mux is set not to ask for a 500 Hz mode.
fn kiss_width_args(before: &str, settings: &str, mux_mode: &str) -> String {
    let mut own = String::new();
    let mut words = before.split_whitespace();
    while let Some(w) = words.next() {
        let (flag, value) = w.split_once('=').map_or((w, None), |(f, v)| (f, Some(v)));
        if matches!(flag, "--kiss-bw" | "--broadcast-mode") {
            if let Some(v) = value.or_else(|| words.next()) {
                own.push_str(&format!(" {flag} {v}"));
            }
        }
    }
    if !own.is_empty() {
        return own;
    }
    let saved = ini_get(settings, "General", "broadcast_mode").is_some_and(|v| !v.trim().is_empty());
    if saved || !crate::data2g_modes::within_500_hz(mux_mode) {
        return String::new();
    }
    " --kiss-bw 500".into()
}

/// The modem's programs (by file name) are those of a catalog entry.
fn is_entry_program(e: &crate::catalog::CatalogModem, program: &str) -> bool {
    let name = Path::new(program.trim()).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    e.exe.iter().any(|x| x.to_lowercase() == name)
}

fn norm_path(p: &str) -> String {
    p.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase()
}

/// The version answer a file gets from the wizard, and in words. One already chosen stays, with a
/// VARA version added if a modem needs one. Otherwise "VARA compatible", which VarAC reads.
fn version_plan(cfg: &Config, me: Option<&str>, modems: &[PlanModem]) -> (VersionConfig, String) {
    let mut v = cfg.version.clone();
    // The band of each modem that gets the answer; None: not said in the file.
    let mut bands: Vec<(String, Option<Band>)> = Vec::new();
    for st in cfg.stations.iter().filter(|s| Some(s.name.as_str()) != me) {
        for m in st.modems.iter().filter(|m| m.kind != ModemType::Vara) {
            bands.push((format!("{} {}", st.name, m.name), m.band.or(m.kind.usual_band())));
        }
    }
    bands.extend(modems.iter().filter(|m| m.kind != ModemType::Vara).map(|m| (m.name.clone(), m.band.or(m.kind.usual_band()))));
    if v.answer.is_none() {
        // version_to_app changed by hand is a choice too.
        if cfg.fixups.version_to_app != Fixups::default().version_to_app {
            return (v, "as version_to_app in the file says".into());
        }
        if let Some((who, _)) = bands.iter().find(|(_, b)| b.is_none()) {
            return (v, format!("left as it is: {who} doesn't say HF or FM yet. Choose it on the configuration page, then pick VARA compatible there"));
        }
        v.answer = Some(VersionAnswer::VaraCompatible);
        v.vara_hf.get_or_insert_with(|| VARA_HF_VERSIONS[0].into());
    }
    if v.answer == Some(VersionAnswer::Modem) {
        return (v, "each modem's own version, as chosen in the file".into());
    }
    for (band, key, newest) in [(Band::Hf, &mut v.vara_hf, VARA_HF_VERSIONS[0]), (Band::Fm, &mut v.vara_fm, VARA_FM_VERSIONS[0])] {
        if key.as_deref().unwrap_or("").is_empty() && bands.iter().any(|(_, b)| *b == Some(band)) {
            *key = Some(newest.into());
        }
    }
    let said: Vec<String> = [("HF", &v.vara_hf), ("FM", &v.vara_fm)]
        .into_iter()
        .filter_map(|(b, n)| n.as_deref().filter(|n| !n.is_empty()).map(|n| format!("VARA {b} v{n}")))
        .collect();
    let text = format!("VARA compatible ({})", said.join(", "));
    (v, text)
}

/// Aether keeps HF or FM in each radio's settings file (`[radio] air`). The wizard doesn't change
/// it, but says so when it isn't what the user chose.
fn aether_air_note(text: &str, band: Band) -> Option<String> {
    let t: toml::Table = text.parse().ok()?;
    let air = t.get("radio")?.get("air")?.as_str()?.to_lowercase();
    let (want, other) = match band {
        Band::Hf => ("HF", "fm"),
        Band::Fm => ("FM", "hf"),
    };
    (air == other).then(|| {
        format!("You chose {want}, but this Aether radio is set to {}. Change it in Aether, or go back and choose {0}.", other.to_uppercase())
    })
}

/// A catalog modem's part of the plan: which settings file (`chosen`, else one no other station
/// of `cfg` holds) and what writing its ports and callsign there would change.
fn plan_catalog(pm: &mut PlanModem, e: &crate::catalog::CatalogModem, call: &str, chosen: Option<&str>, cfg: &Config, me: Option<&str>) {
    let name = e.name.clone();
    let by_hand = format!("in {name}'s own settings: callsign {call}, command port {}, data port {}, KISS port {}", pm.cmd_port, pm.data_port, pm.kiss_port.unwrap_or_default());
    let Some(settings) = &e.settings else {
        pm.manual = Some(format!("The catalog doesn't say where {name} keeps its settings: set them {by_hand}."));
        return;
    };
    let var = &crate::catalog::env_var;
    let program = Path::new(&pm.program);
    let usual = match crate::modemsettings::file_for(settings, program, &pm.args, var) {
        Ok(f) => f,
        Err(err) => {
            pm.manual = Some(format!("{err:#}. Set them {by_hand}."));
            return;
        }
    };
    // Whose each file is: another station's modem of this kind names it (or uses the usual one),
    // or it holds another station's callsign.
    let others: Vec<&crate::config::StationCfg> = cfg.stations.iter().filter(|s| Some(s.name.as_str()) != me).collect();
    let mut owner = std::collections::HashMap::new();
    for st in &others {
        for o in st.modems.iter().filter(|o| o.program.as_deref().is_some_and(|p| is_entry_program(e, p))) {
            let f = match o.settings_file.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
                Some(f) => crate::catalog::expand(f, var),
                None => usual.display().to_string(),
            };
            owner.entry(norm_path(&f)).or_insert_with(|| st.name.clone());
        }
    }
    let taken_by = |f: &Path, held: Option<&str>| -> Option<String> {
        owner.get(&norm_path(&f.display().to_string())).cloned().or_else(|| {
            held.and_then(|h| others.iter().find(|s| s.name.eq_ignore_ascii_case(h)).map(|s| s.name.clone()))
        })
    };
    pm.choices = crate::modemsettings::nearby(settings, &usual)
        .into_iter()
        .map(|(f, c)| FileChoice { taken_by: taken_by(&f, c.as_deref()), file: f.display().to_string(), call: c })
        .collect();
    let file: PathBuf = match chosen {
        Some(f) => PathBuf::from(crate::catalog::expand(f.trim().trim_matches('"'), var)),
        None => {
            let free = |c: &&FileChoice| c.taken_by.is_none();
            // Files holding this callsign: the newest (an old radio left over may hold it too).
            let modified = |f: &str| std::fs::metadata(f).and_then(|m| m.modified()).ok();
            let mine: Vec<&FileChoice> =
                pm.choices.iter().filter(free).filter(|c| c.call.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(call))).collect();
            let pick = mine.iter().copied().max_by_key(|c| modified(&c.file));
            if let (true, Some(p)) = (mine.len() > 1, pick) {
                let rest: Vec<&str> = mine.iter().filter(|c| c.file != p.file).map(|c| c.file.as_str()).collect();
                pm.note = Some(format!(
                    "{} also hold{} {call}: the newest file is picked. If {name} runs {call} from another of them (in Aether, the radio set up for {call}), pick that one.",
                    rest.join(", "),
                    if rest.len() == 1 { "s" } else { "" }
                ));
            }
            let pick = pick.or_else(|| pm.choices.iter().filter(free).find(|c| same_path(&c.file, &usual.display().to_string())));
            let pick = pick.or_else(|| pm.choices.iter().find(free));
            match pick {
                Some(c) => PathBuf::from(&c.file),
                None if pm.choices.is_empty() => usual.clone(),
                None => {
                    let list: Vec<String> = pm.choices.iter().map(|c| format!("{} ({})", c.file, c.taken_by.as_deref().unwrap_or("?"))).collect();
                    pm.manual = Some(format!(
                        "Every {name} settings file here is another callsign's: {}. {} needs its own: in {name}, add one for {call} (in Aether: Setup, add a radio), close {name}, then press Check again.",
                        list.join(", "),
                        call
                    ));
                    return;
                }
            }
        }
    };
    pm.file = Some(file.display().to_string());
    if !same_path(&file.display().to_string(), &usual.display().to_string()) {
        pm.settings_file = Some(file.display().to_string());
    }
    let held = std::fs::read_to_string(&file).ok().and_then(|t| crate::modemsettings::current_call(settings, &t));
    if let Some(h) = taken_by(&file, held.as_deref()) {
        pm.manual = Some(format!("{} is {h}'s settings file: pick another one for {call}.", file.display()));
        return;
    }
    if let (true, Some(band)) = (e.id == "aether", pm.band) {
        if let Some(n) = std::fs::read_to_string(&file).ok().and_then(|t| aether_air_note(&t, band)) {
            pm.note = Some(pm.note.take().map_or(n.clone(), |old| format!("{old} {n}")));
        }
    }
    let ports = crate::modemsettings::Ports { call: call.to_string(), cmd: pm.cmd_port, data: pm.data_port, kiss: pm.kiss_port };
    let plan = match crate::modemsettings::plan(settings, &file, &ports) {
        Ok(p) => p,
        Err(err) => {
            pm.manual = Some(format!("{err:#}. Or set them {by_hand}."));
            return;
        }
    };
    pm.changes = plan.changes;
    if pm.changes.is_empty() {
        return;
    }
    // A running copy would write its own settings over these when it closes.
    let dir = program.parent().map(Path::to_path_buf).unwrap_or_default();
    let only = (settings.file.trim() == "{config}").then(|| file.display().to_string());
    let running = crate::launcher::running_programs(&e.exe.iter().map(|x| dir.join(x)).collect::<Vec<_>>(), only.as_deref());
    if !running.is_empty() {
        pm.manual = Some(format!(
            "{name} is running ({}). Close it and press Check again: it saves its settings when it closes, which would undo the change. Or set them {by_hand}.",
            running.join(", ")
        ));
    }
}

/// Write a catalog modem's settings as planned (checked again now).
fn write_catalog(base: &Path, m: &PlanModem, call: &str) -> Result<Option<String>> {
    let id = m.catalog_id.as_deref().unwrap_or_default();
    let st = crate::catalog::state(base);
    let e = st.modems.iter().find(|e| e.modem.id == id).with_context(|| format!("{id} isn't in the catalog"))?;
    let settings = e.modem.settings.as_ref().context("the catalog doesn't say where it keeps its settings")?;
    let file = m.file.as_deref().context("no settings file")?;
    let ports = crate::modemsettings::Ports { call: call.to_string(), cmd: m.cmd_port, data: m.data_port, kiss: m.kiss_port };
    let plan = crate::modemsettings::plan(settings, Path::new(file), &ports)?;
    crate::modemsettings::write(&plan)
}

#[derive(Debug, Serialize)]
pub struct Applied {
    pub plan: Plan,
    /// The copy of the mux's old file.
    pub backup: Option<String>,
    pub files: Vec<FileResult>,
}

#[derive(Debug, Serialize)]
pub struct FileResult {
    pub modem: String,
    pub file: String,
    pub backup: Option<String>,
    pub error: Option<String>,
}

/// Apply the plan: the modems' settings files, then the station in the mux's file (a new
/// file gets `[log]` and `[web]` too, the status page staying at `web_listen`).
pub fn apply_with(base: &Path, req: &WizardReq, web_listen: &str, in_use: &dyn Fn(u16) -> bool) -> Result<Applied> {
    let plan = plan_with(base, req, in_use)?;
    if plan.exists && !req.replace {
        bail!("{} is in the file already: tick \"Set it up again\" to replace it", plan.callsign);
    }
    let path = PathBuf::from(&plan.file);
    let path = path.as_path();
    let cfg = load_target(path)?;
    let old = cfg.stations.iter().find(|s| s.name.eq_ignore_ascii_case(&plan.callsign));
    let start = req.modems.iter().map(|m| m.start_with_mux);
    let modems: Vec<ModemForm> = plan
        .modems
        .iter()
        .zip(start)
        .map(|(m, start_with_mux)| {
            let prev = old.and_then(|s| s.modems.iter().find(|o| o.name == m.name));
            ModemForm {
                orig_name: prev.map(|o| o.name.clone()),
                name: m.name.clone(),
                kind: m.kind,
                enabled: true,
                listen: true,
                host: "127.0.0.1".into(),
                cmd_port: m.cmd_port,
                data_port: None,
                kiss_port: m.kiss_port,
                program: Some(m.program.clone()),
                args: m.args.clone(),
                start_with_mux,
                clear_sound_devices: prev.is_some_and(|o| o.clear_sound_devices),
                burst_call: prev.is_some_and(|o| o.burst_call),
                host_port: prev.and_then(|o| o.host_port),
                settings_file: if m.catalog_id.is_some() { m.settings_file.clone() } else { prev.and_then(|o| o.settings_file.clone()) },
                band: m.band.or_else(|| prev.and_then(|o| o.band)),
                fixups: None,
                own_fixups: false,
            }
        })
        .collect();
    let station = StationForm {
        orig_name: old.map(|s| s.name.clone()),
        name: plan.callsign.clone(),
        enabled: true,
        listen_cmd_port: plan.varac_cmd_port,
        listen_kiss_port: Some(plan.varac_kiss_port),
        tx_modem: modems.first().map(|m| m.name.clone()),
        rig: None,
        relisten_guard_secs: if modems.len() > 1 { Some(old.and_then(|s| s.relisten_guard_secs).unwrap_or(3.0)) } else { None },
        modems,
    };
    let mut form = if cfg.stations.is_empty() { Vec::new() } else { settings::read(path)?.stations };
    match form.iter_mut().find(|s| s.orig_name.as_deref() == station.orig_name.as_deref() && station.orig_name.is_some()) {
        Some(s) => *s = station,
        None => form.push(station),
    }
    // Check the mux's file first, so a refusal changes nothing.
    let text = match plan.new_file {
        true => new_file_text(web_listen),
        false => std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?,
    };
    let out = settings::edit_with(&text, &form, Some(&plan.version_cfg))?;
    let mut files = Vec::new();
    for m in plan.modems.iter().filter(|m| m.manual.is_none() && !m.changes.is_empty() && m.catalog_id.is_some()) {
        let r = write_catalog(base, m, &plan.callsign);
        files.push(FileResult {
            modem: m.name.clone(),
            file: m.file.clone().unwrap_or_default(),
            backup: r.as_ref().ok().cloned().flatten(),
            error: r.err().map(|e| format!("{e:#}")),
        });
    }
    for m in plan.modems.iter().filter(|m| m.catalog_id.is_none() && m.manual.is_none() && (!m.changes.is_empty() || m.copy_from.is_some())) {
        let Some(file) = &m.file else { continue };
        let section = ini_section(m.kind);
        let want: Vec<(&str, String)> = m.changes.iter().map(|c| (c.key.as_str(), c.new.clone())).collect();
        let r = write_ini(Path::new(file), m.copy_from.as_deref().map(Path::new), section, &want);
        files.push(FileResult {
            modem: m.name.clone(),
            file: file.clone(),
            backup: r.as_ref().ok().cloned().flatten(),
            error: r.err().map(|e| format!("{e:#}")),
        });
    }
    let backup = match plan.new_file {
        true => {
            std::fs::write(path, out).with_context(|| format!("cannot write {}", path.display()))?;
            None
        }
        false => settings::save(path, &form, Some(&plan.version_cfg))?.backup,
    };
    Ok(Applied { plan, backup, files })
}

/// Change keys in a modem's INI file, after a dated copy (`VARA.ini.20261211-051500.bak`).
/// With `copy_from`, `file` is made new from that one (nothing to back up): returns no backup.
fn write_ini(file: &Path, copy_from: Option<&Path>, section: &str, want: &[(&str, String)]) -> Result<Option<String>> {
    let src = copy_from.unwrap_or(file);
    let text = std::fs::read_to_string(src).with_context(|| format!("reading {}", src.display()))?;
    let (out, _) = ini_set(&text, section, want);
    let backup = if file.exists() {
        let b = PathBuf::from(format!("{}.{}.bak", file.display(), settings::stamp(SystemTime::now())));
        std::fs::copy(file, &b).with_context(|| format!("cannot write the backup {}", b.display()))?;
        Some(b.display().to_string())
    } else {
        None
    };
    std::fs::write(file, out).with_context(|| format!("cannot write {}", file.display()))?;
    Ok(backup)
}

/// A key's value in one section of an INI text.
pub fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            inside = t.eq_ignore_ascii_case(&format!("[{section}]"));
        } else if inside {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

/// Set keys in one section of an INI text, keeping everything else as it was (line endings,
/// spacing, order). Missing keys go at the end of the section, a missing section at the end.
pub fn ini_set(text: &str, section: &str, want: &[(&str, String)]) -> (String, Vec<Change>) {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let head = format!("[{section}]");
    let start = match lines.iter().position(|l| l.trim().eq_ignore_ascii_case(&head)) {
        Some(i) => i,
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(head);
            lines.len() - 1
        }
    };
    let mut changes = Vec::new();
    for (key, val) in want {
        let end = lines.iter().skip(start + 1).position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| start + 1 + i);
        let found = (start + 1..end).find(|&i| lines[i].split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)));
        match found {
            Some(i) => {
                let (k, v) = lines[i].split_once('=').unwrap_or_default();
                if v.trim() != val {
                    let pad: String = v.chars().take_while(|c| c.is_whitespace()).collect();
                    changes.push(Change { key: key.to_string(), old: Some(v.trim().to_string()), new: val.clone() });
                    lines[i] = format!("{k}={pad}{val}");
                }
            }
            None => {
                let spaced = (start + 1..end).any(|i| lines[i].contains(" = "));
                let at = (start + 1..end).rev().find(|&i| !lines[i].trim().is_empty()).map_or(start + 1, |i| i + 1);
                lines.insert(at, if spaced { format!("{key} = {val}") } else { format!("{key}={val}") });
                changes.push(Change { key: key.to_string(), old: None, new: val.clone() });
            }
        }
    }
    let mut out = lines.join(nl);
    if text.ends_with('\n') || text.is_empty() {
        out.push_str(nl);
    }
    (out, changes)
}

#[derive(Debug, Serialize)]
pub struct Found {
    #[serde(rename = "type")]
    pub kind: ModemType,
    pub path: String,
    /// The station and modem that use it already, if any.
    pub used_by: Option<String>,
    /// The modem in the catalog, and its name there.
    pub catalog_id: String,
    pub name: String,
}

/// Modem programs on this PC, found with the modem catalog (docs/08): each modem's program
/// names in its search folders (by default the folders in C:\, Program Files and Program Files
/// (x86), and the user's Programs folder, one level down).
pub fn find_programs(cfg_path: &Path) -> Vec<Found> {
    found_from(crate::catalog::find_installed(cfg_path), cfg_path)
}

fn found_from(hits: Vec<crate::catalog::Hit>, cfg_path: &Path) -> Vec<Found> {
    let cfg = Config::load(cfg_path).ok();
    let mut found: Vec<Found> = hits
        .into_iter()
        .map(|h| {
            let s = h.path.display().to_string();
            let used_by = cfg.as_ref().and_then(|c| {
                c.stations.iter().find_map(|st| {
                    st.modems
                        .iter()
                        .find(|m| m.program.as_deref().is_some_and(|q| same_path(q, &s)))
                        .map(|m| format!("{} {}", st.name, m.name))
                })
            });
            Found { kind: h.driver, path: s, used_by, catalog_id: h.id, name: h.name }
        })
        .collect();
    found.sort_by(|a, b| (type_label(a.kind), a.path.to_lowercase()).cmp(&(type_label(b.kind), b.path.to_lowercase())));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_ports_for_one_more_modem() {
        let used: HashSet<u16> = [18300, 18301, 18400, 18100].into_iter().collect();
        assert_eq!(free_modem_ports(&used, &|_| false), Some((18500, 18101)));
        // 18501 is taken by some other program: 18500 can't be used (its data port).
        assert_eq!(free_modem_ports(&used, &|p| p == 18501 || p == 18101), Some((18600, 18102)));
        assert_eq!(free_modem_ports(&HashSet::new(), &|_| true), None);
    }

    #[test]
    fn callsigns() {
        for ok in ["N2CALL", "n2call", " w1aw ", "VE3XYZ", "2E0ABC", "9A1AA", "3DA0XY", "N0CALL", "G4A"] {
            assert!(callsign(ok).is_ok(), "{ok}");
        }
        assert_eq!(callsign(" n2call ").unwrap(), "N2CALL");
        for bad in ["", "N2CALL/P", "N2CALL-1", "KJSJ", "K3", "123AB", "N2CALL1", "K3ABCDE", "ABCD1XY", "N 2CALL"] {
            assert!(callsign(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ini_changes_keep_the_rest() {
        let vara = "[Soundcard]\r\nInput=Line 1\r\n[Setup]\r\nTCP Command Port=8300\r\nKISS Port=8100\r\n[Monitor]\r\nX=1\r\n";
        let (out, ch) = ini_set(vara, "Setup", &[("TCP Command Port", "18300".into()), ("KISS Port", "8100".into())]);
        assert_eq!(out, vara.replace("Port=8300", "Port=18300"));
        assert_eq!(ch, vec![Change { key: "TCP Command Port".into(), old: Some("8300".into()), new: "18300".into() }]);
        assert_eq!(ini_get(&out, "setup", "tcp command port").as_deref(), Some("18300"));
        // Missing key: at the end of its section, in the section's style.
        let merc = "[main]\nui_port = 10000\n\n[ptt]\nx = 1\n";
        let (out, ch) = ini_set(merc, "main", &[("broadcast_tcp_port", "18102".into())]);
        assert_eq!(out, "[main]\nui_port = 10000\nbroadcast_tcp_port = 18102\n\n[ptt]\nx = 1\n");
        assert_eq!(ch[0].old, None);
        // Missing section.
        let (out, _) = ini_set("[a]\nb=1\n", "Setup", &[("KISS Port", "18100".into())]);
        assert_eq!(out, "[a]\nb=1\n\n[Setup]\nKISS Port=18100\n");
    }

    #[test]
    fn data2g_settings_file() {
        let dir = std::env::temp_dir().join(format!("mux-d2g-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("data2g-gui.exe");
        // No copy beside the program: the user's one.
        if let Some(app) = std::env::var_os("LOCALAPPDATA") {
            assert_eq!(settings_file(ModemType::Data2g, &exe), Some(PathBuf::from(app).join("Data2G").join("data2g.conf")));
        }
        std::fs::write(dir.join("data2g.conf"), "[General]\n").unwrap();
        assert_eq!(settings_file(ModemType::Data2g, &exe), Some(dir.join("data2g.conf")));
        assert_eq!(ini_section(ModemType::Data2g), "General");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn bench(dir: &Path) -> PathBuf {
        let p = dir.join("mux.toml");
        std::fs::write(
            &p,
            "[web]\nlisten = \"127.0.0.1:8088\"\n\n[[station]]\nname = \"N0CALL\"\nlisten_cmd_port = 8300\nlisten_kiss_port = 8100\n\n  [[station.modem]]\n  name = \"VARA\"\n  type = \"vara\"\n  cmd_port = 18300\n  kiss_port = 18100\n",
        )
        .unwrap();
        p
    }

    #[test]
    fn plan_and_apply_new_station() {
        let dir = std::env::temp_dir().join(format!("mux-wiz-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("VARA2")).unwrap();
        std::fs::create_dir_all(dir.join("Merc")).unwrap();
        std::fs::create_dir_all(dir.join("D2G")).unwrap();
        let cfg = bench(&dir);
        let vara = dir.join("VARA2").join("VARA.exe");
        std::fs::write(&vara, "").unwrap();
        std::fs::write(dir.join("VARA2").join("VARA.ini"), "[Setup]\r\nTCP Command Port=8300\r\nKISS Port=8100\r\n").unwrap();
        let merc = dir.join("Merc").join("mercury.exe");
        std::fs::write(&merc, "").unwrap();
        std::fs::write(dir.join("Merc").join("mercury.ini"), "[main]\nui_port = 10000\narq_tcp_base_port = 7001\n").unwrap();
        let d2g = dir.join("D2G").join("data2g-web.exe");
        std::fs::write(&d2g, "").unwrap();
        // A portable copy: its own data2g.conf (the test must not touch %LOCALAPPDATA%'s).
        std::fs::write(dir.join("D2G").join("data2g.conf"), "[General]\ncommand_port=8300\nkiss_port=8100\nmycall=N0CALL\n").unwrap();
        let req = WizardReq {
            callsign: "n2call".into(),
            file: cfg.display().to_string(),
            modems: vec![
                WizardModem { kind: ModemType::Vara, program: vara.display().to_string(), start_with_mux: true, catalog_id: None, settings_file: None, band: None },
                WizardModem { kind: ModemType::Mercury, program: merc.display().to_string(), start_with_mux: false, catalog_id: None, settings_file: None, band: None },
                WizardModem { kind: ModemType::Data2g, program: d2g.display().to_string(), start_with_mux: true, catalog_id: None, settings_file: None, band: None },
            ],
            replace: false,
        };
        // 18400 is taken by some other program.
        let busy = |p: u16| p == 18400;
        let plan = plan_with(&cfg, &req, &busy).unwrap();
        assert_eq!((plan.callsign.as_str(), plan.exists), ("N2CALL", false));
        assert_eq!((plan.varac_cmd_port, plan.varac_kiss_port), (8400, 8101));
        let ports: Vec<(u16, u16)> = plan.modems.iter().map(|m| (m.cmd_port, m.kiss_port.unwrap())).collect();
        assert_eq!(ports, vec![(18500, 18101), (18600, 18102), (18700, 18103)]);
        // Data2G: its own settings file for the callsign, beside D2G's data2g.conf, a copy of it.
        let own = dir.join("D2G").join("data2g-N2CALL-modem-mux.conf");
        let d2g_args = format!("--config \"{}\" --web-port 8480 --kiss-bw 500", own.display());
        assert_eq!(plan.modems[2].args, d2g_args);
        assert_eq!(plan.modems[1].changes.len(), 2, "{:?}", plan.modems[1].changes);
        assert_eq!(plan.modems[2].changes.len(), 3, "{:?}", plan.modems[2].changes);
        assert_eq!(plan.modems[2].file.as_deref(), Some(own.display().to_string().as_str()));
        assert_eq!(plan.modems[2].copy_from.as_deref(), Some(dir.join("D2G").join("data2g.conf").display().to_string().as_str()));
        // Something answering on VARA's old port: it's running, hands off its file.
        let running = |p: u16| p == 18400 || p == 8300;
        let p2 = plan_with(&cfg, &req, &running).unwrap();
        assert!(p2.modems[0].manual.as_deref().unwrap().contains("running"));

        let done = apply_with(&cfg, &req, "127.0.0.1:8088", &busy).unwrap();
        assert!(done.backup.is_some());
        assert_eq!(done.files.len(), 3);
        assert!(done.files.iter().all(|f| f.error.is_none()));
        assert!(done.files[0].backup.is_some() && done.files[1].backup.is_some() && done.files[2].backup.is_none());
        let ini = std::fs::read_to_string(dir.join("VARA2").join("VARA.ini")).unwrap();
        assert_eq!(ini, "[Setup]\r\nTCP Command Port=18500\r\nKISS Port=18101\r\n");
        let mini = std::fs::read_to_string(dir.join("Merc").join("mercury.ini")).unwrap();
        assert_eq!(mini, "[main]\nui_port = 10000\narq_tcp_base_port = 18600\nbroadcast_tcp_port = 18102\n");
        let conf = std::fs::read_to_string(&own).unwrap();
        assert_eq!(conf, "[General]\ncommand_port=18700\nkiss_port=18103\nmycall=N2CALL\n");
        // Data2G's usual file is only copied.
        let usual = std::fs::read_to_string(dir.join("D2G").join("data2g.conf")).unwrap();
        assert_eq!(usual, "[General]\ncommand_port=8300\nkiss_port=8100\nmycall=N0CALL\n");
        let c = Config::load(&cfg).unwrap();
        let st = c.stations.iter().find(|s| s.name == "N2CALL").unwrap();
        assert_eq!((st.listen_cmd_port, st.listen_kiss_port, st.tx_modem.as_deref()), (8400, Some(8101), Some("VARA")));
        assert_eq!(st.modems.len(), 3);
        assert!(st.modems[0].start_with_mux && !st.modems[1].start_with_mux);
        assert_eq!(st.modems[2].args, d2g_args, "quotes kept through the .toml");

        // Again: refused unless replacing; replacing keeps the ports, so nothing changes.
        assert!(apply_with(&cfg, &req, "127.0.0.1:8088", &busy).unwrap_err().to_string().contains("already"));
        let again = WizardReq { replace: true, ..req.clone() };
        let p3 = plan_with(&cfg, &again, &|p| p == 18400 || p == 8400 || p == 18500).unwrap();
        assert!(p3.exists && p3.varac_cmd_port == 8400 && p3.modems.iter().all(|m| m.changes.is_empty() && m.manual.is_none()));
        assert_eq!(p3.modems[2].args.matches("--kiss-bw").count(), 1, "not added twice: {}", p3.modems[2].args);
        // Another callsign can't take N2CALL's VARA.
        let other = WizardReq { callsign: "W1AW".into(), modems: vec![req.modems[0].clone()], ..req.clone() };
        assert!(plan_with(&cfg, &other, &busy).unwrap_err().to_string().contains("N2CALL's VARA"));
        // ...but it can use the same Data2G, with a settings file of its own.
        let shared = WizardReq { callsign: "W1AW".into(), modems: vec![req.modems[2].clone()], ..req.clone() };
        let ps = plan_with(&cfg, &shared, &busy).unwrap();
        let m = &ps.modems[0];
        assert!(m.manual.is_none() && m.args.contains("data2g-W1AW-modem-mux.conf"), "{m:?}");
        assert_ne!(m.cmd_port, 18700, "its own ports");
        assert!(m.changes.iter().any(|c| c.key == "mycall" && c.new == "W1AW"), "{:?}", m.changes);

        // A new file, named relative to the running mux's file: [log], [web] and the station.
        let d2 = WizardReq { callsign: "W1AW".into(), file: "new.toml".into(), modems: vec![req.modems[2].clone()], replace: false };
        let p = plan_with(&cfg, &d2, &busy).unwrap();
        assert!(p.new_file && p.file.ends_with("new.toml"), "{}", p.file);
        let done = apply_with(&cfg, &d2, "127.0.0.1:8099", &busy).unwrap();
        assert!(done.backup.is_none());
        let text = std::fs::read_to_string(dir.join("new.toml")).unwrap();
        assert!(text.contains("listen = \"127.0.0.1:8099\"") && text.contains("\r\n  [[station.modem]]\r\n  name = \"Data2G\""), "{text}");
        let c = Config::load(&dir.join("new.toml")).unwrap();
        assert_eq!((c.stations.len(), c.stations[0].name.as_str()), (1, "W1AW"));
        assert_eq!(p.version, "VARA compatible (VARA HF v4.9.3)");
        assert_eq!((c.version.answer, c.version.vara_hf.as_deref(), c.version.vara_fm), (Some(VersionAnswer::VaraCompatible), Some("4.9.3"), None));
        let w1aw = std::fs::read_to_string(dir.join("D2G").join("data2g-W1AW-modem-mux.conf")).unwrap();
        assert!(w1aw.contains("mycall=W1AW"), "{w1aw}");
        assert!(c.stations[0].modems[0].args.contains("data2g-W1AW-modem-mux.conf"));
        // File names refused.
        for bad in ["", "mux.txt", "no-such-folder\\mux.toml"] {
            let r = WizardReq { file: bad.into(), ..d2.clone() };
            assert!(plan_with(&cfg, &r, &busy).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A catalog modem shared by callsigns, with a settings file each (like Aether's radios):
    /// the wizard picks the file no other station holds, writes it, and saves it in the station.
    #[test]
    fn catalog_modem_with_a_settings_file_per_callsign() {
        let dir = std::env::temp_dir().join(format!("mux-wiz-cat-{}", std::process::id()));
        let radios = dir.join("Radio");
        std::fs::create_dir_all(radios.join("radios").join("3")).unwrap();
        let exe = radios.join("radio.exe");
        std::fs::write(&exe, "").unwrap();
        let first = radios.join("station.toml");
        let third = radios.join("radios").join("3").join("station.toml");
        std::fs::write(&first, "callsign = \"N0CALL\"\n\n[host]\nbind = \"127.0.0.1:18300\"\n").unwrap();
        std::fs::write(&third, "callsign = \"NOCALL\"\n\n[host]\nbind = \"127.0.0.1:8310\"\n").unwrap();
        // The test's own catalog entry (not the real Aether's, whose file is in %APPDATA%).
        std::fs::write(
            dir.join("modems.local.json"),
            r#"{ "schema": 1, "modems": [ { "id": "radio", "name": "Radio", "driver": "generic-vara", "exe": ["radio.exe"], "shared": true,
                 "settings": { "file": "station.toml", "format": "toml", "values": [
                   { "key": ["callsign"], "value": "{call}" }, { "key": ["host", "bind"], "value": "127.0.0.1:{cmd}" },
                   { "key": ["kiss", "bind"], "value": "127.0.0.1:{kiss}", "when": "kiss" } ] } } ] }"#,
        )
        .unwrap();
        let cfg = dir.join("mux.toml");
        std::fs::write(
            &cfg,
            format!(
                "[web]\nlisten = \"127.0.0.1:8088\"\n\n[[station]]\nname = \"N0CALL\"\nlisten_cmd_port = 8300\nlisten_kiss_port = 8100\n\n  [[station.modem]]\n  name = \"Radio\"\n  type = \"generic-vara\"\n  cmd_port = 18300\n  kiss_port = 18100\n  program = '{}'\n",
                exe.display()
            ),
        )
        .unwrap();
        let modem = WizardModem {
            kind: ModemType::GenericVara,
            program: exe.display().to_string(),
            start_with_mux: false,
            catalog_id: Some("radio".into()),
            settings_file: None,
            band: Some(Band::Fm),
        };
        let req = WizardReq { callsign: "N1CALL".into(), file: cfg.display().to_string(), modems: vec![modem.clone()], replace: false };
        let free = |_: u16| false;
        // HF or FM must be said.
        let unsaid = WizardReq { modems: vec![WizardModem { band: None, ..modem.clone() }], ..req.clone() };
        assert!(plan_with(&cfg, &unsaid, &free).unwrap_err().to_string().contains("choose HF or FM for Radio"));
        let plan = plan_with(&cfg, &req, &free).unwrap();
        assert!(plan.version.starts_with("left as it is: N0CALL Radio"), "{}", plan.version);
        let m = &plan.modems[0];
        assert!(m.manual.is_none(), "{m:?}");
        assert_eq!((m.name.as_str(), m.cmd_port, m.kiss_port), ("Radio", 18400, Some(18101)));
        assert_eq!(m.file.as_deref(), Some(third.display().to_string().as_str()), "N0CALL's file is skipped");
        assert_eq!(m.settings_file, m.file);
        assert_eq!(m.choices.len(), 2);
        assert_eq!(m.choices[0].taken_by.as_deref(), Some("N0CALL"));
        assert!(m.changes.iter().any(|c| c.key == "callsign" && c.new == "\"N1CALL\""), "{:?}", m.changes);

        // N0CALL's own file, picked: refused.
        let mine = WizardReq { modems: vec![WizardModem { settings_file: Some(first.display().to_string()), ..modem.clone() }], ..req.clone() };
        let p = plan_with(&cfg, &mine, &free).unwrap();
        assert!(p.modems[0].manual.as_deref().unwrap().contains("N0CALL's"), "{:?}", p.modems[0].manual);

        let done = apply_with(&cfg, &req, "127.0.0.1:8088", &free).unwrap();
        assert!(done.files.len() == 1 && done.files[0].error.is_none() && done.files[0].backup.is_some(), "{:?}", done.files);
        let t = std::fs::read_to_string(&third).unwrap();
        assert!(t.contains("callsign = \"N1CALL\"") && t.contains("bind = \"127.0.0.1:18400\"") && t.contains("bind = \"127.0.0.1:18101\""), "{t}");
        assert!(std::fs::read_to_string(&first).unwrap().contains("N0CALL"), "N0CALL's file not touched");
        let c = Config::load(&cfg).unwrap();
        let st = c.stations.iter().find(|s| s.name == "N1CALL").unwrap();
        assert_eq!(st.modems[0].kind, ModemType::GenericVara);
        assert_eq!(st.modems[0].settings_file.as_deref(), Some(third.display().to_string().as_str()));
        assert_eq!((st.modems[0].band, c.version.answer), (Some(Band::Fm), None));

        // A new file: VARA compatible, with a VARA FM version for the FM modem.
        let new = WizardReq { file: "fm.toml".into(), ..req.clone() };
        apply_with(&cfg, &new, "127.0.0.1:8088", &free).unwrap();
        let v = Config::load(&dir.join("fm.toml")).unwrap().version;
        assert_eq!(v.answer, Some(VersionAnswer::VaraCompatible));
        assert_eq!((v.vara_hf.as_deref(), v.vara_fm.as_deref()), (Some("4.9.3"), Some("4.4.3")));

        // A third callsign: both files are taken, so it is told to add one.
        let w = WizardReq { callsign: "W1AW".into(), ..req.clone() };
        let p = plan_with(&cfg, &w, &free).unwrap();
        assert!(p.modems[0].manual.as_deref().unwrap().contains("add one for W1AW"), "{:?}", p.modems[0].manual);
        // Not a catalog modem: refused.
        let bad = WizardReq { modems: vec![WizardModem { catalog_id: Some("nope".into()), ..modem }], ..req };
        assert!(plan_with(&cfg, &bad, &free).unwrap_err().to_string().contains("isn't a modem in the catalog"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ardop_win_beside_vara() {
        let dir = std::env::temp_dir().join(format!("mux-wiz-ardop-{}", std::process::id()));
        let folder = dir.join("ARDOP");
        std::fs::create_dir_all(&folder).unwrap();
        let vara = dir.join("VARA.exe");
        std::fs::write(&vara, "").unwrap();
        std::fs::write(dir.join("VARA.ini"), "[Setup]\r\nTCP Command Port=8300\r\nKISS Port=8100\r\n").unwrap();
        let exe = folder.join("ARDOP_Win.exe");
        std::fs::write(&exe, "").unwrap();
        let ini = folder.join("ARDOP_Win TNC.ini");
        let cfg = dir.join("mux.toml");
        let pick = |kind, p: &Path, start| WizardModem {
            kind, program: p.display().to_string(), start_with_mux: start, catalog_id: None, settings_file: None, band: None,
        };
        let req = WizardReq {
            callsign: "N0CALL".into(),
            file: cfg.display().to_string(),
            modems: vec![pick(ModemType::Vara, &vara, false), pick(ModemType::Ardop, &exe, true)],
            replace: false,
        };
        let free = |_: u16| false;
        // Never started: no settings file to change.
        assert!(plan_with(&cfg, &req, &free).unwrap().modems[1].manual.as_deref().unwrap().contains("start ARDOP once"));
        // As ARDOP_Win writes it: a byte order mark on a line of its own.
        let was = "\u{feff}\r\n[ARDOP_Win TNC]\r\nARQBandwidth=2400MAX\r\nTCPIP Port=8515\r\nTCPIP Address=127.0.0.1\r\n\r\n[Monitor]\r\nTop=1\r\n";
        std::fs::write(&ini, was).unwrap();
        let p = plan_with(&cfg, &req, &free).unwrap();
        let m = &p.modems[1];
        assert_eq!((m.name.as_str(), m.cmd_port, m.kiss_port, m.args.as_str()), ("ARDOP", 18400, None, "TCPIP 18400 127.0.0.1"));
        assert!(m.manual.is_none() && m.note.is_none(), "{m:?}");
        assert_eq!(m.changes, vec![Change { key: "TCPIP Port".into(), old: Some("8515".into()), new: "18400".into() }]);
        assert_eq!(p.version, "VARA compatible (VARA HF v4.9.3)");
        // Running: its file is left alone.
        let p = plan_with(&cfg, &req, &|p| p == 8515).unwrap();
        assert!(p.modems[1].manual.as_deref().unwrap().contains("ARDOP looks to be running"));

        let done = apply_with(&cfg, &req, "127.0.0.1:8088", &free).unwrap();
        assert!(done.files.len() == 2 && done.files.iter().all(|f| f.error.is_none() && f.backup.is_some()), "{:?}", done.files);
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), was.replace("8515", "18400"));
        let c = Config::load(&cfg).unwrap();
        let a = &c.stations[0].modems[1];
        assert_eq!((a.kind, a.cmd_port, a.kiss_port, a.start_with_mux), (ModemType::Ardop, 18400, None, true));
        assert_eq!(a.args, "TCPIP 18400 127.0.0.1");
        // Set up again: the same ports, nothing to change.
        let again = WizardReq { replace: true, ..req.clone() };
        let m = &plan_with(&cfg, &again, &|p| p == 18400).unwrap().modems[1];
        assert!(m.cmd_port == 18400 && m.changes.is_empty() && m.manual.is_none(), "{m:?}");
        // One copy per callsign.
        let other = WizardReq { callsign: "N1CALL".into(), modems: vec![req.modems[1].clone()], ..req.clone() };
        assert!(plan_with(&cfg, &other, &free).unwrap_err().to_string().contains("N0CALL's ARDOP"));
        // Winlink Express's own copy: a warning.
        std::fs::write(folder.join("RMS Express.exe"), "").unwrap();
        assert!(plan_with(&cfg, &again, &free).unwrap().modems[1].note.as_deref().unwrap().contains("Winlink Express"));
        // ardopcf isn't set up here.
        let cf = folder.join("ardopcf.exe");
        std::fs::write(&cf, "").unwrap();
        let r = WizardReq { modems: vec![pick(ModemType::Ardop, &cf, true)], ..again };
        assert!(plan_with(&cfg, &r, &free).unwrap_err().to_string().contains("configuration page"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_version_answer_already_chosen_stays() {
        let cfg = |t: &str| toml::from_str::<Config>(t).unwrap();
        let own = cfg("[version]\nanswer = \"modem\"\n");
        assert_eq!(version_plan(&own, None, &[]).0, own.version);
        let older = cfg("[version]\nanswer = \"vara-compatible\"\nvara_hf = \"4.9.1\"\n");
        assert_eq!(version_plan(&older, None, &[]), (older.version.clone(), "VARA compatible (VARA HF v4.9.1)".into()));
        let off = cfg("[fixups]\nversion_to_app = \"\"\n");
        assert_eq!(version_plan(&off, None, &[]).0.answer, None);
        assert_eq!(version_plan(&cfg(""), None, &[]).0.answer, Some(VersionAnswer::VaraCompatible));
    }

    #[test]
    fn says_when_aether_is_set_to_the_other_band() {
        let hf = "callsign = \"N0CALL\"\n[radio]\nair = \"hf\"\n";
        assert!(aether_air_note(hf, Band::Fm).unwrap().starts_with("You chose FM, but this Aether radio is set to HF."));
        assert_eq!(aether_air_note(hf, Band::Hf), None);
        assert_eq!(aether_air_note("callsign = \"N0CALL\"\n", Band::Fm), None);
    }

    #[test]
    fn f24_kiss_bw_500_in_data2gs_arguments() {
        let narrow = "n10-qpsk-r1/5";
        let conf = "[General]\nbroadcast_mode=\nkiss_port=18102\n";
        assert_eq!(kiss_width_args("", conf, narrow), " --kiss-bw 500");
        assert_eq!(kiss_width_args("--config \"C:\\d2g.conf\"", "", narrow), " --kiss-bw 500");
        // The user's own choice stays, and isn't doubled.
        assert_eq!(kiss_width_args("--kiss-bw 500", conf, narrow), " --kiss-bw 500");
        assert_eq!(kiss_width_args("--config x --kiss-bw=2400 --web-port 8480", conf, narrow), " --kiss-bw 2400");
        assert_eq!(kiss_width_args("--broadcast-mode qpsk-r1/3", conf, narrow), " --broadcast-mode qpsk-r1/3");
        // A mode saved in Data2G's file, a wide mode wanted from the mux, or F24 off.
        assert_eq!(kiss_width_args("", "[General]\nbroadcast_mode=qpsk-r1/5\n", narrow), "");
        assert_eq!(kiss_width_args("", conf, "qpsk-r1/5"), "");
        assert_eq!(kiss_width_args("", conf, ""), "");
    }
}
