//! Server end of a named pipe with overlapped I/O, so reads and writes from different threads never
//! block each other, writes have a timeout, and a watchdog can cancel everything.

use crate::winutil::{new_event, wide, Handle, SecurityDescriptor, StopSignal};
use std::io;
use std::sync::Mutex;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
};
use windows::Win32::System::Threading::{ResetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE};

pub const PIPE_BUF: u32 = 64 * 1024;

pub struct ServerPipe {
    h: Handle,
    rd_ev: Handle,
    wr_ev: Handle,
    cn_ev: Handle,
    rd_lock: Mutex<()>,
    wr_lock: Mutex<()>,
    _sd: SecurityDescriptor,
}

fn win_err(e: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error((e.code().0 as u32 & 0xFFFF) as i32)
}

impl ServerPipe {
    /// Create the one and only instance of `\\.\pipe\<name>`. Fails if the name already exists
    /// (`FILE_FLAG_FIRST_PIPE_INSTANCE`): a pre-created squatter pipe must never be trusted.
    pub fn create(name: &str, sddl: &str) -> io::Result<ServerPipe> {
        let sd = SecurityDescriptor::from_sddl(sddl)?;
        let attrs = sd.attributes();
        let path = wide(&format!(r"\\.\pipe\{name}"));
        let h = unsafe {
            CreateNamedPipeW(
                PCWSTR(path.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(PIPE_ACCESS_DUPLEX.0 | FILE_FLAG_OVERLAPPED.0 | FILE_FLAG_FIRST_PIPE_INSTANCE.0),
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUF,
                PIPE_BUF,
                0,
                Some(&attrs),
            )
        };
        if h.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        Ok(ServerPipe {
            h: Handle(h),
            rd_ev: new_event(true)?,
            wr_ev: new_event(true)?,
            cn_ev: new_event(true)?,
            rd_lock: Mutex::new(()),
            wr_lock: Mutex::new(()),
            _sd: sd,
        })
    }

    pub fn raw(&self) -> HANDLE {
        self.h.0
    }

    pub fn dacl_string(&self) -> String {
        self._sd.dacl_string()
    }

    /// Wait for a client until `stop` is set (no polling).
    pub fn connect(&self, stop: &StopSignal) -> io::Result<()> {
        self.connect_signal(Some(stop), None)
    }

    /// Wait for a client. Sleeps in `WaitForMultipleObjects` on the connect event (and the stop
    /// event, if any) with an infinite timeout unless there is a deadline: no periodic wake-ups.
    /// Gives up with `Interrupted` on stop / deadline (the pending connect is cancelled).
    pub fn connect_signal(&self, stop: Option<&StopSignal>, deadline: Option<std::time::Instant>) -> io::Result<()> {
        unsafe {
            let mut ov = OVERLAPPED { hEvent: self.cn_ev.0, ..Default::default() };
            let _ = ResetEvent(self.cn_ev.0);
            match ConnectNamedPipe(self.h.0, Some(&mut ov)) {
                Ok(()) => return Ok(()),
                Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => return Ok(()),
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
                Err(e) => return Err(win_err(e)),
            }
            let mut handles = vec![self.cn_ev.0];
            if let Some(s) = stop {
                handles.push(s.event());
            }
            let timeout = match deadline {
                Some(d) => d.saturating_duration_since(std::time::Instant::now()).as_millis().min(u32::MAX as u128 - 2) as u32 + 1,
                None => INFINITE,
            };
            let r = WaitForMultipleObjects(&handles, false, timeout);
            let mut n = 0u32;
            if r == WAIT_OBJECT_0 {
                return GetOverlappedResult(self.h.0, &ov, &mut n, false).map_err(win_err);
            }
            // stop signalled, deadline reached (or the wait failed): cancel; a client that slipped in
            // meanwhile still counts as connected (the caller decides what to do next)
            let _ = CancelIoEx(self.h.0, Some(&ov));
            if GetOverlappedResult(self.h.0, &ov, &mut n, true).is_ok() {
                return Ok(());
            }
            Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"))
        }
    }

    pub fn disconnect(&self) {
        unsafe {
            let _ = DisconnectNamedPipe(self.h.0);
        }
    }

    /// Cancel every pending read/write (watchdog teardown).
    pub fn cancel_all(&self) {
        unsafe {
            let _ = CancelIoEx(self.h.0, None);
        }
    }

    /// Run one overlapped operation to completion (or `timeout_ms`).
    fn overlapped(&self, ev: &Handle, timeout_ms: u32, op: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>) -> io::Result<usize> {
        unsafe {
            let mut ov = OVERLAPPED { hEvent: ev.0, ..Default::default() };
            let _ = ResetEvent(ev.0);
            match op(&mut ov) {
                Ok(()) => {}
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                    if WaitForSingleObject(ev.0, timeout_ms) != WAIT_OBJECT_0 {
                        let _ = CancelIoEx(self.h.0, Some(&ov));
                        let mut n = 0u32;
                        let _ = GetOverlappedResult(self.h.0, &ov, &mut n, true); // `ov` must outlive the I/O
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "pipe i/o timed out"));
                    }
                }
                Err(e) => return Err(win_err(e)),
            }
            let mut n = 0u32;
            GetOverlappedResult(self.h.0, &ov, &mut n, false).map_err(win_err)?;
            Ok(n as usize)
        }
    }

    /// Blocks until `buf` is full. Cancelled by `cancel_all` / `disconnect`.
    pub fn read_exact(&self, buf: &mut [u8]) -> io::Result<()> {
        self.read_exact_timeout(buf, INFINITE)
    }

    /// Like `read_exact`, but gives up with `TimedOut` if one read waits longer than `timeout_ms`.
    pub fn read_exact_timeout(&self, buf: &mut [u8], timeout_ms: u32) -> io::Result<()> {
        let _g = self.rd_lock.lock().unwrap();
        let mut got = 0;
        while got < buf.len() {
            let chunk = &mut buf[got..];
            let n = self.overlapped(&self.rd_ev, timeout_ms, |ov| unsafe { ReadFile(self.h.0, Some(chunk), None, Some(ov)) })?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            got += n;
        }
        Ok(())
    }

    /// One read of whatever is available (at least 1 byte), giving up after `timeout_ms`.
    pub fn read_some_timeout(&self, buf: &mut [u8], timeout_ms: u32) -> io::Result<usize> {
        let _g = self.rd_lock.lock().unwrap();
        let n = self.overlapped(&self.rd_ev, timeout_ms, |ov| unsafe { ReadFile(self.h.0, Some(buf), None, Some(ov)) })?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(n)
    }

    /// Writes everything or fails; a peer that stops reading cannot block us past `timeout_ms`.
    pub fn write_all(&self, buf: &[u8], timeout_ms: u32) -> io::Result<()> {
        let _g = self.wr_lock.lock().unwrap();
        let mut sent = 0;
        while sent < buf.len() {
            let chunk = &buf[sent..];
            let n = self.overlapped(&self.wr_ev, timeout_ms, |ov| unsafe { WriteFile(self.h.0, Some(chunk), None, Some(ov)) })?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            sent += n;
        }
        Ok(())
    }
}
