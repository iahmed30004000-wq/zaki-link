//! App side of the agent pipe. Std + the `windows` features the Tauri app already has
//! (Foundation, IO, Pipes, Threading, Security).
//!
//! The pipe is opened OVERLAPPED, so a read in flight never blocks a write on the same handle and
//! the owner thread can sleep in `WaitForMultipleObjects` on the read event plus its own wake
//! event: no polling, ~0 CPU when nothing happens. `pump()` advances the (at most one) pending
//! read; `read_event()` is signalled when it completes.

use super::input_event::InputEvent;
use super::proto::{self, AppMsg, Cfg, HelperMsg, KIND_CTRL, KIND_JPEG};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile, FILE_FLAG_OVERLAPPED};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
use windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, QueryFullProcessImageNameW, ResetEvent, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

/// `SECURITY_IDENTIFICATION`: the server may learn who we are but can never act as us.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
const WRITE_TIMEOUT_MS: u32 = 3000;

/// A manual-reset event, closed on drop.
struct Event(HANDLE);
unsafe impl Send for Event {}
impl Event {
    fn new() -> io::Result<Event> {
        unsafe { CreateEventW(None, true, false, PCWSTR::null()).map(Event).map_err(|e| io::Error::other(e.to_string())) }
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Bytes reserved in front of a JPEG frame so the app can hand it to the webview as-is
/// (`[u32 peerId][u8 kind]` are filled in by the UI).
pub const FRAME_PREFIX: usize = 5;

pub fn pipe_path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

pub enum Incoming {
    Ctrl(HelperMsg),
    /// `FRAME_PREFIX` zero bytes followed by the JPEG.
    Frame(Vec<u8>),
}

enum Stage {
    Header,
    Payload { kind: u8, len: usize },
}

pub struct Conn {
    file: File,
    rd_ev: Event,
    wr_ev: Event,
    rd_ov: Box<OVERLAPPED>,
    /// a ReadFile is in flight (the buffers below must stay put until it completes)
    pending: bool,
    stage: Stage,
    hdr: Box<[u8; proto::HEADER_LEN]>,
    hdr_have: usize,
    buf: Vec<u8>,
    have: usize,
    off: usize,
}
unsafe impl Send for Conn {}

fn invalid(e: proto::ProtoError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Full image path of a process, if we are allowed to ask.
pub fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok { Some(String::from_utf16_lossy(&buf[..len as usize])) } else { None }
    }
}

fn norm_path(p: &str) -> String {
    p.trim_start_matches(r"\\?\").replace('/', "\\").to_lowercase()
}

/// Open the agent's pipe. `expect_server_path`: when given, the process serving the pipe must have
/// exactly this image path (an admin-writable-only location), otherwise another local user could
/// squat the pipe name and receive the viewer's keystrokes.
pub fn connect(name: &str, expect_server_path: Option<&Path>) -> io::Result<Conn> {
    Conn::new(open_pipe(name, expect_server_path)?)
}

fn open_pipe(name: &str, expect_server_path: Option<&Path>) -> io::Result<File> {
    let path = pipe_path(name);
    let open = || OpenOptions::new().read(true).write(true).custom_flags(FILE_FLAG_OVERLAPPED.0).security_qos_flags(SECURITY_IDENTIFICATION).open(&path);
    let file = match open() {
        Ok(f) => f,
        Err(e) if e.raw_os_error() == Some(231) => {
            // ERROR_PIPE_BUSY: the single instance is taken by another client
            unsafe {
                let w = wide(&path);
                let _ = WaitNamedPipeW(PCWSTR(w.as_ptr()), 500);
            }
            open()?
        }
        Err(e) => return Err(e),
    };
    if let Some(expect) = expect_server_path {
        let mut pid = 0u32;
        unsafe { GetNamedPipeServerProcessId(HANDLE(file.as_raw_handle()), &mut pid) }
            .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))?;
        let actual = process_image_path(pid)
            .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "cannot identify the pipe server"))?;
        if norm_path(&actual) != norm_path(&expect.to_string_lossy()) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "pipe server is not the installed helper"));
        }
    }
    Ok(file)
}

/// One request/answer on a service line pipe (`ctl` / `usr`): write the JSON line, read the JSON
/// line back, give up after `timeout`. Used by the elevated `--arm` process and by the app's
/// unattended arming.
pub fn ctl_request(pipe: &str, req: &super::ctl::CtlReq, timeout: Duration, expect_server_path: Option<&Path>) -> io::Result<super::ctl::CtlResp> {
    let file = open_pipe(pipe, expect_server_path)?;
    let mut c = Conn::new(file)?;
    c.write_all(&super::ctl::encode_line(req))?;
    let end = Instant::now() + timeout;
    let mut line: Vec<u8> = Vec::new();
    loop {
        let mut b = [0u8; 256];
        let n = c.read_chunk(&mut b, end)?;
        line.extend_from_slice(&b[..n]);
        if line.len() > super::ctl::MAX_CTL_LINE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "answer too long"));
        }
        if let Some(i) = line.iter().position(|&x| x == b'\n') {
            line.truncate(i);
            break;
        }
    }
    super::ctl::parse_resp(&line).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad answer"))
}

/// Send one byte on a service pipe and read one byte back (the SAS pipe), with a timeout.
pub fn byte_request(pipe: &str, byte: u8, timeout: Duration, expect_server_path: Option<&Path>) -> io::Result<u8> {
    let mut c = Conn::new(open_pipe(pipe, expect_server_path)?)?;
    c.write_all(&[byte])?;
    let mut b = [0u8; 1];
    c.read_chunk(&mut b, Instant::now() + timeout)?;
    Ok(b[0])
}

impl Conn {
    /// `file` must have been opened with FILE_FLAG_OVERLAPPED.
    pub fn new(file: File) -> io::Result<Conn> {
        Ok(Conn {
            file,
            rd_ev: Event::new()?,
            wr_ev: Event::new()?,
            rd_ov: Box::new(OVERLAPPED::default()),
            pending: false,
            stage: Stage::Header,
            hdr: Box::new([0; proto::HEADER_LEN]),
            hdr_have: 0,
            buf: Vec::new(),
            have: 0,
            off: 0,
        })
    }

    fn h(&self) -> HANDLE {
        HANDLE(self.file.as_raw_handle())
    }

    /// Signalled when the pending read completes. Wait on it (plus your own wake event), then `pump()`.
    pub fn read_event(&self) -> HANDLE {
        self.rd_ev.0
    }

    /// Writes one message (small; the agent reads continuously). Gives up after a few seconds.
    pub fn send(&mut self, m: &AppMsg) -> io::Result<()> {
        let frame = proto::encode_app(m).map_err(invalid)?;
        self.write_all(&frame)
    }

    /// Raw bytes onto the pipe (tests use it to send hostile frames).
    pub fn write_raw(&mut self, data: &[u8]) -> io::Result<()> {
        self.write_all(data)
    }

    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        let mut sent = 0usize;
        while sent < data.len() {
            let mut ov = OVERLAPPED { hEvent: self.wr_ev.0, ..Default::default() };
            unsafe {
                let _ = ResetEvent(self.wr_ev.0);
                match WriteFile(self.h(), Some(&data[sent..]), None, Some(&mut ov)) {
                    Ok(()) => {}
                    Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                        if WaitForSingleObject(self.wr_ev.0, WRITE_TIMEOUT_MS) != WAIT_OBJECT_0 {
                            let _ = CancelIoEx(self.h(), Some(&ov));
                            let mut n = 0u32;
                            let _ = GetOverlappedResult(self.h(), &ov, &mut n, true); // `ov` must outlive the I/O
                            return Err(io::Error::new(io::ErrorKind::TimedOut, "pipe write timed out"));
                        }
                    }
                    Err(e) => return Err(io::Error::new(io::ErrorKind::BrokenPipe, e.to_string())),
                }
                let mut n = 0u32;
                GetOverlappedResult(self.h(), &ov, &mut n, false).map_err(|e| io::Error::new(io::ErrorKind::BrokenPipe, e.to_string()))?;
                if n == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                sent += n as usize;
            }
        }
        Ok(())
    }

    /// One blocking read (until `end`) that does not use the message state machine.
    fn read_chunk(&mut self, buf: &mut [u8], end: Instant) -> io::Result<usize> {
        let mut ov = OVERLAPPED { hEvent: self.rd_ev.0, ..Default::default() };
        unsafe {
            let _ = ResetEvent(self.rd_ev.0);
            match ReadFile(self.h(), Some(buf), None, Some(&mut ov)) {
                Ok(()) => {}
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                    let left = end.saturating_duration_since(Instant::now()).as_millis().min(u32::MAX as u128 - 1) as u32;
                    if WaitForSingleObject(self.rd_ev.0, left) != WAIT_OBJECT_0 {
                        let _ = CancelIoEx(self.h(), Some(&ov));
                        let mut n = 0u32;
                        let _ = GetOverlappedResult(self.h(), &ov, &mut n, true);
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer from the service"));
                    }
                }
                Err(e) => return Err(io::Error::new(io::ErrorKind::BrokenPipe, e.to_string())),
            }
            let mut n = 0u32;
            GetOverlappedResult(self.h(), &ov, &mut n, false).map_err(|e| io::Error::new(io::ErrorKind::BrokenPipe, e.to_string()))?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(n as usize)
        }
    }

    pub fn hello(&mut self) -> io::Result<()> {
        self.hello_with(None)
    }
    /// Hello carrying the arming nonce (required by a service-started agent).
    pub fn hello_with(&mut self, nonce: Option<&str>) -> io::Result<()> {
        self.send(&AppMsg::Hello { proto: proto::PROTO, nonce: nonce.map(|n| n.to_string()) })
    }
    pub fn enable(&mut self, cfg: Cfg) -> io::Result<()> {
        self.send(&AppMsg::Enable { fps: cfg.fps, quality: cfg.quality, scale_pct: cfg.scale_pct })
    }
    pub fn disable(&mut self) -> io::Result<()> {
        self.send(&AppMsg::Disable)
    }
    pub fn beat(&mut self) -> io::Result<()> {
        self.send(&AppMsg::Beat)
    }
    pub fn refresh(&mut self) -> io::Result<()> {
        self.send(&AppMsg::Refresh)
    }
    pub fn release(&mut self) -> io::Result<()> {
        self.send(&AppMsg::Release)
    }
    pub fn input(&mut self, ev: InputEvent) -> io::Result<()> {
        self.send(&AppMsg::Input { ev })
    }
    pub fn sas(&mut self) -> io::Result<()> {
        self.send(&AppMsg::Sas)
    }

    /// Account for `n` bytes that just arrived; Some when a whole message/frame is complete.
    fn advance(&mut self, n: usize) -> io::Result<Option<Incoming>> {
        match self.stage {
            Stage::Header => {
                self.hdr_have += n;
                if self.hdr_have == proto::HEADER_LEN {
                    // validated BEFORE allocating: never more than the cap
                    let (kind, len) = proto::parse_header(&self.hdr[..]).map_err(invalid)?;
                    self.off = if kind == KIND_JPEG { FRAME_PREFIX } else { 0 };
                    self.buf = vec![0u8; self.off + len];
                    self.have = 0;
                    self.stage = Stage::Payload { kind, len };
                }
                Ok(None)
            }
            Stage::Payload { kind, len } => {
                self.have += n;
                if self.have < len {
                    return Ok(None);
                }
                let buf = std::mem::take(&mut self.buf);
                self.stage = Stage::Header;
                self.hdr_have = 0;
                Ok(Some(if kind == KIND_CTRL {
                    Incoming::Ctrl(proto::decode_helper(&buf).map_err(invalid)?)
                } else {
                    Incoming::Frame(buf)
                }))
            }
        }
    }

    /// Non-blocking: returns the next complete message/frame if its bytes have all arrived, and
    /// keeps one read in flight otherwise. `Err` = the pipe is gone or the peer broke the protocol.
    pub fn pump(&mut self) -> io::Result<Option<Incoming>> {
        loop {
            if self.pending {
                unsafe {
                    if WaitForSingleObject(self.rd_ev.0, 0) != WAIT_OBJECT_0 {
                        return Ok(None);
                    }
                    let mut n = 0u32;
                    let r = GetOverlappedResult(self.h(), &*self.rd_ov, &mut n, false);
                    self.pending = false;
                    r.map_err(|e| io::Error::new(io::ErrorKind::BrokenPipe, e.to_string()))?;
                    if n == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    if let Some(inc) = self.advance(n as usize)? {
                        return Ok(Some(inc));
                    }
                }
                continue;
            }
            // issue the next read into the right place
            let (ptr, len) = match self.stage {
                Stage::Header => (unsafe { self.hdr.as_mut_ptr().add(self.hdr_have) }, proto::HEADER_LEN - self.hdr_have),
                Stage::Payload { len, .. } => (unsafe { self.buf.as_mut_ptr().add(self.off + self.have) }, len - self.have),
            };
            unsafe {
                let _ = ResetEvent(self.rd_ev.0);
                *self.rd_ov = OVERLAPPED { hEvent: self.rd_ev.0, ..Default::default() };
                let slice = std::slice::from_raw_parts_mut(ptr, len);
                let ov: *mut OVERLAPPED = &mut *self.rd_ov;
                match ReadFile(self.h(), Some(slice), None, Some(ov)) {
                    Ok(()) => {
                        // completed at once: the event is signalled too, so just collect it
                        let mut n = 0u32;
                        GetOverlappedResult(self.h(), &*self.rd_ov, &mut n, false)
                            .map_err(|e| io::Error::new(io::ErrorKind::BrokenPipe, e.to_string()))?;
                        if n == 0 {
                            return Err(io::ErrorKind::UnexpectedEof.into());
                        }
                        if let Some(inc) = self.advance(n as usize)? {
                            return Ok(Some(inc));
                        }
                    }
                    Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                        self.pending = true; // loop once: it may already have completed
                    }
                    Err(e) => return Err(io::Error::new(io::ErrorKind::BrokenPipe, e.to_string())),
                }
            }
        }
    }

    /// Same as `pump` (kept for callers that think in terms of "try").
    pub fn try_recv(&mut self) -> io::Result<Option<Incoming>> {
        self.pump()
    }

    /// Wait up to `timeout` for the next message (sleeps on the read event; no polling).
    pub fn recv(&mut self, timeout: Duration) -> io::Result<Option<Incoming>> {
        let end = Instant::now() + timeout;
        loop {
            if let Some(m) = self.pump()? {
                return Ok(Some(m));
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            unsafe {
                WaitForSingleObject(self.rd_ev.0, left.as_millis().min(u32::MAX as u128 - 1) as u32);
            }
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if self.pending {
            // the kernel must stop writing into our buffers before they are freed
            unsafe {
                let _ = CancelIoEx(self.h(), Some(&*self.rd_ov));
                let mut n = 0u32;
                let _ = GetOverlappedResult(self.h(), &*self.rd_ov, &mut n, true);
            }
        }
    }
}
