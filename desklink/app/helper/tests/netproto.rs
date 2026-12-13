//! 8-3b: the SERVICE stays without any network; a separate low-rights process (zakilink-net, runs as LocalService) does the relay link and talks
//! to the service over a restricted pipe whose language is closed and tiny. This is that language (pure, tested here) and the guard that the
//! service never grows network code of its own.
use zakilink_helper::shared::netproto::{self, NetMsg, NetState, SvcMsg};

const START: &str = r#"{"op":"start","relay":"wss://relay.example.test","id":123456789,"key":"kkkkkkkkkkkkkkkkkkkkkkkk","password":"ABCD2345","name":"PC-1","max_sessions":1}"#;

#[test]
fn the_service_can_only_start_or_stop_the_net_process() {
    match netproto::parse_svc(START.as_bytes()).unwrap() {
        SvcMsg::Start(s) => {
            assert_eq!((s.id, s.max_sessions, s.name.as_str(), s.relay.as_str()), (123456789, 1, "PC-1", "wss://relay.example.test"));
        }
        _ => panic!("not a start"),
    }
    assert!(matches!(netproto::parse_svc(br#"{"op":"stop"}"#).unwrap(), SvcMsg::Stop));
    // nothing else, no extra keys, no junk
    for bad in [
        r#"{"op":"run","cmd":"calc.exe"}"#, r#"{"op":"stop","x":1}"#, r#"{"op":"status","state":"online"}"#, r#"{"op":"accepted","from":1}"#, "", "[]", "null", "{}",
        r#"{"op":"start"}"#,
    ] {
        assert!(netproto::parse_svc(bad.as_bytes()).is_err(), "{bad}");
    }
    let extra = START.replace(r#""max_sessions":1"#, r#""max_sessions":1,"exe":"c:\\x.exe""#);
    assert!(netproto::parse_svc(extra.as_bytes()).is_err(), "unknown keys are refused");
}

#[test]
fn the_start_message_is_bounded_and_never_prints_its_secrets() {
    for (from, to) in [("123456789", "99"), ("\"kkkkkkkkkkkkkkkkkkkkkkkk\"", "\"short\""), (r#""ABCD2345""#, r#""""#), ("\"PC-1\"", &format!("\"{}\"", "x".repeat(65)))] {
        let m = START.replace(from, to);
        assert!(netproto::parse_svc(m.as_bytes()).is_err(), "{to}");
    }
    let long = format!("{}{}", START, " ".repeat(netproto::MAX_LINE));
    assert!(netproto::parse_svc(long.as_bytes()).is_err());
    let SvcMsg::Start(s) = netproto::parse_svc(START.as_bytes()).unwrap() else { panic!() };
    let t = format!("{s:?}");
    assert!(!t.contains("ABCD2345") && !t.contains("kkkkkkkk"), "{t}");
}

#[test]
fn the_net_process_can_only_report_status_and_who_came_and_went() {
    assert_eq!(netproto::parse_net(br#"{"op":"status","state":"online"}"#).unwrap(), NetMsg::Status { state: NetState::Online, code: None });
    assert_eq!(netproto::parse_net(br#"{"op":"status","state":"refused","code":"id_taken"}"#).unwrap(), NetMsg::Status { state: NetState::Refused, code: Some("id_taken".into()) });
    assert_eq!(netproto::parse_net(br#"{"op":"accepted","from":42}"#).unwrap(), NetMsg::Accepted { from: 42 });
    assert_eq!(netproto::parse_net(br#"{"op":"ended","from":42}"#).unwrap(), NetMsg::Ended { from: 42 });
    // it cannot ask the service for anything else: no arming, no files, no commands
    for bad in [
        r#"{"op":"arm","minutes":60}"#, r#"{"op":"start"}"#, r#"{"op":"exec","cmd":"x"}"#, r#"{"op":"status","state":"root"}"#, r#"{"op":"status"}"#,
        r#"{"op":"status","state":"online","extra":1}"#, r#"{"op":"accepted","from":"x"}"#, r#"{"op":"accepted","from":-1}"#, r#"{"op":"accepted","from":4294967296}"#,
        r#"{"op":"status","state":"refused","code":"<script>"}"#, "", "[]",
    ] {
        assert!(netproto::parse_net(bad.as_bytes()).is_err(), "{bad}");
    }
    let code = format!(r#"{{"op":"status","state":"refused","code":"{}"}}"#, "a".repeat(40));
    assert!(netproto::parse_net(code.as_bytes()).is_err(), "codes are short words");
}

#[test]
fn lines_round_trip() {
    let m = NetMsg::Accepted { from: 7 };
    let b = netproto::encode_line(&m);
    assert!(b.ends_with(b"\n"));
    assert_eq!(netproto::parse_net(&b[..b.len() - 1]).unwrap(), m);
}

#[test]
fn the_relay_address_is_https_like_or_loopback_only() {
    for ok in ["wss://link.example.test", "wss://link.example.test:8443", "wss://1.2.3.4", "ws://127.0.0.1:8081", "ws://localhost:9"] {
        assert!(netproto::relay_url_ok(ok), "{ok}");
    }
    for bad in [
        "", "ws://relay.example.test", "http://x.test", "https://x.test", "wss://", "wss://user:pw@x.test", "wss://x.test/path", "wss://x.test?x=1", "wss://x.test#f",
        "ws://127.0.0.1.evil.test", "wss://x y.test", "file:///c:/x", "wss://x.test\n", &format!("wss://{}.test", "a".repeat(300)),
    ] {
        assert!(!netproto::relay_url_ok(bad), "{bad:?}");
    }
}

#[test]
fn nothing_runs_unless_everything_was_chosen() {
    // service mode (unattended) AND the separate pre-login switch AND the stored credentials: all three, else nothing is started
    assert!(netproto::should_run(true, true, true));
    for (u, p, c) in [(false, true, true), (true, false, true), (true, true, false), (false, false, false), (false, true, false), (true, false, false)] {
        assert!(!netproto::should_run(u, p, c), "{u} {p} {c}");
    }
}

#[test]
fn the_restart_delay_grows_and_stops_growing() {
    let d: Vec<u64> = (0..8).map(netproto::restart_delay_ms).collect();
    assert_eq!(d[0], 2_000);
    assert!(d.windows(2).all(|w| w[1] >= w[0]));
    assert_eq!(*d.last().unwrap(), 60_000);
}

/// The promise of the design: the service (and the helper in general) has NO network code and no network dependency.
#[test]
fn the_helper_itself_has_no_network_code() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    for dep in ["tungstenite", "rustls", "native-tls", "openssl", "reqwest", "hyper", "tokio", "ureq", "curl", "socket2", "mio"] {
        assert!(!manifest.contains(dep), "Cargo.toml mentions {dep}");
    }
    let mut stack = vec![root.join("src")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
                let t = std::fs::read_to_string(&p).unwrap();
                let code: String = t.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
                for w in ["std::net", "TcpStream", "UdpSocket", "tungstenite", "WSAStartup", "WinHttp", "InternetOpen", "Win32_Networking", "getaddrinfo"] {
                    assert!(!code.contains(w), "{}: network code ({w})", p.display());
                }
            }
        }
    }
}

#[test]
fn the_pipe_to_the_net_process_is_for_the_service_and_localservice_only() {
    use zakilink_helper::shared::proto::NET_PIPE_SDDL;
    assert!(NET_PIPE_SDDL.starts_with("D:P"), "protected: nothing inherited");
    let sids: Vec<&str> = NET_PIPE_SDDL.split('(').skip(1).map(|a| a.trim_end_matches(')').rsplit(';').next().unwrap()).collect();
    assert_eq!(sids, ["SY", "LS"], "nobody else, not even Administrators or Everyone");
}
