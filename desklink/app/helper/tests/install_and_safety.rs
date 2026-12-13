//! Installer helpers (pure functions) and static safety guards over the helper's own source.

use std::path::Path;
use zakilink_helper::install::{install_dir, installed_exe, service_binpath, valid_service_name};

#[test]
fn binpath_is_quoted_even_with_spaces() {
    let p = Path::new(r"C:\Program Files\Zaki Link Helper\zakilink-helper.exe");
    assert_eq!(
        service_binpath(p, "ZakiLinkHelper"),
        r#""C:\Program Files\Zaki Link Helper\zakilink-helper.exe" --service --name ZakiLinkHelper"#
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
        // (netproc.rs is the service's own supervisor of the separate net process, 8-3b: LocalService token, job object)
        if name != "service.rs" && name != "netproc.rs" {
            assert!(!c.contains("CreateProcessAsUserW") && !c.contains("TerminateProcess"), "{name}: only the service handles processes");
        }
        // nothing in the helper may launch the app, a shell, or elevate by itself
        assert!(!c.contains("\"runas\"") && !c.contains("\"open\""), "{name}");
        // registry: read in sas.rs / install.rs, written ONLY by install.rs (behind --enable-sas-policy)
        if name != "install.rs" {
            for w in ["RegSetValueExW", "RegCreateKeyExW", "RegDeleteValueW", "RegDeleteKeyW"] {
                assert!(!c.contains(w), "{name}: registry write {w}");
            }
        }
        // files: only the installer and the machine-wide state module touch paths (state.rs: the
        // admin-only ProgramData config/status); the pipe clients open fixed pipe names
        // (upgrade.rs: replacing the helper's own exe beside itself after the signature check, `swap_in`, tested in tests/upgrade.rs)
        if name != "install.rs" && name != "state.rs" && name != "upgrade.rs" {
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

#[test]
fn only_the_installer_may_write_the_machine_wide_config() {
    // config.json (the unattended switch) is written by write_config, which only install.rs calls;
    // the service reads it through read_config_trusted (ACL-checked) and writes only status.json
    for (name, text) in src_files() {
        let c = code(&text);
        // (upgrade.rs: replacing the helper's own exe beside itself after the signature check, `swap_in`, tested in tests/upgrade.rs)
        if name != "install.rs" && name != "state.rs" && name != "upgrade.rs" {
            assert!(!c.contains("write_config("), "{name} must not write the machine config");
        }
        if name == "service.rs" {
            assert!(c.contains("read_config_trusted"), "the service must read the config through the ACL-checked reader");
            assert!(!c.contains("config_path"), "the service must not touch config.json directly");
        }
    }
}

#[test]
fn the_service_refuses_untrusted_locations_and_starts_disarmed() {
    let svc = src_files().into_iter().find(|(n, _)| n == "service.rs").unwrap().1;
    let c = code(&svc);
    assert!(c.contains("verify_trusted_location"), "service must verify its own location");
    assert!(c.contains("ArmState::new()"), "arming state starts empty");
    // the agent is only ever spawned from the supervisor, and only for an armed window
    let spawns = c.matches("spawn_agent(").count();
    assert_eq!(spawns, 2, "one definition + one call site");
    assert!(c.contains("--expires-secs"), "the agent always gets an expiry");
}

fn run(args: &[&str]) -> (i32, String, String) {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_zakilink-helper")).args(args).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn only_the_first_argument_selects_a_mode() {
    // a mode flag anywhere else is just an unknown option: it must NOT run that mode
    let (code, out, _) = run(&["--bogus-mode", "--install-service", "--dry-run"]);
    assert_eq!(code, 2, "unknown first argument = usage");
    assert!(!out.contains("install plan"), "a later --install-service must not be dispatched: {out}");
    let (code, out, _) = run(&["--version", "--uninstall-service", "--dry-run"]);
    assert_eq!(code, 0);
    assert!(!out.contains("uninstall plan"), "{out}");
    // the real mode still works as the first argument
    let (code, out, _) = run(&["--install-service", "--dry-run"]);
    assert_eq!(code, 0);
    assert!(out.contains("install plan"), "{out}");
}

#[test]
fn a_client_image_that_is_a_flag_name_never_reaches_a_mode() {
    for bad in ["--client-image=--uninstall-service", "--client-image=--install-service", "--client-image=relative.exe", "--nonce=--arm", "--nonce=xyz"] {
        let (code, _, err) = run(&["--session-helper", "--user-sid", "S-1-5-21-1-2-3-4", "--expires-secs", "5", bad]);
        assert_eq!(code, 1, "{bad}: {err}");
        assert!(err.contains("bad --client-image or --nonce"), "{bad}: {err}");
    }
    // --arm validates before it ever talks to the service
    let (code, _, err) = run(&["--arm", "5", "--client-image=--uninstall-service"]);
    assert_eq!(code, 2, "{err}");
}

#[test]
fn the_installer_pins_the_exe_it_installs_by_sha256() {
    let (code, out, _) = run(&["--install-service", "--dry-run", &format!("--expect-sha256={}", "ab".repeat(32))]);
    assert_eq!(code, 0);
    assert!(out.contains("SHA-256"), "{out}");
}
