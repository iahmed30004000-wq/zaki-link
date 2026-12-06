//! In-process tests of the agent's pipe server and the app-side client: happy path, hostile
//! frames, a client that vanishes mid-frame, reconnect, the lease watchdog, the pipe ACL, and the
//! server-image-path check.

mod common;

use common::*;
use std::fs::OpenOptions;
use std::io::Write;
use std::time::{Duration, Instant};
use zakilink_helper::agent;
use zakilink_helper::pipe::ServerPipe;
use zakilink_helper::shared::client::{self, Incoming};
use zakilink_helper::shared::input_event::InputEvent;
use zakilink_helper::shared::proto::*;
use zakilink_helper::winutil::{self, SecurityDescriptor};

/// Opens the pipe raw, waiting while the single pipe instance is still busy with the previous client.
fn raw_retry(name: &str) -> std::fs::File {
    let t0 = Instant::now();
    loop {
        match OpenOptions::new().read(true).write(true).open(client::pipe_path(name)) {
            Ok(f) => return f,
            Err(e) => {
                assert!(t0.elapsed() < Duration::from_secs(8), "cannot open pipe: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[test]
fn happy_path_hello_enable_input_sas() {
    let srv = TestServer::start();
    let mut c = srv.connect();
    let (p, ver, sas_ready) = hello_ack(&mut c);
    assert_eq!(p, PROTO);
    assert_eq!(ver, env!("CARGO_PKG_VERSION"));
    assert!(!sas_ready);

    c.enable(cfg(10, 50, 50)).unwrap();
    // armed on the Default desktop: Watching, reports Desk{secure:false}
    match c.recv(Duration::from_secs(3)).unwrap() {
        Some(Incoming::Ctrl(HelperMsg::Desk { secure })) => assert!(!secure),
        other => panic!("expected Desk, got {}", describe(&other)),
    }
    // input is only injected on the secure desktop: while Watching it is ignored, not an error
    c.input(InputEvent::KeyDown { code: "KeyA".into() }).unwrap();
    c.beat().unwrap();
    // SAS goes to the (absent) service and is answered with an error, the connection survives
    c.sas().unwrap();
    let t0 = Instant::now();
    loop {
        match c.recv(Duration::from_secs(3)).unwrap() {
            Some(Incoming::Ctrl(HelperMsg::Alive)) if t0.elapsed() < Duration::from_secs(5) => continue, // heartbeats may interleave
            Some(Incoming::Ctrl(HelperMsg::Sas { ok, code })) => {
                assert_eq!((ok, code.as_str()), (false, "service"));
                break;
            }
            other => panic!("expected a failed Sas result, got {}", describe(&other)),
        }
    }
    c.disable().unwrap();
    c.beat().unwrap();
    // once disarmed it goes quiet. A heartbeat the helper had already queued before it saw `disable` may still arrive (on a slow
    // machine that is what happens): that is tolerated, anything else is not, and it must stop.
    let mut late_alive = 0;
    loop {
        match c.recv(Duration::from_millis(300)).unwrap() {
            None => break,
            Some(Incoming::Ctrl(HelperMsg::Alive)) if late_alive < 3 => late_alive += 1,
            other => panic!("expected silence after disable, got {}", describe(&other)),
        }
    }
}

#[test]
fn rejects_requests_before_hello() {
    let srv = TestServer::start();
    let mut c = srv.connect();
    c.beat().unwrap();
    match c.recv(Duration::from_secs(3)).unwrap() {
        Some(Incoming::Ctrl(HelperMsg::Err { code })) => assert_eq!(code, "no_hello"),
        other => panic!("expected no_hello, got {}", describe(&other)),
    }
}

#[test]
fn oversize_frame_drops_the_connection_and_server_recovers() {
    let srv = TestServer::start();
    {
        let mut c = connect_retry(&srv.name, Duration::from_secs(8));
        // header announcing a 1 MiB control message: far above the 4 KiB cap
        let mut h = (1024u32 * 1024).to_le_bytes().to_vec();
        h.push(KIND_CTRL);
        c.write_raw(&h).unwrap();
        // the agent must hang up without waiting for (or allocating) a megabyte
        let t0 = Instant::now();
        loop {
            match c.try_recv() {
                Err(_) => break,
                Ok(_) => assert!(t0.elapsed() < Duration::from_secs(3), "connection not dropped"),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    // a JPEG-kind frame from the app is a violation too (it must never be accepted in this direction)
    {
        let mut c = connect_retry(&srv.name, Duration::from_secs(8));
        let mut h = 4u32.to_le_bytes().to_vec();
        h.push(KIND_JPEG);
        h.extend_from_slice(&[1, 2, 3, 4]);
        c.write_raw(&h).unwrap();
        let t0 = Instant::now();
        let mut got_err = false;
        loop {
            match c.try_recv() {
                Ok(Some(Incoming::Ctrl(HelperMsg::Err { code }))) => {
                    assert_eq!(code, "bad_kind");
                    got_err = true;
                }
                Ok(_) => {}
                Err(_) => break,
            }
            assert!(t0.elapsed() < Duration::from_secs(3), "connection not dropped");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(got_err);
    }
    // the server is still healthy
    let mut c = srv.connect();
    hello_ack(&mut c);
}

#[test]
fn client_dropping_mid_frame_then_reconnect() {
    let srv = TestServer::start();
    {
        let mut f = raw_retry(&srv.name);
        f.write_all(&[9, 0, 0]).unwrap(); // 3 of 5 header bytes, then vanish
    }
    // the agent notices the broken pipe and serves the next client
    let mut c = srv.connect();
    let (p, _, _) = hello_ack(&mut c);
    assert_eq!(p, PROTO);
    drop(c);
    // and again: reconnect works repeatedly
    for _ in 0..3 {
        let mut c = srv.connect();
        hello_ack(&mut c);
    }
}

#[test]
fn half_a_payload_then_vanish() {
    let srv = TestServer::start();
    {
        let mut f = raw_retry(&srv.name);
        let mut h = 40u32.to_le_bytes().to_vec();
        h.push(KIND_CTRL);
        h.extend_from_slice(b"{\"t\":\"Hel"); // 9 of 40 payload bytes
        f.write_all(&h).unwrap();
    }
    let mut c = srv.connect();
    hello_ack(&mut c);
}

#[test]
fn wrong_protocol_version_is_told_to_update() {
    let srv = TestServer::start();
    let mut c = srv.connect();
    c.send(&AppMsg::Hello { proto: PROTO + 7, nonce: None }).unwrap();
    match c.recv(Duration::from_secs(3)).unwrap() {
        Some(Incoming::Ctrl(HelperMsg::HelloAck { proto, .. })) => assert_eq!(proto, PROTO),
        other => panic!("expected HelloAck, got {}", describe(&other)),
    }
    // and then the agent hangs up
    let t0 = Instant::now();
    while c.try_recv().is_ok() {
        assert!(t0.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A client that arms the agent and then neither reads nor beats must be dropped by the lease
/// watchdog within ~8 s, and a fresh client must then be accepted.
#[test]
fn watchdog_drops_a_silent_armed_client() {
    let srv = TestServer::start();
    let t0 = Instant::now();
    let mut stuck = srv.connect();
    stuck.hello().unwrap();
    stuck.enable(cfg(30, 50, 100)).unwrap();
    // ... and now: no reads, no beats. The single pipe instance is taken until the watchdog fires.
    let mut c2 = connect_retry(&srv.name, Duration::from_secs(9));
    let waited = t0.elapsed();
    assert!(waited < Duration::from_secs(8), "took {waited:?}");
    assert!(waited >= Duration::from_secs(4), "dropped suspiciously early: {waited:?}");
    let (p, _, _) = hello_ack(&mut c2);
    assert_eq!(p, PROTO);
    drop(stuck);
}

#[test]
fn unarmed_idle_client_does_not_hold_the_pipe_forever() {
    let srv = TestServer::start();
    let t0 = Instant::now();
    let _idle = srv.connect(); // connects and says nothing
    let mut c2 = connect_retry(&srv.name, Duration::from_secs(14));
    assert!(t0.elapsed() < Duration::from_secs(13));
    hello_ack(&mut c2);
}

/* ------------------------------------------------------------- security */

#[test]
fn pipe_acl_denies_principals_not_in_the_dacl() {
    // a pipe whose DACL grants SYSTEM + some OTHER user only: the current user must be denied
    let name = unique_pipe();
    let other = pipe_sddl("S-1-5-21-111111111-222222222-333333333-1001").unwrap();
    let pipe = ServerPipe::create(&name, &other).unwrap();
    let err = OpenOptions::new().read(true).write(true).open(client::pipe_path(&name)).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(5), "expected ERROR_ACCESS_DENIED, got {err}");
    // and the DACL that was really applied is exactly the protected 2-ACE list
    let dacl = pipe.dacl_string();
    assert!(dacl.starts_with("D:P"), "{dacl}");
    assert!(dacl.contains("(A;;GA;;;SY)"), "{dacl}");
    for banned in ["WD", "AU", "NU", "BU", "IU", "AN"] {
        assert!(!dacl.contains(banned), "{banned} in {dacl}");
    }
    drop(pipe);
}

#[test]
fn applied_dacl_for_the_user_pipe_is_exactly_system_plus_user() {
    let sid = winutil::current_user_sid().unwrap();
    let sd = SecurityDescriptor::from_sddl(&pipe_sddl(&sid).unwrap()).unwrap();
    assert!(sd.has_dacl());
    let s = sd.dacl_string();
    assert!(s.starts_with("D:P"), "{s}");
    assert_eq!(s.matches("(A;").count(), 2, "{s}");
    // the second ACE names the current user: as the raw SID, or (SDDL abbreviates well-known accounts) "LA" for the built-in
    // Administrator (RID 500, which is who a CI runner is); rights are read+write in either order
    let user_ace = s.split("(A;").skip(1).map(|a| a.trim_end_matches(')')).find(|a| !a.ends_with(";SY")).unwrap_or("");
    let trustee = user_ace.rsplit(';').next().unwrap_or("");
    assert!(trustee == sid || (trustee == "LA" && sid.ends_with("-500")), "{s}");
    assert!(user_ace.contains("GRGW") || user_ace.contains("GWGR"), "{s}");
}

#[test]
fn first_pipe_instance_flag_refuses_a_squatted_name() {
    let name = unique_pipe();
    let sid = winutil::current_user_sid().unwrap();
    let first = ServerPipe::create(&name, &agent::dev_sddl(&sid).unwrap()).unwrap();
    assert!(ServerPipe::create(&name, &agent::dev_sddl(&sid).unwrap()).is_err());
    drop(first);
}

#[test]
fn client_checks_the_server_image_path() {
    let srv = TestServer::start();
    // this test process IS the server: its own image path must be accepted ...
    let me = std::env::current_exe().unwrap();
    let ok = client::connect(&srv.name, Some(&me));
    assert!(ok.is_ok(), "{:?}", ok.err());
    drop(ok);
    // ... and any other path must be refused (pipe squatting by a different program)
    let t0 = Instant::now();
    let r = loop {
        match client::connect(&srv.name, Some(std::path::Path::new(r"C:\Program Files\ZakiLink\zakilink-helper.exe"))) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && e.to_string().contains("not the installed helper") => break e,
            Err(_) if t0.elapsed() < Duration::from_secs(8) => std::thread::sleep(Duration::from_millis(100)),
            other => panic!("expected a path mismatch, got {:?}", other.err()),
        }
    };
    assert_eq!(r.kind(), std::io::ErrorKind::PermissionDenied);
}

/* ------------------------------------------------------------- client stub */

#[test]
fn client_round_trip_against_a_stub_server_and_oversize_frame_rejection() {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{WriteFile, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};

    let name = unique_pipe();
    let w: Vec<u16> = client::pipe_path(&name).encode_utf16().chain(Some(0)).collect();
    let h = unsafe { CreateNamedPipeW(PCWSTR(w.as_ptr()), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 65536, 65536, 0, None) };
    assert!(!h.is_invalid());
    let hp = h.0 as usize;
    let th = std::thread::spawn(move || {
        let h = HANDLE(hp as *mut _);
        unsafe {
            let _ = ConnectNamedPipe(h, None);
            // 1) a valid control message, 2) a valid JPEG-kind frame, 3) a frame over the 4 MiB cap
            let ack = encode_helper(&HelperMsg::Desk { secure: true }).unwrap();
            let mut n = 0u32;
            WriteFile(h, Some(&ack), Some(&mut n), None).unwrap();
            let mut jpeg = vec![0u8; HEADER_LEN];
            jpeg.extend_from_slice(&[0xFF, 0xD8, 7, 7, 0xFF, 0xD9]);
            seal_jpeg_frame(&mut jpeg).unwrap();
            WriteFile(h, Some(&jpeg), Some(&mut n), None).unwrap();
            let mut evil = ((MAX_FRAME as u32) + 1).to_le_bytes().to_vec();
            evil.push(KIND_JPEG);
            WriteFile(h, Some(&evil), Some(&mut n), None).unwrap();
            std::thread::sleep(Duration::from_millis(1500));
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
    });

    let mut c = client::connect(&name, None).unwrap();
    match c.recv(Duration::from_secs(3)).unwrap() {
        Some(Incoming::Ctrl(HelperMsg::Desk { secure })) => assert!(secure),
        other => panic!("{}", describe(&other)),
    }
    match c.recv(Duration::from_secs(3)).unwrap() {
        Some(Incoming::Frame(f)) => {
            assert_eq!(&f[..client::FRAME_PREFIX], &[0u8; 5], "5 reserved zero bytes in front");
            assert_eq!(&f[client::FRAME_PREFIX..], &[0xFF, 0xD8, 7, 7, 0xFF, 0xD9]);
        }
        other => panic!("{}", describe(&other)),
    }
    // the oversize header is refused before any buffer is allocated
    let r = c.recv(Duration::from_secs(3));
    assert!(r.is_err(), "oversize frame must be an error, got {:?}", r.map(|m| describe(&m)));
    th.join().unwrap();
}
