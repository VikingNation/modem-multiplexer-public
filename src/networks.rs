//! The networks paired devices may connect over: the home network and Tailscale, each with its
//! own switch (`[web] local_network` and `tailscale`).
//!
//! 127.0.0.1 is always served, and so is `[web] listen` (`web::Bound`). `Opener` opens the PC's
//! address on each network besides, one at a time and never `0.0.0.0`: only while the switch is
//! on and there is somebody to let in (a paired device, or a pairing code that is live). It looks
//! again every 30 s, and at once when the pages ask (`Networks::look`). Nothing that goes wrong
//! here stops 127.0.0.1 or the modems.
//!
//! `webguard::guard` asks `Networks::allows` on every request, so a switch turned off cuts off
//! its devices at once, also on a connection that is still open and at an address in `listen`.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

use crate::config::WebConfig;
use crate::hub::{unix_now, Hub, Level};
use crate::pairing::{self, CodeState, Phones};
use crate::webguard::is_loopback;

/// How often the addresses are looked at, and sooner after one couldn't be opened.
const LOOK: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(5);

/// Connections from other devices at a time: from one address, and in all. A phone's browser opens
/// up to 6. This PC's own aren't counted.
const PER_ADDRESS: usize = 16;
const IN_ALL: usize = 64;
/// How long another device's connection may go without getting any of an answer: a request that
/// never ends, or a page left open. The browser opens a new one when it needs it.
const PATIENCE: Duration = Duration::from_secs(20);

/// A network with a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Net {
    Home,
    Tailscale,
}

impl Net {
    /// In the order they are offered to a phone.
    const ALL: [Net; 2] = [Net::Tailscale, Net::Home];

    fn at(self) -> usize {
        self as usize
    }

    fn name(self) -> &'static str {
        match self {
            Net::Home => "home network",
            Net::Tailscale => "Tailscale",
        }
    }
}

/// The network an address of this PC is on. None: this PC itself, or an internet address, which
/// only `[web] listen` can open and no switch covers.
pub fn net_of(ip: IpAddr) -> Option<Net> {
    match ip {
        ip if is_loopback(ip) => None,
        ip if pairing::is_tailscale(ip) => Some(Net::Tailscale),
        ip if pairing::is_private(ip) => Some(Net::Home),
        _ => None,
    }
}

/// This PC's address on each network, or why there is none.
#[derive(Debug, Clone)]
pub struct Found {
    pub home: Result<IpAddr, &'static str>,
    pub tailscale: Result<IpAddr, &'static str>,
}

impl Found {
    fn on(&self, net: Net) -> Result<IpAddr, &'static str> {
        match net {
            Net::Home => self.home,
            Net::Tailscale => self.tailscale,
        }
    }

    /// Ask Windows which address it would send from. Only that one: the addresses of virtual
    /// adapters (Docker, WSL, Hyper-V) are never opened.
    fn now() -> Self {
        Self::from(pairing::route("192.0.2.1:9"), pairing::route("100.100.100.100:9"))
    }

    /// `out` is the address used for the rest of the world, `tail` the one used for Tailscale.
    fn from(out: Option<IpAddr>, tail: Option<IpAddr>) -> Self {
        let home = match out {
            Some(IpAddr::V4(ip)) if ip.is_private() => Ok(ip.into()),
            Some(ip) if pairing::is_tailscale(ip) => Err("Windows sends everything through Tailscale now (an exit node), so this PC's home network address isn't known"),
            Some(ip) if !pairing::is_private(ip) && !ip.is_unspecified() => Err("this PC has an internet address, and the multiplexer never opens one by itself"),
            _ => Err("this PC isn't connected to a home network now"),
        };
        let tailscale = tail.filter(|ip| ip.is_ipv4() && pairing::is_tailscale(*ip)).ok_or("Tailscale isn't connected on this PC now");
        Self { home, tailscale }
    }
}

/// A connection's two ends. `local` is this PC's address the other side connected to.
#[derive(Debug, Clone, Copy)]
pub struct Conn {
    pub peer: SocketAddr,
    pub local: IpAddr,
}

/// The connections other devices have open, by address.
#[derive(Default)]
struct Callers(Mutex<HashMap<IpAddr, usize>>);

/// A place among `Callers`, given back when it is dropped.
struct Place(&'static Callers, IpAddr);

impl Callers {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<IpAddr, usize>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// None: there are too many already.
    fn place(&'static self, ip: IpAddr) -> Option<Place> {
        let ip = ip.to_canonical();
        let mut open = self.lock();
        if open.values().sum::<usize>() >= IN_ALL || open.get(&ip).is_some_and(|n| *n >= PER_ADDRESS) {
            return None;
        }
        *open.entry(ip).or_default() += 1;
        Some(Place(self, ip))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut open = self.0.lock();
        if let Some(n) = open.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                open.remove(&self.1);
            }
        }
    }
}

/// For the whole program: a restart or a new port doesn't start the count again.
static CALLERS: std::sync::LazyLock<Callers> = std::sync::LazyLock::new(Callers::default);

/// Another device's limits: its place, and when the connection ends unless it gets an answer.
struct Limits {
    _place: Place,
    patience: Duration,
    end: Pin<Box<tokio::time::Sleep>>,
}

/// A connection to the pages. This PC's own has no limits.
pub struct Line {
    tcp: TcpStream,
    limits: Option<Limits>,
}

impl Line {
    fn new(tcp: TcpStream, place: Option<Place>, patience: Duration) -> Self {
        Self { tcp, limits: place.map(|p| Limits { _place: p, patience, end: Box::pin(tokio::time::sleep(patience)) }) }
    }

    fn out_of_time(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        match self.limits.as_mut().map(|l| l.end.as_mut().poll(cx)) {
            Some(Poll::Ready(())) => Err(io::ErrorKind::TimedOut.into()),
            _ => Ok(()),
        }
    }

    /// Part of an answer went out: the time starts again.
    fn answered(&mut self, sent: Poll<io::Result<usize>>) -> Poll<io::Result<usize>> {
        if let (Some(l), Poll::Ready(Ok(1..))) = (&mut self.limits, &sent) {
            l.end.as_mut().reset(tokio::time::Instant::now() + l.patience);
        }
        sent
    }
}

impl AsyncRead for Line {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.out_of_time(cx)?;
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for Line {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.out_of_time(cx)?;
        let sent = Pin::new(&mut self.tcp).poll_write(cx, buf);
        self.answered(sent)
    }

    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        self.out_of_time(cx)?;
        let sent = Pin::new(&mut self.tcp).poll_write_vectored(cx, bufs);
        self.answered(sent)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.out_of_time(cx)?;
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

/// A listener that tells which of this PC's addresses each connection came in on.
pub struct Door {
    tcp: TcpListener,
    /// The one address it is for, or None: every address, so each connection is asked.
    ip: Option<IpAddr>,
}

impl Door {
    pub fn new(tcp: TcpListener, ip: IpAddr) -> Self {
        Self { tcp, ip: Some(ip).filter(|ip| !ip.to_canonical().is_unspecified()) }
    }
}

impl axum::serve::Listener for Door {
    type Io = Line;
    type Addr = Conn;

    async fn accept(&mut self) -> (Line, Conn) {
        loop {
            let (s, peer) = axum::serve::Listener::accept(&mut self.tcp).await;
            // A connection that can't say where it came in is dropped.
            let Some(local) = self.ip.or_else(|| s.local_addr().ok().map(|a| a.ip())) else { continue };
            if is_loopback(peer.ip()) {
                return (Line::new(s, None, PATIENCE), Conn { peer, local });
            }
            // So is one too many.
            if let Some(place) = CALLERS.place(peer.ip()) {
                return (Line::new(s, Some(place), PATIENCE), Conn { peer, local });
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Conn> {
        let a = self.tcp.local_addr()?;
        Ok(Conn { peer: a, local: self.ip.unwrap_or(a.ip()) })
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, Door>> for Conn {
    fn connect_info(s: axum::serve::IncomingStream<'_, Door>) -> Self {
        *s.remote_addr()
    }
}

/// One network, as the Configuration and Phones/Tablets pages show it.
#[derive(Debug, Clone, Serialize)]
pub struct NetView {
    /// "home" or "tailscale".
    pub net: Net,
    pub on: bool,
    /// Where a device can (or could) open the pages.
    pub url: Option<String>,
    /// It answers there now.
    pub open: bool,
    pub note: String,
    #[serde(skip)]
    pub ip: Option<IpAddr>,
}

impl Serialize for Net {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(match self {
            Net::Home => "home",
            Net::Tailscale => "tailscale",
        })
    }
}

type Asks = mpsc::UnboundedReceiver<oneshot::Sender<()>>;

#[derive(Default)]
struct State {
    /// The switches, by `Net::at`.
    on: [bool; 2],
    /// `tailscale` isn't in the file: a `listen` that covers Tailscale keeps it on.
    tailscale_unset: bool,
    port: u16,
    /// The address `[web] listen` turned out to be, or None if it couldn't be opened.
    listen: Option<IpAddr>,
    /// What `Opener` has open, and what it couldn't open and why.
    open: [Option<IpAddr>; 2],
    problem: [Option<(IpAddr, String)>; 2],
    ask: Option<mpsc::UnboundedSender<oneshot::Sender<()>>>,
}

impl State {
    /// `[web] listen` serves this address already.
    fn listened(&self, ip: IpAddr) -> bool {
        self.listen.map(|l| l.to_canonical()).is_some_and(|l| l == ip || (l.is_unspecified() && l.is_ipv4() && ip.is_ipv4()))
    }
}

pub struct Networks {
    s: Mutex<State>,
    find: Box<dyn Fn() -> Found + Send + Sync>,
    /// The address really bound for one of this PC's: itself, except in tests.
    bind_at: fn(IpAddr) -> IpAddr,
    /// This run of the mux has ended.
    over: AtomicBool,
}

impl Networks {
    pub fn new(web: &WebConfig) -> Self {
        Self::with(web, Found::now, |ip| ip)
    }

    pub fn with(web: &WebConfig, find: impl Fn() -> Found + Send + Sync + 'static, bind_at: fn(IpAddr) -> IpAddr) -> Self {
        let mut s = State { tailscale_unset: web.tailscale.is_none(), ..Default::default() };
        s.on[Net::Home.at()] = web.local_network;
        s.on[Net::Tailscale.at()] = web.tailscale();
        Self { s: Mutex::new(s), find: Box::new(find), bind_at, over: AtomicBool::new(false) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.s.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn on(&self, net: Net) -> bool {
        self.lock().on[net.at()]
    }

    /// The switches, used from the next request on. Follow it with `look`.
    pub fn set(&self, home: bool, tailscale: bool) {
        let mut s = self.lock();
        s.on[Net::Home.at()] = home;
        s.on[Net::Tailscale.at()] = tailscale;
        s.tailscale_unset = false;
    }

    /// The mux is starting again: a request that comes in on a connection still open from this run
    /// must not be answered from its old settings.
    pub fn end(&self) {
        self.over.store(true, Ordering::SeqCst);
    }

    pub fn over(&self) -> bool {
        self.over.load(Ordering::SeqCst)
    }

    /// May a connection that came in on this address of this PC be answered at all?
    pub fn allows(&self, local: IpAddr) -> bool {
        net_of(local).is_none_or(|n| self.on(n))
    }

    /// The pages are now served on this port, with `[web] listen` opened as `listen`. Whoever
    /// served them before gets no more questions.
    pub fn serving(&self, port: u16, listen: Option<IpAddr>) -> Asks {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut s = self.lock();
        (s.port, s.listen, s.open, s.problem, s.ask) = (port, listen, [None; 2], [None, None], Some(tx));
        if s.tailscale_unset && listen.is_some_and(|ip| ip.to_canonical().is_unspecified() || pairing::is_tailscale(ip)) {
            s.on[Net::Tailscale.at()] = true;
        }
        rx
    }

    /// `[web] listen` as opened, for the addresses a phone can use.
    pub fn listen_ip(&self) -> Option<IpAddr> {
        self.lock().listen
    }

    /// Open and close what is needed now, and wait until that is done (5 s at most).
    pub async fn look(&self) {
        if let Some(done) = self.poke() {
            let _ = tokio::time::timeout(Duration::from_secs(5), done).await;
        }
    }

    /// The same without waiting.
    pub fn poke(&self) -> Option<oneshot::Receiver<()>> {
        let (tx, rx) = oneshot::channel();
        self.lock().ask.as_ref()?.send(tx).ok()?;
        Some(rx)
    }

    async fn find(self: &Arc<Self>) -> Found {
        let me = self.clone();
        let failed = "Windows didn't say which address this PC has";
        tokio::task::spawn_blocking(move || (me.find)()).await.unwrap_or(Found { home: Err(failed), tailscale: Err(failed) })
    }

    /// Both networks as they are now. `wanted`: there is somebody to let in.
    pub async fn view(self: &Arc<Self>, wanted: bool) -> Vec<NetView> {
        let found = self.find().await;
        let s = self.lock();
        let one = |net: Net| {
            let (on, ip) = (s.on[net.at()], found.on(net));
            let url = ip.ok().map(|ip| format!("http://{}/", SocketAddr::new(ip, s.port)));
            let open = on && ip.is_ok_and(|ip| s.listened(ip) || s.open[net.at()] == Some(ip));
            let failed = s.problem[net.at()].as_ref().filter(|p| Ok(p.0) == ip).map(|p| p.1.as_str());
            let note = match (&url, ip) {
                _ if !on => "Off: devices on it can't connect.".to_string(),
                (_, Err(why)) => format!("No address: {why}. The multiplexer keeps looking."),
                (Some(url), _) if open => format!("In use: {url}"),
                (Some(url), _) => match failed {
                    Some(e) => format!("Can't open {url} ({e}). The multiplexer keeps trying."),
                    None if wanted => format!("Opening {url}"),
                    None => format!("Ready: {url} opens when you add a phone."),
                },
                (None, _) => String::new(),
            };
            NetView { net, on, url, open, note, ip: ip.ok() }
        };
        Net::ALL.map(one).into()
    }
}

/// A listener's task, which ends with this.
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Open {
    ip: IpAddr,
    /// The address really bound.
    at: SocketAddr,
    task: Task,
}

/// Opens and closes this PC's address on each network, for one `web::serve_on`. Dropping it
/// closes them.
pub struct Opener {
    nets: Arc<Networks>,
    phones: Arc<Phones>,
    hub: Arc<Hub>,
    port: u16,
    open: [Option<Open>; 2],
}

impl Opener {
    pub fn new(nets: Arc<Networks>, phones: Arc<Phones>, hub: Arc<Hub>, port: u16) -> Self {
        Self { nets, phones, hub, port, open: [None, None] }
    }

    /// Put things right for now; `serve` serves the pages on a new listener. `check`: also try
    /// whether what is open still answers (it may not after the network was away). Returns when
    /// to look again.
    pub async fn look<F: Future<Output = ()> + Send + 'static>(&mut self, check: bool, serve: impl Fn(Door) -> F) -> Duration {
        let found = self.nets.find().await;
        let mut next = LOOK;
        for net in Net::ALL {
            let wanted = self.phones.wanted(Instant::now(), unix_now());
            let ip = found.on(net).ok().filter(|ip| {
                let s = self.nets.lock();
                wanted && s.on[net.at()] && !s.listened(*ip)
            });
            if let Some(o) = &self.open[net.at()] {
                if ip != Some(o.ip) || o.task.0.is_finished() || (check && !answers(o.at).await) {
                    self.close(net, ip.is_none()).await;
                }
            }
            let Some(ip) = ip.filter(|_| self.open[net.at()].is_none()) else {
                if ip.is_none() {
                    self.nets.lock().problem[net.at()] = None;
                }
                continue;
            };
            let url = format!("http://{}/", SocketAddr::new(ip, self.port));
            let opened = async {
                let l = TcpListener::bind(((self.nets.bind_at)(ip), self.port)).await?;
                Ok::<_, std::io::Error>((l.local_addr()?, l))
            };
            match opened.await {
                Ok((at, l)) => {
                    let task = Task(tokio::spawn(serve(Door::new(l, ip))));
                    self.open[net.at()] = Some(Open { ip, at, task });
                    let mut s = self.nets.lock();
                    (s.open[net.at()], s.problem[net.at()]) = (Some(ip), None);
                    drop(s);
                    self.say(Level::Info, format!("paired devices can connect at {url} ({})", net.name()));
                }
                Err(e) => {
                    next = RETRY;
                    let e = e.to_string();
                    let known = self.nets.lock().problem[net.at()].replace((ip, e.clone()));
                    if known != Some((ip, e.clone())) {
                        self.say(Level::Warn, format!("paired devices can't connect over the {}: can't open {url} ({e}). The mux keeps trying", net.name()));
                    }
                }
            }
        }
        // A code that ends unused closes what was opened for it.
        match self.phones.code_state(Instant::now()) {
            CodeState::Active { seconds_left } => next.min(Duration::from_secs(seconds_left + 1)),
            _ => next,
        }
    }

    /// Close one, and wait until its port is free again. Its open connections end too.
    async fn close(&mut self, net: Net, for_good: bool) {
        let Some(mut o) = self.open[net.at()].take() else { return };
        o.task.0.abort();
        let _ = (&mut o.task.0).await;
        self.nets.lock().open[net.at()] = None;
        if for_good {
            self.say(Level::Info, format!("closed http://{}/ ({})", SocketAddr::new(o.ip, self.port), net.name()));
        }
    }

    fn say(&self, level: Level, text: String) {
        match level {
            Level::Warn => warn!("{text}"),
            _ => info!("{text}"),
        }
        self.hub.push("mux", level, text);
    }
}

/// Does our own listener still take connections?
async fn answers(at: SocketAddr) -> bool {
    matches!(tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(at)).await, Ok(Ok(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn which_network_an_address_is_on() {
        for a in ["192.168.1.5", "10.0.0.5", "172.16.0.5", "::ffff:192.168.1.5", "fd00::5", "fe80::5", "169.254.1.1"] {
            assert_eq!(net_of(ip(a)), Some(Net::Home), "{a}");
        }
        for a in ["100.64.0.5", "100.127.0.5", "::ffff:100.64.0.5", "fd7a:115c:a1e0::5"] {
            assert_eq!(net_of(ip(a)), Some(Net::Tailscale), "{a}");
        }
        for a in ["127.0.0.1", "::1", "::ffff:127.0.0.1", "203.0.113.5", "100.128.0.5", "2001:db8::1"] {
            assert_eq!(net_of(ip(a)), None, "{a}");
        }
    }

    #[test]
    fn only_a_private_address_is_found() {
        let from = |out: Option<&str>, tail: Option<&str>| Found::from(out.map(ip), tail.map(ip));
        let f = from(Some("192.168.1.5"), Some("100.64.0.5"));
        assert_eq!((f.home, f.tailscale), (Ok(ip("192.168.1.5")), Ok(ip("100.64.0.5"))));
        // Without Tailscale, Windows would send there from the usual address.
        assert!(from(Some("192.168.1.5"), Some("192.168.1.5")).tailscale.is_err());
        for (out, why) in [(Some("100.64.0.5"), "exit node"), (Some("203.0.113.5"), "internet"), (Some("169.254.1.1"), "isn't connected"), (Some("127.0.0.1"), "isn't connected"), (Some("0.0.0.0"), "isn't connected"), (None, "isn't connected")] {
            assert!(from(out, None).home.unwrap_err().contains(why), "{out:?}");
        }
    }

    #[test]
    fn a_listen_address_keeps_its_network_on() {
        let web = |tailscale| WebConfig { listen: "shack-pc:8088".into(), tailscale, ..Default::default() };
        for (set, listen, want) in [(None, "100.64.0.5", true), (None, "0.0.0.0", true), (None, "192.168.1.5", false), (Some(false), "0.0.0.0", false), (Some(false), "100.64.0.5", false), (Some(true), "127.0.0.1", true)] {
            let n = Networks::with(&web(set), Found::now, |ip| ip);
            let _asks = n.serving(8088, Some(ip(listen)));
            assert_eq!(n.on(Net::Tailscale), want, "{set:?} {listen}");
            // Off stays off when the pages move to another port.
            n.set(true, false);
            let _asks = n.serving(9000, Some(ip(listen)));
            assert!(!n.on(Net::Tailscale));
        }
    }

    #[tokio::test]
    async fn what_the_pages_are_told() {
        let web = WebConfig { tailscale: Some(true), ..Default::default() };
        let n = Arc::new(Networks::with(&web, || Found::from(Some("192.168.1.5".parse().unwrap()), None), |ip| ip));
        let _asks = n.serving(8088, Some(ip("127.0.0.1")));
        let v = n.view(false).await;
        assert_eq!((v[0].net, v[0].url.as_deref(), v[0].open), (Net::Tailscale, None, false));
        assert!(v[0].note.contains("Tailscale isn't connected"), "{}", v[0].note);
        assert_eq!((v[1].url.as_deref(), v[1].open), (Some("http://192.168.1.5:8088/"), false));
        assert!(v[1].note.contains("when you add a phone"), "{}", v[1].note);
        n.lock().problem[Net::Home.at()] = Some((ip("192.168.1.5"), "in use".into()));
        assert!(n.view(true).await[1].note.starts_with("Can't open http://192.168.1.5:8088/ (in use)"));
        let _asks = n.serving(8088, Some(ip("0.0.0.0")));
        let v = n.view(false).await;
        assert!(v[1].open && v[1].note == "In use: http://192.168.1.5:8088/");
        n.set(false, false);
        let v = n.view(true).await;
        assert!(v.iter().all(|v| !v.on && !v.open && v.note.starts_with("Off")));
    }

    #[test]
    fn other_devices_get_only_so_many_connections() {
        let all: &'static Callers = Box::leak(Box::default());
        let phone: Vec<Place> = (0..PER_ADDRESS).map(|_| all.place(ip("192.168.1.9")).unwrap()).collect();
        assert!(all.place(ip("192.168.1.9")).is_none());
        assert!(all.place(ip("::ffff:192.168.1.9")).is_none(), "the same address");
        let rest: Vec<Place> = (PER_ADDRESS..IN_ALL).map(|n| all.place(ip(&format!("10.0.0.{n}"))).unwrap()).collect();
        assert!(all.place(ip("192.168.1.10")).is_none());
        drop(phone);
        assert!(all.place(ip("192.168.1.9")).is_some());
        drop(rest);
        assert!(all.lock().is_empty());
    }

    #[tokio::test]
    async fn a_connection_ends_unless_it_gets_answers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        let all: &'static Callers = Box::leak(Box::default());
        let short = Duration::from_millis(400);
        let (mut other, tcp) = tokio::join!(async { TcpStream::connect(at).await.unwrap() }, async { l.accept().await.unwrap().0 });
        let mut line = Line::new(tcp, all.place(ip("192.168.1.9")), short);
        // Answers keep it open, well past the time.
        for _ in 0..4 {
            tokio::time::sleep(short / 2).await;
            line.write_all(b"x").await.unwrap();
        }
        // Bytes that never become a request don't.
        let feed = tokio::spawn(async move {
            while other.write_all(b"y").await.is_ok() {
                tokio::time::sleep(short / 8).await;
            }
        });
        let mut buf = [0u8; 16];
        let e = loop {
            match line.read(&mut buf).await {
                Ok(n) => assert_ne!(n, 0),
                Err(e) => break e,
            }
        };
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        drop(line);
        assert!(all.lock().is_empty());
        feed.abort();
    }
}
