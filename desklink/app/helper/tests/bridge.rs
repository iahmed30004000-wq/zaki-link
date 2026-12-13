//! 8-3d: the bridge between the viewers the net process accepted and the session agent (screen of the sign-in / lock / UAC desktop out,
//! keyboard + mouse in). Everything decidable without Windows is decided here, in pure code: the closed language grew by exactly three
//! verbs (input, refresh from the net side; one picture from the service side), and `Bridge` is the policy between them and the agent.
use base64::Engine;
use zakilink_helper::shared::bridge::{self, Act, Bridge};
use zakilink_helper::shared::input_event::InputEvent;
use zakilink_helper::shared::netproto::{self, NetMsg, SvcMsg};

fn jpeg(n: usize) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
    v.resize(n.max(6), 7);
    let l = v.len();
    v[l - 2] = 0xFF;
    v[l - 1] = 0xD9;
    v
}

/* ------------------------------------------------------------- the language */

#[test]
fn the_net_process_may_forward_input_and_a_picture_request_and_nothing_else() {
    let m = netproto::parse_net(br#"{"op":"input","from":42,"ev":{"k":"mm","x":0.5,"y":0.25}}"#).unwrap();
    assert_eq!(m, NetMsg::Input { from: 42, ev: InputEvent::MouseMove { x: 0.5, y: 0.25 } });
    assert_eq!(netproto::parse_net(br#"{"op":"input","from":42,"ev":{"k":"kd","code":"KeyA"}}"#).unwrap(), NetMsg::Input { from: 42, ev: InputEvent::KeyDown { code: "KeyA".into() } });
    assert_eq!(netproto::parse_net(br#"{"op":"refresh","from":42}"#).unwrap(), NetMsg::Refresh { from: 42 });
    for bad in [
        // out of range / not a thing the injector knows
        r#"{"op":"input","from":42,"ev":{"k":"mm","x":1.5,"y":0}}"#, r#"{"op":"input","from":42,"ev":{"k":"mm","x":-0.1,"y":0}}"#,
        r#"{"op":"input","from":42,"ev":{"k":"md","b":9}}"#, r#"{"op":"input","from":42,"ev":{"k":"wh","dx":0,"dy":99999}}"#,
        r#"{"op":"input","from":42,"ev":{"k":"kd","code":"NoSuchKey"}}"#, r#"{"op":"input","from":42,"ev":{"k":"kd","code":"KeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}"#,
        r#"{"op":"input","from":42,"ev":{"k":"exec","cmd":"calc"}}"#, r#"{"op":"input","from":42}"#, r#"{"op":"input","ev":{"k":"lang"}}"#,
        // no extra keys anywhere
        r#"{"op":"input","from":42,"ev":{"k":"lang"},"x":1}"#, r#"{"op":"input","from":42,"ev":{"k":"lang","x":1}}"#, r#"{"op":"refresh","from":42,"x":1}"#, r#"{"op":"refresh"}"#,
        // a picture is the service's to send, never the net process's
        r#"{"op":"frame","jpeg":"AAAA"}"#,
    ] {
        assert!(netproto::parse_net(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(netproto::parse_net(br#"{"op":"input","from":42,"ev":{"k":"lang"}}"#).is_ok());
    // an input line is still one short line
    let long = format!(r#"{{"op":"input","from":42,"ev":{{"k":"kd","code":"KeyA"}}}}{}"#, " ".repeat(netproto::MAX_LINE));
    assert!(netproto::parse_net(long.as_bytes()).is_err());
}

#[test]
fn a_picture_goes_to_the_net_process_as_one_bounded_jpeg_line() {
    let j = jpeg(30_000);
    let line = netproto::encode_frame_line(&j).expect("a normal picture fits");
    assert!(line.ends_with(b"\n") && line.len() <= netproto::MAX_FRAME_LINE + 1);
    let SvcMsg::Frame { jpeg: b64 } = netproto::parse_svc(&line[..line.len() - 1]).unwrap() else { panic!("not a frame") };
    assert_eq!(netproto::decode_jpeg(&b64).unwrap(), j);
    // too big, empty, or not a JPEG: not sent, not accepted
    assert!(netproto::encode_frame_line(&jpeg(netproto::MAX_JPEG + 1)).is_none());
    assert!(netproto::encode_frame_line(&[]).is_none());
    assert!(netproto::encode_frame_line(b"GIF89a....").is_none(), "only a JPEG (SOI marker) goes through");
    let big = base64::engine::general_purpose::STANDARD.encode(jpeg(netproto::MAX_JPEG + 10));
    assert!(netproto::parse_svc(format!(r#"{{"op":"frame","jpeg":"{big}"}}"#).as_bytes()).is_err());
    assert!(netproto::parse_svc(br#"{"op":"frame","jpeg":"!!!!"}"#).is_err(), "not base64");
    assert!(netproto::parse_svc(br#"{"op":"frame","jpeg":"AAAA","x":1}"#).is_err());
    // only a picture may be long: every other verb keeps the 1 KB line
    let long_start = format!("{}{}", r#"{"op":"stop"}"#, " ".repeat(2000));
    assert!(netproto::parse_svc(long_start.as_bytes()).is_err());
    // and its text never prints the picture
    assert!(!format!("{:?}", SvcMsg::Frame { jpeg: "QUJD".into() }).contains("QUJD"));
}

#[test]
fn only_a_taken_over_id_makes_the_net_process_step_aside() {
    // the app of the person who just signed in registers the same id: the relay closes our socket with "replaced". That is the signal.
    assert!(netproto::yields_to_app(Some(netproto::REPLACED)));
    for c in [None, Some("id_taken"), Some("bad_register"), Some("")] {
        assert!(!netproto::yields_to_app(c), "{c:?}");
    }
    assert!(netproto::parse_net(format!(r#"{{"op":"status","state":"offline","code":"{}"}}"#, netproto::REPLACED).as_bytes()).is_ok());
}

/* ------------------------------------------------------------- the policy */

fn input(from: u32) -> NetMsg {
    NetMsg::Input { from, ev: InputEvent::KeyDown { code: "KeyA".into() } }
}

#[test]
fn the_agent_is_wanted_exactly_while_somebody_is_accepted() {
    let mut b = Bridge::new();
    assert_eq!(b.on_net(0, &NetMsg::Accepted { from: 1 }), vec![Act::AgentWanted(true)]);
    assert_eq!(b.on_net(1, &NetMsg::Accepted { from: 2 }), vec![], "the second viewer changes nothing");
    assert_eq!(b.on_net(2, &NetMsg::Ended { from: 1 }), vec![]);
    assert_eq!(b.on_net(3, &NetMsg::Ended { from: 2 }), vec![Act::AgentWanted(false)]);
    assert_eq!(b.on_net(4, &NetMsg::Ended { from: 2 }), vec![], "twice is nothing");
    assert_eq!(b.viewers(), 0);
}

#[test]
fn input_counts_only_from_somebody_who_was_accepted() {
    let mut b = Bridge::new();
    assert_eq!(b.on_net(0, &input(9)), vec![], "a stranger's input is dropped");
    b.on_net(0, &NetMsg::Accepted { from: 9 });
    assert_eq!(b.on_net(1, &input(9)), vec![Act::Inject(InputEvent::KeyDown { code: "KeyA".into() })]);
    assert_eq!(b.on_net(1, &input(10)), vec![], "and somebody else's is still dropped");
    assert_eq!(b.on_net(2, &NetMsg::Refresh { from: 9 }), vec![Act::Refresh]);
    assert_eq!(b.on_net(2, &NetMsg::Refresh { from: 10 }), vec![]);
    b.on_net(3, &NetMsg::Ended { from: 9 });
    assert_eq!(b.on_net(4, &input(9)), vec![], "after leaving: dropped again");
}

#[test]
fn a_flood_of_input_is_cut_at_the_agents_own_rate() {
    let mut b = Bridge::new();
    b.on_net(0, &NetMsg::Accepted { from: 1 });
    let n = (0..5000).filter(|i| matches!(b.on_net(10 + i / 10, &input(1)).as_slice(), [Act::Inject(_)])).count();
    assert!(n >= 500 && n <= 700, "{n} per second-ish");
    // a new second, a new allowance
    assert_eq!(b.on_net(5_000, &input(1)).len(), 1);
}

#[test]
fn pictures_flow_only_with_a_viewer_and_not_faster_than_the_viewer_can_use() {
    let mut b = Bridge::new();
    assert!(b.frame_for_net(0, &jpeg(1000)).is_none(), "nobody to show it to");
    b.on_net(0, &NetMsg::Accepted { from: 1 });
    assert!(b.frame_for_net(1_000, &jpeg(1000)).is_some());
    assert!(b.frame_for_net(1_000 + bridge::MIN_FRAME_GAP_MS - 1, &jpeg(1000)).is_none(), "too soon: dropped, never queued");
    assert!(b.frame_for_net(1_000 + bridge::MIN_FRAME_GAP_MS, &jpeg(1000)).is_some());
    assert!(b.frame_for_net(5_000, &jpeg(netproto::MAX_JPEG + 1)).is_none(), "too big for the pipe");
    assert!(b.frame_for_net(5_500, b"not a jpeg").is_none());
    assert!(b.frame_for_net(6_000, &jpeg(1000)).is_some());
    // a refresh lets the very next picture through
    assert!(b.frame_for_net(6_010, &jpeg(1000)).is_none());
    b.on_net(6_010, &NetMsg::Refresh { from: 1 });
    assert!(b.frame_for_net(6_011, &jpeg(1000)).is_some());
    b.on_net(7_000, &NetMsg::Ended { from: 1 });
    assert!(b.frame_for_net(8_000, &jpeg(1000)).is_none());
}

#[test]
fn a_net_process_that_went_away_forgets_everybody() {
    let mut b = Bridge::new();
    b.on_net(0, &NetMsg::Accepted { from: 1 });
    assert_eq!(b.reset(), vec![Act::AgentWanted(false)]);
    assert_eq!(b.viewers(), 0);
    assert_eq!(b.reset(), vec![]);
}

/* ------------------------------------------------------------- the agent side */

#[test]
fn the_bridge_agent_serves_the_service_process_and_nobody_else() {
    assert!(bridge::bridge_client_ok(Some(1234), 1234));
    assert!(!bridge::bridge_client_ok(Some(1234), 1235));
    assert!(!bridge::bridge_client_ok(Some(1234), 0));
    assert!(!bridge::bridge_client_ok(Some(0), 0), "a zero pid is never a client");
    assert!(bridge::bridge_client_ok(None, 77), "no bridge: the old rules decide (this function is only about the bridge)");
}

#[test]
fn the_bridge_agent_command_line_has_no_user_and_a_closed_shape() {
    let c = bridge::agent_args("zakilink-helper-brg", 4321, "Global\\stop-1", 3600, "0123456789abcdef0123456789abcdef", "zakilink-helper-svc");
    for want in ["--session-helper", "--bridge", "--pipe zakilink-helper-brg", "--service-pid 4321", "--stop-event Global\\stop-1", "--expires-secs 3600", "--nonce=0123456789abcdef0123456789abcdef", "--sas-pipe zakilink-helper-svc"] {
        assert!(c.contains(want), "{c}: {want}");
    }
    assert!(!c.contains("--user-sid") && !c.contains("--client-image"), "{c}");
    assert!(c.starts_with("--session-helper"), "the mode is always the first argument");
}

#[test]
fn the_status_says_when_the_bridge_is_there() {
    // the settings page shows its switch only for a helper that really has the bridge AND the net process installed beside it
    assert!(bridge::switch_visible(true, true, true));
    for (bridge_in_helper, net_exe, service_mode) in [(false, true, true), (true, false, true), (true, true, false), (false, false, false)] {
        assert!(!bridge::switch_visible(bridge_in_helper, net_exe, service_mode), "{bridge_in_helper} {net_exe} {service_mode}");
    }
}
