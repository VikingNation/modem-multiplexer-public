//! F2: remove Mercury's 0x00 keepalive from the data port without touching VarAC's data.
//!
//! VarAC's data port carries length-prefixed messages: a decimal length, a space, then the
//! text (`15 de N0CALL <R+08>`, `0 `). The length counts UTF-16 code units, not bytes (baseline
//! C7/C9, 2026-11-22): `2 😀` is 4 bytes of UTF-8 with length 2, and `é` or `—` count 1. A keepalive 0x00 is dropped when it arrives
//! where the next length digit is expected. Inside a message every byte passes, except
//! (optionally) a 0x00 that arrives alone in its own read after a long silence, which is the
//! keepalive signature. If the stream stops looking like VarAC framing, the filter falls back
//! to the lone-read rule only.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Expecting the length digits of the next message. `digits` counted so far.
    Boundary { len: u64, digits: u8 },
    /// Inside a message body: UTF-16 units still to come, and UTF-8 continuation bytes still
    /// owed by the current character.
    Body { remaining: u64, cont: u8 },
    /// Framing not recognised; only the lone-read rule applies.
    Unframed,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FilterResult {
    pub bytes: Vec<u8>,
    pub keepalives_removed: usize,
    /// Set when the stream stopped matching VarAC's framing (the offending byte).
    pub framing_lost: Option<u8>,
}

#[derive(Debug, Clone)]
pub struct DataFilter {
    state: State,
    last_read: Option<Instant>,
    quiet: Duration,
    lone_in_message: bool,
    enabled: bool,
}

const MAX_DIGITS: u8 = 7;

impl DataFilter {
    pub fn new(enabled: bool, quiet: Duration, lone_in_message: bool) -> Self {
        Self {
            state: State::Boundary { len: 0, digits: 0 },
            last_read: None,
            quiet,
            lone_in_message,
            enabled,
        }
    }

    /// Back to a message boundary (new session).
    pub fn reset(&mut self) {
        self.state = State::Boundary { len: 0, digits: 0 };
    }

    pub fn is_framed(&self) -> bool {
        self.state != State::Unframed
    }

    /// Filter one read from Mercury's data port.
    pub fn filter(&mut self, now: Instant, input: &[u8]) -> FilterResult {
        let mut res = FilterResult::default();
        let quiet_before = self.last_read.is_none_or(|t| now.duration_since(t) >= self.quiet);
        self.last_read = Some(now);

        if !self.enabled {
            res.bytes = input.to_vec();
            return res;
        }

        // Lone 0x00 after silence: the keepalive signature, wherever it lands.
        let lone = input == [0u8] && quiet_before;
        if lone {
            let at_boundary = matches!(self.state, State::Boundary { digits: 0, .. });
            if at_boundary || self.lone_in_message || self.state == State::Unframed {
                res.keepalives_removed = 1;
                return res;
            }
        }

        res.bytes.reserve(input.len());
        for &b in input {
            match self.state {
                State::Unframed => res.bytes.push(b),
                State::Body { remaining, cont } => {
                    res.bytes.push(b);
                    let (remaining, cont) = if cont > 0 {
                        (remaining, cont - 1)
                    } else {
                        let (units, cont) = utf8_lead(b);
                        (remaining.saturating_sub(units), cont)
                    };
                    self.state = if remaining == 0 && cont == 0 {
                        State::Boundary { len: 0, digits: 0 }
                    } else {
                        State::Body { remaining, cont }
                    };
                }
                State::Boundary { len, digits } => {
                    if b == 0 && digits == 0 {
                        res.keepalives_removed += 1;
                    } else if b.is_ascii_digit() && digits < MAX_DIGITS {
                        res.bytes.push(b);
                        self.state =
                            State::Boundary { len: len * 10 + u64::from(b - b'0'), digits: digits + 1 };
                    } else if b == b' ' && digits > 0 {
                        res.bytes.push(b);
                        self.state = if len == 0 {
                            State::Boundary { len: 0, digits: 0 }
                        } else {
                            State::Body { remaining: len, cont: 0 }
                        };
                    } else {
                        res.bytes.push(b);
                        res.framing_lost = Some(b);
                        self.state = State::Unframed;
                    }
                }
            }
        }
        res
    }
}

/// For a byte that starts a UTF-8 character: how many UTF-16 units the character takes, and
/// how many continuation bytes follow. A stray continuation byte counts as one unit.
fn utf8_lead(b: u8) -> (u64, u8) {
    match b {
        0xF0..=0xF7 => (2, 3),
        0xE0..=0xEF => (1, 2),
        0xC0..=0xDF => (1, 1),
        _ => (1, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f() -> DataFilter {
        DataFilter::new(true, Duration::from_secs(25), true)
    }

    #[test]
    fn keepalive_at_boundary_removed() {
        let mut d = f();
        let t = Instant::now();
        let r = d.filter(t, &[0]);
        assert!(r.bytes.is_empty());
        assert_eq!(r.keepalives_removed, 1);
        let r = d.filter(t + Duration::from_millis(400), b"4 &IT&");
        assert_eq!(r.bytes, b"4 &IT&");
        assert_eq!(r.keepalives_removed, 0);
    }

    #[test]
    fn keepalive_in_same_read_before_message() {
        let mut d = f();
        let r = d.filter(Instant::now(), b"\x004 &IT&\x00");
        assert_eq!(r.bytes, b"4 &IT&");
        assert_eq!(r.keepalives_removed, 2);
    }

    #[test]
    fn binary_zero_inside_message_kept() {
        let mut d = f();
        let t = Instant::now();
        let r = d.filter(t, b"5 a\x00b\x00c3 xyz");
        assert_eq!(r.bytes, b"5 a\x00b\x00c3 xyz");
        assert_eq!(r.keepalives_removed, 0);
        assert!(d.is_framed());
    }

    #[test]
    fn message_split_across_reads() {
        let mut d = f();
        let t = Instant::now();
        let a = d.filter(t, b"47 This is a test.  -15.1 dB");
        let b = d.filter(t + Duration::from_secs(1), b" on each channel strip");
        let c = d.filter(t + Duration::from_secs(2), &[0, b'0', b' ']);
        assert_eq!([a.bytes, b.bytes, c.bytes].concat(), b"47 This is a test.  -15.1 dB on each channel strip0 ");
        assert_eq!(c.keepalives_removed, 1);
    }

    #[test]
    fn lone_zero_mid_message_after_silence() {
        let mut d = f();
        let t = Instant::now();
        d.filter(t, b"10 hello");
        let r = d.filter(t + Duration::from_secs(30), &[0]);
        assert!(r.bytes.is_empty());
        // A quick lone zero inside a message is data.
        let r = d.filter(t + Duration::from_secs(31), &[0]);
        assert_eq!(r.bytes, [0]);
        let r = d.filter(t + Duration::from_secs(32), b"worl");
        assert_eq!(r.bytes, b"worl");
        let r = d.filter(t + Duration::from_secs(33), b"2 ok");
        assert_eq!(r.bytes, b"2 ok");
        assert!(d.is_framed());
    }

    #[test]
    fn unframed_falls_back_to_lone_rule() {
        let mut d = f();
        let t = Instant::now();
        let r = d.filter(t, b"hello\x00");
        assert_eq!(r.framing_lost, Some(b'h'));
        assert_eq!(r.bytes, b"hello\x00");
        let r = d.filter(t + Duration::from_secs(40), &[0]);
        assert!(r.bytes.is_empty());
    }

    #[test]
    fn length_counts_utf16_units() {
        // From the baseline logs: emoji = 2 units (4 bytes), é = 1 unit (2 bytes),
        // em dash = 1 unit (3 bytes). A keepalive after each must still be found.
        let mut d = f();
        let msg = "2 😀\u{0}2 (é\u{0}3 a—b\u{0}4 &IT&";
        let r = d.filter(Instant::now(), msg.as_bytes());
        assert_eq!(r.bytes, "2 😀2 (é3 a—b4 &IT&".as_bytes());
        assert_eq!(r.keepalives_removed, 3);
        assert!(d.is_framed());
    }

    #[test]
    fn utf8_split_across_reads() {
        let mut d = f();
        let t = Instant::now();
        let all = "2 😀".as_bytes();
        d.filter(t, &all[..4]);
        let r = d.filter(t + Duration::from_millis(100), &[&all[4..], b"\x00"].concat());
        assert_eq!(r.keepalives_removed, 1);
        assert!(d.is_framed());
    }

    #[test]
    fn disabled_passes_everything() {
        let mut d = DataFilter::new(false, Duration::from_secs(25), true);
        assert_eq!(d.filter(Instant::now(), &[0]).bytes, [0]);
    }
}
