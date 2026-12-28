//! Stamps the git commit the program is built from, for the status and configuration pages:
//! MUX_GIT_COMMIT (short hash, with "+changes" if the sources differ from that commit) and
//! MUX_GIT_DATE (the commit's date). "unknown" when git or the repository isn't there.
//!
//! Release builds also make the user guide as a PDF for distribution, next to the program:
//! `target/release/modem-mux-user-guide.pdf`, from `docs/06-user-guide.md` (see `user_guide`).

use std::path::PathBuf;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    let commit = git(&["rev-parse", "--short=7", "HEAD"]).filter(|s| !s.is_empty());
    let date = git(&["log", "-1", "--format=%cs"]).filter(|s| !s.is_empty());
    // Only the files that go into the program count as changes (not mux.*.toml, logs, docs).
    let changed = git(&["status", "--porcelain", "--", "src", "Cargo.toml", "Cargo.lock", "build.rs"])
        .is_some_and(|s| !s.is_empty());
    let commit = match commit {
        Some(c) if changed => format!("{c}+changes"),
        Some(c) => c,
        None => "unknown".into(),
    };
    let date = date.unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=MUX_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=MUX_GIT_DATE={date}");
    // Build again when the commit or the sources change.
    for p in [".git/HEAD", ".git/index", "src", "Cargo.toml", "build.rs"] {
        println!("cargo:rerun-if-changed={p}");
    }
    if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
        println!("cargo:rerun-if-changed=.git/{r}");
    }
    user_guide(&commit, &date);
    icon();
}

/// The program's icon in Windows. Without it the build only warns.
fn icon() {
    const ICON: &str = "companion-app/icons/icon.ico";
    println!("cargo:rerun-if-changed={ICON}");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let ico = std::env::current_dir().unwrap().join(ICON).display().to_string().replace('\\', "/");
    let rc = out.join("icon.rc");
    std::fs::write(&rc, format!("1 ICON \"{ico}\"\n")).unwrap();
    if let Err(e) = embed_resource::compile(&rc, embed_resource::NONE).manifest_optional() {
        println!("cargo:warning=the program has no icon: {e}");
    }
}

const GUIDE: &str = "docs/06-user-guide.md";
const PDF_NAME: &str = "modem-mux-user-guide.pdf";
const REPO_DOCS: &str = "https://github.com/VikingNation/modem-multiplexer-public/blob/main/docs/";

/// Release builds: the user guide as a PDF next to the program. The Markdown is turned into a
/// print-styled HTML page here, and Edge (or Chrome) prints it headless. MUX_NO_PDF=1 skips
/// it; MUX_PDF_BROWSER names another browser. If it can't be made, the build only warns.
fn user_guide(commit: &str, date: &str) {
    println!("cargo:rerun-if-changed={GUIDE}");
    println!("cargo:rerun-if-changed=docs/images");
    println!("cargo:rerun-if-env-changed=MUX_NO_PDF");
    println!("cargo:rerun-if-env-changed=MUX_PDF_BROWSER");
    if std::env::var("PROFILE").as_deref() != Ok("release") || std::env::var_os("MUX_NO_PDF").is_some() {
        return;
    }
    if let Err(e) = make_pdf(commit, date) {
        println!("cargo:warning=user guide PDF not made: {e}");
    }
}

fn make_pdf(commit: &str, date: &str) -> Result<PathBuf, String> {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").map_err(|e| e.to_string())?);
    // OUT_DIR is target/<profile>/build/<package>-<hash>/out: the program is in target/<profile>.
    let bin_dir = out_dir.ancestors().nth(3).ok_or("no target folder")?.to_path_buf();
    let md = std::fs::read_to_string(GUIDE).map_err(|e| format!("reading {GUIDE}: {e}"))?;
    let html_path = out_dir.join("user-guide.html");
    let version = env!("CARGO_PKG_VERSION");
    let page = PAGE
        .replace("{body}", &guide_html(&md))
        .replace("{build}", &format!("Version {version} · commit {commit} ({date})"));
    std::fs::write(&html_path, page).map_err(|e| format!("writing {}: {e}", html_path.display()))?;
    let browser = browser().ok_or("no Edge or Chrome found (set MUX_PDF_BROWSER to one)")?;
    let pdf = bin_dir.join(PDF_NAME);
    let _ = std::fs::remove_file(&pdf);
    let url = format!("file:///{}", html_path.display().to_string().replace('\\', "/"));
    let status = Command::new(&browser)
        .args(["--headless=new", "--disable-gpu", "--no-pdf-header-footer", "--print-to-pdf-no-header", "--no-first-run"])
        .arg(format!("--user-data-dir={}", out_dir.join("pdf-browser").display()))
        .arg(format!("--print-to-pdf={}", pdf.display()))
        .arg(&url)
        .status()
        .map_err(|e| format!("running {}: {e}", browser.display()))?;
    match std::fs::metadata(&pdf) {
        Ok(m) if m.len() > 0 => Ok(pdf),
        _ => Err(format!("{} printed nothing ({status})", browser.display())),
    }
}

/// Edge (on every Windows 10/11 PC) or Chrome, unless MUX_PDF_BROWSER names one.
fn browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MUX_PDF_BROWSER") {
        return Some(PathBuf::from(p));
    }
    let mut dirs = Vec::new();
    for v in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        dirs.extend(std::env::var_os(v).map(PathBuf::from));
    }
    let names = ["Microsoft/Edge/Application/msedge.exe", "Google/Chrome/Application/chrome.exe"];
    names.iter().flat_map(|n| dirs.iter().map(move |d| d.join(n))).find(|p| p.is_file()).or_else(|| {
        // Linux and macOS builds: a browser on the PATH.
        ["microsoft-edge", "google-chrome", "chromium"].iter().map(PathBuf::from).find(|p| {
            Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success())
        })
    })
}

/// The guide's Markdown as HTML: GitHub-style heading anchors (the contents list links to
/// them) and links to the other docs pointing at the repository.
fn guide_html(md: &str) -> String {
    use pulldown_cmark::{html, Event, Options, Parser, Tag, TagEnd};
    let events: Vec<Event> = Parser::new_ext(md, Options::ENABLE_TABLES).collect();
    let mut out = Vec::with_capacity(events.len());
    for (i, e) in events.iter().enumerate() {
        match e {
            Event::Start(Tag::Heading { level, id: None, classes, attrs }) => {
                let mut text = String::new();
                for e in &events[i + 1..] {
                    match e {
                        Event::End(TagEnd::Heading(_)) => break,
                        Event::Text(t) | Event::Code(t) => text.push_str(t),
                        _ => {}
                    }
                }
                out.push(Event::Start(Tag::Heading {
                    level: *level,
                    id: Some(slug(&text).into()),
                    classes: classes.clone(),
                    attrs: attrs.clone(),
                }));
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id })
                if !dest_url.contains("://") && !dest_url.starts_with('#') && !dest_url.starts_with("mailto:") =>
            {
                out.push(Event::Start(Tag::Link {
                    link_type: *link_type,
                    dest_url: format!("{REPO_DOCS}{dest_url}").into(),
                    title: title.clone(),
                    id: id.clone(),
                }));
            }
            // Pictures: from the docs folder.
            Event::Start(Tag::Image { link_type, dest_url, title, id }) if !dest_url.contains("://") => {
                let docs = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default().replace('\\', "/").replace(' ', "%20");
                out.push(Event::Start(Tag::Image {
                    link_type: *link_type,
                    dest_url: format!("file:///{}/docs/{dest_url}", docs.trim_start_matches('/')).into(),
                    title: title.clone(),
                    id: id.clone(),
                }));
            }
            e => out.push(e.clone()),
        }
    }
    let mut s = String::new();
    html::push_html(&mut s, out.into_iter());
    s
}

/// GitHub's heading anchor: lower case, punctuation dropped, spaces to hyphens.
fn slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

const PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Modem Multiplexer: user guide</title>
<style>
@page { size: Letter; margin: 16mm 15mm 16mm; }
body { font: 10.5pt/1.45 "Segoe UI", system-ui, sans-serif; color: #1d1d1b; margin: 0; }
.cover { border-bottom: 3px solid #2a62c4; padding-bottom: 8pt; margin-bottom: 14pt; }
.cover .build { color: #5c5c57; font-size: 9pt; }
.cover .made { color: #5c5c57; font-size: 9pt; margin-top: 2pt; }
h1 { font-size: 22pt; margin: 0 0 4pt; }
h2 { font-size: 15pt; margin: 20pt 0 6pt; padding-bottom: 3pt; border-bottom: 1px solid #e2e2dd; break-after: avoid; }
h3 { font-size: 12pt; margin: 14pt 0 4pt; break-after: avoid; }
p, li { orphans: 3; widows: 3; }
ul, ol { padding-left: 20pt; }
li { margin: 2pt 0; }
a { color: #2a62c4; text-decoration: none; }
code { font: 9pt Consolas, "Cascadia Mono", monospace; background: #f0f0ed; padding: 0 2pt; border-radius: 2pt; }
pre { background: #f6f6f4; border: 1px solid #e2e2dd; border-radius: 4pt; padding: 7pt 9pt; break-inside: avoid; white-space: pre-wrap; }
pre code { background: none; padding: 0; }
table { border-collapse: collapse; width: 100%; margin: 6pt 0 10pt; font-size: 9.5pt; }
th, td { border: 1px solid #d6d6d0; padding: 4pt 6pt; text-align: left; vertical-align: top; }
th { background: #f0f0ed; }
tr { break-inside: avoid; }
img { display: block; max-width: 100%; max-height: 150mm; margin: 8pt auto; border: 1px solid #d6d6d0; border-radius: 4pt; break-inside: avoid; }
hr { border: 0; border-top: 1px solid #e2e2dd; margin: 12pt 0; }
</style>
</head>
<body>
<div class="cover">
<div class="build">{build}</div>
<div class="made">Made in Bowie, MD USA by Jason Johnson, K3JSJ · Copyright © 2026 · https://github.com/VikingNation/modem-multiplexer-public</div>
</div>
{body}
</body>
</html>
"#;
