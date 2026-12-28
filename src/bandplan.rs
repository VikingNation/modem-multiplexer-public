//! The band plan on the About and Band plan pages: the Modem Multiplexer frequency plan for testing on 40 m and 20 m.
//!
//! The plan is `docs/modem-mux-frequency-plan.txt`, built into the program, in the format
//! VarAC's frequency list uses: one channel a line, `dial frequency|name`, for example
//! `14.114.350|20m - MUX Slot CF`. Lines starting with `#` are comments. The page shows the
//! chart (`docs/modem-mux-frequency-plan.png`) and a table for each band with the channel's
//! name, its dial frequency and its center frequency.

/// The plan, as VarAC and SafecomLink read it.
pub const PLAN_TXT: &str = include_str!("../docs/modem-mux-frequency-plan.txt");
/// The chart of the plan.
pub const PLAN_PNG: &[u8] = include_bytes!("../docs/modem-mux-frequency-plan.png");

/// Where the middle of the signal lands above the dial frequency (USB): the modems' audio is
/// centered at 1500 Hz.
pub const AUDIO_CENTER_HZ: u64 = 1500;

/// One channel of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// The band, as the name starts: `20m`, `40m`.
    pub band: String,
    /// The name without the band, for example `MUX Slot CF`.
    pub name: String,
    pub dial_hz: u64,
}

impl Channel {
    pub fn center_hz(&self) -> u64 {
        self.dial_hz + AUDIO_CENTER_HZ
    }
}

/// `14.113.600` (MHz.kHz.Hz, as VarAC writes it) → 14113600 Hz. A plain `14.1136` (MHz) works too.
pub fn parse_freq(s: &str) -> Option<u64> {
    let s = s.trim();
    let parts: Vec<&str> = s.split('.').collect();
    if parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let hz = match parts.as_slice() {
        [mhz, khz, hz] if khz.len() == 3 && hz.len() == 3 => {
            mhz.parse::<u64>().ok()? * 1_000_000 + khz.parse::<u64>().ok()? * 1000 + hz.parse::<u64>().ok()?
        }
        [mhz, frac] if frac.len() <= 6 => {
            mhz.parse::<u64>().ok()? * 1_000_000 + format!("{frac:0<6}").parse::<u64>().ok()?
        }
        [mhz] => mhz.parse::<u64>().ok()? * 1_000_000,
        _ => return None,
    };
    (hz > 0).then_some(hz)
}

/// 14113600 Hz → `14.113.600`.
pub fn format_freq(hz: u64) -> String {
    format!("{}.{:03}.{:03}", hz / 1_000_000, hz / 1000 % 1000, hz % 1000)
}

/// The channels of a plan, lowest first within each band. Lines that can't be read are left out.
pub fn parse(txt: &str) -> Vec<Channel> {
    let mut v: Vec<Channel> = txt
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (freq, label) = l.split_once('|')?;
            let dial_hz = parse_freq(freq)?;
            let label = label.trim();
            let (band, name) = match label.split_once(" - ") {
                Some((b, n)) => (b.trim().to_string(), n.trim().to_string()),
                None => (band_of(dial_hz), label.to_string()),
            };
            Some(Channel { band, name, dial_hz })
        })
        .collect();
    v.sort_by_key(|c| c.dial_hz);
    v
}

/// The band for a frequency, when the name doesn't say.
fn band_of(hz: u64) -> String {
    match hz / 1_000_000 {
        1 => "160m", 3 => "80m", 5 => "60m", 7 => "40m", 10 => "30m", 14 => "20m",
        18 => "17m", 21 => "15m", 24 => "12m", 28 | 29 => "10m", 50..=54 => "6m",
        _ => "other",
    }
    .to_string()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A table for each band, highest band first (20 m, then 40 m), as HTML.
pub fn tables_html(channels: &[Channel]) -> String {
    let mut bands: Vec<&str> = Vec::new();
    for c in channels {
        if !bands.contains(&c.band.as_str()) {
            bands.push(&c.band);
        }
    }
    // Shortest wavelength first: "20m" before "40m".
    bands.sort_by_key(|b| b.trim_end_matches('m').parse::<u32>().unwrap_or(u32::MAX));
    let mut out = String::new();
    for band in bands {
        let label = band.strip_suffix('m').map(|n| format!("{n} m")).unwrap_or_else(|| band.to_string());
        out.push_str(&format!(
            "<h3>{}</h3>\n<table>\n<thead><tr><th>Channel</th><th class=\"num\">Dial frequency (USB)</th><th class=\"num\">Center frequency</th></tr></thead>\n<tbody>\n",
            esc(&label)
        ));
        for c in channels.iter().filter(|c| c.band == band) {
            out.push_str(&format!(
                "<tr><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>\n",
                esc(&c.name),
                format_freq(c.dial_hz),
                format_freq(c.center_hz())
            ));
        }
        out.push_str("</tbody>\n</table>\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_varac_frequencies() {
        assert_eq!(parse_freq("14.113.600"), Some(14_113_600));
        assert_eq!(parse_freq("7.114.350"), Some(7_114_350));
        assert_eq!(parse_freq("7.11435"), Some(7_114_350));
        assert_eq!(parse_freq("14"), Some(14_000_000));
        assert_eq!(parse_freq("14.11.600"), None);
        assert_eq!(parse_freq("abc"), None);
        assert_eq!(parse_freq(""), None);
    }

    #[test]
    fn formats_like_varac() {
        assert_eq!(format_freq(14_115_850), "14.115.850");
        assert_eq!(format_freq(7_111_700), "7.111.700");
    }

    #[test]
    fn built_in_plan_has_four_channels_on_each_band() {
        let ch = parse(PLAN_TXT);
        assert_eq!(ch.iter().filter(|c| c.band == "20m").count(), 4);
        assert_eq!(ch.iter().filter(|c| c.band == "40m").count(), 4);
        let cf = ch.iter().find(|c| c.band == "20m" && c.name == "MUX Slot CF").unwrap();
        assert_eq!(cf.dial_hz, 14_115_400);
        assert_eq!(cf.center_hz(), 14_116_900);
        assert!(PLAN_PNG.starts_with(b"\x89PNG"));
    }

    #[test]
    fn tables_list_20m_first_lowest_channel_first() {
        let html = tables_html(&parse(PLAN_TXT));
        let (i20, i40) = (html.find("<h3>20 m</h3>").unwrap(), html.find("<h3>40 m</h3>").unwrap());
        assert!(i20 < i40);
        let w1 = html.find("14.112.500").unwrap();
        let up = html.find("14.116.150").unwrap();
        assert!(w1 < up && up < i40);
        assert!(html.contains("<td>Wide 1</td><td class=\"num\">7.112.500</td><td class=\"num\">7.114.000</td>"));
    }

    #[test]
    fn skips_comments_and_bad_lines_and_escapes_names() {
        let ch = parse("# comment\n\nnot a line\n7.1|<b>x</b>\n");
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].band, "40m");
        assert!(tables_html(&ch).contains("&lt;b&gt;x&lt;/b&gt;"));
    }
}
