//! 8-3a: the relay protocol of the host side and the password check, as a PURE state machine (no socket, no clock, no randomness of its own:
//! the driver hands in the time and 16 fresh random bytes). The same messages the app's page (app.js onIncoming / onAuth / acceptIncoming) sends.
use serde_json::{json, Value};
use zakilink_prelogin::{hmac_hex, norm_pw, Config, Event, HostCore, Perms, LOCK_MS, MAX_FAILS, PENDING_MS};

fn cfg() -> Config {
    Config { id: 123456789, key: "k".repeat(32), password: "ABCD2345".into(), name: "PC-1".into(), perms: Perms::default(), max_sessions: 1 }
}
fn core() -> HostCore {
    HostCore::new(cfg()).unwrap()
}
const NONCE: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
const NONCE_HEX: &str = "0102030405060708090a0b0c0d0e0f10";

fn incoming(c: &mut HostCore, now: u64, from: u32) -> zakilink_prelogin::Step {
    c.on_message(now, NONCE, &json!({"t":"incoming","from":from}))
}
fn auth(c: &mut HostCore, now: u64, from: u32, pw: &str) -> zakilink_prelogin::Step {
    c.on_message(now, NONCE, &json!({"t":"auth","from":from,"mac":hmac_hex(&norm_pw(pw), NONCE_HEX)}))
}

#[test]
fn hmac_matches_what_the_page_and_the_phone_compute() {
    // vectors made with node's crypto (the app's WebCrypto HMAC-SHA256 over the nonce text, lowercase hex)
    assert_eq!(hmac_hex("ABCD2345", "00112233445566778899aabbccddeeff"), "9d84d1c041b0a4ddc50a5011f42c7faf19c03dc6023823bc5a8dd17f18a514dc");
    assert_eq!(hmac_hex("RTYUP9XK", NONCE_HEX), "c63e560835400a9ce553fb0218a99210740763db13996bccd9f92cc61ab355c7");
}

#[test]
fn the_password_is_normalised_like_the_page_does() {
    assert_eq!(norm_pw(" ab cd\t23 45\n"), "ABCD2345");
}

#[test]
fn registering_names_the_id_and_key_and_only_asks_for_a_fresh_start_when_told() {
    let c = core();
    assert_eq!(c.register_msg(false), json!({"t":"register","id":123456789,"key":"k".repeat(32)}));
    assert_eq!(c.register_msg(true)["fresh"], json!(true));
}

#[test]
fn a_config_that_would_let_anybody_in_is_refused() {
    let mut c = cfg();
    c.password = "".into();
    assert!(HostCore::new(c).is_err(), "an empty password means an empty HMAC key that anyone can compute");
    for pw in ["A", "ABC", "AB CD", "1234567"] {
        let mut c = cfg();
        c.password = pw.into();
        assert!(HostCore::new(c).is_err(), "{pw:?} is too short");
    }
    let mut c = cfg();
    c.id = 99;
    assert!(HostCore::new(c).is_err());
    let mut c = cfg();
    c.key = "short".into();
    assert!(HostCore::new(c).is_err());
    let mut c = cfg();
    c.max_sessions = 0;
    assert!(HostCore::new(c).is_err());
}

#[test]
fn the_debug_text_never_shows_the_key_or_the_password() {
    let t = format!("{:?}", cfg());
    assert!(!t.contains("ABCD2345") && !t.contains(&"k".repeat(32)), "{t}");
}

#[test]
fn an_incoming_request_gets_a_challenge_with_the_given_nonce() {
    let mut c = core();
    let s = incoming(&mut c, 1000, 555000111);
    assert_eq!(s.send, vec![json!({"t":"challenge","to":555000111,"nonce":NONCE_HEX})]);
}

#[test]
fn the_right_password_is_accepted_with_exactly_the_permissions_of_the_config() {
    let mut c = core();
    incoming(&mut c, 1000, 555000111);
    let s = auth(&mut c, 1500, 555000111, "abcd 2345"); // typed in lowercase with a space
    assert_eq!(s.events, vec![Event::Accepted { from: 555000111 }]);
    assert_eq!(s.send.len(), 1);
    let m = &s.send[0];
    assert_eq!(m["t"], "accept");
    assert_eq!(m["to"], 555000111);
    // before login there is nobody to ask: control and the secure desktop (the login screen IS the secure desktop), never files
    assert_eq!(m["perms"], json!({"control":true,"files":false,"secure":false}));
    assert_eq!(m["name"], "PC-1");
    assert!(m["screens"].is_array());
}

#[test]
fn the_permissions_can_only_be_narrowed_never_widened_to_files() {
    let mut p = cfg();
    p.perms = Perms { control: false, files: true, secure: false };
    assert!(HostCore::new(p).is_err(), "no files before login, whatever the config says");
}

#[test]
fn a_wrong_password_is_rejected_and_five_of_them_lock_the_door_for_a_minute() {
    let mut c = core();
    for i in 0..MAX_FAILS {
        incoming(&mut c, 1000 + i as u64, 7 + i);
        let s = auth(&mut c, 1100 + i as u64, 7 + i, "WRONG123");
        assert_eq!(s.send, vec![json!({"t":"reject","to":7 + i,"reason":"bad_password"})]);
        assert!(s.events.iter().all(|e| !matches!(e, Event::Accepted { .. })));
    }
    // locked now
    let s = incoming(&mut c, 2000, 99);
    assert_eq!(s.send, vec![json!({"t":"reject","to":99,"reason":"locked"})]);
    // a right password does not get in while locked (the challenge was never issued)
    let s = auth(&mut c, 2100, 99, "ABCD2345");
    assert!(s.send.is_empty() || s.send[0]["reason"] == "locked");
    assert!(s.events.iter().all(|e| !matches!(e, Event::Accepted { .. })));
    // after the lock time the door opens again
    let s = incoming(&mut c, 1004 + LOCK_MS + 1, 99);
    assert_eq!(s.send[0]["t"], "challenge");
}

#[test]
fn a_success_clears_the_count_of_failures() {
    let mut c = core();
    for i in 0..(MAX_FAILS - 1) {
        incoming(&mut c, 1000, 7 + i);
        auth(&mut c, 1000, 7 + i, "WRONG123");
    }
    incoming(&mut c, 1000, 50);
    assert_eq!(auth(&mut c, 1000, 50, "ABCD2345").events, vec![Event::Accepted { from: 50 }]);
    // four more failures are again allowed without a lock
    let mut c2 = c;
    c2.on_message(1000, NONCE, &json!({"t":"bye","from":50}));
    for i in 0..(MAX_FAILS - 1) {
        incoming(&mut c2, 1000, 70 + i);
        auth(&mut c2, 1000, 70 + i, "WRONG123");
    }
    assert_eq!(incoming(&mut c2, 1000, 90).send[0]["t"], "challenge");
}

#[test]
fn a_mac_without_a_challenge_a_second_mac_or_a_mac_of_another_nonce_is_never_accepted() {
    let mut c = core();
    // no incoming before
    let s = auth(&mut c, 1000, 555, "ABCD2345");
    assert!(s.send.is_empty() && s.events.is_empty());
    incoming(&mut c, 1000, 555);
    // a MAC of another nonce
    let bad = c.on_message(1000, NONCE, &json!({"t":"auth","from":555,"mac":hmac_hex("ABCD2345", "ffffffffffffffffffffffffffffffff")}));
    assert_eq!(bad.send[0]["reason"], "bad_password");
    // the pending request is gone after a failure: the same MAC again does nothing
    let again = auth(&mut c, 1000, 555, "ABCD2345");
    assert!(again.send.is_empty() && again.events.is_empty());
    // not a string, uppercase hex, wrong length
    incoming(&mut c, 1000, 556);
    for mac in [json!(5), json!(null), json!(NONCE_HEX.to_uppercase()), json!("")] {
        incoming(&mut c, 1000, 556);
        let s = c.on_message(1000, NONCE, &json!({"t":"auth","from":556,"mac":mac}));
        assert!(s.events.iter().all(|e| !matches!(e, Event::Accepted { .. })));
    }
}

#[test]
fn a_request_that_is_not_answered_times_out_with_a_reject() {
    let mut c = core();
    incoming(&mut c, 1000, 555);
    assert!(c.tick(1000 + PENDING_MS - 1).send.is_empty());
    let s = c.tick(1000 + PENDING_MS);
    assert_eq!(s.send, vec![json!({"t":"reject","to":555,"reason":"timeout"})]);
    // and the late MAC is ignored
    assert!(auth(&mut c, 1000 + PENDING_MS + 1, 555, "ABCD2345").send.is_empty());
}

#[test]
fn one_viewer_at_a_time_a_second_is_told_busy_and_a_known_one_is_replaced() {
    let mut c = core();
    incoming(&mut c, 1000, 1);
    assert_eq!(auth(&mut c, 1000, 1, "ABCD2345").events, vec![Event::Accepted { from: 1 }]);
    assert_eq!(incoming(&mut c, 1001, 2).send, vec![json!({"t":"reject","to":2,"reason":"busy"})]);
    // the same viewer asking again (it lost its state): a fresh challenge, the old session is dropped
    let s = incoming(&mut c, 1002, 1);
    assert_eq!(s.send[0]["t"], "challenge");
    assert_eq!(s.events, vec![Event::Ended { from: 1 }]);
}

#[test]
fn bye_ends_the_session_and_frees_the_place() {
    let mut c = core();
    incoming(&mut c, 1000, 1);
    auth(&mut c, 1000, 1, "ABCD2345");
    let s = c.on_message(1100, NONCE, &json!({"t":"bye","from":1,"reason":"closed"}));
    assert_eq!(s.events, vec![Event::Ended { from: 1 }]);
    assert_eq!(incoming(&mut c, 1200, 2).send[0]["t"], "challenge");
    // a bye from a stranger changes nothing
    assert!(c.on_message(1300, NONCE, &json!({"t":"bye","from":999})).events.is_empty());
}

#[test]
fn the_relay_answers_to_the_register_are_understood() {
    let mut c = core();
    let s = c.on_message(1, NONCE, &json!({"t":"registered","id":123456789,"sessions":[42]}));
    assert_eq!(s.events, vec![Event::Registered { live: vec![42] }]);
    // a session the relay kept alive for us (we reconnected) counts: the place is taken
    assert_eq!(incoming(&mut c, 2, 5).send, vec![json!({"t":"reject","to":5,"reason":"busy"})]);
    let s = c.on_message(1, NONCE, &json!({"t":"error","code":"id_taken"}));
    assert_eq!(s.events, vec![Event::RegisterRefused { code: "id_taken".into() }]);
}

#[test]
fn junk_never_panics_and_never_accepts() {
    let mut c = core();
    let junk: Vec<Value> = vec![
        json!(null), json!(1), json!("x"), json!([]), json!({}), json!({"t":5}), json!({"t":"incoming"}), json!({"t":"incoming","from":"a"}),
        json!({"t":"incoming","from":-1}), json!({"t":"incoming","from":1e30}), json!({"t":"auth","from":1}), json!({"t":"auth","mac":"x"}),
        json!({"t":"registered","sessions":"x"}), json!({"t":"registered","sessions":[1,"a",null]}), json!({"t":"bye"}), json!({"t":"ctrl","from":1}),
        json!({"t":"incoming","from":4294967296u64}),
    ];
    for m in junk {
        let s = c.on_message(1, NONCE, &m);
        assert!(s.events.iter().all(|e| !matches!(e, Event::Accepted { .. })), "{m}");
    }
}

#[test]
fn many_pending_requests_are_bounded() {
    let mut c = core();
    let mut challenged = 0;
    for from in 1..200u32 {
        if incoming(&mut c, 1000, from).send.iter().any(|m| m["t"] == "challenge") {
            challenged += 1;
        }
    }
    assert!(challenged <= 16, "a flood of requests must not grow memory without bound ({challenged})");
}
