//! The multiplexer's address, and where each link in the window goes. No I/O.

use tauri::Url;

pub const DEFAULT_ADDRESS: &str = "http://127.0.0.1:8088";
const DEFAULT_PORT: u16 = 8088;

/// What the user typed, as `http://host:port`. `http://` and the port may be left out.
pub fn normalise(typed: &str) -> Result<Url, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Type the multiplexer's address, for example 127.0.0.1:8088.".into());
    }
    let full = if typed.contains("://") { typed.to_string() } else { format!("http://{typed}") };
    let bad = || format!("\"{typed}\" is not an address. Example: 127.0.0.1:8088");
    let url = Url::parse(&full).map_err(|_| bad())?;
    if url.scheme() != "http" {
        return Err("The address must start with http:// (the multiplexer has no https).".into());
    }
    let host = url.host_str().filter(|h| !h.is_empty()).ok_or_else(bad)?;
    // Only host and port are kept: no path, name or password.
    Url::parse(&format!("http://{host}:{}/", url.port().unwrap_or(DEFAULT_PORT))).map_err(|_| bad())
}

/// Without the final "/", as people write it.
pub fn shown(url: &Url) -> String {
    url.as_str().trim_end_matches('/').to_string()
}

#[derive(Debug, PartialEq)]
pub enum Target {
    /// The app's own connect screen.
    App,
    /// A page of the multiplexer.
    Mux,
    /// The configuration page moved the multiplexer to another port of the same host.
    MuxMoved,
    /// Another site or a mail address: the default browser or mail program opens it.
    External,
    /// Anything else (file:, javascript:, other programs' schemes).
    Blocked,
}

pub fn target(url: &Url, mux: &Url) -> Target {
    if is_app(url) {
        Target::App
    } else if url.origin() == mux.origin() {
        Target::Mux
    } else if url.scheme() == "http" && url.host() == mux.host() && url.path() == "/config" {
        Target::MuxMoved
    } else if matches!(url.scheme(), "http" | "https" | "mailto") {
        Target::External
    } else {
        Target::Blocked
    }
}

/// Built-in pages are `tauri://localhost`, or `http://tauri.localhost` on Windows and Android.
fn is_app(url: &Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        "http" => url.host_str() == Some("tauri.localhost"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_addresses() {
        for (typed, want) in [
            ("127.0.0.1", "http://127.0.0.1:8088"),
            (" http://127.0.0.1:8088/ ", "http://127.0.0.1:8088"),
            ("shack-pc:9000", "http://shack-pc:9000"),
            ("http://me:secret@192.168.1.20:8088/config?x#y", "http://192.168.1.20:8088"),
            ("[::1]:8088", "http://[::1]:8088"),
        ] {
            assert_eq!(shown(&normalise(typed).unwrap()), want, "{typed}");
        }
        for typed in ["", "  ", "https://127.0.0.1:8088", "file:///c:/x", "http://", "a b", "host:99999"] {
            assert!(normalise(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn where_links_go() {
        let mux = normalise("127.0.0.1:8088").unwrap();
        for (url, want) in [
            ("http://tauri.localhost/", Target::App),
            ("tauri://localhost", Target::App),
            ("http://127.0.0.1:8088/bandplan", Target::Mux),
            ("http://127.0.0.1:9090/config", Target::MuxMoved),
            ("http://127.0.0.1:9090/", Target::External),
            ("https://127.0.0.1:8088/", Target::External),
            ("http://127.0.0.1.example.com:8088/config", Target::External),
            ("https://github.com/KK4ODA/aether-hf", Target::External),
            ("mailto:someone@example.com", Target::External),
            ("file:///C:/Windows/notepad.exe", Target::Blocked),
            ("ms-settings:privacy", Target::Blocked),
            ("about:blank", Target::Blocked),
        ] {
            assert_eq!(target(&Url::parse(url).unwrap(), &mux), want, "{url}");
        }
    }
}
