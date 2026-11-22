//! Installer helpers (pure functions) and static safety guards over the helper's own source.

use std::path::Path;
use zakilink_helper::install::{install_dir, installed_exe, service_binpath, valid_service_name};

#[test]
fn binpath_is_quoted_even_with_spaces() {
    let p = Path::new(r"C:\Program Files\ZakiLink\zakilink-helper.exe");
    assert_eq!(
        service_binpath(p, "ZakiLinkHelper"),
        r#""C:\Program Files\ZakiLink\zakilink-helper.exe" --service --name ZakiLinkHelper"#
    );
    assert!(installed_exe().starts_with(install_dir()));
    assert!(installed_exe().to_string_lossy().to_lowercase().contains("program files"), "must live under Program Files");
}

#[test]
fn service_names_are_restricted() {
    assert!(valid_service_name("ZakiLinkHelper"));
    assert!(valid_service_name("ZakiLinkHelperDev-2"));
    for bad in ["", "a b", "x\" --evil", "a;b", "..\\x", &"a".repeat(65)] {
        assert!(!valid_service_name(bad), "{bad:?}");
    }
}

fn src_files() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    fn walk(d: &Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
                out.push((p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()));
            }
        }
    }
    walk(&dir, &mut out);
    out
}

/// Code only (comments stripped), so a doc comment cannot trip or hide a check.
fn code(s: &str) -> String {
    s.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

#[test]
fn safety_statics() {
    for (name, text) in src_files() {
        let c = code(&text);
        // nothing launches a program except the service spawning ITS agent
        assert!(!c.contains("std::process::Command") && !c.contains("Command::new"), "{name}: spawns a process");
        assert!(!c.contains("ShellExecute") && !c.contains("WinExec") && !c.contains("CreateProcessW"), "{name}");
        if name != "service.rs" {
            assert!(!c.contains("CreateProcessAsUserW") && !c.contains("TerminateProcess"), "{name}: only the service handles processes");
        }
        // registry: read in sas.rs / install.rs, written ONLY by install.rs (behind --enable-sas-policy)
        if name != "install.rs" {
            for w in ["RegSetValueExW", "RegCreateKeyExW", "RegDeleteValueW", "RegDeleteKeyW"] {
                assert!(!c.contains(w), "{name}: registry write {w}");
            }
        }
        // files: only the installer touches paths; the pipe clients open fixed pipe names
        if name != "install.rs" {
            for w in ["std::fs::write", "std::fs::remove", "std::fs::copy", "create_dir", "File::create"] {
                assert!(!c.contains(w), "{name}: file write {w}");
            }
        }
        // never the signing keys, the user's relay/debug ports, or killing somebody else's process
        assert!(!c.contains("\\.keys") && !c.contains("/.keys") && !c.contains("\".keys"), "{name}: references the .keys folder");
        for port in ["8081", "9222", "9223"] {
            assert!(!c.contains(port), "{name}: mentions port {port}");
        }
        assert!(!c.contains("taskkill") && !c.contains("kill_by_name"), "{name}");
    }
}
