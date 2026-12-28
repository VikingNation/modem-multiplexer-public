//! Who may do what on the web pages (`web.rs` serves them).
//!
//! Everything answers a browser on this PC that opened the pages at a loopback address. A phone
//! paired from this PC (`pairing.rs`) may watch and use the few controls in `may_change`. Everyone
//! else gets only the pairing page (`open_to_all`). Only this PC sees file paths.
//!
//! `guard` runs before every route, known or not:
//! 1. The network the connection came in on, by this PC's own address on it, must be switched on
//!    (`networks.rs`). One that is off gets no page at all, on a connection still open either.
//! 2. The `Host` header must name this server. A web site that points its own name at this PC
//!    (DNS rebinding) sends its own name, so it is refused.
//! 3. It works out who asks (`Viewer`): local means a loopback connection, a loopback `Host` and
//!    no sign of a proxy or tunnel. A phone is known by its token, and only when it comes straight
//!    from a private address (a home network or a VPN such as Tailscale, never the internet).
//! 4. A device that is neither gets the pairing page, whatever page it asked for.
//! 5. Any request but GET or HEAD must be local, or on the short list in `may_change`; it must
//!    carry `X-Mux: 1` and, if it names an `Origin`, this server's: another site's page can do
//!    neither. A route added later is refused to other devices without doing anything.
//!
//! `local_only` and `control_only` are added to the routes too, so a mistake in the list alone
//! opens nothing.

use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::hub::unix_now;
use crate::networks::{Conn, Networks};
use crate::pairing::{self, PhoneInfo, Phones};

/// Who is asking, worked out once per request by `guard`.
#[derive(Debug, Clone, PartialEq)]
pub struct Viewer {
    /// A browser (or program) on this PC, at a loopback address: it may change things.
    pub local: bool,
    /// Another device that was paired from this PC: it may use the station's controls.
    pub phone: Option<PhoneInfo>,
}

impl Viewer {
    pub fn can_control(&self) -> bool {
        self.local || self.phone.is_some()
    }
}

/// Who may make a change from another device.
#[derive(Debug, PartialEq)]
enum Change {
    /// Pairing itself: the one-time code is what counts.
    Anyone,
    PairedPhone,
}

/// The whole list of changes that aren't for this PC only. Nothing here may start a program or
/// touch a program's path, its arguments, the configuration or the list of phones.
fn may_change(method: &Method, path: &str) -> Option<Change> {
    if method != Method::POST {
        return None;
    }
    match path.split('/').collect::<Vec<_>>()[..] {
        ["", "api", "pair"] => Some(Change::Anyone),
        ["", "api", "instances", _, "disconnect"] | ["", "api", "instances", _, "tx", _] => Some(Change::PairedPhone),
        _ => None,
    }
}

/// What a device that isn't paired may read: the pairing page with its style, and whether this is
/// a multiplexer at all.
fn open_to_all(path: &str) -> bool {
    matches!(path, "/pair" | "/mux.css" | "/favicon.ico" | "/api/hello")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Host {
    Ip(IpAddr),
    Name(String),
}

impl Host {
    fn parse(s: &str) -> Option<Host> {
        if let Some(v6) = s.strip_prefix('[') {
            return Some(Host::Ip(v6.strip_suffix(']')?.parse::<Ipv6Addr>().ok()?.to_canonical()));
        }
        if let Ok(ip) = s.parse::<std::net::Ipv4Addr>() {
            return Some(Host::Ip(ip.into()));
        }
        let ok = !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
        ok.then(|| Host::Name(s.to_ascii_lowercase()))
    }

    /// `localhost` counts: browsers and Windows never look it up in DNS.
    fn is_loopback(&self) -> bool {
        match self {
            Host::Ip(ip) => is_loopback(*ip),
            Host::Name(n) => n == "localhost",
        }
    }
}

/// Loopback, also as an IPv4-mapped IPv6 address (`::ffff:127.0.0.1`).
pub fn is_loopback(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

/// "host", "host:port" or "[v6]:port". None if it is malformed.
fn split(s: &str) -> Option<(Host, Option<u16>)> {
    let end = if s.starts_with('[') { s.find(']')? + 1 } else { s.find(':').unwrap_or(s.len()) };
    let (host, rest) = s.split_at(end);
    let port = match rest.strip_prefix(':') {
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => Some(p.parse().ok()?),
        None if rest.is_empty() => None,
        _ => return None,
    };
    Some((Host::parse(host)?, port))
}

/// Which `Host` headers are this server's.
#[derive(Debug, Clone)]
pub struct HostPolicy {
    port: u16,
    /// Listening on every address: any IP address is accepted (a rebinding site has a name).
    any_ip: bool,
    hosts: Vec<(Host, u16)>,
}

impl HostPolicy {
    /// `listen` as in the file, the port really served, the address really bound (if it was),
    /// and `[web] allowed_hosts`. Also returns the entries of that list that make no sense.
    pub fn new(listen: &str, port: u16, bound: Option<IpAddr>, allowed: &[String]) -> (Self, Vec<String>) {
        let mut hosts = Vec::new();
        let listen_host = split(listen).map(|(h, _)| h);
        let any_ip = matches!(&listen_host, Some(Host::Ip(ip)) if ip.is_unspecified());
        hosts.extend(listen_host.into_iter().chain(bound.map(|ip| Host::Ip(ip.to_canonical()))).map(|h| (h, port)));
        let mut bad = Vec::new();
        for a in allowed {
            match split(a.trim()) {
                Some((h, p)) => hosts.push((h, p.unwrap_or(port))),
                None => bad.push(a.clone()),
            }
        }
        (HostPolicy { port, any_ip, hosts }, bad)
    }

    /// `at`: this PC's address the connection came in on, which is always one of ours (the
    /// addresses `networks.rs` opens come and go).
    fn accepts(&self, host: &Host, port: u16, at: Option<IpAddr>) -> bool {
        let own = |h: &Host| h.is_loopback() || matches!(h, Host::Ip(ip) if self.any_ip || at.is_some_and(|a| a.to_canonical() == *ip));
        (port == self.port && own(host))
            || self.hosts.iter().any(|(h, p)| h == host && *p == port)
    }

    /// Who is asking, or None if the request isn't addressed to this server.
    fn viewer(&self, conn: Option<Conn>, uri: &Uri, headers: &HeaderMap) -> Option<Viewer> {
        let mut all = headers.get_all(header::HOST).iter();
        let raw = all.next()?.to_str().ok()?;
        if all.next().is_some() || uri.authority().is_some_and(|a| !a.as_str().eq_ignore_ascii_case(raw)) {
            return None; // two answers to "which host": trust neither
        }
        let (host, port) = split(raw)?;
        let port = port.unwrap_or(80);
        if !self.accepts(&host, port, conn.map(|c| c.local)) {
            return None;
        }
        let local = conn.is_some_and(|c| is_loopback(c.peer.ip()) && is_loopback(c.local)) && host.is_loopback() && port == self.port && !forwarded(headers);
        Some(Viewer { local, phone: None })
    }
}

/// Did a proxy or tunnel pass this request on? Then the loopback connection is the proxy's, not
/// the visitor's. (One that adds no header and rewrites `Host` can't be told apart: the local
/// port must never be tunnelled.)
fn forwarded(headers: &HeaderMap) -> bool {
    headers.keys().any(|k| {
        let k = k.as_str();
        matches!(k, "forwarded" | "via" | "x-real-ip" | "cf-connecting-ip")
            || k.starts_with("x-forwarded-")
            || k.starts_with("tailscale-")
    })
}

/// If the request says which page it comes from, is that page ours?
fn own_origin(headers: &HeaderMap) -> bool {
    let mut all = headers.get_all(header::ORIGIN).iter();
    match (all.next(), headers.get(header::HOST)) {
        (None, _) => true,
        (Some(o), Some(h)) => {
            all.next().is_none() && o.as_bytes().strip_prefix(b"http://").is_some_and(|o| o.eq_ignore_ascii_case(h.as_bytes()))
        }
        _ => false,
    }
}

const NOT_HERE: &str = "only from the PC running the multiplexer, at its own address (http://127.0.0.1 and the port)";

fn refuse(path: &str) -> Response {
    if path.starts_with("/api/") {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": NOT_HERE }))).into_response();
    }
    let html = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
        <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Only on the multiplexer's PC</title>\
        <style>body{font:15px/1.5 system-ui,'Segoe UI',sans-serif;max-width:640px;margin:40px auto;padding:0 20px}</style></head>\
        <body><h1>Only on the multiplexer's PC</h1><p>This page works only on the PC running the multiplexer, opened at \
        http://127.0.0.1 and the port.</p>\
        <p><a href=\"/\">Status page</a></p></body></html>";
    (StatusCode::FORBIDDEN, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], html).into_response()
}

/// The answer to a device that has to be paired first. `?go`: the pairing page goes on to the
/// status page if the device turns out to be paired (a browser leaves the cookie out when another
/// site or app opens the link).
fn pair_first(path: &str) -> Response {
    if path.starts_with("/api/") {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "this device isn't paired: open /pair" }))).into_response();
    }
    (StatusCode::SEE_OTHER, [(header::LOCATION, "/pair?go"), (header::CACHE_CONTROL, "no-store")]).into_response()
}

/// The answer on a connection left over from before a restart.
fn started_again() -> Response {
    let why = "the multiplexer has started again: reload the page";
    (StatusCode::SERVICE_UNAVAILABLE, [(header::CONNECTION, "close"), (header::CACHE_CONTROL, "no-store")], Json(json!({ "error": why }))).into_response()
}

/// The answer on a network that is switched off. It ends the connection too.
fn switched_off() -> Response {
    let why = "the multiplexer's PC doesn't allow devices on this network";
    (StatusCode::FORBIDDEN, [(header::CONNECTION, "close"), (header::CACHE_CONTROL, "no-store")], Json(json!({ "error": why }))).into_response()
}

/// The guard before every route, and the security headers on every answer.
pub async fn guard(policy: Arc<HostPolicy>, phones: Arc<Phones>, networks: Arc<Networks>, mut req: Request, next: Next) -> Response {
    let conn = req.extensions().get::<ConnectInfo<Conn>>().map(|c| c.0);
    let peer = conn.map(|c| c.peer.ip());
    let mut res = match policy.viewer(conn, req.uri(), req.headers()) {
        _ if networks.over() => started_again(),
        _ if !conn.is_some_and(|c| networks.allows(c.local)) => switched_off(),
        None => (StatusCode::FORBIDDEN, "unexpected Host header").into_response(),
        Some(mut v) => {
            let reads = matches!(*req.method(), Method::GET | Method::HEAD);
            let ours = req.headers().get("x-mux").is_some_and(|h| h == "1");
            // Straight from a private address: not over the internet, and not through a proxy.
            let near = peer.is_some_and(pairing::is_private) && !forwarded(req.headers());
            if !v.local && near {
                let cookies = req.headers().get_all(header::COOKIE).iter().filter_map(|c| c.to_str().ok());
                v.phone = cookies.flat_map(pairing::tokens).find_map(|t| phones.find(t, unix_now()));
            }
            let allowed = reads || v.local || match may_change(req.method(), req.uri().path()) {
                Some(Change::Anyone) => near,
                Some(Change::PairedPhone) => v.phone.is_some(),
                None => false,
            };
            if !allowed {
                refuse(req.uri().path())
            } else if reads && !v.can_control() && !open_to_all(req.uri().path()) {
                pair_first(req.uri().path())
            } else if !reads && !own_origin(req.headers()) {
                (StatusCode::FORBIDDEN, Json(json!({ "error": "this request comes from another web site's page" }))).into_response()
            } else if !reads && !ours {
                (StatusCode::FORBIDDEN, Json(json!({ "error": "the X-Mux header is missing" }))).into_response()
            } else {
                req.extensions_mut().insert(v);
                next.run(req).await
            }
        }
    };
    let h = res.headers_mut();
    // No script or style policy: the pages' scripts and styles are inline.
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("frame-ancestors 'none'"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    res
}

/// For routes only this PC may use, whatever the method.
pub async fn local_only(req: Request, next: Next) -> Response {
    if req.extensions().get::<Viewer>().is_some_and(|v| v.local) {
        next.run(req).await
    } else {
        refuse(req.uri().path())
    }
}

/// For the controls a paired phone may use as well.
pub async fn control_only(req: Request, next: Next) -> Response {
    if req.extensions().get::<Viewer>().is_some_and(Viewer::can_control) {
        next.run(req).await
    } else {
        refuse(req.uri().path())
    }
}

/// What a viewer elsewhere is told about a modem's program: a list of what to keep, so a field
/// added later isn't shown until it is put here. Left out: the program's path and arguments, its
/// process id, and the error text (which names the path).
pub fn remote_program(p: &Value) -> Value {
    const KEEP: [&str; 7] = ["station", "modem", "start_with_mux", "state", "since", "exit_code", "file_version"];
    KEEP.iter().filter_map(|k| Some((k.to_string(), p.get(*k)?.clone()))).collect::<serde_json::Map<_, _>>().into()
}

const HIDDEN: &str = "[file path: shown only on the multiplexer's PC]";

/// An event's text for a viewer elsewhere: cut where a file path begins. The rest goes too, since
/// a path may hold spaces and nothing marks its end. `known` holds the configuration's own paths
/// (a relative one doesn't look like a path).
pub fn without_paths(text: &str, known: &[String]) -> String {
    let lower = text.to_ascii_lowercase(); // same length: byte positions match
    let named = known.iter().filter(|k| !k.is_empty()).filter_map(|k| lower.find(&k.to_ascii_lowercase()));
    let b = text.as_bytes();
    let drive = (0..b.len().saturating_sub(2)).find(|&i| {
        b[i].is_ascii_alphabetic() && b[i + 1] == b':' && matches!(b[i + 2], b'\\' | b'/') && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
    });
    let word = text.split_whitespace().find(|w| looks_like_path(w)).map(|w| w.as_ptr() as usize - text.as_ptr() as usize);
    match named.chain(drive).chain(word).min() {
        Some(at) => format!("{}{HIDDEN}", &text[..at]),
        None => text.to_string(),
    }
}

fn looks_like_path(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '/' | '\\' | '%' | '~' | '_')).to_ascii_lowercase();
    let rooted = w.starts_with("~/") || w.strip_prefix('/').is_some_and(|r| r.contains('/'));
    let file = [".toml", ".bak", ".exe", ".ini", ".conf", ".json", ".jsonl", ".tmp", ".bat", ".ps1"].iter().any(|x| w.ends_with(x));
    word.contains('\\') || rooted || file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(listen: &str, bound: &str, allowed: &[&str]) -> HostPolicy {
        let allowed: Vec<String> = allowed.iter().map(|s| s.to_string()).collect();
        HostPolicy::new(listen, 8088, Some(bound.parse().unwrap()), &allowed).0
    }

    /// Some(local) if the Host is accepted.
    fn ask(p: &HostPolicy, peer: &str, host: &str) -> Option<bool> {
        // From this PC to itself, or in at an address that isn't named in the request.
        let local = if is_loopback(peer.parse().unwrap()) { peer } else { "10.9.9.9" };
        ask_at(p, peer, local, host)
    }

    fn conn(peer: &str, local: &str) -> Conn {
        Conn { peer: (peer.parse::<IpAddr>().unwrap(), 50000).into(), local: local.parse().unwrap() }
    }

    fn ask_at(p: &HostPolicy, peer: &str, local: &str, host: &str) -> Option<bool> {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, host.parse().unwrap());
        p.viewer(Some(conn(peer, local)), &"/".parse().unwrap(), &h).map(|v| v.local)
    }

    #[test]
    fn the_address_a_connection_came_in_on_is_ours() {
        let p = policy("127.0.0.1:8088", "127.0.0.1", &[]);
        assert_eq!(ask_at(&p, "192.168.1.9", "192.168.1.5", "192.168.1.5:8088"), Some(false));
        assert_eq!(ask_at(&p, "::ffff:192.168.1.9", "::ffff:192.168.1.5", "192.168.1.5:8088"), Some(false));
        for host in ["192.168.1.6:8088", "192.168.1.5:9999", "192.168.1.5", "100.64.0.5:8088", "evil.example:8088"] {
            assert_eq!(ask_at(&p, "192.168.1.9", "192.168.1.5", host), None, "{host}");
        }
        // Local takes both ends of the connection, not only the Host.
        assert_eq!(ask_at(&p, "192.168.1.5", "192.168.1.5", "127.0.0.1:8088"), Some(false));
        assert_eq!(ask_at(&p, "127.0.0.1", "192.168.1.5", "127.0.0.1:8088"), Some(false));
    }

    #[test]
    fn open_to_devices_that_are_not_paired() {
        for p in ["/pair", "/mux.css", "/favicon.ico", "/api/hello"] {
            assert!(open_to_all(p));
        }
        for p in ["/", "/pair/", "/pair/x", "//pair", "/PAIR", "/api/pair", "/api/status", "/api/events", "/about", "/api/hello/", "/%70air"] {
            assert!(!open_to_all(p), "{p}");
        }
    }

    #[test]
    fn loopback_hosts_are_local_whatever_the_listen_address() {
        for (listen, bound) in [("127.0.0.1:8088", "127.0.0.1"), ("0.0.0.0:8088", "0.0.0.0"), ("[::]:8088", "::"), ("192.168.1.5:8088", "192.168.1.5")] {
            let p = policy(listen, bound, &[]);
            for host in ["127.0.0.1:8088", "localhost:8088", "LOCALHOST:8088", "[::1]:8088", "[::ffff:127.0.0.1]:8088"] {
                for peer in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
                    assert_eq!(ask(&p, peer, host), Some(true), "{listen} {peer} {host}");
                }
                assert_eq!(ask(&p, "192.168.1.9", host), Some(false), "{listen} {host}");
                assert_eq!(ask(&p, "::ffff:192.168.1.9", host), Some(false), "{listen} {host}");
            }
            for host in ["evil.example:8088", "evil.example", "127.0.0.1:9999", "127.0.0.1", "localhost", "127.0.0.1.evil.example:8088", "localhost.:8088"] {
                assert_eq!(ask(&p, "127.0.0.1", host), None, "{listen} {host}");
            }
        }
    }

    #[test]
    fn network_hosts_are_viewers() {
        let any = policy("0.0.0.0:8088", "0.0.0.0", &[]);
        for host in ["192.168.1.5:8088", "[fd00::5]:8088", "[::ffff:192.168.1.5]:8088"] {
            assert_eq!(ask(&any, "192.168.1.9", host), Some(false), "{host}");
            assert_eq!(ask(&any, "127.0.0.1", host), Some(false), "{host}: not a loopback Host");
        }
        let one = policy("192.168.1.5:8088", "192.168.1.5", &[]);
        assert_eq!(ask(&one, "192.168.1.9", "192.168.1.5:8088"), Some(false));
        assert_eq!(ask(&one, "192.168.1.9", "192.168.1.6:8088"), None);
        assert_eq!(ask(&policy("127.0.0.1:8088", "127.0.0.1", &[]), "127.0.0.1", "192.168.1.5:8088"), None);
        // A name to listen on is accepted, and so is the address it stands for.
        let named = policy("shack-pc:8088", "192.168.1.5", &[]);
        assert_eq!(ask(&named, "192.168.1.9", "Shack-PC:8088"), Some(false));
        assert_eq!(ask(&named, "192.168.1.9", "192.168.1.5:8088"), Some(false));
    }

    #[test]
    fn allowed_hosts_are_accepted_but_never_local() {
        let p = policy("0.0.0.0:8088", "0.0.0.0", &["shack-pc", "mux.example:443", "fd00::5", "*", ""]);
        assert_eq!(ask(&p, "127.0.0.1", "shack-pc:8088"), Some(false));
        assert_eq!(ask(&p, "127.0.0.1", "mux.example:443"), Some(false));
        assert_eq!(ask(&p, "127.0.0.1", "mux.example:8088"), None);
        let (_, bad) = HostPolicy::new("127.0.0.1:8088", 8088, None, &["ok".into(), "*".into(), "http://x".into(), "fd00::5".into(), "".into()]);
        assert_eq!(bad, ["*", "http://x", "fd00::5", ""]);
        // Even a loopback name for another port is not local.
        let p = policy("127.0.0.1:8088", "127.0.0.1", &["localhost:9999"]);
        assert_eq!(ask(&p, "127.0.0.1", "localhost:9999"), Some(false));
    }

    #[test]
    fn changes_open_to_other_devices() {
        let post = |p| may_change(&Method::POST, p);
        assert_eq!(post("/api/pair"), Some(Change::Anyone));
        assert_eq!(post("/api/instances/N0CALL/disconnect"), Some(Change::PairedPhone));
        assert_eq!(post("/api/instances/N0CALL/tx/VARA%2Fx"), Some(Change::PairedPhone));
        for p in ["/api/pair/", "/api/instances/N0CALL/modems/VARA/start", "/api/instances/N0CALL/tx", "/api/instances/a/b/disconnect", "//api/pair",
            "/api/restart", "/api/shutdown", "/api/config", "/api/phones/code", "/api/phones/x/remove", "/"] {
            assert_eq!(post(p), None, "{p}");
        }
        assert_eq!(may_change(&Method::GET, "/api/pair"), None);
    }

    #[test]
    fn origins() {
        let own = |host: &str, origins: &[&str]| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, host.parse().unwrap());
            for o in origins {
                h.append(header::ORIGIN, o.parse().unwrap());
            }
            own_origin(&h)
        };
        assert!(own("127.0.0.1:8088", &[]) && own("127.0.0.1:8088", &["http://127.0.0.1:8088"]) && own("Shack-PC", &["http://shack-pc"]));
        for o in ["http://evil.example", "null", "https://127.0.0.1:8088", "http://127.0.0.1:8089", "http://127.0.0.1", ""] {
            assert!(!own("127.0.0.1:8088", &[o]), "{o}");
        }
        assert!(!own("127.0.0.1:8088", &["http://127.0.0.1:8088", "http://127.0.0.1:8088"]));
    }

    #[test]
    fn port_80_may_be_left_out() {
        let (p, _) = HostPolicy::new("127.0.0.1:80", 80, None, &[]);
        assert_eq!(ask(&p, "127.0.0.1", "127.0.0.1"), Some(true));
        assert_eq!(ask(&p, "127.0.0.1", "localhost:80"), Some(true));
    }

    #[test]
    fn missing_or_malformed_host_refused() {
        let p = policy("0.0.0.0:8088", "0.0.0.0", &[]);
        for host in ["", ":8088", "127.0.0.1:", "127.0.0.1:80a88", "127.0.0.1:+8088", "127.0.0.1:99999", "::1:8088", "[::1", "[::1]8088", "[127.0.0.1]:8088",
            "[fe80::1%1]:8088", "127.1:8088", "0x7f000001:8088", "a@127.0.0.1:8088", "127.0.0.1:8088, x", "127.0.0.1 :8088"] {
            assert_eq!(ask(&p, "127.0.0.1", host), None, "{host:?}");
        }
        let v = |uri: &str, h: &HeaderMap| p.viewer(Some(conn("127.0.0.1", "127.0.0.1")), &uri.parse().unwrap(), h);
        let mut h = HeaderMap::new();
        assert_eq!(v("/", &h), None);
        h.append(header::HOST, HeaderValue::from_static("127.0.0.1:8088"));
        assert_eq!(v("/", &h), Some(Viewer { local: true, phone: None }));
        assert_eq!(v("http://evil.example/", &h), None);
        h.append(header::HOST, HeaderValue::from_static("127.0.0.1:8088"));
        assert_eq!(v("/", &h), None, "two Host headers");
        h.remove(header::HOST);
        h.insert(header::HOST, HeaderValue::from_bytes(b"\xff").unwrap());
        assert_eq!(v("/", &h), None);
    }

    #[test]
    fn no_peer_is_not_local() {
        let p = policy("127.0.0.1:8088", "127.0.0.1", &[]);
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8088"));
        assert_eq!(p.viewer(None, &"/".parse().unwrap(), &h), Some(Viewer { local: false, phone: None }));
    }

    #[test]
    fn paths_cut_from_events() {
        let known = vec!["mux.toml".to_string(), "My Modems/VARA".to_string()];
        for (text, want) in [
            (r"started VARA: C:\Program Files\VARA\VARA.exe (process 5)", "started VARA: "),
            ("started VARA: my modems/VARA (process 5)", "started VARA: "),
            ("cannot start VARA (D:/x y/VARA.exe): not found", "cannot start VARA ("),
            ("restarted from mux.toml", "restarted from "),
            ("configuration saved; old file kept as mux.20261221-010203.toml.bak; restart", "configuration saved; old file kept as "),
            (r"taken out of \\nas\share\d2g.conf; pick", "taken out of "),
            (r"see ..\VARA\x", "see "),
            ("log /home/op/x", "log "),
        ] {
            assert_eq!(without_paths(text, &known), format!("{want}{HIDDEN}"), "{text}");
        }
        for text in ["N0CALL/P → N1CALL/QRP 500 Hz", "status page moved from http://127.0.0.1:8088/ to http://127.0.0.1:9090/", "VARA exited (code 1) after 5 s; not restarted", "PTT on, 10 W / 20 m", "é → ü", ""] {
            assert_eq!(without_paths(text, &known), text);
        }
    }

    #[test]
    fn remote_program_keeps_only_its_list() {
        let v = remote_program(&json!({"station": "S", "modem": "V", "program": "C:\\x", "args": "-a", "pid": 5, "error": "C:\\x", "state": "failed", "new_field": 1}));
        assert_eq!(v, json!({"station": "S", "modem": "V", "state": "failed"}));
    }
}
