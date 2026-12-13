//! 8-3d, the net process's side of the bridge, pure: which viewer messages become what the service is told, and the picture's wire shape.
//! (The loop with the real relay is server/test/prelogin-net.js.)
use serde_json::json;
use zakilink_prelogin::bridge::{frame_binary, viewer_act, ViewerAct};
use zakilink_prelogin::input_event::InputEvent;
use zakilink_prelogin::{Config, Event, HostCore, Perms};

fn core() -> HostCore {
    HostCore::new(Config { id: 123456789, key: "k".repeat(24), password: "ABCD2345".into(), name: "PC".into(), perms: Perms::default(), max_sessions: 2 }).unwrap()
}

fn accept(c: &mut HostCore, from: u32) {
    let st = c.on_message(1, [1; 16], &json!({"t":"incoming","from":from}));
    let nonce = st.send[0]["nonce"].as_str().unwrap().to_string();
    let mac = zakilink_prelogin::hmac_hex("ABCD2345", &nonce);
    let st = c.on_message(2, [2; 16], &json!({"t":"auth","from":from,"mac":mac}));
    assert!(st.events.contains(&Event::Accepted { from }));
}

#[test]
fn the_core_knows_who_is_in() {
    let mut c = core();
    assert!(!c.is_session(5));
    accept(&mut c, 5);
    accept(&mut c, 6);
    assert!(c.is_session(5) && c.is_session(6) && !c.is_session(7));
    assert_eq!(c.sessions(), vec![5, 6]);
    assert!(c.may_control(5));
    c.on_message(3, [0; 16], &json!({"t":"bye","from":5}));
    assert_eq!(c.sessions(), vec![6]);
}

#[test]
fn what_a_viewer_may_say_is_what_the_page_would_accept_clamped_the_same_way() {
    let a = |m: serde_json::Value| viewer_act(&m);
    assert_eq!(a(json!({"t":"input","k":"mm","x":0.5,"y":2.0})), Some(ViewerAct::Input(InputEvent::MouseMove { x: 0.5, y: 1.0 })));
    assert_eq!(a(json!({"t":"input","k":"mm","x":-3,"y":"x"})), Some(ViewerAct::Input(InputEvent::MouseMove { x: 0.0, y: 0.0 })));
    assert_eq!(a(json!({"t":"input","k":"md","b":0})), Some(ViewerAct::Input(InputEvent::MouseDown { b: 0 })));
    assert_eq!(a(json!({"t":"input","k":"mu","b":2})), Some(ViewerAct::Input(InputEvent::MouseUp { b: 2 })));
    assert_eq!(a(json!({"t":"input","k":"wh","dx":0,"dy":-120})), Some(ViewerAct::Input(InputEvent::Wheel { dx: 0, dy: -120 })));
    assert_eq!(a(json!({"t":"input","k":"wh","dx":0,"dy":99999})), Some(ViewerAct::Input(InputEvent::Wheel { dx: 0, dy: 2400 })));
    assert_eq!(a(json!({"t":"input","k":"kd","code":"KeyA"})), Some(ViewerAct::Input(InputEvent::KeyDown { code: "KeyA".into() })));
    assert_eq!(a(json!({"t":"input","k":"ku","code":"Enter"})), Some(ViewerAct::Input(InputEvent::KeyUp { code: "Enter".into() })));
    assert_eq!(a(json!({"t":"input","k":"lang"})), Some(ViewerAct::Input(InputEvent::NextLayout)));
    assert_eq!(a(json!({"t":"ctrl","op":"refresh"})), Some(ViewerAct::Refresh));
    // everything else the viewer may send is not for a PC nobody is signed in to
    for m in [
        json!({"t":"input","k":"kd","code":"NoSuchKey"}), json!({"t":"input","k":"kd","code":"x".repeat(25)}), json!({"t":"input","k":"kd"}), json!({"t":"input","k":"zz"}),
        json!({"t":"input","b":1}), json!({"t":"ctrl","op":"sas"}), json!({"t":"ctrl","op":"lock"}), json!({"t":"ctrl","op":"restart"}), json!({"t":"ctrl","op":"cfg","fps":60}),
        json!({"t":"ctrl","op":"fa","l":5}), json!({"t":"file","op":"offer"}), json!({"t":"clip","text":"x"}), json!({"t":"rtc","op":"offer"}), json!({"t":"input"}), json!(5), json!(null),
    ] {
        assert_eq!(viewer_act(&m), None, "{m}");
    }
}

#[test]
fn a_picture_is_addressed_like_the_relay_expects() {
    let b = frame_binary(0x0102_0304, &[0xFF, 0xD8, 9, 9]);
    assert_eq!(b, vec![1, 2, 3, 4, 1, 0xFF, 0xD8, 9, 9], "[u32 BE viewer][1 = JPEG][payload]");
}
