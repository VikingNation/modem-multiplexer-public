//! F21 (docs/07, M5): Data2G's modes, for a VARA-style `BITRATE` line in place of its
//! `MODE <name>` lines.
//!
//! From `data2g-host --list-modes` (Data2G 1.0.0-beta1). Each of its `MODE` lines gives the
//! name, bandwidth (Hz), payload bytes per block, the most blocks in a frame, and the airtime
//! of a one-block and a full frame (s). The rate here is a full frame's payload over its
//! airtime: Data2G's nominal speed in that mode, before compression and turnarounds (baseline
//! C10: about 1.6 kbit/s net at 256-QAM, rated 1953 bps here). The level is the mode's rank
//! by rate, from 1, among the data modes no wider than it (or than 500 Hz, for the 200 Hz
//! ones), so a 500 Hz session runs 1-21.
//! ACK modes carry no data: level 0, and no `BITRATE` line.

/// (name, bandwidth Hz, level, rate bps).
const MODES: &[(&str, u32, u32, u32)] = &[
    ("n4-16qam-r1/3", 200, 11, 172),
    ("n4-ack-2f", 200, 0, 0),
    ("n4-ack-8f", 200, 0, 0),
    ("n4-qpsk-r1/2", 200, 10, 132),
    ("n4-qpsk-r1/3", 200, 8, 87),
    ("n4-qpsk-r1/5", 200, 5, 50),
    ("n4-qpsk-r2/3", 200, 12, 172),
    ("fsk16r25-r1/2", 500, 6, 51),
    ("fsk16r25-r1/3", 500, 2, 33),
    ("fsk8r50-r1/2", 500, 7, 76),
    ("fsk8r50-r1/3", 500, 4, 50),
    ("fsk8w50-r1/2", 500, 3, 38),
    ("fsk8w50-r1/3", 500, 1, 25),
    ("n10-16qam-r1/2", 500, 17, 638),
    ("n10-16qam-r1/3", 500, 15, 419),
    ("n10-16qam-r2/3", 500, 18, 856),
    ("n10-16qam-r3/4", 500, 19, 966),
    ("n10-256l-r3/4", 500, 21, 1953),
    ("n10-64l-r3/4", 500, 20, 1459),
    ("n10-ack-4f", 500, 0, 0),
    ("n10-qpsk-r1/2", 500, 14, 319),
    ("n10-qpsk-r1/3", 500, 13, 214),
    ("n10-qpsk-r1/5", 500, 9, 124),
    ("n10-qpsk-r3/4", 500, 16, 475),
    ("16qam-r1/2", 1200, 29, 1554),
    ("16qam-r1/3", 1200, 26, 1001),
    ("ack-1f", 1200, 0, 0),
    ("ack-4f", 1200, 0, 0),
    ("polar-k192-f8", 1200, 13, 148),
    ("polar-k96-f4", 1200, 12, 133),
    ("polar-k96-f8", 1200, 7, 68),
    ("qpsk-r1/2", 1200, 23, 764),
    ("qpsk-r1/3", 1200, 21, 501),
    ("qpsk-r1/5", 1200, 17, 304),
    ("qpsk-r3/4", 1200, 27, 1159),
    ("fsk32r62-r1/2", 2300, 15, 156),
    ("fsk32r62-r1/3", 2300, 10, 102),
    ("fsk32r62-r2/3", 2300, 18, 204),
    ("w48-16qam-r1/2", 2400, 40, 3109),
    ("w48-16qam-r1/3", 2400, 37, 2055),
    ("w48-16qam-r2/3", 2400, 41, 4163),
    ("w48-16qam-r3/4", 2400, 43, 4690),
    ("w48-16qam-r5/6", 2400, 44, 5216),
    ("w48-256l-r5/8", 2400, 48, 7805),
    ("w48-64l-r1/2", 2400, 42, 4641),
    ("w48-64l-r2/3", 2400, 46, 6223),
    ("w48-64l-r3/4", 2400, 47, 7014),
    ("w48-64l-r7/12", 2400, 45, 5432),
    ("w48-qpsk-r1/2", 2400, 34, 1528),
    ("w48-qpsk-r1/3", 2400, 31, 1001),
    ("w48-qpsk-r1/5", 2400, 25, 606),
    ("w48-qpsk-r2/3", 2400, 38, 2055),
    ("w48-qpsk-r3/4", 2400, 39, 2318),
];

/// A Data2G data mode's level and nominal rate (bps). None for an ACK mode or one not known.
pub fn rate(name: &str) -> Option<(u32, u32)> {
    MODES.iter().find(|m| m.0 == name).filter(|m| m.3 > 0).map(|m| (m.2, m.3))
}

/// A mode Data2G accepts for broadcasts with `--kiss-bw 500`.
pub fn within_500_hz(name: &str) -> bool {
    MODES.iter().any(|m| m.0 == name && m.1 <= 500)
}

/// Data2G names this mode (an ACK mode included).
pub fn known(name: &str) -> bool {
    MODES.iter().any(|m| m.0 == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_seen_in_the_baseline() {
        assert_eq!(rate("n10-256l-r3/4"), Some((21, 1953)));
        assert_eq!(rate("n10-qpsk-r1/3"), Some((13, 214)));
        assert_eq!(rate("fsk8w50-r1/2"), Some((3, 38)));
        assert_eq!(rate("qpsk-r1/5"), Some((17, 304)));
        assert_eq!(rate("n10-ack-4f"), None);
        assert!(known("n10-ack-4f"));
        assert!(!known("n99-foo"));
    }

    #[test]
    fn levels_rise_with_rate_in_500_hz() {
        let mut m: Vec<_> = MODES.iter().filter(|m| m.1 <= 500 && m.3 > 0).collect();
        m.sort_by_key(|m| m.2);
        assert_eq!(m.iter().map(|m| m.2).collect::<Vec<_>>(), (1..=21).collect::<Vec<_>>());
        assert!(m.windows(2).all(|w| w[0].3 <= w[1].3));
    }
}
