//! App side of the agent pipe. Std + the `windows` features the Tauri app already has
//! (Foundation) plus Pipes and Threading.
//!
//! The pipe handle is synchronous, and a synchronous ReadFile that is blocked in one thread would
//! also block WriteFile from another thread on the same handle. So reads never block: they are
//! only issued after `PeekNamedPipe` says bytes are waiting (`try_recv`), and `recv(timeout)`
//! polls that. One owner thread therefore does all the I/O without ever getting stuck reading.

use super::input_event::InputEvent;
use super::proto::{self, AppMsg, Cfg, HelperMsg, KIND_CTRL, KIND_JPEG};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe, WaitNamedPipeW};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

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
    stage: Stage,
    hdr: [u8; proto::HEADER_LEN],
    hdr_have: usize,
    buf: Vec<u8>,
    have: usize,
    off: usize,
}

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
    let path = pipe_path(name);
    let open = || OpenOptions::new().read(true).write(true).open(&path);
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
    Ok(Conn::new(file))
}

impl Conn {
    pub fn new(file: File) -> Conn {
        Conn { file, stage: Stage::Header, hdr: [0; proto::HEADER_LEN], hdr_have: 0, buf: Vec::new(), have: 0, off: 0 }
    }

    /// Writes one message. Control messages are tiny; the agent reads continuously.
    pub fn send(&mut self, m: &AppMsg) -> io::Result<()> {
        let frame = proto::encode_app(m).map_err(invalid)?;
        self.file.write_all(&frame)
    }

    pub fn hello(&mut self) -> io::Result<()> {
        self.send(&AppMsg::Hello { proto: proto::PROTO })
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

    fn available(&self) -> io::Result<u32> {
        let mut avail = 0u32;
        unsafe { PeekNamedPipe(HANDLE(self.file.as_raw_handle()), None, 0, None, Some(&mut avail), None) }
            .map_err(|e| io::Error::new(io::ErrorKind::BrokenPipe, e.to_string()))?;
        Ok(avail)
    }

    /// Non-blocking: returns the next complete message/frame if its bytes have all arrived.
    /// `Err` means the pipe is gone or the peer broke the protocol: drop the connection.
    pub fn try_recv(&mut self) -> io::Result<Option<Incoming>> {
        loop {
            let avail = self.available()? as usize;
            if avail == 0 {
                return Ok(None);
            }
            match self.stage {
                Stage::Header => {
                    let want = (proto::HEADER_LEN - self.hdr_have).min(avail);
                    let n = self.file.read(&mut self.hdr[self.hdr_have..self.hdr_have + want])?;
                    if n == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    self.hdr_have += n;
                    if self.hdr_have == proto::HEADER_LEN {
                        // validated BEFORE allocating: never more than the cap
                        let (kind, len) = proto::parse_header(&self.hdr).map_err(invalid)?;
                        if kind == KIND_JPEG {
                            self.off = FRAME_PREFIX;
                        } else {
                            self.off = 0;
                        }
                        self.buf = vec![0u8; self.off + len];
                        self.have = 0;
                        self.stage = Stage::Payload { kind, len };
                    }
                }
                Stage::Payload { kind, len } => {
                    let want = (len - self.have).min(avail);
                    let start = self.off + self.have;
                    let n = self.file.read(&mut self.buf[start..start + want])?;
                    if n == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    self.have += n;
                    if self.have == len {
                        let buf = std::mem::take(&mut self.buf);
                        self.stage = Stage::Header;
                        self.hdr_have = 0;
                        return Ok(Some(if kind == KIND_CTRL {
                            Incoming::Ctrl(proto::decode_helper(&buf).map_err(invalid)?)
                        } else {
                            Incoming::Frame(buf)
                        }));
                    }
                }
            }
        }
    }

    /// Polling wrapper around `try_recv`, for callers that just want to wait for something.
    pub fn recv(&mut self, timeout: Duration) -> io::Result<Option<Incoming>> {
        let end = Instant::now() + timeout;
        loop {
            if let Some(m) = self.try_recv()? {
                return Ok(Some(m));
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
