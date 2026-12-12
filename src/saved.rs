//! Phase 2 (docs/05 5.3): the TX modem picked on the status page is saved, so it survives a
//! restart. One small JSON file next to the configuration (`mux.multi.toml` ->
//! `mux.multi.tx.json`): `{ "<station>": "<modem>" }`. It wins over `tx_modem` in the config
//! while it names an enabled modem of the station; delete it to go back to the config's choice.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};

use crate::config::Station;

pub struct TxMemory {
    path: PathBuf,
    map: Mutex<BTreeMap<String, String>>,
    /// False for `empty`: a file that couldn't be read is left alone.
    writable: bool,
}

impl TxMemory {
    /// The file that goes with this configuration file.
    pub fn path_for(config: &Path) -> PathBuf {
        config.with_extension("tx.json")
    }

    /// Read the saved choices; a missing file is an empty memory. A file that can't be read is
    /// an error (reported by the caller, which then starts from the config's choice).
    pub fn load(path: PathBuf) -> Result<Self> {
        let map = match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).with_context(|| format!("{} is not valid", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        Ok(Self { path, map: Mutex::new(map), writable: true })
    }

    /// An empty memory that is never written (replay, or a file that couldn't be read).
    pub fn empty(path: PathBuf) -> Self {
        Self { path, map: Mutex::new(BTreeMap::new()), writable: false }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Point each station with several modems at its saved TX modem. Returns, per station
    /// changed, `(station, modem)` for the log.
    pub fn apply(&self, stations: &mut [Station]) -> Vec<(String, String)> {
        let map = self.map.lock().unwrap();
        let mut changed = Vec::new();
        for st in stations.iter_mut().filter(|s| s.modems.len() > 1) {
            let Some(want) = map.get(&st.name) else { continue };
            if let Some(i) = st.modems.iter().position(|(m, _)| m.name.eq_ignore_ascii_case(want)) {
                if i != st.tx {
                    st.tx = i;
                    changed.push((st.name.clone(), st.modems[i].0.name.clone()));
                }
            }
        }
        changed
    }

    /// Remember a station's TX modem and write the file (to a temporary file first, then
    /// renamed, so a crash never leaves half a file).
    pub fn set(&self, station: &str, modem: &str) -> Result<()> {
        let json = {
            let mut map = self.map.lock().unwrap();
            if map.get(station).map(String::as_str) == Some(modem) {
                return Ok(());
            }
            map.insert(station.to_string(), modem.to_string());
            if !self.writable {
                return Ok(());
            }
            serde_json::to_string_pretty(&*map)?
        };
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, json + "\n").with_context(|| format!("cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).with_context(|| format!("cannot replace {}", self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn stations() -> Vec<Station> {
        let toml = r#"
            [[station]]
            name = "N0CALL"
            listen_cmd_port = 8300
            tx_modem = "VARA"
              [[station.modem]]
              name = "VARA"
              type = "vara"
              cmd_port = 18300
              [[station.modem]]
              name = "Mercury"
              type = "mercury"
              cmd_port = 18500
        "#;
        let cfg: Config = toml::from_str(toml).unwrap();
        cfg.validate().unwrap();
        cfg.all_stations()
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("modem-mux-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn path_next_to_the_config() {
        assert_eq!(TxMemory::path_for(Path::new("dir/mux.multi.toml")), Path::new("dir/mux.multi.tx.json"));
    }

    #[test]
    fn saved_choice_survives_a_restart() {
        let path = tmp_dir("tx").join("mux.tx.json");
        let mem = TxMemory::load(path.clone()).unwrap();
        let mut st = stations();
        assert!(mem.apply(&mut st).is_empty(), "nothing saved yet");
        assert_eq!(st[0].tx, 0);
        mem.set("N0CALL", "Mercury").unwrap();

        // "Restart": a new memory read from the file.
        let mem = TxMemory::load(path.clone()).unwrap();
        let mut st = stations();
        assert_eq!(mem.apply(&mut st), [("N0CALL".to_string(), "Mercury".to_string())]);
        assert_eq!(st[0].tx, 1);
    }

    #[test]
    fn a_saved_modem_no_longer_in_the_config_is_ignored() {
        let path = tmp_dir("gone").join("mux.tx.json");
        std::fs::write(&path, r#"{ "N0CALL": "Data2G", "OTHER": "VARA" }"#).unwrap();
        let mem = TxMemory::load(path).unwrap();
        let mut st = stations();
        assert!(mem.apply(&mut st).is_empty());
        assert_eq!(st[0].tx, 0, "the config's tx_modem stands");
    }

    #[test]
    fn a_broken_file_is_an_error() {
        let path = tmp_dir("bad").join("mux.tx.json");
        std::fs::write(&path, "not json").unwrap();
        assert!(TxMemory::load(path).is_err());
    }
}
