//! Phase 4 (docs/05 5.2): the configuration page's back end. Reads the `[[station]]` part of
//! the config file into a form, writes a changed form back with `toml_edit` (comments, layout
//! and the keys the page doesn't show are kept), checks the result exactly as start-up would,
//! and keeps a dated copy of the old file. Also: "Test connection" and the Windows file picker.
//!
//! Stations (callsigns) can be added, deleted, reordered and disabled; modems likewise.
//!
//! The running mux doesn't change until it is restarted (applying without a restart is the
//! next step of phase 4).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Item, Table, Value};

use crate::config::{Band, Config, Fixups, ModemType, RigCfg, RigType, VersionAnswer, VersionConfig, VARA_FM_VERSIONS, VARA_HF_VERSIONS};

/// One station as the page shows and sends it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationForm {
    /// The station's name in the file (sent back so a renamed station is found). None: new.
    pub orig_name: Option<String>,
    pub name: String,
    /// A disabled station stays in the file but isn't run.
    #[serde(default = "yes")]
    pub enabled: bool,
    pub listen_cmd_port: u16,
    pub listen_kiss_port: Option<u16>,
    pub tx_modem: Option<String>,
    pub relisten_guard_secs: Option<f64>,
    /// `[station.rig]`; left as it is in the file if not sent.
    #[serde(default)]
    pub rig: Option<RigCfg>,
    pub modems: Vec<ModemForm>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModemForm {
    /// The modem's name in the file. None: added on the page.
    pub orig_name: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ModemType,
    pub enabled: bool,
    pub listen: bool,
    pub host: String,
    pub cmd_port: u16,
    pub data_port: Option<u16>,
    pub kiss_port: Option<u16>,
    pub program: Option<String>,
    #[serde(default)]
    pub args: String,
    pub start_with_mux: bool,
    /// Data2G: clear its sound devices before starting it (see `ModemCfg::clear_sound_devices`).
    #[serde(default)]
    pub clear_sound_devices: bool,
    /// ARDOP: call with BURSTCALL (see `ModemCfg::burst_call`).
    #[serde(default)]
    pub burst_call: bool,
    /// ARDOP: the port for Winlink Express (`ModemCfg::host_port`).
    #[serde(default)]
    pub host_port: Option<u16>,
    /// The modem's own settings file, when not the catalog's usual one (`ModemCfg::settings_file`).
    #[serde(default)]
    pub settings_file: Option<String>,
    /// HF or FM, for the VARA compatible version answer (`ModemCfg::band`).
    #[serde(default)]
    pub band: Option<Band>,
    /// Shown only: the fix-ups this modem runs with, and whether it has its own table.
    #[serde(default, skip_deserializing)]
    pub fixups: Option<Fixups>,
    #[serde(default, skip_deserializing)]
    pub own_fixups: bool,
}

#[derive(Debug, Serialize)]
pub struct ConfigForm {
    pub path: String,
    /// `[web]`: whether the status page is on and its address, as in the file.
    pub web_enabled: bool,
    pub web_listen: String,
    pub web_theme: String,
    /// Whether paired devices may connect over the home network, and over Tailscale.
    pub web_local_network: bool,
    pub web_tailscale: bool,
    /// `[updates] check`.
    pub updates_check: bool,
    /// `[version]`, and the VARA versions to choose from.
    pub version: VersionConfig,
    pub vara_hf_versions: &'static [&'static str],
    pub vara_fm_versions: &'static [&'static str],
    /// False for the old `[[instance]]` format, which the page can't edit.
    pub editable: bool,
    pub stations: Vec<StationForm>,
}

/// The file as the page shows it.
pub fn read(path: &Path) -> Result<ConfigForm> {
    let cfg = Config::load(path)?;
    let stations = cfg
        .stations
        .iter()
        .map(|st| {
            let st_fx = st.fixups.clone().unwrap_or_else(|| cfg.fixups.clone());
            StationForm {
                orig_name: Some(st.name.clone()),
                name: st.name.clone(),
                enabled: st.enabled,
                listen_cmd_port: st.listen_cmd_port,
                listen_kiss_port: st.listen_kiss_port,
                tx_modem: st.tx_modem.clone(),
                relisten_guard_secs: st.relisten_guard_secs,
                rig: Some(st.rig.clone().unwrap_or_default()),
                modems: st
                    .modems
                    .iter()
                    .map(|m| ModemForm {
                        orig_name: Some(m.name.clone()),
                        name: m.name.clone(),
                        kind: m.kind,
                        enabled: m.enabled,
                        listen: m.listen,
                        host: m.host.clone(),
                        cmd_port: m.cmd_port,
                        data_port: m.data_port,
                        kiss_port: m.kiss_port,
                        program: m.program.clone(),
                        args: m.args.clone(),
                        start_with_mux: m.start_with_mux,
                        clear_sound_devices: m.clear_sound_devices,
                        burst_call: m.burst_call,
                        host_port: m.host_port,
                        settings_file: m.settings_file.clone(),
                        band: m.band,
                        fixups: Some(m.fixups.clone().unwrap_or_else(|| st_fx.clone())),
                        own_fixups: m.fixups.is_some(),
                    })
                    .collect(),
            }
        })
        .collect();
    Ok(ConfigForm {
        path: path.display().to_string(),
        web_enabled: cfg.web.enabled,
        web_listen: cfg.web.listen.clone(),
        web_theme: cfg.web.theme().to_string(),
        web_local_network: cfg.web.local_network,
        web_tailscale: cfg.web.tailscale(),
        updates_check: cfg.updates.check,
        version: cfg.version.clone(),
        vara_hf_versions: &VARA_HF_VERSIONS,
        vara_fm_versions: &VARA_FM_VERSIONS,
        editable: cfg.instances.is_empty() && !cfg.stations.is_empty(),
        stations,
    })
}

#[derive(Debug, Serialize)]
pub struct Saved {
    /// The copy of the old file, or None if nothing changed.
    pub backup: Option<String>,
    pub changed: bool,
}

/// Apply the stations' form to the file's text. Errors if the result wouldn't load.
#[cfg(test)]
pub fn edit(text: &str, form: &[StationForm]) -> Result<String> {
    edit_with(text, form, None)
}

/// `[version]` as in the form. With no answer chosen the table is left as it is.
fn edit_version(doc: &mut DocumentMut, v: &VersionConfig) -> Result<()> {
    let Some(answer) = v.answer else { return Ok(()) };
    if doc.get("version").is_none() {
        let mut t = Table::new();
        t.decor_mut().set_prefix("\n");
        // Before the stations: they and what follows them go back in after it.
        let after: Vec<String> = doc.iter().map(|(k, _)| k.to_string()).skip_while(|k| k != "station").collect();
        let after: Vec<(String, Item)> = after.into_iter().filter_map(|k| doc.remove(&k).map(|i| (k, i))).collect();
        doc.insert("version", Item::Table(t));
        for (k, i) in after {
            doc.insert(&k, i);
        }
    }
    let t = doc["version"].as_table_mut().context("[version] is not a table")?;
    let name = match answer {
        VersionAnswer::Modem => "modem",
        VersionAnswer::VaraCompatible => "vara-compatible",
    };
    set(t, "answer", Some(name.into()), false);
    for (key, val) in [("vara_hf", &v.vara_hf), ("vara_fm", &v.vara_fm)] {
        set(t, key, val.as_deref().filter(|s| !s.is_empty()).map(Into::into), false);
    }
    Ok(())
}

/// `[station.rig]` as in the form. A station without the table and without a radio gets none.
fn edit_rig(st: &mut Table, r: &RigCfg) -> Result<()> {
    if st.get("rig").is_none() {
        if r.kind == RigType::None {
            return Ok(());
        }
        let mut t = Table::new();
        t.decor_mut().set_prefix("\n  ");
        st.insert("rig", Item::Table(t));
    }
    let t = st["rig"].as_table_mut().context("rig is not a [station.rig] table")?;
    let usual = RigCfg::default();
    let kind = match r.kind {
        RigType::None => "none",
        RigType::Flrig => "flrig",
        RigType::Hamlib => "hamlib",
    };
    let known: Vec<String> = t.iter().map(|(k, _)| k.to_string()).collect();
    set(t, "type", Some(kind.into()), false);
    set(t, "host", Some(r.host.trim().into()), r.host.trim() == usual.host);
    set(t, "port", r.port.map(|p| i64::from(p).into()), false);
    set(t, "poll_secs", Some(r.poll_secs.into()), r.poll_secs == usual.poll_secs);
    // New keys are indented like the table.
    let new: Vec<String> = t.iter().map(|(k, _)| k.to_string()).filter(|k| !known.contains(k)).collect();
    for k in new {
        if let Some(mut key) = t.key_mut(&k) {
            key.leaf_decor_mut().set_prefix("  ");
        }
    }
    Ok(())
}

/// `edit`, and `[version]` too if given.
pub fn edit_with(text: &str, form: &[StationForm], version: Option<&VersionConfig>) -> Result<String> {
    let mut doc: DocumentMut = text.parse().context("the config file is not valid TOML")?;
    if doc.contains_key("instance") {
        bail!("this config uses the old [[instance]] format; edit it by hand");
    }
    if form.is_empty() {
        bail!("keep at least one station");
    }
    // A file without stations yet (the setup wizard's new file) starts an empty list.
    let old: Vec<Table> =
        doc.get("station").and_then(Item::as_array_of_tables).map(|a| a.iter().cloned().collect()).unwrap_or_default();
    // A new station's modems are indented like the existing stations' modems (2 spaces if none).
    let indents = old.iter().find_map(modem_indents).unwrap_or_else(|| ("  ".into(), "  ".into()));
    // The stations in the form's order: existing ones keep their table (comments, fix-ups and
    // unknown keys), new ones get a fresh one, the ones not in the form are deleted.
    let mut list = toml_edit::ArrayOfTables::new();
    for sf in form {
        let mut t = match &sf.orig_name {
            Some(o) => old
                .iter()
                .find(|t| name_of(t) == Some(o.as_str()))
                .cloned()
                .with_context(|| format!("station {o:?} is no longer in the file; reload the page"))?,
            None => {
                let mut t = Table::new();
                t.decor_mut().set_prefix("\n");
                t
            }
        };
        let t = &mut t;
        set(t, "name", Some(sf.name.as_str().into()), false);
        set(t, "enabled", Some(sf.enabled.into()), sf.enabled);
        set(t, "listen_cmd_port", Some(i64::from(sf.listen_cmd_port).into()), false);
        set(t, "listen_kiss_port", sf.listen_kiss_port.map(|p| i64::from(p).into()), false);
        set(t, "tx_modem", sf.tx_modem.as_deref().filter(|s| !s.is_empty()).map(Into::into), false);
        set(t, "relisten_guard_secs", sf.relisten_guard_secs.map(Into::into), false);
        if let Some(r) = &sf.rig {
            edit_rig(t, r)?;
        }
        edit_modems(t, sf, &indents)?;
        list.push(t.clone());
    }
    if let Some(v) = version {
        edit_version(&mut doc, v)?;
    }
    doc.insert("station", Item::ArrayOfTables(list));
    renumber(doc.as_table_mut(), &mut 1);
    let mut out = doc.to_string();
    // toml_edit writes \n; keep a Windows file's \r\n.
    if text.contains("\r\n") {
        out = out.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let cfg: Config = toml::from_str(&out).context("the new settings don't parse")?;
    cfg.validate()?;
    Ok(out)
}

fn name_of(t: &Table) -> Option<&str> {
    t.get("name").and_then(Item::as_str)
}

/// The station's `[[station.modem]]` list in the form's order: existing modems keep their
/// table (comments, fix-ups and unknown keys), new ones get a fresh one, missing ones go.
/// The text before a table header or key on its own line: its indentation.
fn indent(prefix: Option<&toml_edit::RawString>) -> String {
    let p = prefix.and_then(|r| r.as_str()).unwrap_or("");
    p.rsplit('\n').next().unwrap_or("").to_string()
}

/// How a station's `[[station.modem]]` headers and their keys are indented.
fn modem_indents(st: &Table) -> Option<(String, String)> {
    let first = st.get("modem")?.as_array_of_tables()?.iter().next()?;
    let key = first.get_key_value("name").map(|(k, _)| indent(k.leaf_decor().prefix())).unwrap_or_default();
    Some((indent(first.decor().prefix()), key))
}

fn edit_modems(st: &mut Table, sf: &StationForm, fallback: &(String, String)) -> Result<()> {
    let old: Vec<Table> = match st.get("modem").and_then(Item::as_array_of_tables) {
        Some(a) => a.iter().cloned().collect(),
        None => Vec::new(),
    };
    // A new modem is indented like the ones already there (or another station's).
    let (head_indent, key_indent) = modem_indents(st).unwrap_or_else(|| fallback.clone());
    let mut list = toml_edit::ArrayOfTables::new();
    for mf in &sf.modems {
        let is_new = mf.orig_name.is_none();
        let mut t = match &mf.orig_name {
            Some(o) => old
                .iter()
                .find(|t| name_of(t) == Some(o.as_str()))
                .cloned()
                .with_context(|| format!("modem {o:?} of {} is no longer in the file; reload the page", sf.name))?,
            None => Table::new(),
        };
        // Keys added to an existing modem are indented like its other keys.
        let had: Vec<String> = t.iter().map(|(k, _)| k.to_string()).collect();
        let own_indent = t
            .get_key_value("name")
            .map(|(k, _)| indent(k.leaf_decor().prefix()))
            .unwrap_or_else(|| key_indent.clone());
        set(&mut t, "name", Some(mf.name.as_str().into()), false);
        set(&mut t, "type", Some(type_name(mf.kind).into()), mf.kind == ModemType::Auto);
        set(&mut t, "enabled", Some(mf.enabled.into()), mf.enabled);
        set(&mut t, "listen", Some(mf.listen.into()), mf.listen);
        set(&mut t, "host", Some(mf.host.as_str().into()), mf.host == "127.0.0.1");
        set(&mut t, "cmd_port", Some(i64::from(mf.cmd_port).into()), false);
        set(&mut t, "data_port", mf.data_port.map(|p| i64::from(p).into()), false);
        set(&mut t, "kiss_port", mf.kiss_port.map(|p| i64::from(p).into()), false);
        let program = mf.program.as_deref().map(str::trim).filter(|s| !s.is_empty());
        set(&mut t, "program", program.map(Into::into), false);
        set(&mut t, "args", Some(mf.args.as_str().into()), mf.args.is_empty());
        set(&mut t, "start_with_mux", Some(mf.start_with_mux.into()), !mf.start_with_mux);
        set(&mut t, "clear_sound_devices", Some(mf.clear_sound_devices.into()), !mf.clear_sound_devices);
        set(&mut t, "burst_call", Some(mf.burst_call.into()), !mf.burst_call);
        // Only ARDOP has it: another type picked on the page drops it.
        let host_port = mf.host_port.filter(|_| mf.kind == ModemType::Ardop);
        set(&mut t, "host_port", host_port.map(|p| i64::from(p).into()), false);
        let settings_file = mf.settings_file.as_deref().map(str::trim).filter(|s| !s.is_empty());
        set(&mut t, "settings_file", settings_file.map(Into::into), false);
        let band = mf.band.map(|b| if b == Band::Fm { "fm" } else { "hf" });
        set(&mut t, "band", band.map(Into::into), false);
        if is_new {
            t.decor_mut().set_prefix(format!("\n{head_indent}"));
            let keys: Vec<String> = t.iter().map(|(k, _)| k.to_string()).collect();
            for k in keys {
                if let Some(mut km) = t.key_mut(&k) {
                    km.leaf_decor_mut().set_prefix(key_indent.clone());
                }
            }
        } else {
            let added: Vec<String> = t.iter().map(|(k, _)| k.to_string()).filter(|k| !had.contains(k)).collect();
            for k in added {
                if let Some(mut km) = t.key_mut(&k) {
                    km.leaf_decor_mut().set_prefix(own_indent.clone());
                }
            }
        }
        list.push(t);
    }
    st.insert("modem", Item::ArrayOfTables(list));
    Ok(())
}

fn type_name(k: ModemType) -> &'static str {
    match k {
        ModemType::Auto => "auto",
        ModemType::Vara => "vara",
        ModemType::Mercury => "mercury",
        ModemType::Data2g => "data2g",
        ModemType::GenericVara => "generic-vara",
        ModemType::Ardop => "ardop",
    }
}

/// Set `key` to `v`, keeping the comment after an existing value. `v = None` removes the key.
/// A key that isn't in the file and would get its default value (`is_default`) isn't added.
fn set(t: &mut Table, key: &str, v: Option<Value>, is_default: bool) {
    match (t.get_mut(key), v) {
        (Some(item), Some(new)) => match item.as_value_mut() {
            Some(old) if same(old, &new) => {}
            Some(old) => {
                let decor = old.decor().clone();
                *old = new;
                *old.decor_mut() = decor;
            }
            None => *item = Item::Value(new),
        },
        (Some(_), None) => {
            t.remove(key);
        }
        (None, Some(new)) if !is_default => {
            t.insert(key, Item::Value(new));
        }
        _ => {}
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x.value() == y.value(),
        (Value::Integer(x), Value::Integer(y)) => x.value() == y.value(),
        (Value::Float(x), Value::Float(y)) => x.value() == y.value(),
        // Seconds may be written without a decimal point.
        (Value::Integer(x), Value::Float(y)) => *x.value() as f64 == *y.value(),
        (Value::Boolean(x), Value::Boolean(y)) => x.value() == y.value(),
        _ => false,
    }
}

/// toml_edit writes tables in the order of their position in the original file; number them
/// again in the order they now have, so reordered or new modems are written where they belong.
fn renumber(t: &mut Table, next: &mut usize) {
    for (_, item) in t.iter_mut() {
        match item {
            Item::Table(sub) => {
                sub.set_position(*next);
                *next += 1;
                renumber(sub, next);
            }
            Item::ArrayOfTables(a) => {
                for sub in a.iter_mut() {
                    sub.set_position(*next);
                    *next += 1;
                    renumber(sub, next);
                }
            }
            _ => {}
        }
    }
}

/// `listen` ("127.0.0.1:8088") with another port; the host is kept.
pub fn with_port(listen: &str, port: u16) -> String {
    let host = listen.rsplit_once(':').map(|(h, _)| h).unwrap_or("127.0.0.1");
    format!("{host}:{port}")
}

/// The status page can't take a port a station or modem uses.
pub fn check_web_port(path: &Path, port: u16) -> Result<()> {
    if port == 0 {
        bail!("pick a port from 1 to 65535");
    }
    let cfg = Config::load(path)?;
    for st in cfg.all_stations() {
        let mut used = vec![(st.listen_cmd_port, "VarAC command"), (st.listen_data_port(), "VarAC data")];
        used.extend(st.listen_kiss_port.map(|k| (k, "VarAC KISS")));
        for (m, _) in &st.modems {
            used.push((m.cmd_port, "modem command"));
            used.push((m.data_port(), "modem data"));
            used.extend(m.kiss_port.map(|k| (k, "modem KISS")));
            used.extend(m.host_port.into_iter().flat_map(|p| [(p, "Winlink Express command"), (p + 1, "Winlink Express data")]));
        }
        if let Some((_, what)) = used.iter().find(|(p, _)| *p == port) {
            bail!("port {port} is {} {what} port", st.name);
        }
    }
    Ok(())
}

/// Save `[web] listen` (creating `[web]` if needed). A comment after it that names the old
/// address is updated too. Returns the backup's name.
pub fn set_web_listen(path: &Path, listen: &str) -> Result<Option<String>> {
    edit_web(path, |web| {
        let old = web.get("listen").and_then(Item::as_str).map(str::to_string);
        set(web, "listen", Some(listen.into()), false);
        if let (Some(old), Some(v)) = (old, web.get_mut("listen").and_then(Item::as_value_mut)) {
            let suffix = v.decor().suffix().and_then(|s| s.as_str()).map(str::to_string);
            if let Some(s) = suffix.filter(|s| s.contains(&old)) {
                v.decor_mut().set_suffix(s.replace(&old, listen));
            }
        }
    })
}

/// Save `[web] theme`, the pages' colour scheme. Returns the backup's name (None: unchanged).
pub fn set_web_theme(path: &Path, theme: &str) -> Result<Option<String>> {
    if !crate::config::THEMES.contains(&theme) {
        bail!("no colour scheme {theme:?}: use one of {}", crate::config::THEMES.join(", "));
    }
    edit_web(path, |web| set(web, "theme", Some(theme.into()), false))
}

/// Save which networks paired devices may connect over. Returns the backup's name (None: unchanged).
pub fn set_web_networks(path: &Path, local_network: bool, tailscale: bool) -> Result<Option<String>> {
    edit_web(path, |web| {
        set(web, "local_network", Some(local_network.into()), local_network);
        set(web, "tailscale", Some(tailscale.into()), false);
    })
}

/// Save `[updates] check`. Returns the backup's name (None: unchanged).
pub fn set_updates_check(path: &Path, on: bool) -> Result<Option<String>> {
    edit_table(path, "updates", |t| set(t, "check", Some(on.into()), false))
}

fn edit_web(path: &Path, f: impl FnOnce(&mut Table)) -> Result<Option<String>> {
    edit_table(path, "web", f)
}

/// Change the table `name` (made if missing) with `f`, check the file still loads, and write it after a
/// backup. Returns the backup's name, or None if nothing changed.
fn edit_table(path: &Path, name: &str, f: impl FnOnce(&mut Table)) -> Result<Option<String>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut doc: DocumentMut = text.parse().context("the config file is not valid TOML")?;
    if doc.get(name).is_none() {
        let mut t = Table::new();
        t.decor_mut().set_prefix("\n");
        doc.insert(name, Item::Table(t));
    }
    f(doc[name].as_table_mut().with_context(|| format!("[{name}] is not a table"))?);
    let mut out = doc.to_string();
    if text.contains("\r\n") {
        out = out.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let cfg: Config = toml::from_str(&out).context("the new settings don't parse")?;
    cfg.validate()?;
    if out == text {
        return Ok(None);
    }
    let backup = backup_path(path, SystemTime::now());
    std::fs::copy(path, &backup).with_context(|| format!("cannot write the backup {}", backup.display()))?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, &out).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(Some(backup.display().to_string()))
}

/// Write the form to the file, after a dated copy of the old one (`mux.multi.toml` ->
/// `mux.multi.20261210-051500.toml.bak`). The new file goes to a temporary file first.
pub fn save(path: &Path, form: &[StationForm], version: Option<&VersionConfig>) -> Result<Saved> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let out = edit_with(&text, form, version)?;
    if out == text {
        return Ok(Saved { backup: None, changed: false });
    }
    let backup = backup_path(path, SystemTime::now());
    std::fs::copy(path, &backup).with_context(|| format!("cannot write the backup {}", backup.display()))?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, &out).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(Saved { backup: Some(backup.display().to_string()), changed: true })
}

/// "20261210-051500" (UTC), for backup names.
pub fn stamp(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (secs / 86400, secs % 86400);
    let (y, m, d) = civil(days as i64);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

fn backup_path(path: &Path, now: SystemTime) -> PathBuf {
    let stamp = stamp(now);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "mux".into());
    path.with_file_name(format!("{stem}.{stamp}.toml.bak"))
}

/// Days since 1970-01-01 to (year, month, day), UTC (H. Hinnant's algorithm).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[derive(Debug, Deserialize)]
pub struct TestReq {
    pub host: String,
    pub cmd_port: u16,
    pub data_port: Option<u16>,
    pub kiss_port: Option<u16>,
}

#[derive(Debug, Serialize, Default)]
pub struct TestResult {
    pub ok: bool,
    /// One line per port: "command 127.0.0.1:18300: open" and so on.
    pub ports: Vec<String>,
    /// The modem's answer to VERSION.
    pub reply: Vec<String>,
    pub note: Option<String>,
}

/// Open the modem's ports, send `VERSION` on the command port and collect what comes back for
/// up to 2 s. Only for a modem the mux isn't connected to: VARA takes one client per port.
pub async fn test(req: &TestReq) -> TestResult {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    let connect = |port: u16| {
        let addr = format!("{}:{port}", req.host);
        async move { tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(&addr)).await }
    };
    let mut r = TestResult::default();
    let cmd = match connect(req.cmd_port).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            r.ports.push(format!("command {}:{}: {e}", req.host, req.cmd_port));
            r.note = Some("Nothing answers on the command port. Is the modem running, with this port set?".into());
            return r;
        }
        Err(_) => {
            r.ports.push(format!("command {}:{}: no answer in 3 s", req.host, req.cmd_port));
            return r;
        }
    };
    r.ports.push(format!("command {}:{}: open", req.host, req.cmd_port));
    let others = [("data", Some(req.data_port.unwrap_or(req.cmd_port + 1))), ("KISS", req.kiss_port)];
    let mut held = Vec::new();
    let mut all_open = true;
    for (what, port) in others {
        let Some(p) = port else { continue };
        match connect(p).await {
            Ok(Ok(s)) => {
                r.ports.push(format!("{what} {}:{p}: open", req.host));
                held.push(s);
            }
            Ok(Err(e)) => {
                all_open = false;
                r.ports.push(format!("{what} {}:{p}: {e}", req.host));
            }
            Err(_) => {
                all_open = false;
                r.ports.push(format!("{what} {}:{p}: no answer in 3 s", req.host));
            }
        }
    }
    let (mut rd, mut wr) = cmd.into_split();
    if let Err(e) = wr.write_all(b"VERSION\r").await {
        r.note = Some(format!("could not send VERSION: {e}"));
        return r;
    }
    let mut got = Vec::new();
    let mut buf = [0u8; 1024];
    let until = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Ok(n)) = tokio::time::timeout_at(until, rd.read(&mut buf)).await {
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
        if got.windows(7).any(|w| w.eq_ignore_ascii_case(b"version")) && got.ends_with(b"\r") {
            break;
        }
    }
    r.reply = String::from_utf8_lossy(&got)
        .split(['\r', '\n'])
        .map(|l| l.trim_matches('\0').trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    r.ok = all_open && !r.reply.is_empty();
    // ARDOP_Win closes when its host connection does: this test's too.
    if r.reply.iter().any(|l| l.to_ascii_uppercase().starts_with("VERSION ARDOP_WIN")) {
        r.note = Some("ARDOP_Win closes when a program that connected to it disconnects, so it closes now, after this test. Start it again (with \"Start with the mux\", the mux does).".into());
    }
    if r.reply.is_empty() {
        r.note = Some("The command port is open but nothing answered VERSION in 2 s.".into());
    }
    drop(held);
    r
}

/// Windows file picker for a modem's program, shown on the PC running the mux. Returns the
/// chosen path, or None if cancelled.
pub async fn browse(start: Option<String>) -> Result<Option<String>> {
    #[cfg(windows)]
    {
        const PS: &str = r#"
Add-Type -AssemblyName System.Windows.Forms
$owner = New-Object System.Windows.Forms.Form -Property @{ TopMost = $true; ShowInTaskbar = $false }
$d = New-Object System.Windows.Forms.OpenFileDialog
$d.Title = 'Modem program'
$d.Filter = 'Programs (*.exe)|*.exe|All files (*.*)|*.*'
$s = $env:MUX_BROWSE_START
if ($s) {
  if (Test-Path -LiteralPath $s -PathType Leaf) { $d.InitialDirectory = Split-Path -LiteralPath $s; $d.FileName = Split-Path -Leaf $s }
  elseif (Test-Path -LiteralPath $s -PathType Container) { $d.InitialDirectory = $s }
}
if ($d.ShowDialog($owner) -eq 'OK') { [Console]::Out.Write($d.FileName) }
"#;
        let out = tokio::task::spawn_blocking(move || {
            use std::os::windows::process::CommandExt;
            let mut cmd = std::process::Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", PS]);
            cmd.env("MUX_BROWSE_START", start.unwrap_or_default());
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            cmd.output()
        })
        .await
        .context("file picker task failed")?
        .context("cannot start PowerShell for the file picker")?;
        if !out.status.success() {
            bail!("file picker failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok((!p.is_empty()).then_some(p))
    }
    #[cfg(not(windows))]
    {
        let _ = start;
        bail!("Browse works on Windows only; type the path")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MULTI: &str = include_str!("../tests/fixtures/multi-vara-mercury.toml");

    fn form(text: &str) -> Vec<StationForm> {
        let dir = std::env::temp_dir().join(format!("mux-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = dir.join(format!("t{n}.toml"));
        std::fs::write(&p, text).unwrap();
        let f = read(&p).unwrap();
        std::fs::remove_file(&p).ok();
        assert!(f.editable);
        f.stations
    }

    #[test]
    fn unchanged_form_writes_the_same_file() {
        let f = form(MULTI);
        assert_eq!(edit(MULTI, &f).unwrap(), MULTI);
        let crlf = MULTI.replace("\r\n", "\n").replace('\n', "\r\n");
        let lf = MULTI.replace("\r\n", "\n");
        assert_eq!(edit(&crlf, &f).unwrap(), crlf);
        assert_eq!(edit(&lf, &f).unwrap(), lf);
    }

    #[test]
    fn change_keeps_comments() {
        let mut f = form(MULTI);
        f[0].modems[1].cmd_port = 18700;
        f[0].relisten_guard_secs = Some(4.5);
        let out = edit(MULTI, &f).unwrap();
        assert!(out.contains("cmd_port = 18700          # MercuryHF INI: arq_tcp_base_port (data 18501)"), "{out}");
        assert!(out.contains("relisten_guard_secs = 4.5   # after a session"));
        assert!(out.contains("# modem-mux MULTI-MODEM bench configuration"));
        assert_eq!(out.lines().count(), MULTI.lines().count());
    }

    #[test]
    fn added_key_indented_like_its_modem() {
        let mut f = form(MULTI);
        f[0].modems[1].args = "--test".into();
        f[0].modems[1].start_with_mux = !f[0].modems[1].start_with_mux;
        let out = edit(MULTI, &f).unwrap().replace("\r\n", "\n");
        assert!(out.contains("\n  args = \"--test\"\n"), "{out}");
        assert!(out.contains("\n  start_with_mux = "), "{out}");
    }

    #[test]
    fn settings_file_saved_and_taken_out_when_empty() {
        let mut f = form(MULTI);
        assert!(f.iter().flat_map(|s| &s.modems).all(|m| m.settings_file.is_none()));
        f[0].modems[1].settings_file = Some(r"%APPDATA%\aether-hf\radios\2\station.toml".into());
        let out = edit(MULTI, &f).unwrap().replace("\r\n", "\n");
        assert!(out.contains("\n  settings_file = '%APPDATA%\\aether-hf\\radios\\2\\station.toml'\n") || out.contains("settings_file = \"%APPDATA%"), "{out}");
        let mut f = form(&out);
        assert_eq!(f[0].modems[1].settings_file.as_deref(), Some(r"%APPDATA%\aether-hf\radios\2\station.toml"));
        f[0].modems[1].settings_file = Some("  ".into());
        let back = edit(&out, &f).unwrap();
        assert!(!back.contains("settings_file"), "{back}");
    }

    #[test]
    fn clear_sound_devices_written_only_when_on() {
        let mut f = form(MULTI);
        assert!(f.iter().flat_map(|s| &s.modems).all(|m| !m.clear_sound_devices), "off by default");
        f[0].modems[1].clear_sound_devices = true;
        let out = edit(MULTI, &f).unwrap().replace("\r\n", "\n");
        assert!(out.contains("\n  clear_sound_devices = true\n"), "{out}");
        let mut f = form(&out);
        assert!(f[0].modems[1].clear_sound_devices);
        f[0].modems[1].clear_sound_devices = false;
        let back = edit(&out, &f).unwrap().replace("\r\n", "\n");
        assert!(back.contains("\n  clear_sound_devices = false\n"), "a key in the file is kept, set off: {back}");
    }

    #[test]
    fn host_port_written_for_ardop_only() {
        let mut f = form(MULTI);
        assert!(!edit(MULTI, &f).unwrap().contains("host_port"), "off by default");
        f[0].modems[1].host_port = Some(8200);
        assert!(!edit(MULTI, &f).unwrap().contains("host_port"), "not an ARDOP modem");
        f[0].modems[1].kind = ModemType::Ardop;
        let out = edit(MULTI, &f).unwrap().replace("\r\n", "\n");
        assert!(out.contains("\n  host_port = 8200\n"), "{out}");
        assert_eq!(form(&out)[0].modems[1].host_port, Some(8200));
    }

    #[test]
    fn burst_call_written_only_when_on() {
        let mut f = form(MULTI);
        assert!(f.iter().flat_map(|s| &s.modems).all(|m| !m.burst_call), "off by default");
        assert!(!edit(MULTI, &f).unwrap().contains("burst_call"));
        f[0].modems[1].burst_call = true;
        let out = edit(MULTI, &f).unwrap().replace("\r\n", "\n");
        assert!(out.contains("\n  burst_call = true\n"), "{out}");
        assert!(form(&out)[0].modems[1].burst_call);
    }

    #[test]
    fn add_remove_reorder_modems() {
        let mut f = form(MULTI);
        // N0CALL: Mercury first, VARA removed... and a Data2G added.
        let mercury = f[0].modems.remove(1);
        f[0].modems.insert(0, mercury);
        f[0].modems.push(ModemForm {
            orig_name: None,
            name: "Data2G".into(),
            kind: ModemType::Data2g,
            enabled: false,
            listen: true,
            host: "127.0.0.1".into(),
            cmd_port: 18800,
            data_port: None,
            kiss_port: Some(18104),
            program: Some(r"C:\Data2G\data2g-gui.exe".into()),
            args: String::new(),
            start_with_mux: false,
            clear_sound_devices: false,
            burst_call: false,
            host_port: None,
            settings_file: None,
            band: None,
            fixups: None,
            own_fixups: false,
        });
        f[1].modems.remove(1); // N1CALL: Mercury gone
        let out = edit(MULTI, &f).unwrap();
        let cfg: Config = toml::from_str(&out).unwrap();
        let names: Vec<&str> = cfg.stations[0].modems.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Mercury", "VARA", "Data2G"]);
        assert!(!cfg.stations[0].modems[2].enabled);
        assert_eq!(cfg.stations[0].modems[2].program.as_deref(), Some(r"C:\Data2G\data2g-gui.exe"));
        assert_eq!(cfg.stations[1].modems.len(), 1);
        // Mercury's comment moved with it, ahead of N0CALL's VARA, and N1CALL still follows.
        let merc = out.find("cmd_port = 18500          # MercuryHF INI").unwrap();
        let vara = out.find("cmd_port = 18300").unwrap();
        let n1 = out.find("name = \"N1CALL\"").unwrap();
        let d2g = out.find("name = \"Data2G\"").unwrap();
        assert!(merc < vara && vara < d2g && d2g < n1, "{out}");
        assert!(!out.contains("18600"));
        // The new modem is indented like the others, after a blank line.
        assert!(out.replace("\r\n", "\n").contains("\n\n  [[station.modem]]\n  name = \"Data2G\"\n  type = \"data2g\"\n  enabled = false\n"), "{out}");
    }

    #[test]
    fn bad_settings_refused() {
        let mut f = form(MULTI);
        f[0].modems[1].cmd_port = 18400; // N1CALL's VARA
        assert!(edit(MULTI, &f).unwrap_err().to_string().contains("used twice"));
        let mut f = form(MULTI);
        f[0].tx_modem = Some("Nope".into());
        assert!(edit(MULTI, &f).is_err());
        assert!(edit(MULTI, &[]).unwrap_err().to_string().contains("at least one station"));
        let mut f = form(MULTI);
        f[1].name = "n0call".into();
        assert!(edit(MULTI, &f).unwrap_err().to_string().contains("two stations"));
        let mut f = form(MULTI);
        f.iter_mut().for_each(|s| s.enabled = false);
        assert!(edit(MULTI, &f).unwrap_err().to_string().contains("no station is enabled"));
    }

    #[test]
    fn web_port_saved_with_its_comment() {
        let dir = std::env::temp_dir().join(format!("mux-web-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("w.toml");
        std::fs::write(&p, MULTI).unwrap();
        assert_eq!(with_port("127.0.0.1:8088", 9090), "127.0.0.1:9090");
        assert!(check_web_port(&p, 8300).unwrap_err().to_string().contains("N0CALL VarAC command"));
        assert!(check_web_port(&p, 18501).unwrap_err().to_string().contains("modem data"));
        check_web_port(&p, 9090).unwrap();
        let backup = set_web_listen(&p, "127.0.0.1:9090").unwrap().unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("listen = \"127.0.0.1:9090\"   # status page: http://127.0.0.1:9090\r\n"), "{out}");
        assert_eq!(out.lines().count(), MULTI.lines().count());
        assert!(std::path::Path::new(&backup).is_file());
        // The colour scheme: saved, and an unknown one refused.
        assert!(set_web_theme(&p, "night").unwrap().is_some());
        assert_eq!(Config::load(&p).unwrap().web.theme, "night");
        assert!(set_web_theme(&p, "night").unwrap().is_none());
        assert!(set_web_theme(&p, "purple").is_err());
        // An unknown one in the file (an old scheme) loads, as "system".
        std::fs::write(&p, std::fs::read_to_string(&p).unwrap().replace("theme = \"night\"", "theme = \"vikings\"")).unwrap();
        assert_eq!(Config::load(&p).unwrap().web.theme(), "system");
        // No [web] table: one is added.
        std::fs::write(&p, "[[station]]\nname='S'\nlisten_cmd_port=8300\n[[station.modem]]\nname='V'\ncmd_port=18300\n").unwrap();
        set_web_listen(&p, "127.0.0.1:9091").unwrap();
        assert_eq!(Config::load(&p).unwrap().web.listen, "127.0.0.1:9091");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn add_delete_disable_stations() {
        let mut f = form(MULTI);
        // Disable N1CALL, delete N0CALL, add N2CALL with one modem after N1CALL.
        f[1].enabled = false;
        let mut new = f[1].clone();
        new.orig_name = None;
        new.name = "N2CALL".into();
        new.enabled = true;
        new.listen_cmd_port = 8500;
        new.listen_kiss_port = Some(8102);
        new.tx_modem = None;
        new.relisten_guard_secs = None;
        new.modems.truncate(1);
        new.modems[0].orig_name = None;
        new.modems[0].cmd_port = 18700;
        new.modems[0].kiss_port = Some(18104);
        new.modems[0].program = None;
        new.modems[0].start_with_mux = false;
        f.push(new);
        f.remove(0);
        let out = edit(MULTI, &f).unwrap();
        let cfg: Config = toml::from_str(&out).unwrap();
        let names: Vec<(&str, bool)> = cfg.stations.iter().map(|s| (s.name.as_str(), s.enabled)).collect();
        assert_eq!(names, [("N1CALL", false), ("N2CALL", true)]);
        assert_eq!(cfg.all_stations().len(), 1, "the disabled one isn't run");
        assert!(!out.contains("name = \"N0CALL\"") && !out.contains("cmd_port = 18300"), "{out}");
        // N1CALL keeps its comments; the new station starts after a blank line, its modem
        // indented like the others.
        let lf = out.replace("\r\n", "\n");
        assert!(lf.contains("cmd_port = 18400          # C:\\VARA-4.9.2-Instance2"), "{out}");
        assert!(lf.contains("before listening again\nenabled = false\n\n  [[station.modem]]"), "{out}");
        assert!(lf.contains("\n\n[[station]]\nname = \"N2CALL\"\nlisten_cmd_port = 8500\nlisten_kiss_port = 8102\n"), "{out}");
        assert!(lf.contains("\n  [[station.modem]]\n  name = \"VARA\"\n  type = \"vara\"\n  cmd_port = 18700\n  kiss_port = 18104\n"), "{out}");
        // Enabling it again removes the key.
        let mut g = form(&out);
        g[0].enabled = true;
        let back = edit(&out, &g).unwrap();
        assert!(!back.contains("enabled = false"), "{back}");
    }

    #[test]
    fn rename_station_and_modem() {
        let mut f = form(MULTI);
        f[1].name = "N2CALL".into();
        f[1].modems[0].name = "VARA HF".into();
        f[1].tx_modem = Some("VARA HF".into());
        let out = edit(MULTI, &f).unwrap();
        assert!(out.contains("name = \"N2CALL\"") && out.contains("tx_modem = \"VARA HF\""));
        assert!(out.contains("cmd_port = 18400          # C:\\VARA-4.9.2-Instance2"));
    }

    #[test]
    fn backup_name() {
        let t = UNIX_EPOCH + Duration::from_secs(1_796_880_912); // 2026-12-10 05:35:12 UTC
        let p = backup_path(Path::new("dir/mux.multi.toml"), t);
        assert_eq!(p, Path::new("dir/mux.multi.20261210-053512.toml.bak"));
    }

    #[test]
    fn version_answer_is_saved_before_the_stations() {
        let f = form(MULTI);
        let pick = |answer, hf: Option<&str>| VersionConfig { answer, vara_hf: hf.map(Into::into), vara_fm: None };
        // Not chosen: the file stays as it is.
        assert_eq!(edit_with(MULTI, &f, Some(&pick(None, None))).unwrap(), MULTI);
        // The page can't save "VARA compatible" without a version (the file has Mercury).
        let compat = Some(VersionAnswer::VaraCompatible);
        assert!(edit_with(MULTI, &f, Some(&pick(compat, None))).unwrap_err().to_string().contains("pick the VARA HF version"));
        assert!(edit_with(MULTI, &f, Some(&pick(compat, Some("1.0.0")))).is_err());

        let out = edit_with(MULTI, &f, Some(&pick(compat, Some("4.9.3")))).unwrap();
        let lf = out.replace("\r\n", "\n");
        let table = "\n[version]\nanswer = \"vara-compatible\"\nvara_hf = \"4.9.3\"\n";
        assert!(lf.contains(table), "{lf}");
        assert!(lf.find("[version]") < lf.find("[[station]]"));
        assert_eq!(lf.replacen(table, "", 1), MULTI.replace("\r\n", "\n"), "nothing else changes");
        // Again: no change. To the modems' own: the picked version goes.
        assert_eq!(edit_with(&out, &f, Some(&pick(compat, Some("4.9.3")))).unwrap(), out);
        let own = edit_with(&out, &f, Some(&pick(Some(VersionAnswer::Modem), None))).unwrap();
        assert!(own.contains("answer = \"modem\"") && !own.contains("vara_hf"));
        // The wizard's edit leaves it alone.
        assert_eq!(edit(&out, &f).unwrap(), out);
    }

    #[test]
    fn band_is_saved_with_the_modem() {
        let mut f = form(MULTI);
        f[0].modems[1].band = Some(Band::Fm);
        let out = edit(MULTI, &f).unwrap();
        assert!(out.contains("band = \"fm\""));
        assert_eq!(form(&out)[0].modems[1].band, Some(Band::Fm));
    }

    #[test]
    fn new_settings_are_read_and_saved_without_losing_comments() {
        let text = "# top\n[web]\nlisten = \"100.101.1.2:8088\" # mine\n\n[[station]]\nname = \"N0CALL\"\nlisten_cmd_port = 8300\n\n  # the modem\n  [[station.modem]]\n  name = \"VARA\"\n  type = \"vara\"\n  cmd_port = 18300\n";
        let p = std::env::temp_dir().join(format!("mux-newset-{}.toml", std::process::id()));
        std::fs::write(&p, text).unwrap();
        let f = read(&p).unwrap();
        // A file from before the switches: home network on, and Tailscale because `listen` is one.
        assert!(f.web_local_network && f.web_tailscale && f.updates_check);
        assert!(!Config::load(&p).unwrap().web.listen.is_empty());
        // Saving the form unchanged changes nothing.
        assert_eq!(edit(text, &f.stations).unwrap(), text);
        let mut st = f.stations.clone();
        st[0].rig = Some(RigCfg { kind: RigType::Flrig, ..Default::default() });
        let out = edit(text, &st).unwrap();
        assert!(out.contains("  [station.rig]\n  type = \"flrig\"\n"), "{out}");
        assert!(out.contains("# the modem") && out.contains("# mine"), "{out}");
        std::fs::write(&p, &out).unwrap();
        let rig = Config::load(&p).unwrap().all_stations()[0].rig.clone().unwrap();
        assert_eq!((rig.kind, rig.port()), (RigType::Flrig, 12345));
        // The time between readings is written, kept, and put back to the usual 2 s.
        let mut slow = st.clone();
        slow[0].rig = Some(RigCfg { kind: RigType::Flrig, poll_secs: 5.0, ..Default::default() });
        let text5 = edit(&out, &slow).unwrap();
        assert!(text5.contains("  poll_secs = 5.0\n"), "{text5}");
        std::fs::write(&p, &text5).unwrap();
        assert_eq!(Config::load(&p).unwrap().all_stations()[0].rig.as_ref().unwrap().poll_secs, 5.0);
        assert_eq!(edit(&text5, &slow).unwrap(), text5);
        let whole = text5.replace("poll_secs = 5.0", "poll_secs = 5");
        assert_eq!(edit(&whole, &slow).unwrap(), whole, "a whole number stays as written");
        assert!(edit(&text5, &st).unwrap().contains("  poll_secs = 2.0\n"));
        // An older page that doesn't send it leaves the radio alone.
        st[0].rig = None;
        assert_eq!(edit(&out, &st).unwrap(), out);
        st[0].rig = Some(RigCfg::default());
        std::fs::write(&p, edit(&out, &st).unwrap()).unwrap();
        assert!(Config::load(&p).unwrap().all_stations()[0].rig.is_none());
        let backups = [set_web_networks(&p, false, false).unwrap(), set_updates_check(&p, false).unwrap()];
        let f = read(&p).unwrap();
        assert!(!f.web_local_network && !f.web_tailscale && !f.updates_check);
        assert!(std::fs::read_to_string(&p).unwrap().contains("# the modem"));
        assert!(set_updates_check(&p, false).unwrap().is_none());
        for b in backups.into_iter().flatten() {
            let _ = std::fs::remove_file(b);
        }
        let _ = std::fs::remove_file(&p);
        // Not Tailscale: an ordinary address, and one just outside its range.
        for l in ["127.0.0.1:8088", "100.128.0.1:8088", "0.0.0.0:8088"] {
            assert!(!crate::config::WebConfig { listen: l.into(), ..Default::default() }.tailscale(), "{l}");
        }
        assert!(edit(text, &{ let mut s = f.stations.clone(); s[0].rig = Some(RigCfg { poll_secs: 0.1, ..Default::default() }); s }).is_ok(), "type none writes no table");
        assert!(RigCfg { poll_secs: 0.1, ..Default::default() }.check().is_err());
    }
}
