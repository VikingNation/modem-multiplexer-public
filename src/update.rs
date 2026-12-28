//! The check for a new version of the mux: a signed file on downloads.k3jsj.net
//! (dev-notes/beta4-final-changes-plan.md, section 5). It never downloads or installs anything.
//!
//! The file, `version.asc`, is JSON signed as clear text with the key that signs the releases.
//! utils-release/make-version-file.ps1 makes it. Only the text the signature covers is read.
//! The same key signs K3JSJ's other programs' files, so the file must name this one (`product`).
//! The request says nothing but the mux's version (in its User-Agent).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use pgp::composed::{CleartextSignedMessage, Deserializable, SignedPublicKey};
use pgp::packet::SignatureType;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{oneshot, Notify};

/// The public key that signs the releases, 821A C544 6D1B 881F 285D 2FF6 A651 48C1 5EA5 530E.
const PUBLIC_KEY: &str = include_str!("update_key.asc");
const URL: &str = "https://downloads.k3jsj.net/modem-multiplexer/version.asc";
const PRODUCT: &str = "modem-multiplexer";
/// The only sites a download link may lead to.
const LINK_HOSTS: [&str; 2] = ["downloads.k3jsj.net", "k3jsj.net"];
/// The file is about 1 KB; anything far bigger is the wrong file.
const MAX_FILE: u64 = 64 * 1024;
#[cfg(not(test))]
const TIMEOUT: Duration = Duration::from_secs(20);
/// Security software on a PC can hold a new program's first connections, even to itself, for 30 s.
#[cfg(test)]
const TIMEOUT: Duration = Duration::from_secs(90);
/// The first look after a start: the modems and VarAC come first.
const FIRST_LOOK: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(24 * 3600);

/// A version, in the order of its fields: 0.1.0-beta4 < 0.1.0-beta10 < 0.1.0 < 0.1.1-beta1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    number: [u32; 3],
    stage: Stage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Alpha(u32),
    Beta(u32),
    Rc(u32),
    Release,
}

impl Version {
    /// `1.2.3`, or `1.2.3-beta4` (also `alpha` and `rc`). None for anything else.
    fn parse(s: &str) -> Option<Version> {
        let num = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u32>().ok()).flatten();
        let (number, label) = match s.split_once('-') {
            Some((n, l)) => (n, Some(l)),
            None => (s, None),
        };
        let number: Vec<u32> = number.split('.').map(num).collect::<Option<_>>()?;
        let stage = match label {
            None => Stage::Release,
            Some(l) => {
                let (word, n) = l.split_at(l.find(|c: char| c.is_ascii_digit())?);
                let n = num(n)?;
                match word {
                    "alpha" => Stage::Alpha(n),
                    "beta" => Stage::Beta(n),
                    "rc" => Stage::Rc(n),
                    _ => return None,
                }
            }
        };
        Some(Version { number: number.try_into().ok()?, stage })
    }
}

/// What `version.asc` holds.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Manifest {
    product: String,
    version: String,
    download_url: String,
    release_notes: String,
    release_date: String,
}

/// The text of a clear-signed file, if `key` signed it: exactly what the signature covers,
/// never what stands around it. As in N3FJP-proxy, the key's expiry isn't checked.
fn signed_text(file: &str, key: &str) -> Result<String, String> {
    let (key, _) = SignedPublicKey::from_string(key).map_err(|e| format!("the built-in key can't be read: {e}"))?;
    // One signed message and nothing before or after it: the parser refuses the rest.
    let (msg, _) = CleartextSignedMessage::from_string(file.trim_end()).map_err(|_| "the version file isn't a signed file".to_string())?;
    let good = match msg.signatures() {
        [s] if s.typ() == Some(SignatureType::Text) => {
            let signing = key.public_subkeys.iter().filter(|k| k.signatures.iter().any(|s| s.key_flags().sign()));
            msg.verify(&key.primary_key).is_ok() || signing.into_iter().any(|k| msg.verify(&k.key).is_ok())
        }
        _ => false,
    };
    if !good {
        return Err("the version file isn't signed with K3JSJ's key, or was changed after signing, so it isn't used".into());
    }
    Ok(msg.signed_text())
}

/// A link to one of `LINK_HOSTS` over https, with no user name or port in it.
fn good_link(url: &str) -> bool {
    // Browsers read a backslash as a slash and skip some characters: allow only plain ones.
    let plain = url.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'"' | b'\'' | b'<' | b'>' | b'`'));
    let Ok(uri) = url.parse::<axum::http::Uri>() else { return false };
    plain && uri.scheme_str() == Some("https") && uri.authority().is_some_and(|a| LINK_HOSTS.contains(&a.as_str()))
}

/// The version file, with every check: the signature, the program it is for, the version and
/// the link.
fn read_file(file: &str, key: &str) -> Result<(Manifest, Version), String> {
    let text = signed_text(file, key)?;
    let m: Manifest = serde_json::from_str(&text).map_err(|e| format!("the version file can't be read: {e}"))?;
    if m.product != PRODUCT {
        return Err("the version file is for another program, so it isn't used".into());
    }
    let v = Version::parse(&m.version).ok_or_else(|| format!("the version file names a version this program can't read ({:?})", m.version))?;
    if !good_link(&m.download_url) {
        return Err("the version file's download link isn't to k3jsj.net, so it isn't used".into());
    }
    Ok((m, v))
}

/// Where to look, whose signature counts and which version this is. Only tests use others.
#[derive(Debug, Clone)]
struct Source {
    url: String,
    key: String,
    current: String,
}

/// Fetch the file. Blocks for up to `TIMEOUT`.
fn fetch(url: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            // Windows' own TLS and its certificate store, as for the catalog.
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(TIMEOUT))
        .user_agent(format!("modem-multiplexer/{}", env!("CARGO_PKG_VERSION")))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = agent.get(url).call().map_err(|e| format!("can't reach {url}: {e}"))?;
    match resp.status().as_u16() {
        200 => {}
        404 => return Err("no version file has been published yet, so there is nothing to compare with".into()),
        s if (300..400).contains(&s) => return Err(format!("{url} sends us to another address, which isn't followed (HTTP {s})")),
        s => return Err(format!("{url} answered with an error (HTTP {s})")),
    }
    read_body(resp.body_mut(), url)
}

/// The answer's text, at most `MAX_FILE`: refused by its stated length, or once more has come.
fn read_body(body: &mut ureq::Body, url: &str) -> Result<String, String> {
    let too_big = || format!("the version file is over {} KB, so it isn't the right file", MAX_FILE / 1024);
    if body.content_length().is_some_and(|n| n > MAX_FILE) {
        return Err(too_big());
    }
    let body = body.with_config().limit(MAX_FILE).read_to_vec().map_err(|e| match e {
        ureq::Error::BodyExceedsLimit(_) => too_big(),
        e => format!("can't read {url}: {e}"),
    })?;
    String::from_utf8(body).map_err(|_| "the version file isn't text".into())
}

/// The published version if it is newer than this one, else None.
fn look(from: &Source) -> Result<Option<Manifest>, String> {
    let current = Version::parse(&from.current).ok_or_else(|| format!("this program's own version ({}) can't be read", from.current))?;
    let (m, v) = read_file(&fetch(&from.url)?, &from.key)?;
    Ok((v > current).then_some(m))
}

pub struct Updates {
    /// `[updates] check`: look by itself at start and daily.
    auto: AtomicBool,
    switched_on: Notify,
    from: Source,
    /// The newer version found, if there is one. A check that fails leaves it.
    newer: Mutex<Option<Manifest>>,
}

impl Updates {
    pub fn new(auto: bool) -> Self {
        // For trials: a file on another address must still be signed with the same key.
        let url = std::env::var("MUX_UPDATE_URL").unwrap_or_else(|_| URL.to_string());
        Self::with(auto, Source { url, key: PUBLIC_KEY.into(), current: env!("CARGO_PKG_VERSION").into() })
    }

    fn with(auto: bool, from: Source) -> Self {
        Self { auto: AtomicBool::new(auto), switched_on: Notify::new(), from, newer: Mutex::new(None) }
    }

    pub fn auto(&self) -> bool {
        self.auto.load(Ordering::Relaxed)
    }

    /// Switching it on looks at once.
    pub fn set_auto(&self, on: bool) {
        if !self.auto.swap(on, Ordering::Relaxed) && on {
            self.switched_on.notify_one();
        }
    }

    /// `update` in `/api/status`: null unless a newer version is known. Other devices get no link.
    pub fn status(&self, local: bool) -> Value {
        let newer = self.newer.lock().unwrap_or_else(|e| e.into_inner());
        let Some(m) = newer.as_ref() else { return Value::Null };
        let mut v = json!({ "version": m.version, "notes": m.release_notes.trim(), "date": m.release_date });
        if local {
            v["url"] = json!(m.download_url);
        }
        v
    }

    /// Look now. Ok: what to tell the user who pressed the button, `{ current, update }`, with
    /// `update` as in `status` for this PC.
    pub async fn check(&self) -> Result<Value, String> {
        // A thread of its own, not tokio's: tokio would wait for it when the mux shuts down.
        let (tx, rx) = oneshot::channel();
        let from = self.from.clone();
        std::thread::Builder::new()
            .name("update check".into())
            .spawn(move || tx.send(look(&from)).ok())
            .map_err(|e| format!("can't start the check: {e}"))?;
        let found = rx.await.map_err(|_| "the check stopped unexpectedly".to_string())??;
        *self.newer.lock().unwrap_or_else(|e| e.into_inner()) = found;
        Ok(json!({ "current": self.from.current, "update": self.status(true) }))
    }

    /// Look at start and daily while `auto` is on. It must never return.
    pub async fn run(&self) {
        self.run_every(FIRST_LOOK, EVERY).await
    }

    async fn run_every(&self, first: Duration, every: Duration) {
        let mut wait = first;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.switched_on.notified() => {}
            }
            wait = every;
            if !self.auto() {
                continue;
            }
            match self.check().await {
                Ok(v) => match v["update"]["version"].as_str() {
                    Some(new) => tracing::info!("new version {new} is available (this is {})", self.from.current),
                    None => tracing::info!("no newer version than {}", self.from.current),
                },
                // The pages stay silent: the PC may simply not be on the internet.
                Err(e) => tracing::info!("check for a new version: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pgp::composed::{KeyType, SecretKeyParamsBuilder, SignedSecretKey};
    use pgp::types::{KeyDetails, Password};
    use std::io::{Read, Write};
    use std::sync::{Arc, LazyLock};

    /// A key pair made for this test run only.
    fn new_key() -> SignedSecretKey {
        SecretKeyParamsBuilder::default()
            .key_type(KeyType::Ed25519Legacy)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id("Test <test@example.com>".into())
            .build()
            .unwrap()
            .generate(rand::thread_rng())
            .unwrap()
    }

    static KEY: LazyLock<SignedSecretKey> = LazyLock::new(new_key);

    fn public(k: &SignedSecretKey) -> String {
        SignedPublicKey::from(k.clone()).to_armored_string(Default::default()).unwrap()
    }

    fn sign(text: &str, k: &SignedSecretKey) -> String {
        let m = CleartextSignedMessage::sign(rand::thread_rng(), text, &k.primary_key, &Password::empty()).unwrap();
        m.to_armored_string(Default::default()).unwrap()
    }

    const LINK: &str = "https://downloads.k3jsj.net/modem-multiplexer/modem-mux.zip";

    fn manifest(version: &str, link: &str) -> String {
        let m = json!({ "product": PRODUCT, "version": version, "download_url": link,
            "release_notes": "- One <b>thing</b>\n- Another", "release_date": "2027-01-02" });
        serde_json::to_string_pretty(&m).unwrap()
    }

    fn read(file: &str) -> Result<(Manifest, Version), String> {
        read_file(file, &public(&KEY))
    }

    /// One test with connections at a time: see `TIMEOUT`.
    static NET: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Wait until `done`, for at most `TIMEOUT`.
    async fn until(done: impl Fn() -> bool) {
        let start = std::time::Instant::now();
        while !done() && start.elapsed() < TIMEOUT {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// A stand-in for the download site: every request gets `answer`. Also the requests seen.
    fn site(status: &str, headers: &str, body: &str) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/version.asc", l.local_addr().unwrap());
        let answer = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let (mut req, mut buf) = (Vec::new(), [0u8; 1024]);
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(n) if n > 0 => req.extend(&buf[..n]),
                        _ => break,
                    }
                }
                log.lock().unwrap().push(String::from_utf8_lossy(&req).into_owned());
                s.write_all(answer.as_bytes()).ok();
            }
        });
        (url, seen)
    }

    fn updates(url: String, auto: bool) -> Updates {
        Updates::with(auto, Source { url, key: public(&KEY), current: "0.1.0-beta4".into() })
    }

    #[test]
    fn versions_in_order() {
        let order = ["0.0.9", "0.1.0-alpha1", "0.1.0-beta4", "0.1.0-beta10", "0.1.0-rc1", "0.1.0", "0.1.1-beta1", "0.1.1", "0.2.0", "0.10.0", "1.0.0"];
        let v: Vec<Version> = order.iter().map(|s| Version::parse(s).unwrap_or_else(|| panic!("{s}"))).collect();
        assert!(v.windows(2).all(|w| w[0] < w[1]));
        for bad in ["", "1", "1.0", "1.0.0.0", "v1.0.0", "1.0.x", "+1.0.0", " 1.0.0", "1.0.0 ", "1..0", "1.0.0-", "1.0.0-beta", "1.0.0-4", "1.0.0-beta+4",
            "1.0.0-beta4x", "1.0.0-beta-4", "1.0.0-Beta4", "1.0.0-gamma1", "4294967296.0.0", "0.1.0-beta4+changes"]
        {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert!(Version::parse(env!("CARGO_PKG_VERSION")).is_some(), "the version in Cargo.toml");
    }

    #[test]
    fn links_only_to_k3jsj() {
        for ok in [LINK, "https://k3jsj.net/software/modem-multiplexer", "https://k3jsj.net/x?a=1#b"] {
            assert!(good_link(ok), "{ok}");
        }
        for bad in ["", "http://k3jsj.net/x", "https://evil.example/", "https://k3jsj.net.evil.example/x", "https://evilk3jsj.net/", "https://www.k3jsj.net/",
            "https://k3jsj.net@evil.example/", "https://me@k3jsj.net/", "https://k3jsj.net:8443/", "https://k3jsj.net:443/", "https://evil.example\\@k3jsj.net/",
            "https://k3jsj.net\\.evil.example/", "https:/k3jsj.net/", "https:k3jsj.net/", "//k3jsj.net/", "/x", "javascript:alert(1)", "file:///k3jsj.net/x",
            " https://k3jsj.net/", "https://k3jsj.net/a b", "https://k3jsj.net/\n", "https://k3jsj.net/\"x", "https://k3jsj.n\u{435}t/", "https://k3jsj.net./"]
        {
            assert!(!good_link(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_built_in_key() {
        let (key, _) = SignedPublicKey::from_string(PUBLIC_KEY).unwrap();
        assert_eq!(format!("{:?}", key.fingerprint()).to_uppercase(), "821AC5446D1B881F285D2FF6A65148C15EA5530E");
        // GnuPG signs the releases with this subkey.
        let signing: Vec<String> =
            key.public_subkeys.iter().filter(|k| k.signatures.iter().any(|s| s.key_flags().sign())).map(|k| format!("{:?}", k.key.fingerprint()).to_uppercase()).collect();
        assert_eq!(signing, ["7E2110D4906900254539C98259C2D5C7F425E802"]);
    }

    /// N3FJP-proxy's own published file: signed with our key, and not for us.
    #[test]
    fn another_programs_genuine_file() {
        let file = include_str!("testdata/n3fjp-proxy-version.asc");
        assert!(signed_text(file, PUBLIC_KEY).unwrap().contains("n3fjp-proxy"));
        assert!(read_file(file, PUBLIC_KEY).unwrap_err().contains("another program"));
        assert!(read_file(file, &public(&KEY)).unwrap_err().contains("isn't signed with"));
        // The same with a product that is nearly ours.
        for p in ["n3fjp-proxy", "Modem-Multiplexer", "modem-multiplexer "] {
            let f = manifest("9.0.0", LINK).replace("\"modem-multiplexer\"", &format!("{p:?}"));
            assert!(read(&sign(&f, &KEY)).unwrap_err().contains("another program"), "{p}");
        }
    }

    #[test]
    fn a_good_file() {
        for text in [manifest("0.1.0", LINK), manifest("0.1.0", LINK) + "\n", manifest("0.1.0", LINK).replace('\n', "\r\n")] {
            let file = sign(&text, &KEY);
            for file in [file.clone(), file.clone() + "\n\n", file.replace("\r\n", "\n").replace('\n', "\r\n")] {
                let (m, v) = read(&file).unwrap();
                assert_eq!((v, m.release_notes.as_str()), (Version::parse("0.1.0").unwrap(), "- One <b>thing</b>\n- Another"));
            }
        }
    }

    /// A file made by make-version-file.ps1 and GnuPG on Windows, with a key made for this test.
    /// GnuPG ends the lines with CRLF, except the last one of the text.
    #[test]
    fn a_file_signed_by_gnupg() {
        let lf = include_str!("testdata/gpg-made-version.asc").replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        for file in [crlf.replace("}\r\n-----", "}\n-----"), crlf, lf] {
            let (m, _) = read_file(&file, include_str!("testdata/gpg-made-key.asc")).unwrap();
            assert_eq!((m.version.as_str(), m.release_notes.as_str()), ("0.1.0-beta4", "- First \"thing\" & <b>caf\u{e9}</b>\n- Second"));
        }
    }

    #[test]
    fn altered_or_foreign_files_are_refused() {
        let good = sign(&manifest("0.1.0", LINK), &KEY);
        let not_ours = "isn't signed with";
        assert!(read(&good.replacen("0.1.0", "0.2.0", 1)).unwrap_err().contains(not_ours));
        assert!(read(&good.replacen("modem-mux.zip", "modem-mvx.zip", 1)).unwrap_err().contains(not_ours));
        assert!(read(&sign(&manifest("0.1.0", LINK), &new_key())).unwrap_err().contains(not_ours));
        assert!(read(&manifest("0.1.0", LINK)).unwrap_err().contains("isn't a signed file"));
        for not_json in ["hello", "", "[1]", "{\"product\":\"modem-multiplexer\"", "{\"product\":1}"] {
            assert!(read(&sign(not_json, &KEY)).unwrap_err().contains("can't be read"), "{not_json:?}");
        }
        assert!(read(&sign("{\"product\":\"modem-multiplexer\"}", &KEY)).unwrap_err().contains("names a version"));
        assert!(read(&sign(&manifest("0.1.0-beta", LINK), &KEY)).unwrap_err().contains("names a version"));
        assert!(read(&sign(&manifest("0.1.0", "https://k3jsj.net.evil.example/"), &KEY)).unwrap_err().contains("link"));
    }

    /// Whatever is added around the signed text, or passed off as it, is never read.
    #[test]
    fn text_around_the_signed_part() {
        let good = sign(&manifest("0.1.0", LINK), &KEY);
        let fake = manifest("9.9.9", LINK);
        let begin = "-----BEGIN PGP SIGNED MESSAGE-----\n";
        let sig = "-----BEGIN PGP SIGNATURE-----";
        assert!(good.starts_with(begin) && good.contains(sig));
        let hash = good.lines().nth(1).unwrap();
        assert!(hash.starts_with("Hash: "), "{hash}");
        for (what, file) in [
            ("before", format!("{fake}\n{good}")),
            ("after", format!("{good}\n{fake}")),
            ("two messages", format!("{good}\n{good}")),
            ("another key's message first", format!("{}\n{good}", sign(&fake, &new_key()))),
            ("another key's message last", format!("{good}\n{}", sign(&fake, &new_key()))),
            ("a header of its own", good.replacen(hash, &format!("{hash}\nComment: x"), 1)),
            ("text among the headers", good.replacen(hash, &format!("{hash}\n{fake}"), 1)),
            ("text in the hash header", good.replacen(hash, &format!("{hash}, {{\"version\":\"9.9.9\"}}"), 1)),
            ("text after the blank line", good.replacen("\n\n", &format!("\n\n{fake}\n"), 1)),
            ("text before the signature", good.replacen(sig, &format!("{fake}\n{sig}"), 1)),
            ("a dash-escaped line more", good.replacen(sig, &format!("- {fake}\n{sig}"), 1)),
            ("the signature twice", format!("{good}\n{}", &good[good.find(sig).unwrap()..])),
            ("no signature", good[..good.find(sig).unwrap()].to_string()),
            ("cut short", good[..good.len() - 40].to_string()),
        ] {
            assert!(read(&file).is_err(), "{what}");
        }
    }

    /// An answer that doesn't state its length is cut off at the limit.
    #[test]
    fn oversized_without_a_length() {
        let read = |n: usize| read_body(&mut ureq::Body::builder().reader(std::io::Cursor::new(vec![b'x'; n])), "x");
        assert_eq!(read(MAX_FILE as usize).unwrap().len(), MAX_FILE as usize);
        assert!(read(MAX_FILE as usize + 1).unwrap_err().contains("over 64 KB"));
    }

    #[tokio::test]
    async fn newer_equal_and_older() {
        let _one = NET.lock().await;
        for (published, newer) in [("0.1.0-beta10", true), ("0.1.0", true), ("0.1.0-beta4", false), ("0.1.0-beta3", false), ("0.0.9", false)] {
            let (url, _) = site("200 OK", "", &sign(&manifest(published, LINK), &KEY));
            let u = updates(url, true);
            assert_eq!(u.status(true), Value::Null);
            let said = u.check().await.unwrap();
            assert_eq!(said["current"], "0.1.0-beta4");
            assert_eq!(said["update"], u.status(true));
            if !newer {
                assert_eq!(u.status(true), Value::Null, "{published}");
                continue;
            }
            assert_eq!(u.status(true), json!({ "version": published, "notes": "- One <b>thing</b>\n- Another", "date": "2027-01-02", "url": LINK }));
            let remote = u.status(false);
            assert_eq!((&remote["version"], remote.get("url")), (&json!(published), None), "another device gets no link");
        }
    }

    #[tokio::test]
    async fn answers_that_are_no_good() {
        let _one = NET.lock().await;
        let good = sign(&manifest("9.0.0", LINK), &KEY);
        let (elsewhere, reached) = site("200 OK", "", &good);
        let big = "x".repeat(MAX_FILE as usize + 1);
        for (status, headers, body, says) in [
            ("404 Not Found", String::new(), "Not found", "no version file has been published yet"),
            ("500 Oops", String::new(), "", "HTTP 500"),
            ("302 Found", format!("Location: {elsewhere}\r\n"), "", "isn't followed"),
            ("200 OK", String::new(), &big, "over 64 KB"),
            ("200 OK", String::new(), "<html>Sign in to the Wi-Fi</html>", "isn't a signed file"),
        ] {
            let u = updates(site(status, &headers, body).0, true);
            let e = u.check().await.unwrap_err();
            assert!(e.contains(says), "{status}, {} bytes: {e}", body.len());
            assert_eq!(u.status(true), Value::Null);
        }
        assert!(reached.lock().unwrap().is_empty(), "a redirect was followed");
        // Nothing there at all.
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(updates(format!("http://{free}/"), true).check().await.unwrap_err().contains("can't reach"));
    }

    #[tokio::test]
    async fn a_failed_check_keeps_what_is_known() {
        let _one = NET.lock().await;
        let mut u = updates(site("200 OK", "", &sign(&manifest("0.2.0", LINK), &KEY)).0, true);
        u.check().await.unwrap();
        u.from.url = site("404 Not Found", "", "").0;
        u.check().await.unwrap_err();
        assert_eq!(u.status(true)["version"], "0.2.0");
    }

    #[tokio::test]
    async fn the_request_tells_only_the_version() {
        let _one = NET.lock().await;
        let (url, seen) = site("404 Not Found", "", "");
        updates(url, true).check().await.unwrap_err();
        let req = seen.lock().unwrap()[0].to_ascii_lowercase();
        let lines: Vec<&str> = req.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines[0], "get /version.asc http/1.1");
        for l in &lines[1..] {
            let ok = ["host: 127.0.0.1", "accept: */*", "accept-encoding:"].iter().any(|h| l.starts_with(h));
            assert!(ok || *l == format!("user-agent: modem-multiplexer/{}", env!("CARGO_PKG_VERSION")), "{l}");
        }
    }

    #[tokio::test]
    async fn looks_by_itself_only_while_on() {
        let _one = NET.lock().await;
        let (url, seen) = site("200 OK", "", &sign(&manifest("0.2.0", LINK), &KEY));
        let count = || seen.lock().unwrap().len();
        let ms = Duration::from_millis;
        // Off: never. Switched on: at once, not at the next turn.
        let u = Arc::new(updates(url.clone(), false));
        let task = tokio::spawn({ let u = u.clone(); async move { u.run_every(ms(20), Duration::from_secs(3600)).await } });
        tokio::time::sleep(ms(300)).await;
        assert_eq!(count(), 0);
        u.set_auto(true);
        until(|| u.status(true) != Value::Null).await;
        assert_eq!((count(), &u.status(true)["version"]), (1, &json!("0.2.0")));
        u.set_auto(true); // on already: nothing more
        tokio::time::sleep(ms(200)).await;
        assert_eq!(count(), 1);
        assert!(!task.is_finished());
        task.abort();
        // On: after the first wait, and again.
        let u = Arc::new(updates(url, true));
        let task = tokio::spawn(async move { u.run_every(ms(20), ms(20)).await });
        until(|| count() >= 3).await;
        assert!(count() >= 3);
        task.abort();
    }

    /// make-release.ps1 runs this on the file it made: would the program just built accept it?
    #[test]
    #[ignore = "needs MUX_VERSION_FILE (make-version-file.ps1 sets it)"]
    fn a_release_version_file() {
        let path = std::env::var("MUX_VERSION_FILE").expect("MUX_VERSION_FILE");
        let (m, v) = read_file(&std::fs::read_to_string(path).unwrap(), PUBLIC_KEY).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(Some(v), Version::parse(env!("CARGO_PKG_VERSION")), "{}", m.version);
    }
}
