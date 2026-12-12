//! F7: parse Mercury's `BITRATE (3) 321 BPS` and format VARA's `BITRATE (3)  321 bps TX`.

use crate::config::LevelMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bitrate {
    pub level: u32,
    pub rate: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Rx,
    Tx,
}

/// Parse a BITRATE line that has no RX/TX suffix. Returns None for anything else,
/// including lines already in VARA's format, so those pass through untouched.
pub fn parse(line: &str) -> Option<Bitrate> {
    let rest = line.strip_prefix("BITRATE")?.trim_start();
    let rest = rest.strip_prefix('(')?;
    let close = rest.find(')')?;
    let level = rest[..close].trim().parse().ok()?;
    let mut words = rest[close + 1..].split_whitespace();
    let rate = words.next()?.parse().ok()?;
    if !words.next()?.eq_ignore_ascii_case("bps") {
        return None;
    }
    if words.next().is_some() {
        return None; // already has a direction or something we don't understand
    }
    Some(Bitrate { level, rate })
}

pub fn map_level(level: u32, map: LevelMap) -> u32 {
    match map {
        LevelMap::Mercury => level,
        LevelMap::Vara => match level {
            103 => 1,
            15 => 2,
            4 => 3,
            3 => 4,
            other => other, // 16 (30 BPS) is only used for calls
        },
    }
}

pub fn format(br: Bitrate, dir: Dir, map: LevelMap) -> String {
    let d = match dir {
        Dir::Rx => "RX",
        Dir::Tx => "TX",
    };
    format!("BITRATE ({})  {} bps {}", map_level(br.level, map), br.rate, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mercury() {
        assert_eq!(parse("BITRATE (3) 321 BPS"), Some(Bitrate { level: 3, rate: 321 }));
        assert_eq!(parse("BITRATE (103) 31 BPS"), Some(Bitrate { level: 103, rate: 31 }));
    }

    #[test]
    fn leaves_vara_alone() {
        assert_eq!(parse("BITRATE (6)  270 bps TX"), None);
        assert_eq!(parse("BUFFER 0"), None);
        assert_eq!(parse("BITRATE garbage"), None);
    }

    #[test]
    fn formats_like_vara() {
        let br = Bitrate { level: 3, rate: 321 };
        assert_eq!(format(br, Dir::Tx, LevelMap::Mercury), "BITRATE (3)  321 bps TX");
        assert_eq!(format(br, Dir::Rx, LevelMap::Vara), "BITRATE (4)  321 bps RX");
        let call = Bitrate { level: 16, rate: 30 };
        assert_eq!(format(call, Dir::Tx, LevelMap::Vara), "BITRATE (16)  30 bps TX");
    }
}
