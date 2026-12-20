//! Status page: GET / (the page), GET /api/status, GET /api/events?after=N,
//! POST /api/instances/{name}/disconnect, POST /api/instances/{name}/tx/{modem} (TX modem),
//! POST /api/instances/{name}/modems/{modem}/start (phase 5: start the modem's program; from
//! this PC only, and only the program saved in the configuration the mux loaded).
//! About page: GET /about, GET /api/about/{disclaimer,license,notices} (DISCLAIMER.txt, LICENSE,
//! THIRD-PARTY-NOTICES.txt, read from disk each time).
//! GET /user-guide.pdf: docs/user-guide.pdf for the About page, read from disk each time.
//! Band plan page: GET /bandplan (the frequency plan's chart and a table for each band),
//! GET /bandplan.png, GET /modem-mux-frequency-plan.txt (both built into the program).
//! Modems page (docs/08): GET /modems, GET /api/catalog (the modem catalog in use, the
//! validation list, which copies), and from this PC only: POST /api/catalog/modem (save one),
//! POST /api/catalog/modem/{id}/remove, POST /api/catalog/modem/{id}/reset,
//! POST /api/catalog/update (Check for updates: the only time the mux downloads anything).
//! Configuration page's Scan for modems (this PC only): POST /api/config/scan (the catalog's
//! modems found on this PC), POST /api/config/free-ports (ports for one more modem), POST /api/config/modem-settings (set a
//! catalog modem's own ports and callsign in its settings file).
//! Configuration page (phase 4): GET /config, GET /api/config, POST /api/config (save),
//! POST /api/config/test (Test connection), POST /api/config/browse (file picker),
//! POST /api/restart (start the mux again from the file), POST /api/config/web (move the
//! status page to another port). These answer only connections from this PC, whatever address
//! the page listens on.
//!
//! For example: `curl -X POST -H "X-Mux: 1" http://127.0.0.1:8088/api/instances/N0CALL/tx/Mercury`
//!
//! The page is served on 127.0.0.1 by default. Two guards keep other web pages out:
//! the Host header must be the address the browser used for this server (blocks DNS
//! rebinding), and POSTs need an `X-Mux: 1` header, which a cross-site form can't send.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tracing::info;

use crate::hub::{Control, Hub};
use crate::settings;

const INDEX: &str = include_str!("ui/index.html");
const CONFIG_PAGE: &str = include_str!("ui/config.html");
const WIZARD_PAGE: &str = include_str!("ui/wizard.html");
const ABOUT_PAGE: &str = include_str!("ui/about.html");
const BANDPLAN_PAGE: &str = include_str!("ui/bandplan.html");
const MODEMS_PAGE: &str = include_str!("ui/modems.html");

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
    /// No configuration file yet: only the setup wizard is useful (`/` and `/config` go there).
    pub setup: bool,
    /// The pages' colour scheme (`[web] theme`), put on each page as it is served.
    pub theme: std::sync::Mutex<String>,
}

/// A page, in the colour scheme picked on the configuration page (no flash of the other one).
fn page(ctx: &Ctx, html: &str) -> Response {
    let theme = ctx.theme.lock().map(|t| t.clone()).unwrap_or_default();
    let html = html.replacen("<html lang=\"en\">", &format!("<html lang=\"en\" data-theme=\"{theme}\">"), 1);
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], html).into_response()
}

/// What the web UI asks `main` to do.
pub enum MuxRequest {
    /// Start everything again from the configuration file, or from this other one (the setup
    /// wizard saved to it).
    RestartAll(Option<PathBuf>),
    /// Stop everything and exit, closing the modem programs first if asked.
    Shutdown { close_modems: bool },
    /// Serve the status page on this listener (already bound) and close the old one. VarAC and
    /// the modems aren't touched.
    MoveWeb { listener: tokio::net::TcpListener, listen: String },
}

type St = State<Arc<Ctx>>;

/// `retry_bind`: after a restart, wait a little for the old run's port to be released.
pub async fn serve(listen: String, ctx: Arc<Ctx>, retry_bind: bool) -> Result<()> {
    let listener = crate::proxy::bind(&listen, retry_bind)
        .await
        .with_context(|| format!("web UI: cannot listen on {listen}"))?;
    serve_on(listener, listen, ctx).await
}

/// Serve the pages on a listener already bound to `listen`.
pub async fn serve_on(listener: tokio::net::TcpListener, listen: String, ctx: Arc<Ctx>) -> Result<()> {
    *ctx.listen.lock().unwrap_or_else(|p| p.into_inner()) = listen.clone();
    let port = listener.local_addr()?.port();
    let allowed: Arc<Vec<String>> = Arc::new(allowed_hosts(&listen, port));
    info!("status page: http://{listen}/");

    let app = Router::new()
        .route("/", get(index))
        .route("/api/status", get(status))
        .route("/api/events", get(events))
        .route("/api/instances/{name}/disconnect", post(disconnect))
        .route("/api/instances/{name}/tx/{modem}", post(set_tx))
        .route("/api/instances/{name}/modems/{modem}/start", post(start_modem))
        .route("/config", get(config_page))
        .route("/api/config", get(config_get).post(config_save))
        .route("/api/config/test", post(config_test))
        .route("/api/config/browse", post(config_browse))
        .route("/api/restart", post(restart))
        .route("/api/shutdown", post(shutdown))
        .route("/api/config/web", post(config_web))
        .route("/api/config/theme", post(config_theme))
        .route("/api/config/scan", post(config_scan))
        .route("/api/config/free-ports", post(config_free_ports))
        .route("/api/config/modem-settings", post(config_modem_settings))
        .route("/wizard", get(wizard_page))
        .route("/about", get(about_page))
        .route("/user-guide.pdf", get(user_guide))
        .route("/bandplan", get(bandplan_page))
        .route("/bandplan.png", get(bandplan_png))
        .route("/modem-mux-frequency-plan.txt", get(bandplan_txt))
        .route("/modems", get(modems_page))
        .route("/api/catalog", get(catalog_get))
        .route("/api/catalog/modem", post(catalog_save))
        .route("/api/catalog/modem/{id}/remove", post(catalog_remove))
        .route("/api/catalog/modem/{id}/reset", post(catalog_reset))
        .route("/api/catalog/update", post(catalog_update))
        .route("/api/about/{which}", get(about_file))
        .route("/api/wizard/find", post(wizard_find))
        .route("/api/wizard/info", get(wizard_info))
        .route("/api/wizard/plan", post(wizard_plan))
        .route("/api/wizard/apply", post(wizard_apply))
        .with_state(ctx)
        .layer(middleware::from_fn(move |req: Request, next: Next| {
            let allowed = allowed.clone();
            async move { check_host(&allowed, req, next).await }
        }));
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .await
        .context("web UI stopped")?;
    Ok(())
}

fn allowed_hosts(listen: &str, port: u16) -> Vec<String> {
    let host = listen.rsplit_once(':').map(|(h, _)| h).unwrap_or(listen);
    let mut v = vec![
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];
    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "0.0.0.0" | "[::]") {
        v.push(format!("{host}:{port}"));
    }
    if matches!(host, "0.0.0.0" | "[::]") {
        v.clear(); // listening on every interface: the operator chose to allow any host name
    }
    v
}

async fn check_host(allowed: &[String], req: Request, next: Next) -> Response {
    if !allowed.is_empty() {
        let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
        if !allowed.iter().any(|a| a.eq_ignore_ascii_case(host)) {
            return (StatusCode::FORBIDDEN, "unexpected Host header").into_response();
        }
    }
    next.run(req).await
}

async fn index(State(ctx): St) -> Response {
    if ctx.setup {
        return axum::response::Redirect::temporary("/wizard").into_response();
    }
    page(&ctx, INDEX)
}

async fn status(State(ctx): St) -> impl IntoResponse {
    let mut snap = ctx.hub.snapshot();
    snap["programs"] = json!(ctx.launcher.status());
    ([(header::CACHE_CONTROL, "no-store")], Json(snap))
}

#[derive(Deserialize)]
struct EventsQuery {
    after: Option<u64>,
}

async fn events(State(ctx): St, Query(q): Query<EventsQuery>) -> impl IntoResponse {
    let ev = ctx.hub.events_after(q.after.unwrap_or(0), 500);
    ([(header::CACHE_CONTROL, "no-store")], Json(serde_json::json!({ "events": ev })))
}

async fn disconnect(
    State(ctx): St,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> StatusCode {
    if headers.get("x-mux").and_then(|v| v.to_str().ok()) != Some("1") {
        return StatusCode::FORBIDDEN;
    }
    if ctx.hub.control(&name, Control::ForceDisconnect) {
        StatusCode::ACCEPTED
    } else {
        StatusCode::NOT_FOUND
    }
}

/// Make `modem` the station's TX modem (at once when idle, otherwise after the session).
/// An unknown modem name is reported in the event log.
async fn set_tx(
    State(ctx): St,
    Path((name, modem)): Path<(String, String)>,
    headers: HeaderMap,
) -> StatusCode {
    if headers.get("x-mux").and_then(|v| v.to_str().ok()) != Some("1") {
        return StatusCode::FORBIDDEN;
    }
    if ctx.hub.control(&name, Control::SetTxModem(modem)) {
        StatusCode::ACCEPTED
    } else {
        StatusCode::NOT_FOUND
    }
}

/// Phase 5: start a modem's program (the path saved in the configuration, never one from the
/// request). Refused when it is running already or its command port answers.
async fn start_modem(
    State(ctx): St,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((name, modem)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    use crate::launcher::StartError;
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "modems can only be started from this PC");
    }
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

fn local(peer: &SocketAddr) -> bool {
    peer.ip().is_loopback()
}

fn forged(headers: &HeaderMap) -> bool {
    headers.get("x-mux").and_then(|v| v.to_str().ok()) != Some("1")
}

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(json!({ "error": msg.into() }))).into_response()
}

async fn config_page(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if ctx.setup {
        return axum::response::Redirect::temporary("/wizard").into_response();
    }
    if !local(&peer) {
        return (StatusCode::FORBIDDEN, "the configuration page only works on the PC running the mux").into_response();
    }
    page(&ctx, CONFIG_PAGE)
}

async fn config_get(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if !local(&peer) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
    match settings::read(&ctx.config) {
        Ok(f) => ([(header::CACHE_CONTROL, "no-store")], Json(f)).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

async fn config_save(
    State(ctx): St,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(form): Json<Vec<settings::StationForm>>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
    match settings::save(&ctx.config, &form) {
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
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<settings::TestReq>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Option<Json<ShutdownReq>>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Option<Json<RestartReq>>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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
    Json(json!({ "restarting": true, "web_enabled": cfg.web.enabled, "web": cfg.web.listen })).into_response()
}

#[derive(Deserialize)]
struct ThemeReq {
    theme: String,
}

/// The pages' colour scheme: saved in `[web] theme` (with a backup) and used for every page
/// served from now on. With no configuration file yet (setup wizard) it is kept until restart.
async fn config_theme(
    State(ctx): St,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<ThemeReq>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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
struct WebPortReq {
    port: u16,
}

/// Move the status page (and this page) to another port: the new port is opened first, so a
/// port that can't be used changes nothing; then `[web] listen` is saved (with a backup) and
/// the old port is closed. VarAC and the modems aren't touched.
async fn config_web(
    State(ctx): St,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<WebPortReq>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
    let current = ctx.listen.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let listen = settings::with_port(&current, req.port);
    if listen == current {
        return Json(json!({ "changed": false, "listen": listen })).into_response();
    }
    if let Err(e) = settings::check_web_port(&ctx.config, req.port) {
        return err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}"));
    }
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(l) => l,
        Err(e) => return err(StatusCode::CONFLICT, format!("port {} can't be used: {e}", req.port)),
    };
    let backup = match settings::set_web_listen(&ctx.config, &listen) {
        Ok(b) => b,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, format!("not changed: {e:#}")),
    };
    if ctx.requests.send(MuxRequest::MoveWeb { listener, listen: listen.clone() }).is_err() {
        return err(StatusCode::SERVICE_UNAVAILABLE, "the mux is shutting down");
    }
    info!("status page moving from {current} to {listen}");
    ctx.hub.push("mux", crate::hub::Level::Info, format!("status page moved from http://{current}/ to http://{listen}/"));
    Json(json!({ "changed": true, "listen": listen, "backup": backup })).into_response()
}

#[derive(Deserialize)]
struct BrowseReq {
    start: Option<String>,
}

async fn wizard_page(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if !local(&peer) {
        return (StatusCode::FORBIDDEN, "the setup wizard only works on the PC running the mux").into_response();
    }
    page(&ctx, WIZARD_PAGE)
}

/// What the program is for, and ARSFI's request about testing experimental modems.
async fn about_page(State(ctx): St) -> Response {
    page(&ctx, ABOUT_PAGE)
}

/// Scan for modems: the catalog's modem programs found on this PC (docs/08).
async fn config_scan(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<FreePortsReq>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<ModemSettingsReq>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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

/// The frequency plan for testing: its chart and a table for each band.
async fn bandplan_page(State(ctx): St) -> Response {
    let tables = crate::bandplan::tables_html(&crate::bandplan::parse(crate::bandplan::PLAN_TXT));
    page(&ctx, &BANDPLAN_PAGE.replacen("<!--TABLES-->", &tables, 1))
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
async fn modems_page(State(ctx): St) -> Response {
    page(&ctx, MODEMS_PAGE)
}

async fn catalog_get(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    let config = ctx.config.clone();
    match tokio::task::spawn_blocking(move || crate::catalog::state(&config)).await {
        Ok(mut st) => {
            let mine = local(&peer);
            if !mine {
                // Where the files are is told only to this PC.
                st.local_file.clear();
            }
            ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "state": st, "editable": mine }))).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

/// Run a change to the catalog from this PC, and answer with the catalog after it.
async fn catalog_change(
    ctx: Arc<Ctx>,
    peer: SocketAddr,
    headers: HeaderMap,
    f: impl FnOnce(&std::path::Path) -> Result<()> + Send + 'static,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "the modem catalog can be changed only on the PC running the mux");
    }
    let config = ctx.config.clone();
    match tokio::task::spawn_blocking(move || f(&config).map(|_| crate::catalog::state(&config))).await {
        Ok(Ok(st)) => Json(json!({ "state": st, "editable": true })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn catalog_save(
    State(ctx): St,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(m): Json<crate::catalog::CatalogModem>,
) -> Response {
    catalog_change(ctx, peer, headers, move |c| crate::catalog::save_modem(c, m)).await
}

async fn catalog_remove(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    catalog_change(ctx, peer, headers, move |c| crate::catalog::remove_modem(c, &id)).await
}

async fn catalog_reset(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    catalog_change(ctx, peer, headers, move |c| crate::catalog::reset_modem(c, &id)).await
}

/// Check for updates: download the published catalog and validation list (the user asked).
async fn catalog_update(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "updates can be checked only on the PC running the mux");
    }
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
async fn about_file(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>, Path(which): Path<String>) -> Response {
    let Some(name) = crate::about_files::file_name(&which) else {
        return err(StatusCode::NOT_FOUND, format!("no such file: {which}"));
    };
    let config = ctx.config.clone();
    let found = tokio::task::spawn_blocking(move || {
        let exe = std::env::current_exe().ok();
        crate::about_files::read(&crate::about_files::candidates(exe.as_deref(), &config, name))
    })
    .await;
    let local = local(&peer);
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
async fn user_guide(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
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
        Ok(Err(e)) if local(&peer) => e,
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

async fn wizard_find(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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
async fn wizard_info(State(ctx): St, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if !local(&peer) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
    let full = std::path::absolute(&ctx.config).unwrap_or_else(|_| ctx.config.clone());
    Json(json!({ "config": full.display().to_string(), "exists": ctx.config.exists(), "setup": ctx.setup })).into_response()
}

async fn wizard_plan(
    State(ctx): St,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<crate::wizard::WizardReq>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
    let path = ctx.config.clone();
    match tokio::task::spawn_blocking(move || crate::wizard::plan_with(&path, &req, &crate::wizard::port_in_use)).await {
        Ok(Ok(plan)) => Json(plan).into_response(),
        Ok(Err(e)) => err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn wizard_apply(
    State(ctx): St,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<crate::wizard::WizardReq>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
    let path = ctx.config.clone();
    let listen = ctx.listen.lock().map(|l| l.clone()).unwrap_or_default();
    match tokio::task::spawn_blocking(move || crate::wizard::apply_with(&path, &req, &listen, &crate::wizard::port_in_use)).await {
        Ok(Ok(done)) => {
            let (call, file) = (&done.plan.callsign, &done.plan.file);
            match &done.backup {
                Some(b) => info!("setup wizard: {call} written to {file} (old file kept as {b})"),
                None => info!("setup wizard: {call} written to {file} (a new file)"),
            }
            ctx.hub.push("config", crate::hub::Level::Info, format!("setup wizard: {call} saved in {file}; restart the mux to use it"));
            Json(done).into_response()
        }
        Ok(Err(e)) => err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn config_browse(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<BrowseReq>,
) -> Response {
    if !local(&peer) || forged(&headers) {
        return err(StatusCode::FORBIDDEN, "only from this PC");
    }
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
            ("modems", MODEMS_PAGE),
        ] {
            for tag in ["<html", "</html>", "<body>", "</body>", "<script>", "</script>", "<header>", "</header>"] {
                assert_eq!(html.matches(tag).count(), 1, "{name}.html: {tag}");
            }
            assert!(html.matches("<main").count() <= 1 && html.matches("<main").count() == html.matches("</main>").count(), "{name}.html: <main>");
            assert!(html.trim_end().ends_with("</html>"), "{name}.html ends early");
        }
    }

    #[test]
    fn hosts_for_loopback() {
        let v = allowed_hosts("127.0.0.1:8088", 8088);
        assert!(v.contains(&"localhost:8088".to_string()));
        assert!(!v.iter().any(|h| h.starts_with("evil")));
        assert!(allowed_hosts("0.0.0.0:8088", 8088).is_empty());
        assert!(allowed_hosts("192.168.1.5:8088", 8088).contains(&"192.168.1.5:8088".to_string()));
    }
}
