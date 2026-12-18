//! Where received files land. By default `Downloads\ZakiLink`; the person can pick another parent folder in the
//! settings and then everything goes to `<picked>\ZakiLink` (files, `Clipboard` sets, screenshots, diagnostics).
//!
//! The webview never names a path: the folder dialog is opened by Rust (`recv_dir_pick` in main.rs), the choice is
//! checked here and stored as one line of text in the app's config folder, and every command that writes a received
//! file asks `resolve` for the base. A chosen folder that cannot be written to any more (unplugged drive, deleted,
//! permissions) silently falls back to the default, so a transfer never fails just because the choice went stale.
//!
//! Pure std on purpose: the decisions here are unit-tested without the rest of the app.

use std::path::{Component, Path, PathBuf};

/// The name of the one-line file (inside the app's config folder) that holds the chosen parent folder.
pub const FILE_NAME: &str = "recv_dir";
/// The folder we always create inside the base (kept so the sweep / reveal / remove checks stay the same as before).
pub const SUB: &str = "ZakiLink";

/// Longest path we keep (a Windows path limit with room for the file names below it).
const MAX_PATH_CHARS: usize = 200;

/// Is `p` an acceptable place to ask for files? Absolute, no `..`, not too long, an existing folder.
pub fn check_choice(p: &Path) -> Result<(), &'static str> {
    if p.to_str().is_none() {
        return Err("unusable");
    }
    if p.as_os_str().is_empty() || !p.is_absolute() {
        return Err("unusable");
    }
    if p.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return Err("unusable");
    }
    if p.to_string_lossy().chars().count() > MAX_PATH_CHARS {
        return Err("long");
    }
    // the app writes the received files; a folder that is not a real directory (a file, a missing path) is not a choice
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => Ok(()),
        _ => Err("unusable"),
    }
}

/// Can we create `<base>\ZakiLink` and a file in it right now? (a probe file that is removed straight away)
pub fn writable(base: &Path) -> bool {
    let zl = base.join(SUB);
    if std::fs::create_dir_all(&zl).is_err() {
        return false;
    }
    let probe = zl.join(format!(".zl-probe-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// What the settings page shows.
#[derive(serde::Serialize, Debug, PartialEq, Eq)]
pub struct Info {
    /// The full folder the next received file goes to (`<base>\ZakiLink`).
    pub path: String,
    /// A folder was chosen by the person (and is usable now).
    pub custom: bool,
    /// A folder was chosen but cannot be used now, so the default is in force.
    pub fallback: bool,
}

/// The base folder to use: the chosen one when it is valid and `usable`, else `default`.
/// `usable` is `writable` in the app and a stub in the tests. The second value says which one was taken:
/// `Some(true)` = the chosen folder, `Some(false)` = a chosen folder that is stale (default used), `None` = nothing chosen.
pub fn resolve(custom: Option<&Path>, default: &Path, usable: impl Fn(&Path) -> bool) -> (PathBuf, Option<bool>) {
    match custom {
        None => (default.to_path_buf(), None),
        Some(c) if check_choice(c).is_ok() && usable(c) => (c.to_path_buf(), Some(true)),
        Some(_) => (default.to_path_buf(), Some(false)),
    }
}

pub fn info(custom: Option<&Path>, default: &Path, usable: impl Fn(&Path) -> bool) -> Info {
    let (base, which) = resolve(custom, default, usable);
    Info { path: base.join(SUB).to_string_lossy().into_owned(), custom: which == Some(true), fallback: which == Some(false) }
}

/// The stored choice (one line, trimmed). None when nothing is stored or the file is empty / unreadable.
pub fn load(file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let line = text.lines().next()?.trim();
    if line.is_empty() { None } else { Some(PathBuf::from(line)) }
}

/// Stores a choice that already passed `check_choice` (the caller checks). Written to a side file first, then renamed.
pub fn save(file: &Path, p: &Path) -> Result<(), String> {
    check_choice(p).map_err(|e| e.to_string())?;
    let text = p.to_str().ok_or("unusable")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

/// Back to the default.
pub fn clear(file: &Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// May "show in folder" open `p`? Only inside one of our `ZakiLink` folders (the current one or the default),
/// and never through a `..` step.
pub fn reveal_allowed(p: &Path, roots: &[PathBuf]) -> bool {
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    roots.iter().any(|r| p.starts_with(r.join(SUB)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("zl-recvdir-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn nothing_chosen_means_the_default() {
        let dl = scratch("dl");
        let (b, which) = resolve(None, &dl, |_| true);
        assert_eq!((b, which), (dl.clone(), None));
        let i = info(None, &dl, |_| true);
        assert_eq!(i, Info { path: dl.join("ZakiLink").to_string_lossy().into_owned(), custom: false, fallback: false });
    }

    #[test]
    fn a_usable_choice_wins() {
        let dl = scratch("dl");
        let mine = scratch("mine");
        let (b, which) = resolve(Some(&mine), &dl, |_| true);
        assert_eq!((b.as_path(), which), (mine.as_path(), Some(true)));
        let i = info(Some(&mine), &dl, |_| true);
        assert!(i.custom && !i.fallback);
        assert_eq!(i.path, mine.join("ZakiLink").to_string_lossy());
    }

    #[test]
    fn a_stale_choice_falls_back_to_the_default() {
        let dl = scratch("dl");
        // not writable any more
        let mine = scratch("stale");
        let (b, which) = resolve(Some(&mine), &dl, |_| false);
        assert_eq!((b.as_path(), which), (dl.as_path(), Some(false)));
        assert!(info(Some(&mine), &dl, |_| false).fallback);
        // gone altogether
        let gone = mine.join("not-there");
        let (b, which) = resolve(Some(&gone), &dl, |_| true);
        assert_eq!((b.as_path(), which), (dl.as_path(), Some(false)));
    }

    #[test]
    fn check_choice_rules() {
        let d = scratch("rules");
        assert_eq!(check_choice(&d), Ok(()));
        assert_eq!(check_choice(Path::new("")), Err("unusable"));
        assert_eq!(check_choice(Path::new("relative/dir")), Err("unusable"));
        assert_eq!(check_choice(&d.join("..").join(d.file_name().unwrap())), Err("unusable"), "a `..` step is refused");
        assert_eq!(check_choice(&d.join("missing")), Err("unusable"));
        let f = d.join("a-file.txt");
        std::fs::write(&f, b"x").unwrap();
        assert_eq!(check_choice(&f), Err("unusable"), "a file is not a folder");
        let long = d.join("x".repeat(MAX_PATH_CHARS));
        assert_eq!(check_choice(&long), Err("long"));
    }

    #[test]
    fn writable_creates_the_subfolder_and_leaves_no_probe() {
        let d = scratch("w");
        assert!(writable(&d));
        let left: Vec<_> = std::fs::read_dir(d.join("ZakiLink")).unwrap().flatten().collect();
        assert!(left.is_empty(), "the probe file is removed");
        // a file where the folder would be: not writable
        let d2 = scratch("w2");
        std::fs::write(d2.join("ZakiLink"), b"x").unwrap();
        assert!(!writable(&d2));
    }

    #[test]
    fn save_load_clear_roundtrip() {
        let cfg = scratch("cfg").join("recv_dir");
        let mine = scratch("mine");
        assert_eq!(load(&cfg), None, "nothing stored yet");
        save(&cfg, &mine).unwrap();
        assert_eq!(load(&cfg), Some(mine.clone()));
        assert!(!cfg.with_extension("tmp").exists(), "no side file is left");
        // an unusable path is not stored, and the previous choice stays
        assert!(save(&cfg, Path::new("relative")).is_err());
        assert_eq!(load(&cfg), Some(mine));
        clear(&cfg).unwrap();
        assert_eq!(load(&cfg), None);
        clear(&cfg).unwrap();   // clearing twice is fine
    }

    #[test]
    fn an_empty_or_blank_file_is_no_choice() {
        let cfg = scratch("blank").join("recv_dir");
        std::fs::write(&cfg, "  \n").unwrap();
        assert_eq!(load(&cfg), None);
        std::fs::write(&cfg, "").unwrap();
        assert_eq!(load(&cfg), None);
    }

    #[test]
    fn reveal_stays_inside_our_folders() {
        let dl = PathBuf::from(if cfg!(windows) { r"C:\Users\x\Downloads" } else { "/home/x/Downloads" });
        let mine = PathBuf::from(if cfg!(windows) { r"D:\Inbox" } else { "/mnt/inbox" });
        let roots = [mine.clone(), dl.clone()];
        assert!(reveal_allowed(&dl.join("ZakiLink").join("a.txt"), &roots), "the default stays revealable after a change");
        assert!(reveal_allowed(&mine.join("ZakiLink").join("Clipboard").join("b"), &roots));
        assert!(!reveal_allowed(&mine.join("other.txt"), &roots));
        assert!(!reveal_allowed(&mine.join("ZakiLink").join("..").join("secret"), &roots), "no `..` escape");
        assert!(!reveal_allowed(&mine.join("ZakiLinkX").join("a"), &roots), "a sibling with the same prefix is outside");
    }
}
