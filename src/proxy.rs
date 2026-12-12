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

use crate::config::Station;
use crate::core::{Core, Event, ModemSpec, Out, Port};
use crate::hub::{self, Connections, Control, Counters, Hub, InstanceStatus, Level};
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

enum Ev {
    AppOpened { port: Port, gen: u64, writer: mpsc::UnboundedSender<AppMsg>, peer: String },
    App { port: Port, gen: u64, bytes: Vec<u8>, at: Instant },
    AppClosed { port: Port, gen: u64, why: String },
    ModemOpened { m: usize, port: Port, gen: u64, writer: mpsc::UnboundedSender<Vec<u8>>, addr: String },
    Modem { m: usize, port: Port, gen: u64, bytes: Vec<u8>, at: Instant },
    ModemClosed { m: usize, port: Port, gen: u64, why: String },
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
    let mut core = Core::with_modems(st.fixups.clone(), specs, st.tx);
    if let Some(g) = st.relisten_guard_secs {
        core.set_relisten_guard(g);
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
        tasks.spawn(accept_loop(name.clone(), port, listener, ev_tx.clone()));
    }
    for (m, (mc, _)) in st.modems.iter().enumerate() {
        let mut ports = vec![(Port::Cmd, mc.cmd_port), (Port::Data, mc.data_port())];
        if st.listen_kiss_port.is_some() {
            ports.extend(mc.kiss_port.map(|k| (Port::Kiss, k)));
        }
        for (port, mp) in ports {
            let addr = format!("{}:{}", mc.host, mp);
            info!(inst = %name, "{port}: modem {} at {addr}", mc.name);
            tasks.spawn(modem_loop(name.clone(), m, port, addr, ev_tx.clone()));
        }
    }
    drop(ev_tx);

    actor(name, core, reset, ev_rx, ctrl_rx, traffic, hub, tx_memory).await;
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

/// Accept VarAC connections on one port. Whether one is kept is the actor's decision.
async fn accept_loop(name: String, port: Port, listener: TcpListener, ev_tx: mpsc::Sender<Ev>) {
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
        if ev_tx.send(Ev::AppOpened { port, gen, writer: wtx, peer: peer.to_string() }).await.is_err() {
            return;
        }
        conns.spawn(app_conn(port, gen, app, wrx, ev_tx.clone()));
    }
}

/// One VarAC connection: bytes in to the actor, writes and close requests from it.
async fn app_conn(port: Port, gen: u64, app: TcpStream, mut wrx: mpsc::UnboundedReceiver<AppMsg>, ev_tx: mpsc::Sender<Ev>) {
    let (mut ar, mut aw) = app.into_split();
    let mut buf = vec![0u8; 16 * 1024];
    let mut reset = false;
    let why = loop {
        tokio::select! {
            r = ar.read(&mut buf) => match r {
                Ok(0) => break "VarAC closed the connection".to_string(),
                Err(e) => break format!("VarAC read error: {e}"),
                Ok(n) => {
                    let ev = Ev::App { port, gen, bytes: buf[..n].to_vec(), at: Instant::now() };
                    if ev_tx.send(ev).await.is_err() { break "shutting down".into(); }
                }
            },
            w = wrx.recv() => match w {
                Some(AppMsg::Data(b)) => if let Err(e) = aw.write_all(&b).await { break format!("VarAC write error: {e}"); },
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
    let _ = ev_tx.send(Ev::AppClosed { port, gen, why }).await;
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
        | Event::BroadcastTooLong { .. }
        | Event::SessionModemLost { .. }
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
    let any_modem = |modems: &Vec<Conns<Vec<u8>>>| modems.iter().any(|c| c.contains_key(&Port::Cmd));
    loop {
        let wake = core
            .next_deadline()
            .map(tokio::time::Instant::from_std)
            .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600));
        let outs = tokio::select! {
            ev = ev_rx.recv() => {
                let Some(ev) = ev else { break };
                match ev {
                    Ev::AppOpened { port, gen, writer, peer } => {
                        if !any_modem(&modems) {
                            // No modem, no VarAC connection.
                            let _ = writer.send(AppMsg::Close { reset: false });
                            note(&hub, &name, Level::Warn, format!(
                                "{port}: VarAC connected from {peer} but no modem is connected; closed. Is the modem running?"
                            ));
                            continue;
                        }
                        let outs = if port == Port::Cmd { core.app_cmd_reset(Instant::now()) } else { Vec::new() };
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
                    Ev::App { port, gen, bytes, at } => {
                        if !is_current(&apps, port, gen) { continue; }
                        traffic.bytes(port, "app>mux", None, &bytes);
                        match port {
                            Port::Cmd => core.app_cmd(at, &bytes),
                            Port::Data => core.app_data(at, &bytes),
                            Port::Kiss => core.app_kiss(at, &bytes),
                        }
                    }
                    Ev::AppClosed { port, gen, why } => {
                        if !is_current(&apps, port, gen) { continue; }
                        apps.remove(&port);
                        note(&hub, &name, Level::Info, format!("{port}: VarAC closed ({why})"));
                        traffic.note(&format!("{port} closed: {why}"));
                        if port == Port::Cmd { core.app_cmd_closed(Instant::now()) } else { Vec::new() }
                    }
                    Ev::ModemOpened { m, port, gen, writer, addr } => {
                        modems[m].insert(port, (gen, writer));
                        note(&hub, &name, Level::Info, format!("{port}: connected to the {}modem at {addr}", label(m)));
                        traffic.modem_note(tag(m), &format!("modem {port} connected to {addr}"));
                        if port == Port::Cmd { core.modem_cmd_opened(m, Instant::now()) } else { Vec::new() }
                    }
                    Ev::Modem { m, port, gen, bytes, at } => {
                        if !is_current(&modems[m], port, gen) { continue; }
                        traffic.bytes(port, "modem>mux", tag(m), &bytes);
                        match port {
                            Port::Cmd => core.modem_cmd(m, at, &bytes),
                            Port::Data => core.modem_data(m, at, &bytes),
                            Port::Kiss => core.modem_kiss(m, at, &bytes),
                        }
                    }
                    Ev::ModemClosed { m, port, gen, why } => {
                        if !is_current(&modems[m], port, gen) { continue; }
                        modems[m].remove(&port);
                        traffic.modem_note(tag(m), &format!("modem {port} closed: {why}"));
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
                        outs
                    }
                }
            }
            Some(c) = ctrl_rx.recv() => match c {
                Control::ForceDisconnect => {
                    traffic.note("operator: force disconnect");
                    core.force_disconnect(Instant::now())
                }
                Control::SetTxModem(modem) => {
                    traffic.note(&format!("operator: TX modem {modem}"));
                    match core.set_tx_modem(Instant::now(), &modem) {
                        Ok(outs) => outs,
                        Err(e) => {
                            note(&hub, &name, Level::Warn, e);
                            Vec::new()
                        }
                    }
                }
            },
            _ = tokio::time::sleep_until(wake) => core.tick(Instant::now()),
        };
        let mut changed_state = false;
        let mut counted: Vec<Event> = Vec::new();

        for o in outs {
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
                Out::ToModem(m, port, b) => {
                    traffic.bytes(port, "mux>modem", tag(m), &b);
                    match modems[m].get(&port) {
                        Some((_, w)) => {
                            let _ = w.send(b);
                        }
                        None => debug!(inst = %name, "{port}: {}modem not connected; {} bytes not sent", label(m), b.len()),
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
        let unix = hub::unix_now();
        for m in &mut status.modems {
            m.last_rx = m.rx_ago.map(|a| unix - a);
        }
        hub.update(&name, |s| {
            s.modem_last_rx = status.modem_rx_ago.map(|a| hub::unix_now() - a);
            s.core = status;
            if changed_state {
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
