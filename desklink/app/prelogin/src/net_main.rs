//! `zakilink-net`: the pre-login host's relay link. Started by the service (as LocalService) with
//!   --pipe <name> --service-pid <pid>      production: the restricted pipe of the service, whose server must be exactly that process
//!   --stdio                                tests: the controller speaks on stdin / stdout
//! Anything else (no mode, two modes, unknown flags) is refused.
use zakilink_prelogin::net::{run, StdioCtl};

#[cfg(windows)]
mod pipe {
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe};
    use zakilink_prelogin::net::Ctl;
    use zakilink_prelogin::netproto::{self, NetMsg};

    pub struct PipeCtl {
        f: File,
        buf: Vec<u8>,
        /// bytes of `buf` already known to hold no newline (a picture is hundreds of KB: scan each byte once)
        scanned: usize,
    }

    impl PipeCtl {
        /// Connect to `\\.\pipe\<name>` and make sure the server is the service process that started us.
        pub fn connect(name: &str, service_pid: u32) -> io::Result<PipeCtl> {
            if name.is_empty() || name.len() > 80 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let f = OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\{name}"))?;
            let mut pid = 0u32;
            unsafe { GetNamedPipeServerProcessId(HANDLE(f.as_raw_handle()), &mut pid) }.map_err(|e| io::Error::other(e.to_string()))?;
            if pid != service_pid {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the pipe is not served by the service"));
            }
            Ok(PipeCtl { f, buf: Vec::new(), scanned: 0 })
        }
    }

    impl Ctl for PipeCtl {
        /// Never blocks: bytes are read only when `PeekNamedPipe` says they are there (a blocking read would also block our writes on the same handle).
        fn poll_line(&mut self) -> io::Result<Option<Vec<u8>>> {
            loop {
                if let Some(i) = self.buf[self.scanned..].iter().position(|&b| b == b'\n').map(|i| i + self.scanned) {
                    let line: Vec<u8> = self.buf.drain(..=i).take(i).collect();
                    self.scanned = 0;
                    return Ok(Some(line));
                }
                self.scanned = self.buf.len();
                if self.buf.len() > netproto::MAX_FRAME_LINE {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut avail = 0u32;
                unsafe { PeekNamedPipe(HANDLE(self.f.as_raw_handle()), None, 0, None, Some(&mut avail), None) }.map_err(|e| io::Error::other(e.to_string()))?;
                if avail == 0 {
                    return Ok(None);
                }
                let mut tmp = [0u8; 16 * 1024];
                let n = self.f.read(&mut tmp[..(avail as usize).min(16 * 1024)])?;
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.buf.extend_from_slice(&tmp[..n]);
            }
        }
        fn send(&mut self, m: &NetMsg) -> io::Result<()> {
            self.f.write_all(&netproto::encode_line(m))
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["--stdio"] => run(&mut StdioCtl::new()),
        #[cfg(windows)]
        ["--pipe", name, "--service-pid", pid] => match pid.parse::<u32>().ok().and_then(|p| pipe::PipeCtl::connect(name, p).ok()) {
            Some(mut c) => run(&mut c),
            None => 4,
        },
        _ => 64,
    };
    std::process::exit(code);
}
