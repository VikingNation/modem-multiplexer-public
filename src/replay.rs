//! `--replay <log.jsonl>`: feed a recorded traffic log back through the fix-up logic and print
//! what the multiplexer would have done. Only what VarAC and the modem *sent* is replayed
//! (`app>mux`, `modem>mux`), so a log recorded with every fix-up off (mux.baseline.toml) shows
//! the effect of the current settings. No sockets are opened.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::config::Station;
use crate::core::{Core, Event, ModemSpec, Out, Port};

#[derive(Deserialize)]
struct Rec {
    t: f64,
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    port: Option<String>,
    #[serde(default)]
    hex: Option<String>,
    #[serde(default)]
    note: Option<String>,
    /// The modem, in logs of stations with several.
    #[serde(default)]
    modem: Option<String>,
}

fn clock(unix: f64) -> String {
    let secs = unix.rem_euclid(86_400.0);
    // Local time is what the operator notes; the logs are UTC. Offset given by MUX_TZ_HOURS.
    let tz: f64 = std::env::var("MUX_TZ_HOURS").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let s = (secs + tz * 3600.0).rem_euclid(86_400.0);
    format!("{:02}:{:02}:{:06.3}", (s / 3600.0) as u32, ((s % 3600.0) / 60.0) as u32, s % 60.0)
}

fn quiet(e: &Event) -> bool {
    matches!(e, Event::KeepaliveRemoved { .. } | Event::ReplySwallowed(_))
}

/// Replay one station's log through `st`'s modems and fix-ups. Lines with no modem name
/// (logs of one-modem stations) go to the first modem. `verbose` also prints what the
/// multiplexer would have sent.
pub fn run(path: &Path, st: &Station, verbose: bool) -> Result<()> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut recs = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let r: Rec = serde_json::from_str(line).with_context(|| format!("line {}", n + 1))?;
        recs.push(r);
    }
    let Some(t0) = recs.first().map(|r| r.t) else { return Ok(()) };
    let base = Instant::now();
    let at = |t: f64| base + Duration::from_secs_f64((t - t0).max(0.0));
    let unix_of = |i: Instant| t0 + i.duration_since(base).as_secs_f64();

    // Logs written since the modem links became persistent note them as "modem <port> …".
    let persistent = recs.iter().any(|r| r.note.as_deref().is_some_and(|n| n.starts_with("modem ")));
    let mut core = if st.modems.len() == 1 && st.modems[0].0.kind.modem().is_none() {
        Core::new(st.fixups.clone())
    } else {
        let specs = st
            .modems
            .iter()
            .map(|(m, fx)| ModemSpec { name: m.name.clone(), modem: m.kind.modem(), fx: fx.clone(), listen: m.listen })
            .collect();
        let mut c = Core::with_modems(st.fixups.clone(), specs, st.tx);
        if let Some(g) = st.relisten_guard_secs {
            c.set_relisten_guard(g);
        }
        c
    };
    core.set_version_replies(&st.version_replies);
    let names = core.modem_names();
    let modem_of = |r: &Rec| {
        r.modem.as_deref().and_then(|n| names.iter().position(|x| x.eq_ignore_ascii_case(n))).unwrap_or(0)
    };
    let mut events = 0usize;
    let show = |now: Instant, out: Vec<Out>, events: &mut usize| {
        for o in out {
            match o {
                Out::Event(e) if !quiet(&e) => {
                    *events += 1;
                    println!("{}  {e}", clock(unix_of(now)));
                }
                Out::ToApp(Port::Cmd, b) if verbose => {
                    println!("{}      -> VarAC {:?}", clock(unix_of(now)), String::from_utf8_lossy(&b));
                }
                Out::ModemEvent(m, e) if !quiet(&e) => {
                    *events += 1;
                    let tag = if names.len() > 1 { format!("[{}] ", names[m]) } else { String::new() };
                    println!("{}  {tag}{e}", clock(unix_of(now)));
                }
                Out::ToModem(m, Port::Cmd, b) if verbose => {
                    let tag = if names.len() > 1 { format!(" {}", names[m]) } else { String::new() };
                    println!("{}      -> modem{tag} {:?}", clock(unix_of(now)), String::from_utf8_lossy(&b));
                }
                Out::ToApp(p, b) if verbose => {
                    println!("{}      -> VarAC {p} {} B", clock(unix_of(now)), b.len());
                }
                Out::ToModem(m, p, b) if verbose => {
                    let tag = if names.len() > 1 { format!(" {}", names[m]) } else { String::new() };
                    println!("{}      -> modem{tag} {p} {} B", clock(unix_of(now)), b.len());
                }
                _ => {}
            }
        }
    };

    for r in &recs {
        let now = at(r.t);
        while let Some(d) = core.next_deadline() {
            if d > now {
                break;
            }
            let out = core.tick(d);
            show(d, out, &mut events);
        }
        let m = modem_of(r);
        if let Some(note) = &r.note {
            if persistent {
                // Since phase 0: the modem link is logged on its own and outlives VarAC's.
                if note.starts_with("modem cmd connected") {
                    let out = core.modem_cmd_opened(m, now);
                    show(now, out, &mut events);
                } else if note.starts_with("modem cmd closed") {
                    let out = core.modem_cmd_closed(m, now);
                    show(now, out, &mut events);
                } else if note.starts_with("cmd opened") {
                    let out = core.app_cmd_reset(now);
                    show(now, out, &mut events);
                } else if note.starts_with("cmd closed") {
                    let out = core.app_cmd_closed(now);
                    show(now, out, &mut events);
                }
            } else if note.starts_with("cmd opened") {
                // Older logs: the modem connection was opened and closed with VarAC's.
                let out = core.app_cmd_reset(now);
                show(now, out, &mut events);
                let out = core.modem_cmd_opened(m, now);
                show(now, out, &mut events);
            } else if note.starts_with("cmd closed") {
                let out = core.modem_cmd_closed(m, now);
                show(now, out, &mut events);
            }
            continue;
        }
        let (Some(dir), Some(port), Some(hex)) = (&r.dir, &r.port, &r.hex) else { continue };
        let bytes: Vec<u8> = hex
            .split_whitespace()
            .filter_map(|h| u8::from_str_radix(h, 16).ok())
            .collect();
        // ARDOP: Core saw the translator's output (ardop>core), not the modem's own bytes.
        let ardop = st.modems.get(m).is_some_and(|(mc, _)| mc.kind == crate::config::ModemType::Ardop);
        let dir = match (dir.as_str(), ardop) {
            ("modem>mux", true) => continue,
            ("ardop>core", true) => "modem>mux",
            (d, _) => d,
        };
        let out = match (dir, port.as_str()) {
            ("app>mux", "cmd") => core.app_cmd(now, &bytes),
            ("app>mux", "data") => core.app_data(now, &bytes),
            ("app>mux", "kiss") => core.app_kiss(now, &bytes),
            ("modem>mux", "cmd") => core.modem_cmd(m, now, &bytes),
            ("modem>mux", "data") => core.modem_data(m, now, &bytes),
            ("modem>mux", "kiss") => core.modem_kiss(m, now, &bytes),
            _ => continue,
        };
        show(now, out, &mut events);
    }
    println!("{}: {} records, {events} events", path.display(), recs.len());
    Ok(())
}
