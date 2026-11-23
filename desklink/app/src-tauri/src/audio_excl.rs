//! Loopback capture that leaves this app's own sound out (Windows 10 build 19041+).
//!
//! The normal loopback (cpal) records the whole output mix. During a voice chat the other side's
//! voice is played by this app, so that mix contains it and they would hear their own voice come back
//! a fraction of a second late. WASAPI "process loopback" can record everything EXCEPT a process tree:
//! we exclude the embedded browser's (WebView2) tree, which is where all of this app's sound is made.
//!
//! Output is the same as `audio.rs`: 48 kHz stereo f32, 20 ms (960 frame) chunks. Any failure to set
//! this up is reported to the caller, which falls back to the normal capture.

use std::ffi::c_void;
use std::time::Duration;
use tauri::ipc::{Channel, InvokeResponseBody};
use windows::core::{implement, w, Interface, Ref, Result as WResult, HRESULT};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, IAgileObject, IAgileObject_Impl, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcessId, SetEvent, WaitForSingleObject};

const CHUNK_SAMPLES: usize = 960 * 2; // 20 ms, stereo
const VT_BLOB: u16 = 65;

/// PROPVARIANT (x64: 24 bytes) holding a BLOB, built by hand so it does not depend on the crate's wrapper type.
#[repr(C)]
struct RawBlobVariant {
    vt: u16,
    reserved: [u16; 3],
    cb_size: u32,
    pad: u32,
    data: *mut c_void,
}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Done {
    event: HANDLE,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _op: Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> WResult<()> {
        unsafe { SetEvent(self.event) }
    }
}
impl IAgileObject_Impl for Done_Impl {}

struct Com;
impl Com {
    fn new() -> Self {
        // S_FALSE (already initialised on this thread) is fine too
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        Com
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Ev(HANDLE);
impl Drop for Ev {
    fn drop(&mut self) {
        unsafe { let _ = CloseHandle(self.0); }
    }
}

/// The process whose tree makes this app's sound: the WebView2 browser process, our direct child (its
/// renderer and audio-service processes hang below it). Excluding OUR OWN pid is not enough: measured on
/// Windows 11, the sound of the embedded browser still came through, while excluding this child silences it.
fn webview_pid() -> Option<u32> {
    unsafe {
        let me = GetCurrentProcessId();
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            if e.th32ParentProcessID == me && name.eq_ignore_ascii_case("msedgewebview2.exe") {
                found = Some(e.th32ProcessID);
                break;
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

fn activate_client() -> Result<IAudioClient, String> {
    let target = webview_pid().ok_or_else(|| "embedded browser process not found".to_string())?;
    unsafe {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: target,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        let pv = RawBlobVariant {
            vt: VT_BLOB,
            reserved: [0; 3],
            cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pad: 0,
            data: &mut params as *mut _ as *mut c_void,
        };
        let done = Ev(CreateEventW(None, true, false, None).map_err(|e| e.to_string())?);
        let handler: IActivateAudioInterfaceCompletionHandler = Done { event: done.0 }.into();
        let op = ActivateAudioInterfaceAsync(
            w!("VAD\\Process_Loopback"),
            &IAudioClient::IID,
            Some(&pv as *const RawBlobVariant as *const PROPVARIANT),
            &handler,
        )
        .map_err(|e| e.to_string())?;
        if WaitForSingleObject(done.0, 5000).0 != 0 {
            return Err("process loopback activation timed out".into());
        }
        let mut hr = HRESULT(E_FAIL.0);
        let mut unk = None;
        op.GetActivateResult(&mut hr, &mut unk).map_err(|e| e.to_string())?;
        hr.ok().map_err(|e| e.to_string())?;
        unk.ok_or_else(|| "no audio client".to_string())?.cast::<IAudioClient>().map_err(|e| e.to_string())
    }
}

/// Opens the capture and, once it is running, calls `ready()` and keeps sending 20 ms chunks to
/// `on_pcm` until `alive()` turns false. Returns Err only when it could not start (nothing was sent).
pub fn run(on_pcm: Channel<InvokeResponseBody>, alive: impl Fn() -> bool, ready: impl FnOnce()) -> Result<(), String> {
    let _com = Com::new();
    unsafe {
        let client = activate_client()?;
        let fmt = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                200_000, // 20 ms in 100 ns units
                0,
                &fmt,
                None,
            )
            .map_err(|e| e.to_string())?;
        let ev = Ev(CreateEventW(None, false, false, None).map_err(|e| e.to_string())?);
        client.SetEventHandle(ev.0).map_err(|e| e.to_string())?;
        let cap: IAudioCaptureClient = client.GetService().map_err(|e| e.to_string())?;
        client.Start().map_err(|e| e.to_string())?;
        ready();

        let mut acc: Vec<f32> = Vec::with_capacity(CHUNK_SAMPLES * 3);
        while alive() {
            let _ = WaitForSingleObject(ev.0, 100);
            loop {
                let n = match cap.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if n == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                    break;
                }
                let samples = frames as usize * 2;
                if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                    acc.extend(std::iter::repeat(0.0f32).take(samples));
                } else {
                    acc.extend_from_slice(std::slice::from_raw_parts(data as *const f32, samples));
                }
                let _ = cap.ReleaseBuffer(frames);
                while acc.len() >= CHUNK_SAMPLES {
                    let bytes: Vec<u8> = acc.drain(..CHUNK_SAMPLES).flat_map(|s| s.to_le_bytes()).collect();
                    let _ = on_pcm.send(InvokeResponseBody::Raw(bytes));
                }
            }
            if acc.len() > CHUNK_SAMPLES * 20 {
                acc.clear(); // never let a stalled consumer grow this without bound
            }
        }
        let _ = client.Stop();
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}
