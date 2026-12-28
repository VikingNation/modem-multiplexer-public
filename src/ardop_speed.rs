//! ARDOP_Win's speed reports as VARA's `BITRATE (4)  1790 bps TX` (docs: dev-notes/ardop-driver-plan.md).
//!
//! In Burst Mode ARDOP (SPEEDREPORT TRUE) says how each burst is sent, not how fast:
//! `SPEED 4/N/500 TX BURST 256-ARY OFDM | 2006 B PAYLOAD | RATE 4208/6480 | LDPC 2/2`. TX comes
//! just before or after PTT TRUE, with the whole burst's payload; RX after the data, with the
//! last block's only. From version 1.9.5.621 a last field has the mode's bit rate (`| 9637 BPS`),
//! which is used as it is. For older versions the bits per second are worked out here:
//!
//! - A block (the specification's "data word") is 6480 coded bits, or 1620 for short turns and at
//!   the top speeds. The rate's first number is its data bits, 14 bytes of them ARDOP's own.
//! - A block fills whole OFDM symbols of 47.67 ms, one carrier in 12 a pilot ("ARDOP Burst Mode
//!   Technical Description", W4PHS, 2026-12-20). On the bench (2026-12-23) 256QAM took, per block:
//!   2.29-2.34 s at 500 Hz (48 symbols, 2.29 s), 0.43 s at 2400 Hz (9 symbols), and 0.14 s for
//!   short blocks at 2400 Hz (3 symbols).
//! - The first burst of a session also has a control word and 1 s of silence, so a keydown
//!   doesn't time a block. It is only used for the modes not calculated (tones, repeated QPSK):
//!   then the speed is the burst's payload over its keydown, for our own bursts only.

use std::time::Instant;

const BLOCK_OVERHEAD: u32 = 14;
/// 512 samples at 12 kHz and a 5 ms guard.
const SYMBOL_SECS: f64 = 512.0 / 12000.0 + 0.005;
/// The least payload that gives a burst's own speed.
const MEASURE_BYTES: u32 = 32;

#[derive(Debug, Clone, PartialEq)]
struct Report {
    level: u32,
    tx: bool,
    payload: u32,
    /// The mode's speed, if it can be calculated.
    bps: Option<f64>,
}

fn parse(line: &str) -> Option<Report> {
    let l = line.to_ascii_uppercase();
    let (head, rest) = l.strip_prefix("SPEED ")?.split_once(" BURST ")?;
    let mut w = head.split_whitespace();
    let (level, kind) = w.next()?.split_once('/')?;
    let tx = match w.next()? {
        "TX" => true,
        "RX" => false,
        _ => return None,
    };
    let mut parts = rest.split(" | ");
    let modulation = parts.next()?.trim();
    let payload = parts.next()?.trim().strip_suffix(" B PAYLOAD")?.parse().ok()?;
    let (data, block) = parts
        .find_map(|p| p.trim().strip_prefix("RATE ")?.split_once('/'))
        .and_then(|(k, n)| Some((k.parse::<u32>().ok()?, n.parse::<u32>().ok()?)))
        .unwrap_or((0, 0));
    // QPSK at rate 1/4 may be sent 2 to 16 times over, and the report doesn't say.
    let repeated = modulation.starts_with("QPSK") && data * 10 <= block * 3;
    let bps = (data / 8)
        .checked_sub(BLOCK_OVERHEAD)
        .filter(|&b| b > 0 && !repeated)
        .zip(block_secs(kind, modulation, block));
    // ARDOP's own figure, if it gives one.
    let said = l
        .split('|')
        .find_map(|p| p.trim().strip_suffix(" BPS")?.trim().parse::<f64>().ok())
        .filter(|b| b.is_finite() && *b >= 1.0);
    let bps = said.or(bps.map(|(b, s)| f64::from(b) * 8.0 / s));
    Some(Report { level: level.parse().ok()?, tx, payload, bps })
}

/// Seconds for a block of `block` coded bits. `kind`: "N/500", frame and bandwidth.
fn block_secs(kind: &str, modulation: &str, block: u32) -> Option<f64> {
    if block != 6480 && block != 1620 {
        return None;
    }
    // Carriers with data: 19, 41, 85 and 101 without the pilots.
    let carriers = match kind {
        "N/500" => 17,
        "N/1000" => 37,
        "N/2000" => 77,
        "N/2400" => 92,
        _ => return None,
    };
    let bits = match modulation.strip_suffix(" OFDM")? {
        "256-ARY" | "256QAM" | "256-QAM" => 8,
        "64QAM" | "64-QAM" => 6,
        "16QAM" | "16-QAM" => 4,
        "QPSK" => 2,
        _ => return None,
    };
    Some(f64::from(block.div_ceil(bits * carriers)) * SYMBOL_SECS)
}

#[derive(Debug, Default)]
pub struct Speed {
    /// Our burst of a mode not calculated, waiting for the end of its keydown.
    sending: Option<Report>,
    keyed: Option<Instant>,
}

impl Speed {
    pub fn new() -> Self {
        Self::default()
    }

    /// ARDOP (re)connected: nothing is on the air.
    pub fn reset(&mut self) {
        self.sending = None;
        self.keyed = None;
    }

    /// A SPEED line; the BITRATE line for it, if the speed is known now.
    pub fn report(&mut self, line: &str) -> Option<String> {
        let r = parse(line)?;
        if r.tx {
            self.sending = None;
        }
        if let Some(bps) = r.bps {
            return bitrate(&r, bps);
        }
        if r.tx {
            self.sending = Some(r);
        }
        None
    }

    /// PTT changed. The end of a burst of a mode not calculated gives its speed.
    pub fn ptt(&mut self, on: bool, now: Instant) -> Option<String> {
        if on {
            self.keyed.get_or_insert(now);
            return None;
        }
        // ARDOP repeats PTT FALSE while idle: a report may be waiting for its keydown.
        let secs = now.duration_since(self.keyed.take()?).as_secs_f64();
        let r = self.sending.take()?;
        (r.payload >= MEASURE_BYTES && secs > 0.1).then(|| bitrate(&r, f64::from(r.payload) * 8.0 / secs))?
    }
}

fn bitrate(r: &Report, bps: f64) -> Option<String> {
    Some(format!("BITRATE ({})  {bps:.0} bps {}", r.level, if r.tx { "TX" } else { "RX" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn key(s: &mut Speed, t0: Instant, from: f64, secs: f64) -> Option<String> {
        assert_eq!(s.ptt(true, t0 + Duration::from_secs_f64(from)), None);
        s.ptt(false, t0 + Duration::from_secs_f64(from + secs))
    }

    /// Lines as ARDOP_Win 1.9.4.612 sent them (bench, 2026-12-23).
    #[test]
    fn known_mode_both_ways() {
        let mut s = Speed::new();
        let tx = "SPEED 4/N/500 TX BURST 256-ARY OFDM | 2006 B PAYLOAD | RATE 4208/6480 | LDPC 2/2";
        assert_eq!(s.report(tx).as_deref(), Some("BITRATE (4)  1790 bps TX"));
        assert_eq!(key(&mut s, Instant::now(), 0.1, 9.77), None, "said already");
        let rx = "SPEED 4/N/500 RX BURST 256-ARY OFDM | 658 B PAYLOAD | RATE 5504/6480 | LDPC 4/4";
        assert_eq!(s.report(rx).as_deref(), Some("BITRATE (4)  2357 bps RX"));
        // A short text says the mode's speed, not 6 bytes over 4 s.
        let short = "SPEED 4/N/500 TX BURST 256-ARY OFDM | 6 B PAYLOAD | RATE 4208/6480 | LDPC 1/1";
        assert_eq!(s.report(short).as_deref(), Some("BITRATE (4)  1790 bps TX"));
    }

    /// The wide bench calls of 2026-12-23: payload, blocks and keydown of whole bursts.
    #[test]
    fn wide_bursts_take_as_long_as_calculated() {
        for (kind, m, block, blocks, keydown) in [
            ("N/500", "256-ARY OFDM", 6480, 4, 9.77),
            ("N/2000", "256-ARY OFDM", 6480, 5, 3.50),
            ("N/2000", "64QAM OFDM", 6480, 7, 5.61),
            ("N/2400", "64QAM OFDM", 6480, 25, 15.83),
            ("N/2400", "256-ARY OFDM", 6480, 25, 11.10),
            ("N/2400", "256-ARY OFDM", 1620, 18, 2.86),
        ] {
            // The rest is the heading, and in the first burst of a turn a control word.
            let rest = keydown - f64::from(blocks) * block_secs(kind, m, block).unwrap();
            assert!((0.2..1.6).contains(&rest), "{kind} {m} {block}: {rest}");
        }
    }

    #[test]
    fn short_blocks() {
        let mut s = Speed::new();
        for (l, want) in [
            ("SPEED 4/N/2400 RX BURST 256-ARY OFDM | 158 B PAYLOAD | RATE 1376/1620 | LDPC 16/16", Some("BITRATE (4)  8839 bps RX")),
            ("SPEED 4/N/2400 RX BURST 64QAM OFDM | 8 B PAYLOAD | RATE 888/1620 | LDPC 5/5", Some("BITRATE (4)  5427 bps RX")),
            ("SPEED 4/N/2000 TX BURST 16QAM OFDM | 6 B PAYLOAD | RATE 648/1620 | LDPC 6/6", Some("BITRATE (4)  1874 bps TX")),
            // Robust QPSK: how often each bit is sent isn't known.
            ("SPEED 4/N/2000 RX BURST QPSK OFDM | 18 B PAYLOAD | RATE 400/1620 | LDPC 1/1", None),
            ("SPEED 4/N/2000 RX BURST QPSK OFDM | 68 B PAYLOAD | RATE 624/2496 | LDPC 6/7", None),
        ] {
            assert_eq!(s.report(l).as_deref(), want, "{l}");
        }
    }

    #[test]
    fn other_modes() {
        let (mut s, t0) = (Speed::new(), Instant::now());
        // The first burst of the bench call: known at once, both ways.
        for d in ["TX", "RX"] {
            let l = format!("SPEED 4/N/500 {d} BURST 64QAM OFDM | 18 B PAYLOAD | RATE 3560/6480 | LDPC 0/0");
            assert_eq!(s.report(&l), Some(format!("BITRATE (4)  1130 bps {d}")));
        }
        assert_eq!(key(&mut s, t0, 0.0, 5.42), None, "said already");
        // Not calculated: the burst's own speed when we sent it, but not for a few bytes.
        for (m, n, want) in [("16FSK", 100, Some("BITRATE (2)  200 bps TX")), ("16FSK", 6, None), ("QPSK OFDM", 100, Some("BITRATE (2)  200 bps TX"))] {
            let l = |d| format!("SPEED 2/N/500 {d} BURST {m} | {n} B PAYLOAD | RATE 1620/6480 | LDPC 0/0");
            assert_eq!(s.report(&l("RX")), None);
            assert_eq!(s.report(&l("TX")), None);
            assert_eq!(s.ptt(false, t0), None, "ARDOP's idle PTT FALSE");
            assert_eq!(key(&mut s, t0, 20.0, 4.0).as_deref(), want);
        }
    }

    /// The BPS field of 1.9.5.621, as in W4PHS's specification (2026-12-23; not from the bench).
    #[test]
    fn ardops_own_bit_rate_is_used() {
        let mut s = Speed::new();
        for (l, want) in [
            ("SPEED 4/N/2400 TX BURST 16QAM OFDM | 1956 B PAYLOAD | RATE 3/4 | LDPC 2/2 | 9637 BPS", "BITRATE (4)  9637 bps TX"),
            // Instead of the calculated 1790; for a tone mode; and with a field added after it.
            ("SPEED 4/N/500 RX BURST 256-ARY OFDM | 6 B PAYLOAD | RATE 4208/6480 | LDPC 1/1 | 1840 BPS", "BITRATE (4)  1840 bps RX"),
            ("SPEED 2/N/500 RX BURST 16-FSK | 6 B PAYLOAD | RATE GF32 | LDPC 1/1 | 98 BPS", "BITRATE (2)  98 bps RX"),
            ("SPEED 2/N/500 TX BURST 16-FSK | 60 B PAYLOAD | RATE GF32 | LDPC 1/1 | 98 BPS | NEW 1", "BITRATE (2)  98 bps TX"),
        ] {
            assert_eq!(s.report(l).as_deref(), Some(want), "{l}");
        }
        assert_eq!(key(&mut s, Instant::now(), 0.0, 9.0), None, "said already");
        // No usable figure: calculated as before.
        for bad in ["0 BPS", "? BPS", "NAN BPS", "-5 BPS"] {
            let l = format!("SPEED 4/N/500 TX BURST 256-ARY OFDM | 2006 B PAYLOAD | RATE 4208/6480 | LDPC 2/2 | {bad}");
            assert_eq!(s.report(&l).as_deref(), Some("BITRATE (4)  1790 bps TX"), "{bad}");
        }
    }

    #[test]
    fn other_lines_are_ignored() {
        let mut s = Speed::new();
        for l in ["SPEED", "SPEED 2/N/500 TX Legacy 4FSK", "SPEED x", "SPEED 4/N/500 UP BURST Q | 1 B PAYLOAD | RATE 1/2", "SPEED 4/N/500 RX BURST Q | 9 B PAYLOAD | RATE 80/6480"] {
            assert_eq!(s.report(l), None, "{l}");
        }
        assert_eq!(key(&mut s, Instant::now(), 0.0, 2.0), None);
    }
}
