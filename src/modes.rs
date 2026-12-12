//! F14: Mercury's listen modes that `MODE <index>` can select at runtime, and their frame sizes.
//! Source: Mercury `docs/TNC.md` (MODE) and `docs/MODES.md` (frame payload bytes).

/// (index, name, payload bytes per frame)
const MODES: &[(i32, &str, usize)] = &[
    (0, "DATAC1", 510),
    (1, "DATAC3", 126),
    (3, "DATAC4", 54),
    (7, "DATAC15", 30),
    (9, "DATAC17", 1184),
    (10, "QAM16C2", 1183),
    (11, "MFSK", 98),
    (12, "MFSK500", 98),
];

/// Mercury's broadcast header (1 byte) plus payload-length prefix (2 bytes).
const BCAST_OVERHEAD: usize = 3;

pub fn is_runtime_mode(index: i32) -> bool {
    MODES.iter().any(|m| m.0 == index)
}

pub fn name(index: i32) -> Option<&'static str> {
    MODES.iter().find(|m| m.0 == index).map(|m| m.1)
}

/// Longest KISS payload (after the command byte) that fits one broadcast frame in this mode.
pub fn max_broadcast_payload(index: i32) -> Option<usize> {
    MODES.iter().find(|m| m.0 == index).map(|m| m.2 - BCAST_OVERHEAD)
}

pub fn list() -> String {
    MODES.iter().map(|m| format!("{} {}", m.0, m.1)).collect::<Vec<_>>().join(", ")
}

/// Splits a byte stream into KISS frames and reports each complete frame's command byte and
/// unescaped payload length. Keeps partial frames across calls.
#[derive(Default)]
pub struct KissMeter {
    in_frame: bool,
    esc: bool,
    len: usize,
    cmd: Option<u8>,
}

impl KissMeter {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<(u8, usize)> {
        const FEND: u8 = 0xC0;
        const FESC: u8 = 0xDB;
        let mut done = Vec::new();
        for &b in bytes {
            if b == FEND {
                if let (true, Some(cmd)) = (self.in_frame, self.cmd) {
                    done.push((cmd, self.len));
                }
                self.in_frame = true;
                self.esc = false;
                self.len = 0;
                self.cmd = None;
                continue;
            }
            if !self.in_frame {
                continue;
            }
            if b == FESC && !self.esc {
                self.esc = true;
                continue;
            }
            self.esc = false;
            if self.cmd.is_none() {
                self.cmd = Some(b);
            } else {
                self.len += 1;
            }
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mfsk500_fits_95_bytes() {
        assert_eq!(max_broadcast_payload(12), Some(95));
        assert_eq!(name(12), Some("MFSK500"));
        assert!(!is_runtime_mode(8)); // DATAC16 is the control mode
    }

    #[test]
    fn kiss_frames_measured_across_reads() {
        let mut m = KissMeter::default();
        // VarAC's frame: 0x01, 16-byte AX.25 header, "Hi", with one escaped byte (DB DC = C0).
        let mut f = vec![0xC0, 0x01];
        f.extend([0x82, 0x98, 0x98, 0x40, 0x40, 0x40, 0x60, 0x9C, 0x60, 0x86, 0x82, 0x98, 0x98, 0x61, 0x03, 0xF0]);
        f.extend(b"Hi");
        f.extend([0xDB, 0xDC, 0xC0]);
        assert!(m.feed(&f[..10]).is_empty());
        assert_eq!(m.feed(&f[10..]), vec![(0x01, 19)]);
    }
}
