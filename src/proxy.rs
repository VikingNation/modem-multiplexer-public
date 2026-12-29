//! Networking: one listener per VarAC-facing port, one persistent connection per modem port
//! of every modem (opened at start-up and reconnected when it drops), and one actor per
//! station that owns the `Core` state machine.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tracing::{debug, info, warn};

use crate::ardop::{Ardop, ALIVE_SECS};
use crate::ardop_host::{ArdopHost, HostOut};
use crate::config::{ModemType, Station, VersionReply};
use crate::core::{Core, Event, Modem, ModemSpec, Out, Port, State};
use crate::hub::{self, Connections, Control, Counters, HostStatus, Hub, InstanceStatus, Level};
use crate::saved::TxMemory;
use crate::traffic::Traffic;

static NEXT_GEN: AtomicU64 = AtomicU64::new(1);
const MODEM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Time between attempts to (re)connect to a modem port.
const MODEM_RETRY: Duration = Duration::from_secs(2);

/// To a VarAC connection's task.
enum AppMsg {
    Data(Vec<u8>),
    /// Close the connection; `reset` makes it a TCP reset (F15), which VarAC notices.
    Close { reset: bool },
}

/// Whose connection it is: VarAC's, or Winlink Express's to the modem with this index.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Client {
    VarAC,
    Express(usize),
}

impl Client {
    fn name(self) -> &'static str {
        match self {
            Client::VarAC => "VarAC",
            Client::Express(_) => "Winlink Express",
        }
    }
}

enum Ev {
    AppOpened { client: Client, port: Port, gen: u64, writer: mpsc::UnboundedSender<AppMsg>, peer: String },
    App { client: Client, port: Port, gen: u64, bytes: Vec<u8>, at: Instant },
    AppClosed { client: Client, port: Port, gen: u64, why: String },
    ModemOpened { m: usize, port: Port, gen: u64, writer: mpsc::UnboundedSender<Vec<u8>>, addr: String },
    Modem { m: usize, port: Port, gen: u64, bytes: Vec<u8>, at: Instant },
    ModemClosed { m: usize, port: Port, gen: u64, why: String },
    /// The version a modem's program file gives, read in the background.
    ProgramVersion { m: usize, version: String },
}

/// Run one station until its actor ends. Every task it starts is owned by `tasks`, so
/// aborting this future (a restart from the configuration page) closes all its sockets.
/// `retry_bind`: on a restart, wait up to 5 s for the old run's ports to be released.
pub async fn run_station(
    st: Station,
    traffic: Traffic,
    hub: Arc<Hub>,
    tx_memory: Arc<TxMemory>,
    retry_bind: bool,
) -> Result<()> {
    let name = st.name.clone();
    let reset = st.fixups.reset_app_on_modem_close;
    let specs = st
        .modems
        .iter()
        .map(|(m, fx)| ModemSpec { name: m.name.clone(), modem: m.kind.modem(), fx: fx.clone(), listen: m.listen })
        .collect();
    // ARDOP modems talk through a translator (src/ardop.rs); the others as they are.
    let ardop: Vec<Option<Ardop>> =
        st.modems.iter().map(|(m, _)| (m.kind == ModemType::Ardop).then(|| Ardop::with_burst(m.burst_call))).collect();
    let mut core = Core::with_modems(st.fixups.clone(), specs, st.tx);
    if let Some(g) = st.relisten_guard_secs {
        core.set_relisten_guard(g);
    }
    core.set_version_replies(&st.version_replies);
    for (m, _) in ardop.iter().enumerate().filter(|(_, a)| a.is_some()) {
        core.hold_kiss_in_session(m);
    }
    let modem_addrs: Vec<String> = st
        .modems
        .iter()
        .map(|(m, _)| format!("{}:{}", m.host, m.cmd_port))
        .collect();
    let ctrl_rx = hub.register(InstanceStatus {
        name: name.clone(),
        listen: format!("{}:{}", st.listen_host, st.listen_cmd_port),
        modem: modem_addrs.join(", "),
        has_kiss: st.listen_kiss_port.is_some(),
        core: core.status(Instant::now()),
        state_since: hub::unix_now(),
        connections: Connections::default(),
        modem_links: Connections::default(),
        counters: Counters::default(),
        version: None,
        modem_last_rx: None,
        rig: None,
        host: None,
    });
    let (ev_tx, ev_rx) = mpsc::channel::<Ev>(1024);
    let mut tasks = JoinSet::new();

    let mut listen = vec![(Port::Cmd, st.listen_cmd_port), (Port::Data, st.listen_data_port())];
    listen.extend(st.listen_kiss_port.map(|k| (Port::Kiss, k)));
    for (port, lp) in listen {
        let addr = format!("{}:{}", st.listen_host, lp);
        let listener = bind(&addr, retry_bind)
            .await
            .with_context(|| format!("{name}: cannot listen on {addr} ({port}); is VARA or Mercury still using it?"))?;
        info!(inst = %name, "{port}: VarAC {addr}");
        tasks.spawn(accept_loop(name.clone(), Client::VarAC, port, listener, ev_tx.clone()));
    }
    // Winlink Express's own ARDOP may still have its port: VarAC doesn't wait for that.
    let mut host_ports = Vec::new();
    for (m, (mc, _)) in st.modems.iter().enumerate() {
        let Some(p) = mc.host_port.filter(|_| mc.kind == ModemType::Ardop) else {
            host_ports.push(None);
            continue;
        };
        host_ports.push(Some(format!("{}:{p}", st.listen_host)));
        for (port, p) in [(Port::Cmd, p), (Port::Data, p + 1)] {
            tasks.spawn(host_loop(name.clone(), m, port, format!("{}:{p}", st.listen_host), ev_tx.clone()));
        }
    }
    for (m, (mc, _)) in st.modems.iter().enumerate() {
        let mut ports = vec![(Port::Cmd, mc.cmd_port), (Port::Data, mc.data_port())];
        // ARDOP has no KISS port: its broadcasts use the other two (src/ardop_fec.rs).
        if st.listen_kiss_port.is_some() && mc.kind != ModemType::Ardop {
            ports.extend(mc.kiss_port.map(|k| (Port::Kiss, k)));
        }
        for (port, mp) in ports {
            let addr = format!("{}:{}", mc.host, mp);
            info!(inst = %name, "{port}: modem {} at {addr}", mc.name);
            tasks.spawn(modem_loop(name.clone(), m, port, addr, ev_tx.clone()));
        }
    }
    // Mercury's own answer doesn't give its version: read it from the program, for the client.
    for (m, (mc, _)) in st.modems.iter().enumerate() {
        let compatible = matches!(st.version_replies.get(m), Some(VersionReply::Compatible(_)));
        let Some(path) = mc.program.clone().filter(|_| compatible && mc.kind.modem().is_none_or(|k| k == Modem::Mercury)) else {
            continue;
        };
        let (kind, ev_tx) = (mc.kind, ev_tx.clone());
        tasks.spawn(async move {
            let v = tokio::task::spawn_blocking(move || crate::launcher::program_version(path.trim(), kind)).await;
            if let Ok(Some(version)) = v {
                let _ = ev_tx.send(Ev::ProgramVersion { m, version }).await;
            }
        });
    }
    drop(ev_tx);

    actor(name, core, ardop, host_ports, reset, ev_rx, ctrl_rx, traffic, hub, tx_memory).await;
    drop(tasks);
    Ok(())
}

/// Bind a listening port; with `retry`, keep trying for 5 s (a restart: the old run's sockets
/// may not be closed yet).
pub async fn bind(addr: &str, retry: bool) -> std::io::Result<TcpListener> {
    let mut tries = if retry { 20 } else { 1 };
    loop {
        match TcpListener::bind(addr).await {
            Ok(l) => return Ok(l),
            Err(e) if tries > 1 && e.kind() == std::io::ErrorKind::AddrInUse => {
                tries -= 1;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Listen for Winlink Express on one port, waiting for it if another program has it.
async fn host_loop(name: String, m: usize, port: Port, addr: String, ev_tx: mpsc::Sender<Ev>) {
    let mut warned = false;
    let listener = loop {
        match TcpListener::bind(&addr).await {
            Ok(l) => break l,
            Err(e) => {
                if !std::mem::replace(&mut warned, true) {
                    warn!(inst = %name, "{port}: cannot listen on {addr} for Winlink Express: {e}. Is its own ARDOP running there? Close its ARDOP session; retrying every {}s", MODEM_RETRY.as_secs());
                }
                tokio::time::sleep(MODEM_RETRY).await;
            }
        }
    };
    info!(inst = %name, "{port}: Winlink Express {addr}");
    accept_loop(name, Client::Express(m), port, listener, ev_tx).await;
}

/// Accept VarAC's (or Winlink Express's) connections on one port. Whether one is kept is the actor's decision.
async fn accept_loop(name: String, client: Client, port: Port, listener: TcpListener, ev_tx: mpsc::Sender<Ev>) {
    // The connections' tasks end with this one.
    let mut conns = JoinSet::new();
    loop {
        while conns.try_join_next().is_some() {}
        let (app, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                warn!(inst = %name, "{port}: accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
        };
        let _ = app.set_nodelay(true);
        let gen = NEXT_GEN.fetch_add(1, Ordering::Relaxed);
        let (wtx, wrx) = mpsc::unbounded_channel();
        if ev_tx.send(Ev::AppOpened { client, port, gen, writer: wtx, peer: peer.to_string() }).await.is_err() {
            return;
        }
        conns.spawn(app_conn(client, port, gen, app, wrx, ev_tx.clone()));
    }
}

/// One VarAC connection: bytes in to the actor, writes and close requests from it.
async fn app_conn(client: Client, port: Port, gen: u64, app: TcpStream, mut wrx: mpsc::UnboundedReceiver<AppMsg>, ev_tx: mpsc::Sender<Ev>) {
    let (mut ar, mut aw) = app.into_split();
    let mut buf = vec![0u8; 16 * 1024];
    let mut reset = false;
    let who = client.name();
    let why = loop {
        tokio::select! {
            r = ar.read(&mut buf) => match r {
                Ok(0) => break format!("{who} closed the connection"),
                Err(e) => break format!("{who} read error: {e}"),
                Ok(n) => {
                    let ev = Ev::App { client, port, gen, bytes: buf[..n].to_vec(), at: Instant::now() };
                    if ev_tx.send(ev).await.is_err() { break "shutting down".into(); }
                }
            },
            w = wrx.recv() => match w {
                Some(AppMsg::Data(b)) => if let Err(e) = aw.write_all(&b).await { break format!("{who} write error: {e}"); },
                Some(AppMsg::Close { reset: r }) => { reset = r; break "closed by the multiplexer".into() }
                None => break "shutting down".into(),
            },
        }
    };
    // F15: VarAC only notices a reset, not a normal close, so make the close a reset.
    let why = match (reset, ar.reunite(aw)) {
        (true, Ok(app)) => match app.set_zero_linger() {
            Ok(()) => format!("{why}; reset so VarAC reconnects"),
            Err(e) => format!("{why} (could not reset VarAC's connection: {e})"),
        },
        _ => why,
    };
    let _ = ev_tx.send(Ev::AppClosed { client, port, gen, why }).await;
}

/// Keep one modem port connected: connect, shuttle bytes until it drops, then try again.
async fn modem_loop(name: String, m: usize, port: Port, addr: String, ev_tx: mpsc::Sender<Ev>) {
    let mut failures = 0u32;
    loop {
        let sock = match tokio::time::timeout(MODEM_CONNECT_TIMEOUT, TcpStream::connect(&addr)).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                if failures == 0 {
                    warn!(inst = %name, "{port}: modem {addr} refused: {e}. Is the modem running? Retrying every {}s", MODEM_RETRY.as_secs());
                }
                failures += 1;
                tokio::time::sleep(MODEM_RETRY).await;
                continue;
            }
            Err(_) => {
                if failures == 0 {
                    warn!(inst = %name, "{port}: timed out connecting to modem {addr}; retrying");
                }
                failures += 1;
                tokio::time::sleep(MODEM_RETRY).await;
                continue;
            }
        };
        failures = 0;
        let _ = sock.set_nodelay(true);
        let gen = NEXT_GEN.fetch_add(1, Ordering::Relaxed);
        let (wtx, mut wrx) = mpsc::unbounded_channel::<Vec<u8>>();
        if ev_tx.send(Ev::ModemOpened { m, port, gen, writer: wtx, addr: addr.clone() }).await.is_err() {
            return;
        }
        let (mut mr, mut mw) = sock.into_split();
        let mut buf = vec![0u8; 16 * 1024];
        let why = loop {
            tokio::select! {
                r = mr.read(&mut buf) => match r {
                    Ok(0) => break "modem closed the connection".to_string(),
                    Err(e) => break format!("modem read error: {e}"),
                    Ok(n) => {
                        let ev = Ev::Modem { m, port, gen, bytes: buf[..n].to_vec(), at: Instant::now() };
                        if ev_tx.send(ev).await.is_err() { return; }
                    }
                },
                w = wrx.recv() => match w {
                    Some(b) => if let Err(e) = mw.write_all(&b).await { break format!("modem write error: {e}"); },
                    None => return,
                },
            }
        };
        let _ = mw.shutdown().await;
        if ev_tx.send(Ev::ModemClosed { m, port, gen, why }).await.is_err() {
            return;
        }
        tokio::time::sleep(MODEM_RETRY).await;
    }
}

fn event_level(e: &Event) -> Level {
    match e {
        Event::DataLoss { .. }
        | Event::UnsentAcked { .. }
        | Event::DrainThenClosed { .. }
        | Event::LeakedBuffer { .. }
        | Event::WatchdogFired
        | Event::AbortFallback { .. }
        | Event::ModemSilent { .. }
        | Event::ListenModeFailed(_)
        | Event::Data2gBroadcastRefused { .. }
        | Event::BroadcastTooLong { .. }
        | Event::BroadcastDropped { .. }
        | Event::SessionModemLost { .. }
        | Event::CallNotSent { .. }
        | Event::HeldNotSent { .. }
        | Event::SecondModemKeyed { .. }
        | Event::PttStuck { .. }
        | Event::CallOnOtherModem { .. }
        | Event::DataFramingLost { .. } => Level::Warn,
        Event::KeepaliveRemoved { .. }
        | Event::ReplySwallowed(_)
        | Event::BitrateRewritten { .. }
        | Event::BufferEstimated { .. } => Level::Debug,
        _ => Level::Info,
    }
}

/// Console and web UI log line.
fn note(hub: &Hub, name: &str, level: Level, text: String) {
    match level {
        Level::Warn => warn!(inst = %name, "{text}"),
        Level::Info => info!(inst = %name, "{text}"),
        Level::Debug => debug!(inst = %name, "{text}"),
    }
    hub.push(name, level, text);
}

type Conns<T> = HashMap<Port, (u64, mpsc::UnboundedSender<T>)>;

/// Bytes an ARDOP modem's translator made for Core (in VARA's format), logged as such.
fn to_core(core: &mut Core, traffic: &Traffic, tag: Option<&str>, m: usize, port: Port, at: Instant, b: &[u8]) -> Vec<Out> {
    traffic.bytes(port, "ardop>core", tag, b);
    match port {
        Port::Cmd => core.modem_cmd(m, at, b),
        Port::Data => core.modem_data(m, at, b),
        Port::Kiss => core.modem_kiss(m, at, b),
    }
}

/// What an ARDOP translator sends its modem of its own accord: after a line from ARDOP, or on the
/// keepalive timer.
fn ardop_send(traffic: &Traffic, tag: Option<&str>, conns: &Conns<Vec<u8>>, out: Vec<(Port, Vec<u8>)>) {
    for (p, b) in out {
        traffic.bytes(p, "mux>modem", tag, &b);
        if let Some((_, w)) = conns.get(&p) {
            let _ = w.send(b);
        }
    }
}

/// The ARDOP translator's notes: the log (debug) and the traffic log.
fn ardop_notes(hub: &Hub, name: &str, traffic: &Traffic, tag: Option<&str>, notes: &[String]) {
    for n in notes {
        traffic.modem_note(tag, n);
        // What didn't go out (CQ, broadcasts) and ARDOP's faults are worth seeing.
        let level = if n.contains("not transmitted") {
            Level::Warn
        } else if n.contains("has no") || n.contains("FAULT") || n.contains("WRONG") {
            Level::Info
        } else {
            Level::Debug
        };
        note(hub, name, level, n.clone());
    }
}

/// Winlink Express's side of an ARDOP modem.
struct Express {
    listen: String,
    host: ArdopHost,
    conns: Conns<AppMsg>,
}

/// What an Express connection's state machine asks for: bytes both ways, closing Express's
/// connections and, once ARDOP is quiet, giving the modem back to VarAC.
#[allow(clippy::too_many_arguments)] // the station task's own state
fn express_out(
    hub: &Hub,
    name: &str,
    traffic: &Traffic,
    tag: Option<&str>,
    m: usize,
    core: &mut Core,
    ardop: &mut Ardop,
    x: &mut Express,
    modem: &Conns<Vec<u8>>,
    o: HostOut,
) -> Vec<Out> {
    for n in &o.notes {
        traffic.modem_note(tag, n);
        note(hub, name, Level::Info, n.clone());
    }
    for (p, b) in o.to_host {
        traffic.bytes(p, "mux>host", tag, &b);
        if let Some((_, w)) = x.conns.get(&p) {
            let _ = w.send(AppMsg::Data(b));
        }
    }
    if o.close {
        for (_, (_, w)) in x.conns.drain() {
            let _ = w.send(AppMsg::Close { reset: false });
        }
    }
    ardop_send(traffic, tag, modem, o.to_modem);
    if !o.done {
        return Vec::new();
    }
    note(hub, name, Level::Info, "ARDOP is VarAC's again after Winlink Express".into());
    ardop_send(traffic, tag, modem, ardop.opened().to_modem);
    let now = Instant::now();
    let mut outs = core.modem_cmd_opened(m, now);
    outs.extend(core.hold(now, false));
    outs
}

fn is_current<T>(conns: &Conns<T>, port: Port, gen: u64) -> bool {
    conns.get(&port).is_some_and(|(g, _)| *g == gen)
}

fn conn_flags<T>(conns: &Conns<T>) -> Connections {
    Connections {
        cmd: conns.contains_key(&Port::Cmd),
        data: conns.contains_key(&Port::Data),
        kiss: conns.contains_key(&Port::Kiss),
    }
}

#[allow(clippy::too_many_arguments)] // the station task's inputs, each used once
async fn actor(
    name: String,
    mut core: Core,
    mut ardop: Vec<Option<Ardop>>,
    host_ports: Vec<Option<String>>,
    reset_on_modem_close: bool,
    mut ev_rx: mpsc::Receiver<Ev>,
    mut ctrl_rx: mpsc::UnboundedReceiver<Control>,
    traffic: Traffic,
    hub: Arc<Hub>,
    tx_memory: Arc<TxMemory>,
) {
    let names = core.modem_names();
    let multi = names.len() > 1;
    // In the logs, a modem is named only when the station has more than one.
    let tag = |m: usize| if multi { Some(names[m].as_str()) } else { None };
    let label = |m: usize| if multi { format!("{} ", names[m]) } else { String::new() };
    let mut apps: Conns<AppMsg> = HashMap::new();
    let mut modems: Vec<Conns<Vec<u8>>> = vec![HashMap::new(); names.len()];
    let mut express: Vec<Option<Express>> = host_ports
        .into_iter()
        .map(|p| p.map(|listen| Express { listen, host: ArdopHost::new(), conns: HashMap::new() }))
        .collect();
    let any_modem = |modems: &Vec<Conns<Vec<u8>>>| modems.iter().any(|c| c.contains_key(&Port::Cmd));
    // ARDOP has no IAMALIVE of its own (src/ardop.rs).
    let has_ardop = ardop.iter().any(Option::is_some);
    let mut alive = tokio::time::interval(Duration::from_secs(ALIVE_SECS));
    alive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let wake = core
            .next_deadline()
            .into_iter()
            .chain(express.iter().flatten().filter_map(|x| x.host.next_deadline()))
            .min()
            .map(tokio::time::Instant::from_std)
            .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600));
        let outs = tokio::select! {
            ev = ev_rx.recv() => {
                let Some(ev) = ev else { break };
                match ev {
                    Ev::AppOpened { client: Client::Express(m), port, gen, writer, peer } => {
                        let taken = express.iter().flatten().any(|x| x.host.has_modem());
                        let (Some(x), Some(a)) = (express[m].as_mut(), ardop[m].as_mut()) else { continue };
                        let now = Instant::now();
                        let refused = match port {
                            // Express opens this one second.
                            Port::Data => (!x.host.connected()).then_some("it has no command connection"),
                            _ if taken => Some("ARDOP is still busy with an earlier connection"),
                            _ if !modems[m].contains_key(&Port::Cmd) || !modems[m].contains_key(&Port::Data) => Some("ARDOP is not running"),
                            _ if !core.can_hold(now) || !a.is_idle() => Some("VarAC's call, session or broadcast is not over"),
                            _ => None,
                        };
                        if let Some(why) = refused {
                            let _ = writer.send(AppMsg::Close { reset: false });
                            note(&hub, &name, Level::Warn, format!("{port}: Winlink Express connected from {peer} but {why}; closed"));
                            continue;
                        }
                        if let Some((_, old)) = x.conns.insert(port, (gen, writer)) {
                            let _ = old.send(AppMsg::Close { reset: false });
                        }
                        note(&hub, &name, Level::Info, format!("{port}: Winlink Express connected from {peer}"));
                        traffic.modem_note(tag(m), &format!("Winlink Express {port} opened from {peer}"));
                        if port != Port::Cmd {
                            Vec::new()
                        } else {
                            let version = core.status(now).modems[m].version.clone();
                            let o = x.host.take(now, a.state_asked(), version);
                            // For VarAC's side the modem is gone until Express gives it back.
                            a.closed(Port::Cmd);
                            let mut outs = core.modem_cmd_closed(m, now);
                            outs.extend(core.hold(now, true));
                            outs.extend(express_out(&hub, &name, &traffic, tag(m), m, &mut core, a, x, &modems[m], o));
                            outs
                        }
                    }
                    Ev::App { client: Client::Express(m), port, gen, bytes, at } => {
                        let (Some(x), Some(a)) = (express[m].as_mut(), ardop[m].as_mut()) else { continue };
                        if !is_current(&x.conns, port, gen) { continue; }
                        traffic.bytes(port, "host>mux", tag(m), &bytes);
                        let o = x.host.from_host(port, &bytes, at);
                        express_out(&hub, &name, &traffic, tag(m), m, &mut core, a, x, &modems[m], o)
                    }
                    Ev::AppClosed { client: Client::Express(m), port, gen, why } => {
                        let (Some(x), Some(a)) = (express[m].as_mut(), ardop[m].as_mut()) else { continue };
                        if !is_current(&x.conns, port, gen) { continue; }
                        x.conns.remove(&port);
                        note(&hub, &name, Level::Info, format!("{port}: {why}"));
                        traffic.modem_note(tag(m), &format!("Winlink Express {port} closed: {why}"));
                        // Without its data connection a session is no use either.
                        let o = x.host.host_gone(Instant::now());
                        express_out(&hub, &name, &traffic, tag(m), m, &mut core, a, x, &modems[m], o)
                    }
                    Ev::AppOpened { client: Client::VarAC, port, gen, writer, peer } => {
                        if !any_modem(&modems) {
                            // No modem, no VarAC connection.
                            let _ = writer.send(AppMsg::Close { reset: false });
                            note(&hub, &name, Level::Warn, format!(
                                "{port}: VarAC connected from {peer} but no modem is connected; closed. Is the modem running?"
                            ));
                            continue;
                        }
                        let outs = match port {
                            Port::Cmd => core.app_cmd_reset(Instant::now()),
                            Port::Kiss => {
                                core.app_kiss_opened();
                                Vec::new()
                            }
                            Port::Data => Vec::new(),
                        };
                        let msg = match apps.insert(port, (gen, writer)) {
                            Some((_, old)) => {
                                let _ = old.send(AppMsg::Close { reset: false });
                                format!("{port}: new VarAC connection from {peer} replaces the old one")
                            }
                            None => format!("{port}: VarAC connected from {peer}"),
                        };
                        note(&hub, &name, Level::Info, msg);
                        traffic.note(&format!("{port} opened from {peer}"));
                        outs
                    }
                    Ev::App { client: Client::VarAC, port, gen, bytes, at } => {
                        if !is_current(&apps, port, gen) { continue; }
                        traffic.bytes(port, "app>mux", None, &bytes);
                        match port {
                            Port::Cmd => core.app_cmd(at, &bytes),
                            Port::Data => core.app_data(at, &bytes),
                            Port::Kiss => core.app_kiss(at, &bytes),
                        }
                    }
                    Ev::AppClosed { client: Client::VarAC, port, gen, why } => {
                        if !is_current(&apps, port, gen) { continue; }
                        apps.remove(&port);
                        note(&hub, &name, Level::Info, format!("{port}: VarAC closed ({why})"));
                        traffic.note(&format!("{port} closed: {why}"));
                        if port == Port::Cmd { core.app_cmd_closed(Instant::now()) } else { Vec::new() }
                    }
                    Ev::ModemOpened { m, port, gen, writer, addr } => {
                        // ARDOP: its start-up commands go first, before Core's setup.
                        if let (Port::Cmd, Some(a)) = (port, ardop[m].as_mut()) {
                            for (p, b) in a.opened().to_modem {
                                traffic.bytes(p, "mux>modem", tag(m), &b);
                                let _ = writer.send(b);
                            }
                        }
                        modems[m].insert(port, (gen, writer));
                        note(&hub, &name, Level::Info, format!("{port}: connected to the {}modem at {addr}", label(m)));
                        traffic.modem_note(tag(m), &format!("modem {port} connected to {addr}"));
                        // Never while Express has it: losing the modem ended that.
                        if port == Port::Cmd { core.modem_cmd_opened(m, Instant::now()) } else { Vec::new() }
                    }
                    Ev::Modem { m, port, gen, bytes, at } => {
                        if !is_current(&modems[m], port, gen) { continue; }
                        if let (Some(x), Some(a)) = (express[m].as_mut().filter(|x| x.host.has_modem()), ardop[m].as_mut()) {
                            traffic.bytes(port, "modem>host", tag(m), &bytes);
                            let o = x.host.from_modem(port, &bytes, at);
                            express_out(&hub, &name, &traffic, tag(m), m, &mut core, a, x, &modems[m], o)
                        } else {
                        traffic.bytes(port, "modem>mux", tag(m), &bytes);
                        match ardop[m].as_mut() {
                            Some(a) => {
                                let t = a.from_modem(port, &bytes, at);
                                let mut outs = Vec::new();
                                ardop_notes(&hub, &name, &traffic, tag(m), &t.notes);
                                ardop_send(&traffic, tag(m), &modems[m], t.to_modem);
                                for (p, b) in t.to_core {
                                    outs.extend(to_core(&mut core, &traffic, tag(m), m, p, at, &b));
                                }
                                outs
                            }
                            None => match port {
                                Port::Cmd => core.modem_cmd(m, at, &bytes),
                                Port::Data => core.modem_data(m, at, &bytes),
                                Port::Kiss => core.modem_kiss(m, at, &bytes),
                            },
                        }
                        }
                    }
                    Ev::ProgramVersion { m, version } => {
                        core.set_program_version(m, version);
                        Vec::new()
                    }
                    Ev::ModemClosed { m, port, gen, why } => {
                        if !is_current(&modems[m], port, gen) { continue; }
                        modems[m].remove(&port);
                        if let Some(a) = ardop[m].as_mut() {
                            a.closed(port);
                        }
                        traffic.modem_note(tag(m), &format!("modem {port} closed: {why}"));
                        let mut released = Vec::new();
                        if let (Some(x), Some(a)) = (express[m].as_mut().filter(|x| x.host.has_modem()), ardop[m].as_mut()) {
                            if port == Port::Cmd {
                                for (_, (_, w)) in x.conns.drain() {
                                    let _ = w.send(AppMsg::Close { reset: false });
                                }
                                x.host.modem_lost();
                                released = core.hold(Instant::now(), false);
                            } else {
                                // ARDOP still takes commands: hand it back as usual.
                                let o = x.host.host_gone(Instant::now());
                                released = express_out(&hub, &name, &traffic, tag(m), m, &mut core, a, x, &modems[m], o);
                            }
                        }
                        let mut outs = if port == Port::Cmd { core.modem_cmd_closed(m, Instant::now()) } else { Vec::new() };
                        // F15: with one modem, VarAC's connection on this port goes too (reset, so
                        // VarAC notices and reconnects once the modem is back). With several,
                        // VarAC stays while any modem is up: a modem that comes back gets VarAC's
                        // setup again from the mux.
                        let close: Vec<Port> = if !multi {
                            vec![port]
                        } else if !any_modem(&modems) {
                            vec![Port::Cmd, Port::Data, Port::Kiss]
                        } else {
                            Vec::new()
                        };
                        let mut closed_app = false;
                        for p in close {
                            if let Some((_, w)) = apps.remove(&p) {
                                let _ = w.send(AppMsg::Close { reset: reset_on_modem_close });
                                closed_app = true;
                                if p == Port::Cmd {
                                    outs.extend(core.app_cmd_closed(Instant::now()));
                                }
                            }
                        }
                        let also = if closed_app { "; VarAC's connection closed" } else { "" };
                        note(&hub, &name, Level::Warn, format!("{port}: {}modem connection lost ({why}){also}; reconnecting", label(m)));
                        outs.extend(released);
                        outs
                    }
                }
            }
            Some(c) = ctrl_rx.recv() => match c {
                Control::ForceDisconnect { by } => {
                    traffic.note(&format!("{by}: force disconnect"));
                    let mut outs = core.force_disconnect(Instant::now());
                    for (m, x) in express.iter_mut().enumerate() {
                        if let (Some(x), Some(a)) = (x, ardop[m].as_mut()) {
                            let o = x.host.force_disconnect();
                            outs.extend(express_out(&hub, &name, &traffic, tag(m), m, &mut core, a, x, &modems[m], o));
                        }
                    }
                    outs
                }
                Control::SetTxModem { modem, by } => {
                    traffic.note(&format!("{by}: TX modem {modem}"));
                    match core.set_tx_modem(Instant::now(), &modem) {
                        Ok(outs) => outs,
                        Err(e) => {
                            note(&hub, &name, Level::Warn, e);
                            Vec::new()
                        }
                    }
                }
            },
            _ = alive.tick(), if has_ardop => {
                let mut outs = Vec::new();
                for (m, a) in ardop.iter_mut().enumerate() {
                    if express[m].as_ref().is_some_and(|x| x.host.has_modem()) {
                        // Express has it: VarAC still needs its IAMALIVE, if this is its modem.
                        if core.is_tx(m) {
                            outs.push(Out::ToApp(Port::Cmd, b"IAMALIVE\r".to_vec()));
                        }
                        continue;
                    }
                    let Some(a) = a.as_mut().filter(|_| modems[m].contains_key(&Port::Cmd)) else { continue };
                    let t = a.ask_alive();
                    ardop_notes(&hub, &name, &traffic, tag(m), &t.notes);
                    ardop_send(&traffic, tag(m), &modems[m], t.to_modem);
                    for (p, b) in t.to_core {
                        outs.extend(to_core(&mut core, &traffic, tag(m), m, p, Instant::now(), &b));
                    }
                }
                outs
            }
            _ = tokio::time::sleep_until(wake) => {
                let now = Instant::now();
                let mut outs = core.tick(now);
                for (m, x) in express.iter_mut().enumerate() {
                    if let (Some(x), Some(a)) = (x, ardop[m].as_mut()) {
                        let o = x.host.tick(now);
                        outs.extend(express_out(&hub, &name, &traffic, tag(m), m, &mut core, a, x, &modems[m], o));
                    }
                }
                outs
            }
        };
        let mut changed_state = false;
        let mut counted: Vec<Event> = Vec::new();

        // A queue: an ARDOP modem's replies, made by its translator, go back into Core and
        // can add more.
        let mut queue: std::collections::VecDeque<Out> = outs.into();
        while let Some(o) = queue.pop_front() {
            match o {
                Out::ToApp(port, b) => {
                    traffic.bytes(port, "mux>app", None, &b);
                    match apps.get(&port) {
                        Some((_, w)) => {
                            let _ = w.send(AppMsg::Data(b));
                        }
                        None => debug!(inst = %name, "{port}: no VarAC connection; {} bytes not delivered", b.len()),
                    }
                }
                // Core takes the modem for closed, and answers VarAC itself.
                Out::ToModem(m, port, b) if express[m].as_ref().is_some_and(|x| x.host.has_modem()) => {
                    traffic.bytes(port, "mux>modem (Winlink Express has it, not sent)", tag(m), &b);
                }
                Out::ToModem(m, port, b) => {
                    let wire = match ardop[m].as_mut() {
                        Some(a) => {
                            traffic.bytes(port, "core>ardop", tag(m), &b);
                            let t = a.from_core(port, &b);
                            ardop_notes(&hub, &name, &traffic, tag(m), &t.notes);
                            for (p, r) in t.to_core {
                                queue.extend(to_core(&mut core, &traffic, tag(m), m, p, Instant::now(), &r));
                            }
                            t.to_modem
                        }
                        None => vec![(port, b)],
                    };
                    for (port, b) in wire {
                        match modems[m].get(&port) {
                            Some((_, w)) => {
                                traffic.bytes(port, "mux>modem", tag(m), &b);
                                let _ = w.send(b);
                            }
                            // Its own direction, so the log doesn't show it as sent.
                            None => {
                                traffic.bytes(port, "mux>modem (not connected, not sent)", tag(m), &b);
                                debug!(inst = %name, "{port}: {}modem not connected; {} bytes not sent", label(m), b.len());
                            }
                        }
                    }
                }
                Out::Event(e) => {
                    traffic.event(&e);
                    // Phase 2: remember the TX modem across restarts.
                    if let Event::TxModemChanged { to, .. } = &e {
                        if let Err(err) = tx_memory.set(&name, to) {
                            note(&hub, &name, Level::Warn, format!("TX modem not saved: {err:#}"));
                        }
                    }
                    note(&hub, &name, event_level(&e), e.to_string());
                    changed_state |= matches!(e, Event::State { .. });
                    counted.push(e);
                }
                Out::ModemEvent(m, e) => {
                    traffic.modem_event(tag(m), &e);
                    let text = if multi { format!("[{}] {e}", names[m]) } else { e.to_string() };
                    note(&hub, &name, event_level(&e), text);
                    counted.push(e);
                }
            }
        }

        let mut status = core.status(Instant::now());
        let host = express.iter().enumerate().find_map(|(m, x)| x.as_ref().map(|x| (m, x))).map(|(m, x)| HostStatus {
            modem: names[m].clone(),
            listen: x.listen.clone(),
            connected: x.host.connected(),
            returning: x.host.has_modem() && !x.host.connected(),
        });
        let mut held = false;
        for (m, x) in express.iter().enumerate() {
            if let Some(x) = x.as_ref().filter(|x| x.host.has_modem()) {
                x.host.show(&mut status, m, Instant::now());
                held = true;
            }
        }
        let unix = hub::unix_now();
        for m in &mut status.modems {
            m.last_rx = m.rx_ago.map(|a| unix - a);
        }
        hub.update(&name, |s| {
            s.modem_last_rx = status.modem_rx_ago.map(|a| hub::unix_now() - a);
            let was = std::mem::replace(&mut s.core, status).state;
            let new = was != s.core.state;
            if held && new && s.core.state == State::Connected {
                s.counters.sessions += 1;
            }
            s.host = host;
            if new || (changed_state && !held) {
                s.state_since = hub::unix_now();
            }
            for e in &counted {
                s.counters.observe(e);
            }
            s.version = s.core.modems.iter().find(|m| m.tx).and_then(|m| m.version.clone());
            s.connections = conn_flags(&apps);
            s.modem_links = conn_flags(&modems[s.core.modems.iter().position(|m| m.tx).unwrap_or(0)]);
        });
    }
}
