//! The About page's Disclaimer, Licence and Third-party notices buttons: find `DISCLAIMER.txt`,
//! `LICENSE` or `THIRD-PARTY-NOTICES.txt` and read it, with the checks a hand-edited text file needs (missing, unreadable, empty, too big, not
//! UTF-8).
//!
//! The file is read each time it is asked for, so an edited file shows without a rebuild.

use std::path::{Path, PathBuf};

/// The files the About page shows: (the name in its URL, the file's name).
pub const FILES: &[(&str, &str)] =
    &[("disclaimer", "DISCLAIMER.txt"), ("license", "LICENSE"), ("notices", "THIRD-PARTY-NOTICES.txt")];

/// The file for a name in the URL (`disclaimer`, `license`).
pub fn file_name(which: &str) -> Option<&'static str> {
    FILES.iter().find(|f| f.0 == which).map(|f| f.1)
}

/// The notices are about 500 KB (223 libraries' licences); anything far bigger is the wrong file.
pub const MAX_BYTES: u64 = 1024 * 1024;

/// Where to look, in order: next to the program (a release zip), the folders above it (the
/// source folder, for `target\release\modem-mux.exe`), next to the configuration file, and the
/// current folder. Each folder once.
pub fn candidates(exe: Option<&Path>, config: &Path, name: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = exe.and_then(Path::parent) {
        dirs.extend(dir.ancestors().take(3).map(Path::to_path_buf));
    }
    let config = std::path::absolute(config).unwrap_or_else(|_| config.to_path_buf());
    if let Some(dir) = config.parent() {
        dirs.push(dir.to_path_buf());
    }
    if let Ok(dir) = std::env::current_dir() {
        dirs.push(dir);
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs.into_iter().filter(|d| !d.as_os_str().is_empty()) {
        let f = d.join(name);
        let key = f.to_string_lossy().to_ascii_lowercase();
        if !out.iter().any(|o| o.to_string_lossy().to_ascii_lowercase() == key) {
            out.push(f);
        }
    }
    out
}

/// The first of `places` that exists, read and checked: its path and text. The error says
/// what is wrong and what to do, in words for the page.
pub fn read(places: &[PathBuf]) -> Result<(PathBuf, String), String> {
    let Some(path) = places.iter().find(|p| p.exists()) else {
        let list: Vec<String> = places.iter().map(|p| p.display().to_string()).collect();
        let name = places.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return Err(format!("{name} was not found. Looked for it in: {}. Put it next to modem-mux.exe.", list.join("; ")));
    };
    let shown = path.display();
    let meta = std::fs::metadata(path).map_err(|e| format!("{shown} can't be read: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{shown} is not a file"));
    }
    if meta.len() > MAX_BYTES {
        return Err(format!(
            "{shown} is {} KB, more than the {} KB this file should need: is it the right file?",
            meta.len() / 1024,
            MAX_BYTES / 1024
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{shown} can't be read: {e}"))?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes); // a UTF-8 byte-order mark
    let text = std::str::from_utf8(bytes).map_err(|e| {
        format!(
            "{shown} is not UTF-8 text (bad byte at position {}). Save it as UTF-8 (in Vim: :set fileencoding=utf-8 then :w).",
            e.valid_up_to()
        )
    })?;
    if text.contains('\0') {
        return Err(format!("{shown} has NUL bytes in it: it isn't a text file (or was saved as UTF-16; save it as UTF-8)"));
    }
    let text = text.replace("\r\n", "\n");
    if text.trim().is_empty() {
        return Err(format!("{shown} is empty"));
    }
    Ok((path.clone(), text))
}

/// The user guide the About page links to, made by utils-docs/make-user-guide-pdf.py.
pub const GUIDE_NAME: &str = "user-guide.pdf";
/// The guide is about 300 KB; anything far bigger is the wrong file.
pub const GUIDE_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Where to look for the user guide: the same places as the text files, each also with a
/// `docs` folder (where the source tree keeps it).
pub fn guide_candidates(exe: Option<&Path>, config: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for f in candidates(exe, config, GUIDE_NAME) {
        let in_docs = f.parent().map(|d| d.join("docs").join(GUIDE_NAME));
        out.push(f);
        out.extend(in_docs);
    }
    out
}

/// Read the user guide: the first of `places` that exists, checked to be a PDF of sane size.
pub fn read_pdf(places: &[PathBuf]) -> Result<(PathBuf, Vec<u8>), String> {
    let Some(path) = places.iter().find(|p| p.exists()) else {
        let list: Vec<String> = places.iter().map(|p| p.display().to_string()).collect();
        return Err(format!(
            "{GUIDE_NAME} was not found. Looked for it in: {}. Put it next to modem-mux.exe, or make it with python utils-docs/make-user-guide-pdf.py.",
            list.join("; ")
        ));
    };
    let shown = path.display();
    let meta = std::fs::metadata(path).map_err(|e| format!("{shown} can't be read: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{shown} is not a file"));
    }
    if meta.len() == 0 {
        return Err(format!("{shown} is empty"));
    }
    if meta.len() > GUIDE_MAX_BYTES {
        return Err(format!("{shown} is {} MB, more than a user guide should be: is it the right file?", meta.len() >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{shown} can't be read: {e}"))?;
    if !bytes.starts_with(b"%PDF-") {
        return Err(format!("{shown} is not a PDF file (it doesn't start with %PDF-)"));
    }
    Ok((path.clone(), bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    const FILE_NAME: &str = "DISCLAIMER.txt";

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mux-about-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_the_first_one_there() {
        let (a, b) = (dir("a"), dir("b"));
        std::fs::write(b.join(FILE_NAME), "\u{feff}NO WARRANTY\r\n§ 97.221(b) — ok\r\n").unwrap();
        let (path, text) = read(&[a.join(FILE_NAME), b.join(FILE_NAME)]).unwrap();
        assert_eq!(path, b.join(FILE_NAME));
        assert_eq!(text, "NO WARRANTY\n§ 97.221(b) — ok\n", "BOM dropped, CRLF made LF, UTF-8 kept");
    }

    #[test]
    fn says_what_is_wrong() {
        let d = dir("bad");
        let f = d.join(FILE_NAME);
        let e = read(&[f.clone()]).unwrap_err();
        assert!(e.contains("not found") && e.contains(&d.display().to_string()), "{e}");
        std::fs::write(&f, " \r\n\n").unwrap();
        assert!(read(&[f.clone()]).unwrap_err().contains("empty"));
        std::fs::write(&f, b"caf\xe9 latin-1").unwrap();
        assert!(read(&[f.clone()]).unwrap_err().contains("not UTF-8"));
        std::fs::write(&f, b"N\0O\0").unwrap();
        assert!(read(&[f.clone()]).unwrap_err().contains("NUL"));
        std::fs::write(&f, vec![b'x'; MAX_BYTES as usize + 1]).unwrap();
        assert!(read(&[f.clone()]).unwrap_err().contains("KB"));
        std::fs::remove_file(&f).unwrap();
        std::fs::create_dir(&f).unwrap();
        assert!(read(&[f]).unwrap_err().contains("not a file"));
    }

    #[test]
    fn looks_beside_the_program_then_above_it_then_the_config() {
        let exe = Path::new(r"C:\src\mux\target\release\modem-mux.exe");
        let c = candidates(Some(exe), Path::new(r"C:\cfg\mux.toml"), FILE_NAME);
        let want: Vec<PathBuf> = [r"C:\src\mux\target\release", r"C:\src\mux\target", r"C:\src\mux", r"C:\cfg"]
            .iter()
            .map(|d| Path::new(d).join(FILE_NAME))
            .collect();
        assert_eq!(&c[..4], &want[..]);
        // The same folder twice is looked in once.
        let c = candidates(Some(Path::new(r"C:\cfg\modem-mux.exe")), Path::new(r"C:\cfg\mux.toml"), "LICENSE");
        assert_eq!(c.iter().filter(|p| p.starts_with(r"C:\cfg")).count(), 1);
        assert!(c.iter().all(|p| p.ends_with("LICENSE")));
    }

    #[test]
    fn the_files_in_the_source_folder_are_good() {
        // The copies that ship: both must pass the checks the page applies.
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for (which, name) in FILES {
            assert_eq!(file_name(which), Some(*name));
            let (_, text) = read(&[root.join(name)]).unwrap_or_else(|e| panic!("{e}"));
            assert!(text.len() > 500, "{name}");
        }
        assert!(read(&[root.join("LICENSE")]).unwrap().1.starts_with("MIT License"));
        assert_eq!(file_name("../Cargo.toml"), None);
    }

    #[test]
    fn the_notices_list_every_direct_dependency() {
        // Stale if a dependency was added without running utils-licenses/make-third-party-notices.py.
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        let (_, notices) = read(&[root.join("THIRD-PARTY-NOTICES.txt")]).unwrap();
        let deps = manifest.split("[dependencies]").nth(1).unwrap().split("\n[").next().unwrap();
        let names: Vec<&str> = deps
            .lines()
            .filter_map(|l| l.split('=').next().map(str::trim))
            .filter(|n| !n.is_empty() && !n.starts_with('#'))
            .collect();
        assert!(names.len() >= 5, "{names:?}");
        for n in names {
            assert!(
                notices.lines().any(|l| l.starts_with(&format!("{n} "))),
                "{n} is not in THIRD-PARTY-NOTICES.txt: run python utils-licenses/make-third-party-notices.py"
            );
        }
    }

    #[test]
    fn the_user_guide_pdf_is_found_and_checked() {
        let (a, b) = (dir("ga"), dir("gb"));
        std::fs::create_dir_all(b.join("docs")).unwrap();
        let c = guide_candidates(Some(&b.join("modem-mux.exe")), &b.join("mux.toml"));
        assert_eq!(c[0], b.join(GUIDE_NAME));
        assert_eq!(c[1], b.join("docs").join(GUIDE_NAME), "the source tree's docs folder is tried too");
        let missing = read_pdf(&[a.join(GUIDE_NAME)]).unwrap_err();
        assert!(missing.contains("was not found") && missing.contains("make-user-guide-pdf"), "{missing}");
        std::fs::write(a.join(GUIDE_NAME), "").unwrap();
        assert!(read_pdf(&[a.join(GUIDE_NAME)]).unwrap_err().contains("empty"));
        std::fs::write(a.join(GUIDE_NAME), "<html>not a pdf</html>").unwrap();
        assert!(read_pdf(&[a.join(GUIDE_NAME)]).unwrap_err().contains("not a PDF"));
        std::fs::create_dir_all(a.join("d.pdf")).unwrap();
        assert!(read_pdf(&[a.join("d.pdf")]).unwrap_err().contains("not a file"));
        std::fs::write(b.join("docs").join(GUIDE_NAME), b"%PDF-1.7 ok").unwrap();
        let (path, bytes) = read_pdf(&c).unwrap();
        assert_eq!(path, b.join("docs").join(GUIDE_NAME));
        assert!(bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn the_shipped_user_guide_is_a_pdf() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let (_, bytes) = read_pdf(&[root.join("docs").join(GUIDE_NAME)]).unwrap_or_else(|e| panic!("{e}"));
        assert!(bytes.len() > 10_000);
    }
}
