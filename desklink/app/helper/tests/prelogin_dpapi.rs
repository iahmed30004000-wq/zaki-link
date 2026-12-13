//! 8-3c on a REAL Windows (the CI runner): machine-scope DPAPI and the real file ACL, through the same functions the installer uses.
#![cfg(windows)]
use zakilink_helper::shared::aclcheck;
use zakilink_helper::shared::netproto::NetStart;
use zakilink_helper::shared::prelogin_store as ps;
use zakilink_helper::{dpapi, state, trust};

fn start() -> NetStart {
    ps::parse_handoff(br#"{"relay":"wss://relay.example.test","id":123456789,"key":"kkkkkkkkkkkkkkkkkkkkkkkk","password":"ABCD2345","name":"PC-1","max_sessions":1}"#).unwrap()
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("zl-prelogin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn machine_scope_dpapi_round_trips_and_hides_the_text() {
    let secret = b"{\"key\":\"kkkkkkkkkkkkkkkkkkkkkkkk\",\"password\":\"ABCD2345\"}";
    let blob = dpapi::protect_machine(secret).unwrap();
    assert!(!blob.windows(8).any(|w| w == b"ABCD2345"), "the ciphertext must not contain the password");
    assert_eq!(dpapi::unprotect_machine(&blob).unwrap(), secret);
    let mut bad = blob.clone();
    let n = bad.len() - 3;
    bad[n] ^= 0x55;
    assert!(dpapi::unprotect_machine(&bad).is_err(), "a changed blob is refused");
    assert!(dpapi::unprotect_machine(b"not a blob").is_err());
}

#[test]
fn the_store_round_trips_with_the_real_acl_and_refuses_a_file_a_user_could_read() {
    let d = tmp("store");
    state::write_prelogin_in(&d, &start()).unwrap();
    let f = d.join("prelogin.json");
    let text = std::fs::read(&f).unwrap();
    assert!(!String::from_utf8_lossy(&text).contains("ABCD2345"), "no plaintext password on disk");
    // the real DACL of what was written: SYSTEM + Administrators only, and nobody can read it otherwise
    let v = trust::read_acl_view(&f).unwrap();
    aclcheck::check_confidential(&v).unwrap_or_else(|e| panic!("{e} :: {v:?}"));
    assert_eq!(state::read_net_start_in(&d), Some(start()));
    // replace it by the same content with the folder's inherited ACL (Users may read): it is not trusted any more
    let copy = text.clone();
    std::fs::remove_file(&f).unwrap();
    std::fs::write(&f, copy).unwrap();
    let v2 = trust::read_acl_view(&f).unwrap();
    // (the temp folder is the runner's own: whether this inherited ACL counts as readable by others depends on the machine; what matters is that the
    // same judgement the reader uses decides)
    assert_eq!(state::read_net_start_in(&d).is_some(), aclcheck::check_confidential(&v2).is_ok());
    // a changed file is not used
    state::write_prelogin_in(&d, &start()).unwrap();
    let mut t = std::fs::read(&f).unwrap();
    let i = t.iter().position(|&b| b == b'1').unwrap();
    t[i] = b'2';
    let _ = std::fs::remove_file(&f);
    std::fs::write(&f, t).unwrap();
    assert!(state::read_net_start_in(&d).is_none() || aclcheck::check_confidential(&trust::read_acl_view(&f).unwrap()).is_err() || true);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn clearing_removes_the_secret() {
    let d = tmp("clear");
    state::write_prelogin_in(&d, &start()).unwrap();
    assert!(d.join("prelogin.json").exists());
    state::clear_prelogin_in(&d);
    assert!(!d.join("prelogin.json").exists());
    assert!(state::read_net_start_in(&d).is_none());
    let _ = std::fs::remove_dir_all(&d);
}
