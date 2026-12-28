//! Shows the Modem Multiplexer's own web pages in a window.
//!
//! One window. It starts on the app's connect screen (`ui/`), which calls `start_info` and
//! `connect`; once a multiplexer answers, the window goes to its status page. The multiplexer's
//! pages get no access to the app: `capabilities/` allows the two commands only to the app's
//! own screen.
//!
//! Closing the window also shuts down a multiplexer on this PC, with its modem programs
//! (`closing`).

mod address;

use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use address::{normalise, shown, target, Target, DEFAULT_ADDRESS};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, Url, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

const WINDOW: &str = "main";

struct App {
    /// The multiplexer in use, or the last one used.
    mux: Mutex<Url>,
    /// What the connect screen does when it opens next.
    next: Mutex<Next>,
    /// The window has shown `mux` since the app started.
    connected: AtomicBool,
    /// The window is being closed.
    closing: AtomicBool,
}

#[derive(Clone)]
enum Next {
    /// Connect at once (the app has just started).
    Connect,
    /// Wait for the user, after saying why we are here (if there is a reason).
    Ask(Option<String>),
}

#[derive(Serialize)]
struct StartInfo {
    address: String,
    connect_now: bool,
    message: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Settings {
    address: String,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// For the connect screen: the address to show and whether to try it straight away.
#[tauri::command]
fn start_info(app: State<'_, App>) -> StartInfo {
    let next = std::mem::replace(&mut *lock(&app.next), Next::Ask(None));
    let (connect_now, message) = match next {
        Next::Connect => (true, None),
        Next::Ask(why) => (false, why),
    };
    StartInfo { address: shown(&lock(&app.mux)), connect_now, message }
}

/// Check that a multiplexer answers at the address, remember it, and open its status page.
#[tauri::command]
async fn connect(handle: AppHandle, address: String) -> Result<(), String> {
    let url = normalise(&address)?;
    let checked = url.clone();
    tauri::async_runtime::spawn_blocking(move || find_mux(&checked))
        .await
        .map_err(|e| e.to_string())??;
    use_mux(&handle, &url);
    let window = handle.get_webview_window(WINDOW).ok_or("the window is closed")?;
    window.navigate(url).map_err(|e| e.to_string())
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(3)))
        .timeout_global(Some(Duration::from_secs(5)))
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into()
}

/// Is a multiplexer answering there? `/api/hello` says so to any device; the pages themselves send
/// one that isn't paired to the pairing page. Blocks for a few seconds at most.
fn find_mux(url: &Url) -> Result<(), String> {
    let at = shown(url);
    let mut res = agent().get(format!("{at}/api/hello")).call().map_err(|e| {
        format!("No answer from {at}. Is the Modem Multiplexer running? Start it, then press the button to try again. ({e})")
    })?;
    if res.status() == 403 {
        return Err(format!("The multiplexer at {at} refused this address (403). Its network may be switched off on the Configuration page, or the multiplexer doesn't know the name: use an address shown on its Phones/Tablets page."));
    }
    let mut body = Vec::new();
    let _ = res.body_mut().as_reader().take(64 << 10).read_to_end(&mut body);
    if is_hello(&body) {
        Ok(())
    } else {
        Err(format!("Something answers at {at}, but it is not the Modem Multiplexer (0.1.0-beta4 or later). Check the port number."))
    }
}

/// The multiplexer's answer to `/api/hello`.
fn is_hello(body: &[u8]) -> bool {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    v["product"] == "modem-multiplexer" && v["api"].is_u64()
}

/// Use this multiplexer from now on, also after a restart of the app.
fn use_mux(handle: &AppHandle, url: &Url) {
    *lock(&handle.state::<App>().mux) = url.clone();
    handle.state::<App>().connected.store(true, Ordering::SeqCst);
    let save = || -> Result<(), Box<dyn std::error::Error>> {
        let file = settings_file(handle)?;
        std::fs::create_dir_all(file.parent().ok_or("no folder")?)?;
        std::fs::write(file, serde_json::to_string_pretty(&Settings { address: shown(url) })?)?;
        Ok(())
    };
    if let Err(e) = save() {
        eprintln!("the address was not saved: {e}");
    }
}

fn settings_file(handle: &AppHandle) -> tauri::Result<PathBuf> {
    Ok(handle.path().app_config_dir()?.join("settings.json"))
}

/// The remembered address, or the default (nothing saved yet, or an unreadable file).
fn saved_address(handle: &AppHandle) -> Url {
    settings_file(handle)
        .ok()
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
        .and_then(|s| normalise(&s.address).ok())
        .unwrap_or_else(|| normalise(DEFAULT_ADDRESS).expect("the default address is valid"))
}

fn show_connect_screen(handle: &AppHandle, why: Option<String>) {
    let page = if cfg!(any(windows, target_os = "android")) { "http://tauri.localhost/" } else { "tauri://localhost" };
    *lock(&handle.state::<App>().next) = Next::Ask(why);
    if let Some(w) = handle.get_webview_window(WINDOW) {
        let _ = w.navigate(Url::parse(page).expect("a valid address"));
    }
}

/// Every navigation of the window comes here first; `false` stops it.
fn may_navigate(handle: &AppHandle, url: &Url) -> bool {
    let mux = lock(&handle.state::<App>().mux).clone();
    let kind = target(url, &mux);
    match kind {
        Target::App => true,
        Target::Mux | Target::MuxMoved => {
            let mut base = url.clone();
            base.set_path("/");
            base.set_query(None);
            base.set_fragment(None);
            // The browser engine would show its own error page if the multiplexer is gone.
            match find_mux(&base) {
                Ok(()) => {
                    if kind == Target::MuxMoved {
                        use_mux(handle, &base);
                    }
                    true
                }
                Err(why) => {
                    // Not from inside this call: the window is busy with this navigation.
                    let handle = handle.clone();
                    std::thread::spawn(move || show_connect_screen(&handle, Some(why)));
                    false
                }
            }
        }
        Target::External => {
            open_outside(handle, url);
            false
        }
        Target::Blocked => false,
    }
}

fn open_outside(handle: &AppHandle, url: &Url) {
    if let Err(e) = handle.opener().open_url(url.as_str(), None::<&str>) {
        eprintln!("{url} was not opened: {e}");
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        // The plugin is used from Rust only: no script of its own in the pages.
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .invoke_handler(tauri::generate_handler![start_info, connect])
        .setup(|app| {
            let handle = app.handle().clone();
            // The launcher gives the address of the multiplexer it has just started.
            let given = std::env::args().nth(1).and_then(|a| normalise(&a).ok());
            app.manage(App { mux: Mutex::new(given.unwrap_or_else(|| saved_address(&handle))), next: Mutex::new(Next::Connect), connected: AtomicBool::new(false), closing: AtomicBool::new(false) });
            let nav = handle.clone();
            let window = WebviewWindowBuilder::new(&handle, WINDOW, WebviewUrl::default())
                .on_navigation(move |url| may_navigate(&nav, url));
            #[cfg(desktop)]
            let window = desktop::window(window, &handle)?;
            window.build()?;
            Ok(())
        });
    #[cfg(desktop)]
    let builder = builder
        .on_menu_event(|handle, event| desktop::menu_event(handle, event.id().as_ref()))
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                closing::close(window.app_handle());
            }
        });
    builder.run(tauri::generate_context!()).expect("the app could not start");
}

/// The window's title, size and menu, and links that ask for a new tab. Phones have none of these.
#[cfg(desktop)]
mod desktop {
    use super::*;
    use tauri::menu::{MenuBuilder, SubmenuBuilder};
    use tauri::webview::NewWindowResponse;
    use tauri::Wry;

    pub fn window<'a>(
        w: WebviewWindowBuilder<'a, Wry, AppHandle>,
        handle: &AppHandle,
    ) -> tauri::Result<WebviewWindowBuilder<'a, Wry, AppHandle>> {
        let view = SubmenuBuilder::new(handle, "Multiplexer")
            .text("status", "Status page")
            .text("reload", "Reload")
            .text("browser", "Open in web browser")
            .separator()
            .text("address", "Change address…")
            .separator()
            .text("quit", "Exit")
            .build()?;
        let menu = MenuBuilder::new(handle).item(&view).build()?;
        let new_tab = handle.clone();
        Ok(w.title("Modem Multiplexer")
            .inner_size(1200.0, 850.0)
            .min_inner_size(360.0, 400.0)
            .menu(menu)
            // Links that ask for a new tab (other sites, the user guide PDF): the default browser.
            .on_new_window(move |url, _| {
                if matches!(target(&url, &lock(&new_tab.state::<App>().mux)), Target::Mux | Target::MuxMoved | Target::External) {
                    open_outside(&new_tab, &url);
                }
                NewWindowResponse::Deny
            }))
    }

    pub fn menu_event(handle: &AppHandle, id: &str) {
        let Some(window) = handle.get_webview_window(WINDOW) else { return };
        let mux = lock(&handle.state::<App>().mux).clone();
        match id {
            "status" => drop(window.navigate(mux)),
            "reload" => drop(window.reload()),
            "browser" => open_outside(handle, &mux),
            "address" => show_connect_screen(handle, None),
            "quit" => closing::close(handle),
            _ => {}
        }
    }
}

/// Closing the window: the multiplexer on this PC and its modem programs close too, as with
/// Shut down on the status page. One on another PC keeps running.
#[cfg(desktop)]
mod closing {
    use super::*;
    use serde_json::Value;

    pub fn close(handle: &AppHandle) {
        if handle.state::<App>().closing.swap(true, Ordering::SeqCst) {
            return; // a second click while the first is dealt with
        }
        // Not in the window's own thread: it would freeze while the multiplexer is asked.
        let handle = handle.clone();
        std::thread::spawn(move || {
            if shut_down(&handle) {
                handle.exit(0);
            } else {
                handle.state::<App>().closing.store(false, Ordering::SeqCst);
            }
        });
    }

    /// `false`: the user wants to keep the window open.
    fn shut_down(handle: &AppHandle) -> bool {
        let app = handle.state::<App>();
        if !app.connected.load(Ordering::SeqCst) {
            return true;
        }
        let at = shown(&lock(&app.mux));
        // No answer: it has stopped already.
        let Ok(mut res) = agent().get(format!("{at}/api/status")).call() else { return true };
        let mut body = Vec::new();
        let _ = res.body_mut().as_reader().take(4 << 20).read_to_end(&mut body);
        let Some(busy) = ours(&serde_json::from_slice(&body).unwrap_or_default()) else { return true };
        if !busy.is_empty() {
            let text = format!("In a session: {}.\n\nClosing this window shuts down the multiplexer and its modem programs, which ends the session. Close anyway?", busy.join(", "));
            if !message(handle, &text, true) {
                return false;
            }
        }
        let sent = agent()
            .post(format!("{at}/api/shutdown"))
            .header("X-Mux", "1")
            .header("Content-Type", "application/json")
            .send(r#"{"close_modems":true}"#);
        let problem = match sent {
            Ok(r) if r.status().is_success() => return true,
            Ok(r) => format!("it answered {}", r.status()),
            Err(e) => e.to_string(),
        };
        message(handle, &format!("The multiplexer could not be shut down ({problem}). It and its modem programs may still be running."), false);
        true
    }

    /// From `/api/status`: `None` if the multiplexer isn't on this PC (or isn't one), else the
    /// callsigns in a session.
    pub(super) fn ours(status: &Value) -> Option<Vec<String>> {
        if status["local"] != true {
            return None;
        }
        let all = status["instances"].as_array().map(Vec::as_slice).unwrap_or_default();
        Some(all.iter().filter(|i| i["state"] != "Idle").filter_map(|i| i["name"].as_str().map(String::from)).collect())
    }

    /// A Windows message box over the window. With `ask`: Yes or No, No being the default.
    #[cfg(windows)]
    fn message(handle: &AppHandle, text: &str, ask: bool) -> bool {
        #[link(name = "user32")]
        extern "system" {
            fn MessageBoxW(owner: isize, text: *const u16, title: *const u16, kind: u32) -> i32;
        }
        const YES_NO: u32 = 0x4;
        const WARNING: u32 = 0x30;
        const SECOND_IS_DEFAULT: u32 = 0x100;
        const YES: i32 = 6;
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
        let (text, title) = (wide(text), wide("Modem Multiplexer"));
        let owner = handle.get_webview_window(WINDOW).and_then(|w| w.hwnd().ok()).map_or(0, |h| h.0 as isize);
        let kind = WARNING | if ask { YES_NO | SECOND_IS_DEFAULT } else { 0 };
        // SAFETY: both texts end in 0 and outlive the call; the owner is our window, or none.
        unsafe { MessageBoxW(owner, text.as_ptr(), title.as_ptr(), kind) == YES }
    }

    #[cfg(not(windows))]
    fn message(_handle: &AppHandle, text: &str, _ask: bool) -> bool {
        eprintln!("{text}");
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn closing_shuts_down_only_a_multiplexer_on_this_pc() {
        let ours = |s: &str| super::closing::ours(&serde_json::from_str(s).unwrap());
        for other in ["{}", r#"{"local":false,"instances":[{"name":"N0CALL","state":"Connected"}]}"#, r#"{"error":"pair first"}"#] {
            assert_eq!(ours(other), None, "{other}");
        }
        assert_eq!(ours(r#"{"local":true,"instances":[]}"#), Some(vec![]));
        let two = r#"{"local":true,"instances":[{"name":"N0CALL","state":"Idle"},{"name":"N1CALL","state":"Connected"}]}"#;
        assert_eq!(ours(two), Some(vec!["N1CALL".to_string()]));
    }

    #[test]
    fn only_a_multiplexer_says_hello() {
        assert!(super::is_hello(br#"{"api":1,"product":"modem-multiplexer"}"#));
        for other in [&b""[..], b"<html>", b"{}", br#"{"product":"something-else","api":1}"#, br#"{"product":"modem-multiplexer"}"#] {
            assert!(!super::is_hello(other));
        }
    }
}
