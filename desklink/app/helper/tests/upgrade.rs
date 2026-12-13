//! 8-2: the service upgrades ITSELF without a UAC window, but only to a file signed with the SERVICE's own key (not the app updater's), never to an older
//! release, only when the caller may ask (an elevated admin, or the interactive user in the unattended mode), never while a viewer is
//! driving the secure desktop, and never from a path that is not the helper itself. All pure logic: the Windows glue only reads the
//! file as the caller and swaps it in.
use zakilink_helper::shared::ctl::{CtlReq, PipeKind};
use zakilink_helper::shared::upgrade::{self, UpgradeError};

const EXE: &[u8] = include_bytes!("fixtures/signed-sample.exe");
const SIG: &str = include_str!("fixtures/signed-sample.exe.sig");
const PUB: &str = include_str!("fixtures/test-pubkey.txt");

#[test]
fn a_file_signed_by_the_key_verifies_and_reports_the_signing_time() {
    let v = upgrade::verify(EXE, SIG, PUB, "zakilink-helper.exe").unwrap();
    assert_eq!(v.timestamp, 1797174581);
}

#[test]
fn a_changed_byte_a_wrong_key_a_wrong_name_or_no_signature_is_refused() {
    let mut bad = EXE.to_vec();
    bad[1234] ^= 1;
    assert_eq!(upgrade::verify(&bad, SIG, PUB, "zakilink-helper.exe"), Err(UpgradeError::Bad));
    assert_eq!(upgrade::verify(&EXE[..EXE.len() - 1], SIG, PUB, "zakilink-helper.exe"), Err(UpgradeError::Bad));
    // the app updater's key did not sign this
    assert_eq!(upgrade::verify(EXE, SIG, &updater_pubkey(), "zakilink-helper.exe"), Err(UpgradeError::Bad));
    // signed for a different file name: a signature for the app installer is not a signature for the helper
    assert_eq!(upgrade::verify(EXE, SIG, PUB, "zakilink_0.10.1_x64-setup.exe"), Err(UpgradeError::WrongFile));
    assert_eq!(upgrade::verify(EXE, "", PUB, "zakilink-helper.exe"), Err(UpgradeError::NoSignature));
    assert_eq!(upgrade::verify(EXE, "   \n", PUB, "zakilink-helper.exe"), Err(UpgradeError::NoSignature));
    assert_eq!(upgrade::verify(EXE, "not a signature", PUB, "zakilink-helper.exe"), Err(UpgradeError::BadSignature));
    assert_eq!(upgrade::verify(EXE, SIG, "not a key", "zakilink-helper.exe"), Err(UpgradeError::BadKey));
    assert_eq!(upgrade::verify(&[], SIG, PUB, "zakilink-helper.exe"), Err(UpgradeError::Bad));
}

fn updater_pubkey() -> String {
    let conf = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../src-tauri/tauri.conf.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&conf).unwrap();
    v["plugins"]["updater"]["pubkey"].as_str().unwrap().to_string()
}

#[test]
fn the_service_has_its_own_key_never_the_app_updaters() {
    // the key that signs the app (and every installed app trusts) is NOT the key that lets SYSTEM replace itself
    if let Some(k) = upgrade::service_pubkey() {
        assert_ne!(k, updater_pubkey(), "the service key must be a different key from the app updater's");
        // and it is a real key
        assert!(upgrade::verify(EXE, SIG, k, "zakilink-helper.exe").is_err(), "the throw-away test key is never the service key");
    }
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/shared/upgrade.rs")).unwrap();
    assert!(!src.contains("UPDATER_PUBKEY"), "the updater key must not be used by the service");
}

#[test]
fn without_a_service_key_in_the_repo_nothing_is_ever_accepted() {
    // as shipped before the owner adds the key: no key = no self-upgrade (the button with UAC stays the way), whatever the file says
    if upgrade::service_pubkey().is_none() {
        assert_eq!(upgrade::verify_for_service(EXE, SIG), Err(UpgradeError::NoKey));
        assert_eq!(upgrade::UpgradeError::NoKey.code(), "no_key");
    } else {
        assert_eq!(upgrade::verify_for_service(EXE, SIG), Err(UpgradeError::Bad));
    }
    assert_eq!(upgrade::verify_for_service(EXE, ""), if upgrade::service_pubkey().is_none() { Err(UpgradeError::NoKey) } else { Err(UpgradeError::NoSignature) });
}

#[test]
fn the_key_file_is_read_strictly() {
    assert_eq!(upgrade::parse_pubkey_file(""), None);
    assert_eq!(upgrade::parse_pubkey_file("# not set yet\n\n   \n"), None);
    assert_eq!(upgrade::parse_pubkey_file("# the service's public key\r\nAAAA\r\n").as_deref(), Some("AAAA"));
    assert_eq!(upgrade::parse_pubkey_file("  BBBB  ").as_deref(), Some("BBBB"));
    // only the first line that is not a comment counts; anything with spaces inside is not a key
    assert_eq!(upgrade::parse_pubkey_file("CCCC\nDDDD").as_deref(), Some("CCCC"));
    assert_eq!(upgrade::parse_pubkey_file("not a key"), None);
}

#[test]
fn only_a_strictly_newer_signature_is_an_upgrade_never_the_same_or_an_older_release() {
    assert!(upgrade::is_newer(0, 1797174581), "an installed helper that was never signed accepts the first signed one");
    assert!(upgrade::is_newer(100, 101));
    assert!(!upgrade::is_newer(101, 101), "the same release again: nothing to do");
    assert!(!upgrade::is_newer(200, 101), "an OLD (maybe vulnerable) signed release is never put back");
    assert!(!upgrade::is_newer(0, 0), "an unsigned file is never newer");
}

#[test]
fn the_signing_time_of_a_signature_file_can_be_read_without_checking_it_for_the_apps_decision_to_offer() {
    assert_eq!(upgrade::sig_timestamp(SIG), Some(1797174581));
    assert_eq!(upgrade::sig_timestamp(""), None);
    assert_eq!(upgrade::sig_timestamp("garbage"), None);
}

#[test]
fn the_stored_signing_time_survives_junk() {
    assert_eq!(upgrade::parse_stored_ts(br#"{"ts":1797174581}"#), 1797174581);
    for junk in [&b""[..], b"{", b"[]", br#"{"ts":"x"}"#, br#"{"ts":-5}"#, &[0xff, 0xfe][..]] {
        assert_eq!(upgrade::parse_stored_ts(junk), 0, "{junk:?}");
    }
    assert_eq!(upgrade::parse_stored_ts(&vec![b' '; 100_000]), 0);
    assert_eq!(upgrade::stored_ts_json(42), r#"{"ts":42}"#);
}

#[test]
fn the_request_names_the_helper_exe_and_nothing_else() {
    let installed = r"C:\Program Files\Zaki Link Helper\zakilink-helper.exe";
    for ok in [
        r"C:\Users\ali\AppData\Local\Zaki Link\zakilink-helper.exe",
        r"D:\apps\ZAKILINK-HELPER.EXE",
        r"\\server\share\zakilink-helper.exe",
    ] {
        assert!(upgrade::exe_path_ok(ok, installed), "{ok}");
    }
    for bad in [
        "",
        "zakilink-helper.exe",                                  // not absolute
        r"..\zakilink-helper.exe",
        r"C:\a\..\b\zakilink-helper.exe",                       // no parent hops
        r"C:\a\notepad.exe",                                    // not the helper
        r"C:\a\zakilink-helper.exe.sig",                        // the signature is found next to it, never named
        r"C:\a\zakilink-helper.exe:evil",                       // alternate data stream
        r"C:\a\zakilink-helper.exe ",
        r"C:\Program Files\Zaki Link Helper\zakilink-helper.exe", // the installed file itself
        r"c:/program files/zaki link helper/zakilink-helper.exe",
        r"\\?\C:\a\zakilink-helper.exe",                         // device / extended paths
        r"\\.\pipe\x\zakilink-helper.exe",
    ] {
        assert!(!upgrade::exe_path_ok(bad, installed), "{bad}");
    }
    assert!(!upgrade::exe_path_ok(&format!(r"C:\{}\zakilink-helper.exe", "a".repeat(300)), installed), "too long");
}

#[test]
fn who_may_ask_and_when() {
    use upgrade::gate;
    // an elevated administrator on the admin pipe; a plain admin token is not enough
    assert_eq!(gate(PipeKind::Admin, true, false, false), Ok(()));
    assert_eq!(gate(PipeKind::Admin, false, true, false), Err("not_admin"));
    // the interactive user, only when the service was installed in the unattended mode
    assert_eq!(gate(PipeKind::User, false, true, false), Ok(()));
    assert_eq!(gate(PipeKind::User, false, false, false), Err("unattended_off"));
    // never while somebody is driving the secure desktop: it would cut them off
    assert_eq!(gate(PipeKind::Admin, true, false, true), Err("busy"));
    assert_eq!(gate(PipeKind::User, false, true, true), Err("busy"));
}

#[test]
fn the_wire_request_is_closed() {
    use zakilink_helper::shared::ctl::parse_req;
    let ok = parse_req(br#"{"op":"upgrade","exe":"C:\\a\\zakilink-helper.exe"}"#).unwrap();
    assert_eq!(ok, CtlReq::Upgrade { exe: r"C:\a\zakilink-helper.exe".into() });
    for bad in [
        &br#"{"op":"upgrade"}"#[..],
        br#"{"op":"upgrade","exe":5}"#,
        br#"{"op":"upgrade","exe":"x","sig":"y"}"#,
        br#"{"op":"upgrade","exe":"x","bytes":"AAAA"}"#,
    ] {
        assert!(parse_req(bad).is_err(), "{}", String::from_utf8_lossy(bad));
    }
}

#[test]
fn swapping_in_the_new_file_keeps_the_old_one_aside_and_undoes_itself_when_it_cannot_finish() {
    let d = std::env::temp_dir().join(format!("zl-swap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let exe = d.join("zakilink-helper.exe");
    std::fs::write(&exe, b"OLD").unwrap();
    std::fs::write(d.join("zakilink-helper.exe.removed"), b"ANCIENT").unwrap();
    upgrade::swap_in(&d, "zakilink-helper.exe", b"NEW").unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"NEW");
    assert_eq!(std::fs::read(d.join("zakilink-helper.exe.removed")).unwrap(), b"OLD", "the previous file is kept aside (a running exe can be renamed, not deleted)");
    assert!(!d.join("zakilink-helper.exe.new").exists(), "no half-written file is left behind");
    // the folder is gone / unwritable: nothing changes and the error is returned
    assert!(upgrade::swap_in(&d.join("nope"), "zakilink-helper.exe", b"X").is_err());
    assert_eq!(std::fs::read(&exe).unwrap(), b"NEW");
    // a file name with a path in it is refused
    assert!(upgrade::swap_in(&d, r"..\evil.exe", b"X").is_err());
    assert!(upgrade::swap_in(&d, "sub/x.exe", b"X").is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn size_limits() {
    assert!(upgrade::MAX_EXE >= 2 * 1024 * 1024 && upgrade::MAX_EXE <= 32 * 1024 * 1024);
    assert!(upgrade::MAX_SIG <= 8 * 1024);
}
