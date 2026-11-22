#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod capture;
mod clipboard;
mod files;
mod h264;
mod input;
mod power;
mod secret;

use audio::Audio;
use capture::{CaptureCfg, CaptureState, MonitorInfo};
use files::Transfers;
use input::{HeldState, InputEvent};
use power::Power;
use std::sync::Arc;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request};
use tauri::{Manager, State};

struct AppState {
    capture: Arc<CaptureState>,
    held: HeldState,
    transfers: Transfers,
    power: Arc<Power>,
    audio: Arc<Audio>,
}

#[tauri::command]
fn keep_awake(on: bool, state: State<AppState>) {
    state.power.keep_awake(on);
}

#[tauri::command]
fn audio_start(on_pcm: Channel<InvokeResponseBody>, state: State<AppState>) -> Result<(), String> {
    state.audio.start(on_pcm)
}

#[tauri::command]
fn audio_stop(state: State<AppState>) {
    state.audio.stop();
}

#[tauri::command]
fn secret_protect(text: String) -> Option<String> {
    secret::protect(&text)
}

#[tauri::command]
fn secret_unprotect(data: String) -> Option<String> {
    secret::unprotect(&data)
}

#[tauri::command]
fn clip_poll(last: u32) -> clipboard::ClipPoll {
    clipboard::poll(last)
}

#[tauri::command]
fn clip_set(text: String) -> u32 {
    clipboard::set(&text)
}

#[tauri::command]
fn clip_get_image() -> Result<tauri::ipc::Response, String> {
    clipboard::get_image().map(tauri::ipc::Response::new).ok_or_else(|| "no image".to_string())
}

#[tauri::command]
fn clip_set_image(request: Request<'_>) -> Result<u32, String> {
    let InvokeBody::Raw(data) = request.body() else {
        return Err("expected a raw body".into());
    };
    Ok(clipboard::set_image(data))
}

/// Can this PC encode H.264 (Microsoft Media Foundation encoder present)? False on Windows N
/// without the Media Feature Pack; the app then simply keeps using JPEG.
#[tauri::command]
fn h264_supported() -> bool {
    h264::supported()
}

#[tauri::command]
fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    capture::list()
}

#[tauri::command]
fn start_capture(cfg: CaptureCfg, on_frame: Channel<InvokeResponseBody>, state: State<AppState>) {
    capture::start(state.capture.clone(), cfg, on_frame);
}

#[tauri::command]
fn set_capture(cfg: CaptureCfg, state: State<AppState>) {
    capture::reconfigure(&state.capture, cfg);
}

#[tauri::command]
fn request_frame(state: State<AppState>) {
    capture::request_frame(&state.capture);
}

#[tauri::command]
fn stop_capture(state: State<AppState>) {
    capture::stop(&state.capture);
    input::release_all(&state.held);
}

#[tauri::command]
fn inject_input(ev: InputEvent, state: State<AppState>) {
    input::apply(&state.held, state.capture.geometry(), ev);
}

#[tauri::command]
fn release_all_input(state: State<AppState>) {
    input::release_all(&state.held);
}

#[tauri::command]
fn file_open_write(
    app: tauri::AppHandle,
    id: u32,
    name: String,
    size: u64,
    state: State<AppState>,
) -> Result<String, String> {
    let base = app.path().download_dir().map_err(|e| e.to_string())?;
    state.transfers.open(&base, id, &name, size)
}

#[tauri::command]
fn file_write_chunk(request: Request<'_>, state: State<AppState>) -> Result<(), String> {
    let InvokeBody::Raw(data) = request.body() else {
        return Err("expected a raw body".into());
    };
    let id: u32 = request
        .headers()
        .get("x-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .ok_or("missing transfer id")?;
    state.transfers.write(id, data)
}

#[tauri::command]
fn file_close(id: u32, complete: bool, state: State<AppState>) -> Option<String> {
    state.transfers.close(id, complete)
}

#[tauri::command]
fn reveal_download(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let base = app.path().download_dir().map_err(|e| e.to_string())?.join("ZakiLink");
    let p = std::path::PathBuf::from(&path);
    if !p.starts_with(&base) {
        return Err("path outside the ZakiLink download folder".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", p.display()))
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn device_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "My PC".into())
}

/* ---- memory mode: the WebView engine is most of the app's RAM, so its flags are user-selectable ---- */
fn low_memory_flag(app: &tauri::AppHandle) -> std::path::PathBuf {
    app.path().app_config_dir().unwrap_or_default().join("low_memory")
}

#[tauri::command]
fn get_low_memory(app: tauri::AppHandle) -> bool {
    low_memory_flag(&app).exists()
}

#[tauri::command]
fn set_low_memory(app: tauri::AppHandle, on: bool) -> Result<(), String> {
    let p = low_memory_flag(&app);
    if on {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, b"1").map_err(|e| e.to_string())
    } else {
        let _ = std::fs::remove_file(&p);
        Ok(())
    }
}

#[tauri::command]
fn restart_app(app: tauri::AppHandle) {
    app.restart();
}

/// WebRtcHideLocalIpsWithMdns is disabled so the direct (P2P) mode can use real LAN addresses in its
/// ICE candidates (mDNS names often do not resolve between two PCs); it only matters when the opt-in
/// direct mode is on, and it means the other side sees this PC's IP. Keep ONE --disable-features flag.
/// Always: no timer throttling when minimised (a hidden window must not stall the session),
/// network service in-process and no background chatter (fewer processes, less RAM).
/// The GPU stays in its own process so a graphics-driver crash can never take the app down.
const BASE_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,WebRtcHideLocalIpsWithMdns \
--enable-features=NetworkServiceInProcess2 \
--disable-background-timer-throttling --disable-renderer-backgrounding --disable-backgrounding-occluded-windows \
--disable-background-networking --disable-component-update --disable-sync --disable-breakpad";
/// Memory-saving mode: software rendering (no GPU process), ~35% less RAM, a little more CPU.
const LOW_MEM_ARGS: &str = "--disable-gpu --disable-gpu-compositing";

fn main() {
    input::init();
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let mut args = BASE_ARGS.to_string();
            if low_memory_flag(app.handle()).exists() {
                args.push(' ');
                args.push_str(LOW_MEM_ARGS);
            }
            // Fit the window to the screen: on a 1366x768 laptop at 125-150% scaling the usable
            // area is only ~900x470 logical px, so a fixed 1000x680 window ran off the screen.
            let (sw, sh) = match app.handle().primary_monitor() {
                Ok(Some(m)) => {
                    let sf = m.scale_factor().max(1.0);
                    (m.size().width as f64 / sf, m.size().height as f64 / sf)
                }
                _ => (1920.0, 1080.0),
            };
            let win_w = 1000f64.min(sw * 0.94);
            let win_h = 680f64.min(sh * 0.82);
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
                .title("Zaki Link")
                .inner_size(win_w, win_h)
                .min_inner_size(640f64.min(win_w), 400f64.min(win_h))
                .center()
                .additional_browser_args(&args)
                .build()?;
            Ok(())
        })
        .manage(AppState {
            capture: Arc::new(CaptureState::default()),
            held: HeldState::default(),
            transfers: Transfers::default(),
            power: Arc::new(Power::default()),
            audio: Arc::new(Audio::default()),
        })
        .invoke_handler(tauri::generate_handler![
            audio_start,
            audio_stop,
            secret_protect,
            secret_unprotect,
            clip_poll,
            clip_set,
            clip_get_image,
            clip_set_image,
            h264_supported,
            list_monitors,
            start_capture,
            set_capture,
            request_frame,
            stop_capture,
            inject_input,
            release_all_input,
            file_open_write,
            file_write_chunk,
            file_close,
            reveal_download,
            device_name,
            keep_awake,
            get_low_memory,
            set_low_memory,
            restart_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Zaki Link");
}
