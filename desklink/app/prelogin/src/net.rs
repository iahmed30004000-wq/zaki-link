//! The net process (8-3b): the relay link of the pre-login host. It runs as LocalService (the service starts it that way), holds the id, key
//! and password only in memory (handed over once through the restricted pipe), speaks only `netproto` to the service, and only the host
//! side of the relay protocol (`HostCore`) to the relay: it can accept a password-checked viewer for control, nothing more. No screen, no
//! input, no files yet (those need the agent bridge, a later step); it never writes a file and never starts a program.

use crate::bridge::{frame_binary, viewer_act, ViewerAct};
use crate::netproto::{self, NetMsg, NetState, NetStart, SvcMsg};
use crate::{Config, Event, HostCore, Perms, Step};
use std::io::{self, BufRead, Write};
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// A text `ping` to the relay when nothing was sent for this long (the relay drops silent sockets).
pub const PING_MS: u64 = 25_000;
/// How long one read waits: short, because the service's pictures and its stop are picked up between reads.
const READ_TICK: Duration = Duration::from_millis(25);
/// A write that cannot finish in this time means the relay link is dead: reconnect.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// 1 s, doubling, at most 30 s.
pub fn reconnect_delay_ms(failures: u32) -> u64 {
    1_000u64.saturating_mul(1u64 << failures.min(10)).min(30_000)
}

pub fn ping_due(last_ms: u64, now_ms: u64) -> bool {
    now_ms >= last_ms && now_ms - last_ms >= PING_MS
}

/// The link to the service: lines in (polled, never blocking), messages out.
pub trait Ctl {
    fn poll_line(&mut self) -> io::Result<Option<Vec<u8>>>;
    fn send(&mut self, m: &NetMsg) -> io::Result<()>;
}

/// Test mode (`--stdio`): the "service" is whoever spawned us and talks on stdin / stdout.
pub struct StdioCtl {
    rx: Receiver<Vec<u8>>,
}

impl StdioCtl {
    pub fn new() -> StdioCtl {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for l in io::stdin().lock().lines() {
                let Ok(l) = l else { break };
                if tx.send(l.into_bytes()).is_err() {
                    break;
                }
            }
        });
        StdioCtl { rx }
    }
}

impl Default for StdioCtl {
    fn default() -> Self {
        StdioCtl::new()
    }
}

impl Ctl for StdioCtl {
    fn poll_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        match self.rx.try_recv() {
            Ok(l) => Ok(Some(l)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
    fn send(&mut self, m: &NetMsg) -> io::Result<()> {
        let mut o = io::stdout().lock();
        o.write_all(&netproto::encode_line(m))?;
        o.flush()
    }
}

fn now_ms(t0: Instant) -> u64 {
    t0.elapsed().as_millis() as u64
}

fn nonce() -> [u8; 16] {
    let mut n = [0u8; 16];
    // no randomness = no challenge: stop rather than send a predictable one
    getrandom::getrandom(&mut n).expect("the system random source");
    n
}

fn status(ctl: &mut dyn Ctl, state: NetState, code: Option<&str>) -> io::Result<()> {
    ctl.send(&NetMsg::Status { state, code: code.map(String::from) })
}

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

fn set_read_timeout(ws: &mut Ws) {
    match ws.get_mut() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(Some(READ_TICK));
            let _ = s.set_write_timeout(Some(WRITE_TIMEOUT));
            let _ = s.set_nodelay(true);
        }
        #[cfg(windows)]
        MaybeTlsStream::NativeTls(s) => {
            let _ = s.get_mut().set_read_timeout(Some(READ_TICK));
            let _ = s.get_mut().set_write_timeout(Some(WRITE_TIMEOUT));
            let _ = s.get_mut().set_nodelay(true);
        }
        _ => {}
    }
}

/// Sleep up to `ms`, waking early (true) when the service asked to stop or went away.
fn pause(ctl: &mut dyn Ctl, ms: u64) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        if stop_requested(ctl) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn stop_requested(ctl: &mut dyn Ctl) -> bool {
    match ctl.poll_line() {
        Ok(None) => false,
        Ok(Some(l)) => matches!(netproto::parse_svc(&l), Ok(SvcMsg::Stop)),
        Err(_) => true, // the service is gone
    }
}

/// What the service said since the last look.
enum FromService {
    Nothing,
    Stop,
    /// pictures for the accepted viewers (only the newest one is worth sending: older ones are dropped)
    Frame(Vec<u8>),
}

/// Take every line the service has sent. A line that is not in the closed language is ignored (the service sent it, it is not an attack
/// surface; a `start` after the start is not obeyed either).
fn from_service(ctl: &mut dyn Ctl) -> FromService {
    let mut out = FromService::Nothing;
    loop {
        match ctl.poll_line() {
            Ok(None) => return out,
            Ok(Some(l)) => match netproto::parse_svc(&l) {
                Ok(SvcMsg::Stop) => return FromService::Stop,
                Ok(SvcMsg::Frame { jpeg }) => {
                    if let Some(b) = netproto::decode_jpeg(&jpeg) {
                        out = FromService::Frame(b);
                    }
                }
                _ => {}
            },
            Err(_) => return FromService::Stop, // the service is gone
        }
    }
}

fn replaced(frame: &Option<tungstenite::protocol::CloseFrame<'_>>) -> bool {
    frame.as_ref().map(|f| u16::from(f.code) == 4000 && f.reason == netproto::REPLACED).unwrap_or(false)
}

/// Wait (bounded) for the one `start` line.
fn read_start(ctl: &mut dyn Ctl) -> Option<NetStart> {
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        match ctl.poll_line() {
            Ok(Some(l)) => {
                return match netproto::parse_svc(&l) {
                    Ok(SvcMsg::Start(s)) => Some(s),
                    _ => None,
                }
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    }
    None
}

fn send_all(ws: &mut Ws, step: &Step) -> bool {
    for m in &step.send {
        if ws.send(Message::Text(m.to_string())).is_err() {
            return false;
        }
    }
    true
}

/// How the process ended (the exit code).
pub fn run(ctl: &mut dyn Ctl) -> i32 {
    let Some(start) = read_start(ctl) else { return 2 };
    let cfg = Config { id: start.id, key: start.key.clone(), password: start.password.clone(), name: start.name.clone(), perms: Perms::default(), max_sessions: start.max_sessions };
    let Ok(mut core) = HostCore::new(cfg) else { return 3 };
    let t0 = Instant::now();
    let mut failures = 0u32;
    loop {
        if status(ctl, NetState::Connecting, None).is_err() {
            return 0;
        }
        let ws_cfg = tungstenite::protocol::WebSocketConfig { max_message_size: Some(2 << 20), max_frame_size: Some(2 << 20), ..Default::default() };
        let connected = tungstenite::client::connect_with_config(start.relay.as_str(), Some(ws_cfg), 0);
        match connected {
            Ok((mut ws, _)) => {
                set_read_timeout(&mut ws);
                let _ = ws.send(Message::Text(core.register_msg(false).to_string()));
                let mut last_sent = now_ms(t0);
                loop {
                    match from_service(ctl) {
                        FromService::Stop => {
                            let _ = ws.close(None);
                            let _ = status(ctl, NetState::Offline, None);
                            return 0;
                        }
                        FromService::Frame(jpeg) => {
                            let mut dead = false;
                            for v in core.sessions() {
                                if core.is_session(v) && ws.send(Message::Binary(frame_binary(v, &jpeg))).is_err() {
                                    dead = true;
                                    break;
                                }
                            }
                            if dead {
                                break;
                            }
                        }
                        FromService::Nothing => {}
                    }
                    let now = now_ms(t0);
                    let tick = core.tick(now);
                    if !send_all(&mut ws, &tick) {
                        break;
                    }
                    if ping_due(last_sent, now) {
                        if ws.send(Message::Text("{\"t\":\"ping\"}".into())).is_err() {
                            break;
                        }
                        last_sent = now;
                    }
                    match ws.read() {
                        Ok(Message::Text(t)) => {
                            let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) else { continue };
                            let step = core.on_message(now_ms(t0), nonce(), &v);
                            // a viewer that was accepted may type, click and ask for a picture: the service decides what that is worth
                            if let Some(from) = v.get("from").and_then(serde_json::Value::as_u64).and_then(|f| u32::try_from(f).ok()) {
                                if core.may_control(from) {
                                    let _ = match viewer_act(&v) {
                                        Some(ViewerAct::Input(ev)) => ctl.send(&NetMsg::Input { from, ev }),
                                        Some(ViewerAct::Refresh) => ctl.send(&NetMsg::Refresh { from }),
                                        None => Ok(()),
                                    };
                                }
                            }
                            if !send_all(&mut ws, &step) {
                                break;
                            }
                            last_sent = now_ms(t0);
                            for e in step.events {
                                match e {
                                    Event::Registered { .. } => {
                                        failures = 0;
                                        let _ = status(ctl, NetState::Online, None);
                                    }
                                    Event::RegisterRefused { code } => {
                                        // the id belongs to another key (or is malformed): trying again cannot help
                                        let _ = status(ctl, NetState::Refused, Some(&code));
                                        return 0;
                                    }
                                    Event::Accepted { from } => {
                                        let _ = ctl.send(&NetMsg::Accepted { from });
                                    }
                                    Event::Ended { from } => {
                                        let _ = ctl.send(&NetMsg::Ended { from });
                                    }
                                }
                            }
                        }
                        Ok(Message::Close(f)) => {
                            if replaced(&f) {
                                // the person's own app took the id (same id + key): step aside for good, the service decides when to come back
                                let _ = status(ctl, NetState::Offline, Some(netproto::REPLACED));
                                return 0;
                            }
                            break;
                        }
                        Ok(_) => {}
                        Err(tungstenite::Error::Io(e)) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                        Err(_) => break,
                    }
                }
            }
            Err(_) => {}
        }
        if status(ctl, NetState::Offline, None).is_err() {
            return 0;
        }
        let wait = reconnect_delay_ms(failures);
        failures = failures.saturating_add(1);
        if pause(ctl, wait) {
            return 0;
        }
    }
}
