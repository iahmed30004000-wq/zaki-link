//! 8-3c: where the pre-login host's id / key / password live. Machine-wide in ProgramData, the secret encrypted with machine-scope DPAPI,
//! the file readable ONLY by SYSTEM and Administrators (machine-scope DPAPI alone would let any local user decrypt it), written only by the
//! elevated helper from a hand-over file the app prepares, removed with the service mode. This is the pure part (formats, limits, rules);
//! the real DPAPI + real ACL part is tests/prelogin_dpapi.rs (Windows).
use zakilink_helper::shared::aclcheck::{self, Ace, AclView};
use zakilink_helper::shared::netproto::NetStart;
use zakilink_helper::shared::prelogin_store as ps;

const HANDOFF: &str = r#"{"relay":"wss://relay.example.test","id":123456789,"key":"kkkkkkkkkkkkkkkkkkkkkkkk","password":"ABCD2345","name":"PC-1","max_sessions":1}"#;

fn start() -> NetStart {
    ps::parse_handoff(HANDOFF.as_bytes()).unwrap()
}

#[test]
fn the_hand_over_is_the_start_message_without_the_op_and_nothing_else() {
    let s = start();
    assert_eq!((s.id, s.max_sessions, s.name.as_str()), (123456789, 1, "PC-1"));
    for bad in [
        r#"{"op":"start","relay":"wss://relay.example.test","id":123456789,"key":"kkkkkkkkkkkkkkkkkkkkkkkk","password":"ABCD2345","name":"PC-1","max_sessions":1}"#,
        &HANDOFF.replace("}", r#","exe":"x"}"#),
        &HANDOFF.replace("ABCD2345", "ABC"),
        &HANDOFF.replace("wss://", "http://"),
        &HANDOFF.replace("123456789", "5"),
        &HANDOFF.replace(r#""max_sessions":1"#, r#""max_sessions":99"#),
        "", "[]", "null", "{}", "not json",
        &format!("{} {}", HANDOFF, " ".repeat(5000)),
    ] {
        assert!(ps::parse_handoff(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn the_store_file_keeps_the_secret_only_inside_the_encrypted_blob() {
    let s = start();
    let secret = ps::secret_json(&s);
    assert!(String::from_utf8_lossy(&secret).contains("ABCD2345"));
    let file = ps::StoreFile::new(&s, "QUJD".into()); // pretend ciphertext
    let text = String::from_utf8(ps::encode_store(&file)).unwrap();
    assert!(!text.contains("ABCD2345") && !text.contains("kkkkkkkk"), "{text}");
    assert!(text.contains("wss://relay.example.test") && text.contains("123456789"), "the address and id are not secret and stay readable");
    // and back
    let back = ps::parse_store(text.as_bytes()).unwrap();
    assert_eq!(back, file);
    assert_eq!(ps::assemble(&back, &secret), Some(s));
}

#[test]
fn a_store_file_or_secret_that_was_changed_is_not_used() {
    let s = start();
    let file = ps::StoreFile::new(&s, "QUJD".into());
    let text = String::from_utf8(ps::encode_store(&file)).unwrap();
    for bad in [
        text.replace(r#""v":1"#, r#""v":2"#),
        text.replace('}', r#","x":1}"#),
        text.replace("wss://relay.example.test", "http://relay.example.test"),
        text.replace("123456789", "5"),
        String::new(),
        "{}".into(),
        format!("{text}{}", " ".repeat(9000)),
    ] {
        assert!(ps::parse_store(bad.as_bytes()).is_err(), "{bad}");
    }
    // a secret that is not exactly {key, password}, or with a short password, is refused
    for bad in [br#"{"key":"kkkkkkkkkkkkkkkkkkkkkkkk"}"#.to_vec(), br#"{"key":"kkkkkkkkkkkkkkkkkkkkkkkk","password":"A"}"#.to_vec(), br#"{"key":"k","password":"ABCD2345"}"#.to_vec(), b"x".to_vec(), vec![b'{'; 5000]] {
        assert_eq!(ps::assemble(&file, &bad), None);
    }
    assert_eq!(ps::assemble(&file, br#"{"key":"kkkkkkkkkkkkkkkkkkkkkkkk","password":"ABCD2345","x":1}"#), None);
}

#[test]
fn nothing_prints_the_secret() {
    let t = format!("{:?}", start());
    assert!(!t.contains("ABCD2345") && !t.contains("kkkkkkkk"));
}

#[test]
fn the_file_is_for_system_and_administrators_only() {
    assert!(ps::STORE_SDDL.starts_with("O:BAD:P"), "owned by Administrators, protected: nothing inherited from the folder (which Users may read)");
    let sids: Vec<&str> = ps::STORE_SDDL.split('(').skip(1).map(|a| a.trim_end_matches(')').rsplit(';').next().unwrap()).collect();
    assert_eq!(sids, ["SY", "BA"]);
}

fn ace(sid: &str, mask: u32) -> Ace {
    Ace { sid: sid.into(), allow: true, mask }
}
fn view(owner: &str, aces: Vec<Ace>) -> AclView {
    AclView { owner: owner.into(), has_dacl: true, aces, unknown_ace: false }
}

#[test]
fn the_confidentiality_check_refuses_anything_a_normal_user_could_read() {
    const FULL: u32 = 0x1F01FF;
    const READ: u32 = 0x120089;
    let ok = view(aclcheck::SID_ADMINS, vec![ace(aclcheck::SID_SYSTEM, FULL), ace(aclcheck::SID_ADMINS, FULL)]);
    assert!(aclcheck::check_confidential(&ok).is_ok());
    // the data folder's own default (Users read) is NOT enough for the secret
    let users_read = view(aclcheck::SID_ADMINS, vec![ace(aclcheck::SID_SYSTEM, FULL), ace(aclcheck::SID_ADMINS, FULL), ace("S-1-5-32-545", READ)]);
    assert!(aclcheck::check_confidential(&users_read).is_err());
    for sid in ["S-1-1-0", "S-1-5-11", "S-1-5-32-545", "S-1-5-19", "S-1-5-21-1-2-3-1001"] {
        for mask in [READ, 0x1, 0x8000_0000, 0x1000_0000, FULL] {
            let v = view(aclcheck::SID_ADMINS, vec![ace(aclcheck::SID_SYSTEM, FULL), ace(sid, mask)]);
            assert!(aclcheck::check_confidential(&v).is_err(), "{sid} {mask:#x}");
        }
    }
    // also what the admin-only (write) check already refused
    let mut v = ok.clone();
    v.has_dacl = false;
    assert!(aclcheck::check_confidential(&v).is_err());
    let mut v = ok.clone();
    v.unknown_ace = true;
    assert!(aclcheck::check_confidential(&v).is_err());
    assert!(aclcheck::check_confidential(&view("S-1-5-21-1-2-3-1001", vec![ace(aclcheck::SID_SYSTEM, FULL)])).is_err(), "a user as the owner can change the file's rights");
    // a deny entry never grants
    let mut v = ok;
    v.aces.push(Ace { sid: "S-1-5-32-545".into(), allow: false, mask: READ });
    assert!(aclcheck::check_confidential(&v).is_ok());
}

#[test]
fn the_hand_over_file_must_be_the_one_the_app_makes_in_the_users_own_folder() {
    let lad = r"C:\Users\Sami\AppData\Local";
    let good = r"C:\Users\Sami\AppData\Local\ZakiLink\prelogin-handoff.json";
    assert!(ps::handoff_path_ok(good, lad));
    assert!(ps::handoff_path_ok(&good.replace('\\', "/"), lad));
    assert!(ps::handoff_path_ok(&good.to_uppercase(), lad));
    for bad in [
        r"C:\Windows\System32\config\SAM",
        r"C:\Users\Sami\AppData\Local\ZakiLink\other.json",
        r"C:\Users\Sami\AppData\Local\ZakiLink\..\..\x\prelogin-handoff.json",
        r"C:\Users\Other\AppData\Local\ZakiLink\prelogin-handoff.json",
        r"C:\Users\Sami\AppData\Local\ZakiLink\sub\prelogin-handoff.json",
        r"\\?\C:\Users\Sami\AppData\Local\ZakiLink\prelogin-handoff.json",
        r"\\server\share\prelogin-handoff.json",
        r"C:\Users\Sami\AppData\Local\ZakiLink\prelogin-handoff.json:stream",
        r"C:\Users\Sami\AppData\Local\ZakiLink\prelogin-handoff.json ",
        r"ZakiLink\prelogin-handoff.json", "",
    ] {
        assert!(!ps::handoff_path_ok(bad, lad), "{bad}");
    }
    assert!(!ps::handoff_path_ok(good, ""), "an unknown profile folder accepts nothing");
}
