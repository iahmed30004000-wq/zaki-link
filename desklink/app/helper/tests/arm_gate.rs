//! The security gates around arming, in-process (no service, no registry, no elevation):
//! service-mode agent lifecycle (one client, expiry, stop), the client-image / session checks,
//! SAS truthfulness against a fake service, the real-DACL trusted-location checker and the
//! admin-only control pipe.

mod common;

use common::*;
use zakilink_helper::winutil::StopSignal;
use std::sync::Arc;
use std::time::{Duration, Instant};
use zakilink_helper::agent::ServeEnd;
use zakilink_helper::pipe::ServerPipe;
use zakilink_helper::shared::client::{self, Incoming};
use zakilink_helper::shared::proto::*;
use zakilink_helper::{agent, trust, winutil};

/* ------------------------------------------------------------- service-mode agent lifecycle */

#[test]
fn one_shot_agent_exits_when_its_client_leaves() {
    let srv = TestServer::start_cfg(|c| {
        c.one_shot = true;
        c.verify_client = true; // this test process is in the agent's session
        c.expires = Some(Duration::from_secs(60));
    });
    {
        let mut c = srv.connect();
        hello_ack(&mut c);
        c.enable(cfg(10, 50, 50)).unwrap();
        c.beat().unwrap();
        // client drops here
    }
    let end = srv.join_end(Duration::from_secs(10));
    assert_eq!(end, Some(ServeEnd::ClientLeft), "the app's session ending must end the arming");
}

#[test]
fn agent_stops_serving_when_the_arming_window_runs_out() {
    let srv = TestServer::start_cfg(|c| {
        c.one_shot = true;
        c.expires = Some(Duration::from_millis(1500));
    });
    let t0 = Instant::now();
    let end = srv.join_end(Duration::from_secs(10));
    assert_eq!(end, Some(ServeEnd::Expired));
    assert!(t0.elapsed() < Duration::from_secs(5), "took {:?}", t0.elapsed());
}

#[test]
fn window_expiry_also_cuts_an_active_connection() {
    let srv = TestServer::start_cfg(|c| {
        c.one_shot = true;
        c.expires = Some(Duration::from_secs(3));
    });
    let mut c = srv.connect();
    hello_ack(&mut c);
    c.enable(cfg(10, 50, 50)).unwrap();
    let t0 = Instant::now();
    let mut cut = false;
    while t0.elapsed() < Duration::from_secs(10) {
        c.beat().ok();
        if c.recv(Duration::from_millis(200)).is_err() {
            cut = true;
            break;
        }
    }
    assert!(cut, "an active connection must not outlive the arming window");
    assert_eq!(srv.join_end(Duration::from_secs(5)), Some(ServeEnd::Expired));
}

#[test]
fn stop_signal_ends_the_agent_even_with_a_client_connected() {
    // dev mode (not one-shot): stop is the only way out
    let srv = TestServer::start();
    let mut c = srv.connect();
    hello_ack(&mut c);
    c.enable(cfg(10, 50, 50)).unwrap();
    // dropping the TestServer sets stop and joins: it must return promptly (not hang on the client)
    let t0 = Instant::now();
    drop(srv);
    assert!(t0.elapsed() < Duration::from_secs(5), "stop took {:?}", t0.elapsed());
    drop(c);
}

/* ------------------------------------------------------------- client checks */

#[test]
fn a_client_with_the_wrong_image_is_rejected_and_does_not_end_the_arming() {
    let srv = TestServer::start_cfg(|c| {
        c.one_shot = true;
        c.expires = Some(Duration::from_secs(60));
        c.client_image = Some(r"C:\Users\Someone\AppData\Local\Zaki Link\zakilink.exe".into());
    });
    let mut c = srv.connect();
    c.hello().ok();
    let mut got = None;
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end && got.is_none() {
        match c.recv(Duration::from_millis(100)) {
            Ok(Some(Incoming::Ctrl(HelperMsg::Err { code }))) => got = Some(code),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert_eq!(got.as_deref(), Some("client_rejected"));
    drop(c);
    // it is still serving (the rejected client did not count as a session): a second try is answered again
    let mut c2 = srv.connect();
    c2.hello().ok();
    let mut again = false;
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end && !again {
        if let Ok(Some(Incoming::Ctrl(HelperMsg::Err { code }))) = c2.recv(Duration::from_millis(100)) {
            again = code == "client_rejected";
        }
    }
    assert!(again);
    drop(c2);
}

#[test]
fn a_client_with_the_right_image_is_served() {
    let me = std::env::current_exe().unwrap().to_string_lossy().into_owned();
    let srv = TestServer::start_cfg(|c| {
        c.client_image = Some(me);
        c.verify_client = true;
    });
    let mut c = srv.connect();
    let (p, _, _) = hello_ack(&mut c);
    assert_eq!(p, PROTO);
}

/// 8-3d: the bridge agent's only client is the process whose pid it was given (the service), checked on the real pipe.
#[test]
fn the_bridge_agent_serves_only_the_pid_it_was_given() {
    let wrong = std::process::id().wrapping_add(1);
    let srv = TestServer::start_cfg(|c| c.client_pid = Some(wrong));
    let mut c = srv.connect();
    c.hello().ok();
    let mut got = None;
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end && got.is_none() {
        match c.recv(Duration::from_millis(100)) {
            Ok(Some(Incoming::Ctrl(HelperMsg::Err { code }))) => got = Some(code),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert_eq!(got.as_deref(), Some("client_rejected"), "another pid is not the service");
    drop(c);

    let srv = TestServer::start_cfg(|c| c.client_pid = Some(std::process::id()));
    let mut c = srv.connect();
    let (p, _, _) = hello_ack(&mut c);
    assert_eq!(p, PROTO, "the right pid is served");
}

/* ------------------------------------------------------------- SAS truthfulness (fake service) */

/// A fake service pipe that answers every request with `reply` (K = sent, P = policy off ...).
fn fake_service(reply: u8) -> (String, Arc<StopSignal>, std::thread::JoinHandle<Vec<u8>>) {
    let name = format!("{}-fakesvc", unique_pipe());
    let sid = winutil::current_user_sid().unwrap();
    let pipe = ServerPipe::create(&name, &agent::dev_sddl(&sid).unwrap()).unwrap();
    let stop = Arc::new(StopSignal::new());
    let st = stop.clone();
    let th = std::thread::spawn(move || {
        let mut seen = Vec::new();
        while pipe.connect(&st).is_ok() {
            let mut b = [0u8; 1];
            if pipe.read_exact_timeout(&mut b, 2000).is_ok() {
                seen.push(b[0]);
                let _ = pipe.write_all(&[reply], 1000);
            }
            std::thread::sleep(Duration::from_millis(30));
            pipe.disconnect();
        }
        seen
    });
    (name, stop, th)
}

fn sas_result(reply: u8) -> (bool, (bool, String), Vec<u8>) {
    let (svc, stop, th) = fake_service(reply);
    let srv = TestServer::start_cfg(|c| c.sas_pipe = svc.clone());
    let mut c = srv.connect();
    let (_, _, ready) = hello_ack(&mut c);
    c.enable(cfg(10, 50, 50)).unwrap();
    c.sas().unwrap();
    let mut res = None;
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end && res.is_none() {
        if let Ok(Some(Incoming::Ctrl(HelperMsg::Sas { ok, code }))) = c.recv(Duration::from_millis(100)) {
            res = Some((ok, code));
        }
    }
    drop(c);
    drop(srv);
    stop.set();
    let seen = th.join().unwrap();
    (ready, res.expect("no Sas result"), seen)
}

#[test]
fn sas_is_reported_sent_only_when_the_service_says_so() {
    let (ready, (ok, code), seen) = sas_result(b'K');
    assert!(ready, "the service said a request would work: sas_ready");
    assert_eq!((ok, code.as_str()), (true, "sent"));
    assert!(seen.contains(&b'Q') && seen.contains(&b'S'), "agent asked the service (query + send): {seen:?}");
}

#[test]
fn sas_policy_off_is_reported_as_a_failure_and_sas_ready_is_false() {
    let (ready, (ok, code), _) = sas_result(b'P');
    assert!(!ready, "policy not allowing services: sas_ready must be false");
    assert_eq!((ok, code.as_str()), (false, "policy"));
}

#[test]
fn sas_other_failures_are_reported_with_their_reason() {
    for (byte, want) in [(b'D', "no_dll"), (b'R', "rate"), (b'U', "denied")] {
        let (_, (ok, code), _) = sas_result(byte);
        assert_eq!((ok, code.as_str()), (false, want));
    }
}

#[test]
fn an_unreachable_service_is_a_failure_not_a_success() {
    let srv = TestServer::start(); // sas pipe does not exist
    let mut c = srv.connect();
    let (_, _, ready) = hello_ack(&mut c);
    assert!(!ready);
    c.enable(cfg(10, 50, 50)).unwrap();
    c.sas().unwrap();
    let mut res = None;
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end && res.is_none() {
        if let Ok(Some(Incoming::Ctrl(HelperMsg::Sas { ok, code }))) = c.recv(Duration::from_millis(100)) {
            res = Some((ok, code));
        }
    }
    assert_eq!(res, Some((false, "service".to_string())));
}

/* ------------------------------------------------------------- real DACL checks */

#[test]
fn the_acl_checker_rejects_a_user_writable_directory_and_accepts_system_ones() {
    // the user's temp directory: owned by the user, user has full control: must fail
    let tmp = std::env::temp_dir().join(format!("zl-acl-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let r = trust::check_path(&tmp);
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(r.is_err(), "a user-owned temp dir must not be trusted");

    // the real Windows directory is admin-only
    assert!(trust::check_path(std::path::Path::new(r"C:\Windows\System32")).is_ok(), "System32 must pass");
}

#[test]
fn a_helper_outside_program_files_is_not_a_trusted_location() {
    let me = std::env::current_exe().unwrap(); // in a cargo target dir: user-writable
    let r = trust::verify_trusted_location(&me);
    assert!(r.is_err(), "{r:?}");
}

#[test]
fn the_installed_location_is_resolved_with_the_known_folder_api_not_the_environment() {
    use zakilink_helper::shared::paths;
    let real = paths::program_files().expect("known folder");
    // lying through the environment must change nothing
    let saved = std::env::var_os("ProgramFiles");
    std::env::set_var("ProgramFiles", r"C:\Users\Public\Evil");
    let after = paths::program_files().expect("known folder");
    let dir = paths::install_dir().unwrap();
    match saved {
        Some(v) => std::env::set_var("ProgramFiles", v),
        None => std::env::remove_var("ProgramFiles"),
    }
    assert_eq!(real, after);
    assert!(dir.starts_with(&real));
    assert!(dir.ends_with("Zaki Link Helper"));
    assert_eq!(zakilink_helper::install::installed_exe(), dir.join("zakilink-helper.exe"));
}

/* ------------------------------------------------------------- admin-only control pipe */

#[test]
fn the_admin_control_pipe_refuses_a_non_elevated_user() {
    let name = format!("{}-ctl", unique_pipe());
    let pipe = ServerPipe::create(&name, ADMIN_CTL_SDDL).unwrap();
    let dacl = pipe.dacl_string();
    assert!(dacl.starts_with("D:P") && dacl.contains("(A;;GA;;;SY)") && dacl.contains(";;;BA)"), "{dacl}");
    assert_eq!(dacl.matches("(A;").count(), 2, "{dacl}");
    let r = std::fs::OpenOptions::new().read(true).write(true).open(client::pipe_path(&name));
    if zakilink_helper::install::is_elevated() {
        eprintln!("test process is elevated: the DACL allows it, skipping the denial check");
    } else {
        let e = r.expect_err("a non-elevated process must not even open the admin pipe");
        assert_eq!(e.raw_os_error(), Some(5), "expected ERROR_ACCESS_DENIED, got {e}");
    }
    drop(pipe);
}

#[test]
fn pipe_client_identity_reports_the_real_token() {
    // a pipe the current user may open; the identity the server sees must say elevated or not truthfully
    let name = format!("{}-id", unique_pipe());
    let sid = winutil::current_user_sid().unwrap();
    let pipe = ServerPipe::create(&name, &agent::dev_sddl(&sid).unwrap()).unwrap();
    let stop = Arc::new(StopSignal::new());
    let st = stop.clone();
    let th = std::thread::spawn(move || {
        pipe.connect(&st).unwrap();
        let mut b = [0u8; 1];
        pipe.read_exact_timeout(&mut b, 3000).unwrap(); // impersonation is only possible after a read
        let id = winutil::pipe_client_identity(pipe.raw()).unwrap();
        pipe.disconnect();
        id
    });
    let mut c = client::connect(&name, None).unwrap();
    c.beat().unwrap(); // any bytes will do
    let id = th.join().unwrap();
    assert_eq!(id.elevated_admin, zakilink_helper::install::is_elevated());
    assert_eq!(Some(id.session), winutil::own_session());
    drop(c);
}

/* ------------------------------------------------------------- held input (finding b) */

#[test]
fn injector_records_only_valid_keys_caps_the_set_and_releases_everything_on_a_desktop_switch() {
    use zakilink_helper::inject::{Counters, Injector};
    use zakilink_helper::shared::input_event::{InputEvent, MAX_HELD_KEYS};
    let counters = Arc::new(Counters::default());
    let mut inj = Injector::new(false, false, counters.clone()); // never calls SendInput

    // unknown key codes are neither recorded nor counted (previously every KeyDown code was stored without bound)
    for i in 0..500 {
        inj.apply(InputEvent::KeyDown { code: format!("Bogus{i}") });
    }
    assert_eq!(inj.held_counts(), (0, 0));
    assert_eq!(counters.inputs.load(std::sync::atomic::Ordering::SeqCst), 0);

    // real keys count, the set stops at the cap
    let real: Vec<String> = (b'A'..=b'Z').map(|c| format!("Key{}", c as char)).chain((0..10).map(|d| format!("Digit{d}"))).collect();
    for c in &real {
        inj.apply(InputEvent::KeyDown { code: c.clone() });
    }
    inj.apply(InputEvent::MouseDown { b: 0 });
    inj.apply(InputEvent::MouseDown { b: 9 }); // not a button
    assert_eq!(inj.held_counts(), (MAX_HELD_KEYS, 1));

    // the desktop switched: everything held is lifted once, and nothing is left to release twice
    inj.release_all();
    assert_eq!(inj.held_counts(), (0, 0));
    inj.release_all();
    assert_eq!(inj.held_counts(), (0, 0));
}

/* ------------------------------------------------------------- nonce, first-client window, SACL */

#[test]
fn a_hello_without_the_arming_nonce_is_refused_and_does_not_end_the_arming() {
    let nonce = "0123456789abcdef0123456789abcdef".to_string();
    let n2 = nonce.clone();
    let srv = TestServer::start_cfg(move |c| {
        c.one_shot = true;
        c.nonce = Some(n2);
        c.expires = Some(Duration::from_secs(60));
    });
    // a same-user process that knows the pipe name but not the secret
    let mut bad = srv.connect();
    bad.hello().ok();
    let mut got = None;
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end && got.is_none() {
        match bad.recv(Duration::from_millis(100)) {
            Ok(Some(Incoming::Ctrl(HelperMsg::Err { code }))) => got = Some(code),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert_eq!(got.as_deref(), Some("bad_nonce"));
    drop(bad);
    // wrong value too
    let mut wrong = srv.connect();
    wrong.hello_with(Some(&"f".repeat(32))).ok();
    drop(wrong);
    // the real app still gets in: the failed attempts did not end the arming
    let mut ok = srv.connect();
    ok.hello_with(Some(&nonce)).unwrap();
    match ok.recv(Duration::from_secs(3)).unwrap() {
        Some(Incoming::Ctrl(HelperMsg::HelloAck { proto, .. })) => assert_eq!(proto, PROTO),
        other => panic!("expected HelloAck, got {}", describe(&other)),
    }
}

#[test]
fn the_agent_leaves_when_no_verified_client_shows_up_in_time() {
    let srv = TestServer::start_cfg(|c| {
        c.one_shot = true;
        c.expires = Some(Duration::from_secs(60));
        c.first_client_within = Some(Duration::from_millis(1200));
    });
    let t0 = Instant::now();
    assert_eq!(srv.join_end(Duration::from_secs(10)), Some(ServeEnd::NoClient));
    assert!(t0.elapsed() < Duration::from_secs(5));
}

#[test]
fn rejected_clients_do_not_extend_the_first_client_window() {
    let srv = TestServer::start_cfg(|c| {
        c.one_shot = true;
        c.nonce = Some("0123456789abcdef0123456789abcdef".into());
        c.first_client_within = Some(Duration::from_millis(2500));
    });
    // keep poking with the wrong secret: the window still closes on time
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(1500) {
        if let Ok(mut c) = client::connect(&srv.name, None) {
            c.hello().ok();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(srv.join_end(Duration::from_secs(10)), Some(ServeEnd::NoClient));
}

#[test]
fn the_agent_pipe_carries_a_medium_integrity_label() {
    use zakilink_helper::shared::proto::{pipe_sddl, PIPE_LABEL_SACL};
    assert_eq!(PIPE_LABEL_SACL, "S:(ML;;NW;;;ME)");
    assert!(pipe_sddl("S-1-5-21-1-2-3-1001").unwrap().ends_with(PIPE_LABEL_SACL));
    assert!(agent::dev_sddl("S-1-5-21-1-2-3-1001").unwrap().ends_with(PIPE_LABEL_SACL));
    // and the pipe really is created with it (the user's own medium-integrity process can still open it)
    let srv = TestServer::start();
    let mut c = srv.connect();
    hello_ack(&mut c);
}

#[test]
fn a_connect_wait_does_not_wake_up_periodically() {
    // an idle one-shot agent waiting for its client sleeps on events: its CPU time stays ~0 over a few seconds
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    fn cpu_100ns() -> u64 {
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe {
            let _ = GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
        }
        let f = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        f(k) + f(u)
    }
    let srv = TestServer::start_cfg(|c| {
        c.one_shot = true;
        c.expires = Some(Duration::from_secs(60));
    });
    std::thread::sleep(Duration::from_millis(300));
    let before = cpu_100ns();
    std::thread::sleep(Duration::from_secs(3));
    let used_ms = (cpu_100ns() - before) / 10_000;
    assert!(used_ms < 150, "an idle armed agent used {used_ms} ms of CPU in 3 s");
    drop(srv);
}
