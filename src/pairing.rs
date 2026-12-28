//! Paired phones: which other devices may control the multiplexer, besides its own PC.
//!
//! On the PC, `new_code` makes a one-time code (shown as a QR code, and to type). A phone that
//! sends it back gets a long random token of its own in a cookie, and `webguard` looks the token
//! up on every request. The code is only ever in memory. The file next to the configuration
//! (`mux.toml` -> `mux.phones.json`) holds a SHA-256 of each token, never the token.
//!
//! Neither codes nor tokens may be logged or put in an event.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::warn;

/// How long a code can be used.
pub const CODE_LIFE: Duration = Duration::from_secs(5 * 60);
/// Wrong codes from one address before that address is refused, and from all before the code ends.
const WRONG_PER_ADDRESS: u32 = 5;
const WRONG_IN_ALL: u32 = 10;
/// A phone not seen for this long must be paired again.
const UNUSED_SECS: f64 = 90.0 * 86400.0;
/// How often "last seen" is written to the file (it is always current in memory).
const SAVE_SEEN_SECS: f64 = 3600.0;
const MAX_PHONES: usize = 20;
const NAME_CHARS: usize = 40;

/// 32 characters, so each is 5 random bits: no I, L, O or U to misread.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 40 bits. At most `WRONG_IN_ALL` guesses are possible, so a guess succeeds 1 time in 10^11.
const CODE_LEN: usize = 8;

const COOKIE: &str = "mux-phone";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Phone {
    id: String,
    name: String,
    added: f64,
    last_seen: f64,
    /// SHA-256 of the token, in hex.
    token_sha256: String,
}

/// A paired phone, as shown on the PC and as attached to its requests.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PhoneInfo {
    pub id: String,
    pub name: String,
    pub added: f64,
    pub last_seen: f64,
}

impl Phone {
    fn info(&self) -> PhoneInfo {
        PhoneInfo { id: self.id.clone(), name: self.name.clone(), added: self.added, last_seen: self.last_seen }
    }
}

struct Code {
    text: String,
    expires: Instant,
    wrong: HashMap<IpAddr, u32>,
}

/// What became of the last code, for the PC's page.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum CodeState {
    None,
    Active { seconds_left: u64 },
    Paired { name: String },
    Expired,
    TooManyTries,
}

#[derive(Debug, PartialEq)]
pub enum PairError {
    /// Not 8 characters: not a guess, so it isn't counted.
    Malformed,
    /// Wrong, used, expired or no code at all: the phone isn't told which.
    Refused,
    TooManyPhones,
    NotSaved,
}

impl PairError {
    pub fn text(&self) -> &'static str {
        match self {
            PairError::Malformed => "the code has 8 letters and digits",
            PairError::Refused => "that code doesn't work: it may be mistyped, used already or too old. Make a new one on the multiplexer's PC",
            PairError::TooManyPhones => "too many phones are paired: remove one on the multiplexer's PC first",
            PairError::NotSaved => "the multiplexer couldn't save this phone, so it wasn't added. The reason is in its console window",
        }
    }
}

struct Inner {
    phones: Vec<Phone>,
    /// When each phone's "last seen" was last written, by id.
    saved_seen: HashMap<String, f64>,
    code: Option<Code>,
    ended: CodeState,
    /// This run of the mux has ended: the file belongs to the next one.
    over: bool,
}

pub struct Phones {
    path: PathBuf,
    inner: Mutex<Inner>,
}

impl Phones {
    /// The file that goes with this configuration file.
    pub fn path_for(config: &Path) -> PathBuf {
        config.with_extension("phones.json")
    }

    /// The paired phones. A file that can't be read means none: no phone gets in by mistake.
    pub fn load(path: PathBuf) -> Self {
        let read = match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str::<Vec<Phone>>(&s).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        };
        let phones = read.unwrap_or_else(|e| {
            warn!("paired phones: can't read {} ({e}); no phone may control the mux until it is paired again", path.display());
            Vec::new()
        });
        let saved_seen = phones.iter().map(|p| (p.id.clone(), p.last_seen)).collect();
        Self { path, inner: Mutex::new(Inner { phones, saved_seen, code: None, ended: CodeState::None, over: false }) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Written to a temporary file first, then renamed, so a crash never leaves half a file.
    fn save(&self, s: &mut Inner) -> Result<()> {
        anyhow::ensure!(!s.over, "the multiplexer has started again");
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&s.phones)? + "\n").with_context(|| format!("cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).with_context(|| format!("cannot replace {}", self.path.display()))?;
        s.saved_seen = s.phones.iter().map(|p| (p.id.clone(), p.last_seen)).collect();
        Ok(())
    }

    /// The mux is starting again. Nobody is let in by this list any more, and it is never written
    /// over the next run's: a phone removed there would be back.
    pub fn end(&self) {
        let mut s = self.lock();
        s.over = true;
        s.phones.clear();
        s.code = None;
    }

    /// A new one-time code; the one before stops working.
    pub fn new_code(&self, now: Instant) -> Result<String> {
        let text: String = random::<CODE_LEN>()?.iter().map(|b| ALPHABET[usize::from(b % 32)] as char).collect();
        let mut s = self.lock();
        s.code = Some(Code { text: text.clone(), expires: now + CODE_LIFE, wrong: HashMap::new() });
        s.ended = CodeState::None;
        Ok(text)
    }

    pub fn cancel_code(&self) {
        let mut s = self.lock();
        if s.code.take().is_some() {
            s.ended = CodeState::None;
        }
    }

    pub fn code_state(&self, now: Instant) -> CodeState {
        let mut s = self.lock();
        s.expire(now);
        match &s.code {
            Some(c) => CodeState::Active { seconds_left: (c.expires - now).as_secs() },
            None => s.ended.clone(),
        }
    }

    /// Pair a phone with the code it sent. `again`: the paired phone that asks, whose old entry
    /// goes. Returns its token, which is kept nowhere here.
    pub fn pair(&self, now: Instant, unix: f64, peer: IpAddr, code: &str, name: &str, again: Option<&str>) -> Result<(String, PhoneInfo), PairError> {
        let typed = normalise(code);
        if typed.len() != CODE_LEN {
            return Err(PairError::Malformed);
        }
        let mut s = self.lock();
        s.expire(now);
        let Some(c) = &mut s.code else { return Err(PairError::Refused) };
        if c.wrong.get(&peer).is_some_and(|n| *n >= WRONG_PER_ADDRESS) {
            return Err(PairError::Refused);
        }
        if !same(typed.as_bytes(), c.text.as_bytes()) {
            *c.wrong.entry(peer).or_default() += 1;
            let all: u32 = c.wrong.values().sum();
            warn!("a wrong pairing code came from {peer} ({all} of {WRONG_IN_ALL})");
            if all >= WRONG_IN_ALL {
                s.code = None;
                s.ended = CodeState::TooManyTries;
            }
            return Err(PairError::Refused);
        }
        if s.phones.iter().filter(|p| Some(p.id.as_str()) != again).count() >= MAX_PHONES {
            return Err(PairError::TooManyPhones);
        }
        s.code = None; // used, whatever happens next
        s.ended = CodeState::None;
        let not_saved = |e: anyhow::Error| {
            warn!("phone not paired: {e:#}");
            PairError::NotSaved
        };
        let token = hex(&random::<32>().map_err(not_saved)?);
        let id = hex(&random::<8>().map_err(not_saved)?);
        let before = s.phones.clone();
        s.phones.retain(|p| Some(p.id.as_str()) != again);
        let phone = Phone { id, name: clean_name(name), added: unix, last_seen: unix, token_sha256: hash(&token) };
        let info = phone.info();
        s.phones.push(phone);
        if let Err(e) = self.save(&mut s) {
            s.phones = before;
            return Err(not_saved(e));
        }
        s.ended = CodeState::Paired { name: info.name.clone() };
        Ok((token, info))
    }

    /// The phone this token belongs to, now seen. Asked for on every request.
    pub fn find(&self, token: &str, unix: f64) -> Option<PhoneInfo> {
        if token.len() != 64 {
            return None;
        }
        let h = hash(token);
        let mut s = self.lock();
        // All of them, always: how long it takes says nothing about which one is near.
        let i = s.phones.iter().enumerate().fold(None, |hit, (i, p)| if same(p.token_sha256.as_bytes(), h.as_bytes()) { Some(i) } else { hit })?;
        if unix - s.phones[i].last_seen > UNUSED_SECS {
            let p = s.phones.remove(i);
            warn!("phone {:?} wasn't used for 90 days: it must be paired again", p.name);
            if let Err(e) = self.save(&mut s) {
                warn!("paired phones: {e:#}");
            }
            return None;
        }
        s.phones[i].last_seen = unix;
        let info = s.phones[i].info();
        if unix - s.saved_seen.get(&info.id).copied().unwrap_or(0.0) > SAVE_SEEN_SECS {
            // Only the time: try again in an hour if it can't be written.
            s.saved_seen.insert(info.id.clone(), unix);
            if let Err(e) = self.save(&mut s) {
                warn!("paired phones: {e:#}");
            }
        }
        Some(info)
    }

    /// Is there anybody to let in: a paired phone, or a code that one may use now?
    pub fn wanted(&self, now: Instant, unix: f64) -> bool {
        let mut s = self.lock();
        s.expire(now);
        s.code.is_some() || s.phones.iter().any(|p| unix - p.last_seen <= UNUSED_SECS)
    }

    pub fn list(&self) -> Vec<PhoneInfo> {
        self.lock().phones.iter().map(Phone::info).collect()
    }

    /// Remove one phone (`Some(id)`) or all of them. They are out at once, even if the file
    /// can't be written (the error: they would be back after a restart). Returns their names.
    pub fn remove(&self, id: Option<&str>) -> Result<Vec<String>> {
        let mut s = self.lock();
        let (gone, kept): (Vec<Phone>, Vec<Phone>) = s.phones.drain(..).partition(|p| id.is_none_or(|id| p.id == id));
        s.phones = kept;
        if !gone.is_empty() {
            self.save(&mut s).context("removed for now, but they would be back after a restart")?;
        }
        Ok(gone.into_iter().map(|p| p.name).collect())
    }
}

impl Inner {
    fn expire(&mut self, now: Instant) {
        if self.code.as_ref().is_some_and(|c| now >= c.expires) {
            self.code = None;
            self.ended = CodeState::Expired;
        }
    }
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("Windows gave no random numbers: {e}"))?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Equal, in a time that doesn't depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |d, (x, y)| d | std::hint::black_box(x ^ y))) == 0
}

/// A typed code: any case, with or without its dash, and the usual misreadings.
fn normalise(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .take(CODE_LEN + 1)
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect()
}

/// A name to show: one line, not long, and without the quotes events put around it.
fn clean_name(name: &str) -> String {
    let one_line: String = name.chars().map(|c| if c.is_control() || matches!(c, '“' | '”') { ' ' } else { c }).collect();
    let short: String = one_line.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_CHARS).collect();
    if short.trim().is_empty() { "Phone".into() } else { short.trim().into() }
}

/// How events name a phone.
pub fn in_event(name: &str) -> String {
    format!("phone “{name}”")
}

/// An event's text for other devices: a phone's name is for the PC only.
pub fn without_names(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find("phone “") {
        let Some(end) = rest[at..].find('”') else { break };
        out += &rest[..at];
        out += "a phone";
        rest = &rest[at + end + '”'.len_utf8()..];
    }
    out + rest
}

/// The cookie with a phone's token. Not `Secure`: the pages are plain http. Browsers keep a
/// cookie for 400 days at most; it is sent again each time the phone opens the status page.
pub fn cookie(token: &str) -> String {
    format!("{COOKIE}={token}; Path=/; Max-Age=34560000; HttpOnly; SameSite=Strict")
}

/// The tokens in a `Cookie` header (one, unless something else made another).
pub fn tokens(header: &str) -> impl Iterator<Item = &str> {
    header.split(';').filter_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('=')).take(3)
}

/// `text` as a QR code: an SVG drawn here, black on white with the quiet edge scanners need.
pub fn qr_svg(text: &str) -> Result<String> {
    let qr = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).map_err(|e| anyhow::anyhow!("no QR code: {e:?}"))?;
    let n = qr.size();
    let mut path = String::new();
    for y in 0..n {
        for x in (0..n).filter(|x| qr.get_module(*x, y)) {
            path += &format!("M{},{}h1v1h-1z", x + 4, y + 4);
        }
    }
    let size = n + 8;
    Ok(format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {size} {size}\" shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"QR code to pair a phone\"><path fill=\"#fff\" d=\"M0,0h{size}v{size}h-{size}z\"/><path fill=\"#000\" d=\"{path}\"/></svg>"))
}

// ---- the address a phone can open ----

/// An address for the phone, and what kind of network it is on.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Address {
    pub url: String,
    /// "tailscale", "private" (a home network) or "name" (from `allowed_hosts` or `listen`).
    pub kind: &'static str,
}

/// Where a phone can reach the pages, or why it can't.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reach {
    pub addresses: Vec<Address>,
    /// "off" (both networks are switched off) or "no-network" (this PC has no address on one
    /// that is on).
    pub problem: Option<&'static str>,
}

pub fn is_tailscale(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64,
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// Not an internet address: this PC, a home network, or a VPN such as Tailscale.
pub fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local() || is_tailscale(ip),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

fn url(host: &str, port: u16) -> String {
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    format!("http://{host}:{port}/")
}

/// `host` and `port` from `[web] listen`, `bound` the address it was opened on (None: it
/// wasn't), `names` from `allowed_hosts`, `mine` this PC's addresses (for a `listen` on every
/// address), `nets` those on the networks that are on, `on` whether an address's network is.
pub fn reach(host: &str, port: u16, bound: Option<IpAddr>, names: &[String], mine: &[IpAddr], nets: &[IpAddr], on: impl Fn(IpAddr) -> bool) -> Reach {
    let mut usable: Vec<IpAddr> = mine.iter().map(|ip| ip.to_canonical()).filter(|ip| is_private(*ip) && !ip.is_loopback()).collect();
    usable.retain(|ip| !matches!(ip, IpAddr::V4(v4) if v4.is_link_local()) && !matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local()));
    usable.sort_by_key(|ip| (!is_tailscale(*ip), ip.is_ipv6(), *ip));
    usable.dedup();
    let address = |ip: &IpAddr| Address { url: url(&ip.to_string(), port), kind: if is_tailscale(*ip) { "tailscale" } else { "private" } };

    let host = host.trim_matches(|c| c == '[' || c == ']');
    let written = host.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
    let mut addresses: Vec<Address> = nets.iter().map(address).collect();
    // What `listen` opens besides (never an internet address).
    let listened: Vec<Address> = match (bound.map(|ip| ip.to_canonical()), written) {
        (None, _) => Vec::new(),
        (Some(_), Some(ip)) if ip.is_unspecified() => {
            // Windows serves only IPv6 on [::].
            let served = |a: &&IpAddr| (a.is_ipv6() == ip.is_ipv6() || (ip.is_ipv6() && !cfg!(windows))) && on(**a);
            usable.iter().filter(served).map(address).collect()
        }
        (Some(ip), _) if ip.is_loopback() || !is_private(ip) || !on(ip) => Vec::new(),
        (Some(_), Some(ip)) => vec![address(&ip)],
        (Some(_), None) => vec![Address { url: url(host, port), kind: "name" }],
    };
    for a in listened {
        if !addresses.contains(&a) {
            addresses.push(a);
        }
    }
    if addresses.is_empty() {
        let any_on = ["10.0.0.1", "100.64.0.1"].iter().any(|ip| ip.parse().is_ok_and(&on));
        return Reach { addresses, problem: Some(if any_on { "no-network" } else { "off" }) };
    }
    for n in names.iter().map(|n| n.trim()) {
        let name = n.strip_suffix(&format!(":{port}")).unwrap_or(n);
        let plain = name.parse::<IpAddr>().is_err() && !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
        let a = Address { url: url(name, port), kind: "name" };
        if plain && !addresses.contains(&a) {
            addresses.push(a);
        }
    }
    Reach { addresses, problem: None }
}

/// The address this PC would send from to reach `to`. Nothing is sent: connecting a UDP socket
/// only picks the address.
pub fn route(to: &str) -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect(to).ok()?;
    Some(s.local_addr().ok()?.ip())
}

/// This PC's own addresses. The first is a Tailscale service address, the second one kept for
/// examples.
pub fn own_addresses() -> Vec<IpAddr> {
    let mut v: Vec<IpAddr> = ["100.100.100.100:9", "192.0.2.1:9"].into_iter().filter_map(route).collect();
    if let Ok(name) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")) {
        if let Ok(all) = std::net::ToSocketAddrs::to_socket_addrs(&(name.as_str(), 0)) {
            v.extend(all.map(|a| a.ip()));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bench(Phones, PathBuf);

    impl Drop for Bench {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.1).ok();
        }
    }

    fn bench(name: &str) -> Bench {
        let dir = std::env::temp_dir().join(format!("mux-pairtest-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Bench(Phones::load(Phones::path_for(&dir.join("mux.toml"))), dir)
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// A code of the right form that isn't `code`.
    fn wrong(code: &str) -> String {
        let first = if code.starts_with('0') { '1' } else { '0' };
        format!("{first}{}", &code[1..])
    }

    const DAY: f64 = 86400.0;

    #[test]
    fn a_code_pairs_one_phone_once() {
        let b = bench("once");
        let (now, p) = (Instant::now(), &b.0);
        assert_eq!(p.pair(now, 1.0, ip("10.0.0.2"), "ABCD2345", "x", None), Err(PairError::Refused), "no code made yet");
        let code = p.new_code(now).unwrap();
        assert!(code.len() == 8 && code.bytes().all(|c| ALPHABET.contains(&c)));
        assert_eq!(p.code_state(now), CodeState::Active { seconds_left: 300 });
        let (token, info) = p.pair(now, 1.0, ip("10.0.0.2"), &code, "My phone", None).unwrap();
        assert_eq!(p.code_state(now), CodeState::Paired { name: "My phone".into() });
        assert_eq!(p.pair(now, 1.0, ip("10.0.0.2"), &code, "Another", None), Err(PairError::Refused));
        assert_eq!(p.find(&token, 2.0).unwrap().id, info.id);
        assert_eq!(p.list().len(), 1);
        assert!(p.find(&"0".repeat(64), 2.0).is_none() && p.find("", 2.0).is_none() && p.find(&hash(&token), 2.0).is_none());
    }

    #[test]
    fn codes_differ_and_the_last_one_counts() {
        let b = bench("last");
        let now = Instant::now();
        let codes: Vec<String> = (0..50).map(|_| b.0.new_code(now).unwrap()).collect();
        assert_eq!(codes.iter().collect::<std::collections::HashSet<_>>().len(), 50);
        assert_eq!(b.0.pair(now, 1.0, ip("10.0.0.2"), &codes[0], "x", None), Err(PairError::Refused));
        assert!(b.0.pair(now, 1.0, ip("10.0.0.2"), &codes[49], "x", None).is_ok());
    }

    #[test]
    fn a_code_expires() {
        let b = bench("expiry");
        let now = Instant::now();
        let code = b.0.new_code(now).unwrap();
        assert!(matches!(b.0.code_state(now + CODE_LIFE - Duration::from_secs(1)), CodeState::Active { seconds_left: 1 }));
        assert_eq!(b.0.pair(now + CODE_LIFE, 1.0, ip("10.0.0.2"), &code, "x", None), Err(PairError::Refused));
        assert_eq!(b.0.code_state(now + CODE_LIFE), CodeState::Expired);
        assert!(b.0.list().is_empty());
        let code = b.0.new_code(now).unwrap();
        b.0.cancel_code();
        assert_eq!(b.0.pair(now, 1.0, ip("10.0.0.2"), &code, "x", None), Err(PairError::Refused), "cancelled");
    }

    #[test]
    fn wrong_codes_are_limited() {
        let b = bench("limit");
        let (now, p) = (Instant::now(), &b.0);
        let code = p.new_code(now).unwrap();
        let bad = wrong(&code);
        // Not a guess: not counted.
        for _ in 0..20 {
            assert_eq!(p.pair(now, 1.0, ip("10.0.0.2"), "123", "x", None), Err(PairError::Malformed));
        }
        for _ in 0..WRONG_PER_ADDRESS {
            assert_eq!(p.pair(now, 1.0, ip("10.0.0.2"), &bad, "x", None), Err(PairError::Refused));
        }
        // That address is out, even with the right code; another isn't.
        assert_eq!(p.pair(now, 1.0, ip("10.0.0.2"), &code, "x", None), Err(PairError::Refused));
        assert!(matches!(p.code_state(now), CodeState::Active { .. }));
        for _ in 0..WRONG_IN_ALL - WRONG_PER_ADDRESS {
            assert_eq!(p.pair(now, 1.0, ip("10.0.0.3"), &bad, "x", None), Err(PairError::Refused));
        }
        assert_eq!(p.code_state(now), CodeState::TooManyTries);
        assert_eq!(p.pair(now, 1.0, ip("10.0.0.4"), &code, "x", None), Err(PairError::Refused));
        assert!(p.list().is_empty());
    }

    #[test]
    fn wanted_while_there_is_somebody_to_let_in() {
        let b = bench("wanted");
        let (now, p) = (Instant::now(), &b.0);
        assert!(!p.wanted(now, 1.0));
        let code = p.new_code(now).unwrap();
        assert!(p.wanted(now, 1.0) && !p.wanted(now + CODE_LIFE, 1.0));
        let code2 = p.new_code(now).unwrap();
        assert_ne!(code, code2);
        p.cancel_code();
        assert!(!p.wanted(now, 1.0));
        let code = p.new_code(now).unwrap();
        p.pair(now, 1.0, ip("10.0.0.2"), &code, "x", None).unwrap();
        assert!(p.wanted(now, 1.0) && p.wanted(now, 89.0 * DAY));
        assert!(!p.wanted(now, 91.0 * DAY), "it has to be paired again");
        p.remove(None).unwrap();
        assert!(!p.wanted(now, 1.0));
    }

    #[test]
    fn typed_codes() {
        for typed in ["abcd-0123", " ABCD 0123 ", "abcdoi23", "ABCDOL23"] {
            assert_eq!(normalise(typed), "ABCD0123", "{typed}");
        }
    }

    #[test]
    fn kept_as_a_hash_and_removed_at_once() {
        let b = bench("file");
        let now = Instant::now();
        let pair = |name: &str| { let c = b.0.new_code(now).unwrap(); b.0.pair(now, 1.0, ip("10.0.0.2"), &c, name, None).unwrap() };
        let ((t1, i1), (t2, _), (t3, _)) = (pair("One"), pair("Two"), pair("Three"));
        let file = Phones::path_for(&b.1.join("mux.toml"));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains(&hash(&t1)) && !text.contains(&t1) && !text.contains(&t2));
        // Another run of the mux knows them.
        assert_eq!(Phones::load(file.clone()).find(&t1, 2.0).unwrap().name, "One");
        assert_eq!(b.0.remove(Some(&i1.id)).unwrap(), ["One"]);
        assert!(b.0.find(&t1, 2.0).is_none() && b.0.find(&t2, 2.0).is_some());
        assert!(Phones::load(file.clone()).find(&t1, 2.0).is_none());
        assert!(b.0.remove(Some("nope")).unwrap().is_empty());
        assert_eq!(b.0.remove(None).unwrap().len(), 2);
        assert!(b.0.find(&t2, 2.0).is_none() && b.0.find(&t3, 2.0).is_none());
        // A broken file lets nobody in.
        std::fs::write(&file, "not json").unwrap();
        assert!(Phones::load(file).list().is_empty());
    }

    #[test]
    fn removed_even_if_the_file_cannot_be_written() {
        let b = bench("readonly");
        let now = Instant::now();
        let c = b.0.new_code(now).unwrap();
        let (t, _) = b.0.pair(now, 1.0, ip("10.0.0.2"), &c, "x", None).unwrap();
        std::fs::remove_dir_all(&b.1).unwrap();
        assert!(b.0.remove(None).is_err());
        assert!(b.0.find(&t, 2.0).is_none());
        // And nothing is added that can't be kept.
        let c = b.0.new_code(now).unwrap();
        assert_eq!(b.0.pair(now, 1.0, ip("10.0.0.2"), &c, "x", None), Err(PairError::NotSaved));
        assert!(b.0.list().is_empty());
    }

    #[test]
    fn unused_phones_and_pairing_again() {
        let b = bench("unused");
        let now = Instant::now();
        let c = b.0.new_code(now).unwrap();
        let (t1, i1) = b.0.pair(now, 0.0, ip("10.0.0.2"), &c, "x", None).unwrap();
        assert!(b.0.find(&t1, 89.0 * DAY).is_some());
        assert!(b.0.find(&t1, 170.0 * DAY).is_some(), "counted from the last use");
        let c = b.0.new_code(now).unwrap();
        let (t2, _) = b.0.pair(now, 170.0 * DAY, ip("10.0.0.2"), &c, "x", Some(&i1.id)).unwrap();
        assert!(b.0.find(&t1, 170.0 * DAY).is_none(), "replaced");
        assert!(b.0.find(&t2, 261.0 * DAY).is_none());
        assert!(b.0.list().is_empty());
    }

    #[test]
    fn names() {
        assert_eq!(clean_name("  Op's\n phone “x” "), "Op's phone x");
        assert_eq!(clean_name(" \t"), "Phone");
        assert_eq!(clean_name(&"é".repeat(99)).chars().count(), NAME_CHARS);
        let e = format!("{}: TX modem VARA; {} removed", in_event("A b"), in_event("C"));
        assert_eq!(without_names(&e), "a phone: TX modem VARA; a phone removed");
        assert_eq!(without_names("phone “open"), "phone “open");
    }

    #[test]
    fn cookies() {
        let t = "a".repeat(64);
        let c = cookie(&t);
        assert!(c.contains("HttpOnly") && c.contains("SameSite=Strict") && c.contains("Path=/"));
        assert_eq!(tokens(&format!("x=1; mux-phone={t}; mux-phones=2")).collect::<Vec<_>>(), [t.as_str()]);
        assert_eq!(tokens("mux-phone").count(), 0);
    }

    #[test]
    fn qr_code_is_drawn_here() {
        let svg = qr_svg("http://192.168.1.5:8088/pair#ABCD0123").unwrap();
        assert!(svg.starts_with("<svg") && svg.matches("http").count() == 1, "only the SVG namespace");
    }

    #[test]
    fn addresses_for_a_phone() {
        let mine = [ip("192.168.1.5"), ip("100.64.0.5"), ip("127.0.0.1"), ip("8.8.8.8"), ip("169.254.1.1"), ip("192.168.1.5"), ip("fe80::1"), ip("fd7a:115c:a1e0::5")];
        let urls = |r: &Reach| r.addresses.iter().map(|a| format!("{} {}", a.kind, a.url)).collect::<Vec<_>>();
        // The networks that are on, with nothing else opened.
        let nets = [ip("100.64.0.5"), ip("192.168.1.5")];
        for host in ["127.0.0.1", "localhost", "[::1]", "127.0.0.5"] {
            let r = super::reach(host, 8088, Some(ip("127.0.0.1")), &["shack-pc".into()], &[], &nets, |_| true);
            assert_eq!(urls(&r), ["tailscale http://100.64.0.5:8088/", "private http://192.168.1.5:8088/", "name http://shack-pc:8088/"], "{host}");
            let r = super::reach(host, 8088, Some(ip("127.0.0.1")), &["shack-pc".into()], &[], &[], |_| false);
            assert_eq!((r.problem, r.addresses.len()), (Some("off"), 0), "{host}");
        }
        // A `listen` that opens the same address, or one whose network is off.
        assert_eq!(super::reach("0.0.0.0", 8088, Some(ip("0.0.0.0")), &[], &mine, &nets, |_| true).addresses.len(), 2);
        assert_eq!(urls(&super::reach("0.0.0.0", 8088, Some(ip("0.0.0.0")), &[], &mine, &[], |a| !is_tailscale(a))), ["private http://192.168.1.5:8088/"]);
        assert_eq!(super::reach("100.64.0.5", 8088, Some(ip("100.64.0.5")), &[], &[], &[], |a| !is_tailscale(a)).problem, Some("no-network"));
        // `listen` alone.
        let reach = |host: &str, port, bound, names: &[String], mine: &[IpAddr]| super::reach(host, port, bound, names, mine, &[], |_| true);
        let any = reach("0.0.0.0", 8088, Some(ip("0.0.0.0")), &["shack-pc".into(), "mux.example:443".into(), "shack-pc:8088".into()], &mine);
        assert_eq!(urls(&any), ["tailscale http://100.64.0.5:8088/", "private http://192.168.1.5:8088/", "name http://shack-pc:8088/"]);
        assert_eq!(reach("0.0.0.0", 8088, Some(ip("0.0.0.0")), &[], &[ip("127.0.0.1")]).problem, Some("no-network"));
        assert_eq!(urls(&reach("192.168.1.5", 80, Some(ip("192.168.1.5")), &[], &mine)), ["private http://192.168.1.5:80/"]);
        assert_eq!(urls(&reach("[fd7a:115c:a1e0::5]", 8088, Some(ip("fd7a:115c:a1e0::5")), &[], &mine)), ["tailscale http://[fd7a:115c:a1e0::5]:8088/"]);
        assert_eq!(urls(&reach("shack-pc", 8088, Some(ip("192.168.1.5")), &[], &mine)), ["name http://shack-pc:8088/"]);
        assert_eq!(reach("shack-pc", 8088, Some(ip("127.0.0.1")), &[], &mine).problem, Some("no-network"));
        assert_eq!(reach("8.8.8.8", 8088, Some(ip("8.8.8.8")), &[], &mine).problem, Some("no-network"));
        assert_eq!(reach("192.168.1.5", 8088, None, &[], &mine).problem, Some("no-network"));
    }

    #[test]
    fn private_addresses() {
        for a in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.1.9", "100.64.0.1", "100.127.255.254", "::ffff:192.168.1.9", "fd00::1", "fe80::1", "::1"] {
            assert!(is_private(ip(a)), "{a}");
        }
        for a in ["8.8.8.8", "100.63.0.1", "100.128.0.1", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!is_private(ip(a)), "{a}");
        }
    }

    #[test]
    fn an_ended_run_lets_nobody_in_and_leaves_the_file_alone() {
        let path = std::env::temp_dir().join(format!("mux-over-{}.phones.json", std::process::id()));
        let old = Phones::load(path.clone());
        let now = Instant::now();
        let code = old.new_code(now).unwrap();
        let (token, _) = old.pair(now, 1e9, "192.168.1.9".parse().unwrap(), &code, "Phone", None).unwrap();
        old.end();
        let new = Phones::load(path.clone());
        new.remove(None).unwrap();
        // Long enough after the last save for "last seen" to be written.
        assert!(old.find(&token, 1e9 + 7200.0).is_none());
        let code = old.new_code(now).unwrap();
        assert_eq!(old.pair(now, 1e9, "192.168.1.9".parse().unwrap(), &code, "Phone", None).unwrap_err(), PairError::NotSaved);
        assert!(Phones::load(path.clone()).list().is_empty());
        let _ = std::fs::remove_file(path);
    }
}
