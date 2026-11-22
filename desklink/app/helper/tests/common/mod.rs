#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use zakilink_helper::agent::{self, ServerCfg};
use zakilink_helper::inject::Counters;
use zakilink_helper::shared::client::{self, Conn, Incoming};
use zakilink_helper::shared::proto::{Cfg, HelperMsg};
use zakilink_helper::winutil;

static N: AtomicU32 = AtomicU32::new(0);

/// `zakilink-test-<pid>-<n>`
pub fn unique_pipe() -> String {
    format!("zakilink-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst))
}

pub struct TestServer {
    pub name: String,
    pub counters: Arc<Counters>,
    stop: Arc<AtomicBool>,
    th: Option<JoinHandle<()>>,
}

impl TestServer {
    /// In-process agent with a current-user-only ACL, no input injection, and the desktop never
    /// treated as secure (so nothing is captured).
    pub fn start() -> TestServer {
        Self::start_with(false)
    }

    pub fn start_with(force_secure: bool) -> TestServer {
        let name = unique_pipe();
        let sid = winutil::current_user_sid().unwrap();
        let counters = Arc::new(Counters::default());
        let cfg = ServerCfg {
            pipe_name: name.clone(),
            sddl: agent::dev_sddl(&sid).unwrap(),
            inject: false,
            force_secure,
            sas_pipe: format!("{name}-nosvc"),
            sas_ready: false,
            log_events: false,
            counters: counters.clone(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let th = std::thread::spawn(move || {
            // the pipe is created inside serve(); report creation failures to the test
            let r = agent::serve(&cfg, &s2);
            let _ = tx.send(r.map_err(|e| e.to_string()));
        });
        // wait until the pipe name exists (or serve() already failed)
        let t0 = Instant::now();
        loop {
            if let Ok(Err(e)) = rx.try_recv() {
                panic!("server failed to start: {e}");
            }
            if std::fs::metadata(client::pipe_path(&name)).is_ok() {
                break;
            }
            assert!(t0.elapsed() < Duration::from_secs(5), "pipe never appeared");
            std::thread::sleep(Duration::from_millis(10));
        }
        TestServer { name, counters, stop, th: Some(th) }
    }

    pub fn connect(&self) -> Conn {
        connect_retry(&self.name, Duration::from_secs(12))
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(th) = self.th.take() {
            let _ = th.join();
        }
    }
}

/// The agent serves one client at a time: retry while the previous one is being torn down.
pub fn connect_retry(name: &str, max: Duration) -> Conn {
    let t0 = Instant::now();
    loop {
        match client::connect(name, None) {
            Ok(c) => return c,
            Err(e) => {
                assert!(t0.elapsed() < max, "could not connect to {name}: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

pub fn hello_ack(c: &mut Conn) -> (u16, String, bool) {
    c.hello().unwrap();
    match c.recv(Duration::from_secs(3)).unwrap() {
        Some(Incoming::Ctrl(HelperMsg::HelloAck { proto, ver, sas_ready })) => (proto, ver, sas_ready),
        other => panic!("expected HelloAck, got {}", describe(&other)),
    }
}

pub fn describe(m: &Option<Incoming>) -> String {
    match m {
        None => "nothing".into(),
        Some(Incoming::Ctrl(c)) => format!("{c:?}"),
        Some(Incoming::Frame(f)) => format!("frame({} bytes)", f.len()),
    }
}

pub fn cfg(fps: u8, quality: u8, scale: u8) -> Cfg {
    Cfg { fps, quality, scale_pct: scale }
}

/// Parse width/height from a baseline/progressive JPEG (SOFn marker).
pub fn jpeg_dims(jpeg: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < jpeg.len() {
        if jpeg[i] != 0xFF {
            return None;
        }
        let m = jpeg[i + 1];
        let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
        if (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
            let h = u16::from_be_bytes([jpeg[i + 5], jpeg[i + 6]]) as u32;
            let w = u16::from_be_bytes([jpeg[i + 7], jpeg[i + 8]]) as u32;
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}
