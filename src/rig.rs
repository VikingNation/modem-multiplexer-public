//! The radio's frequency and mode from FLRIG or Hamlib's `rigctld`, for the status page
//! (dev-notes/beta4-final-changes-plan.md, section 4). Read only: the two `Question`s are all
//! that is ever sent, and neither changes anything on the radio.
//!
//! FLRIG handles one call at a time, and VarAC may key the radio through it, so the mux asks
//! seldom: one question at a time, none while a callsign using that radio transmits.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::ToSocketAddrs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::Instant;

use crate::config::{RigCfg, RigType};
use crate::hub::{Hub, Level};
use crate::xmlrpc;

/// Failures in a row before the page says "no answer".
const FAILURES: u32 = 3;
/// Longest reply taken from rigctld. A mode and its passband are about 10 bytes.
const MAX_REPLY: usize = 4096;

/// The radio as the status page shows it (`rig` of a callsign in `/api/status`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RigStatus {
    #[serde(rename = "type")]
    pub kind: RigType,
    /// False: no reading; `hz`, `mode` and `band` are then None, never an old reading.
    pub ok: bool,
    pub hz: Option<u64>,
    pub mode: Option<String>,
    /// "20m", for example. None outside the amateur bands.
    pub band: Option<String>,
    /// What is wrong, for people: "no answer from FLRIG". None with `ok` false: being asked, or
    /// failed only once or twice.
    pub error: Option<String>,
    /// Where it is read: callsigns with the same address share a radio.
    #[serde(skip)]
    pub at: String,
}

/// What the mux asks a radio program. Nothing else is ever sent.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Question {
    Frequency,
    Mode,
}

/// A question that got no usable answer.
#[derive(Debug, PartialEq)]
struct Failure {
    /// The program did answer something.
    answered: bool,
    why: String,
}

impl Failure {
    fn silent(why: impl Into<String>) -> Self {
        Self { answered: false, why: why.into() }
    }
    fn answered(why: impl Into<String>) -> Self {
        Self { answered: true, why: why.into() }
    }
}

impl From<xmlrpc::Error> for Failure {
    fn from(e: xmlrpc::Error) -> Self {
        match e {
            xmlrpc::Error::Link(s) => Self::silent(s),
            xmlrpc::Error::Reply(s) => Self::answered(s),
        }
    }
}

/// The program's answer, or its own report that it can't tell.
type Answer = Result<String, String>;

/// How often and how long. Shorter in the tests.
#[derive(Clone, Copy)]
struct Pace {
    poll: Duration,
    /// Between tries once it is "no answer".
    retry: Duration,
    /// For one question, connecting included.
    limit: Duration,
    /// Quiet time after a transmission: VarAC may still be releasing PTT.
    settle: Duration,
    /// How often it looks whether the callsign transmits.
    tick: Duration,
}

impl Pace {
    fn of(cfg: &RigCfg) -> Self {
        let poll = Duration::from_secs_f64(cfg.poll_secs);
        Self {
            poll,
            retry: poll.max(Duration::from_secs(10)),
            limit: Duration::from_secs(3),
            settle: Duration::from_secs(1),
            tick: Duration::from_millis(250),
        }
    }
}

fn program(kind: RigType) -> &'static str {
    match kind {
        RigType::Flrig => "FLRIG",
        _ => "Hamlib's rigctld",
    }
}

/// Follow one callsign's radio until the mux stops. It must never return, nor hold up VarAC or a
/// modem.
pub async fn run(station: String, cfg: RigCfg, hub: Arc<Hub>) {
    if cfg.kind == RigType::None {
        return std::future::pending().await;
    }
    let pace = Pace::of(&cfg);
    follow(&station, &cfg, &hub, pace).await
}

async fn follow(station: &str, cfg: &RigCfg, hub: &Hub, pace: Pace) {
    follow_with(station, Radio::new(cfg, pace.limit), hub, pace).await
}

async fn follow_with(station: &str, mut radio: Radio, hub: &Hub, pace: Pace) {
    let mut status = radio.no_reading(None);
    let mut failures = 0u32;
    let mut pause = pace.settle;
    loop {
        hub.set_rig(station, status.clone());
        wait_to_ask(station, hub, pause, pace).await;
        // Again: at start-up the callsign may not have been in the hub yet.
        hub.set_rig(station, status.clone());
        pause = pace.poll;
        match radio.read(|| !hub.transmitting(station)).await {
            Ok(None) => {} // it began to transmit: what is shown stays
            Ok(Some(reading)) => {
                if failures >= FAILURES {
                    hub.push(station, Level::Info, format!("radio: {} answers again", program(radio.kind)));
                }
                failures = 0;
                status = reading;
            }
            Err(f) => {
                failures = failures.saturating_add(1);
                let error = (failures >= FAILURES).then(|| {
                    format!("no {} from {}", if f.answered { "frequency" } else { "answer" }, program(radio.kind))
                });
                if failures == FAILURES {
                    hub.push(station, Level::Warn, format!("radio: no {} from {} ({})", if f.answered { "frequency" } else { "answer" }, program(radio.kind), f.why));
                }
                if failures >= FAILURES {
                    pause = pace.retry;
                }
                status = radio.no_reading(error);
            }
        }
    }
}

/// Wait `pause`, and until the callsign has been receiving for a moment.
async fn wait_to_ask(station: &str, hub: &Hub, pause: Duration, pace: Pace) {
    let start = Instant::now();
    let mut keyed: Option<Instant> = None;
    loop {
        if hub.transmitting(station) {
            keyed = Some(Instant::now());
        }
        if start.elapsed() >= pause && keyed.is_none_or(|t| t.elapsed() >= pace.settle) {
            return;
        }
        tokio::time::sleep(pace.tick).await;
    }
}

/// Read the radio once, for the configuration page's Test button.
pub async fn test(cfg: &RigCfg) -> Result<RigStatus, String> {
    if cfg.kind == RigType::None {
        return Err("no radio is chosen".into());
    }
    test_within(cfg, Pace::of(cfg).limit).await
}

async fn test_within(cfg: &RigCfg, limit: Duration) -> Result<RigStatus, String> {
    let mut radio = Radio::new(cfg, limit);
    match radio.read(|| true).await {
        Ok(Some(s)) => Ok(s),
        Ok(None) => Err("not asked".into()),
        Err(f) => Err(format!(
            "no {} from {} at {}: {}",
            if f.answered { "frequency" } else { "answer" },
            program(cfg.kind),
            radio.at,
            f.why
        )),
    }
}

/// `host:port`, the same for the usual spellings of this PC.
fn address(cfg: &RigCfg) -> String {
    let host = cfg.host.trim().to_ascii_lowercase();
    let host = if host == "localhost" { "127.0.0.1" } else { &host };
    if host.contains(':') { format!("[{host}]:{}", cfg.port()) } else { format!("{host}:{}", cfg.port()) }
}

/// The turn to ask at an address: two callsigns on one radio, or the Test button, never ask at
/// the same time.
fn turn(at: &str) -> Arc<tokio::sync::Mutex<()>> {
    static TURNS: Mutex<Option<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = Mutex::new(None);
    let mut g = TURNS.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_default().entry(at.to_string()).or_default().clone()
}

/// Do something that may block, on a thread of its own. Windows took 10 to 20 s to close a
/// connection on this PC now and then (2026-12-26), and tokio closes on the calling thread: that
/// would hold up a worker VarAC and the modems need, and leave an old number on the page.
fn aside(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().name("radio".into()).spawn(f).ok();
}

/// A connection that is closed aside.
struct Conn(Option<TcpStream>);

impl Conn {
    fn stream(&mut self) -> &mut TcpStream {
        self.0.as_mut().expect("there until dropped")
    }

    /// Whether a kept connection is still open, with nothing unasked-for waiting on it.
    fn unused(&self) -> bool {
        self.0.as_ref().is_some_and(|s| matches!(s.try_read(&mut [0u8; 1]), Err(e) if e.kind() == ErrorKind::WouldBlock))
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(s) = self.0.take() {
            aside(move || drop(s));
        }
    }
}

/// Connect, blocking: name look-up, then each address in turn.
fn connect(host: &str, port: u16, limit: Duration) -> io::Result<std::net::TcpStream> {
    let mut last = io::Error::new(ErrorKind::NotFound, "no such address");
    for a in (host, port).to_socket_addrs()? {
        match std::net::TcpStream::connect_timeout(&a, limit) {
            Ok(s) => {
                s.set_nonblocking(true)?;
                return Ok(s);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The way to a radio program. The connection is kept between questions.
struct Radio {
    kind: RigType,
    host: String,
    port: u16,
    at: String,
    limit: Duration,
    conn: Option<Conn>,
    /// `connect`; the tests put a slow one here.
    connect: fn(&str, u16, Duration) -> io::Result<std::net::TcpStream>,
}

impl Radio {
    fn new(cfg: &RigCfg, limit: Duration) -> Self {
        Self { kind: cfg.kind, host: cfg.host.trim().to_string(), port: cfg.port(), at: address(cfg), limit, conn: None, connect }
    }

    fn no_reading(&self, error: Option<String>) -> RigStatus {
        RigStatus { kind: self.kind, ok: false, hz: None, mode: None, band: None, error, at: self.at.clone() }
    }

    /// Frequency and mode. `may_ask` is looked at before each question; None if it said no.
    async fn read(&mut self, may_ask: impl Fn() -> bool) -> Result<Option<RigStatus>, Failure> {
        let Some(f) = self.ask(Question::Frequency, &may_ask).await? else { return Ok(None) };
        let hz = match f {
            Ok(text) => parse_hz(&text).ok_or_else(|| Failure::answered("the answer isn't a frequency; is the radio connected?"))?,
            Err(why) => return Err(Failure::answered(why)),
        };
        let Some(m) = self.ask(Question::Mode, &may_ask).await? else { return Ok(None) };
        // Some radios don't tell their mode: the frequency is still good.
        let mode = m.ok().and_then(|t| clean_mode(&t));
        Ok(Some(RigStatus {
            kind: self.kind,
            ok: true,
            hz: Some(hz),
            mode,
            band: band(hz).map(String::from),
            error: None,
            at: self.at.clone(),
        }))
    }

    async fn ask(&mut self, q: Question, may_ask: impl Fn() -> bool) -> Result<Option<Answer>, Failure> {
        let turn = turn(&self.at);
        let _turn = turn.lock().await;
        if !may_ask() {
            return Ok(None);
        }
        let limit = self.limit;
        // On a failure or a time-out the connection goes with it, and a late answer too.
        match tokio::time::timeout(limit, self.exchange(q)).await {
            Ok(r) => r.map(Some),
            Err(_) => Err(Failure::silent(format!("nothing within {} s", limit.as_secs_f64()))),
        }
    }

    async fn exchange(&mut self, q: Question) -> Result<Answer, Failure> {
        let mut c = match self.conn.take().filter(Conn::unused) {
            Some(c) => c,
            None => self.open().await?,
        };
        let s = c.stream();
        let (answer, keep) = match self.kind {
            RigType::Flrig => {
                let method = match q {
                    Question::Frequency => "rig.get_vfo",
                    Question::Mode => "rig.get_mode",
                };
                let (v, keep) = xmlrpc::call(s, &self.at, method).await?;
                (v.ok_or_else(|| "it reports an error".to_string()), keep)
            }
            _ => (ask_rigctld(s, q).await?, true),
        };
        self.conn = keep.then_some(c);
        Ok(answer)
    }

    async fn open(&self) -> Result<Conn, Failure> {
        let (host, port, limit, connect) = (self.host.clone(), self.port, self.limit, self.connect);
        let (tx, rx) = tokio::sync::oneshot::channel();
        // If the time is up first, that thread also closes what it opened.
        aside(move || drop(tx.send(connect(&host, port, limit))));
        let opened = rx.await.unwrap_or_else(|_| Err(io::Error::other("no thread for it")));
        opened.and_then(TcpStream::from_std).map(|s| Conn(Some(s))).map_err(|e| {
            Failure::silent(match e.kind() {
                ErrorKind::ConnectionRefused => "nothing listens there; is it running?".to_string(),
                _ => format!("can't connect ({e})"),
            })
        })
    }
}

async fn ask_rigctld(s: &mut TcpStream, q: Question) -> Result<Answer, Failure> {
    let command: &[u8] = match q {
        Question::Frequency => b"f\n",
        Question::Mode => b"m\n",
    };
    let link = |e: std::io::Error| Failure::silent(e.to_string());
    s.write_all(command).await.map_err(link)?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let n = s.read(&mut chunk).await.map_err(link)?;
        if n == 0 {
            return Err(Failure::silent("the connection was closed"));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(a) = rigctld_answer(q, &String::from_utf8_lossy(&buf)) {
            return Ok(a);
        }
        if buf.len() > MAX_REPLY {
            return Err(Failure::answered("an answer that is too long"));
        }
    }
}

/// rigctld's answer, once all of it is there. Plain: `14105000`, or a mode and its passband on
/// two lines. An error: `RPRT -5`. Extended: `Frequency: 14105000` among other lines, up to
/// `RPRT 0`.
fn rigctld_answer(q: Question, text: &str) -> Option<Answer> {
    let (whole, _) = text.rsplit_once('\n')?;
    let lines: Vec<&str> = whole.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let (key, plain) = match q {
        Question::Frequency => ("Frequency", 1),
        Question::Mode => ("Mode", 2),
    };
    if let Some(code) = lines.iter().find_map(|l| l.strip_prefix("RPRT ")) {
        return Some(match code.trim().parse::<i32>() {
            Ok(0) => lines
                .iter()
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.trim() == key)
                .map(|(_, v)| v.trim().to_string())
                .ok_or_else(|| "an answer without a value".to_string()),
            Ok(-5) => Err("Hamlib error -5: the radio doesn't answer".into()),
            Ok(-6) => Err("Hamlib error -6: can't reach the radio".into()),
            Ok(n) => Err(format!("Hamlib error {n}")),
            Err(_) => Err("an unknown error".into()),
        });
    }
    let extended = lines.first()?.contains(':');
    (!extended && lines.len() >= plain).then(|| Ok(lines[0].to_string()))
}

fn parse_hz(text: &str) -> Option<u64> {
    let hz: f64 = text.trim().parse().ok()?;
    (1.0..1e12).contains(&hz).then(|| hz.round() as u64)
}

/// The mode as the radio calls it ("USB-D"), if it looks like one.
fn clean_mode(text: &str) -> Option<String> {
    let t = text.trim();
    let fits = (1..=16).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic() || b == b' ');
    fits.then(|| t.to_string())
}

/// The amateur band, with the widest limits of the three regions.
fn band(hz: u64) -> Option<&'static str> {
    const BANDS: [(u64, u64, &str); 19] = [
        (135_700, 137_800, "2200m"), (472_000, 479_000, "630m"), (1_800_000, 2_000_000, "160m"), (3_500_000, 4_000_000, "80m"),
        (5_250_000, 5_450_000, "60m"), (7_000_000, 7_300_000, "40m"), (10_100_000, 10_150_000, "30m"), (14_000_000, 14_350_000, "20m"),
        (18_068_000, 18_168_000, "17m"), (21_000_000, 21_450_000, "15m"), (24_890_000, 24_990_000, "12m"), (28_000_000, 29_700_000, "10m"),
        (50_000_000, 54_000_000, "6m"), (70_000_000, 70_500_000, "4m"), (144_000_000, 148_000_000, "2m"), (220_000_000, 225_000_000, "1.25m"),
        (420_000_000, 450_000_000, "70cm"), (902_000_000, 928_000_000, "33cm"), (1_240_000_000, 1_300_000_000, "23cm"),
    ];
    BANDS.iter().find(|(low, high, _)| (*low..=*high).contains(&hz)).map(|b| b.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use tokio::net::TcpListener;

    const LIMIT: Duration = Duration::from_millis(250);
    const PACE: Pace = Pace {
        poll: Duration::from_millis(20),
        retry: Duration::from_millis(40),
        limit: LIMIT,
        settle: Duration::from_millis(30),
        tick: Duration::from_millis(5),
    };

    /// For tests where a question must not run out of time, however slow this PC is just then.
    const PATIENT: Pace = Pace { limit: Duration::from_secs(60), ..PACE };

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Does {
        Answers,
        /// Takes the question and says nothing.
        Hangs,
        /// One byte now and then, never the end.
        Drips,
        Closes,
        Rubbish,
        /// Reports an error of its own.
        Fails,
        Endless,
    }

    /// A stand-in for FLRIG or rigctld on a free port, which keeps all it is sent.
    struct StandIn {
        cfg: RigCfg,
        does: Arc<Mutex<Does>>,
        heard: Arc<Mutex<Vec<u8>>>,
        questions: Arc<AtomicUsize>,
        /// Questions being answered now, and the most there were at once.
        most: Arc<AtomicUsize>,
        connections: Arc<AtomicUsize>,
    }

    impl StandIn {
        async fn start(kind: RigType, does: Does) -> Self {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let cfg = RigCfg { kind, port: Some(l.local_addr().unwrap().port()), ..Default::default() };
            let me = Self {
                cfg,
                does: Arc::new(Mutex::new(does)),
                heard: Default::default(),
                questions: Default::default(),
                most: Default::default(),
                connections: Default::default(),
            };
            let (does, heard, questions, most, connections) = (me.does.clone(), me.heard.clone(), me.questions.clone(), me.most.clone(), me.connections.clone());
            let open = Arc::new(AtomicUsize::new(0));
            tokio::spawn(async move {
                loop {
                    let mut c = Conn(Some(l.accept().await.unwrap().0)); // closed aside too
                    connections.fetch_add(1, SeqCst);
                    let (does, heard, questions, most, open) = (does.clone(), heard.clone(), questions.clone(), most.clone(), open.clone());
                    tokio::spawn(async move {
                        let s = c.stream();
                        let mut got = Vec::new();
                        let mut b = [0u8; 1024];
                        while let Ok(n @ 1..) = s.read(&mut b).await {
                            heard.lock().unwrap().extend_from_slice(&b[..n]);
                            got.extend_from_slice(&b[..n]);
                            let text = String::from_utf8_lossy(&got).into_owned();
                            if !text.ends_with(if kind == RigType::Flrig { "</methodCall>\n" } else { "\n" }) {
                                continue;
                            }
                            got.clear();
                            questions.fetch_add(1, SeqCst);
                            most.fetch_max(open.fetch_add(1, SeqCst) + 1, SeqCst);
                            tokio::time::sleep(Duration::from_millis(2)).await;
                            open.fetch_sub(1, SeqCst);
                            let now = *does.lock().unwrap();
                            let http = |body: &str| format!("HTTP/1.1 200 OK\r\nContent-length: {}\r\n\r\n{body}", body.len());
                            let value = |v: &str| http(&format!("<?xml version=\"1.0\"?>\r\n<methodResponse><params><param>\r\n\t<value>{v}</value>\r\n</param></params></methodResponse>\r\n"));
                            let frequency = text.contains("get_vfo") || text == "f\n";
                            let reply = match (now, kind) {
                                (Does::Answers, RigType::Flrig) => value(if frequency { "14105000" } else { "USB-D" }),
                                (Does::Answers, _) => if frequency { "14105000\n" } else { "PKTUSB\n3000\n" }.to_string(),
                                (Does::Hangs, _) => continue,
                                (Does::Drips, _) => {
                                    while s.write_all(b"1").await.is_ok() {
                                        tokio::time::sleep(Duration::from_millis(20)).await;
                                    }
                                    return;
                                }
                                (Does::Closes, _) => return,
                                (Does::Rubbish, _) => "<script>\u{1}\u{fffd}\r\n\r\n\r\n".to_string(),
                                (Does::Fails, RigType::Flrig) => http("<methodResponse><fault><value>no</value></fault></methodResponse>"),
                                (Does::Fails, _) => "RPRT -5\n".to_string(),
                                (Does::Endless, _) => {
                                    while s.write_all(&[b'9'; 1024]).await.is_ok() {}
                                    return;
                                }
                            };
                            if s.write_all(reply.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                    });
                }
            });
            me
        }

        fn now_does(&self, d: Does) {
            *self.does.lock().unwrap() = d;
        }
        fn asked(&self) -> usize {
            self.questions.load(SeqCst)
        }
    }

    fn hub_with(stations: &[&str]) -> Arc<Hub> {
        let hub = Arc::new(Hub::new());
        for name in stations {
            hub.register(crate::hub::InstanceStatus {
                name: name.to_string(),
                listen: String::new(),
                modem: String::new(),
                has_kiss: false,
                core: crate::core::Core::new(Default::default()).status(std::time::Instant::now()),
                state_since: 0.0,
                connections: Default::default(),
                modem_links: Default::default(),
                counters: Default::default(),
                version: None,
                modem_last_rx: None,
                rig: None,
                host: None,
            });
        }
        hub
    }

    fn follow_it(station: &'static str, cfg: &RigCfg, hub: &Arc<Hub>, pace: Pace) -> tokio::task::JoinHandle<()> {
        let (cfg, hub) = (cfg.clone(), hub.clone());
        tokio::spawn(async move { follow(station, &cfg, &hub, pace).await })
    }

    fn shown(hub: &Hub, station: &str) -> Option<RigStatus> {
        let mut r = None;
        hub.update(station, |s| r = s.rig.clone());
        r
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(60), "never: {what}");
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
    }

    #[test]
    fn rigctld_answers() {
        use Question::*;
        let ok = |s: &str| Some(Ok(s.to_string()));
        assert_eq!(rigctld_answer(Frequency, "14105000\n"), ok("14105000"));
        assert_eq!(rigctld_answer(Frequency, "14105"), None, "no end of line yet");
        assert_eq!(rigctld_answer(Mode, "USB\n"), None, "the passband is still to come");
        assert_eq!(rigctld_answer(Mode, "USB\r\n2400\r\n"), ok("USB"));
        assert_eq!(rigctld_answer(Frequency, "get_freq:\nFrequency: 14105000\n"), None);
        assert_eq!(rigctld_answer(Frequency, "get_freq:\nFrequency: 14105000\nRPRT 0\n"), ok("14105000"));
        assert_eq!(rigctld_answer(Mode, "get_mode:\nMode: USB\nPassband: 2400\nRPRT 0\n"), ok("USB"));
        for bad in ["RPRT -5\n", "RPRT -11\n", "RPRT x\n", "RPRT 0\n", "get_freq:\nRPRT -1\n"] {
            assert!(matches!(rigctld_answer(Frequency, bad), Some(Err(_))), "{bad}");
        }
    }

    #[test]
    fn frequencies_modes_and_bands() {
        assert_eq!(parse_hz(" 14105000 "), Some(14_105_000));
        assert_eq!(parse_hz("7074000.0"), Some(7_074_000));
        for bad in ["", "0", "-5", "NaN", "inf", "1e300", "USB", "14.105.000"] {
            assert_eq!(parse_hz(bad), None, "{bad}");
        }
        assert_eq!(clean_mode(" USB-D\n"), Some("USB-D".into()));
        for bad in ["", "\u{1}\u{2}", "USB\nX", "a mode with a far too long name", "\u{e9}t\u{e9}"] {
            assert_eq!(clean_mode(bad), None, "{bad}");
        }
        assert_eq!((band(14_105_000), band(7_300_000), band(146_520_000)), (Some("20m"), Some("40m"), Some("2m")));
        assert_eq!((band(14_350_001), band(27_185_000)), (None, None));
    }

    #[test]
    fn one_radio_whatever_the_spelling() {
        let at = |host: &str| address(&RigCfg { kind: RigType::Hamlib, host: host.into(), ..Default::default() });
        assert_eq!((at("LocalHost"), at("::1")), ("127.0.0.1:4532".into(), "[::1]:4532".into()));
    }

    /// The promise of this module: nothing but the two questions ever goes out, whatever the
    /// program answers.
    #[tokio::test]
    async fn only_the_read_commands_are_sent() {
        let one = |kind| async move {
            let r = StandIn::start(kind, Does::Answers).await;
            let hub = hub_with(&["N0CALL"]);
            let task = follow_it("N0CALL", &r.cfg, &hub, PACE);
            for d in [Does::Answers, Does::Fails, Does::Rubbish, Does::Closes, Does::Drips, Does::Endless, Does::Hangs, Does::Answers] {
                r.now_does(d);
                let n = r.asked();
                until("more questions", || r.asked() >= n + 2).await;
                test_within(&r.cfg, LIMIT).await.ok();
            }
            task.abort();
            let heard = String::from_utf8(r.heard.lock().unwrap().clone()).unwrap();
            if kind == RigType::Hamlib {
                assert!(heard.contains("f\nm\n") && heard.lines().all(|l| l == "f" || l == "m"), "{heard}");
            } else {
                let methods: Vec<&str> = heard.split("<methodName>").skip(1).map(|p| p.split("</methodName>").next().unwrap()).collect();
                assert!(methods.contains(&"rig.get_vfo") && methods.contains(&"rig.get_mode"));
                assert!(methods.iter().all(|m| *m == "rig.get_vfo" || *m == "rig.get_mode"), "{methods:?}");
                assert_eq!(heard.matches("POST /RPC2 ").count(), methods.len());
                assert!(!heard.contains("<param>"), "a parameter was sent");
            }
        };
        tokio::join!(one(RigType::Flrig), one(RigType::Hamlib));
    }

    #[tokio::test]
    async fn reads_over_one_connection() {
        for (kind, mode) in [(RigType::Flrig, "USB-D"), (RigType::Hamlib, "PKTUSB")] {
            let r = StandIn::start(kind, Does::Answers).await;
            let hub = hub_with(&["N0CALL"]);
            let task = follow_it("N0CALL", &r.cfg, &hub, PATIENT);
            until("three readings", || r.asked() >= 6).await;
            task.abort();
            let s = shown(&hub, "N0CALL").unwrap();
            assert_eq!((s.ok, s.hz, s.mode.as_deref(), s.band.as_deref(), s.error), (true, Some(14_105_000), Some(mode), Some("20m"), None));
            assert_eq!(r.connections.load(SeqCst), 1);
            let j = hub.snapshot()["instances"][0]["rig"].clone();
            assert_eq!((j["type"].as_str(), j["hz"].as_u64(), j.get("at")), (Some(if kind == RigType::Flrig { "flrig" } else { "hamlib" }), Some(14_105_000), None));
        }
    }

    /// Each kind of failure: the number goes at once, "no answer" comes after three, and the
    /// reading comes back with the program.
    #[tokio::test]
    async fn failures_never_show_an_old_number() {
        let each = [RigType::Flrig, RigType::Hamlib].into_iter().flat_map(|k| {
            [Does::Hangs, Does::Drips, Does::Closes, Does::Rubbish, Does::Fails, Does::Endless].map(|d| (k, d))
        });
        let mut all = tokio::task::JoinSet::new();
        for (kind, does) in each {
            all.spawn(async move {
                let r = StandIn::start(kind, Does::Answers).await;
                let hub = hub_with(&["N0CALL"]);
                let task = follow_it("N0CALL", &r.cfg, &hub, PACE);
                let ok = || shown(&hub, "N0CALL").is_some_and(|s| s.ok);
                let failed = || shown(&hub, "N0CALL").is_some_and(|s| s.error.is_some());
                until("a reading", ok).await;
                r.now_does(does);
                until("a failure", || !ok()).await;
                let s = shown(&hub, "N0CALL").unwrap();
                assert_eq!((s.hz, s.mode, s.band), (None, None, None), "{kind:?} {does:?}");
                until("no answer", failed).await;
                let s = shown(&hub, "N0CALL").unwrap();
                assert_eq!((s.ok, s.hz), (false, None));
                let error = s.error.unwrap();
                assert!(error.starts_with("no ") && error.ends_with(program(kind)), "{error}");
                if matches!(does, Does::Hangs | Does::Closes) {
                    assert_eq!(error, format!("no answer from {}", program(kind)));
                }
                r.now_does(Does::Answers);
                until("a reading again", ok).await;
                assert!(!task.is_finished());
                task.abort();
                let log: Vec<String> = hub.events_after(0, 99).into_iter().map(|e| e.text).collect();
                // In turn, and only once each time.
                assert!(log.len() >= 2 && log.len() % 2 == 0, "{log:?}");
                for (i, l) in log.iter().enumerate() {
                    assert_eq!(l.ends_with("answers again"), i % 2 == 1, "{log:?}");
                }
            });
        }
        while let Some(r) = all.join_next().await {
            r.unwrap();
        }
    }

    /// Without sockets, so each try can be counted.
    #[tokio::test]
    async fn no_answer_from_the_third_failure() {
        static TRIES: AtomicUsize = AtomicUsize::new(0);
        fn refused(_: &str, _: u16, _: Duration) -> io::Result<std::net::TcpStream> {
            TRIES.fetch_add(1, SeqCst);
            Err(ErrorKind::ConnectionRefused.into())
        }
        let hub = hub_with(&["N0CALL"]);
        let mut radio = Radio::new(&RigCfg { kind: RigType::Flrig, ..Default::default() }, PATIENT.limit);
        radio.connect = refused;
        let task = tokio::spawn({
            let hub = hub.clone();
            async move { follow_with("N0CALL", radio, &hub, PATIENT).await }
        });
        let error = || shown(&hub, "N0CALL").is_some_and(|s| s.error.is_some());
        until("five tries", || {
            let before = TRIES.load(SeqCst);
            let error = error();
            assert!(!error || TRIES.load(SeqCst) >= 3, "said so before the third failure");
            assert!(error || before < 4, "not said after the third failure");
            before >= 5
        })
        .await;
        task.abort();
    }

    /// Connecting that hangs in Windows, beyond the time limit: the number goes, "no answer"
    /// comes, and this one thread carries on with everything else meanwhile.
    #[tokio::test]
    async fn a_stalled_connect_holds_up_nothing() {
        fn stalled(_: &str, _: u16, _: Duration) -> io::Result<std::net::TcpStream> {
            std::thread::sleep(Duration::from_secs(2));
            Err(ErrorKind::TimedOut.into())
        }
        let hub = hub_with(&["N0CALL"]);
        let mut radio = Radio::new(&RigCfg { kind: RigType::Flrig, ..Default::default() }, LIMIT);
        radio.connect = stalled;
        hub.set_rig("N0CALL", RigStatus { ok: true, hz: Some(1), ..radio.no_reading(None) });
        let task = tokio::spawn({
            let hub = hub.clone();
            async move { follow_with("N0CALL", radio, &hub, PACE).await }
        });
        let start = Instant::now();
        let mut worst = Duration::ZERO;
        while shown(&hub, "N0CALL").unwrap().error.is_none() {
            let t = Instant::now();
            tokio::time::sleep(Duration::from_millis(3)).await;
            worst = worst.max(t.elapsed());
        }
        assert_eq!(shown(&hub, "N0CALL").unwrap().hz, None);
        assert!(start.elapsed() < Duration::from_secs(2), "it waited for the connecting: {:?}", start.elapsed());
        assert!(worst < Duration::from_secs(1), "the thread was held up {worst:?}");
        task.abort();
    }

    #[tokio::test]
    async fn not_asked_while_transmitting() {
        let r = StandIn::start(RigType::Flrig, Does::Answers).await;
        // N0CALL-2 uses the same radio; N0CALL-3 has none.
        let hub = hub_with(&["N0CALL", "N0CALL-2", "N0CALL-3"]);
        let tasks = [follow_it("N0CALL", &r.cfg, &hub, PATIENT), follow_it("N0CALL-2", &r.cfg, &hub, PATIENT)];
        let ok = |c: &str| shown(&hub, c).is_some_and(|s| s.ok);
        until("both read", || ok("N0CALL") && ok("N0CALL-2")).await;

        let key = |c: &str, on: bool| hub.update(c, |s| s.core.ptt = on);
        key("N0CALL", true);
        tokio::time::sleep(Duration::from_millis(100)).await; // a question already out may end
        let n = r.asked();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(r.asked(), n, "asked during a transmission");
        assert!(ok("N0CALL"), "the last reading stays");
        key("N0CALL", false);
        until("asked again", || r.asked() > n + 4).await;

        key("N0CALL-3", true);
        let n = r.asked();
        until("another radio's transmission doesn't matter", || r.asked() > n + 4).await;
        assert_eq!(r.most.load(SeqCst), 1, "two questions at once");
        for t in tasks {
            t.abort();
        }
    }

    #[test]
    fn any_of_the_modems_counts_as_transmitting() {
        let hub = hub_with(&["N0CALL", "N0CALL-2"]);
        hub.update("N0CALL", |s| s.core.modems[0].ptt = true);
        assert!(hub.transmitting("N0CALL") && !hub.transmitting("N0CALL-2") && hub.any_transmitting());
    }

    #[tokio::test]
    async fn test_button() {
        let r = StandIn::start(RigType::Hamlib, Does::Answers).await;
        assert_eq!(test_within(&r.cfg, PATIENT.limit).await.unwrap().hz, Some(14_105_000));
        r.now_does(Does::Fails);
        let e = test_within(&r.cfg, PATIENT.limit).await.unwrap_err();
        assert!(e.starts_with("no frequency from Hamlib's rigctld at 127.0.0.1:") && e.contains("-5"), "{e}");
        r.now_does(Does::Hangs);
        assert!(test_within(&r.cfg, LIMIT).await.unwrap_err().contains("no answer"));
        assert!(test(&RigCfg::default()).await.is_err());
    }
}
