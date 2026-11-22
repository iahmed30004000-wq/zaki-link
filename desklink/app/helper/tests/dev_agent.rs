//! End-to-end: spawn the real `zakilink-helper --dev-agent` (current-user ACL, injection disabled,
//! desktop treated as secure so the REAL current desktop is captured) and drive it through the
//! app-side client. Also the memory / handle soak.

mod common;

use common::*;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use zakilink_helper::gdi;
use zakilink_helper::shared::client::{self, Conn, Incoming};
use zakilink_helper::shared::input_event::InputEvent;
use zakilink_helper::shared::proto::*;

struct Agent {
    child: Child,
    pub name: String,
    inputs: Arc<AtomicUsize>,
    sas: Arc<AtomicUsize>,
}

impl Agent {
    fn start(force_secure: bool) -> Agent {
        let name = unique_pipe();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zakilink-helper"));
        cmd.args(["--dev-agent", "--pipe", &name, "--no-inject", "--sas-pipe", &format!("{name}-nosvc")]);
        if force_secure {
            cmd.arg("--force-secure");
        }
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().expect("spawn helper");
        let inputs = Arc::new(AtomicUsize::new(0));
        let sas = Arc::new(AtomicUsize::new(0));
        let (i2, s2) = (inputs.clone(), sas.clone());
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.starts_with("[dev] input") {
                    i2.fetch_add(1, Ordering::SeqCst);
                } else if line.starts_with("[dev] sas") {
                    s2.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        let t0 = Instant::now();
        while std::fs::metadata(client::pipe_path(&name)).is_err() {
            assert!(t0.elapsed() < Duration::from_secs(10), "dev agent did not create its pipe");
            if let Ok(Some(st)) = child.try_wait() {
                panic!("dev agent exited early: {st}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Agent { child, name, inputs, sas }
    }

    fn connect(&self) -> Conn {
        connect_retry(&self.name, Duration::from_secs(10))
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        // only the PID this test spawned
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn has_desktop() -> bool {
    gdi::set_dpi_aware();
    let (w, h) = gdi::primary_size();
    w > 0 && h > 0
}

/// Wait for the next JPEG frame, ignoring control messages. None on timeout.
fn next_frame(c: &mut Conn, wait: Duration) -> Option<Vec<u8>> {
    let end = Instant::now() + wait;
    while Instant::now() < end {
        match c.recv(Duration::from_millis(100)) {
            Ok(Some(Incoming::Frame(f))) => return Some(f),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn dev_agent_end_to_end() {
    if !has_desktop() {
        eprintln!("no interactive desktop: skipping");
        return;
    }
    let agent = Agent::start(true);
    let mut c = agent.connect();

    // Hello -> HelloAck(PROTO, version)
    c.hello().unwrap();
    match c.recv(Duration::from_secs(3)).unwrap() {
        Some(Incoming::Ctrl(HelperMsg::HelloAck { proto, ver, .. })) => {
            assert_eq!(proto, PROTO);
            assert_eq!(ver, env!("CARGO_PKG_VERSION"));
        }
        other => panic!("{}", describe(&other)),
    }

    // Enable -> Desk{secure:true}, then a JPEG at the primary size * scale
    c.enable(cfg(10, 50, 50)).unwrap();
    let mut saw_desk = false;
    let mut jpeg = None;
    let end = Instant::now() + Duration::from_secs(8);
    while Instant::now() < end && jpeg.is_none() {
        match c.recv(Duration::from_millis(100)).unwrap() {
            Some(Incoming::Ctrl(HelperMsg::Desk { secure })) => {
                assert!(secure, "--force-secure pretends the desktop is secure");
                saw_desk = true;
            }
            Some(Incoming::Frame(f)) => {
                assert!(saw_desk, "Desk{{secure:true}} must precede the first frame");
                jpeg = Some(f);
            }
            _ => {}
        }
    }
    let frame = jpeg.expect("no JPEG frame within 8 s");
    let jpeg = &frame[client::FRAME_PREFIX..];
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "SOI");
    assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9], "EOI");
    let (w, h) = gdi::primary_size();
    let (ew, eh) = gdi::scaled_size(w as u32, h as u32, 50);
    assert_eq!(jpeg_dims(jpeg), Some((ew, eh)), "primary {w}x{h} at 50%");

    // frames are on demand for a static screen: Refresh produces one while the lease is alive
    let mut got = 0;
    for _ in 0..3 {
        c.refresh().unwrap();
        if next_frame(&mut c, Duration::from_secs(3)).is_some() {
            got += 1;
        }
    }
    assert!(got >= 2, "only {got}/3 refreshes produced a frame");

    // input is counted, never injected
    let before = agent.inputs.load(Ordering::SeqCst);
    for code in ["KeyA", "ShiftLeft"] {
        c.input(InputEvent::KeyDown { code: code.into() }).unwrap();
        c.input(InputEvent::KeyUp { code: code.into() }).unwrap();
    }
    c.input(InputEvent::MouseMove { x: 0.5, y: 0.5 }).unwrap();
    wait_for("5 counted input events", 5, || agent.inputs.load(Ordering::SeqCst) >= before + 5);
    assert_eq!(agent.inputs.load(Ordering::SeqCst), before + 5);

    // SAS: counted, then reported as FAILED because no service is running (never a silent success)
    c.sas().unwrap();
    let mut res = None;
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end && res.is_none() {
        if let Some(Incoming::Ctrl(HelperMsg::Sas { ok, code })) = c.recv(Duration::from_millis(100)).unwrap() {
            res = Some((ok, code));
        }
    }
    assert_eq!(res, Some((false, "service".to_string())));
    wait_for("the SAS request to be counted (stderr is read by another thread)", 5, || agent.sas.load(Ordering::SeqCst) >= 1);
    assert_eq!(agent.sas.load(Ordering::SeqCst), 1);

    // Disable: no further frames
    c.disable().unwrap();
    while next_frame(&mut c, Duration::from_millis(500)).is_some() {} // drain what was in flight
    c.refresh().unwrap();
    assert!(next_frame(&mut c, Duration::from_millis(1500)).is_none(), "frame after Disable");

    // re-arm works, and then missing beats stop everything: the lease drops the connection
    c.enable(cfg(10, 50, 50)).unwrap();
    assert!(next_frame(&mut c, Duration::from_secs(5)).is_some());
    let t0 = Instant::now();
    let mut dropped_after = None;
    while t0.elapsed() < Duration::from_secs(10) {
        match c.recv(Duration::from_millis(200)) {
            Err(_) => {
                dropped_after = Some(t0.elapsed());
                break;
            }
            // a live desktop may legitimately change while the lease is still valid (frames are fine);
            // what matters is that the connection is dropped once the beats stop
            Ok(Some(Incoming::Frame(_))) => {}
            Ok(_) => {}
        }
    }
    let d = dropped_after.expect("lease never expired");
    assert!(d > Duration::from_secs(4) && d < Duration::from_secs(9), "dropped after {d:?}");

    // a new client is served right away
    let mut c2 = agent.connect();
    c2.hello().unwrap();
    assert!(matches!(c2.recv(Duration::from_secs(3)).unwrap(), Some(Incoming::Ctrl(HelperMsg::HelloAck { .. }))));
}

/* ------------------------------------------------------------- memory / handles */

fn proc_stats(pid: u32) -> (u64, u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{GetProcessHandleCount, OpenProcess, PROCESS_QUERY_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION, false, pid).expect("open child");
        let mut mc = PROCESS_MEMORY_COUNTERS_EX::default();
        mc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let _ = K32GetProcessMemoryInfo(h, &mut mc as *mut _ as *mut _, mc.cb);
        let mut handles = 0u32;
        let _ = GetProcessHandleCount(h, &mut handles);
        let _ = CloseHandle(h);
        (mc.PrivateUsage as u64, handles)
    }
}

#[test]
fn memory_while_watching_and_after_200_enable_disable_cycles() {
    if !has_desktop() {
        eprintln!("no interactive desktop: skipping");
        return;
    }
    let mb = |b: u64| b as f64 / 1_048_576.0;

    // Watching: armed on the Default desktop (no --force-secure): nothing captured, no DIB held
    let watching = Agent::start(false);
    let (base_mem, base_handles) = proc_stats(watching.pid());
    {
        let mut c = watching.connect();
        hello_ack(&mut c);
        c.enable(cfg(15, 50, 75)).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let (m, h) = proc_stats(watching.pid());
        eprintln!("watching: private {:.1} MB (idle baseline {:.1} MB), handles {h} (baseline {base_handles})", mb(m), mb(base_mem));
        assert!(mb(m) < 8.0 + 4.0, "Watching must stay tiny, got {:.1} MB", mb(m));
        assert!(mb(m) - mb(base_mem) < 2.0, "arming grew memory by {:.1} MB", mb(m) - mb(base_mem));
        assert!(!has_frames(&mut c), "no frames while the desktop is Default");
        c.disable().unwrap();
    }
    drop(watching);

    // Secure: capture memory rises while capturing and goes back after Disable; no leak over 200 cycles
    let agent = Agent::start(true);
    let (idle_mem, idle_handles) = proc_stats(agent.pid());
    let mut c = agent.connect();
    hello_ack(&mut c);
    // warm-up cycle so allocator/DLL one-offs are excluded
    c.enable(cfg(30, 50, 50)).unwrap();
    assert!(next_frame(&mut c, Duration::from_secs(8)).is_some());
    let (busy_mem, _) = proc_stats(agent.pid());
    c.disable().unwrap();
    std::thread::sleep(Duration::from_millis(400));
    let (after_first_mem, after_first_handles) = proc_stats(agent.pid());
    eprintln!(
        "secure: idle {:.1} MB, capturing {:.1} MB, after disable {:.1} MB; handles idle {idle_handles} / after {after_first_handles}",
        mb(idle_mem), mb(busy_mem), mb(after_first_mem)
    );

    for i in 0..200 {
        c.enable(cfg(30, 50, 50)).unwrap();
        // Enable forces a fresh frame; wait for it so each cycle really captures
        assert!(next_frame(&mut c, Duration::from_secs(8)).is_some(), "cycle {i}: no frame");
        c.disable().unwrap();
        c.beat().unwrap();
        if i % 50 == 49 {
            let (m, h) = proc_stats(agent.pid());
            eprintln!("cycle {}: private {:.1} MB, handles {h}", i + 1, mb(m));
        }
    }
    // the buffers are released when the worker gets to the last Disable (a slow, busy machine may need a moment)
    let settle = Instant::now();
    let (mut end_mem, mut end_handles) = proc_stats(agent.pid());
    while mb(end_mem) - mb(after_first_mem) >= 1.5 && settle.elapsed() < Duration::from_secs(6) {
        std::thread::sleep(Duration::from_millis(250));
        (end_mem, end_handles) = proc_stats(agent.pid());
    }
    eprintln!("after 200 cycles: private {:.1} MB (after first {:.1}), handles {end_handles} (after first {after_first_handles})", mb(end_mem), mb(after_first_mem));
    assert!(end_handles <= after_first_handles + 2, "handle leak: {after_first_handles} -> {end_handles}");
    assert!(mb(end_mem) - mb(after_first_mem) < 1.5, "memory grew {:.1} MB over 200 cycles", mb(end_mem) - mb(after_first_mem));
    assert!(mb(end_mem) - mb(idle_mem) < 3.0, "idle after soak is {:.1} MB above the first idle", mb(end_mem) - mb(idle_mem));
}

fn has_frames(c: &mut Conn) -> bool {
    let end = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < end {
        if let Ok(Some(Incoming::Frame(_))) = c.recv(Duration::from_millis(100)) {
            return true;
        }
    }
    false
}
