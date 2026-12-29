//! Phase 5 (docs/05 section 6): starting the modem programs.
//!
//! Only programs saved in the configuration file the mux loaded can be started, never a path
//! sent with a web request. At start-up the mux starts each enabled modem with
//! `start_with_mux = true` whose command port doesn't answer; the status page has a Start
//! button for any modem with a `program`. A modem that exits is **not** restarted (on the
//! bench, restarting VARA can hang Windows Audio: A6), and stopping the mux leaves the modems
//! running.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tracing::{info, warn};

use crate::config::{ModemType, Station};
use crate::hub::{unix_now, Hub, Level};

/// How long to wait for the modem's command port after starting it before warning.
const PORT_WARN_SECS: f64 = 60.0;
/// How often the keeper looks at the ARDOP modems it starts again (`Launcher::keep`).
const KEEP_EVERY: Duration = Duration::from_secs(3);
/// The keeper gives up on a modem started this many times within `KEEP_WINDOW`.
const KEEP_MAX_STARTS: usize = 5;
const KEEP_WINDOW: f64 = 120.0;
/// How long a probe of the command port may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug)]
enum ProgState {
    NotStarted,
    /// Checking the port and starting the program.
    Starting,
    Running { child: Child, pid: u32, since: f64 },
    /// `started` is the run's start time, so its watcher reports it whoever noticed the exit.
    Exited { code: Option<i32>, at: f64, started: f64 },
    Failed { error: String, at: f64 },
}

/// A modem with a `program` in the configuration.
#[derive(Debug)]
pub struct Program {
    pub station: String,
    pub modem: String,
    pub path: String,
    pub args: String,
    pub start_with_mux: bool,
    clear_sound_devices: bool,
    host: String,
    cmd_port: u16,
    kind: ModemType,
    state: Mutex<ProgState>,
    /// The version the program file carries (see `program_version`), read in the background.
    file_version: Mutex<Option<String>>,
}

/// What the status page shows for a program.
#[derive(Debug, Clone, Serialize)]
pub struct ProgramStatus {
    pub station: String,
    pub modem: String,
    pub program: String,
    pub args: String,
    pub start_with_mux: bool,
    /// "not-started", "starting", "running", "exited" or "failed".
    pub state: &'static str,
    pub pid: Option<u32>,
    /// Unix time the state began (start or exit).
    pub since: Option<f64>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    /// The program's own version, from the file (Mercury: `mercury.exe -V`). Mercury's
    /// answer to `VERSION` is always "VARA version 4.9.0 registered", so this is its real one.
    pub file_version: Option<String>,
}

pub struct Launcher {
    programs: Vec<Arc<Program>>,
    hub: Arc<Hub>,
}

/// Why a start was refused or failed.
#[derive(Debug)]
pub enum StartError {
    NotFound,
    Refused(String),
    Failed(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::NotFound => write!(f, "no program is configured for this modem"),
            StartError::Refused(s) | StartError::Failed(s) => f.write_str(s),
        }
    }
}

impl Program {
    fn lock(&self) -> std::sync::MutexGuard<'_, ProgState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn status(&self) -> ProgramStatus {
        let mut g = self.lock();
        reap(&mut g);
        let (state, pid, since, exit_code, error) = match &*g {
            ProgState::NotStarted => ("not-started", None, None, None, None),
            ProgState::Starting => ("starting", None, None, None, None),
            ProgState::Running { pid, since, .. } => ("running", Some(*pid), Some(*since), None, None),
            ProgState::Exited { code, at, .. } => ("exited", None, Some(*at), *code, None),
            ProgState::Failed { error, at } => ("failed", None, Some(*at), None, Some(error.clone())),
        };
        ProgramStatus {
            station: self.station.clone(),
            modem: self.modem.clone(),
            program: self.path.clone(),
            args: self.args.clone(),
            start_with_mux: self.start_with_mux,
            state,
            pid,
            since,
            exit_code,
            error,
            file_version: self.file_version.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        }
    }
}

/// A program the mux started that has exited becomes `Exited`.
fn reap(g: &mut ProgState) {
    if let ProgState::Running { child, since, .. } = g {
        if let Ok(Some(st)) = child.try_wait() {
            *g = ProgState::Exited { code: st.code(), at: unix_now(), started: *since };
        }
    }
}

/// The version a modem's program file carries. Mercury: `mercury-ui.exe` has none, so ask
/// `mercury.exe -V` beside it ("Rhizomatica Mercury Version 1.9.24 (git 1b13fab1)"; it prints
/// and exits without reading its settings). Others: the file's Windows version information
/// ("VARA HF Modem 4.09.0003").
pub fn program_version(path: &str, kind: ModemType) -> Option<String> {
    let p = Path::new(path);
    if !p.is_file() {
        return None;
    }
    let engine = p.with_file_name(if cfg!(windows) { "mercury.exe" } else { "mercury" });
    let is_mercury = kind == ModemType::Mercury
        || p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("mercury"));
    if is_mercury && engine.is_file() {
        if let Some(v) = run_for_version(&engine, &["-V"]) {
            return Some(v);
        }
    }
    file_version_info(p)
}

/// Run `exe args` (at most 5 s, no window, in a scratch folder) and return the first output
/// line that mentions a version.
fn run_for_version(exe: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.args(args).current_dir(std::env::temp_dir()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(child.stdout.as_mut()?, &mut out).ok()?;
    out.lines().map(str::trim).find(|l| l.to_ascii_lowercase().contains("version")).map(str::to_string)
}

/// The file's Windows version information: product name and version ("VARA HF Modem
/// 4.09.0003"), or None if it has none.
fn file_version_info(p: &Path) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const PS: &str = "$v = (Get-Item -LiteralPath $env:MUX_VERSION_FILE).VersionInfo; \
            $n = \"$($v.ProductName)\".Trim(); $ver = \"$($v.ProductVersion)\".Trim(); \
            if (-not $ver) { $ver = \"$($v.FileVersion)\".Trim() }; \
            if (-not $n) { $n = \"$($v.FileDescription)\".Trim() }; \
            [Console]::Out.Write((\"$n $ver\").Trim())";
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", PS])
            .env("MUX_VERSION_FILE", p)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then_some(s)
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        None
    }
}

/// The running processes whose program is one of `want` (label, path): (label, path, pid).
#[cfg(windows)]
fn running(want: &[(String, String)]) -> Vec<(String, String, u32)> {
    use std::os::windows::process::CommandExt;
    const PS: &str = r#"
$want = $env:MUX_PATHS -split '\|'
Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and ($want -contains $_.ExecutablePath) } |
  ForEach-Object { "$($_.ProcessId)`t$($_.ExecutablePath)" }
"#;
    let paths: Vec<&str> = want.iter().map(|(_, p)| p.as_str()).collect();
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", PS])
        .env("MUX_PATHS", paths.join("|"))
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output();
    let Ok(out) = out else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (pid, path) = l.trim().split_once('\t')?;
            let (label, _) = want.iter().find(|(_, p)| p.eq_ignore_ascii_case(path))?;
            Some((label.clone(), path.to_string(), pid.parse().ok()?))
        })
        .collect()
}

/// Which of these programs are running now (their paths, as found). With `arg`, only those
/// whose command line has it (a Data2G started with this callsign's `--config` file).
pub fn running_programs(paths: &[PathBuf], arg: Option<&str>) -> Vec<String> {
    let arg = arg.map(|a| a.to_lowercase());
    running_command_lines(paths)
        .into_iter()
        .filter(|(_, cmdline)| arg.as_ref().is_none_or(|a| cmdline.to_lowercase().contains(a.as_str())))
        .map(|(path, _)| path)
        .collect()
}

/// The running processes of these programs: (path, command line).
#[cfg(windows)]
fn running_command_lines(paths: &[PathBuf]) -> Vec<(String, String)> {
    use std::os::windows::process::CommandExt;
    const PS: &str = r#"
$want = $env:MUX_PATHS -split '\|'
Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and ($want -contains $_.ExecutablePath) } |
  ForEach-Object { "$($_.ExecutablePath)`t$($_.CommandLine)" }
"#;
    let list: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    let Ok(out) = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", PS])
        .env("MUX_PATHS", list.join("|"))
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (path, cmdline) = l.trim().split_once('\t').unwrap_or((l.trim(), ""));
            (!path.is_empty()).then(|| (path.to_string(), cmdline.to_string()))
        })
        .collect()
}

#[cfg(not(windows))]
fn running_command_lines(_paths: &[PathBuf]) -> Vec<(String, String)> {
    Vec::new()
}

/// Does this command line give one of these ports as an argument of its own?
fn names_port(cmdline: &str, ports: &[u16]) -> bool {
    cmdline.split_whitespace().any(|w| w.trim_matches('"').parse().is_ok_and(|n: u16| ports.contains(&n)))
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    Command::new("tasklist.exe")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .creation_flags(0x0800_0000)
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
}

/// Ask each process to close as its window's close button does: WM_CLOSE to each of its
/// visible, titled top-level windows. Returns the ids that had such a window. Neither
/// `taskkill` without `/F` nor .NET's `CloseMainWindow` is enough: both may pick an untitled
/// helper window of the program, which ignores the request.
#[cfg(windows)]
fn close_main_windows(pids: &[u32]) -> Vec<u32> {
    type Hwnd = isize;
    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(Hwnd, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: Hwnd) -> i32;
        fn GetWindow(hwnd: Hwnd, cmd: u32) -> Hwnd;
        fn GetWindowTextLengthW(hwnd: Hwnd) -> i32;
        fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> i32;
    }
    const GW_OWNER: u32 = 4;
    const WM_CLOSE: u32 = 0x0010;
    struct Walk<'a> {
        pids: &'a [u32],
        asked: Vec<u32>,
    }
    extern "system" fn each(hwnd: Hwnd, lparam: isize) -> i32 {
        // SAFETY: lparam is the &mut Walk passed to EnumWindows below, alive for the call.
        let walk = unsafe { &mut *(lparam as *mut Walk) };
        let mut pid = 0u32;
        // SAFETY: plain Win32 calls on a window handle EnumWindows gave us.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if walk.pids.contains(&pid)
                && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER) == 0
                && GetWindowTextLengthW(hwnd) > 0
                && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0
                && !walk.asked.contains(&pid)
            {
                walk.asked.push(pid);
            }
        }
        1 // go on
    }
    let mut walk = Walk { pids, asked: Vec::new() };
    // SAFETY: `each` only uses lparam as the Walk above, which outlives the call.
    unsafe { EnumWindows(each, &mut walk as *mut Walk as isize) };
    walk.asked
}

#[cfg(windows)]
fn taskkill(pid: u32, force: bool) -> bool {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new("taskkill.exe");
    if force {
        c.arg("/F");
    }
    c.args(["/T", "/PID", &pid.to_string()]).creation_flags(0x0800_0000).stdout(Stdio::null()).stderr(Stdio::null());
    c.status().is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn close_programs(want: &[(String, String)], wait: Duration) -> Vec<String> {
    let found = running(want);
    if found.is_empty() {
        return vec!["no modem program was running".into()];
    }
    // Each program's window is asked to close; one without a window (Mercury's engine) gets
    // taskkill's polite close.
    let pids: Vec<u32> = found.iter().map(|f| f.2).collect();
    let asked = close_main_windows(&pids);
    for pid in pids.iter().filter(|p| !asked.contains(p)) {
        taskkill(*pid, false);
    }
    // The process scan is slow (seconds); after it, check the process ids directly.
    let alive = |found: &[(String, String, u32)]| -> Vec<u32> { found.iter().map(|f| f.2).filter(|&p| pid_alive(p)).collect() };
    let t0 = std::time::Instant::now();
    let mut left = alive(&found);
    while !left.is_empty() && t0.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(300));
        left = alive(&found);
    }
    found
        .iter()
        .map(|(label, path, pid)| {
            if !left.contains(pid) {
                format!("{label}: closed {path} (pid {pid})")
            } else if taskkill(*pid, true) {
                format!("{label}: {path} (pid {pid}) didn't close in {} s: closed by force", wait.as_secs())
            } else {
                format!("{label}: {path} (pid {pid}) didn't close and couldn't be stopped")
            }
        })
        .collect()
}

#[cfg(not(windows))]
fn close_programs(_want: &[(String, String)], _wait: Duration) -> Vec<String> {
    vec!["closing the modem programs is only done on Windows".into()]
}

fn is_local(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.trim_matches(|c| c == '[' || c == ']').parse::<IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

/// Does anything accept a connection on the modem's command port?
async fn answers(host: &str, port: u16) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']');
    matches!(
        tokio::time::timeout(PROBE_TIMEOUT, tokio::net::TcpStream::connect((host, port))).await,
        Ok(Ok(_))
    )
}

/// Is the modem up? For most, something answers on its command port. Not for ARDOP:
/// ARDOP_Win takes a connection that opens and closes for a host leaving, and exits (seen on
/// the bench, 2026-12-21). So for ARDOP, its program running (by path) is the answer. One
/// ardopcf.exe can serve several callsigns, each with its own process and its port on the
/// command line: a process with a port of `others` (that program's other modems) isn't this one.
async fn is_up(p: &Program, others: &[u16]) -> bool {
    if p.kind == ModemType::Ardop {
        let path = PathBuf::from(p.path.replace('/', "\\"));
        let others = others.to_vec();
        return tokio::task::spawn_blocking(move || running_command_lines(&[path]).iter().any(|(_, c)| !names_port(c, &others)))
            .await
            .unwrap_or(false);
    }
    answers(&p.host, p.cmd_port).await
}

/// The file given with `--config FILE` (or `--config=FILE`) in a program's arguments, quotes
/// taken off.
use crate::modemsettings::config_arg;

/// Take the `input_device=` and `output_device=` lines out of a Data2G settings file. True if
/// any were there. A missing file is left alone.
fn strip_audio_devices(file: &Path) -> std::io::Result<bool> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let is_device = |l: &str| {
        let k = l.trim_start();
        k.starts_with("input_device=") || k.starts_with("output_device=")
    };
    if !text.lines().any(is_device) {
        return Ok(false);
    }
    let mut out: String = text.split_inclusive('\n').filter(|l| !is_device(l)).collect();
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    std::fs::write(file, out)?;
    Ok(true)
}

fn spawn(path: &str, args: &str) -> std::io::Result<Child> {
    #[cfg(windows)]
    {
        // Outside the mux's job, so a tool that ends the mux with its whole job (a terminal,
        // a task runner) leaves the modem running. A job that forbids breaking away refuses
        // that flag: then start it inside the job.
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        if let Ok(c) = command(path, args, CREATE_BREAKAWAY_FROM_JOB).spawn() {
            return Ok(c);
        }
        command(path, args, 0).spawn()
    }
    #[cfg(not(windows))]
    command(path, args, 0).spawn()
}

fn command(path: &str, args: &str, #[allow(unused)] extra_flags: u32) -> Command {
    let mut cmd = Command::new(path);
    if let Some(dir) = Path::new(path).parent().filter(|d| !d.as_os_str().is_empty()) {
        cmd.current_dir(dir); // VARA and Mercury keep their INI beside the program
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Its own console (for a console program) and process group, so Ctrl-C or closing the
        // mux's window doesn't stop the modem. Tests start no window.
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let console = if cfg!(test) { CREATE_NO_WINDOW } else { CREATE_NEW_CONSOLE };
        cmd.creation_flags(console | CREATE_NEW_PROCESS_GROUP | extra_flags);
        if !args.trim().is_empty() {
            cmd.raw_arg(args); // as typed in the config, quotes and all
        }
    }
    #[cfg(not(windows))]
    cmd.args(args.split_whitespace());
    cmd
}

impl Launcher {
    /// Every enabled modem with a `program`.
    pub fn new(stations: &[Station], hub: Arc<Hub>) -> Self {
        let programs = stations
            .iter()
            .flat_map(|st| {
                st.modems.iter().filter_map(move |(m, _)| {
                    let path = m.program.as_deref().map(str::trim).filter(|p| !p.is_empty())?;
                    Some(Arc::new(Program {
                        station: st.name.clone(),
                        modem: m.name.clone(),
                        path: path.to_string(),
                        args: m.args.clone(),
                        start_with_mux: m.start_with_mux,
                        clear_sound_devices: m.clear_sound_devices,
                        host: m.host.clone(),
                        cmd_port: m.cmd_port,
                        kind: m.kind,
                        state: Mutex::new(ProgState::NotStarted),
                        file_version: Mutex::new(None),
                    }))
                })
            })
            .collect();
        Self { programs, hub }
    }

    /// Read every program's version in the background (a second or so each).
    pub fn read_versions(&self) {
        for p in &self.programs {
            let p = p.clone();
            tokio::task::spawn_blocking(move || {
                let v = program_version(&p.path, p.kind);
                match &v {
                    Some(v) => info!("{}: {} program version: {v}", p.station, p.modem),
                    None => info!("{}: {} program has no version information", p.station, p.modem),
                }
                *p.file_version.lock().unwrap_or_else(|e| e.into_inner()) = v;
            });
        }
    }

    pub fn status(&self) -> Vec<ProgramStatus> {
        self.programs.iter().map(|p| p.status()).collect()
    }

    fn find(&self, station: &str, modem: &str) -> Option<&Arc<Program>> {
        self.programs.iter().find(|p| p.station == station && p.modem == modem)
    }

    /// The command ports of the other modems with the same program file.
    fn other_ports(&self, p: &Program) -> Vec<u16> {
        let path = |p: &Program| p.path.replace('/', "\\").to_lowercase();
        self.programs.iter().filter(|o| path(o) == path(p) && o.cmd_port != p.cmd_port).map(|o| o.cmd_port).collect()
    }

    /// At mux start-up, before the stations connect: start every `start_with_mux` modem whose
    /// command port doesn't answer.
    pub async fn start_all(&self) {
        for p in self.programs.iter().filter(|p| p.start_with_mux) {
            match self.start(&p.station, &p.modem).await {
                Ok(msg) => info!("{}: {msg}", p.station),
                Err(StartError::Refused(why)) => {
                    info!("{}: {} not started: {why}", p.station, p.modem);
                    self.hub.push(&p.station, Level::Info, format!("{} not started: {why}", p.modem));
                }
                Err(e) => warn!("{}: {e}", p.station),
            }
        }
    }

    /// The modems the keeper starts again: ARDOP with "Start with the mux". ARDOP_Win exits a
    /// few seconds after its host connection closes (seen on the bench, 2026-12-21), so a
    /// lost connection or a mux restart would leave the station without it.
    fn kept(&self) -> impl Iterator<Item = &Arc<Program>> {
        self.programs.iter().filter(|p| p.start_with_mux && p.kind == ModemType::Ardop && is_local(&p.host))
    }

    /// Start the kept modems again when they are gone: the mux isn't connected, nothing
    /// answers on the command port, and the mux isn't starting one already. A modem started
    /// `KEEP_MAX_STARTS` times within `KEEP_WINDOW` is left alone (it fails at start-up), with a
    /// warning. Runs until aborted (`Keeper`, dropped when the run ends).
    pub fn keep(self: &Arc<Self>) -> Keeper {
        let me = self.clone();
        Keeper(tokio::spawn(async move {
            if me.kept().next().is_none() {
                return;
            }
            let mut starts: std::collections::HashMap<String, Vec<f64>> = std::collections::HashMap::new();
            let mut given_up: std::collections::HashSet<String> = std::collections::HashSet::new();
            loop {
                tokio::time::sleep(KEEP_EVERY).await;
                for p in me.kept() {
                    let key = format!("{}/{}", p.station, p.modem);
                    if given_up.contains(&key) {
                        continue;
                    }
                    let busy = {
                        let mut g = p.lock();
                        reap(&mut g);
                        matches!(&*g, ProgState::Starting | ProgState::Running { .. })
                    };
                    if busy || matches!(me.hub.modem_state(&p.station, &p.modem), Some((true, _))) {
                        continue;
                    }
                    if is_up(p, &me.other_ports(p)).await {
                        continue; // still closing, or started by hand
                    }
                    let now = unix_now();
                    let recent = starts.entry(key.clone()).or_default();
                    recent.retain(|t| now - t < KEEP_WINDOW);
                    if recent.len() >= KEEP_MAX_STARTS {
                        given_up.insert(key);
                        let text = format!(
                            "{} was started {KEEP_MAX_STARTS} times in {KEEP_WINDOW:.0} s and keeps exiting: not started again (use Start on the status page)",
                            p.modem
                        );
                        warn!("{}: {text}", p.station);
                        me.hub.push(&p.station, Level::Warn, text);
                        continue;
                    }
                    recent.push(now);
                    match me.start(&p.station, &p.modem).await {
                        Ok(msg) => info!("{}: {msg} (it had exited)", p.station),
                        Err(StartError::Refused(_)) => {}
                        Err(e) => warn!("{}: {e}", p.station),
                    }
                }
            }
        }))
    }

    /// Close every modem program of the configuration that is running, whether the mux
    /// started it or not (found by its path; Mercury's `mercury.exe` beside `mercury-ui.exe`
    /// too). Each is asked to close as its window's close button does, so it saves its
    /// settings; one still running after `wait` is closed by force. One line per program.
    pub async fn close_all(&self, wait: Duration) -> Vec<String> {
        let mut want: Vec<(String, String)> = Vec::new();
        for p in &self.programs {
            let label = format!("{} {}", p.station, p.modem);
            want.push((label.clone(), p.path.replace('/', "\\")));
            if p.kind == ModemType::Mercury {
                if let Some(engine) = Path::new(&p.path).parent().map(|d| d.join("mercury.exe")) {
                    let e = engine.display().to_string().replace('/', "\\");
                    if !e.eq_ignore_ascii_case(&p.path.replace('/', "\\")) {
                        want.push((label, e));
                    }
                }
            }
        }
        if want.is_empty() {
            return vec!["no modem programs in the configuration".into()];
        }
        tokio::task::spawn_blocking(move || close_programs(&want, wait))
            .await
            .unwrap_or_else(|e| vec![format!("closing the modem programs failed: {e}")])
    }

    /// Start the modem's program unless it is running already. Ok carries a message for the log.
    pub async fn start(&self, station: &str, modem: &str) -> Result<String, StartError> {
        let p = self.find(station, modem).ok_or(StartError::NotFound)?.clone();
        if !is_local(&p.host) {
            return Err(StartError::Refused(format!(
                "{modem} is on another computer ({}); start it there",
                p.host
            )));
        }
        {
            let mut g = p.lock();
            reap(&mut g);
            match &*g {
                ProgState::Starting => return Err(StartError::Refused(format!("{modem} is being started"))),
                ProgState::Running { pid, .. } => {
                    return Err(StartError::Refused(format!("{modem} is already running (process {pid})")))
                }
                _ => {}
            }
            *g = ProgState::Starting;
        }
        let refuse = |p: &Program, why: String| {
            *p.lock() = ProgState::NotStarted;
            Err(StartError::Refused(why))
        };
        if let Some((true, _)) = self.hub.modem_state(station, modem) {
            return refuse(&p, format!("the mux is connected to {modem}, so it is running"));
        }
        if is_up(&p, &self.other_ports(&p)).await {
            return refuse(&p, match p.kind {
                ModemType::Ardop => format!("{} is running already", p.path),
                _ => format!("something already answers on its command port {}", p.cmd_port),
            });
        }
        if p.kind == ModemType::Data2g && p.clear_sound_devices {
            // Opt-in (`clear_sound_devices`): Data2G can hang if a saved sound device
            // misbehaves, so it starts with none and the devices are picked by hand once it is up.
            if let Some(file) = config_arg(&p.args) {
                match strip_audio_devices(Path::new(&file)) {
                    Ok(true) => self.hub.push(station, Level::Info, format!("{modem}: sound devices taken out of {file}; pick them in {modem}")),
                    Ok(false) => {}
                    Err(e) => self.hub.push(station, Level::Warn, format!("{modem}: cannot take the sound devices out of {file}: {e}")),
                }
            }
        }
        match spawn(&p.path, &p.args) {
            Ok(child) => {
                let pid = child.id();
                let since = unix_now();
                *p.lock() = ProgState::Running { child, pid, since };
                let msg = format!("started {modem}: {} (process {pid})", p.path);
                self.hub.push(station, Level::Info, msg.clone());
                tokio::spawn(watch(p, self.hub.clone(), since));
                Ok(msg)
            }
            Err(e) => {
                let error = format!("cannot start {modem} ({}): {e}", p.path);
                *p.lock() = ProgState::Failed { error: error.clone(), at: unix_now() };
                self.hub.push(station, Level::Warn, error.clone());
                Err(StartError::Failed(error))
            }
        }
    }
}

/// The keeper's task (`Launcher::keep`): stopped when dropped, or with `stop`.
pub struct Keeper(tokio::task::JoinHandle<()>);

impl Keeper {
    pub fn stop(&self) {
        self.0.abort();
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Follow a program the mux started: report when the mux reaches its command port (or a
/// warning if it hasn't after a minute), and when it exits. It is not restarted.
async fn watch(p: Arc<Program>, hub: Arc<Hub>, since: f64) {
    let (mut connected, mut warned) = (false, false);
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let exited = {
            let mut g = p.lock();
            reap(&mut g);
            match &*g {
                ProgState::Running { since: s, .. } if *s == since => None,
                ProgState::Exited { code, started, .. } if *started == since => Some(*code),
                _ => return, // started again since
            }
        };
        if let Some(code) = exited {
            let code = code.map(|c| c.to_string()).unwrap_or_else(|| "none".into());
            let again = if p.start_with_mux && p.kind == ModemType::Ardop {
                "while the mux runs, it starts it again (ARDOP_Win closes when its host connection does)"
            } else {
                "not restarted (use Start on the status page)"
            };
            let text = format!("{} exited (code {code}) after {:.0} s; {again}", p.modem, unix_now() - since);
            info!("{}: {text}", p.station);
            hub.push(&p.station, if connected { Level::Info } else { Level::Warn }, text);
            return;
        }
        let up = matches!(hub.modem_state(&p.station, &p.modem), Some((true, _)));
        if up && !connected {
            connected = true;
            hub.push(&p.station, Level::Info, format!("{} is up: connected {:.0} s after starting it", p.modem, unix_now() - since));
        } else if !up && !connected && !warned && unix_now() - since > PORT_WARN_SECS {
            warned = true;
            hub.push(
                &p.station,
                Level::Warn,
                format!(
                    "{} was started {PORT_WARN_SECS:.0} s ago but the mux can't reach its command port {}: check its TCP ports and sound card",
                    p.modem, p.cmd_port
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Fixups, ModemCfg};

    #[test]
    fn config_arg_forms() {
        let a = r#"--config "C:\Users\me\AppData\Local\Data2G\data2g-N0CALL modem.conf" --command-port 18500"#;
        assert_eq!(config_arg(a).as_deref(), Some(r"C:\Users\me\AppData\Local\Data2G\data2g-N0CALL modem.conf"));
        assert_eq!(config_arg(r"--kiss-port 18102 --config C:\d2g.conf").as_deref(), Some(r"C:\d2g.conf"));
        assert_eq!(config_arg(r"--config=C:\d2g.conf --mycall N0CALL").as_deref(), Some(r"C:\d2g.conf"));
        assert_eq!(config_arg("--command-port 18500"), None);
        assert_eq!(config_arg("--config"), None);
    }

    #[test]
    fn strip_audio_devices_keeps_the_rest() {
        let f = std::env::temp_dir().join(format!("mux-d2g-audio-{}.conf", std::process::id()));
        let text = "[General]\r\ncommand_port=18500\r\ninput_device=Microphone (Realtek(R) Audio)\r\nkiss_port=18102\r\noutput_device=Speakers\r\nmycall=N0CALL\r\n\r\n[gui]\r\ngeometry=x\r\n";
        std::fs::write(&f, text).unwrap();
        assert!(strip_audio_devices(&f).unwrap());
        let out = std::fs::read_to_string(&f).unwrap();
        assert_eq!(out, "[General]\r\ncommand_port=18500\r\nkiss_port=18102\r\nmycall=N0CALL\r\n\r\n[gui]\r\ngeometry=x\r\n");
        assert!(!strip_audio_devices(&f).unwrap()); // nothing left to take out: file untouched
        std::fs::write(&f, "a=1\ninput_device=X").unwrap(); // last line without a newline
        assert!(strip_audio_devices(&f).unwrap());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "a=1");
        std::fs::remove_file(&f).unwrap();
        assert!(!strip_audio_devices(&f).unwrap()); // missing file
    }

    fn station(program: Option<&str>, args: &str, port: u16, host: &str) -> Station {
        let m = ModemCfg {
            name: "VARA".into(),
            kind: ModemType::Vara,
            enabled: true,
            listen: true,
            host: host.into(),
            cmd_port: port,
            data_port: None,
            kiss_port: None,
            program: program.map(Into::into),
            args: args.into(),
            start_with_mux: true,
            clear_sound_devices: false,
            burst_call: false,
            host_port: None,
            settings_file: None,
            band: None,
            fixups: None,
        };
        Station {
            name: "N0CALL".into(),
            listen_host: "127.0.0.1".into(),
            listen_cmd_port: 8300,
            listen_kiss_port: None,
            fixups: Fixups::default(),
            modems: vec![(m, Fixups::default())],
            tx: 0,
            relisten_guard_secs: None,
            rig: None,
            version_replies: vec![Default::default()],
        }
    }

    async fn free_port() -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn no_program_no_entry() {
        let l = Launcher::new(&[station(None, "", 1, "127.0.0.1"), station(Some("  "), "", 1, "127.0.0.1")], Arc::new(Hub::new()));
        assert!(l.status().is_empty());
        assert!(matches!(l.start("N0CALL", "VARA").await, Err(StartError::NotFound)));
    }

    #[tokio::test]
    async fn refused_when_port_answers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let l = Launcher::new(&[station(Some(r"C:\nowhere\VARA.exe"), "", port, "127.0.0.1")], Arc::new(Hub::new()));
        let e = l.start("N0CALL", "VARA").await.unwrap_err();
        assert!(matches!(e, StartError::Refused(_)), "{e}");
        assert!(e.to_string().contains("already answers"), "{e}");
        assert_eq!(l.status()[0].state, "not-started");
    }

    #[tokio::test]
    async fn refused_for_another_computer() {
        let l = Launcher::new(&[station(Some(r"C:\VARA\VARA.exe"), "", 18300, "192.168.1.50")], Arc::new(Hub::new()));
        let e = l.start("N0CALL", "VARA").await.unwrap_err();
        assert!(e.to_string().contains("another computer"), "{e}");
    }

    #[tokio::test]
    async fn missing_program_fails() {
        let port = free_port().await;
        let hub = Arc::new(Hub::new());
        let l = Launcher::new(&[station(Some(r"C:\nowhere-at-all\VARA.exe"), "", port, "127.0.0.1")], hub.clone());
        assert!(matches!(l.start("N0CALL", "VARA").await, Err(StartError::Failed(_))));
        let s = &l.status()[0];
        assert_eq!(s.state, "failed");
        assert!(hub.events_after(0, 10).iter().any(|e| e.level == Level::Warn && e.text.contains("cannot start")));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn runs_with_args_and_reports_exit() {
        let port = free_port().await;
        let hub = Arc::new(Hub::new());
        let cmd = std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
        // Long enough to see it running and to refuse a second start.
        let l = Launcher::new(&[station(Some(&cmd), r#"/c "ping -n 3 127.0.0.1 >nul & exit 7""#, port, "127.0.0.1")], hub.clone());
        l.start("N0CALL", "VARA").await.unwrap();
        assert_eq!(l.status()[0].state, "running");
        let again = l.start("N0CALL", "VARA").await.unwrap_err();
        assert!(again.to_string().contains("already running"), "{again}");
        for _ in 0..100 {
            if l.status()[0].state == "exited" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let s = &l.status()[0];
        assert_eq!((s.state, s.exit_code), ("exited", Some(7)));
        tokio::time::sleep(Duration::from_millis(1500)).await; // the watcher reports it
        assert!(hub.events_after(0, 10).iter().any(|e| e.text.contains("exited (code 7)")), "{:?}", hub.events_after(0, 10));
    }

    #[test]
    fn ports_on_a_command_line() {
        assert!(names_port(r#""C:\ham radio\ardopcf.exe" -G 8599 8600 0 0"#, &[8600]));
        assert!(names_port(r"C:\A\ARDOP_Win.exe TCPIP 18900 127.0.0.1", &[18900, 19000]));
        // A longer number holding the port isn't it; no arguments, no port.
        assert!(!names_port("ardopcf 18600 0 0", &[8600]));
        assert!(!names_port(r#""C:\ham radio\ardopcf.exe""#, &[8600]) && !names_port("ardopcf 8600 0 0", &[]));
    }

    /// Two callsigns with one ardopcf.exe, each with its own port in the arguments: the first
    /// one running must not keep the second from starting.
    #[cfg(windows)]
    #[tokio::test]
    async fn one_ardopcf_exe_runs_for_two_stations() {
        // A copy of cmd.exe stands in for ardopcf, so no other process has its path.
        let exe = std::env::temp_dir().join(format!("mux-ardopcf-{}.exe", std::process::id()));
        std::fs::copy(r"C:\Windows\System32\cmd.exe", &exe).unwrap();
        let ardop = |name: &str, port: u16| {
            let args = format!(r#"/c "ping -n 9 127.0.0.1 >nul & rem {port} 0 0""#);
            let mut st = station(Some(exe.to_str().unwrap()), &args, port, "127.0.0.1");
            st.name = name.into();
            st.modems[0].0.kind = ModemType::Ardop;
            st
        };
        let stations = [ardop("N0CALL", 18900), ardop("N1CALL", 19000)];
        let l = Launcher::new(&stations, Arc::new(Hub::new()));
        l.start("N0CALL", "VARA").await.unwrap();
        let second = l.start("N1CALL", "VARA").await;
        // A mux started later finds each station's own copy running.
        let later = Launcher::new(&stations, Arc::new(Hub::new()));
        let again = later.start("N0CALL", "VARA").await;
        for _ in 0..150 {
            if l.status().iter().all(|s| s.state != "running") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let _ = std::fs::remove_file(&exe);
        assert!(second.is_ok(), "{second:?}");
        assert!(again.is_err_and(|e| e.to_string().contains("running already")));
    }

    #[cfg(windows)]
    #[test]
    fn versions_from_program_files() {
        // A Windows program with version information.
        let ps = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
        let v = program_version(ps, ModemType::Vara).unwrap();
        assert!(v.contains("Windows") && v.chars().any(|c| c.is_ascii_digit()), "{v}");
        assert_eq!(program_version(r"C:\nowhere\VARA.exe", ModemType::Vara), None);
        // Mercury on this bench, if installed: the engine's -V.
        let ui = r"C:\Program Files\MercuryHF\mercury-ui.exe";
        if Path::new(ui).is_file() {
            let v = program_version(ui, ModemType::Mercury).unwrap();
            assert!(v.contains("Mercury Version"), "{v}");
        }
    }

    #[test]
    fn local_hosts() {
        assert!(is_local("127.0.0.1") && is_local("localhost") && is_local("::1") && is_local("[::1]"));
        assert!(!is_local("192.168.1.5") && !is_local("radio-pc"));
    }
}
