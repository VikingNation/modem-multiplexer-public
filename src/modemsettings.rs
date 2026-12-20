//! Writing a catalog modem's own settings: its ports and callsign, in its settings file.
//!
//! A catalog entry can say where the modem keeps its settings and which keys hold what
//! (`settings` in `catalog/modems.json`, docs/08), so the configuration page can set them to
//! match the mux's configuration, as the setup wizard does for VARA, Mercury and Data2G. Aether,
//! for example:
//!
//! ```json
//! "settings": { "file": "%APPDATA%\\aether-hf\\station.toml", "format": "toml", "values": [
//!   { "key": ["callsign"], "value": "{call}" },
//!   { "key": ["host", "enabled"], "value": true },
//!   { "key": ["host", "bind"], "value": "127.0.0.1:{cmd}" } ] }
//! ```
//!
//! In a value, `{call}`, `{cmd}`, `{data}` and `{kiss}` are the callsign and the modem's ports.
//! A value that is only `{cmd}`, `{data}` or `{kiss}` is written as a number. A value with
//! `"when": "kiss"` is written only if the modem has a KISS port. A file of `{config}` is the one
//! the modem's Arguments name with `--config` (Data2G's settings file for each callsign). The
//! file must be there already (the modem makes it the first time it runs), and a dated copy is
//! kept before it is changed.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::wizard::Change;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Toml,
    Ini,
}

/// A value to write: text (with `{call}`, `{cmd}`, `{data}` and `{kiss}`), a number or true/false.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    /// The key's path: TOML tables then the key (`["host", "bind"]`), or for INI the section
    /// and the key (`["main", "arq_tcp_base_port"]`). A TOML key at the top has one part.
    pub key: Vec<String>,
    pub value: Value,
    /// `kiss`: only when the modem has a KISS port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The settings file. `%NAME%` is an environment variable; a relative path is taken from
    /// the program's folder; `{config}` is the file the modem's Arguments give with `--config`.
    pub file: String,
    pub format: Format,
    pub values: Vec<Setting>,
}

/// What the values are filled in with.
#[derive(Debug, Clone)]
pub struct Ports {
    pub call: String,
    pub cmd: u16,
    pub data: u16,
    pub kiss: Option<u16>,
}

pub fn check(s: &Settings) -> Result<()> {
    if s.file.trim().is_empty() {
        bail!("settings: the file is empty");
    }
    if s.values.is_empty() {
        bail!("settings: no values to write");
    }
    for v in &s.values {
        if v.key.is_empty() || v.key.iter().any(|k| k.trim().is_empty()) {
            bail!("settings: a key is empty");
        }
        if s.format == Format::Ini && v.key.len() != 2 {
            bail!("settings: an INI key is [section, key], not {:?}", v.key);
        }
        if let Some(w) = &v.when {
            if w != "kiss" {
                bail!("settings: \"when\" can only be \"kiss\", not \"{w}\"");
            }
        }
        if let Value::Text(t) = &v.value {
            let mut rest = t.as_str();
            while let Some(i) = rest.find('{') {
                let Some(j) = rest[i..].find('}') else { bail!("settings: \"{t}\" has a {{ with no }}") };
                let name = &rest[i + 1..i + j];
                if !["call", "cmd", "data", "kiss"].contains(&name) {
                    bail!("settings: \"{t}\": {{{name}}} isn't one of {{call}}, {{cmd}}, {{data}}, {{kiss}}");
                }
                rest = &rest[i + j + 1..];
            }
        }
    }
    Ok(())
}

/// The `--config` file in a program's arguments.
pub fn config_arg(args: &str) -> Option<String> {
    let rest = args.split_once("--config")?.1;
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
    if let Some(q) = rest.strip_prefix('"') {
        q.split_once('"').map(|(f, _)| f.to_string())
    } else {
        rest.split_whitespace().next().map(str::to_string)
    }
    .filter(|f| !f.is_empty())
}

/// The settings file for a modem whose program is `program`, started with `args`.
pub fn file_for(s: &Settings, program: &Path, args: &str, var: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf> {
    if s.file.trim() == "{config}" {
        let Some(f) = config_arg(args) else {
            bail!("this modem keeps a settings file for each callsign, named with --config in Arguments, and there is none: the setup wizard makes it")
        };
        return Ok(PathBuf::from(f));
    }
    let f = crate::catalog::expand(s.file.trim(), var);
    if f.contains('%') {
        bail!("{}: an environment variable in it isn't set", s.file);
    }
    let p = PathBuf::from(&f);
    if p.is_absolute() {
        return Ok(p);
    }
    let dir = program.parent().filter(|d| !d.as_os_str().is_empty()).with_context(|| format!("{}: no folder", program.display()))?;
    Ok(dir.join(p))
}

/// The value as it is to be written, or none if it isn't (a KISS setting with no KISS port).
fn fill(v: &Setting, p: &Ports) -> Option<Value> {
    if v.when.as_deref() == Some("kiss") && p.kiss.is_none() {
        return None;
    }
    let Value::Text(t) = &v.value else { return Some(v.value.clone()) };
    if t.contains("{kiss}") && p.kiss.is_none() {
        return None;
    }
    let port = |n: u16| Some(Value::Int(i64::from(n)));
    match t.as_str() {
        "{cmd}" => return port(p.cmd),
        "{data}" => return port(p.data),
        "{kiss}" => return port(p.kiss?),
        _ => {}
    }
    let kiss = p.kiss.map(|k| k.to_string()).unwrap_or_default();
    Some(Value::Text(
        t.replace("{call}", &p.call).replace("{cmd}", &p.cmd.to_string()).replace("{data}", &p.data.to_string()).replace("{kiss}", &kiss),
    ))
}

fn shown(v: &Value) -> String {
    match v {
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Text(t) => t.clone(),
    }
}

/// The settings text with the values set, and what changed. Everything else is kept as it was.
pub fn apply_text(s: &Settings, text: &str, p: &Ports) -> Result<(String, Vec<Change>)> {
    match s.format {
        Format::Ini => {
            let mut out = text.to_string();
            let mut changes = Vec::new();
            for v in &s.values {
                let Some(val) = fill(v, p) else { continue };
                let (t, c) = crate::wizard::ini_set(&out, &v.key[0], &[(v.key[1].as_str(), shown(&val))]);
                out = t;
                changes.extend(c.into_iter().map(|c| Change { key: format!("[{}] {}", v.key[0], c.key), ..c }));
            }
            Ok((out, changes))
        }
        Format::Toml => {
            let mut doc: toml_edit::DocumentMut = text.parse().context("not a TOML file")?;
            let mut changes = Vec::new();
            for v in &s.values {
                let Some(val) = fill(v, p) else { continue };
                let (last, tables) = v.key.split_last().context("empty key")?;
                let mut t: &mut toml_edit::Table = doc.as_table_mut();
                for name in tables {
                    let item = t.entry(name).or_insert_with(toml_edit::table);
                    t = item.as_table_mut().with_context(|| format!("{}: \"{name}\" isn't a table", v.key.join(".")))?;
                }
                let new: toml_edit::Value = match &val {
                    Value::Bool(b) => (*b).into(),
                    Value::Int(i) => (*i).into(),
                    Value::Text(s) => s.as_str().into(),
                };
                let old = t.get(last).and_then(|i| i.as_value()).map(|o| o.clone().decorated("", "").to_string());
                let same = t.get(last).and_then(|i| i.as_value()).is_some_and(|o| match (o, &val) {
                    (toml_edit::Value::Boolean(a), Value::Bool(b)) => a.value() == b,
                    (toml_edit::Value::Integer(a), Value::Int(b)) => a.value() == b,
                    (toml_edit::Value::String(a), Value::Text(b)) => a.value() == b,
                    _ => false,
                });
                if same {
                    continue;
                }
                let shown_new = new.to_string();
                match t.get_mut(last).and_then(|i| i.as_value_mut()) {
                    // keep the spacing and any comment after the value
                    Some(o) => {
                        let decor = o.decor().clone();
                        *o = new;
                        *o.decor_mut() = decor;
                    }
                    None => {
                        t.insert(last, toml_edit::Item::Value(new));
                    }
                }
                changes.push(Change { key: v.key.join("."), old, new: shown_new.trim().to_string() });
            }
            Ok((doc.to_string(), changes))
        }
    }
}

/// The callsign a settings file holds now: the value of the setting written with `{call}`.
pub fn current_call(s: &Settings, text: &str) -> Option<String> {
    let v = s.values.iter().find(|v| matches!(&v.value, Value::Text(t) if t == "{call}"))?;
    let found = match s.format {
        Format::Ini => crate::wizard::ini_get(text, &v.key[0], &v.key[1]),
        Format::Toml => {
            let doc: toml_edit::DocumentMut = text.parse().ok()?;
            let (last, tables) = v.key.split_last()?;
            let mut t = doc.as_table();
            for name in tables {
                t = t.get(name)?.as_table()?;
            }
            t.get(last)?.as_str().map(str::to_string)
        }
    };
    found.map(|c| c.trim().to_string()).filter(|c| !c.is_empty())
}

/// Settings files of the same name in the folders below the usual one's (one and two levels
/// down), with the callsign each holds: Aether keeps each added radio's in
/// `radios\<id>\station.toml` beside the first radio's. The usual file first.
pub fn nearby(s: &Settings, usual: &Path) -> Vec<(PathBuf, Option<String>)> {
    let mut files = vec![usual.to_path_buf()];
    if let (Some(dir), Some(name)) = (usual.parent(), usual.file_name()) {
        let subdirs = |d: &Path| -> Vec<PathBuf> {
            let mut v: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            v.sort();
            v
        };
        for a in subdirs(dir) {
            files.push(a.join(name));
            for b in subdirs(&a) {
                files.push(b.join(name));
            }
        }
    }
    files
        .into_iter()
        .filter(|f| f.is_file())
        .map(|f| {
            let call = std::fs::read_to_string(&f).ok().and_then(|t| current_call(s, &t));
            (f, call)
        })
        .collect()
}

/// What writing the settings would change.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub file: String,
    pub changes: Vec<Change>,
    #[serde(skip)]
    pub text: String,
}

pub fn plan(s: &Settings, file: &Path, p: &Ports) -> Result<Plan> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("{} isn't there yet: start the modem once by itself so it makes its settings file, then try again", file.display())
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let (text, changes) = apply_text(s, &text, p).with_context(|| file.display().to_string())?;
    Ok(Plan { file: file.display().to_string(), changes, text })
}

/// Write the plan's file, after a dated copy (`station.toml.20261219-101500.bak`): the copy's name.
pub fn write(plan: &Plan) -> Result<Option<String>> {
    if plan.changes.is_empty() {
        return Ok(None);
    }
    let file = Path::new(&plan.file);
    let b = PathBuf::from(format!("{}.{}.bak", file.display(), crate::settings::stamp(SystemTime::now())));
    std::fs::copy(file, &b).with_context(|| format!("cannot write the backup {}", b.display()))?;
    std::fs::write(file, &plan.text).with_context(|| format!("cannot write {}", file.display()))?;
    Ok(Some(b.display().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aether() -> Settings {
        serde_json::from_str(
            r#"{ "file": "%APPDATA%\\aether-hf\\station.toml", "format": "toml", "values": [
              { "key": ["callsign"], "value": "{call}" },
              { "key": ["host", "enabled"], "value": true },
              { "key": ["host", "bind"], "value": "127.0.0.1:{cmd}" },
              { "key": ["kiss", "enabled"], "value": true, "when": "kiss" },
              { "key": ["kiss", "bind"], "value": "127.0.0.1:{kiss}" } ] }"#,
        )
        .unwrap()
    }

    fn ports(kiss: Option<u16>) -> Ports {
        Ports { call: "N0CALL".into(), cmd: 18300, data: 18301, kiss }
    }

    const STATION: &str = "schema_version = 17\ncallsign = \"K3JSJ\"\n\n[host]\nenabled = false   # off\nbind = \"127.0.0.1:8300\"\ntrace = false\n\n[kiss]\nenabled = false\nbind = \"127.0.0.1:8100\"\n";

    #[test]
    fn aether_station_toml() {
        let s = aether();
        check(&s).unwrap();
        let (out, ch) = apply_text(&s, STATION, &ports(Some(18100))).unwrap();
        assert_eq!(
            out,
            "schema_version = 17\ncallsign = \"N0CALL\"\n\n[host]\nenabled = true   # off\nbind = \"127.0.0.1:18300\"\ntrace = false\n\n[kiss]\nenabled = true\nbind = \"127.0.0.1:18100\"\n"
        );
        let keys: Vec<_> = ch.iter().map(|c| (c.key.as_str(), c.old.as_deref(), c.new.as_str())).collect();
        assert_eq!(keys[0], ("callsign", Some("\"K3JSJ\""), "\"N0CALL\""));
        assert_eq!(keys[2], ("host.bind", Some("\"127.0.0.1:8300\""), "\"127.0.0.1:18300\""));
        assert_eq!(ch.len(), 5);
        // a second time, nothing to change
        assert!(apply_text(&s, &out, &ports(Some(18100))).unwrap().1.is_empty());
    }

    #[test]
    fn no_kiss_port_leaves_kiss_alone() {
        let (out, ch) = apply_text(&aether(), STATION, &ports(None)).unwrap();
        assert!(out.contains("[kiss]\nenabled = false\nbind = \"127.0.0.1:8100\""));
        assert_eq!(ch.len(), 3);
    }

    #[test]
    fn missing_tables_and_numbers() {
        let s: Settings = serde_json::from_str(
            r#"{ "file": "x.toml", "format": "toml", "values": [ { "key": ["net", "port"], "value": "{cmd}" } ] }"#,
        )
        .unwrap();
        let (out, _) = apply_text(&s, "a = 1\n", &ports(None)).unwrap();
        assert_eq!(out, "a = 1\n\n[net]\nport = 18300\n");
    }

    #[test]
    fn ini_values() {
        let s: Settings = serde_json::from_str(
            r#"{ "file": "modem.ini", "format": "ini", "values": [ { "key": ["main", "cmd_port"], "value": "{cmd}" }, { "key": ["main", "call"], "value": "{call}" } ] }"#,
        )
        .unwrap();
        check(&s).unwrap();
        let (out, ch) = apply_text(&s, "[main]\ncmd_port=8300\n", &ports(None)).unwrap();
        assert_eq!(out, "[main]\ncmd_port=18300\ncall=N0CALL\n");
        assert_eq!(ch[0].key, "[main] cmd_port");
    }

    #[test]
    fn checks() {
        let mut s = aether();
        s.values[0].value = Value::Text("{port}".into());
        assert!(check(&s).is_err());
        let mut s = aether();
        s.format = Format::Ini;
        assert!(check(&s).is_err());
        let mut s = aether();
        s.values[3].when = Some("always".into());
        assert!(check(&s).is_err());
    }

    #[test]
    fn file_paths() {
        let s = aether();
        let var = |n: &str| (n == "APPDATA").then(|| r"C:\Users\me\AppData\Roaming".to_string());
        let f = file_for(&s, Path::new(r"C:\Aether\aether-hf.exe"), "", &var).unwrap();
        assert_eq!(f, PathBuf::from(r"C:\Users\me\AppData\Roaming\aether-hf\station.toml"));
        let none = |_: &str| None;
        assert!(file_for(&s, Path::new(r"C:\Aether\aether-hf.exe"), "", &none).is_err());
        let rel = Settings { file: "modem.ini".into(), ..s };
        assert_eq!(file_for(&rel, Path::new(r"C:\M\m.exe"), "", &none).unwrap(), PathBuf::from(r"C:\M\modem.ini"));
        let per_call = Settings { file: "{config}".into(), ..rel };
        let args = r#"--config "C:\Users\me\AppData\Local\Data2G\data2g-N0CALL-modem-mux.conf" --command-port 18500"#;
        assert_eq!(file_for(&per_call, Path::new(r"C:\D\d.exe"), args, &none).unwrap(), PathBuf::from(r"C:\Users\me\AppData\Local\Data2G\data2g-N0CALL-modem-mux.conf"));
        assert!(file_for(&per_call, Path::new(r"C:\D\d.exe"), "--command-port 18500", &none).is_err());
    }

    #[test]
    fn callsign_in_a_file_and_radios_beside_it() {
        assert_eq!(current_call(&aether(), STATION).as_deref(), Some("K3JSJ"));
        assert_eq!(current_call(&aether(), "[host]\nenabled = true\n"), None);
        let ini: Settings = serde_json::from_str(
            r#"{ "file": "d.conf", "format": "ini", "values": [ { "key": ["General", "mycall"], "value": "{call}" } ] }"#,
        )
        .unwrap();
        assert_eq!(current_call(&ini, "[General]\r\nmycall=N1CALL\r\n").as_deref(), Some("N1CALL"));

        let dir = std::env::temp_dir().join(format!("mux-ms-near-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("radios").join("2")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(dir.join("station.toml"), "callsign = \"N0CALL\"\n").unwrap();
        std::fs::write(dir.join("radios").join("2").join("station.toml"), "callsign = \"N1CALL\"\n").unwrap();
        let found = nearby(&aether(), &dir.join("station.toml"));
        let calls: Vec<_> = found.iter().map(|(_, c)| c.clone().unwrap_or_default()).collect();
        assert_eq!(calls, vec!["N0CALL", "N1CALL"]);
        assert_eq!(found[1].0, dir.join("radios").join("2").join("station.toml"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plan_and_write() {
        let dir = std::env::temp_dir().join(format!("mux-ms-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("station.toml");
        assert!(plan(&aether(), &f, &ports(None)).unwrap_err().to_string().contains("isn't there yet"));
        std::fs::write(&f, STATION).unwrap();
        let p = plan(&aether(), &f, &ports(Some(18100))).unwrap();
        let backup = write(&p).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), STATION);
        assert!(std::fs::read_to_string(&f).unwrap().contains("bind = \"127.0.0.1:18300\""));
        assert!(write(&plan(&aether(), &f, &ports(Some(18100))).unwrap()).unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
