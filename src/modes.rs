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

/// One KISS frame as it goes on the wire, with its FEND at both ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KissFrame {
    pub raw: Vec<u8>,
    /// The byte after the opening FEND: port (high half) and command.
    pub cmd: u8,
    /// Payload bytes after the command byte, unescaped.
    pub len: usize,
}

impl KissFrame {
    /// K4: the length of what goes on the air, or None for a setting or an unknown command.
    /// 0x00 is KISS data, 0x01 VARA's AX.25 and 0x02 VARA's plain data; 0x01 and 0x02 with one
    /// byte are the KISS settings TXDELAY and P. 0x0C is ACKMODE: two bytes of number, then the frame.
    pub fn data_len(&self) -> Option<usize> {
        match self.cmd {
            0x00 if self.len > 0 => Some(self.len),
            0x01 | 0x02 if self.len > 1 => Some(self.len),
            0x0C if self.len > 2 => Some(self.len - 2),
            _ => None,
        }
    }
}

/// Longest frame collected; a stream without an end marker isn't kept beyond this.
const KISS_FRAME_MAX: usize = 64 * 1024;

/// Splits a byte stream into whole KISS frames. Keeps a partial frame across calls. Bytes before
/// the first FEND belong to no frame and are dropped.
#[derive(Default)]
pub struct KissSplitter {
    in_frame: bool,
    esc: bool,
    len: usize,
    cmd: Option<u8>,
    raw: Vec<u8>,
}

impl KissSplitter {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<KissFrame> {
        const FEND: u8 = 0xC0;
        const FESC: u8 = 0xDB;
        let mut done = Vec::new();
        for &b in bytes {
            if b == FEND {
                if let (true, Some(cmd)) = (self.in_frame, self.cmd) {
                    let mut raw = std::mem::take(&mut self.raw);
                    raw.push(FEND);
                    done.push(KissFrame { raw, cmd, len: self.len });
                }
                // The end of one frame may also be the start of the next.
                *self = Self { in_frame: true, raw: vec![FEND], ..Self::default() };
                continue;
            }
            if !self.in_frame {
                continue;
            }
            if self.raw.len() >= KISS_FRAME_MAX {
                *self = Self::default();
                continue;
            }
            self.raw.push(b);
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
        let mut m = KissSplitter::default();
        // VarAC's frame: 0x01, 16-byte AX.25 header, "Hi", with one escaped byte (DB DC = C0).
        let mut f = vec![0xC0, 0x01];
        f.extend([0x82, 0x98, 0x98, 0x40, 0x40, 0x40, 0x60, 0x9C, 0x60, 0x86, 0x82, 0x98, 0x98, 0x61, 0x03, 0xF0]);
        f.extend(b"Hi");
        f.extend([0xDB, 0xDC, 0xC0]);
        assert!(m.feed(&f[..10]).is_empty());
        assert_eq!(m.feed(&f[10..]), vec![KissFrame { raw: f.clone(), cmd: 0x01, len: 19 }]);
    }

    #[test]
    fn k4_several_frames_in_one_read_and_a_shared_fend() {
        let raws = |v: Vec<KissFrame>| v.into_iter().map(|f| f.raw).collect::<Vec<_>>();
        let mut m = KissSplitter::default();
        let two = m.feed(b"junk\xC0\x00a\xC0\xC0\x01bc\xC0\xC0\x02d");
        assert_eq!(raws(two), [b"\xC0\x00a\xC0".to_vec(), b"\xC0\x01bc\xC0".to_vec()]);
        assert_eq!(raws(m.feed(b"e\xC0")), [b"\xC0\x02de\xC0".to_vec()], "the rest of the third");
        // One FEND between two frames.
        let mut m = KissSplitter::default();
        assert_eq!(raws(m.feed(b"\xC0\x00a\xC0\x00b\xC0")), [b"\xC0\x00a\xC0".to_vec(), b"\xC0\x00b\xC0".to_vec()]);
        // Cut at every place.
        let f = b"\xC0\x00a\xDB\xDCb\xC0";
        for n in 1..f.len() {
            let mut m = KissSplitter::default();
            assert!(m.feed(&f[..n]).is_empty());
            assert_eq!(m.feed(&f[n..]), [KissFrame { raw: f.to_vec(), cmd: 0, len: 3 }], "cut at {n}");
        }
    }

    #[test]
    fn k4_settings_and_frames_told_apart() {
        let len = |b: &[u8]| {
            let raw = [&[0xC0][..], b, &[0xC0]].concat();
            KissSplitter::default().feed(&raw)[0].data_len()
        };
        for setting in [&[0x01, 50][..], &[0x02, 63], &[0x03, 10], &[0x04, 1], &[0x05, 0], &[0x06, 1, 2], &[0xFF], &[0x00], &[0x0C, 1, 2]] {
            assert_eq!(len(setting), None, "{setting:?}");
        }
        assert_eq!(len(b"\x00x"), Some(1));
        assert_eq!(len(b"\x01xy"), Some(2));
        assert_eq!(len(b"\x02xy"), Some(2));
        assert_eq!(len(b"\x0C\x01\x02xyz"), Some(3), "without ACKMODE's number");
    }
}
