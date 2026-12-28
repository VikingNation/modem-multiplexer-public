//! VarAC's CQs, beacons and broadcasts over ARDOP's FEC mode (`src/ardop.rs` drives it).
//!
//! ARDOP's host interface has nothing for them, but it can send data to everyone (`FECMODE`, the
//! data, `FECSEND TRUE`), and with `MONITOR TRUE` it passes on such data heard while it waits for
//! calls, all in `PROTOCOLMODE ARQ` (bench, ARDOP_Win 1.9.5.621, 2026-12-26). So the mux packs
//! VarAC's `CQFRAME` line or KISS frame into a message of its own, which the mux at the other
//! end turns back into the same line or frame.
//!
//! A message: `MAGIC`, type, length (2 bytes, big-endian), the content, CRC-16 (2 bytes) over the
//! type, length and content. ARDOP delivers it one FEC frame at a time; a frame it couldn't
//! decode is missing, which the length and the CRC show.

use crate::modes::KissSplitter;
use std::time::{Duration, Instant};

const MAGIC: [u8; 3] = [0xA5, b'M', b'X'];
const HEAD: usize = MAGIC.len() + 3;
/// The longest content accepted. VarAC's broadcasts are about 170 bytes.
const MAX_CONTENT: usize = 1000;
/// Longest wait for the next FEC frame of a message.
const FRAME_GAP: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// The words after `CQFRAME`: callsign with SSID, and bandwidth.
    Cq(String),
    /// A KISS frame's command byte and payload, unescaped.
    Kiss(Vec<u8>),
}

impl Message {
    /// `CQFRAME`'s words, or None if they aren't a callsign and a bandwidth.
    pub fn cq(args: &str) -> Option<Self> {
        let w: Vec<&str> = args.split_whitespace().collect();
        let call_ok = |c: &str| (3..=16).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'/'));
        match w[..] {
            [call, bw] if call_ok(call) && (3..=4).contains(&bw.len()) && bw.bytes().all(|b| b.is_ascii_digit()) => {
                Some(Self::Cq(format!("{call} {bw}")))
            }
            _ => None,
        }
    }

    /// One KISS frame as on the wire. None for a setting, which doesn't go on the air.
    pub fn kiss(raw: &[u8]) -> Option<Self> {
        let f = KissSplitter::default().feed(raw).into_iter().find(|f| f.data_len().is_some())?;
        let mut content = Vec::with_capacity(f.len + 1);
        let mut esc = false;
        for &b in &f.raw[1..f.raw.len() - 1] {
            if b == 0xDB && !esc {
                esc = true;
                continue;
            }
            content.push(match (esc, b) {
                (true, 0xDC) => 0xC0,
                (true, 0xDD) => 0xDB,
                _ => b,
            });
            esc = false;
        }
        (content.len() <= MAX_CONTENT).then_some(Self::Kiss(content))
    }

    pub fn pack(&self) -> Vec<u8> {
        let (kind, content) = match self {
            Self::Cq(s) => (b'C', s.as_bytes()),
            Self::Kiss(b) => (b'K', &b[..]),
        };
        let mut v = MAGIC.to_vec();
        v.push(kind);
        v.extend_from_slice(&(content.len() as u16).to_be_bytes());
        v.extend_from_slice(content);
        let crc = crc16(&v[MAGIC.len()..]);
        v.extend_from_slice(&crc.to_be_bytes());
        v
    }

    fn unpack(kind: u8, content: &[u8]) -> Option<Self> {
        match kind {
            b'C' => Self::cq(std::str::from_utf8(content).ok()?),
            b'K' if content.len() > 1 => Some(Self::Kiss(content.to_vec())),
            _ => None,
        }
    }
}

/// A KISS frame for the wire: escaped, FEND at both ends.
pub fn kiss_wire(content: &[u8]) -> Vec<u8> {
    let mut v = vec![0xC0];
    for &b in content {
        match b {
            0xC0 => v.extend([0xDB, 0xDC]),
            0xDB => v.extend([0xDB, 0xDD]),
            _ => v.push(b),
        }
    }
    v.push(0xC0);
    v
}

/// CRC-16/CCITT-FALSE.
fn crc16(b: &[u8]) -> u16 {
    b.iter().fold(0xFFFF, |mut crc, &x| {
        crc ^= u16::from(x) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
        crc
    })
}

/// Puts messages together from the FEC frames ARDOP delivers.
#[derive(Debug, Default)]
pub struct Reassembler {
    buf: Vec<u8>,
    last: Option<Instant>,
}

impl Reassembler {
    /// One FEC frame's data. `Ok(None)`: more to come. `Err`: why it was dropped.
    pub fn feed(&mut self, data: &[u8], now: Instant) -> Result<Option<Message>, String> {
        if self.last.is_some_and(|t| now.saturating_duration_since(t) > FRAME_GAP) {
            self.buf.clear();
        }
        self.last = Some(now);
        // A new message starts at the start of a frame; what was left of the old one is lost.
        if data.starts_with(&MAGIC) {
            self.buf.clear();
        } else if self.buf.is_empty() {
            return Err(format!("ARDOP broadcast ({} bytes) isn't from a Modem Multiplexer, or its start was missed", data.len()));
        }
        self.buf.extend_from_slice(data);
        if self.buf.len() < HEAD {
            return Ok(None);
        }
        let len = u16::from_be_bytes([self.buf[4], self.buf[5]]) as usize;
        if len > MAX_CONTENT {
            self.buf.clear();
            return Err(format!("ARDOP broadcast with a bad length ({len}): dropped"));
        }
        let end = HEAD + len;
        if self.buf.len() < end + 2 {
            return Ok(None);
        }
        let b = std::mem::take(&mut self.buf);
        if crc16(&b[MAGIC.len()..end]) != u16::from_be_bytes([b[end], b[end + 1]]) {
            return Err("ARDOP broadcast damaged (part of it wasn't decoded): dropped".into());
        }
        Message::unpack(b[3], &b[HEAD..end]).map(Some).ok_or_else(|| "ARDOP broadcast not understood: dropped".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long() -> Message {
        Message::Kiss([0x01].into_iter().chain((0..=255).chain([0xC0, 0xDB, 0xDC])).collect())
    }

    #[test]
    fn messages_come_back_the_same() {
        let now = Instant::now();
        assert_eq!(crc16(b"123456789"), 0x29B1);
        for m in [Message::cq("N1CALL-9 500").unwrap(), long()] {
            for size in [32, 64, 128] {
                let mut r = Reassembler::default();
                let got: Vec<_> = m.pack().chunks(size).filter_map(|c| r.feed(c, now).unwrap()).collect();
                assert_eq!(got, std::slice::from_ref(&m), "{size}");
            }
        }
        // A CQ fits ARDOP's smallest frame, even with a long callsign.
        assert!(Message::cq("VP2E/N1CALL-12 2300").unwrap().pack().len() <= 32);
    }

    #[test]
    fn kiss_escapes_are_undone_and_made_again() {
        let wire = [0xC0, 0x01, b'a', 0xDB, 0xDC, 0xDB, 0xDD, b'b', 0xC0];
        let Some(Message::Kiss(c)) = Message::kiss(&wire) else { panic!() };
        assert_eq!(c, [0x01, b'a', 0xC0, 0xDB, b'b']);
        assert_eq!(kiss_wire(&c), wire);
        // Settings (TXDELAY) don't go on the air.
        assert_eq!(Message::kiss(&[0xC0, 0x01, 0x20, 0xC0]), None);
    }

    #[test]
    fn missing_damaged_and_foreign_data_is_dropped() {
        let now = Instant::now();
        let p = long().pack();
        let mut r = Reassembler::default();
        // The middle frame was lost: the next message still comes through.
        assert_eq!(r.feed(&p[..128], now), Ok(None));
        assert_eq!(r.feed(&p[256..], now), Ok(None));
        assert_eq!(r.feed(&Message::cq("N0CALL-1 500").unwrap().pack(), now), Ok(Message::cq("N0CALL-1 500")));
        // One wrong byte.
        let mut q = Message::cq("N0CALL-1 500").unwrap().pack();
        q[8] ^= 1;
        assert!(r.feed(&q, now).is_err());
        // Another program's broadcast, and the end of a message whose start came long ago.
        assert!(r.feed(b"QST de N0CALL", now).is_err());
        assert_eq!(r.feed(&p[..128], now), Ok(None));
        assert!(r.feed(&p[128..], now + Duration::from_secs(60)).is_err());
        // Nothing but a callsign and a bandwidth reaches VarAC's command port.
        for bad in ["N1CALL", "N1CALL 500 X", "N1\rCALL 500", "N1CALL 5a0", ""] {
            assert_eq!(Message::cq(bad), None, "{bad:?}");
        }
    }
}
