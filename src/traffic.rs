//! Traffic log: every byte in and out, plus fix-up events, as JSON lines.
//! One file per instance per run, so a bad session can be inspected or replayed later.

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde_json::json;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio::sync::mpsc;

use crate::core::{Event, Port};

#[derive(Clone)]
pub struct Traffic {
    tx: Option<mpsc::UnboundedSender<String>>,
    inst: Arc<str>,
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// UTC timestamp `YYYYMMDD-HHMMSS` for file names.
pub fn utc_stamp() -> String {
    let secs = unix_now() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

fn printable(b: &[u8]) -> String {
    b.iter()
        .map(|&c| match c {
            b'\r' => '|',
            0x20..=0x7e => c as char,
            _ => '.',
        })
        .collect()
}

impl Traffic {
    pub fn disabled(inst: &str) -> Self {
        Self { tx: None, inst: inst.into() }
    }

    pub async fn open(dir: &Path, inst: &str) -> Result<(Self, std::path::PathBuf)> {
        tokio::fs::create_dir_all(dir).await.with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join(format!("{}-{}.jsonl", inst, utc_stamp()));
        let file = tokio::fs::File::create(&path)
            .await
            .with_context(|| format!("creating {}", path.display()))?;
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut w = BufWriter::new(file);
            while let Some(line) = rx.recv().await {
                if w.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                // Write out whatever else is already waiting, then flush.
                while let Ok(more) = rx.try_recv() {
                    if w.write_all(more.as_bytes()).await.is_err() {
                        return;
                    }
                }
                if w.flush().await.is_err() {
                    break;
                }
            }
        });
        Ok((Self { tx: Some(tx), inst: inst.into() }, path))
    }

    fn send(&self, v: serde_json::Value) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(format!("{v}\n"));
        }
    }

    /// `dir` is one of "app>mux", "mux>modem", "modem>mux", "mux>app". `modem` names the modem
    /// when the station has more than one (the replay routes by it).
    pub fn bytes(&self, port: Port, dir: &str, modem: Option<&str>, b: &[u8]) {
        if self.tx.is_none() {
            return;
        }
        let mut v = json!({
            "t": unix_now(), "inst": &*self.inst, "port": port.to_string(), "dir": dir,
            "len": b.len(), "hex": hex(b), "text": printable(b),
        });
        if let Some(m) = modem {
            v["modem"] = json!(m);
        }
        self.send(v);
    }

    pub fn modem_event(&self, modem: Option<&str>, e: &Event) {
        match modem {
            Some(m) => self.modem_note_field("event", m, &e.to_string()),
            None => self.event(e),
        }
    }

    pub fn modem_note(&self, modem: Option<&str>, msg: &str) {
        match modem {
            Some(m) => self.modem_note_field("note", m, msg),
            None => self.note(msg),
        }
    }

    fn modem_note_field(&self, key: &str, modem: &str, msg: &str) {
        if self.tx.is_none() {
            return;
        }
        let mut v = json!({ "t": unix_now(), "inst": &*self.inst, "modem": modem });
        v[key] = json!(msg);
        self.send(v);
    }

    pub fn event(&self, e: &Event) {
        if self.tx.is_none() {
            return;
        }
        self.send(json!({ "t": unix_now(), "inst": &*self.inst, "event": e.to_string() }));
    }

    pub fn note(&self, msg: &str) {
        if self.tx.is_none() {
            return;
        }
        self.send(json!({ "t": unix_now(), "inst": &*self.inst, "note": msg }));
    }
}
