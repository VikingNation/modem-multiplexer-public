//! Status page: GET / (the page), GET /api/status, GET /api/events?after=N,
//! POST /api/instances/{name}/disconnect, POST /api/instances/{name}/tx/{modem} (TX modem),
//! POST /api/instances/{name}/modems/{modem}/start (phase 5: start the modem's program; from
//! this PC only, and only the program saved in the configuration the mux loaded).
//! About page: GET /about, GET /api/about/{disclaimer,license,notices} (DISCLAIMER.txt, LICENSE,
//! THIRD-PARTY-NOTICES.txt, read from disk each time).
//! GET /user-guide.pdf: docs/user-guide.pdf for the About page, read from disk each time.
//! Band plan page: GET /bandplan (the frequency plan's chart and a table for each band),
//! GET /bandplan.png, GET /modem-mux-frequency-plan.txt (both built into the program). The About
//! page shows the same plan (`ui/plan.html`); the navigation has no link to /bandplan.
//! Support App page: GET /donate (a note with a link to the developer's Buy Me a Coffee page).
//! Modems page (docs/08): GET /modems, GET /api/catalog (the modem catalog in use, the
//! validation list, which copies), and from this PC only: POST /api/catalog/modem (save one),
//! POST /api/catalog/modem/{id}/remove, POST /api/catalog/modem/{id}/reset,
//! POST /api/catalog/update (Check for updates, on the About page: the only time the mux downloads the catalog).
//! Configuration page's Scan for modems (this PC only): POST /api/config/scan (the catalog's
//! modems found on this PC), POST /api/config/free-ports (ports for one more modem), POST /api/config/modem-settings (set a
//! catalog modem's own ports and callsign in its settings file).
//! Configuration page (phase 4): GET /config, GET /api/config, POST /api/config (save),
//! POST /api/config/test (Test connection), POST /api/config/browse (file picker),
//! POST /api/restart (start the mux again from the file), POST /api/config/web (move the
//! status page to another port).
//!
//! For example: `curl -X POST -H "X-Mux: 1" http://127.0.0.1:8088/api/instances/N0CALL/tx/Mercury`
//!
//! Phones/Tablets page (this PC only): GET /phones, GET /api/phones (the paired phones, where a phone can
//! reach the pages, the code's state), POST /api/phones/code (a new one-time code, with its QR
//! code), POST /api/phones/code/cancel, POST /api/phones/{id}/remove, POST /api/phones/remove-all.
//! The networks they may connect over (this PC only): GET /api/config/networks (the two switches,
//! and the address on each), POST /api/config/networks.
//! Pairing, from the phone: GET /pair (the page; it changes nothing), POST /api/pair (the code).
//! GET /mux.css: the pages' shared style. GET /api/hello: that this is a multiplexer.
//!
//! The page is always served on 127.0.0.1, also on `[web] listen` if that is another address, and
//! for paired devices on the networks that are switched on (`networks.rs`). Every POST, and every
//! page or answer with the configuration, is for this PC only, except the two controls a paired
//! phone may use (`phone_routes`). A device that isn't paired gets only the pairing page.
//! `webguard.rs` decides that, before any handler here runs.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::extract::{ConnectInfo, Extension, Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::net::TcpListener;
use tracing::{info, warn};

use crate::hub::{Control, Hub};
use crate::networks::{self, Conn, Door, Net, Networks};
use crate::pairing::{self, Phones};
use crate::settings;
use crate::webguard::{self, is_loopback, HostPolicy, Viewer};

const INDEX: &str = include_str!("ui/index.html");
const CONFIG_PAGE: &str = include_str!("ui/config.html");
const WIZARD_PAGE: &str = include_str!("ui/wizard.html");
const ABOUT_PAGE: &str = include_str!("ui/about.html");
const BANDPLAN_PAGE: &str = include_str!("ui/bandplan.html");
/// The frequency plan, shown on the About and Band plan pages.
const PLAN: &str = include_str!("ui/plan.html");
const DONATE_PAGE: &str = include_str!("ui/donate.html");
const MODEMS_PAGE: &str = include_str!("ui/modems.html");
const PHONES_PAGE: &str = include_str!("ui/phones.html");
const PAIR_PAGE: &str = include_str!("ui/pair.html");
const STYLE: &str = include_str!("ui/mux.css");
const NAV: &str = include_str!("ui/nav.html");
const FOOT: &str = include_str!("ui/foot.html");
const SHARED_JS: &str = include_str!("ui/shared.js");

/// A modem the mux is running, for "Test connection" (which must not open a second
/// connection to it).
#[derive(Debug, Clone)]
pub struct RunningModem {
    pub station: String,
    pub modem: String,
    pub host: String,
    pub cmd_port: u16,
}

pub struct Ctx {
    pub hub: Arc<Hub>,
    pub config: PathBuf,
    pub running: Vec<RunningModem>,
    pub launcher: Arc<crate::launcher::Launcher>,
    /// Asks `main` to restart everything, or to move the status page.
    pub requests: tokio::sync::mpsc::UnboundedSender<MuxRequest>,
    /// The address the status page is served on now.
    pub listen: std::sync::Mutex<String>,
    /// The networks paired phones may connect over.
    pub networks: Arc<Networks>,
    /// The phones that may control the mux.
    pub phones: Arc<Phones>,
    /// No configuration file yet: only the setup wizard is useful (`/` and `/config` go there).
    pub setup: bool,
    /// The pages' colour scheme (`[web] theme`), put on each page as it is served.
    pub theme: std::sync::Mutex<String>,
    /// The check for a new version of the mux.
    pub updates: Arc<crate::update::Updates>,
    /// `[web] allowed_hosts`: more names the pages may be opened by, on other devices.
    pub allowed_hosts: Vec<String>,
    /// The configuration's own file paths, kept out of the events other devices see.
    pub private: Vec<String>,
}

/// The paths in the configuration, for `Ctx::private`.
pub fn private_paths(config: &std::path::Path, stations: &[crate::config::Station]) -> Vec<String> {
    let mut v = vec![config.display().to_string()];
    for (m, _) in stations.iter().flat_map(|s| &s.modems) {
        v.extend([m.program.clone(), m.settings_file.clone(), crate::modemsettings::config_arg(&m.args)].into_iter().flatten());
    }
    v.retain(|p| !p.trim().is_empty());
    v
}

/// The cookie another device keeps its own colour scheme in (`shared.js` sets it).
const THEME_COOKIE: &str = "mux-theme";

/// The colour scheme a device picked for itself. Only a name the pages have: it is written into
/// the page.
fn own_theme(headers: &header::HeaderMap) -> Option<&'static str> {
    let all = headers.get_all(header::COOKIE).iter().filter_map(|c| c.to_str().ok());
    let mut picked = all.flat_map(|c| c.split(';')).filter_map(|c| c.trim().split_once('=')).filter(|(k, _)| *k == THEME_COOKIE);
    picked.find_map(|(_, v)| crate::config::THEMES.into_iter().find(|t| *t == v))
}

/// A page, in the colour scheme picked in the menu bar (no flash of the other one): this PC's, or
/// on another device its own if it has one. With the navigation and footer all pages share. The
/// page is marked `data-remote` on another device, and `data-view-only` if that isn't a paired
/// phone (it gets only the pairing page).
fn page(ctx: &Ctx, viewer: Viewer, headers: &header::HeaderMap, html: &str) -> Response {
    let own = if viewer.local { None } else { own_theme(headers) };
    let theme = own.map(str::to_string).unwrap_or_else(|| ctx.theme.lock().map(|t| t.clone()).unwrap_or_default());
    let marks = match (viewer.local, viewer.can_control()) {
        (true, _) => "",
        (false, true) => " data-remote",
        (false, false) => " data-remote data-view-only",
    };
    // `<!--NAV /modems-->`: the navigation, on the page with this address.
    let here = html.split_once("<!--NAV ").and_then(|(_, r)| r.split_once("-->")).map_or("", |(h, _)| h);
    let nav = NAV.trim_end().replacen(&format!("href=\"{here}\""), &format!("href=\"{here}\" aria-current=\"page\""), 1);
    let html = html
        .replacen("<html lang=\"en\">", &format!("<html lang=\"en\" data-theme=\"{theme}\"{marks}>"), 1)
        .replacen(&format!("<!--NAV {here}-->"), &nav, 1)
        .replace("{{VERSION}}", env!("CARGO_PKG_VERSION"))
        .replacen("/*SHARED*/", SHARED_JS, 1)
        .replacen("<!--FOOT-->", FOOT, 1);
    let mut res = ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], html).into_response();
    // Sent again, so that a choice in use doesn't end (a browser keeps it 400 days at most).
    if let Some(c) = own.and_then(|t| format!("{THEME_COOKIE}={t}; Path=/; Max-Age=34560000; SameSite=Lax").parse().ok()) {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    res
}

impl Ctx {
    /// The mux is starting again: nothing more is answered or saved from this run, also on a
    /// connection that is still open.
    pub fn end(&self) {
        self.networks.end();
        self.phones.end();
    }
}

/// What the web UI asks `main` to do.
pub enum MuxRequest {
    /// Start everything again from the configuration file, or from this other one (the setup
    /// wizard saved to it).
    RestartAll(Option<PathBuf>),
    /// Stop everything and exit, closing the modem programs first if asked.
    Shutdown { close_modems: bool },
    /// Serve the status page on these listeners (already bound) and close the old ones. VarAC and
    /// the modems aren't touched.
    MoveWeb(Bound),
}

type St = State<Arc<Ctx>>;

/// The listeners the pages are served on, already bound.
pub struct Bound {
    /// `[web] listen`, as in the file.
    listen: String,
    port: u16,
    /// The address `listen` turned out to be, if it could be bound.
    ip: Option<IpAddr>,
    listeners: Vec<Door>,
    /// The address that couldn't be opened while another one could, and why.
    problem: Option<(String, std::io::Error)>,
}

impl Bound {
    /// Bind `listen` and, if that is another address of this PC, 127.0.0.1 on the same port too:
    /// the configuration is reached only there. One of the two failing (the network is down)
    /// leaves the other. `retry`: after a restart, wait a little for the old run's port.
    pub async fn open(listen: &str, retry: bool) -> std::io::Result<Bound> {
        Self::open_with(listen, |a| async move { crate::proxy::bind(&a, retry).await }).await
    }

    async fn open_with<F: std::future::Future<Output = std::io::Result<TcpListener>>>(listen: &str, bind: impl Fn(String) -> F) -> std::io::Result<Bound> {
        let main = bind(listen.to_string()).await;
        let host = listen.rsplit_once(':').map_or(listen, |(h, _)| h).trim_matches(|c| c == '[' || c == ']');
        let written = host.parse::<IpAddr>().ok();
        let unspecified = |ip: IpAddr| ip.to_canonical().is_unspecified();
        let (port, ip, need_local) = match &main {
            Ok(l) => {
                let a = l.local_addr()?;
                let ip = written.unwrap_or(a.ip()); // a name: the address it stands for
                // Windows serves only IPv6 on [::].
                let covers = is_loopback(ip) || (unspecified(ip) && (ip.is_ipv4() || !cfg!(windows)));
                (a.port(), Some(ip), !covers)
            }
            Err(e) => {
                let this_pc = host.eq_ignore_ascii_case("localhost") || written.is_some_and(is_loopback);
                // Every address in use: another copy of the mux, whose local page this would take.
                let taken = written.is_some_and(unspecified) && e.kind() == std::io::ErrorKind::AddrInUse;
                (port_of(listen).unwrap_or(0), None, !this_pc && !taken && port_of(listen).is_some())
            }
        };
        let mut b = Bound { listen: listen.to_string(), port, ip, listeners: Vec::new(), problem: None };
        let main = main.map(|l| Door::new(l, ip.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED))));
        if !need_local {
            b.listeners.push(main?);
            return Ok(b);
        }
        let here = format!("127.0.0.1:{port}");
        match (main, bind(here.clone()).await.map(|l| Door::new(l, std::net::Ipv4Addr::LOCALHOST.into()))) {
            (Ok(m), Ok(l)) => b.listeners = vec![l, m],
            (Ok(m), Err(e)) => (b.listeners, b.problem) = (vec![m], Some((here, e))),
            (Err(e), Ok(l)) => (b.listeners, b.problem) = (vec![l], Some((listen.to_string(), e))),
            (Err(e), Err(_)) => return Err(e),
        }
        Ok(b)
    }
}

fn port_of(listen: &str) -> Option<u16> {
    listen.rsplit_once(':').and_then(|(_, p)| p.parse().ok())
}

/// Where this PC opens the pages, for a `listen` address.
pub fn local_address(listen: &str) -> String {
    let host = listen.rsplit_once(':').map_or(listen, |(h, _)| h);
    let this_pc = host.eq_ignore_ascii_case("localhost") || host.trim_matches(|c| c == '[' || c == ']').parse().is_ok_and(is_loopback);
    match port_of(listen) {
        Some(p) if !this_pc => format!("127.0.0.1:{p}"),
        _ => listen.to_string(),
    }
}

/// `retry_bind`: after a restart, wait a little for the old run's port to be released.
pub async fn serve(listen: String, ctx: Arc<Ctx>, retry_bind: bool) -> Result<()> {
    let bound = Bound::open(&listen, retry_bind).await.with_context(|| format!("web UI: cannot listen on {listen}"))?;
    serve_on(bound, ctx).await
}

/// Serve the pages on listeners already bound.
pub async fn serve_on(bound: Bound, ctx: Arc<Ctx>) -> Result<()> {
    let Bound { listen, port, ip, listeners, problem } = bound;
    *ctx.listen.lock().unwrap_or_else(|p| p.into_inner()) = listen.clone();
    let mut asks = ctx.networks.serving(port, ip);
    let (policy, bad) = HostPolicy::new(&listen, port, ip, &ctx.allowed_hosts);
    for b in bad {
        warn!("[web] allowed_hosts: {b:?} is not a host name or address (such as \"shack-pc\"); ignored");
    }
    info!("status page: http://{}/", local_address(&listen));
    if let Some((addr, e)) = problem {
        let other = if addr == listen { local_address(&listen) } else { listen.clone() };
        let text = format!("status page: can't listen on {addr} ({e}); it is served only at http://{other}/. Check [web] listen and the network, then restart the mux");
        warn!("{text}");
        ctx.hub.push("mux", crate::hub::Level::Warn, text);
    }
    if ip.is_some_and(|ip| !is_loopback(ip)) {
        warn!("the status page also listens beyond this PC ([web] listen = {listen:?}): a device that isn't paired on this PC (/phones) gets only the pairing page there, but the connection isn't encrypted. Never open this port to the internet");
    }
    let mut opener = networks::Opener::new(ctx.networks.clone(), ctx.phones.clone(), ctx.hub.clone(), port);
    let app = app(ctx, policy);
    let serve = |l: Door| {
        let app = app.clone();
        async move {
            if let Err(e) = axum::serve(l, app.into_make_service_with_connect_info::<Conn>()).await {
                warn!("a status page listener stopped: {e}");
            }
        }
    };
    // Dropped with this future, which closes them all. So is `opener`.
    let mut serving = tokio::task::JoinSet::new();
    for l in listeners {
        serving.spawn(serve(l));
    }
    let mut next = std::time::Duration::ZERO;
    let mut current = true; // until the pages move to another port
    loop {
        tokio::select! {
            r = serving.join_next() => match r {
                None => break,
                Some(Err(e)) => warn!("a status page listener stopped: {e}"),
                Some(Ok(())) => {}
            },
            ask = asks.recv(), if current => match ask {
                None => current = false,
                Some(first) => {
                    let mut done = vec![first];
                    while let Ok(more) = asks.try_recv() {
                        done.push(more);
                    }
                    next = opener.look(false, serve).await;
                    for d in done {
                        let _ = d.send(());
                    }
                }
            },
            _ = tokio::time::sleep(next), if current => next = opener.look(true, serve).await,
        }
    }
    anyhow::bail!("web UI stopped")
}

/// Every page and API route, behind `webguard::guard`.
fn app(ctx: Arc<Ctx>, policy: HostPolicy) -> Router {
    let policy = Arc::new(policy);
    let (phones, networks) = (ctx.phones.clone(), ctx.networks.clone());
    view_routes()
        .merge(pair_routes())
        .merge(phone_routes().route_layer(middleware::from_fn(webguard::control_only)))
        .merge(local_routes().route_layer(middleware::from_fn(webguard::local_only)))
        .with_state(ctx)
        .layer(middleware::from_fn(move |req: Request, next: Next| webguard::guard(policy.clone(), phones.clone(), networks.clone(), req, next)))
}

/// What a paired phone may read, and of these `webguard::open_to_all` anyone. GET only, and nothing
/// here may show a file path to a `Viewer` that isn't local.
fn view_routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/", get(index))
        .route("/mux.css", get(style))
        .route("/favicon.ico", get(favicon))
        .route("/logo.png", get(logo))
        .route("/pair", get(pair_page))
        .route("/api/hello", get(hello))
        .route("/api/status", get(status))
        .route("/api/events", get(events))
        .route("/about", get(about_page))
        .route("/user-guide.pdf", get(user_guide))
        .route("/donate", get(donate_page))
        .route("/bandplan", get(bandplan_page))
        .route("/bandplan.png", get(bandplan_png))
        .route("/modem-mux-frequency-plan.txt", get(bandplan_txt))
        .route("/modems", get(modems_page))
        .route("/api/catalog", get(catalog_get))
        .route("/api/about/{which}", get(about_file))
}

/// Pairing a phone: anyone nearby may try, with the one-time code shown on this PC.
fn pair_routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/pair", post(pair))
        // A code and a name: nobody unpaired may send more.
        .layer(axum::extract::DefaultBodyLimit::max(1024))
}

/// What a paired phone may use too (`webguard::may_change` lists the same). Nothing that starts a
/// program, or changes a program's path or arguments, the configuration or the list of phones.
fn phone_routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/instances/{name}/disconnect", post(disconnect))
        .route("/api/instances/{name}/tx/{modem}", post(set_tx))
}

/// What only this PC may use: everything else that changes something, and the configuration.
fn local_routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/instances/{name}/modems/{modem}/start", post(start_modem))
        .route("/config", get(config_page))
        .route("/api/config", get(config_get).post(config_save))
        .route("/api/config/test", post(config_test))
        .route("/api/config/browse", post(config_browse))
        .route("/api/restart", post(restart))
        .route("/api/shutdown", post(shutdown))
        .route("/api/config/web", post(config_web))
        .route("/api/config/theme", post(config_theme))
        .route("/api/config/networks", get(networks_get).post(config_networks))
        .route("/api/config/updates", post(config_updates))
        .route("/api/config/rig-test", post(config_rig_test))
        .route("/api/update/check", post(update_check))
        .route("/api/config/scan", post(config_scan))
        .route("/api/config/free-ports", post(config_free_ports))
        .route("/api/config/modem-settings", post(config_modem_settings))
        .route("/wizard", get(wizard_page))
        .route("/phones", get(phones_page))
        .route("/api/phones", get(phones_get))
        .route("/api/phones/code", post(phones_code))
        .route("/api/phones/code/cancel", post(phones_cancel))
        .route("/api/phones/{id}/remove", post(phones_remove))
        .route("/api/phones/remove-all", post(phones_remove_all))
        .route("/api/catalog/modem", post(catalog_save))
        .route("/api/catalog/modem/{id}/remove", post(catalog_remove))
        .route("/api/catalog/modem/{id}/reset", post(catalog_reset))
        .route("/api/catalog/update", post(catalog_update))
        .route("/api/wizard/find", post(wizard_find))
        .route("/api/wizard/info", get(wizard_info))
        .route("/api/wizard/plan", post(wizard_plan))
        .route("/api/wizard/apply", post(wizard_apply))
}

async fn index(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    if ctx.setup {
        return axum::response::Redirect::temporary("/wizard").into_response();
    }
    // A phone's cookie is kept 400 days at most: give it again, so one in use doesn't end.
    let again = viewer.phone.as_ref().and_then(|p| {
        let all = headers.get_all(header::COOKIE).iter().filter_map(|c| c.to_str().ok());
        let token = all.flat_map(pairing::tokens).find(|t| ctx.phones.find(t, crate::hub::unix_now()).is_some_and(|q| q.id == p.id))?;
        pairing::cookie(token).parse::<header::HeaderValue>().ok()
    });
    let mut res = page(&ctx, viewer, &headers, INDEX);
    if let Some(c) = again {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    res
}

/// The style all pages share.
async fn style() -> Response {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], STYLE).into_response()
}

/// For the companion app, which looks for a multiplexer before it is paired: nothing about the
/// station. `api` goes up if a change would break such a program.
async fn hello() -> impl IntoResponse {
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "product": "modem-multiplexer", "api": 1 })))
}

async fn status(State(ctx): St, Extension(viewer): Extension<Viewer>) -> impl IntoResponse {
    let mut snap = ctx.hub.snapshot();
    let programs = ctx.launcher.status();
    snap["view_only"] = json!(!viewer.can_control());
    snap["local"] = json!(viewer.local);
    snap["update"] = ctx.updates.status(viewer.local);
    snap["phone"] = json!(viewer.phone.map(|p| p.name));
    snap["programs"] = if viewer.local {
        json!(programs)
    } else {
        programs.iter().map(|p| webguard::remote_program(&json!(p))).collect()
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(snap))
}

#[derive(Deserialize)]
struct EventsQuery {
    after: Option<u64>,
}

async fn events(State(ctx): St, Extension(viewer): Extension<Viewer>, Query(q): Query<EventsQuery>) -> impl IntoResponse {
    let mut ev = ctx.hub.events_after(q.after.unwrap_or(0), 500);
    if !viewer.local {
        for e in &mut ev {
            e.text = webguard::without_paths(&pairing::without_names(&e.text), &ctx.private);
        }
    }
    ([(header::CACHE_CONTROL, "no-store")], Json(serde_json::json!({ "events": ev })))
}

/// In the traffic log: who asked for a change.
fn asked_by(viewer: &Viewer) -> String {
    match &viewer.phone {
        Some(p) => pairing::in_event(&p.name),
        None => "operator on this PC".into(),
    }
}

/// In the events: which phone asked for a change.
fn note_phone(ctx: &Ctx, viewer: &Viewer, station: &str, what: &str) {
    if let Some(p) = &viewer.phone {
        ctx.hub.push(station, crate::hub::Level::Info, format!("{} asked for {what}", pairing::in_event(&p.name)));
    }
}

async fn disconnect(
    State(ctx): St,
    Extension(viewer): Extension<Viewer>,
    Path(name): Path<String>,
) -> StatusCode {
    if ctx.hub.control(&name, Control::ForceDisconnect { by: asked_by(&viewer) }) {
        note_phone(&ctx, &viewer, &name, "Force disconnect");
        StatusCode::ACCEPTED
    } else {
        StatusCode::NOT_FOUND
    }
}

/// Make `modem` the station's TX modem (at once when idle, otherwise after the session).
/// A name the station has no modem by is refused before it is logged anywhere.
async fn set_tx(
    State(ctx): St,
    Extension(viewer): Extension<Viewer>,
    Path((name, modem)): Path<(String, String)>,
) -> StatusCode {
    if !ctx.hub.has_modem(&name, &modem) {
        return StatusCode::NOT_FOUND;
    }
    let what = format!("TX modem {modem}");
    if ctx.hub.control(&name, Control::SetTxModem { modem, by: asked_by(&viewer) }) {
        note_phone(&ctx, &viewer, &name, &what);
        StatusCode::ACCEPTED
    } else {
        StatusCode::NOT_FOUND
    }
}

/// Phase 5: start a modem's program (the path saved in the configuration, never one from the
/// request). Refused when it is running already or its command port answers.
async fn start_modem(
    State(ctx): St,
    Path((name, modem)): Path<(String, String)>,
) -> Response {
    use crate::launcher::StartError;
    match ctx.launcher.start(&name, &modem).await {
        Ok(msg) => (StatusCode::ACCEPTED, Json(json!({ "message": msg }))).into_response(),
        Err(e @ StartError::NotFound) => err(StatusCode::NOT_FOUND, e.to_string()),
        Err(e @ StartError::Refused(_)) => {
            ctx.hub.push(&name, crate::hub::Level::Info, format!("{modem} not started: {e}"));
            err(StatusCode::CONFLICT, e.to_string())
        }
        Err(e @ StartError::Failed(_)) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(json!({ "error": msg.into() }))).into_response()
}

async fn config_page(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    if ctx.setup {
        return axum::response::Redirect::temporary("/wizard").into_response();
    }
    page(&ctx, viewer, &headers, CONFIG_PAGE)
}

async fn config_get(State(ctx): St) -> Response {
    match settings::read(&ctx.config) {
        Ok(f) => ([(header::CACHE_CONTROL, "no-store")], Json(f)).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct SaveReq {
    stations: Vec<settings::StationForm>,
    /// `[version]`; left as it is in the file if not sent.
    version: Option<crate::config::VersionConfig>,
}

async fn config_save(
    State(ctx): St,
    Json(form): Json<SaveReq>,
) -> Response {
    match settings::save(&ctx.config, &form.stations, form.version.as_ref()) {
        Ok(saved) => {
            if let Some(b) = &saved.backup {
                info!("configuration saved from the page; old file kept as {b}");
                ctx.hub.push("config", crate::hub::Level::Info, format!("configuration saved; old file kept as {b}; restart the mux to use it"));
            }
            Json(saved).into_response()
        }
        Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
    }
}

fn same_host(a: &str, b: &str) -> bool {
    let norm = |h: &str| match h.to_ascii_lowercase().as_str() {
        "localhost" | "::1" | "[::1]" => "127.0.0.1".to_string(),
        x => x.to_string(),
    };
    norm(a) == norm(b)
}

async fn config_test(
    State(ctx): St,
    Json(req): Json<settings::TestReq>,
) -> Response {
    // A modem the mux already holds: VARA takes one client per port, so report what the
    // mux knows instead of connecting a second time.
    if let Some(r) = ctx.running.iter().find(|r| r.cmd_port == req.cmd_port && same_host(&r.host, &req.host)) {
        let (connected, version) = ctx.hub.modem_state(&r.station, &r.modem).unwrap_or((false, None));
        let note = format!(
            "The mux is using this port ({} {}) and is {}connected to it; not opened again.",
            r.station,
            r.modem,
            if connected { "" } else { "not " }
        );
        return Json(json!({
            "ok": connected,
            "ports": [],
            "reply": version.into_iter().collect::<Vec<_>>(),
            "note": note,
        }))
        .into_response();
    }
    Json(settings::test(&req).await).into_response()
}

#[derive(Deserialize, Default)]
struct ShutdownReq {
    /// Close the configuration's modem programs too.
    #[serde(default)]
    close_modems: bool,
}

/// Shut down from the status page: the mux stops every station and exits (its console window
/// closes if it opened one), after closing the modem programs if asked.
async fn shutdown(
    State(ctx): St,
    body: Option<Json<ShutdownReq>>,
) -> Response {
    let close_modems = body.map(|Json(r)| r.close_modems).unwrap_or(false);
    ctx.hub.set_closing();
    if ctx.requests.send(MuxRequest::Shutdown { close_modems }).is_err() {
        return err(StatusCode::SERVICE_UNAVAILABLE, "the mux is shutting down");
    }
    let what = if close_modems { "closing the modem programs, then shutting down" } else { "shutting down" };
    info!("{what} (from the status page)");
    ctx.hub.push("mux", crate::hub::Level::Warn, format!("{what} (from the status page)"));
    Json(json!({ "shutting_down": true, "close_modems": close_modems })).into_response()
}

#[derive(Deserialize, Default)]
struct RestartReq {
    /// Restart from this configuration file instead (the one the setup wizard saved to).
    #[serde(default)]
    config: Option<String>,
}

/// Restart the mux from its configuration file, which must load first: a file that doesn't
/// is reported and the mux keeps running as it is. Answers before the restart starts, with
/// where the status page will be.
async fn restart(
    State(ctx): St,
    body: Option<Json<RestartReq>>,
) -> Response {
    let other = body.and_then(|Json(r)| r.config).map(PathBuf::from).filter(|p| *p != ctx.config);
    let path = other.clone().unwrap_or_else(|| ctx.config.clone());
    let cfg = match crate::config::Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            return err(StatusCode::UNPROCESSABLE_ENTITY, format!("not restarted: the configuration doesn't load: {e:#}"))
        }
    };
    if ctx.requests.send(MuxRequest::RestartAll(other)).is_err() {
        return err(StatusCode::SERVICE_UNAVAILABLE, "the mux is shutting down");
    }
    info!("restart requested from the configuration page");
    ctx.hub.push("mux", crate::hub::Level::Info, "restarting from the configuration page".into());
    Json(json!({ "restarting": true, "web_enabled": cfg.web.enabled, "web": cfg.web.listen, "local": local_address(&cfg.web.listen) })).into_response()
}

#[derive(Deserialize)]
struct ThemeReq {
    theme: String,
}

/// The pages' colour scheme: saved in `[web] theme` (with a backup) and used for every page
/// served from now on. With no configuration file yet (setup wizard) it is kept until restart.
async fn config_theme(
    State(ctx): St,
    Json(req): Json<ThemeReq>,
) -> Response {
    let saved = if ctx.config.exists() {
        match settings::set_web_theme(&ctx.config, &req.theme) {
            Ok(b) => b,
            Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
        }
    } else if crate::config::THEMES.contains(&req.theme.as_str()) {
        None
    } else {
        return err(StatusCode::UNPROCESSABLE_ENTITY, format!("no colour scheme {:?}", req.theme));
    };
    if let Ok(mut t) = ctx.theme.lock() {
        *t = req.theme.clone();
    }
    info!("colour scheme: {}", req.theme);
    Json(json!({ "theme": req.theme, "backup": saved })).into_response()
}

#[derive(Deserialize)]
struct NetworksReq {
    local_network: bool,
    tailscale: bool,
}

/// The two networks now: their switches, and this PC's address on each.
async fn networks_view(ctx: &Ctx) -> Vec<networks::NetView> {
    ctx.networks.view(ctx.phones.wanted(std::time::Instant::now(), crate::hub::unix_now())).await
}

async fn networks_get(State(ctx): St) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "networks": networks_view(&ctx).await }))).into_response()
}

/// Which networks paired devices may connect over: saved in `[web]` and used at once.
async fn config_networks(State(ctx): St, Json(req): Json<NetworksReq>) -> Response {
    let backup = match settings::set_web_networks(&ctx.config, req.local_network, req.tailscale) {
        Ok(b) => b,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, format!("not changed: {e:#}")),
    };
    let was = (ctx.networks.on(Net::Home), ctx.networks.on(Net::Tailscale));
    ctx.networks.set(req.local_network, req.tailscale);
    for (name, was, on) in [("the home network", was.0, req.local_network), ("Tailscale", was.1, req.tailscale)] {
        if was != on {
            let text = format!("paired devices over {name}: {}", if on { "allowed" } else { "not allowed" });
            info!("{text}");
            ctx.hub.push("mux", crate::hub::Level::Info, text);
        }
    }
    ctx.networks.look().await;
    Json(json!({ "networks": networks_view(&ctx).await, "backup": backup })).into_response()
}

#[derive(Deserialize)]
struct UpdatesReq {
    check: bool,
}

/// Whether the mux looks for new versions by itself: saved in `[updates]` and used at once.
async fn config_updates(State(ctx): St, Json(req): Json<UpdatesReq>) -> Response {
    match settings::set_updates_check(&ctx.config, req.check) {
        Ok(backup) => {
            ctx.updates.set_auto(req.check);
            Json(json!({ "check": ctx.updates.auto(), "backup": backup })).into_response()
        }
        Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, format!("not changed: {e:#}")),
    }
}

/// Look for a new version now.
async fn update_check(State(ctx): St) -> Response {
    match ctx.updates.check().await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

/// Read the radio once with the settings on the page (saved or not).
async fn config_rig_test(State(ctx): St, Json(cfg): Json<crate::config::RigCfg>) -> Response {
    if let Err(e) = cfg.check() {
        return err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}"));
    }
    // Any callsign: the settings may not be saved yet, so whose radio it is isn't known.
    if ctx.hub.any_transmitting() {
        return err(StatusCode::CONFLICT, "not asked: a callsign is transmitting. Try again when it has stopped.");
    }
    match crate::rig::test(&cfg).await {
        Ok(s) => Json(s).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize)]
struct WebPortReq {
    port: u16,
}

/// Move the status page (and this page) to another port: the new port is opened first, so a
/// port that can't be used changes nothing; then `[web] listen` is saved (with a backup) and
/// the old port is closed. VarAC and the modems aren't touched.
async fn config_web(
    State(ctx): St,
    Json(req): Json<WebPortReq>,
) -> Response {
    let current = ctx.listen.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let listen = settings::with_port(&current, req.port);
    if listen == current {
        return Json(json!({ "changed": false, "listen": listen })).into_response();
    }
    if let Err(e) = settings::check_web_port(&ctx.config, req.port) {
        return err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}"));
    }
    let bound = match Bound::open(&listen, false).await {
        Ok(b) => b,
        Err(e) => return err(StatusCode::CONFLICT, format!("port {} can't be used: {e}", req.port)),
    };
    // The network address being gone for now (no Wi-Fi) is no reason to refuse; its port being
    // taken is.
    if let Some((addr, e)) = bound.problem.as_ref().filter(|(_, e)| e.kind() != std::io::ErrorKind::AddrNotAvailable) {
        return err(StatusCode::CONFLICT, format!("port {} can't be used on {addr}: {e}", req.port));
    }
    let backup = match settings::set_web_listen(&ctx.config, &listen) {
        Ok(b) => b,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, format!("not changed: {e:#}")),
    };
    if ctx.requests.send(MuxRequest::MoveWeb(bound)).is_err() {
        return err(StatusCode::SERVICE_UNAVAILABLE, "the mux is shutting down");
    }
    info!("status page moving from {current} to {listen}");
    ctx.hub.push("mux", crate::hub::Level::Info, format!("status page moved from http://{}/ to http://{}/", local_address(&current), local_address(&listen)));
    Json(json!({ "changed": true, "listen": listen, "backup": backup })).into_response()
}

#[derive(Deserialize)]
struct BrowseReq {
    start: Option<String>,
}

async fn wizard_page(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    page(&ctx, viewer, &headers, WIZARD_PAGE)
}

/// What the program is for, and ARSFI's request about testing experimental modems.
async fn about_page(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    page(&ctx, viewer, &headers, &with_plan(ABOUT_PAGE))
}

/// Scan for modems: the catalog's modem programs found on this PC (docs/08).
async fn config_scan(State(ctx): St) -> Response {
    let path = ctx.config.clone();
    match tokio::task::spawn_blocking(move || crate::wizard::find_programs(&path)).await {
        Ok(found) => ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "programs": found }))).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

#[derive(Deserialize)]
struct FreePortsReq {
    /// The ports the configuration, as edited on the page, gives out already.
    #[serde(default)]
    used: Vec<u16>,
}

/// Ports for a modem added by Scan for modems, free in the page's configuration and on this PC.
async fn config_free_ports(
    State(ctx): St,
    Json(req): Json<FreePortsReq>,
) -> Response {
    let mut used: std::collections::HashSet<u16> = req.used.into_iter().collect();
    // The status page's own port.
    if let Some(p) = ctx.listen.lock().unwrap_or_else(|p| p.into_inner()).rsplit_once(':').and_then(|(_, p)| p.parse().ok()) {
        used.insert(p);
    }
    match tokio::task::spawn_blocking(move || crate::wizard::free_modem_ports(&used, &crate::wizard::port_in_use)).await {
        Ok(Some((cmd, kiss))) => Json(json!({ "cmd_port": cmd, "kiss_port": kiss })).into_response(),
        Ok(None) => err(StatusCode::CONFLICT, "no free modem ports from 18300"),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

#[derive(Deserialize)]
struct ModemSettingsReq {
    /// The catalog modem picked on the page; else the one whose program name matches.
    #[serde(default)]
    catalog_id: Option<String>,
    program: String,
    /// The modem's Arguments (Data2G's --config names its settings file).
    #[serde(default)]
    args: String,
    /// The callsign (the station's name).
    call: String,
    /// The modem's own settings file, if not the catalog's usual one (`settings_file`).
    #[serde(default)]
    settings_file: Option<String>,
    /// Every callsign in the configuration, as the page has it: a file that holds another of
    /// them is that station's, and isn't written over.
    #[serde(default)]
    calls: Vec<String>,
    cmd_port: u16,
    #[serde(default)]
    data_port: Option<u16>,
    #[serde(default)]
    kiss_port: Option<u16>,
    /// false: only say what would change.
    #[serde(default)]
    write: bool,
}

/// A catalog modem's own settings (its ports and callsign), as the configuration page has them:
/// what would change, or (with write) change them. Refused while the modem is running, since it
/// would write its own settings over them.
async fn config_modem_settings(
    State(ctx): St,
    Json(req): Json<ModemSettingsReq>,
) -> Response {
    let config = ctx.config.clone();
    let r = tokio::task::spawn_blocking(move || -> Result<(StatusCode, serde_json::Value), (StatusCode, String)> {
        let bad = |e: anyhow::Error| (StatusCode::BAD_REQUEST, format!("{e:#}"));
        let program = std::path::PathBuf::from(req.program.trim().trim_matches('"'));
        let name = program.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if name.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "set the modem's program first".into()));
        }
        let st = crate::catalog::state(&config);
        let entry = match &req.catalog_id {
            Some(id) => st.modems.iter().find(|e| &e.modem.id == id),
            None => st.modems.iter().find(|e| e.modem.exe.iter().any(|x| x.to_lowercase() == name)),
        }
        .map(|e| e.modem.clone())
        .ok_or((StatusCode::NOT_FOUND, format!("{name} isn't a modem in the catalog")))?;
        let Some(settings) = &entry.settings else {
            return Err((StatusCode::NOT_FOUND, format!("the catalog doesn't say where {} keeps its settings", entry.name)));
        };
        let usual = crate::modemsettings::file_for(settings, &program, &req.args, &crate::catalog::env_var).map_err(bad)?;
        let own = req.settings_file.as_deref().map(|f| f.trim().trim_matches('"')).filter(|f| !f.is_empty());
        let file = match own {
            Some(f) => std::path::PathBuf::from(crate::catalog::expand(f, &crate::catalog::env_var)),
            None => usual.clone(),
        };
        let ports = crate::modemsettings::Ports {
            call: req.call.trim().to_uppercase(),
            cmd: req.cmd_port,
            data: req.data_port.unwrap_or(req.cmd_port.saturating_add(1)),
            kiss: req.kiss_port,
        };
        if ports.call.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "the callsign is empty".into()));
        }
        // Files of the same name below the usual one, and whose they are (Aether's radios).
        let nearby: Vec<serde_json::Value> = crate::modemsettings::nearby(settings, &usual)
            .into_iter()
            .map(|(f, call)| json!({ "file": f.display().to_string(), "call": call }))
            .collect();
        let plan = match crate::modemsettings::plan(settings, &file, &ports) {
            Ok(p) => p,
            Err(e) => return Ok((StatusCode::OK, json!({ "modem": entry.name, "file": file.display().to_string(), "error": format!("{e:#}"), "nearby": nearby, "changes": [], "running": [], "written": false }))),
        };
        // A file that holds another callsign of this configuration is that station's.
        let holder = std::fs::read_to_string(&file).ok().and_then(|t| crate::modemsettings::current_call(settings, &t));
        let taken = holder.filter(|h| !h.eq_ignore_ascii_case(&ports.call) && req.calls.iter().any(|c| c.trim().eq_ignore_ascii_case(h)));
        // The modem's programs in its folder: any of them running would save over the file. For
        // a settings file named with --config, only a copy started with that file.
        let dir = program.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let only = (settings.file.trim() == "{config}").then(|| plan.file.clone());
        let running = crate::launcher::running_programs(&entry.exe.iter().map(|x| dir.join(x)).collect::<Vec<_>>(), only.as_deref());
        let mut out = json!({ "modem": entry.name, "file": plan.file, "changes": plan.changes, "running": running, "written": false, "nearby": nearby });
        if let Some(h) = &taken {
            out["taken_by"] = json!(h);
        }
        if req.write && !plan.changes.is_empty() {
            if let Some(h) = &taken {
                return Err((StatusCode::CONFLICT, format!("{} holds {h}'s settings, another callsign in this configuration: set this modem's Settings file to {}'s own file", plan.file, ports.call)));
            }
            if !running.is_empty() {
                return Err((StatusCode::CONFLICT, format!("close {} first: it saves its own settings and would undo these ({})", entry.name, running.join(", "))));
            }
            let backup = crate::modemsettings::write(&plan).map_err(bad)?;
            out["written"] = json!(true);
            out["backup"] = json!(backup);
            ctx.hub.push(&ports.call, crate::hub::Level::Info, format!("set {}'s settings in {}: {}", entry.name, plan.file,
                plan.changes.iter().map(|c| format!("{} = {}", c.key, c.new)).collect::<Vec<_>>().join(", ")));
        }
        Ok((StatusCode::OK, out))
    })
    .await;
    match r {
        Ok(Ok((code, v))) => (code, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        Ok(Err((code, msg))) => err(code, msg),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

/// A page with the frequency plan for testing in it: the chart and a table for each band.
fn with_plan(html: &str) -> String {
    let tables = crate::bandplan::tables_html(&crate::bandplan::parse(crate::bandplan::PLAN_TXT));
    html.replacen("<!--PLAN-->", &PLAN.replacen("<!--TABLES-->", &tables, 1), 1)
}

async fn donate_page(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    page(&ctx, viewer, &headers, DONATE_PAGE)
}

async fn bandplan_page(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    page(&ctx, viewer, &headers, &with_plan(BANDPLAN_PAGE))
}

/// The browser tab's icon: browsers ask for it by this name.
async fn favicon() -> Response {
    ([(header::CONTENT_TYPE, "image/x-icon")], &include_bytes!("ui/favicon.ico")[..]).into_response()
}

/// The logo on the About page.
async fn logo() -> Response {
    ([(header::CONTENT_TYPE, "image/png")], &include_bytes!("../docs/images/logo.png")[..]).into_response()
}

async fn bandplan_png() -> Response {
    ([(header::CONTENT_TYPE, "image/png")], crate::bandplan::PLAN_PNG).into_response()
}

/// The plan as a file to add to VarAC's or SafecomLink's frequency list.
async fn bandplan_txt() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"modem-mux-frequency-plan.txt\""),
        ],
        crate::bandplan::PLAN_TXT,
    )
        .into_response()
}

/// The modems the mux knows, which have been tested with which client programs, and (from this
/// PC) editing the catalog.
async fn modems_page(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    page(&ctx, viewer, &headers, MODEMS_PAGE)
}

async fn catalog_get(State(ctx): St, Extension(viewer): Extension<Viewer>) -> Response {
    let config = ctx.config.clone();
    match tokio::task::spawn_blocking(move || crate::catalog::state(&config)).await {
        Ok(mut st) => {
            let mine = viewer.local;
            if !mine {
                // Where the files are is told only to this PC, and so are the folders searched
                // (the user's own may be among them).
                st.local_file.clear();
                st.hidden.clear();
                st.default_search.clear();
                for e in &mut st.modems {
                    e.modem.search.clear();
                    e.modem.settings = None;
                }
                let told = "the reason is shown on the PC running the mux";
                for p in [&mut st.local_problem, &mut st.catalog.problem, &mut st.validation_source.problem].into_iter().flatten() {
                    *p = told.into();
                }
            }
            ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "state": st, "editable": mine }))).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

/// Run a change to the catalog from this PC, and answer with the catalog after it.
async fn catalog_change(
    ctx: Arc<Ctx>,
    f: impl FnOnce(&std::path::Path) -> Result<()> + Send + 'static,
) -> Response {
    let config = ctx.config.clone();
    match tokio::task::spawn_blocking(move || f(&config).map(|_| crate::catalog::state(&config))).await {
        Ok(Ok(st)) => Json(json!({ "state": st, "editable": true })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn catalog_save(
    State(ctx): St,
    Json(m): Json<crate::catalog::CatalogModem>,
) -> Response {
    catalog_change(ctx, move |c| crate::catalog::save_modem(c, m)).await
}

async fn catalog_remove(State(ctx): St, Path(id): Path<String>) -> Response {
    catalog_change(ctx, move |c| crate::catalog::remove_modem(c, &id)).await
}

async fn catalog_reset(State(ctx): St, Path(id): Path<String>) -> Response {
    catalog_change(ctx, move |c| crate::catalog::reset_modem(c, &id)).await
}

/// Check for updates: download the published catalog and validation list (the user asked).
async fn catalog_update(State(ctx): St) -> Response {
    let config = ctx.config.clone();
    let base = std::env::var("MUX_CATALOG_URL").unwrap_or_else(|_| crate::catalog::BASE_URL.to_string());
    match tokio::task::spawn_blocking(move || crate::catalog::update(&config, &base).map(|u| (u, crate::catalog::state(&config)))).await {
        Ok(Ok((u, st))) => {
            info!("modem catalog: {}; {}", u.modems, u.validation);
            Json(json!({ "update": u, "state": st, "editable": true })).into_response()
        }
        Ok(Err(e)) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

/// The About page's Disclaimer, Licence and Third-party notices buttons: the file, read now (an
/// edited file shows without a rebuild). Only those names are served; where the file was
/// found is told only to this PC.
async fn about_file(State(ctx): St, Extension(viewer): Extension<Viewer>, Path(which): Path<String>) -> Response {
    let Some(name) = crate::about_files::file_name(&which) else {
        return err(StatusCode::NOT_FOUND, format!("no such file: {which}"));
    };
    let config = ctx.config.clone();
    let found = tokio::task::spawn_blocking(move || {
        let exe = std::env::current_exe().ok();
        crate::about_files::read(&crate::about_files::candidates(exe.as_deref(), &config, name))
    })
    .await;
    let local = viewer.local;
    match found {
        Ok(Ok((path, text))) => {
            let path = local.then(|| path.display().to_string());
            ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "name": name, "text": text, "path": path }))).into_response()
        }
        Ok(Err(e)) if local => err(StatusCode::NOT_FOUND, e),
        Ok(Err(_)) => err(StatusCode::NOT_FOUND, format!("{name} can't be shown; ask the station's operator")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("reading {name} failed: {e}")),
    }
}

/// The About page's User guide link (opens in a new tab): docs/user-guide.pdf, read now. If it
/// can't be shown, a short page says why (where it looked, only to this PC).
async fn user_guide(State(ctx): St, Extension(viewer): Extension<Viewer>) -> Response {
    let config = ctx.config.clone();
    let found = tokio::task::spawn_blocking(move || {
        let exe = std::env::current_exe().ok();
        crate::about_files::read_pdf(&crate::about_files::guide_candidates(exe.as_deref(), &config))
    })
    .await;
    let why = match found {
        Ok(Ok((_, bytes))) => {
            return (
                [
                    (header::CONTENT_TYPE, "application/pdf"),
                    (header::CONTENT_DISPOSITION, "inline; filename=\"modem-mux-user-guide.pdf\""),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                bytes,
            )
                .into_response()
        }
        Ok(Err(e)) if viewer.local => e,
        Ok(Err(_)) => "The user guide isn't available on this station; ask its operator.".to_string(),
        Err(e) => format!("Reading the user guide failed: {e}"),
    };
    let esc = why.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>User guide not available</title>\
         <style>body{{font:15px/1.5 system-ui,'Segoe UI',sans-serif;max-width:760px;margin:40px auto;padding:0 20px}}\
         p.e{{border-left:4px solid #b4410f;padding:8px 12px;background:#f6efe9;overflow-wrap:anywhere}}</style></head>\
         <body><h1>User guide not available</h1><p class=\"e\">{esc}</p>\
         <p>The guide is also on GitHub: <a href=\"https://github.com/VikingNation/modem-multiplexer-public/blob/main/docs/06-user-guide.md\">docs/06-user-guide.md</a>.</p></body></html>"
    );
    (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], html).into_response()
}

async fn wizard_find(State(ctx): St) -> Response {
    let path = ctx.config.clone();
    // The catalog's other modems (driver generic-vara) can be picked too.
    let r = tokio::task::spawn_blocking(move || {
        let catalog: Vec<serde_json::Value> = crate::catalog::state(&path)
            .modems
            .into_iter()
            .map(|e| e.modem)
            .filter(|m| m.driver == crate::config::ModemType::GenericVara)
            .map(|m| json!({ "id": m.id, "name": m.name, "exe": m.exe, "homepage": m.homepage, "shared": m.shared, "settings": m.settings.is_some() }))
            .collect();
        (crate::wizard::find_programs(&path), catalog)
    });
    match r.await {
        Ok((found, catalog)) => Json(json!({ "programs": found, "catalog": catalog })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

/// What the wizard page needs to start: the running mux's file (the suggested file to save
/// in), whether it is there, and whether the mux runs only for the wizard.
async fn wizard_info(State(ctx): St) -> Response {
    let full = std::path::absolute(&ctx.config).unwrap_or_else(|_| ctx.config.clone());
    Json(json!({ "config": full.display().to_string(), "exists": ctx.config.exists(), "setup": ctx.setup })).into_response()
}

async fn wizard_plan(
    State(ctx): St,
    Json(req): Json<crate::wizard::WizardReq>,
) -> Response {
    let path = ctx.config.clone();
    match tokio::task::spawn_blocking(move || crate::wizard::plan_with(&path, &req, &crate::wizard::port_in_use)).await {
        Ok(Ok(plan)) => Json(plan).into_response(),
        Ok(Err(e)) => err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn wizard_apply(
    State(ctx): St,
    Json(req): Json<crate::wizard::WizardReq>,
) -> Response {
    let path = ctx.config.clone();
    let listen = ctx.listen.lock().map(|l| l.clone()).unwrap_or_default();
    match tokio::task::spawn_blocking(move || crate::wizard::apply_with(&path, &req, &listen, &crate::wizard::port_in_use)).await {
        Ok(Ok(done)) => {
            let (call, file) = (&done.plan.callsign, &done.plan.file);
            match &done.backup {
                Some(b) => info!("setup wizard: {call} written to {file} (old file kept as {b})"),
                None => info!("setup wizard: {call} written to {file} (a new file)"),
            }
            // A colour scheme picked before there was a file to save it in.
            let theme = ctx.theme.lock().map(|t| t.clone()).unwrap_or_default();
            if done.plan.new_file && theme != "system" {
                if let Err(e) = settings::set_web_theme(std::path::Path::new(file), &theme) {
                    warn!("the colour scheme isn't saved in {file}: {e:#}");
                }
            }
            ctx.hub.push("config", crate::hub::Level::Info, format!("setup wizard: {call} saved in {file}; restart the mux to use it"));
            Json(done).into_response()
        }
        Ok(Err(e)) => err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

// ---- paired phones ----

async fn phones_page(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    page(&ctx, viewer, &headers, PHONES_PAGE)
}

/// Where a phone can open the pages, now or once it is being added. Asks Windows for this PC's
/// addresses.
async fn phone_reach(ctx: &Ctx, nets: &[networks::NetView]) -> pairing::Reach {
    let listen = ctx.listen.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let bound = ctx.networks.listen_ip();
    let mine = match bound.is_some_and(|ip| ip.to_canonical().is_unspecified()) {
        true => tokio::task::spawn_blocking(pairing::own_addresses).await.unwrap_or_default(),
        false => Vec::new(),
    };
    let host = listen.rsplit_once(':').map_or(listen.as_str(), |(h, _)| h);
    let nets: Vec<IpAddr> = nets.iter().filter(|n| n.on).filter_map(|n| n.ip).collect();
    pairing::reach(host, port_of(&listen).unwrap_or(80), bound, &ctx.allowed_hosts, &mine, &nets, |ip| ctx.networks.allows(ip))
}

/// The list and the code's state. The code itself is only in the answer that made it.
async fn phones_get(State(ctx): St) -> Response {
    let nets = networks_view(&ctx).await;
    let body = json!({
        "phones": ctx.phones.list(),
        "code": ctx.phones.code_state(std::time::Instant::now()),
        "reach": phone_reach(&ctx, &nets).await,
        "networks": nets,
        "now": crate::hub::unix_now(),
    });
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

#[derive(Deserialize)]
struct CodeReq {
    /// One of the addresses `phones_get` gave.
    url: String,
}

/// Add a phone: a new one-time code, and the QR code that opens the pages at `url` with it. The
/// code is after the `#`, which browsers never send. The code being live is what opens the
/// address, if no phone is paired yet.
async fn phones_code(State(ctx): St, Json(req): Json<CodeReq>) -> Response {
    let reach = phone_reach(&ctx, &networks_view(&ctx).await).await;
    let Some(a) = reach.addresses.iter().find(|a| a.url == req.url) else {
        return err(StatusCode::CONFLICT, "a phone can't reach that address now: open this page again");
    };
    let page = format!("{}pair", a.url);
    let made = ctx.phones.new_code(std::time::Instant::now()).and_then(|c| Ok((pairing::qr_svg(&format!("{page}#{c}"))?, c)));
    match made {
        Ok((svg, code)) => {
            ctx.networks.look().await;
            if let Some(shut) = networks_view(&ctx).await.into_iter().find(|n| !n.open && n.url.as_deref() == Some(&a.url)) {
                ctx.phones.cancel_code();
                ctx.networks.poke();
                return err(StatusCode::CONFLICT, shut.note);
            }
            let body = json!({ "code": code, "page": page, "svg": svg, "seconds": pairing::CODE_LIFE.as_secs() });
            ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

async fn phones_cancel(State(ctx): St) -> StatusCode {
    ctx.phones.cancel_code();
    ctx.networks.poke();
    StatusCode::NO_CONTENT
}

async fn phones_remove(State(ctx): St, Path(id): Path<String>) -> Response {
    remove_phones(&ctx, Some(&id))
}

async fn phones_remove_all(State(ctx): St) -> Response {
    remove_phones(&ctx, None)
}

fn remove_phones(ctx: &Ctx, id: Option<&str>) -> Response {
    let removed = ctx.phones.remove(id);
    ctx.networks.poke(); // with the last one gone, nobody is to be let in
    match removed {
        Ok(gone) => {
            for name in &gone {
                info!("phone {name:?} removed");
                ctx.hub.push("mux", crate::hub::Level::Info, format!("{} was removed: it can't connect any more", pairing::in_event(name)));
            }
            Json(json!({ "removed": gone.len() })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

/// The phone's side of pairing. Only a page: opening it changes nothing.
async fn pair_page(State(ctx): St, Extension(viewer): Extension<Viewer>, headers: header::HeaderMap) -> Response {
    page(&ctx, viewer, &headers, PAIR_PAGE)
}

#[derive(Deserialize)]
struct PairReq {
    code: String,
    #[serde(default)]
    name: String,
}

/// A phone sends the code: if it is right, its token goes back in a cookie.
async fn pair(
    State(ctx): St,
    Extension(viewer): Extension<Viewer>,
    ConnectInfo(Conn { peer, .. }): ConnectInfo<Conn>,
    Json(req): Json<PairReq>,
) -> Response {
    if viewer.local {
        return err(StatusCode::CONFLICT, "this is the multiplexer's own PC: it can control everything already");
    }
    let again = viewer.phone.as_ref().map(|p| p.id.as_str());
    let codes = || matches!(ctx.phones.code_state(std::time::Instant::now()), pairing::CodeState::Active { .. });
    let had_code = codes();
    let paired = ctx.phones.pair(std::time::Instant::now(), crate::hub::unix_now(), peer.ip().to_canonical(), &req.code, &req.name, again);
    if had_code != codes() {
        ctx.networks.poke();
    }
    match paired {
        Ok((token, phone)) => {
            info!("phone {:?} paired from {}", phone.name, peer.ip());
            ctx.hub.push("mux", crate::hub::Level::Info, format!("{} was paired: it can watch, change the TX modem and use Force disconnect", pairing::in_event(&phone.name)));
            ([(header::SET_COOKIE, pairing::cookie(&token)), (header::CACHE_CONTROL, "no-store".into())], Json(json!({ "name": phone.name }))).into_response()
        }
        Err(e @ pairing::PairError::NotSaved) => err(StatusCode::INTERNAL_SERVER_ERROR, e.text()),
        Err(e) => err(StatusCode::FORBIDDEN, e.text()),
    }
}

async fn config_browse(
    Json(req): Json<BrowseReq>,
) -> Response {
    match settings::browse(req.start).await {
        Ok(path) => Json(json!({ "path": path })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each page is one document with one script: a page put together badly (two scripts, the
    /// second declaring the same names) shows nothing in the browser.
    #[test]
    fn pages_are_whole() {
        for (name, html) in [
            ("index", INDEX),
            ("config", CONFIG_PAGE),
            ("wizard", WIZARD_PAGE),
            ("about", ABOUT_PAGE),
            ("bandplan", BANDPLAN_PAGE),
            ("donate", DONATE_PAGE),
            ("modems", MODEMS_PAGE),
            ("phones", PHONES_PAGE),
            ("pair", PAIR_PAGE),
        ] {
            for tag in ["<html", "</html>", "<body>", "</body>", "<script>", "</script>", "<header>", "</header>"] {
                assert_eq!(html.matches(tag).count(), 1, "{name}.html: {tag}");
            }
            assert!(html.matches("<main").count() <= 1 && html.matches("<main").count() == html.matches("</main>").count(), "{name}.html: <main>");
            assert!(html.trim_end().ends_with("</html>"), "{name}.html ends early");
            for shared in ["<!--NAV /", "<!--FOOT-->", "/*SHARED*/", "href=\"/mux.css\""] {
                assert_eq!(html.matches(shared).count(), 1, "{name}.html: {shared}");
            }
            // Nothing is loaded from anywhere but the mux.
            for tag in ["<script src", "@import", "url(http", "src=\"http", "<link rel=\"stylesheet\" href=\"http"] {
                assert!(!html.contains(tag), "{name}.html: {tag}");
            }
        }
    }

    // ---- who may use what ----

    use std::net::SocketAddr;

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{HeaderMap, Method};
    use tower::ServiceExt;

    const LAN: &str = "192.168.1.5:8088";
    const FAR: &str = "192.168.1.9:50000";
    const NEAR: &str = "127.0.0.1:50000";
    const SECRET: &str = r"C:\Radio Stuff\VARA\MyVara.exe";

    /// This PC's addresses in the tests (home network, Tailscale), as a test changes them.
    type Mine = Arc<std::sync::Mutex<networks::Found>>;

    struct Bench {
        ctx: Arc<Ctx>,
        mine: Mine,
        requests: tokio::sync::mpsc::UnboundedReceiver<MuxRequest>,
        controls: tokio::sync::mpsc::UnboundedReceiver<Control>,
        dir: PathBuf,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    /// A station N0CALL in a configuration file of its own; nothing is started.
    fn bench(name: &str, allowed: &[&str]) -> Bench {
        let dir = std::env::temp_dir().join(format!("mux-webtest-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("mux.toml");
        let text = format!("[web]\nlisten = \"127.0.0.1:8088\"\n\n[[station]]\nname = \"N0CALL\"\nlisten_cmd_port = 8300\n\n  [[station.modem]]\n  name = \"VARA\"\n  type = \"vara\"\n  cmd_port = 18300\n  program = '{SECRET}'\n  args = '--secret-arg \"D:\\my conf\\x.conf\"'\n");
        std::fs::write(&config, text).unwrap();
        let stations = crate::config::Config::load(&config).unwrap().all_stations();
        let hub = Arc::new(Hub::new());
        let controls = hub.register(crate::hub::InstanceStatus {
            name: "N0CALL".into(),
            listen: "127.0.0.1:8300".into(),
            modem: "127.0.0.1:18300".into(),
            has_kiss: false,
            core: {
                let mut core = crate::core::Core::new(Default::default()).status(std::time::Instant::now());
                core.modems[0].name = "VARA".into();
                core
            },
            state_since: 0.0,
            connections: Default::default(),
            modem_links: Default::default(),
            counters: Default::default(),
            version: None,
            modem_last_rx: None,
            rig: None,
            host: None,
        });
        let mine: Mine = Arc::new(std::sync::Mutex::new(networks::Found { home: Ok(ip("192.168.1.5")), tailscale: Ok(ip("100.64.0.5")) }));
        let found = mine.clone();
        // 127.0.x.y stands in for the last two numbers of each, so nothing opens to the network.
        let stand_in = |ip: IpAddr| match ip {
            IpAddr::V4(v4) => IpAddr::from([127, 0, v4.octets()[2] + 1, v4.octets()[3]]),
            v6 => v6,
        };
        let networks = Arc::new(Networks::with(&crate::config::WebConfig::default(), move || found.lock().unwrap().clone(), stand_in));
        let (tx, requests) = tokio::sync::mpsc::unbounded_channel();
        let ctx = Arc::new(Ctx {
            hub: hub.clone(),
            running: Vec::new(),
            launcher: Arc::new(crate::launcher::Launcher::new(&stations, hub)),
            requests: tx,
            listen: std::sync::Mutex::new("127.0.0.1:8088".into()),
            networks,
            phones: Arc::new(Phones::load(Phones::path_for(&config))),
            setup: false,
            theme: std::sync::Mutex::new("system".into()),
            updates: Arc::new(crate::update::Updates::new(false)),
            allowed_hosts: allowed.iter().map(|s| s.to_string()).collect(),
            private: private_paths(&config, &stations),
            config,
        });
        Bench { ctx, mine, requests, controls, dir }
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    impl Bench {
        /// The routes as served with this `listen`.
        fn app(&self, listen: &str) -> Router {
            app(self.ctx.clone(), HostPolicy::new(listen, 8088, None, &self.ctx.allowed_hosts).0)
        }

        fn untouched(&mut self) -> bool {
            self.requests.try_recv().is_err() && self.controls.try_recv().is_err()
        }
    }

    async fn ask(app: &Router, method: &str, path: &str, peer: &str, host: &str, more: &[(&str, &str)]) -> (StatusCode, HeaderMap, String) {
        send(app, method, path, peer, host, more, "{}").await
    }

    /// Through the address in `host` if it names one that isn't loopback, else the usual one: from
    /// this PC to itself, or in at its home network address.
    async fn send(app: &Router, method: &str, path: &str, peer: &str, host: &str, more: &[(&str, &str)], body: &str) -> (StatusCode, HeaderMap, String) {
        let from = peer.parse::<SocketAddr>().unwrap().ip();
        let named = host.rsplit_once(':').and_then(|(h, _)| h.parse::<IpAddr>().ok()).filter(|ip| !is_loopback(*ip));
        let local = named.unwrap_or(if is_loopback(from) { from } else { ip("192.168.1.5") });
        send_at(app, method, path, (peer, &local.to_string()), host, more, body).await
    }

    /// `ends`: who asks, and this PC's address the connection came in on.
    async fn send_at(app: &Router, method: &str, path: &str, ends: (&str, &str), host: &str, more: &[(&str, &str)], body: &str) -> (StatusCode, HeaderMap, String) {
        let mut r = Request::builder().method(method).uri(path).header("host", host);
        for (k, v) in more {
            r = r.header(*k, *v);
        }
        let mut r = r.header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
        r.extensions_mut().insert(ConnectInfo(Conn { peer: ends.0.parse().unwrap(), local: ip(ends.1) }));
        let res = app.clone().oneshot(r).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let body = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, headers, String::from_utf8_lossy(&body).into_owned())
    }

    /// Every route of the four lists, read from this file so none is forgotten: (path with its
    /// names filled in, what serves it, not for every viewer).
    fn routes() -> Vec<(String, String, bool)> {
        let src = include_str!("web.rs").replace("\r\n", "\n");
        let src = src.split("#[cfg(test)]").next().unwrap();
        let block = |f: &str| src.split(&format!("fn {f}() -> Router<Arc<Ctx>> {{")).nth(1).unwrap().split("\n}\n").next().unwrap();
        let lists = [(block("view_routes"), false), (block("pair_routes"), true), (block("phone_routes"), true), (block("local_routes"), true)];
        // Routes are added in those functions only, one a line, and served only through `app`.
        assert_eq!(src.matches(".route(").count(), lists.iter().map(|l| l.0.matches(".route(").count()).sum::<usize>(), "a route outside the lists");
        for other in ["route_service(", ".nest(", "nest_service(", ".fallback", "method_routing", " any(", " on("] {
            assert!(!src.contains(other), "{other}: teach this test about it");
        }
        assert_eq!((src.matches("axum::serve(").count(), src.matches(".merge(").count(), src.matches("Router::new()").count()), (1, 3, 4));
        let mut v = Vec::new();
        for (text, is_local) in lists {
            let n = v.len();
            for line in text.lines().filter_map(|l| l.trim().strip_prefix(".route(\"")) {
                let (path, by) = line.split_once('"').unwrap();
                let path = path.replace("{name}", "N0CALL").replace("{modem}", "VARA").replace("{id}", "0123456789abcdef").replace("{which}", "license");
                assert!(!path.contains('{'), "{path}: fill in its name above");
                v.push((path, by.to_string(), is_local));
            }
            assert_eq!(v.len() - n, text.matches(".route(").count(), "a route not on one line");
        }
        v
    }

    /// Refused, or sent to the pairing page (a page asked for by a device that isn't paired).
    fn kept_out(st: StatusCode, h: &HeaderMap, path: &str) -> bool {
        match path.starts_with("/api/") {
            true => st == StatusCode::FORBIDDEN,
            false => st == StatusCode::FORBIDDEN || (st == StatusCode::SEE_OTHER && h["location"] == "/pair?go"),
        }
    }

    const CHANGES: [&str; 5] = ["POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

    #[test]
    fn view_routes_only_read() {
        for (path, by, local) in routes() {
            assert!(local || (by.starts_with(", get(") && !by.contains(").")), "{path} changes something: put it in local_routes");
        }
    }

    #[tokio::test]
    async fn radio_test_waits_for_the_end_of_a_transmission() {
        let b = bench("rigtest", &[]);
        let app = b.app("127.0.0.1:8088");
        let test = |body: &'static str| {
            let app = app.clone();
            async move { send(&app, "POST", "/api/config/rig-test", NEAR, "127.0.0.1:8088", &[("x-mux", "1")], body).await }
        };
        assert_eq!(test(r#"{"type":"flrig","host":"a b"}"#).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(test(r#"{"type":"none"}"#).await.0, StatusCode::BAD_GATEWAY);
        b.ctx.hub.update("N0CALL", |s| s.core.ptt = true);
        let (status, _, text) = test(r#"{"type":"none"}"#).await;
        assert!(status == StatusCode::CONFLICT && text.contains("transmitting"), "{status} {text}");
    }

    /// Nobody but this PC can change anything, on any route there is and on one added later.
    #[tokio::test]
    async fn changes_refused_for_everyone_else() {
        let mut b = bench("changes", &["shack-pc"]);
        let mut paths: Vec<String> = routes().into_iter().map(|r| r.0).collect();
        assert!(paths.len() > 30);
        paths.push("/api/added/later".into()); // refused before the router looks for it
        for listen in ["0.0.0.0:8088", LAN] {
            let app = b.app(listen);
            // Pairing is the one change open to others: tested below.
            for path in paths.iter().filter(|p| *p != "/api/pair") {
                for method in CHANGES {
                    for (peer, host, more) in [
                        (FAR, LAN, None),
                        (FAR, "127.0.0.1:8088", None),
                        ("[::ffff:192.168.1.9]:5", "localhost:8088", None),
                        (NEAR, LAN, None),
                        (NEAR, "shack-pc:8088", None),
                        (NEAR, "127.0.0.1:8088", Some(("x-forwarded-for", "192.168.1.9"))),
                    ] {
                        let mut h = vec![("x-mux", "1")];
                        h.extend(more);
                        let (st, ..) = ask(&app, method, path, peer, host, &h).await;
                        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {path} from {peer} at {host} {more:?}");
                    }
                }
            }
        }
        assert!(b.untouched());
    }

    #[tokio::test]
    async fn configuration_refused_for_everyone_else() {
        let b = bench("config", &[]);
        let app = b.app("0.0.0.0:8088");
        let local: Vec<_> = routes().into_iter().filter(|r| r.2).collect();
        for p in ["/config", "/api/config", "/wizard", "/api/wizard/info"] {
            assert!(local.iter().any(|r| r.0 == p), "{p}");
        }
        for (path, ..) in local.iter().filter(|r| r.0 != "/api/pair") {
            let (st, h, body) = ask(&app, "GET", path, FAR, LAN, &[]).await;
            assert!(kept_out(st, &h, path), "{path}: {st}");
            assert!(!body.contains("Radio Stuff"));
            for proxy in ["Forwarded", "X-Forwarded-For", "X-Forwarded-Host", "X-Forwarded-Proto", "Via", "Tailscale-User-Login", "Tailscale-User-Name"] {
                let (st, h, _) = ask(&app, "GET", path, NEAR, "127.0.0.1:8088", &[(proxy, "x")]).await;
                assert!(kept_out(st, &h, path), "{path} {proxy}: {st}");
            }
        }
        // Nor is the rest readable through a proxy.
        assert_eq!(ask(&app, "GET", "/api/status", NEAR, "127.0.0.1:8088", &[("Via", "x")]).await.0, StatusCode::FORBIDDEN);
    }

    /// DNS rebinding: a browser on this PC sent here by another site's name.
    #[tokio::test]
    async fn foreign_host_refused() {
        let mut b = bench("host", &[]);
        for listen in ["127.0.0.1:8088", "0.0.0.0:8088", LAN] {
            let app = b.app(listen);
            for (path, ..) in routes() {
                for method in ["GET", "POST"] {
                    for host in ["evil.example:8088", "evil.example", "127.0.0.1:9999"] {
                        let (st, ..) = ask(&app, method, &path, NEAR, host, &[("x-mux", "1")]).await;
                        assert_eq!(st, StatusCode::FORBIDDEN, "{listen}: {method} {path} at {host}");
                    }
                }
            }
        }
        assert!(b.untouched());
    }

    #[tokio::test]
    async fn this_pc_as_before() {
        let mut b = bench("local", &[]);
        for (listen, host) in [("127.0.0.1:8088", "127.0.0.1:8088"), ("127.0.0.1:8088", "localhost:8088"), ("0.0.0.0:8088", "127.0.0.1:8088"), (LAN, "127.0.0.1:8088")] {
            let app = b.app(listen);
            for path in ["/", "/config", "/api/config", "/wizard", "/api/wizard/info", "/about", "/bandplan", "/bandplan.png", "/logo.png", "/favicon.ico", "/modems", "/api/catalog", "/api/events"] {
                let (st, _, body) = ask(&app, "GET", path, NEAR, host, &[]).await;
                assert_eq!(st, StatusCode::OK, "{path}");
                assert!(!body.contains("data-theme=\"system\" data-"), "{path}");
            }
            let (_, _, body) = ask(&app, "GET", "/api/status", NEAR, host, &[]).await;
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!((&v["view_only"], &v["programs"][0]["program"]), (&json!(false), &json!(SECRET)));
            let x = [("x-mux", "1")];
            assert_eq!(ask(&app, "POST", "/api/instances/N0CALL/disconnect", NEAR, host, &x).await.0, StatusCode::ACCEPTED);
            assert!(matches!(b.controls.try_recv(), Ok(Control::ForceDisconnect { by }) if by == "operator on this PC"));
            assert_eq!(ask(&app, "POST", "/api/instances/N0CALL/tx/VARA", NEAR, host, &x).await.0, StatusCode::ACCEPTED);
            assert!(matches!(b.controls.try_recv(), Ok(Control::SetTxModem { modem, by }) if modem == "VARA" && by == "operator on this PC"));
            assert_eq!(ask(&app, "POST", "/api/instances/NOPE/disconnect", NEAR, host, &x).await.0, StatusCode::NOT_FOUND);
            assert_eq!(ask(&app, "POST", "/api/restart", NEAR, host, &x).await.0, StatusCode::OK);
            assert!(matches!(b.requests.try_recv(), Ok(MuxRequest::RestartAll(None))));
        }
        // X-Mux is still needed, on every change.
        let app = b.app("127.0.0.1:8088");
        for (path, by, _) in routes().iter().filter(|r| r.1.contains("post(")) {
            for h in [&[][..], &[("x-mux", "0")]] {
                assert_eq!(ask(&app, "POST", path, NEAR, "127.0.0.1:8088", h).await.0, StatusCode::FORBIDDEN, "{path} {by}");
            }
        }
        assert!(b.untouched());
    }

    #[tokio::test]
    async fn security_headers_on_every_answer() {
        let b = bench("headers", &[]);
        let app = b.app("0.0.0.0:8088");
        let mut asks: Vec<(&str, String, &str, &str)> = routes().into_iter().map(|r| ("GET", r.0, FAR, LAN)).collect();
        for p in ["/", "/config", "/wizard", "/api/status", "/nope"] {
            asks.push(("GET", p.into(), NEAR, "127.0.0.1:8088"));
        }
        asks.push(("GET", "/".into(), NEAR, "evil.example"));
        asks.push(("POST", "/api/restart".into(), FAR, LAN));
        for (method, path, peer, host) in asks {
            let (st, h, _) = ask(&app, method, &path, peer, host, &[]).await;
            for (k, v) in [("content-security-policy", "frame-ancestors 'none'"), ("x-frame-options", "DENY"), ("x-content-type-options", "nosniff"), ("referrer-policy", "no-referrer")] {
                assert_eq!(h.get(k).and_then(|x| x.to_str().ok()), Some(v), "{method} {path} ({st})");
            }
        }
    }

    #[tokio::test]
    async fn no_paths_for_viewers() {
        let b = bench("paths", &[]);
        let backup = b.dir.join("mux.20261221-010203.toml.bak").display().to_string();
        for text in [
            format!("started VARA: {SECRET} (process 5)"),
            format!("cannot start VARA ({SECRET}): not found"),
            format!("configuration saved; old file kept as {backup}; restart the mux to use it"),
            format!("restarted from {}", b.ctx.config.display()),
            "sound devices taken out of D:\\my conf\\x.conf; pick them in Data2G".into(),
        ] {
            b.ctx.hub.push("N0CALL", crate::hub::Level::Info, text);
        }
        let app = b.app("0.0.0.0:8088");
        let cookie = paired(&b, &app, "x").await;
        let me = [("cookie", cookie.as_str())];
        let secrets = ["Radio Stuff", "MyVara.exe", "secret-arg", "my conf", "x.conf", ".toml", "mux-webtest", "\\\\"];
        for path in routes().into_iter().filter(|r| !r.2 && r.0.starts_with("/api/") && r.0 != "/api/about/license").map(|r| r.0) {
            let (st, _, body) = ask(&app, "GET", &path, FAR, LAN, &me).await;
            assert_eq!(st, StatusCode::OK);
            for s in secrets {
                assert!(!body.contains(s), "{path} shows {s}: {body}");
            }
        }
        let (_, _, body) = ask(&app, "GET", "/api/status", FAR, LAN, &me).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!((&v["view_only"], &v["local"]), (&json!(false), &json!(false)));
        assert_eq!((&v["instances"][0]["name"], &v["programs"][0]["modem"], &v["programs"][0]["state"]), (&json!("N0CALL"), &json!("VARA"), &json!("not-started")));
        let (_, _, body) = ask(&app, "GET", "/api/events", FAR, LAN, &me).await;
        assert!(body.contains("started VARA: ["), "{body}");
        let (_, _, body) = ask(&app, "GET", "/pair", FAR, LAN, &[]).await;
        assert!(body.contains("<html lang=\"en\" data-theme=\"system\" data-remote data-view-only>"));
        // This PC sees them.
        let (_, _, body) = ask(&app, "GET", "/api/events", NEAR, "127.0.0.1:8088", &[]).await;
        assert!(body.contains("Radio Stuff") && body.contains(".toml.bak"));
    }

    /// The version in every page's title, the shared navigation, and the About page's plan.
    #[tokio::test]
    async fn titles_navigation_and_about() {
        let b = bench("titles", &[]);
        let app = b.app("0.0.0.0:8088");
        let named = format!("Modem Multiplexer ({})", env!("CARGO_PKG_VERSION"));
        let all = ["/", "/config", "/wizard", "/about", "/bandplan", "/donate", "/modems", "/phones", "/pair"];
        let phone = ["/", "/about", "/bandplan", "/donate", "/modems", "/pair"];
        let cookie = paired(&b, &app, "x").await;
        let me = [("cookie", cookie.as_str())];
        let asked = all.map(|p| (p, NEAR, "127.0.0.1:8088", &[][..])).into_iter().chain(phone.map(|p| (p, FAR, LAN, &me[..]))).chain([("/pair", FAR, LAN, &[][..])]);
        for (path, peer, host, more) in asked {
            let (st, _, body) = ask(&app, "GET", path, peer, host, more).await;
            assert_eq!(st, StatusCode::OK, "{path}");
            let title = body.split("<title>").nth(1).unwrap().split("</title>").next().unwrap();
            assert!(title.ends_with(&named), "{path}: {title}");
            for left in ["{{VERSION", "<!--NAV", "<!--PLAN", "<!--TABLES", "<!--FOOT"] {
                assert!(!body.contains(left), "{path}: {left}");
            }
            let nav = body.split("<nav").nth(1).unwrap().split("</nav>").next().unwrap();
            assert!(!nav.contains("/bandplan") && nav.contains("</svg>Support App</a>") && nav.contains(">Phones/Tablets<"), "{path}");
        }
        let (_, _, about) = ask(&app, "GET", "/about", FAR, LAN, &me).await;
        for want in ["<h2>A message from ARSFi</h2></summary>", "Show Band Plan", "src=\"/bandplan.png\"", "14.112.500", "/modem-mux-frequency-plan.txt"] {
            assert!(about.contains(want), "{want}");
        }
        // Check for updates is near the top of About, for the mux's PC only, and nowhere else.
        let button = about.find("<button id=\"update\">Check for updates</button>").unwrap();
        assert!(about[..button].ends_with("<div class=\"row pc-only\">\n      ") || about[..button].ends_with("<div class=\"row pc-only\">\r\n      "));
        assert!(button < about.find("User guide:").unwrap());
        let (_, _, modems) = ask(&app, "GET", "/modems", FAR, LAN, &me).await;
        assert!(!modems.contains("id=\"update\"") && modems.contains("<a href=\"/about\">About</a> page"));
        assert!(about.contains("<details>") && !about.contains("<details open"), "closed until asked for");
        assert!(about.contains(&format!("<h2>Modem Multiplexer <span class=\"ver\">({})</span></h2>", env!("CARGO_PKG_VERSION"))));
        let (_, _, donate) = ask(&app, "GET", "/donate", FAR, LAN, &me).await;
        assert!(donate.contains("href=\"https://buymeacoffee.com/k3jsj\" target=\"_blank\" rel=\"noopener noreferrer\""));
        assert!(donate.contains("href=\"/donate\" aria-current=\"page\""));
    }

    /// Another device's colour scheme is its own cookie; this PC's is the one in the file.
    #[tokio::test]
    async fn each_device_keeps_its_own_theme() {
        let b = bench("theme", &[]);
        let app = b.app("0.0.0.0:8088");
        let here = "127.0.0.1:8088";
        let shown = |body: &str| {
            let tag = body.split_once("<html ").unwrap().1.split_once('>').unwrap().0.to_string();
            tag.split_once("data-theme=\"").unwrap().1.split_once('"').unwrap().0.to_string()
        };
        let x = [("x-mux", "1")];
        assert_eq!(send(&app, "POST", "/api/config/theme", NEAR, here, &x, r#"{"theme":"dark"}"#).await.0, StatusCode::OK);
        assert_eq!(crate::config::Config::load(&b.ctx.config).unwrap().web.theme, "dark");
        assert_eq!(send(&app, "POST", "/api/config/theme", NEAR, here, &x, r#"{"theme":"\"><script>"}"#).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        // The theme cookie sent back, if any.
        let sent = |h: &HeaderMap| h.get_all("set-cookie").iter().map(|v| v.to_str().unwrap().to_string()).find(|c| c.starts_with("mux-theme="));
        let phone = paired(&b, &app, "Test phone").await;
        // The pairing page is asked for by a device that isn't paired yet, the others by a phone.
        for (path, pairing) in [("/pair", ""), ("/", &phone), ("/about", &phone), ("/modems", &phone), ("/donate", &phone), ("/bandplan", &phone)] {
            // No choice of its own: this PC's.
            let (st, h, body) = ask(&app, "GET", path, FAR, LAN, &[("cookie", pairing)]).await;
            assert_eq!((st, shown(&body).as_str(), sent(&h)), (StatusCode::OK, "dark", None), "{path}");
            assert!(body.contains("<select id=\"theme\" aria-label=\"Colour scheme\""), "{path}");
            for t in crate::config::THEMES {
                let c = format!("mux-theme={t}");
                let (_, h, body) = ask(&app, "GET", path, FAR, LAN, &[("cookie", &format!("{pairing}; {c}"))]).await;
                assert_eq!(shown(&body), t, "{path}");
                assert_eq!(sent(&h), Some(format!("{c}; Path=/; Max-Age=34560000; SameSite=Lax")));
                // A cookie changes nothing on this PC.
                let (_, h, body) = ask(&app, "GET", path, NEAR, here, &[("cookie", &c)]).await;
                assert_eq!((shown(&body).as_str(), sent(&h)), ("dark", None), "{path}");
            }
        }
        // Only the four names, exactly.
        for bad in ["\"><script>alert(1)</script>", "night\" onload=\"x", "\"night\"", "NIGHT", "night ght", "purple", "", "night%22", "night=x", "night\t.", "<!--FOOT-->", "{{VERSION}}"] {
            let c = format!("mux-theme={bad}");
            let (st, h, body) = ask(&app, "GET", "/pair", FAR, LAN, &[("cookie", &c)]).await;
            assert_eq!((st, sent(&h)), (StatusCode::OK, None), "{bad}");
            assert!(body.contains("<html lang=\"en\" data-theme=\"dark\" data-remote data-view-only>"), "{bad}");
        }
        // Among others, in one header or several; the first good one counts.
        for (cookies, want) in [
            (vec!["a=1; mux-theme=night; b=2"], "night"),
            (vec!["a=1;mux-theme=night;"], "night"),
            (vec!["a=mux-theme=night"], "dark"),
            (vec!["xmux-theme=night; mux-theme2=light; Mux-Theme=light"], "dark"),
            (vec!["mux-theme=<b>; mux-theme=light; mux-theme=night"], "light"),
            (vec!["a=1", "mux-theme=system"], "system"),
            (vec!["mux-theme", ";;=;", "mux-theme=light"], "light"),
        ] {
            let h: Vec<_> = cookies.iter().map(|c| ("cookie", *c)).collect();
            assert_eq!(shown(&ask(&app, "GET", "/pair", FAR, LAN, &h).await.2), want, "{cookies:?}");
        }
        // Beside a phone's pairing, which stays as it was.
        for c in [format!("{phone}; mux-theme=night"), format!("mux-theme=night; {phone}")] {
            let (_, h, body) = ask(&app, "GET", "/", FAR, LAN, &[("cookie", &c)]).await;
            assert!(body.contains("data-theme=\"night\" data-remote>"));
            let set: Vec<_> = h.get_all("set-cookie").iter().map(|v| v.to_str().unwrap()).collect();
            assert_eq!(set.len(), 2, "{set:?}");
            assert!(sent(&h).is_some() && set.iter().any(|s| s.starts_with(&phone) && s.contains("; HttpOnly")));
        }
        // A phone can't change this PC's.
        let me = [X, ("cookie", phone.as_str())];
        assert_eq!(send(&app, "POST", "/api/config/theme", FAR, LAN, &me, r#"{"theme":"light"}"#).await.0, StatusCode::FORBIDDEN);
        assert_eq!(*b.ctx.theme.lock().unwrap(), "dark");
    }

    // ---- paired phones ----

    const PAIR: &str = "/api/pair";
    const X: (&str, &str) = ("x-mux", "1");

    fn new_code(b: &Bench) -> String {
        b.ctx.phones.new_code(std::time::Instant::now()).unwrap()
    }

    /// Pair a phone over the routes; its `Cookie` header.
    async fn paired(b: &Bench, app: &Router, name: &str) -> String {
        let body = json!({ "code": new_code(b), "name": name }).to_string();
        let (st, h, text) = send(app, "POST", PAIR, FAR, LAN, &[X, ("origin", "http://192.168.1.5:8088")], &body).await;
        assert_eq!(st, StatusCode::OK, "{text}");
        let set = h["set-cookie"].to_str().unwrap();
        assert!(set.contains("; HttpOnly") && set.contains("; SameSite=Strict"));
        let cookie = set.split(';').next().unwrap().to_string();
        assert!(!text.contains(cookie.split('=').nth(1).unwrap()), "the token is only in the cookie");
        cookie
    }

    #[tokio::test]
    async fn a_paired_phone_controls_only_its_list() {
        let mut b = bench("phone", &[]);
        let app = b.app("0.0.0.0:8088");
        let cookie = paired(&b, &app, "Test phone").await;
        let me = [X, ("cookie", cookie.as_str())];
        assert_eq!(ask(&app, "POST", "/api/instances/N0CALL/tx/VARA", FAR, LAN, &me).await.0, StatusCode::ACCEPTED);
        assert!(matches!(b.controls.try_recv(), Ok(Control::SetTxModem { modem, by }) if modem == "VARA" && by == "phone “Test phone”"));
        assert_eq!(ask(&app, "POST", "/api/instances/N0CALL/disconnect", FAR, LAN, &me).await.0, StatusCode::ACCEPTED);
        assert!(matches!(b.controls.try_recv(), Ok(Control::ForceDisconnect { by }) if by == "phone “Test phone”"));
        // Everything else that changes something, and everything about the configuration and the
        // phones, stays on the PC.
        let may = ["/api/instances/N0CALL/tx/VARA", "/api/instances/N0CALL/disconnect", PAIR];
        let mut refused = 0;
        for (path, _, closed) in routes().into_iter().filter(|r| !may.contains(&r.0.as_str())) {
            for method in CHANGES.into_iter().chain(closed.then_some("GET")) {
                let (st, _, body) = ask(&app, method, &path, FAR, LAN, &me).await;
                assert_eq!(st, StatusCode::FORBIDDEN, "{method} {path}");
                assert!(!body.contains("Radio Stuff"));
                refused += 1;
            }
        }
        assert!(refused > 150);
        for p in ["/api/phones", "/api/phones/code", "/api/phones/remove-all", "/api/config", "/api/restart", "/api/shutdown", "/api/instances/N0CALL/modems/VARA/start"] {
            assert!(routes().iter().any(|r| r.0 == p && r.2), "{p}");
        }
        assert!(b.untouched());
        // What it is shown: that it can control, its name, no file paths.
        let (_, _, body) = ask(&app, "GET", "/api/status", FAR, LAN, &me).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!((&v["view_only"], &v["local"], &v["phone"]), (&json!(false), &json!(false), &json!("Test phone")));
        assert!(!body.contains("Radio Stuff"));
        let (_, h, body) = ask(&app, "GET", "/", FAR, LAN, &me).await;
        assert!(body.contains("data-theme=\"system\" data-remote>"));
        assert!(h["set-cookie"].to_str().unwrap().starts_with(&cookie), "kept for longer");
        // The PC sees which phone did it, other phones don't.
        assert!(ask(&app, "GET", "/api/events", NEAR, "127.0.0.1:8088", &[]).await.2.contains("Test phone"));
        let other = paired(&b, &app, "Other").await;
        let (_, _, body) = ask(&app, "GET", "/api/events", FAR, LAN, &[("cookie", &other)]).await;
        assert!(!body.contains("Test phone") && body.contains("a phone asked for"), "{body}");
    }

    #[tokio::test]
    async fn unpaired_phones_are_refused() {
        let mut b = bench("unpaired", &[]);
        let app = b.app("0.0.0.0:8088");
        let _ = paired(&b, &app, "Another").await;
        let fake = format!("mux-phone={}", "0".repeat(64));
        for cookie in ["", "mux-phone=", fake.as_str()] {
            for p in ["/api/instances/N0CALL/tx/VARA", "/api/instances/N0CALL/disconnect"] {
                assert_eq!(ask(&app, "POST", p, FAR, LAN, &[X, ("cookie", cookie)]).await.0, StatusCode::FORBIDDEN, "{p} {cookie}");
            }
        }
        assert!(b.untouched());
    }

    #[tokio::test]
    async fn a_removed_phone_is_out_at_once() {
        let mut b = bench("removed", &[]);
        let app = b.app("0.0.0.0:8088");
        let (one, two) = (paired(&b, &app, "One").await, paired(&b, &app, "Two").await);
        let tx = "/api/instances/N0CALL/tx/VARA";
        let id = b.ctx.phones.list()[0].id.clone();
        let here = "127.0.0.1:8088";
        assert_eq!(ask(&app, "POST", &format!("/api/phones/{id}/remove"), NEAR, here, &[X]).await.0, StatusCode::OK);
        assert_eq!(ask(&app, "POST", tx, FAR, LAN, &[X, ("cookie", &one)]).await.0, StatusCode::FORBIDDEN);
        assert_eq!(ask(&app, "GET", "/api/status", FAR, LAN, &[("cookie", &one)]).await.0, StatusCode::FORBIDDEN);
        assert_eq!(ask(&app, "GET", "/api/status", FAR, LAN, &[("cookie", &two)]).await.0, StatusCode::OK);
        assert_eq!(ask(&app, "POST", tx, FAR, LAN, &[X, ("cookie", &two)]).await.0, StatusCode::ACCEPTED);
        assert!(b.controls.try_recv().is_ok());
        assert_eq!(ask(&app, "POST", "/api/phones/remove-all", NEAR, here, &[X]).await.0, StatusCode::OK);
        assert_eq!(ask(&app, "POST", tx, FAR, LAN, &[X, ("cookie", &two)]).await.0, StatusCode::FORBIDDEN);
        assert!(b.untouched());
    }

    /// A connection left over from before a restart gets nothing, from this PC or a phone.
    #[tokio::test]
    async fn an_ended_run_answers_nobody() {
        let mut b = bench("ended", &[]);
        let app = b.app("0.0.0.0:8088");
        let me = paired(&b, &app, "One").await;
        assert_eq!(ask(&app, "GET", "/api/status", FAR, LAN, &[("cookie", &me)]).await.0, StatusCode::OK);
        b.ctx.end();
        for (peer, host) in [(FAR, LAN), (NEAR, "127.0.0.1:8088")] {
            for (method, p) in [("GET", "/api/status"), ("GET", "/pair"), ("POST", "/api/instances/N0CALL/tx/VARA"), ("POST", "/api/phones/remove-all")] {
                assert_eq!(ask(&app, method, p, peer, host, &[X, ("cookie", &me)]).await.0, StatusCode::SERVICE_UNAVAILABLE, "{peer} {p}");
            }
        }
        assert!(b.untouched());
    }

    #[tokio::test]
    async fn made_up_modems_and_long_pairing_requests_are_refused() {
        let mut b = bench("limits", &[]);
        let app = b.app("0.0.0.0:8088");
        let me = paired(&b, &app, "One").await;
        let events = b.ctx.hub.events_after(0, 500).len();
        for modem in ["Nothing", &"A".repeat(60_000)] {
            assert_eq!(ask(&app, "POST", &format!("/api/instances/N0CALL/tx/{modem}"), FAR, LAN, &[X, ("cookie", &me)]).await.0, StatusCode::NOT_FOUND);
        }
        assert_eq!(b.ctx.hub.events_after(0, 500).len(), events);
        assert!(b.untouched());
        let long = format!("{{\"code\":\"{}\"}}", "A".repeat(2000));
        assert_eq!(send(&app, "POST", "/api/pair", FAR, LAN, &[X], &long).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    }

    /// Another site's page, a proxy, the internet: none can pair or use a phone's cookie.
    #[tokio::test]
    async fn phones_only_from_our_page_and_a_private_address() {
        let mut b = bench("origin", &[]);
        let app = b.app("0.0.0.0:8088");
        let cookie = paired(&b, &app, "x").await;
        let code = new_code(&b);
        let body = json!({ "code": code }).to_string();
        let tx = "/api/instances/N0CALL/tx/VARA";
        let c = ("cookie", cookie.as_str());
        for (peer, host, more) in [
            (FAR, LAN, vec![c, X, ("origin", "http://evil.example")]),
            (FAR, LAN, vec![c, X, ("origin", "null")]),
            (FAR, LAN, vec![c, X, ("origin", "http://192.168.1.5:9999")]),
            (FAR, LAN, vec![c]),
            (FAR, "evil.example:8088", vec![c, X]),
            (FAR, LAN, vec![c, X, ("x-forwarded-for", "192.168.1.9")]),
            (FAR, LAN, vec![c, X, ("tailscale-user-login", "x")]),
            ("8.8.8.8:5", LAN, vec![c, X]),
        ] {
            for (path, body) in [(tx, "{}"), (PAIR, body.as_str())] {
                let (st, h, _) = send(&app, "POST", path, peer, host, &more, body).await;
                assert_eq!(st, StatusCode::FORBIDDEN, "{path} from {peer} at {host} {more:?}");
                assert!(!h.contains_key("set-cookie"));
            }
        }
        // The PC's own pages are held to the same origin.
        let (st, ..) = ask(&app, "POST", "/api/restart", NEAR, "127.0.0.1:8088", &[X, ("origin", "http://evil.example")]).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert!(b.untouched());
        assert_eq!(b.ctx.phones.list().len(), 1);
        // None of that used the code up.
        assert_eq!(send(&app, "POST", PAIR, FAR, LAN, &[X], &body).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn reading_never_pairs() {
        let b = bench("get", &[]);
        let app = b.app("0.0.0.0:8088");
        let code = new_code(&b);
        for path in [format!("/pair?code={code}"), format!("/api/pair?code={code}"), format!("/pair/{code}")] {
            for method in ["GET", "HEAD"] {
                let (_, h, body) = ask(&app, method, &path, FAR, LAN, &[X]).await;
                assert!(!h.contains_key("set-cookie") && !body.contains(&code), "{method} {path}");
            }
        }
        assert!(b.ctx.phones.list().is_empty());
        assert_eq!(send(&app, "POST", PAIR, FAR, LAN, &[X], &json!({ "code": code }).to_string()).await.0, StatusCode::OK);
        // Used now.
        assert_eq!(send(&app, "POST", PAIR, FAR, LAN, &[X], &json!({ "code": code }).to_string()).await.0, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn adding_a_phone_on_the_pc() {
        let b = bench("add", &["shack-pc"]);
        let app = b.app("0.0.0.0:8088");
        let here = "127.0.0.1:8088";
        let _asks = b.ctx.networks.serving(8088, Some(ip("127.0.0.1")));
        // Both networks off: no code, and why.
        b.ctx.networks.set(false, false);
        let (_, _, body) = ask(&app, "GET", "/api/phones", NEAR, here, &[]).await;
        assert!(body.contains("\"problem\":\"off\""), "{body}");
        let want = json!({ "url": "http://shack-pc:8088/" }).to_string();
        assert_eq!(send(&app, "POST", "/api/phones/code", NEAR, here, &[X], &want).await.0, StatusCode::CONFLICT);
        assert_eq!(b.ctx.phones.code_state(std::time::Instant::now()), pairing::CodeState::None);
        // On a network address.
        *b.ctx.listen.lock().unwrap() = LAN.into();
        b.ctx.networks.set(true, false);
        let _asks = b.ctx.networks.serving(8088, Some(ip("192.168.1.5")));
        let (st, _, body) = send(&app, "POST", "/api/phones/code", NEAR, here, &[X], &want).await;
        assert_eq!(st, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let code = v["code"].as_str().unwrap();
        assert_eq!(v["page"], json!("http://shack-pc:8088/pair"));
        // The code is told once, and is in no event.
        for path in ["/api/phones", "/api/events", "/api/status", "/phones"] {
            assert!(!ask(&app, "GET", path, NEAR, here, &[]).await.2.contains(code), "{path}");
        }
        assert_eq!(send(&app, "POST", PAIR, NEAR, here, &[X], &json!({ "code": code }).to_string()).await.0, StatusCode::CONFLICT, "the PC itself");
        assert_eq!(ask(&app, "POST", "/api/phones/code/cancel", NEAR, here, &[X]).await.0, StatusCode::NO_CONTENT);
        assert_eq!(send(&app, "POST", PAIR, FAR, LAN, &[X], &json!({ "code": code }).to_string()).await.0, StatusCode::FORBIDDEN);
    }

    // ---- devices that aren't paired, and the two networks ----

    const TAIL: &str = "100.64.0.5:8088";
    const FAR_TAIL: &str = "100.64.0.9:50000";

    /// Every route, asked by a device that isn't paired, however it got here.
    #[tokio::test]
    async fn an_unpaired_device_gets_only_the_pairing_page() {
        let mut b = bench("only-pair", &["shack-pc"]);
        b.ctx.networks.set(true, true);
        b.ctx.hub.push("N0CALL", crate::hub::Level::Info, "worked N1CALL".into());
        let _ = paired(&b, &b.app("0.0.0.0:8088"), "Zelda").await;
        let hashed = std::fs::read_to_string(Phones::path_for(&b.ctx.config)).unwrap().split("\"token_sha256\": \"").nth(1).unwrap()[..64].to_string();
        let mut paths: Vec<String> = routes().into_iter().map(|r| r.0).collect();
        paths.extend(["/nope", "/pair/", "//pair", "/pair/../api/status", "/api/hello/x", "/api/nope"].map(String::from));
        // Made-up cookies: none, empty, wrong, and the hash kept in the file.
        let cookies = ["".to_string(), "mux-phone=".into(), format!("mux-phone={}", "0".repeat(64)), format!("mux-phone={hashed}"), format!("mux-phone={hashed}; mux-phone={hashed}"), "local=true; phone=Zelda".into()];
        let ways = [
            (FAR, "192.168.1.5", LAN),
            (FAR, "192.168.1.5", "shack-pc:8088"),
            (FAR, "192.168.1.5", "127.0.0.1:8088"),
            ("[::ffff:192.168.1.9]:5", "::ffff:192.168.1.5", LAN),
            (FAR_TAIL, "100.64.0.5", TAIL),
            ("203.0.113.9:5", "203.0.113.5", "203.0.113.5:8088"),
            (NEAR, "127.0.0.1", "shack-pc:8088"),
        ];
        for listen in ["0.0.0.0:8088", "203.0.113.5:8088", "127.0.0.1:8088"] {
            let app = b.app(listen);
            for (peer, local, host) in ways {
                for path in &paths {
                    for (i, cookie) in cookies.iter().enumerate().filter(|(i, _)| *i == 3 || path == "/api/status" || path == "/") {
                        for method in ["GET", "HEAD"] {
                            let (st, h, body) = send_at(&app, method, path, (peer, local), host, &[("cookie", cookie), X], "").await;
                            let what = format!("{method} {path} from {peer} at {host}, {listen}, cookie {i}");
                            if ["/pair", "/mux.css", "/favicon.ico", "/api/hello"].contains(&path.as_str()) {
                                assert_eq!(st, StatusCode::OK, "{what}");
                            } else {
                                assert!(kept_out(st, &h, path), "{what}: {st}");
                            }
                            for secret in ["N0CALL", "N1CALL", "VARA", "Zelda", "Radio Stuff"] {
                                assert!(!body.contains(secret), "{what} tells {secret}");
                            }
                            assert!(!h.contains_key("set-cookie"), "{what}");
                        }
                    }
                }
            }
        }
        assert!(b.untouched());
        let (_, _, hello) = ask(&b.app(LAN), "GET", "/api/hello", FAR, LAN, &[]).await;
        assert_eq!(serde_json::from_str::<serde_json::Value>(&hello).unwrap(), json!({ "product": "modem-multiplexer", "api": 1 }));
    }

    #[tokio::test]
    async fn a_network_that_is_off_gets_nothing() {
        let mut b = bench("net-off", &["shack-pc"]);
        let app = b.app("0.0.0.0:8088"); // `listen` keeps the addresses open: the switch counts
        let cookie = paired(&b, &app, "x").await;
        let me = [X, ("cookie", cookie.as_str())];
        let home = [((FAR, "192.168.1.5"), LAN), (("[::ffff:192.168.1.9]:5", "::ffff:192.168.1.5"), LAN), ((FAR, "192.168.1.5"), "127.0.0.1:8088"), (("192.168.1.5:5", "192.168.1.5"), LAN)];
        let tail = [((FAR_TAIL, "100.64.0.5"), TAIL), (("[::ffff:100.64.0.9]:5", "::ffff:100.64.0.5"), TAIL), ((FAR_TAIL, "100.64.0.5"), "shack-pc:8088")];
        // Naming another network's address doesn't help.
        let mixed = ((FAR_TAIL, "100.64.0.5"), LAN);
        for (set, on, off) in [((true, false), &home[..], &tail[..]), ((false, true), &tail[..], &home[..])] {
            b.ctx.networks.set(set.0, set.1);
            for (ends, host) in on {
                assert_eq!(send_at(&app, "GET", "/api/status", *ends, host, &me, "").await.0, StatusCode::OK, "{ends:?} {host}");
            }
            for (ends, host) in off.iter().chain((!set.1).then_some(&mixed)) {
                for (path, ..) in routes() {
                    for method in ["GET", "POST"] {
                        let (st, h, _) = send_at(&app, method, &path, *ends, host, &me, "{}").await;
                        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {path} {ends:?} {host}");
                        assert_eq!(h["connection"], "close");
                    }
                }
            }
        }
        b.ctx.networks.set(false, false);
        for (ends, host) in home.iter().chain(&tail) {
            assert_eq!(send_at(&app, "GET", "/pair", *ends, host, &me, "").await.0, StatusCode::FORBIDDEN);
        }
        // This PC is never cut off.
        assert_eq!(ask(&app, "GET", "/api/config", NEAR, "127.0.0.1:8088", &[]).await.0, StatusCode::OK);
        assert!(b.untouched());
    }

    // ---- listeners (real sockets, all on loopback) ----

    /// One connection kept open, as a browser does.
    struct Client(tokio::net::TcpStream, String);

    impl Client {
        async fn new(to: &str, host: &str) -> Option<Client> {
            Some(Client(tokio::net::TcpStream::connect(to).await.ok()?, host.to_string()))
        }

        /// The answer, or None if the connection has ended.
        async fn ask(&mut self, method: &str, path: &str, cookie: &str, body: &str) -> Option<(u16, String)> {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let host = &self.1;
            let req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nX-Mux: 1\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            self.0.write_all(req.as_bytes()).await.ok()?;
            let mut got = Vec::new();
            loop {
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let len = head.to_lowercase().split("content-length: ").nth(1).map_or(0, |l| l.split("\r\n").next().unwrap().parse().unwrap());
                    if rest.len() >= len {
                        return Some((head[9..12].parse().unwrap(), text));
                    }
                }
                let mut buf = [0u8; 4096];
                match self.0.read(&mut buf).await {
                    Ok(n) if n > 0 => got.extend(&buf[..n]),
                    _ => return None,
                }
            }
        }
    }

    async fn until(what: &str, mut ok: impl AsyncFnMut() -> bool) {
        for _ in 0..200 {
            if ok().await {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("{what}: not within 5 s");
    }

    /// Windows takes 2 s to say that nothing answers on a closed port; an open one answers at once.
    async fn is_open(at: &str) -> bool {
        let half = std::time::Duration::from_millis(500);
        matches!(tokio::time::timeout(half, tokio::net::TcpStream::connect(at)).await, Ok(Ok(_)))
    }

    /// The home network address from nothing paired to the last phone removed.
    #[tokio::test]
    async fn the_home_address_opens_only_for_somebody() {
        let b = bench("life", &[]);
        let port = free_port();
        let here = format!("127.0.0.1:{port}");
        *b.ctx.listen.lock().unwrap() = here.clone();
        let t = tokio::spawn(serve_on(Bound::open(&here, false).await.unwrap(), b.ctx.clone()));
        let (lan, lan_host) = (format!("127.0.2.5:{port}"), format!("192.168.1.5:{port}"));
        let (tail, tail_host) = (format!("127.0.1.5:{port}"), format!("100.64.0.5:{port}"));
        let mut pc = Client::new(&here, &here).await.unwrap();
        // Nobody to let in.
        assert_eq!(pc.ask("GET", "/api/phones", "", "").await.unwrap().0, 200);
        b.ctx.networks.look().await;
        assert!(!is_open(&lan).await && !is_open(&tail).await);
        // Add a phone: the address is open when the code is shown; Cancel closes it.
        let add = json!({ "url": format!("http://{lan_host}/") }).to_string();
        assert_eq!(pc.ask("POST", "/api/phones/code", "", &add).await.unwrap().0, 200);
        assert!(is_open(&lan).await && !is_open(&tail).await);
        assert_eq!(fetch(&lan, &lan_host, "/pair").await, Some(200));
        assert_eq!(fetch(&lan, &here, "/api/config").await, Some(403), "never as this PC");
        assert_eq!(pc.ask("POST", "/api/phones/code/cancel", "", "").await.unwrap().0, 204);
        until("closed after Cancel", async || !is_open(&lan).await).await;
        // Pair for real.
        let (_, made) = pc.ask("POST", "/api/phones/code", "", &add).await.unwrap();
        let code = made.split("\"code\":\"").nth(1).unwrap()[..8].to_string();
        let mut phone = Client::new(&lan, &lan_host).await.unwrap();
        assert_eq!(phone.ask("GET", "/api/status", "", "").await.unwrap().0, 403);
        let (st, answer) = phone.ask("POST", PAIR, "", &json!({ "code": code, "name": "x" }).to_string()).await.unwrap();
        assert_eq!(st, 200, "{answer}");
        let cookie = answer.split("set-cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string();
        assert_eq!(phone.ask("GET", "/api/status", &cookie, "").await.unwrap().0, 200);
        // Switched off with that connection open: nothing more comes through it, or a new one.
        let (st, answer) = pc.ask("POST", "/api/config/networks", "", "{\"local_network\":false,\"tailscale\":true}").await.unwrap();
        assert!(st == 200 && answer.contains("Off: devices on it can't connect"), "{answer}");
        assert!(phone.ask("GET", "/api/status", &cookie, "").await.is_none_or(|(st, _)| st == 403));
        assert!(phone.ask("GET", "/pair", &cookie, "").await.is_none(), "the connection has ended");
        assert!(!is_open(&lan).await && is_open(&tail).await);
        assert!(!crate::config::Config::load(&b.ctx.config).unwrap().web.local_network);
        // The other network isn't affected, and Host is held to its own address.
        let mut phone = Client::new(&tail, &tail_host).await.unwrap();
        assert_eq!(phone.ask("GET", "/api/status", &cookie, "").await.unwrap().0, 200);
        assert_eq!(fetch(&tail, &lan_host, "/pair").await, Some(403));
        // On again, then the last phone removed.
        assert_eq!(pc.ask("POST", "/api/config/networks", "", "{\"local_network\":true,\"tailscale\":true}").await.unwrap().0, 200);
        assert!(is_open(&lan).await);
        assert_eq!(pc.ask("POST", "/api/phones/remove-all", "", "").await.unwrap().0, 200);
        assert!(phone.ask("GET", "/api/status", &cookie, "").await.is_none_or(|(st, _)| st == 403));
        until("closed after the last phone", async || !is_open(&lan).await && !is_open(&tail).await).await;
        assert_eq!(pc.ask("GET", "/api/config", "", "").await.unwrap().0, 200, "this PC all along");
        t.abort();
    }

    #[tokio::test]
    async fn the_home_address_changes_or_fails() {
        let b = bench("roam", &[]);
        let port = free_port();
        let here = format!("127.0.0.1:{port}");
        new_code(&b); // somebody to let in
        let t = tokio::spawn(serve_on(Bound::open(&here, false).await.unwrap(), b.ctx.clone()));
        let (old, new) = (format!("127.0.2.5:{port}"), format!("127.0.2.6:{port}"));
        until("opened at the start", async || is_open(&old).await).await;
        // Another address, taken by another program at first.
        let taken = TcpListener::bind(&new).await.unwrap();
        b.mine.lock().unwrap().home = Ok(ip("192.168.1.6"));
        b.ctx.networks.look().await;
        b.ctx.networks.look().await;
        assert!(!is_open(&old).await);
        let view = b.ctx.networks.view(true).await;
        assert!(!view[1].open && view[1].note.starts_with(&format!("Can't open http://192.168.1.6:{port}/")), "{}", view[1].note);
        assert_eq!(fetch(&here, &here, "/api/config").await, Some(200));
        let told = b.ctx.hub.events_after(0, 100).into_iter().filter(|e| e.text.contains("can't open http://192.168.1.6")).count();
        assert_eq!(told, 1, "said once, not at every look");
        // Free again: it opens, and only the new Host is ours.
        drop(taken);
        b.ctx.networks.look().await;
        assert_eq!(fetch(&new, &format!("192.168.1.6:{port}"), "/pair").await, Some(200));
        assert_eq!(fetch(&new, &format!("192.168.1.5:{port}"), "/pair").await, Some(403));
        // No network at all, then back.
        b.mine.lock().unwrap().home = Err("no Wi-Fi");
        b.ctx.networks.look().await;
        assert!(!is_open(&new).await);
        assert_eq!(fetch(&here, &here, "/api/config").await, Some(200));
        b.mine.lock().unwrap().home = Ok(ip("192.168.1.5"));
        b.ctx.networks.look().await;
        assert!(is_open(&old).await);
        // Stopping the pages closes it too.
        t.abort();
        let _ = t.await;
        until("closed with the pages", async || TcpListener::bind(&old).await.is_ok()).await;
    }

    #[tokio::test]
    async fn the_home_address_moves_with_the_port() {
        let mut b = bench("move-net", &[]);
        new_code(&b);
        let (one, two) = (free_port(), free_port());
        let here = format!("127.0.0.1:{one}");
        let old = tokio::spawn(serve_on(Bound::open(&here, false).await.unwrap(), b.ctx.clone()));
        until("open at the old port", async || is_open(&format!("127.0.2.5:{one}")).await).await;
        let mut pc = Client::new(&here, &here).await.unwrap();
        assert_eq!(pc.ask("POST", "/api/config/web", "", &json!({ "port": two }).to_string()).await.unwrap().0, 200);
        let Ok(MuxRequest::MoveWeb(bound)) = b.requests.try_recv() else { panic!("no move asked for") };
        let new = tokio::spawn(serve_on(bound, b.ctx.clone()));
        until("open at the new port", async || is_open(&format!("127.0.2.5:{two}")).await).await;
        // Both run for a moment; the switch cuts off both.
        b.ctx.networks.set(false, false);
        assert_eq!(fetch(&format!("127.0.2.5:{one}"), &format!("192.168.1.5:{one}"), "/pair").await, Some(403));
        b.ctx.networks.look().await;
        assert!(!is_open(&format!("127.0.2.5:{two}")).await);
        old.abort();
        let _ = old.await;
        until("closed at the old port", async || !is_open(&format!("127.0.2.5:{one}")).await && !is_open(&here).await).await;
        assert_eq!(fetch(&format!("127.0.0.1:{two}"), &format!("127.0.0.1:{two}"), "/api/config").await, Some(200));
        new.abort();
    }

    #[tokio::test]
    async fn an_address_that_is_taken_gives_no_code() {
        let b = bench("taken", &[]);
        let port = free_port();
        let here = format!("127.0.0.1:{port}");
        let _taken = TcpListener::bind(format!("127.0.2.5:{port}")).await.unwrap();
        let t = tokio::spawn(serve_on(Bound::open(&here, false).await.unwrap(), b.ctx.clone()));
        let mut pc = Client::new(&here, &here).await.unwrap();
        let (st, answer) = pc.ask("POST", "/api/phones/code", "", &json!({ "url": format!("http://192.168.1.5:{port}/") }).to_string()).await.unwrap();
        assert!(st == 409 && answer.contains("Can't open"), "{answer}");
        assert_eq!(b.ctx.phones.code_state(std::time::Instant::now()), pairing::CodeState::None);
        t.abort();
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    /// GET over a real connection: the answer's status, or None if nothing answers there. Reads
    /// only its start, so a big page isn't sent whole.
    async fn fetch(to: &str, host: &str, path: &str) -> Option<u16> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(to).await.ok()?;
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).await.ok()?;
        let mut start = [0u8; 12]; // "HTTP/1.1 200"
        s.read_exact(&mut start).await.ok()?;
        std::str::from_utf8(&start[9..]).ok()?.parse().ok()
    }

    /// 127.0.0.2 stands in for the network address, so the test opens nothing to the network.
    #[tokio::test]
    async fn network_address_is_served_on_this_pc_too() {
        let b = bench("both", &[]);
        let port = free_port();
        let listen = format!("192.168.1.5:{port}");
        let stand_in = |a: String| async move { TcpListener::bind(a.replace("192.168.1.5", "127.0.0.2")).await };
        let bound = Bound::open_with(&listen, stand_in).await.unwrap();
        assert!(bound.problem.is_none() && bound.listeners.len() == 2);
        let t = tokio::spawn(serve_on(bound, b.ctx.clone()));
        assert_eq!(fetch(&format!("127.0.0.1:{port}"), &format!("127.0.0.1:{port}"), "/api/config").await, Some(200));
        let lan = format!("127.0.0.2:{port}");
        assert_eq!(fetch(&lan, &listen, "/pair").await, Some(200));
        assert_eq!(fetch(&lan, &listen, "/").await, Some(303));
        assert_eq!(fetch(&lan, &listen, "/api/status").await, Some(403));
        assert_eq!(fetch(&lan, &listen, "/api/config").await, Some(403));
        // Stopping the page (a restart, or a move to another port) closes both.
        t.abort();
        let _ = t.await;
        assert!(TcpListener::bind(format!("127.0.0.1:{port}")).await.is_ok() && TcpListener::bind(lan).await.is_ok());
    }

    #[tokio::test]
    async fn network_address_that_fails_leaves_the_local_page() {
        let b = bench("lanfail", &[]);
        let port = free_port();
        // An address no PC has (reserved for documentation).
        let bound = Bound::open(&format!("192.0.2.1:{port}"), false).await.unwrap();
        assert!(bound.problem.is_some());
        let t = tokio::spawn(serve_on(bound, b.ctx.clone()));
        let here = format!("127.0.0.1:{port}");
        assert_eq!(fetch(&here, &here, "/api/config").await, Some(200));
        assert!(b.ctx.hub.events_after(0, 10).iter().any(|e| e.text.contains("can't listen on 192.0.2.1")));
        t.abort();
    }

    #[tokio::test]
    async fn listeners_for_each_address() {
        let addrs = |listen: &'static str, fail: &'static [&'static str], kind: std::io::ErrorKind| async move {
            let b = Bound::open_with(listen, |a| async move {
                if fail.contains(&a.as_str()) { return Err(kind.into()); }
                TcpListener::bind("127.0.0.1:0").await
            })
            .await;
            b.map(|b| b.listeners.len())
        };
        use std::io::ErrorKind::{AddrInUse, AddrNotAvailable};
        assert_eq!(addrs("127.0.0.1:8088", &[], AddrInUse).await.unwrap(), 1);
        assert_eq!(addrs("0.0.0.0:8088", &[], AddrInUse).await.unwrap(), 1);
        assert_eq!(addrs("192.168.1.5:8088", &[], AddrInUse).await.unwrap(), 2);
        assert_eq!(addrs("[::]:8088", &[], AddrInUse).await.unwrap(), if cfg!(windows) { 2 } else { 1 });
        assert_eq!(addrs("192.168.1.5:8088", &["192.168.1.5:8088"], AddrNotAvailable).await.unwrap(), 1);
        assert!(addrs("127.0.0.1:8088", &["127.0.0.1:8088"], AddrInUse).await.is_err());
        assert!(addrs("0.0.0.0:8088", &["0.0.0.0:8088"], AddrInUse).await.is_err(), "another mux has the port");
        assert_eq!(local_address("0.0.0.0:9000"), "127.0.0.1:9000");
        assert_eq!(local_address("[::1]:9000"), "[::1]:9000");
        assert_eq!(local_address("localhost:9000"), "localhost:9000");
    }

    #[tokio::test]
    async fn port_moves_while_running() {
        let mut b = bench("move", &[]);
        let port = free_port();
        let app = b.app("127.0.0.1:8088");
        let mut r = Request::builder().method(Method::POST).uri("/api/config/web").header("host", "127.0.0.1:8088").header("x-mux", "1").header("content-type", "application/json")
            .body(Body::from(format!("{{\"port\":{port}}}"))).unwrap();
        r.extensions_mut().insert(ConnectInfo(Conn { peer: NEAR.parse().unwrap(), local: ip("127.0.0.1") }));
        assert_eq!(app.oneshot(r).await.unwrap().status(), StatusCode::OK);
        let Ok(MuxRequest::MoveWeb(bound)) = b.requests.try_recv() else { panic!("no move asked for") };
        let t = tokio::spawn(serve_on(bound, b.ctx.clone()));
        let here = format!("127.0.0.1:{port}");
        assert_eq!(fetch(&here, &here, "/api/config").await, Some(200));
        assert_eq!(*b.ctx.listen.lock().unwrap(), here);
        assert_eq!(crate::config::Config::load(&b.ctx.config).unwrap().web.listen, here);
        t.abort();
    }
}
