//! Pure protocol tests: framing, message round-trips, hostile input, the Gate state machine,
//! SID validation and the pipe SDDL.

use zakilink_helper::shared::input_event::InputEvent;
use zakilink_helper::shared::proto::*;

fn frame_of(m: &AppMsg) -> Vec<u8> {
    encode_app(m).unwrap()
}

fn all_app_msgs() -> Vec<AppMsg> {
    vec![
        AppMsg::Hello { proto: PROTO, nonce: None },
        AppMsg::Enable { fps: 15, quality: 55, scale_pct: 75 },
        AppMsg::Disable,
        AppMsg::Beat,
        AppMsg::Refresh,
        AppMsg::Release,
        AppMsg::Sas,
        AppMsg::Input { ev: InputEvent::MouseMove { x: 0.25, y: 0.75 } },
        AppMsg::Input { ev: InputEvent::MouseDown { b: 2 } },
        AppMsg::Input { ev: InputEvent::MouseUp { b: 0 } },
        AppMsg::Input { ev: InputEvent::Wheel { dx: -120, dy: 240 } },
        AppMsg::Input { ev: InputEvent::KeyDown { code: "KeyA".into() } },
        AppMsg::Input { ev: InputEvent::KeyUp { code: "ControlLeft".into() } },
        AppMsg::Input { ev: InputEvent::NextLayout },
    ]
}

#[test]
fn every_app_message_round_trips() {
    for m in all_app_msgs() {
        let f = frame_of(&m);
        let (kind, payload, used) = decode_frame(&f).unwrap();
        assert_eq!(kind, KIND_CTRL);
        assert_eq!(used, f.len());
        assert_eq!(decode_app(payload).unwrap(), m, "{m:?}");
    }
}

#[test]
fn every_helper_message_round_trips() {
    for m in [
        HelperMsg::HelloAck { proto: PROTO, ver: "0.4.0".into(), sas_ready: true },
        HelperMsg::Desk { secure: true },
        HelperMsg::Desk { secure: false },
        HelperMsg::Err { code: "sas_unavailable".into() },
        HelperMsg::Sas { ok: true, code: "sent".into() },
        HelperMsg::Sas { ok: false, code: "policy".into() },
        HelperMsg::Alive,
    ] {
        let f = encode_helper(&m).unwrap();
        let (_, payload, _) = decode_frame(&f).unwrap();
        assert_eq!(decode_helper(payload).unwrap(), m);
    }
}

#[test]
fn rejects_bad_frames() {
    // len = 0
    assert_eq!(parse_header(&[0, 0, 0, 0, 0]), Err(ProtoError::Empty));
    // over the cap for each kind
    let mut h = ((MAX_CTRL + 1) as u32).to_le_bytes().to_vec();
    h.push(KIND_CTRL);
    assert_eq!(parse_header(&h), Err(ProtoError::TooLarge));
    let mut h = ((MAX_FRAME + 1) as u32).to_le_bytes().to_vec();
    h.push(KIND_JPEG);
    assert_eq!(parse_header(&h), Err(ProtoError::TooLarge));
    // exactly at the cap is fine
    let mut h = (MAX_CTRL as u32).to_le_bytes().to_vec();
    h.push(KIND_CTRL);
    assert_eq!(parse_header(&h), Ok((KIND_CTRL, MAX_CTRL)));
    // unknown kind
    assert_eq!(parse_header(&[1, 0, 0, 0, 9]), Err(ProtoError::BadKind));
    // truncated header / payload
    assert_eq!(parse_header(&[1, 0, 0]), Err(ProtoError::Incomplete));
    let f = frame_of(&AppMsg::Beat);
    assert_eq!(decode_frame(&f[..f.len() - 1]).unwrap_err(), ProtoError::Incomplete);
    // bad UTF-8, bad JSON, unknown field, unknown t
    assert_eq!(decode_app(&[0xff, 0xfe, 0xfd]).unwrap_err(), ProtoError::BadUtf8);
    assert_eq!(decode_app(b"{not json").unwrap_err(), ProtoError::BadJson);
    assert_eq!(decode_app(br#"{"t":"Hello","proto":1,"extra":1}"#).unwrap_err(), ProtoError::BadJson);
    assert_eq!(decode_app(br#"{"t":"Format"}"#).unwrap_err(), ProtoError::BadJson);
    assert_eq!(decode_app(br#"{"t":"Hello"}"#).unwrap_err(), ProtoError::BadJson);
    // a key code that is too long or empty is a field error
    let long = format!(r#"{{"t":"Input","ev":{{"k":"kd","code":"{}"}}}}"#, "A".repeat(MAX_KEY_CODE + 1));
    assert_eq!(decode_app(long.as_bytes()).unwrap_err(), ProtoError::InvalidField);
    assert_eq!(decode_app(br#"{"t":"Input","ev":{"k":"kd","code":""}}"#).unwrap_err(), ProtoError::InvalidField);
    // no verb exists that could do anything but the closed set
    for evil in [r#"{"t":"Exec","cmd":"calc"}"#, r#"{"t":"ReadFile","path":"C:\\x"}"#, r#"{"t":"Reg","key":"HKLM"}"#] {
        assert!(decode_app(evil.as_bytes()).is_err());
    }
    // encoding enforces the caps too
    let mut out = Vec::new();
    assert_eq!(encode_frame(KIND_CTRL, &[], &mut out), Err(ProtoError::Empty));
    assert_eq!(encode_frame(KIND_CTRL, &vec![0u8; MAX_CTRL + 1], &mut out), Err(ProtoError::TooLarge));
    assert_eq!(encode_frame(7, b"x", &mut out), Err(ProtoError::BadKind));
}

#[test]
fn jpeg_frames_are_sealed_in_place() {
    let mut buf = vec![0u8; HEADER_LEN];
    buf.extend_from_slice(&[0xFF, 0xD8, 1, 2, 3, 0xFF, 0xD9]);
    seal_jpeg_frame(&mut buf).unwrap();
    let (kind, payload, used) = decode_frame(&buf).unwrap();
    assert_eq!(kind, KIND_JPEG);
    assert_eq!(payload, &[0xFF, 0xD8, 1, 2, 3, 0xFF, 0xD9]);
    assert_eq!(used, buf.len());
    assert_eq!(seal_jpeg_frame(&mut vec![0u8; HEADER_LEN]), Err(ProtoError::Empty));
}

/// Deterministic xorshift fuzz: random buffers must never panic and the validated length must
/// never exceed the cap (that is what bounds every allocation).
#[test]
fn fuzz_never_panics_or_over_allocates() {
    let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    for i in 0..100_000 {
        let n = (next() % 96) as usize;
        let mut buf: Vec<u8> = (0..n).map(|_| next() as u8).collect();
        // bias a part of the corpus towards plausible headers and JSON-ish payloads
        if i % 3 == 0 && n >= 5 {
            buf[4] = (next() % 3) as u8;
            if i % 6 == 0 {
                buf[3] = 0;
            }
        }
        if i % 5 == 0 && n > 10 {
            let json = br#"{"t":"Input","ev":{"k":"kd","code":"KeyA"}}"#;
            let at = (next() as usize) % (n - 5);
            let take = json.len().min(n - at);
            buf[at..at + take].copy_from_slice(&json[..take]);
        }
        if let Ok((kind, len)) = parse_header(&buf) {
            assert!(len >= 1 && len <= cap_for(kind).unwrap());
        }
        if let Ok((_, payload, used)) = decode_frame(&buf) {
            assert!(used <= buf.len() && payload.len() <= MAX_FRAME);
            let _ = decode_app(payload);
            let _ = decode_helper(payload);
        }
        let _ = decode_app(&buf);
        let _ = decode_helper(&buf);
    }
}

/* ----------------------------------------------------------------- Gate */

fn hello(g: &mut Gate, t: u64) {
    assert_eq!(g.on_msg(t, AppMsg::Hello { proto: PROTO, nonce: None }), Action::Ack);
}
fn enable(g: &mut Gate, t: u64) {
    assert!(matches!(g.on_msg(t, AppMsg::Enable { fps: 15, quality: 55, scale_pct: 75 }), Action::Arm(_)));
}
fn key(c: &str) -> AppMsg {
    AppMsg::Input { ev: InputEvent::KeyDown { code: c.into() } }
}

#[test]
fn gate_requires_hello_first() {
    let mut g = Gate::new(0);
    for m in [AppMsg::Beat, AppMsg::Sas, AppMsg::Disable, AppMsg::Refresh, key("KeyA"), AppMsg::Enable { fps: 1, quality: 1, scale_pct: 1 }] {
        assert_eq!(g.on_msg(10, m), Action::Violation("no_hello"));
    }
    assert!(!g.armed());
    hello(&mut g, 20);
    assert_eq!(g.on_msg(30, AppMsg::Hello { proto: PROTO, nonce: None }), Action::Ignored);
}

#[test]
fn gate_wrong_protocol_version() {
    let mut g = Gate::new(0);
    assert_eq!(g.on_msg(0, AppMsg::Hello { proto: PROTO + 1, nonce: None }), Action::AckMismatch);
}

#[test]
fn gate_input_and_sas_need_enable() {
    let mut g = Gate::new(0);
    hello(&mut g, 0);
    assert_eq!(g.on_msg(1, key("KeyA")), Action::Ignored);
    assert_eq!(g.on_msg(2, AppMsg::Sas), Action::Ignored);
    assert_eq!(g.on_msg(3, AppMsg::Beat), Action::Ignored);
    enable(&mut g, 4);
    assert!(matches!(g.on_msg(5, key("KeyA")), Action::Inject(_)));
    assert_eq!(g.on_msg(6, AppMsg::Sas), Action::Sas);
    assert_eq!(g.on_msg(7, AppMsg::Disable), Action::Disarm);
    assert_eq!(g.on_msg(8, key("KeyA")), Action::Ignored);
    assert!(!g.armed());
}

#[test]
fn gate_lease_expires_without_beats() {
    let mut g = Gate::new(0);
    hello(&mut g, 0);
    enable(&mut g, 100);
    // beats keep it alive far beyond one lease
    let mut t = 100;
    for _ in 0..10 {
        t += BEAT_MS;
        assert_eq!(g.on_msg(t, AppMsg::Beat), Action::Nothing);
        assert!(!g.tick(t));
    }
    // then silence
    assert!(!g.tick(t + LEASE_MS - 1));
    assert!(g.tick(t + LEASE_MS));
    assert!(!g.armed());
    assert!(!g.tick(t + LEASE_MS + 1), "expiry is reported once");
    // late messages are ignored, not errors, and do not resurrect it
    assert_eq!(g.on_msg(t + LEASE_MS + 5, AppMsg::Beat), Action::Ignored);
    assert_eq!(g.on_msg(t + LEASE_MS + 6, key("KeyA")), Action::Ignored);
    // only an explicit Enable re-arms
    enable(&mut g, t + LEASE_MS + 10);
    assert!(g.armed());
}

#[test]
fn gate_expiry_noticed_by_on_msg_itself() {
    let mut g = Gate::new(0);
    hello(&mut g, 0);
    enable(&mut g, 0);
    assert_eq!(g.on_msg(LEASE_MS + 1, key("KeyA")), Action::Ignored);
    assert!(!g.armed());
}

#[test]
fn gate_ignored_input_does_not_extend_the_lease() {
    let mut g = Gate::new(0);
    hello(&mut g, 0);
    enable(&mut g, 0);
    // flood past the rate limit near the end of the lease: ignored events must not extend it
    let t0 = LEASE_MS - 500;
    for _ in 0..INPUT_RATE {
        assert!(matches!(g.on_msg(t0, key("KeyA")), Action::Inject(_)));
    }
    assert_eq!(g.on_msg(t0 + 1, key("KeyA")), Action::Ignored);
    assert!(g.tick(t0 + LEASE_MS)); // valid input at t0 extended it to t0+LEASE_MS, no further
}

#[test]
fn gate_sas_gap_is_enforced() {
    let mut g = Gate::new(0);
    hello(&mut g, 0);
    enable(&mut g, 0);
    assert_eq!(g.on_msg(1000, AppMsg::Sas), Action::Sas);
    assert_eq!(g.on_msg(1000 + SAS_MIN_GAP_MS - 1, AppMsg::Sas), Action::Ignored);
    assert_eq!(g.on_msg(1000 + SAS_MIN_GAP_MS, AppMsg::Sas), Action::Sas);
}

#[test]
fn gate_input_rate_limit_resets_each_second() {
    let mut g = Gate::new(0);
    hello(&mut g, 0);
    enable(&mut g, 0);
    let mut accepted = 0;
    for i in 0..(INPUT_RATE + 50) {
        if matches!(g.on_msg(1000 + (i as u64 % 900), key("KeyA")), Action::Inject(_)) {
            accepted += 1;
        }
    }
    assert_eq!(accepted, INPUT_RATE);
    // a new one-second window
    assert!(matches!(g.on_msg(2100, key("KeyA")), Action::Inject(_)));
}

#[test]
fn gate_clamps_config() {
    let mut g = Gate::new(0);
    hello(&mut g, 0);
    assert_eq!(g.on_msg(1, AppMsg::Enable { fps: 0, quality: 0, scale_pct: 0 }), Action::Arm(Cfg { fps: 1, quality: 10, scale_pct: 25 }));
    assert_eq!(g.on_msg(2, AppMsg::Enable { fps: 255, quality: 255, scale_pct: 255 }), Action::Arm(Cfg { fps: 30, quality: 95, scale_pct: 100 }));
    assert_eq!(g.on_msg(3, AppMsg::Enable { fps: 20, quality: 60, scale_pct: 50 }), Action::Arm(Cfg { fps: 20, quality: 60, scale_pct: 50 }));
}

#[test]
fn gate_unarmed_connection_is_dropped_when_idle() {
    let mut g = Gate::new(0);
    assert!(!g.idle_too_long(9_999, 10_000));
    assert!(g.idle_too_long(10_000, 10_000));
    hello(&mut g, 5_000);
    assert!(!g.idle_too_long(14_999, 10_000));
    enable(&mut g, 15_000);
    assert!(!g.idle_too_long(100_000, 10_000), "armed connections are governed by the lease instead");
}

/* ----------------------------------------------------------------- SID / SDDL */

#[test]
fn sid_validation() {
    for ok in ["S-1-5-18", "S-1-5-21-1004336348-1177238915-682003330-1001", "S-1-5-32-544"] {
        assert!(validate_sid(ok), "{ok}");
    }
    for bad in [
        "",
        "S-1-5",
        "S-1-",
        "S-1-5-",
        "S-1-5--18",
        "s-1-5-18",
        "S-2-5-18",
        "S-1-5-18 ",
        "S-1-5-21)(A;;GA;;;WD",
        "S-1-5-18)(A;;GA;;;WD)",
        "S-1-5-18;;;WD",
        "S-1-5-a8",
        "D:P(A;;GA;;;WD)",
        "S-1-5-18\0",
    ] {
        assert!(!validate_sid(bad), "{bad:?}");
    }
    let long = format!("S-1-5-{}", "1-".repeat(100) + "1");
    assert!(long.len() > 184);
    assert!(!validate_sid(&long));
}

#[test]
fn pipe_sddl_is_locked_down() {
    let sddl = pipe_sddl("S-1-5-21-1-2-3-1001").unwrap();
    assert_eq!(sddl, "D:P(A;;GA;;;SY)(A;;GRGW;;;S-1-5-21-1-2-3-1001)S:(ML;;NW;;;ME)");
    assert!(sddl.starts_with("D:P"), "protected DACL");
    for banned in ["WD", "AU", "NU", "BU", "IU", "AN", "S-1-1-0"] {
        assert!(!sddl.contains(banned), "{banned} must not appear in {sddl}");
    }
    assert!(pipe_sddl("S-1-5-21)(A;;GA;;;WD").is_err());
    assert!(pipe_sddl("").is_err());
    assert_eq!(SERVICE_PIPE_SDDL, "D:P(A;;GA;;;SY)");
}

#[test]
fn admin_control_pipe_dacl_is_system_plus_administrators_only() {
    assert_eq!(ADMIN_CTL_SDDL, "D:P(A;;GA;;;SY)(A;;GRGW;;;BA)");
    assert!(ADMIN_CTL_SDDL.starts_with("D:P"), "protected DACL");
    assert_eq!(ADMIN_CTL_SDDL.matches("(A;").count(), 2);
    for banned in ["WD", "AU", "NU", "BU", "IU", "AN", "S-1-1-0", "S-1-5-21", "OW", "CO"] {
        assert!(!ADMIN_CTL_SDDL.contains(banned), "{banned} must not appear in {ADMIN_CTL_SDDL}");
    }
    // the unattended pipe adds ONLY interactive users, and only exists when an admin chose unattended mode
    assert_eq!(USER_ARM_SDDL, "D:P(A;;GA;;;SY)(A;;GRGW;;;IU)");
    for banned in ["WD", "AU", "BU", "AN", "BA"] {
        assert!(!USER_ARM_SDDL.contains(banned), "{banned} in {USER_ARM_SDDL}");
    }
}

#[test]
fn gate_requires_the_arming_nonce_in_hello_when_configured() {
    let nonce = "0123456789abcdef0123456789abcdef".to_string();
    let mut g = Gate::with_nonce(0, Some(nonce.clone()));
    assert_eq!(g.on_msg(0, AppMsg::Hello { proto: PROTO, nonce: None }), Action::Violation("bad_nonce"));
    let mut g = Gate::with_nonce(0, Some(nonce.clone()));
    assert_eq!(g.on_msg(0, AppMsg::Hello { proto: PROTO, nonce: Some("f".repeat(32)) }), Action::Violation("bad_nonce"));
    let mut g = Gate::with_nonce(0, Some(nonce.clone()));
    assert_eq!(g.on_msg(0, AppMsg::Hello { proto: PROTO, nonce: Some(nonce.clone()) }), Action::Ack);
    // without a required nonce (dev agent / manual --arm) a nonce is simply ignored
    let mut g = Gate::new(0);
    assert_eq!(g.on_msg(0, AppMsg::Hello { proto: PROTO, nonce: Some(nonce) }), Action::Ack);
}

#[test]
fn hello_nonce_must_be_hex() {
    let bad = AppMsg::Hello { proto: PROTO, nonce: Some("--uninstall-service".into()) };
    assert!(validate_app(&bad).is_err());
    let m = AppMsg::Hello { proto: PROTO, nonce: Some("ab".repeat(16)) };
    let f = encode_app(&m).unwrap();
    let (_, payload, _) = decode_frame(&f).unwrap();
    assert_eq!(decode_app(payload).unwrap(), m);
    // old clients (no nonce field) still parse
    assert!(decode_app(br#"{"t":"Hello","proto":2}"#).is_ok());
}
