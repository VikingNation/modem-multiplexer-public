//! modem-mux: sits between VarAC and one or more HF modems (Mercury, VARA, Data2G) and
//! presents them to VarAC as one VARA. Design: docs/01-mercury-varac-fixups.md (Mercury's
//! fix-ups) and docs/05-multi-modem-plan.md (several modems per station).

mod bandplan;
mod bitrate;
mod catalog;
mod modemsettings;
mod config;
mod core;
mod data2g_modes;
mod about_files;
mod framing;
mod hub;
mod launcher;
mod modes;
mod proxy;
mod replay;
mod saved;
mod settings;
mod traffic;
mod web;
mod wizard;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use crate::config::Config;
use crate::traffic::Traffic;

#[derive(Parser)]
#[command(version, about = "VarAC <-> Mercury HF modem multiplexer")]
struct Args {
    /// Configuration file.
    #[arg(short, long, default_value = "mux.toml")]
    config: PathBuf,
    /// Check the configuration, print the port plan and exit.
    #[arg(long)]
    check: bool,
    /// Replay a traffic log through the first station (its modems and fix-ups) and print what
    /// the multiplexer would have done (no sockets). Set MUX_TZ_HOURS=-5 for local time.
    #[arg(long, value_name = "LOG.jsonl")]
    replay: Vec<PathBuf>,
    /// With --replay: also print every line the multiplexer would have sent.
    #[arg(long)]
    verbose: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    // No configuration file yet: run only the pages and open the setup wizard.
    let setup = !args.config.exists() && args.replay.is_empty() && !args.check;
    let cfg = if setup { Config::setup() } else { Config::load(&args.config)? };
    if !args.replay.is_empty() {
        let stations = cfg.all_stations();
        for p in &args.replay {
            replay::run(p, &stations[0], args.verbose)?;
        }
        return Ok(());
    }

    // The log level is set once; a restart from the configuration page keeps it.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&cfg.log.level));
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).init();

    // The configuration page's Restart button: the web UI checks the file loads, then asks
    // for a restart here. Everything is started again from the file in this process (same
    // console); the modem programs keep running.
    let (restart_tx, mut restart_rx) = tokio::sync::mpsc::unbounded_channel::<web::MuxRequest>();
    let mut cfg = cfg;
    let mut restarted = false;
    let mut config_path = args.config.clone();
    if setup {
        info!("no configuration file {}: starting the setup wizard", config_path.display());
    }
    loop {
        match run(&args, &config_path, cfg, restarted, restart_tx.clone(), &mut restart_rx).await? {
            Outcome::Quit => return Ok(()),
            Outcome::Restart(other) => {
                if let Some(p) = other {
                    config_path = p;
                }
                info!("restarting from {}", config_path.display());
                cfg = Config::load(&config_path)?;
                restarted = true;
            }
        }
    }
}

enum Outcome {
    Quit,
    /// Start again, from another configuration file if given.
    Restart(Option<PathBuf>),
}

/// The default browser at `url` (the setup wizard on a first start). MUX_NO_BROWSER=1 skips it.
fn open_browser(url: &str) {
    if std::env::var_os("MUX_NO_BROWSER").is_some() {
        return;
    }
    #[cfg(windows)]
    {
        let r = std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", url]).spawn();
        if let Err(e) = r {
            error!("cannot open the browser ({e}): open {url} yourself");
        }
    }
}

/// One run of the multiplexer from `cfg`, until Ctrl-C, a restart request, or no station is
/// left running.
async fn run(
    args: &Args,
    config_path: &std::path::Path,
    cfg: Config,
    restarted: bool,
    restart_tx: tokio::sync::mpsc::UnboundedSender<web::MuxRequest>,
    restart_rx: &mut tokio::sync::mpsc::UnboundedReceiver<web::MuxRequest>,
) -> Result<Outcome> {
    let mut stations = cfg.all_stations();
    // No stations: the mux is up only for the setup wizard.
    let setup = stations.is_empty() && cfg.instances.is_empty();

    // Phase 2: the TX modem picked on the status page, saved across restarts.
    let tx_path = saved::TxMemory::path_for(config_path);
    let tx_memory = Arc::new(match saved::TxMemory::load(tx_path.clone()) {
        Ok(m) => m,
        Err(e) => {
            error!("{e:#}; starting from the config's tx_modem and not saving TX choices");
            saved::TxMemory::empty(tx_path)
        }
    });
    for (st, modem) in tx_memory.apply(&mut stations) {
        info!("{st}: TX modem {modem} (saved in {})", tx_memory.path().display());
    }

    for st in &stations {
        let kiss = st.listen_kiss_port.map(|k| format!(", kiss {k}")).unwrap_or_default();
        info!("{}: VarAC cmd {}, data {}{}", st.name, st.listen_cmd_port, st.listen_data_port(), kiss);
        for (i, (m, _)) in st.modems.iter().enumerate() {
            let kiss = m.kiss_port.map(|k| format!(", kiss {k}")).unwrap_or_default();
            let tx = if i == st.tx { " (TX)" } else { "" };
            info!(
                "{}:   modem {}{tx} {:?}: {}:{}, data {}{kiss}",
                st.name, m.name, m.kind, m.host, m.cmd_port, m.data_port()
            );
        }
    }
    if args.check {
        for st in &stations {
            println!("[{}] session fix-ups: {:#?}", st.name, st.fixups);
        }
        println!("Configuration OK.");
        return Ok(Outcome::Quit);
    }

    let hub = Arc::new(hub::Hub::new());
    if restarted {
        hub.push("mux", hub::Level::Info, format!("restarted from {}", config_path.display()));
    }
    // Phase 5: start the modems marked "Start with the mux" before the stations connect to them.
    let launcher = Arc::new(launcher::Launcher::new(&stations, hub.clone()));
    launcher.start_all().await;
    launcher.read_versions();
    // Each instance (and the web UI) is its own task. One failing, for example because its
    // port is in use, is reported and the others keep running. The run ends on Ctrl-C, a
    // restart, or when no instance is left.
    let mut tasks = tokio::task::JoinSet::new();
    let mut names = HashMap::new(); // task id -> (name, is an instance)
    // The web UI's context and task, kept so the page can move to another port.
    let mut web_ctx: Option<Arc<web::Ctx>> = None;
    let mut web_task: Option<tokio::task::AbortHandle> = None;
    if cfg.web.theme() != cfg.web.theme {
        tracing::warn!("[web] theme = {:?} is not a colour scheme the pages have; using \"system\" (pick one on the configuration page)", cfg.web.theme);
    }
    if cfg.web.enabled {
        let running = stations
            .iter()
            .flat_map(|st| {
                st.modems.iter().map(|(m, _)| web::RunningModem {
                    station: st.name.clone(),
                    modem: m.name.clone(),
                    host: m.host.clone(),
                    cmd_port: m.cmd_port,
                })
            })
            .collect();
        let ctx = Arc::new(web::Ctx {
            hub: hub.clone(),
            config: config_path.to_path_buf(),
            running,
            launcher: launcher.clone(),
            requests: restart_tx,
            listen: std::sync::Mutex::new(cfg.web.listen.clone()),
            setup,
            theme: std::sync::Mutex::new(cfg.web.theme().to_string()),
        });
        web_ctx = Some(ctx.clone());
        let listen = cfg.web.listen.clone();
        let h = tasks.spawn(async move { web::serve(listen, ctx, restarted).await });
        names.insert(h.id(), ("web UI".to_string(), false));
        web_task = Some(h);
        if setup && !restarted {
            let host = cfg.web.listen.replace("0.0.0.0:", "127.0.0.1:");
            let url = format!("http://{host}/wizard");
            info!("setup wizard: {url}");
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                open_browser(&url);
            });
        }
    }
    let mut running = 0usize;
    for inst in stations {
        let traffic = match cfg.log.traffic {
            true => match Traffic::open(&cfg.log.dir, &inst.name).await {
                Ok((t, path)) => {
                    info!("{}: traffic log {}", inst.name, path.display());
                    t
                }
                Err(e) => {
                    error!("{}: no traffic log ({e:#}); running without one", inst.name);
                    Traffic::disabled(&inst.name)
                }
            },
            false => Traffic::disabled(&inst.name),
        };
        let name = inst.name.clone();
        let (hub, tx_memory) = (hub.clone(), tx_memory.clone());
        let h = tasks.spawn(async move { proxy::run_station(inst, traffic, hub, tx_memory, restarted).await });
        names.insert(h.id(), (name, true));
        running += 1;
    }

    let mut failed = 0usize;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("Ctrl-C, shutting down");
                hub.set_closing();
                hub.push("mux", hub::Level::Warn, "shutting down (Ctrl-C in the console)".into());
                // long enough for open status pages (they ask every second) to see it
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                break;
            }
            Some(req) = restart_rx.recv() => match req {
                web::MuxRequest::RestartAll(other) => {
                    // Let the web UI's answer go out, then stop everything of this run.
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    info!("restart requested from the configuration page");
                    tasks.abort_all();
                    while tasks.join_next().await.is_some() {}
                    return Ok(Outcome::Restart(other));
                }
                web::MuxRequest::Shutdown { close_modems } => {
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    if close_modems {
                        for line in launcher.close_all(std::time::Duration::from_secs(15)).await {
                            info!("shutdown: {line}");
                            hub.push("mux", hub::Level::Info, line);
                        }
                    }
                    info!("shut down from the status page");
                    // long enough for other open status pages to see the mux closing
                    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                    tasks.abort_all();
                    while tasks.join_next().await.is_some() {}
                    return Ok(Outcome::Quit);
                }
                web::MuxRequest::MoveWeb { listener, listen } => {
                    // The new port is already open: serve on it, then close the old one once
                    // the page has had its answer. Nothing else changes.
                    let Some(ctx) = web_ctx.clone() else { continue };
                    let h = tasks.spawn(web::serve_on(listener, listen.clone(), ctx));
                    names.insert(h.id(), ("web UI".to_string(), false));
                    if let Some(old) = web_task.replace(h) {
                        names.remove(&old.id());
                        tokio::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                            old.abort();
                        });
                    }
                    info!("status page now at http://{listen}/");
                }
            },
            Some(res) = tasks.join_next_with_id() => {
                // The old status page closed after a move: expected.
                if matches!(&res, Err(e) if e.is_cancelled() && !names.contains_key(&e.id())) {
                    continue;
                }
                let (id, outcome) = match res {
                    Ok((id, r)) => (id, r.map_err(|e| format!("{e:#}"))),
                    Err(e) => (e.id(), Err(format!("task failed: {e}"))),
                };
                let (name, is_instance) = names.remove(&id).unwrap_or_else(|| ("task".into(), false));
                match outcome {
                    Ok(()) => info!("{name}: stopped"),
                    Err(e) => {
                        let e = e.strip_prefix(&format!("{name}: ")).unwrap_or(&e).to_string();
                        error!("{name}: stopped: {e} (other instances keep running)");
                        hub.push(&name, hub::Level::Warn, format!("stopped: {e}"));
                        failed += usize::from(is_instance);
                        if setup {
                            anyhow::bail!("the setup wizard's page stopped: {e}");
                        }
                    }
                }
                if is_instance {
                    running -= 1;
                    if running == 0 {
                        error!("no instance left running");
                        break;
                    }
                }
            }
        }
    }
    if failed > 0 && running == 0 {
        anyhow::bail!("{failed} instance(s) failed");
    }
    Ok(Outcome::Quit)
}
