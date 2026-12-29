//! The modem catalog and the validation list (docs/08).
//!
//! `catalog/modems.json` says which modem programs the mux knows: the name shown, the driver
//! (which picks the fix-ups), the program names and the folders to look in.
//! `catalog/validation.json` says, for each modem and client program, whether it has been
//! tested with the mux. Both are built in; K3JSJ publishes newer copies, which the mux downloads
//! only when the user asks (Check for updates). The user's own changes to the catalog are kept in
//! `modems.local.json` next to the configuration file.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::ModemType;

pub const BUILT_IN_MODEMS: &str = include_str!("../catalog/modems.json");
pub const BUILT_IN_VALIDATION: &str = include_str!("../catalog/validation.json");

/// Where K3JSJ publishes the files.
pub const BASE_URL: &str = "https://downloads.k3jsj.net/modem-multiplexer/";
pub const MODEMS_FILE: &str = "modems.json";
pub const VALIDATION_FILE: &str = "validation.json";

pub const SCHEMA: u32 = 1;
/// A downloaded file far bigger than this is the wrong file.
const MAX_DOWNLOAD: u64 = 1024 * 1024;

pub const STATUSES: &[&str] = &["validated", "issues", "not-working", "untested"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogModem {
    pub id: String,
    pub name: String,
    /// A longer name for the Compatibility table only. `name` is what a new modem, the Type menu
    /// and the TX buttons get, so it stays short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_name: Option<String>,
    pub driver: ModemType,
    pub exe: Vec<String>,
    #[serde(default)]
    pub search: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Where the modem keeps its own settings, so the configuration page can set its ports and
    /// callsign (`modemsettings.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<crate::modemsettings::Settings>,
    /// One copy of the program serves several callsigns, each with its own settings file
    /// (Data2G with --config, Aether's radios): Scan for modems lets a second callsign add it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    pub updated: String,
    #[serde(default)]
    pub default_search: Vec<String>,
    pub modems: Vec<CatalogModem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Client {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestResult {
    pub modem: String,
    pub client: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modem_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mux_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Validation {
    pub schema: u32,
    pub updated: String,
    pub clients: Vec<Client>,
    #[serde(default)]
    pub results: Vec<TestResult>,
}

/// The user's own changes (`modems.local.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Local {
    #[serde(default = "schema")]
    pub schema: u32,
    #[serde(default)]
    pub modems: Vec<CatalogModem>,
    #[serde(default)]
    pub removed: Vec<String>,
}

fn schema() -> u32 {
    SCHEMA
}

impl Default for Local {
    fn default() -> Self {
        Local { schema: SCHEMA, modems: Vec::new(), removed: Vec::new() }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_date(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10 && b[4] == b'-' && b[7] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// The checks every modem entry gets, published or the user's own.
pub fn check_modem(m: &CatalogModem) -> Result<()> {
    if !valid_id(&m.id) {
        bail!("\"{}\": an id is 1-40 lowercase letters, digits and dashes", m.id);
    }
    if m.name.trim().is_empty() {
        bail!("{}: the name is empty", m.id);
    }
    if m.driver == ModemType::Auto {
        bail!("{}: pick a driver (vara, mercury, data2g, ardop or generic-vara)", m.id);
    }
    if m.exe.is_empty() || m.exe.iter().any(|e| e.trim().is_empty()) {
        bail!("{}: give at least one program name, such as VARA.exe", m.id);
    }
    for e in &m.exe {
        if e.contains(['\\', '/', ':']) {
            bail!("{}: \"{e}\" is a program name, not a path: put the folder in the search paths", m.id);
        }
    }
    if m.search.iter().any(|s| s.trim().is_empty()) {
        bail!("{}: a search path is empty", m.id);
    }
    if let Some(s) = &m.settings {
        crate::modemsettings::check(s).with_context(|| m.id.clone())?;
    }
    Ok(())
}

fn check_unique<'a>(ids: impl Iterator<Item = &'a str>, what: &str) -> Result<()> {
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            bail!("{what} \"{id}\" is listed twice");
        }
    }
    Ok(())
}

pub fn parse_catalog(text: &str) -> Result<Catalog> {
    let c: Catalog = serde_json::from_str(text).context("not a modem catalog")?;
    if c.schema != SCHEMA {
        bail!("modem catalog schema {} (this version of the mux reads {SCHEMA})", c.schema);
    }
    if !valid_date(&c.updated) {
        bail!("modem catalog: \"updated\" must be a date like 2026-12-18");
    }
    c.modems.iter().try_for_each(check_modem)?;
    check_unique(c.modems.iter().map(|m| m.id.as_str()), "modem")?;
    Ok(c)
}

pub fn parse_validation(text: &str) -> Result<Validation> {
    let v: Validation = serde_json::from_str(text).context("not a validation list")?;
    if v.schema != SCHEMA {
        bail!("validation list schema {} (this version of the mux reads {SCHEMA})", v.schema);
    }
    if !valid_date(&v.updated) {
        bail!("validation list: \"updated\" must be a date like 2026-12-18");
    }
    for c in &v.clients {
        if !valid_id(&c.id) || c.name.trim().is_empty() {
            bail!("validation list: client \"{}\" needs a valid id and a name", c.id);
        }
    }
    check_unique(v.clients.iter().map(|c| c.id.as_str()), "client")?;
    for r in &v.results {
        if !STATUSES.contains(&r.status.as_str()) {
            bail!("validation list: {}/{}: status \"{}\" isn't one of {}", r.modem, r.client, r.status, STATUSES.join(", "));
        }
        if !v.clients.iter().any(|c| c.id == r.client) {
            bail!("validation list: {}: no client \"{}\"", r.modem, r.client);
        }
    }
    let pairs: Vec<String> = v.results.iter().map(|r| format!("{}/{}", r.modem, r.client)).collect();
    check_unique(pairs.iter().map(String::as_str), "result")?;
    Ok(v)
}

/// Where the user's and the downloaded files go: next to the configuration file.
pub fn side_file(config: &Path, name: &str) -> PathBuf {
    config.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_default().join(name)
}
pub fn local_path(config: &Path) -> PathBuf {
    side_file(config, "modems.local.json")
}
pub fn downloaded_modems_path(config: &Path) -> PathBuf {
    side_file(config, "modems.downloaded.json")
}
pub fn downloaded_validation_path(config: &Path) -> PathBuf {
    side_file(config, "validation.downloaded.json")
}

/// Which copy of a file is in use.
#[derive(Debug, Clone, Serialize)]
pub struct Source {
    /// `built-in` or `downloaded`.
    pub from: &'static str,
    pub updated: String,
    /// Why a downloaded copy next to the configuration file wasn't used, if it wasn't readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// The later of the built-in and downloaded copies (the downloaded one on a tie). A downloaded
/// copy that can't be read is skipped, and why is told.
fn pick<T>(built_in: T, b_updated: &str, downloaded: Option<Result<T>>, d_updated: impl Fn(&T) -> String) -> (T, Source) {
    match downloaded {
        Some(Ok(d)) if d_updated(&d).as_str() >= b_updated => {
            let updated = d_updated(&d);
            (d, Source { from: "downloaded", updated, problem: None })
        }
        Some(Err(e)) => (built_in, Source { from: "built-in", updated: b_updated.to_string(), problem: Some(format!("{e:#}")) }),
        _ => (built_in, Source { from: "built-in", updated: b_updated.to_string(), problem: None }),
    }
}

fn read_opt(p: &Path) -> Option<Result<String>> {
    match std::fs::read_to_string(p) {
        Ok(t) => Some(Ok(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(Err(anyhow::anyhow!("{}: {e}", p.display()))),
    }
}

pub fn published_catalog(config: &Path) -> (Catalog, Source) {
    let b = parse_catalog(BUILT_IN_MODEMS).expect("built-in catalog/modems.json");
    let bu = b.updated.clone();
    let d = read_opt(&downloaded_modems_path(config)).map(|r| r.and_then(|t| parse_catalog(&t)));
    pick(b, &bu, d, |c| c.updated.clone())
}

pub fn validation(config: &Path) -> (Validation, Source) {
    let b = parse_validation(BUILT_IN_VALIDATION).expect("built-in catalog/validation.json");
    let bu = b.updated.clone();
    let d = read_opt(&downloaded_validation_path(config)).map(|r| r.and_then(|t| parse_validation(&t)));
    pick(b, &bu, d, |v| v.updated.clone())
}

pub fn read_local(config: &Path) -> Result<Local> {
    let p = local_path(config);
    match read_opt(&p) {
        None => Ok(Local::default()),
        Some(t) => {
            let l: Local = serde_json::from_str(&t?).with_context(|| format!("{} isn't readable", p.display()))?;
            l.modems.iter().try_for_each(check_modem)?;
            Ok(l)
        }
    }
}

fn write_local(config: &Path, l: &Local) -> Result<()> {
    let p = local_path(config);
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(l)? + "\n").with_context(|| format!("can't write {}", tmp.display()))?;
    std::fs::rename(&tmp, &p).with_context(|| format!("can't write {}", p.display()))?;
    Ok(())
}

/// A modem in the catalog in use, and where it comes from.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    #[serde(flatten)]
    pub modem: CatalogModem,
    /// `published` (as K3JSJ publishes it), `edited` (the user changed a published one) or
    /// `added` (the user's own).
    pub origin: &'static str,
}

/// The catalog in use: the published one with the user's changes. Also the hidden modems, so
/// they can be shown again.
pub fn merge(published: &Catalog, local: &Local) -> (Vec<Entry>, Vec<CatalogModem>) {
    let mut out = Vec::new();
    let mut hidden = Vec::new();
    for m in &published.modems {
        if local.removed.contains(&m.id) {
            hidden.push(m.clone());
        } else if let Some(l) = local.modems.iter().find(|l| l.id == m.id) {
            out.push(Entry { modem: l.clone(), origin: "edited" });
        } else {
            out.push(Entry { modem: m.clone(), origin: "published" });
        }
    }
    for l in &local.modems {
        if !published.modems.iter().any(|m| m.id == l.id) {
            out.push(Entry { modem: l.clone(), origin: "added" });
        }
    }
    (out, hidden)
}

/// Everything the Modems page shows.
#[derive(Debug, Clone, Serialize)]
pub struct State {
    pub modems: Vec<Entry>,
    pub hidden: Vec<CatalogModem>,
    pub default_search: Vec<String>,
    pub catalog: Source,
    pub validation: Validation,
    pub validation_source: Source,
    /// The user's file, if it couldn't be read (it is then left alone, and nothing is saved over it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_problem: Option<String>,
    pub local_file: String,
}

pub fn state(config: &Path) -> State {
    let (published, catalog) = published_catalog(config);
    let (validation, validation_source) = validation(config);
    let (local, local_problem) = match read_local(config) {
        Ok(l) => (l, None),
        Err(e) => (Local::default(), Some(format!("{e:#}"))),
    };
    let (modems, hidden) = merge(&published, &local);
    State {
        modems,
        hidden,
        default_search: published.default_search.clone(),
        catalog,
        validation,
        validation_source,
        local_problem,
        local_file: local_path(config).display().to_string(),
    }
}

/// Save one modem (edited or new) in the user's file.
pub fn save_modem(config: &Path, mut m: CatalogModem) -> Result<()> {
    m.id = m.id.trim().to_string();
    m.name = m.name.trim().to_string();
    m.table_name = m.table_name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
    m.exe = m.exe.iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect();
    m.search = m.search.iter().map(|s| s.trim().trim_matches('"').trim().to_string()).filter(|s| !s.is_empty()).collect();
    m.homepage = m.homepage.map(|h| h.trim().to_string()).filter(|h| !h.is_empty());
    check_modem(&m)?;
    let mut l = read_local(config)?;
    l.removed.retain(|r| r != &m.id);
    match l.modems.iter_mut().find(|x| x.id == m.id) {
        Some(x) => *x = m,
        None => l.modems.push(m),
    }
    write_local(config, &l)
}

/// Remove a modem: the user's own is deleted, a published one is hidden.
pub fn remove_modem(config: &Path, id: &str) -> Result<()> {
    let (published, _) = published_catalog(config);
    let mut l = read_local(config)?;
    let before = l.modems.len();
    l.modems.retain(|m| m.id != id);
    if published.modems.iter().any(|m| m.id == id) {
        if !l.removed.iter().any(|r| r == id) {
            l.removed.push(id.to_string());
        }
    } else if l.modems.len() == before {
        bail!("no modem \"{id}\" in the catalog");
    }
    write_local(config, &l)
}

/// Reset a published modem: drop the user's changes and show it again.
pub fn reset_modem(config: &Path, id: &str) -> Result<()> {
    let (published, _) = published_catalog(config);
    if !published.modems.iter().any(|m| m.id == id) {
        bail!("\"{id}\" is your own modem, not a published one: remove it instead");
    }
    let mut l = read_local(config)?;
    l.modems.retain(|m| m.id != id);
    l.removed.retain(|r| r != id);
    write_local(config, &l)
}

/// `%NAME%` replaced by the environment variable (left as it is if there's none).
pub fn expand(s: &str, var: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => match var(&after[..j]) {
                Some(v) => {
                    out.push_str(v.trim_end_matches('\\'));
                    rest = &after[j + 1..];
                }
                None => {
                    out.push_str(&rest[i..i + j + 2]);
                    rest = &after[j + 1..];
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The folders a search path stands for: the folder itself, or with `\*`, every folder in it.
/// A path with a `%NAME%` that isn't set is left out.
pub fn folders(search: &str, var: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let s = expand(search.trim(), var);
    if s.contains('%') {
        return Vec::new();
    }
    let (base, all) = match s.strip_suffix("\\*").or_else(|| s.strip_suffix("/*")) {
        Some(b) => (b.to_string(), true),
        None => (s.clone(), false),
    };
    // "C:" alone is the current folder on that drive: mean its root.
    let base = if base.len() == 2 && base.ends_with(':') { format!("{base}\\") } else { base };
    let base = PathBuf::from(base);
    if !all {
        return vec![base];
    }
    let Ok(rd) = std::fs::read_dir(&base) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().map(|d| d.path()).filter(|p| p.is_dir()).collect();
    v.sort();
    v
}

/// A modem program found on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub name: String,
    pub driver: ModemType,
    pub path: PathBuf,
}

/// Look for every modem in the catalog. In each folder, a modem's first program name that is
/// there is the one found. The same file is reported once.
pub fn find(modems: &[CatalogModem], default_search: &[String], var: &dyn Fn(&str) -> Option<String>) -> Vec<Hit> {
    let mut seen = HashSet::new();
    let mut hits = Vec::new();
    for m in modems {
        let search = if m.search.is_empty() { default_search } else { &m.search };
        for s in search {
            for dir in folders(s, var) {
                let Some(p) = m.exe.iter().map(|e| dir.join(e)).find(|p| p.is_file()) else { continue };
                if seen.insert(p.display().to_string().to_ascii_lowercase()) {
                    hits.push(Hit { id: m.id.clone(), name: m.name.clone(), driver: m.driver, path: p });
                }
            }
        }
    }
    hits
}

/// Look for every modem in the catalog in use for this configuration.
pub fn find_installed(config: &Path) -> Vec<Hit> {
    let st = state(config);
    let modems: Vec<CatalogModem> = st.modems.into_iter().map(|e| e.modem).collect();
    find(&modems, &st.default_search, &env_var)
}

/// What Check for updates did.
#[derive(Debug, Clone, Serialize)]
pub struct Update {
    pub modems: String,
    pub validation: String,
}

fn download(agent: &ureq::Agent, url: &str) -> Result<String> {
    let mut resp = agent.get(url).call().with_context(|| format!("can't download {url}"))?;
    resp.body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .read_to_string()
        .with_context(|| format!("can't read {url}"))
}

/// Download both files from `base`, check them, and save them next to the configuration file.
/// A file that fails its checks is not saved.
pub fn update(config: &Path, base: &str) -> Result<Update> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            // Windows' own TLS and its certificate store, as a browser on this PC uses.
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .user_agent(format!("modem-multiplexer/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let m = download(&agent, &format!("{base}{MODEMS_FILE}"))?;
    let c = parse_catalog(&m).context("the downloaded modems.json")?;
    let v = download(&agent, &format!("{base}{VALIDATION_FILE}"))?;
    let val = parse_validation(&v).context("the downloaded validation.json")?;
    let (_, before_m) = published_catalog(config);
    let (_, before_v) = validation(config);
    std::fs::write(downloaded_modems_path(config), &m).context("can't save modems.downloaded.json")?;
    std::fs::write(downloaded_validation_path(config), &v).context("can't save validation.downloaded.json")?;
    let say = |what: &str, new: &str, old: &Source| {
        if new > old.updated.as_str() {
            format!("{what}: updated to {new} (was {} {})", old.from, old.updated)
        } else if new == old.updated {
            format!("{what}: up to date ({new})")
        } else {
            format!("{what}: the published copy ({new}) is older than the built-in one ({}), which stays in use", old.updated)
        }
    };
    Ok(Update { modems: say("Modem catalog", &c.updated, &before_m), validation: say("Validation list", &val.updated, &before_v) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mux-catalog-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn modem(id: &str, driver: ModemType, exe: &[&str]) -> CatalogModem {
        CatalogModem { id: id.into(), name: id.to_uppercase(), table_name: None, driver, exe: exe.iter().map(|s| s.to_string()).collect(), search: vec![], homepage: None, settings: None, shared: false }
    }

    #[test]
    fn built_in_files_are_valid() {
        let c = parse_catalog(BUILT_IN_MODEMS).unwrap();
        assert!(c.modems.iter().any(|m| m.id == "vara-hf" && m.driver == ModemType::Vara));
        assert!(!c.default_search.is_empty());
        let v = parse_validation(BUILT_IN_VALIDATION).unwrap();
        let ids: Vec<&str> = v.clients.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["varac", "safecomlink", "winlink-express", "rms-trimode", "bpq32", "qttermtcp"]);
        for r in &v.results {
            assert!(c.modems.iter().any(|m| m.id == r.modem), "result for unknown modem {}", r.modem);
        }
    }

    /// The short name goes to new modems and the Type menu, the long one to the table only.
    /// ardopcf isn't published any more: its driver stays, for one added by hand.
    #[test]
    fn built_in_ardop() {
        let c = parse_catalog(BUILT_IN_MODEMS).unwrap();
        let ardop: Vec<&CatalogModem> = c.modems.iter().filter(|m| m.driver == ModemType::Ardop).collect();
        assert_eq!(ardop.len(), 1);
        assert_eq!((ardop[0].id.as_str(), ardop[0].name.as_str()), ("ardop-win", "ARDOP"));
        assert_eq!(ardop[0].table_name.as_deref(), Some("ARDOP (to include burst mode)"));
        assert!(!c.modems.iter().any(|m| m.id == "ardopcf" || m.exe.iter().any(|e| e.eq_ignore_ascii_case("ardopcf.exe"))));
    }

    /// No result without a record, except those that are the operator's word, with no test details.
    #[test]
    fn built_in_results_need_a_record() {
        let v = parse_validation(BUILT_IN_VALIDATION).unwrap();
        for r in v.results.iter().filter(|r| r.status != "untested") {
            let told = r.status == "validated"
                && match r.client.as_str() {
                    "varac" => r.modem == "vara-fm",
                    "safecomlink" => true,
                    "winlink-express" => r.modem.starts_with("vara-"),
                    "qttermtcp" => matches!(r.modem.as_str(), "vara-hf" | "ardop-win"),
                    _ => false,
                };
            assert!(told || (r.date.is_some() && r.modem_version.is_some() && r.client_version.is_some() && r.mux_version.is_some()), "{}/{}", r.modem, r.client);
        }
    }

    /// Files from before `table_name`: published ones, and the user's own with an edited ARDOP
    /// and an ardopcf (hidden, edited or added by hand).
    #[test]
    fn older_files_still_work() {
        let old = r#"{"schema":1,"updated":"2999-01-01","modems":[
            {"id":"ardop-win","name":"ARDOP (Winlink Express)","driver":"ardop","exe":["ARDOP_Win.exe"],"search":[]}]}"#;
        assert_eq!(parse_catalog(old).unwrap().modems[0].table_name, None);

        let dir = tmp("older");
        let cfg = dir.join("mux.toml");
        let local = r#"{"schema":1,"modems":[
            {"id":"ardop-win","name":"My ARDOP","driver":"ardop","exe":["ARDOP_Win.exe"],"search":["D:\\Radio"]},
            {"id":"ardopcf","name":"ardopcf","driver":"ardop","exe":["ardopcf.exe"],"search":[],"shared":true}],"removed":[]}"#;
        std::fs::write(local_path(&cfg), local).unwrap();
        let st = state(&cfg);
        assert!(st.local_problem.is_none(), "{:?}", st.local_problem);
        let win = st.modems.iter().find(|e| e.modem.id == "ardop-win").unwrap();
        assert_eq!((win.origin, win.modem.name.as_str(), &win.modem.table_name), ("edited", "My ARDOP", &None));
        // An edited ardopcf was "edited"; with no published one it is the user's own, and works.
        let cf = st.modems.iter().find(|e| e.modem.id == "ardopcf").unwrap();
        assert_eq!((cf.origin, cf.modem.driver, cf.modem.shared), ("added", ModemType::Ardop, true));
        remove_modem(&cfg, "ardopcf").unwrap();
        assert!(!state(&cfg).modems.iter().any(|e| e.modem.id == "ardopcf"));

        // Hidden in the user's file, and no longer published: nothing to show, no error.
        std::fs::write(local_path(&cfg), r#"{"schema":1,"removed":["ardopcf"]}"#).unwrap();
        let st = state(&cfg);
        assert!(st.local_problem.is_none() && st.hidden.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn table_name_is_saved() {
        let dir = tmp("table-name");
        let cfg = dir.join("mux.toml");
        let mut m = modem("mine", ModemType::Ardop, &["ardopcf.exe"]);
        m.table_name = Some("  Mine, in full ".into());
        save_modem(&cfg, m.clone()).unwrap();
        assert_eq!(read_local(&cfg).unwrap().modems[0].table_name.as_deref(), Some("Mine, in full"));
        m.table_name = Some(" ".into());
        save_modem(&cfg, m).unwrap();
        assert!(!std::fs::read_to_string(local_path(&cfg)).unwrap().contains("table_name"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_files_are_refused() {
        assert!(parse_catalog("{").is_err());
        assert!(parse_catalog(r#"{"schema":2,"updated":"2026-12-18","modems":[]}"#).is_err());
        assert!(parse_catalog(r#"{"schema":1,"updated":"soon","modems":[]}"#).is_err());
        let dup = r#"{"schema":1,"updated":"2026-12-18","modems":[
            {"id":"a","name":"A","driver":"vara","exe":["a.exe"]},{"id":"a","name":"B","driver":"vara","exe":["b.exe"]}]}"#;
        assert!(parse_catalog(dup).is_err());
        let path_exe = r#"{"schema":1,"updated":"2026-12-18","modems":[{"id":"a","name":"A","driver":"vara","exe":["C:\\a.exe"]}]}"#;
        assert!(parse_catalog(path_exe).is_err());
        let bad_status = r#"{"schema":1,"updated":"2026-12-18","clients":[{"id":"varac","name":"VarAC"}],
            "results":[{"modem":"x","client":"varac","status":"great"}]}"#;
        assert!(parse_validation(bad_status).is_err());
        let bad_client = r#"{"schema":1,"updated":"2026-12-18","clients":[{"id":"varac","name":"VarAC"}],
            "results":[{"modem":"x","client":"nope","status":"validated"}]}"#;
        assert!(parse_validation(bad_client).is_err());
    }

    #[test]
    fn checks_modems() {
        assert!(check_modem(&modem("ok-1", ModemType::GenericVara, &["x.exe"])).is_ok());
        assert!(check_modem(&modem("Bad", ModemType::Vara, &["x.exe"])).is_err());
        assert!(check_modem(&modem("a", ModemType::Auto, &["x.exe"])).is_err());
        assert!(check_modem(&modem("a", ModemType::Vara, &[])).is_err());
    }

    #[test]
    fn merges_local_changes() {
        let published = Catalog {
            schema: 1,
            updated: "2026-12-18".into(),
            default_search: vec![],
            modems: vec![modem("a", ModemType::Vara, &["a.exe"]), modem("b", ModemType::Mercury, &["b.exe"]), modem("c", ModemType::Data2g, &["c.exe"])],
        };
        let mut edited = modem("a", ModemType::Vara, &["a2.exe"]);
        edited.search = vec!["D:\\Radio".into()];
        let local = Local { schema: 1, modems: vec![edited.clone(), modem("mine", ModemType::GenericVara, &["m.exe"])], removed: vec!["b".into()] };
        let (m, hidden) = merge(&published, &local);
        let got: Vec<(&str, &str)> = m.iter().map(|e| (e.modem.id.as_str(), e.origin)).collect();
        assert_eq!(got, [("a", "edited"), ("c", "published"), ("mine", "added")]);
        assert_eq!(m[0].modem, edited);
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].id, "b");
    }

    #[test]
    fn save_remove_reset_round_trip() {
        let dir = tmp("local");
        let cfg = dir.join("mux.toml");
        let mut vara = parse_catalog(BUILT_IN_MODEMS).unwrap().modems.into_iter().find(|m| m.id == "vara-hf").unwrap();
        vara.search = vec!["  \"D:\\Ham\\VARA\"  ".into(), " ".into()];
        save_modem(&cfg, vara).unwrap();
        save_modem(&cfg, modem("my-modem", ModemType::GenericVara, &["mm.exe"])).unwrap();
        assert_eq!(read_local(&cfg).unwrap().schema, SCHEMA);
        let st = state(&cfg);
        let v = st.modems.iter().find(|e| e.modem.id == "vara-hf").unwrap();
        assert_eq!(v.origin, "edited");
        assert_eq!(v.modem.search, ["D:\\Ham\\VARA"]);
        assert!(st.modems.iter().any(|e| e.modem.id == "my-modem" && e.origin == "added"));

        remove_modem(&cfg, "vara-fm").unwrap();
        assert!(state(&cfg).hidden.iter().any(|m| m.id == "vara-fm"));
        reset_modem(&cfg, "vara-fm").unwrap();
        reset_modem(&cfg, "vara-hf").unwrap();
        let st = state(&cfg);
        assert!(st.hidden.is_empty());
        assert_eq!(st.modems.iter().find(|e| e.modem.id == "vara-hf").unwrap().origin, "published");

        remove_modem(&cfg, "my-modem").unwrap();
        assert!(!state(&cfg).modems.iter().any(|e| e.modem.id == "my-modem"));
        assert!(remove_modem(&cfg, "my-modem").is_err());
        assert!(reset_modem(&cfg, "nothing").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn later_copy_wins_and_bad_download_is_skipped() {
        let dir = tmp("pick");
        let cfg = dir.join("mux.toml");
        let built = parse_catalog(BUILT_IN_MODEMS).unwrap();
        // Older download: built-in stays.
        let mut old = built.clone();
        old.updated = "2000-01-01".into();
        old.modems.truncate(1);
        std::fs::write(downloaded_modems_path(&cfg), serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(published_catalog(&cfg).1.from, "built-in");
        // Newer download: used.
        let mut new = built.clone();
        new.updated = "2999-01-01".into();
        new.modems.push(modem("new-one", ModemType::GenericVara, &["n.exe"]));
        std::fs::write(downloaded_modems_path(&cfg), serde_json::to_string(&new).unwrap()).unwrap();
        let (c, s) = published_catalog(&cfg);
        assert_eq!(s.from, "downloaded");
        assert!(c.modems.iter().any(|m| m.id == "new-one"));
        // Broken download: built-in, with the reason.
        std::fs::write(downloaded_modems_path(&cfg), "{ nope").unwrap();
        let (_, s) = published_catalog(&cfg);
        assert_eq!(s.from, "built-in");
        assert!(s.problem.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expands_variables() {
        let var = |n: &str| match n {
            "ProgramFiles" => Some("C:\\Program Files\\".to_string()),
            _ => None,
        };
        assert_eq!(expand("%ProgramFiles%\\VARA", &var), "C:\\Program Files\\VARA");
        assert_eq!(expand("%Nope%\\x", &var), "%Nope%\\x");
        assert_eq!(expand("100%", &var), "100%");
        assert!(folders("%Nope%\\*", &var).is_empty());
    }

    #[test]
    fn finds_programs_first_name_per_folder() {
        let dir = tmp("find");
        let root = dir.join("root");
        for (sub, file) in [("VARA", "VARA.exe"), ("Merc", "mercury.exe"), ("Merc", "mercury-ui.exe"), ("Other", "x.exe")] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
            std::fs::write(root.join(sub).join(file), b"").unwrap();
        }
        let extra = dir.join("Extra");
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(extra.join("mine.exe"), b"").unwrap();
        let var = |n: &str| (n == "ROOT").then(|| root.display().to_string());
        let mut mine = modem("mine", ModemType::GenericVara, &["mine.exe"]);
        mine.search = vec![extra.display().to_string()];
        let modems = vec![
            modem("vara-hf", ModemType::Vara, &["VARA.exe"]),
            modem("mercury", ModemType::Mercury, &["mercury-ui.exe", "mercury.exe"]),
            mine,
        ];
        let hits = find(&modems, &["%ROOT%\\*".to_string()], &var);
        let got: Vec<(&str, String)> =
            hits.iter().map(|h| (h.id.as_str(), h.path.file_name().unwrap().to_string_lossy().to_string())).collect();
        assert_eq!(got, [("vara-hf", "VARA.exe".into()), ("mercury", "mercury-ui.exe".into()), ("mine", "mine.exe".into())]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
