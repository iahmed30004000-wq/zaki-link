#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod audit;
mod autostart;
mod audio_excl;
mod blackout;
mod capture;
mod clipboard;
mod desk;
mod elevate;
mod fileset;
mod files;
// The secure-desktop helper's wire protocol, input event type and pipe client: shared sources of the
// helper crate (the app has no workspace, so they are included by path, not as a dependency).
#[path = "../../helper/src/shared/mod.rs"]
mod helper_shared;
mod helper_client;
mod h264;
mod input;
mod local;
mod overlay;
mod own_window;
mod picture;
mod power;
mod recorder;
mod recvdir;
mod route;
mod touch;
mod restart;
mod secret;
mod watchdog;

use audio::Audio;
use capture::{CaptureCfg, CaptureState, MonitorInfo};
use fileset::{FileSets, Finished, Item, Snapshot};
use files::Transfers;
use helper_client::SecureCtl;
use input::{HeldState, InputEvent};
use power::Power;
use std::sync::Arc;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request};
use tauri::{Manager, State};

struct AppState {
    capture: Arc<CaptureState>,
    held: Arc<HeldState>,
    transfers: Transfers,
    sets: FileSets,
    power: Arc<Power>,
    audio: Arc<Audio>,
    secure: Arc<SecureCtl>,
}

/// The helper that ships with the app (next to the exe, put there by the installer from the build's
/// `resources`). Only a SOURCE for the elevated installer: the app never runs it unelevated.
fn bundled_helper(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    use tauri::path::BaseDirectory;
    app.path().resolve("zakilink-helper.exe", BaseDirectory::Resource).ok().filter(|p| p.exists())
}

/// State of the (opt-in) secure-desktop helper: installed / running / trusted / armed / unattended /
/// Ctrl+Alt+Del ready. One short-lived read-only process (<= ~4 s), never elevated.
#[tauri::command]
async fn secure_status(app: tauri::AppHandle) -> Result<helper_client::SecureStatus, String> {
    let bundled = bundled_helper(&app).is_some();
    tauri::async_runtime::spawn_blocking(move || helper_client::status(bundled)).await.map_err(|e| e.to_string())
}

/// Ask for the arming: the PC's user sees a UAC prompt (the consent). Resolves when answered:
/// "armed" | "declined" | "unavailable" | "refused" | "failed". `minutes` is capped at 8 hours.
#[tauri::command]
async fn secure_request_arm(minutes: u32, interactive: Option<bool>) -> Result<helper_client::ArmOutcome, String> {
    // `interactive` = a person at this PC asked for it; absent means no (an old page never raises a prompt by itself)
    let interactive = interactive.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || helper_client::request_arm(minutes, interactive)).await.map_err(|e| e.to_string())
}

/// Path + SHA-256 of the bundled helper, shown to the person before they confirm the installation.
#[tauri::command]
async fn secure_helper_info(app: tauri::AppHandle) -> Result<Option<helper_client::HelperInfo>, String> {
    let src = bundled_helper(&app);
    tauri::async_runtime::spawn_blocking(move || helper_client::helper_info(src)).await.map_err(|e| e.to_string())
}

/// Install the helper service (copy into Program Files + create the service) through a UAC prompt.
/// `expect_sha256` is the digest the person confirmed; a changed file is refused ("changed").
#[tauri::command]
async fn secure_install(unattended: bool, sas_policy: bool, expect_sha256: String, app: tauri::AppHandle) -> Result<helper_client::InstallOutcome, String> {
    let src = bundled_helper(&app);
    tauri::async_runtime::spawn_blocking(move || helper_client::install(src, unattended, sas_policy, &expect_sha256)).await.map_err(|e| e.to_string())
}

/// «Allow before sign-in» ON (8-3d): one UAC prompt. The page passes this PC's relay address, id and key and a pre-login password it made;
/// all of it is checked again in Rust and by the elevated helper, and none of it is logged.
#[tauri::command]
async fn secure_prelogin_set(relay: String, id: u32, key: String, password: String, name: String) -> Result<helper_client::InstallOutcome, String> {
    tauri::async_runtime::spawn_blocking(move || helper_client::prelogin_set(&relay, id, &key, &password, &name)).await.map_err(|e| e.to_string())
}

/// «Allow before sign-in» OFF: delete the stored credentials (one UAC prompt).
#[tauri::command]
async fn secure_prelogin_clear() -> Result<helper_client::InstallOutcome, String> {
    tauri::async_runtime::spawn_blocking(helper_client::prelogin_clear).await.map_err(|e| e.to_string())
}

/// Remove the helper service through a UAC prompt (runs the installed, admin-only copy).
#[tauri::command]
async fn secure_uninstall() -> Result<helper_client::InstallOutcome, String> {
    tauri::async_runtime::spawn_blocking(helper_client::uninstall).await.map_err(|e| e.to_string())
}

/// Start/stop talking to the (already armed) helper. `on_state` gets {ready|desk|sas|err}; `on_frame`
/// gets the secure desktop's JPEG frames, which the UI forwards only to viewers granted `secure`.
#[tauri::command]
fn secure_arm(
    on: bool,
    on_state: Channel<serde_json::Value>,
    on_frame: Channel<InvokeResponseBody>,
    state: State<AppState>,
) {
    state.secure.arm(on, &state.capture, &state.held, if on { Some(on_state) } else { None }, if on { Some(on_frame) } else { None });
}

/// Ctrl+Alt+Del on the host. Err = NOT sent ("unavailable": no connected helper, "rate"); Ok = queued,
/// the real result arrives on the state channel as {sas:{ok,code}}.
#[tauri::command]
fn secure_sas(state: State<AppState>) -> Result<(), String> {
    state.secure.sas().map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
struct CaptureStatus {
    running: bool,
    age_ms: u64,
    locked: bool,
}

/// Is the screen being grabbed, and is the ordinary desktop the one on screen?
#[tauri::command]
fn capture_status(state: State<AppState>) -> CaptureStatus {
    let (running, age_ms) = state.capture.health();
    CaptureStatus { running, age_ms, locked: desk::locked() }
}

/* ---- where received files go: `Downloads\ZakiLink` or `<chosen folder>\ZakiLink` (recvdir.rs). No command takes a path from the webview. ---- */

fn recv_cfg(app: &tauri::AppHandle) -> std::path::PathBuf {
    app.path().app_config_dir().unwrap_or_default().join(recvdir::FILE_NAME)
}

/// The base the next received file goes under (a chosen folder that cannot be written to falls back to Downloads).
fn recv_base(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    let default = app.path().download_dir().map_err(|e| e.to_string())?;
    let custom = recvdir::load(&recv_cfg(app));
    Ok(recvdir::resolve(custom.as_deref(), &default, recvdir::writable).0)
}

fn recv_info(app: &tauri::AppHandle) -> Result<recvdir::Info, String> {
    let default = app.path().download_dir().map_err(|e| e.to_string())?;
    let custom = recvdir::load(&recv_cfg(app));
    Ok(recvdir::info(custom.as_deref(), &default, recvdir::writable))
}

#[tauri::command]
async fn recv_dir_get(app: tauri::AppHandle) -> Result<recvdir::Info, String> {
    tauri::async_runtime::spawn_blocking(move || recv_info(&app)).await.map_err(|e| e.to_string())?
}

/// Opens the system folder picker (owned by the main window), checks the pick and keeps it. `None` = the person cancelled.
/// Errors: "unusable" / "long" (the folder cannot be used), "busy" (a picker is already open), "unsupported".
#[tauri::command]
async fn recv_dir_pick(app: tauri::AppHandle, window: tauri::WebviewWindow) -> Result<Option<recvdir::Info>, String> {
    #[cfg(windows)]
    {
        static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        use std::sync::atomic::Ordering;
        if OPEN.swap(true, Ordering::SeqCst) {
            return Err("busy".into());
        }
        let start = recv_base(&app).ok();
        let picked = tauri::async_runtime::spawn_blocking(move || {
            let mut d = rfd::FileDialog::new().set_parent(&window);
            if let Some(s) = start {
                d = d.set_directory(s);
            }
            d.pick_folder()
        })
        .await;
        OPEN.store(false, Ordering::SeqCst);
        let Some(dir) = picked.map_err(|e| e.to_string())? else { return Ok(None) };
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || -> Result<Option<recvdir::Info>, String> {
            recvdir::check_choice(&dir).map_err(|e| e.to_string())?;
            if !recvdir::writable(&dir) {
                return Err("unusable".into());
            }
            recvdir::save(&recv_cfg(&app2), &dir)?;
            audit::log("recv_dir chosen");
            recv_info(&app2).map(Some)
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = (app, window);
        Err("unsupported".into())
    }
}

/// Back to `Downloads\ZakiLink`.
#[tauri::command]
async fn recv_dir_reset(app: tauri::AppHandle) -> Result<recvdir::Info, String> {
    tauri::async_runtime::spawn_blocking(move || {
        recvdir::clear(&recv_cfg(&app))?;
        audit::log("recv_dir reset");
        recv_info(&app)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Writes the diagnostics report the person asked for into the received-files folder (`ZakiLink`) and returns its path.
#[tauri::command]
fn save_diagnostics(app: tauri::AppHandle, text: String) -> Result<String, String> {
    if text.len() > 400_000 {
        return Err("too big".into());
    }
    let dir = recv_base(&app)?.join(recvdir::SUB);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let path = dir.join(format!("zakilink-diag-{stamp}.txt"));
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn keep_awake(on: bool, state: State<AppState>) {
    state.power.keep_awake(on);
}

#[tauri::command]
fn audio_start(on_pcm: Channel<InvokeResponseBody>, exclude_self: Option<bool>, state: State<AppState>) -> Result<bool, String> {
    state.audio.start(on_pcm, exclude_self.unwrap_or(false))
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

/// The current clipboard sequence number (cheap; used to detect that the user copied something meanwhile).
#[tauri::command]
fn clip_seq() -> u32 {
    clipboard::current_seq()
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
    state.secure.set_cfg(cfg.fps, cfg.quality, cfg.scale);
    capture::start(state.capture.clone(), cfg, on_frame);
}

#[tauri::command]
fn set_capture(cfg: CaptureCfg, state: State<AppState>) {
    state.secure.set_cfg(cfg.fps, cfg.quality, cfg.scale);
    capture::reconfigure(&state.capture, cfg);
}

#[tauri::command]
fn request_frame(state: State<AppState>) {
    capture::request_frame(&state.capture);
    state.secure.refresh(); // while the helper provides the picture, it needs the nudge too
}

#[tauri::command]
fn stop_capture(state: State<AppState>) {
    capture::stop(&state.capture);
    input::release_all(&state.held);
    touch::release_all();
    state.secure.arm(false, &state.capture, &state.held, None, None);
}

/// The one gate for remote input (see route.rs). `secure_ok`: the viewer driving right now holds the
/// `secure` grant; it only matters while the lock screen / UAC is up (then input goes to the helper,
/// or is dropped when the driver has no grant). NextLayout always stays local.
#[tauri::command]
fn inject_input(ev: InputEvent, secure_ok: Option<bool>, state: State<AppState>) {
    state.secure.inject(ev, secure_ok.unwrap_or(false), &state.capture, &state.held);
}

/// Windows lock (like Win+L). Nothing is closed or signed out. The decision whether to call it (the person at this PC allowed it,
/// the viewer has control) is made before, in ui/lock-gate.js.
#[tauri::command]
fn lock_workstation() -> Result<(), String> {
    desk::lock_workstation()
}

#[tauri::command]
fn release_all_input(state: State<AppState>) {
    input::release_all(&state.held);
    touch::release_all();
    state.secure.release();
}

/// ms since the person at this PC last moved the real mouse (u64::MAX = never); the UI uses it for «host first» (ui/mv-gate.js).
#[tauri::command]
fn local_idle_ms() -> u64 {
    local::idle_ms()
}

/// «Host first»: the page switches the cursor-looking thread on while the setting is on AND somebody is connected (and off otherwise),
/// so the answer of `local_idle_ms` does not depend on how fast the page's timers run (a hidden or minimised window slows them down).
#[tauri::command]
fn local_watch(on: bool) {
    local::set_watching(on);
}

/// «Touch mode» (several viewers on; the person at this PC switched it on in Settings): the switch the UI pushes. While it is off, `inject_touch` refuses everything.
#[tauri::command]
fn set_touch_mode(on: bool) {
    touch::set_on(on);
}

#[tauri::command]
fn inject_touch(id: u8, phase: String, x: f64, y: f64, state: State<AppState>) {
    if state.capture.secure.load(std::sync::atomic::Ordering::Relaxed) {
        touch::release_all();
        return;
    }
    touch::apply(state.capture.geometry(), id, &phase, x, y);
}

/// Opens a received file for writing under the received-files folder (see recvdir.rs). Blocking-pool work: the
/// folder may sit on a slow or unplugged drive, and that must never freeze the window.
#[tauri::command]
async fn file_open_write(app: tauri::AppHandle, id: u32, name: String, size: u64) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let base = recv_base(&app)?;
        fileset::check_space(&base, size)?;   // Err("space"): not enough free disk
        app.state::<AppState>().transfers.open(&base, id, &name, size)
    })
    .await
    .map_err(|e| e.to_string())?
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

/* ---- files copied in Explorer (CF_HDROP): no command takes a path from the webview ---- */

/// Sender: reads the copied paths from the clipboard, walks them and registers them under `id`.
/// Errors: "none", "many", "big", "long", "busy".
#[tauri::command]
async fn fileset_snapshot(app: tauri::AppHandle, id: u32) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<AppState>().sets.snapshot(id))
        .await
        .map_err(|e| e.to_string())?
}

/// Sender: the next `len` bytes of the registered set's byte stream.
#[tauri::command]
async fn fileset_read(app: tauri::AppHandle, id: u32, len: usize) -> Result<tauri::ipc::Response, String> {
    if len == 0 || len > 1024 * 1024 {
        return Err("bad length".into());
    }
    tauri::async_runtime::spawn_blocking(move || app.state::<AppState>().sets.read(id, len))
        .await
        .map_err(|e| e.to_string())?
        .map(tauri::ipc::Response::new)
}

#[tauri::command]
fn fileset_release(id: u32, state: State<AppState>) {
    state.sets.release(id);
}

/// The commands below do real file-system work (creating up to 2000 folders, appending chunks, deleting up
/// to 4 GB), so they run on the blocking pool and never on the thread that drives the window.

/// Receiver: validates the manifest and creates `Downloads\ZakiLink\Clipboard`; returns that folder.
/// Errors include "space" (the disk is too full) and "busy".
#[tauri::command]
async fn fileset_open(app: tauri::AppHandle, id: u32, items: Vec<Item>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let base = recv_base(&app)?;
        app.state::<AppState>().sets.open(&base, id, &items)
    })
    .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn fileset_write(app: tauri::AppHandle, request: Request<'_>) -> Result<(), String> {
    let InvokeBody::Raw(data) = request.body() else {
        return Err("expected a raw body".into());
    };
    let id: u32 = request
        .headers()
        .get("x-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .ok_or("missing transfer id")?;
    let data = data.clone();   // one chunk (64 KB): the blocking task needs to own it
    tauri::async_runtime::spawn_blocking(move || app.state::<AppState>().sets.write(id, &data))
        .await
        .map_err(|e| e.to_string())?
}

/// Receiver: all bytes arrived. `expect_seq` (clipboard sequence number noted at accept time) asks for the
/// received top-level entries to be put on the clipboard (CF_HDROP) - only if nothing was copied since.
#[tauri::command]
async fn fileset_finish(app: tauri::AppHandle, id: u32, expect_seq: Option<u32>) -> Result<Finished, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<AppState>().sets.finish(id, expect_seq))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn fileset_cancel(app: tauri::AppHandle, id: u32) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<AppState>().sets.cancel(id))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn reveal_download(app: tauri::AppHandle, path: String) -> Result<(), String> {
    // the current received-files folder, and the default one (files received before the folder was changed stay revealable)
    let mut roots = vec![recv_base(&app)?];
    if let Ok(d) = app.path().download_dir() {
        roots.push(d);
    }
    let p = std::path::PathBuf::from(&path);
    if !recvdir::reveal_allowed(&p, &roots) {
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
fn updates_disabled() -> bool {
    // CI only (a debug build, never the shipped one): the real-app tests run with the debugging port, and the live feed always holds a
    // newer version than a test build, so they must never start an update by themselves
    #[cfg(debug_assertions)]
    let off = std::env::var("ZAKILINK_DEBUG_PORT").map(|p| !p.is_empty()).unwrap_or(false);
    #[cfg(not(debug_assertions))]
    let off = false;
    off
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

/// "Start with Windows" (opt-in, see autostart.rs): is it on, and switch it.
#[tauri::command]
fn autostart_get() -> autostart::Info {
    autostart::get()
}

#[tauri::command]
fn autostart_set(on: bool) -> Result<(), String> {
    autostart::set(on)
}

#[tauri::command]
fn restart_app(app: tauri::AppHandle) {
    // Tauri starts the new instance itself: the watcher must see a normal exit, not a kill
    watchdog::mark_clean(std::process::id());
    app.restart();
}

/// Restart this PC now (a viewer with control asked and the owner left that option on). `force` closes hung programs too.
/// The caller has already written down how the viewer comes back and told it.
#[tauri::command]
fn system_restart(force: bool) -> Result<(), String> {
    restart::system_restart(force)
}

/// Hide this PC's screen from the room (not from the viewer) while a viewer with control works, or show it again. The page has
/// already checked the owner's switch and the viewer's control. Err: "unsupported" (Windows older than 10 2004), "hotkey", other.
#[tauri::command]
fn blackout_set(on: bool) -> Result<(), String> {
    blackout::set(on)
}

/// (hidden now, the owner just brought the screen back with Ctrl+Alt+Shift+B). The second flag is cleared by reading.
#[tauri::command]
fn blackout_status() -> (bool, bool) {
    blackout::status()
}

/// The viewers' pointers on this PC's own screen («أكثر من ماوس»): a click-through window over the shared monitor, hidden from the
/// capture. An empty list hides it. The page only sends a list while the owner has the feature and the option on.
#[tauri::command]
fn overlay_pointers(list: Vec<overlay::Pointer>, state: State<AppState>) {
    let g = state.capture.geometry();
    overlay::set(overlay::prepare(&list, (g.x, g.y, g.width, g.height)), (g.x, g.y, g.width, g.height));
}

/// Session recording (the page decided it is allowed: the setting is on and every viewer announced it can show the "recording"
/// banner). Returns the folder. Only the JPEG frames the app already sends are kept; see recorder.rs.
#[tauri::command]
fn rec_start(label: String, fps: u32, segment_min: u32, max_mb: u32) -> Result<String, String> {
    recorder::start(&label, fps, segment_min, max_mb).map(|d| d.to_string_lossy().into_owned())
}

/// One picture (the JPEG body of a frame, raw bytes).
#[tauri::command]
fn rec_frame(request: Request<'_>) -> Result<(), String> {
    let InvokeBody::Raw(data) = request.body() else {
        return Err("expected a raw body".into());
    };
    recorder::frame(data)
}

#[tauri::command]
fn rec_stop() -> Result<(), String> {
    recorder::stop()
}

/// (recording, finished segments, bytes of the segment being written, last write error or "")
#[tauri::command]
fn rec_status() -> (bool, u32, u64, String) {
    recorder::status()
}

#[tauri::command]
fn rec_open_folder() -> Result<(), String> {
    recorder::open_folder()
}

/// One line in the per-user audit log (restarts, returns, kills of the app). The page never sends secrets here.
#[tauri::command]
fn audit_log(line: String) {
    audit::log(&line);
}

/// The viewers allowed to come back after a restart: written and flushed to disk (a hard kill may follow at once).
#[tauri::command]
fn return_save(text: String) -> Result<(), String> {
    audit::save_return(&text)
}

#[tauri::command]
fn return_load() -> Option<String> {
    audit::load_return()
}

/// The devices the owner chose to trust («ثق بهالجهاز»): a file of its own, written and flushed like the return file.
/// The device book (see audit.rs): written whole and flushed at every change; the page protects the passwords in it (DPAPI) first.
#[tauri::command]
fn devices_save(text: String) -> Result<(), String> {
    audit::save_devices(&text)
}

#[tauri::command]
fn devices_load() -> Option<String> {
    audit::load_devices()
}

#[tauri::command]
fn trust_save(text: String) -> Result<(), String> {
    audit::save_trust(&text)
}

#[tauri::command]
fn trust_load() -> Option<String> {
    audit::load_trust()
}

/// The page is alive: called every few seconds (the watcher kills and restarts an app whose page stops answering).
#[tauri::command]
fn app_alive() {
    watchdog::beat(std::process::id());
}

/// Make sure a watcher runs (it is started once; true = started now). Off: the current watcher stands down.
#[tauri::command]
fn watchdog_set(on: bool) -> Result<bool, String> {
    if on {
        watchdog::ensure()
    } else {
        watchdog::mark_clean(std::process::id());
        Ok(false)
    }
}

/// The app is about to be closed on purpose by an update: the watcher must not start it again (for at most 30 minutes).
#[tauri::command]
fn watchdog_pause(minutes: u32) {
    watchdog::pause_for(u64::from(minutes));
}

/// "Restart the app" from the phone: end this process the hard way (like End task in Task Manager) and let the watcher start it
/// again. With no watcher available Tauri restarts the app itself.
#[tauri::command]
fn app_hard_restart(app: tauri::AppHandle) {
    // The hard end is only taken when a watcher really guards THIS process (it may take a moment to start): otherwise nobody would
    // bring the app back, so Tauri restarts it itself.
    let guarded = watchdog::ensure().is_ok() && {
        let mut up = watchdog::guarding_me();
        for _ in 0..20 {
            if up {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            up = watchdog::guarding_me();
        }
        up
    };
    if guarded {
        std::process::exit(86);
    }
    watchdog::mark_clean(std::process::id());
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
    // `zakilink.exe --watchdog <pid>`: the small watcher process, no window, nothing else of the app
    if let Some(pid) = watchdog::requested(std::env::args()) {
        std::process::exit(watchdog::run_main(pid));
    }
    // a fresh start of the app: whatever pause an installer or an earlier update left for the watcher is over
    watchdog::pause_for(0);
    input::init();
    // started by the Windows Run key (nobody asked for this window): open minimised and keep the focus where it is
    let quiet_start = autostart::launched_by_autostart(std::env::args());
    if quiet_start {
        autostart::heal();
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let mut args = BASE_ARGS.to_string();
            // CI only (a debug build, never the shipped one): lets the real-app restart test reach the page through WebView2's debugging port
            #[cfg(debug_assertions)]
            if let Ok(p) = std::env::var("ZAKILINK_DEBUG_PORT") {
                if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
                    args.push_str(&format!(" --remote-debugging-port={p}"));
                }
            }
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
            // a recording cut by a crash or a kill is finished (made playable) now, even if recording stays off
            if let Some(dir) = recorder::default_dir() {
                let _ = std::thread::Builder::new().name("zl-rec-repair".into()).spawn(move || {
                    recorder::repair_dir(&dir);
                });
            }
            // old received `Clipboard*` folders (7+ days) are cleaned up in the background
            // (the default folder and the chosen one, if any; asked on the worker: a chosen network drive may answer slowly)
            {
                let handle = app.handle().clone();
                let _ = std::thread::Builder::new().name("zl-sweep".into()).spawn(move || {
                    let mut bases = Vec::new();
                    if let Ok(dl) = handle.path().download_dir() {
                        bases.push(dl);
                    }
                    if let Ok(b) = recv_base(&handle) {
                        if !bases.contains(&b) {
                            bases.push(b);
                        }
                    }
                    for b in bases {
                        fileset::sweep_old(&b.join(recvdir::SUB), fileset::STALE_AFTER);
                    }
                });
            }
            // service mode: the running helper service replaces itself with the newer, release-signed one that ships with this app
            // (no UAC prompt, only when it is safe: not armed, strictly newer, signature checked by the service itself)
            if let Some(src) = bundled_helper(app.handle()) {
                let _ = std::thread::Builder::new().name("zl-helper-upgrade".into()).spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(25));
                    match helper_client::offer_upgrade(Some(src)) {
                        helper_client::UpgradeOutcome::Done => audit::log("helper_upgrade ok"),
                        helper_client::UpgradeOutcome::Refused(c) => audit::log(&format!("helper_upgrade refused {c}")),
                        _ => {}
                    }
                });
            }
            let window = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
                .title("Zaki Link")
                .inner_size(win_w, win_h)
                .min_inner_size(640f64.min(win_w), 400f64.min(win_h))
                .center()
                .focused(!quiet_start)
                .additional_browser_args(&args)
                .build()?;
            if quiet_start {
                let _ = window.minimize();
            }
            #[cfg(windows)]
            if let Ok(h) = window.hwnd() {
                own_window::block_window_menu(h.0 as isize);
            }
            #[cfg(not(windows))]
            let _ = window;
            Ok(())
        })
        .manage(AppState {
            capture: Arc::new(CaptureState::default()),
            held: Arc::new(HeldState::default()),
            transfers: Transfers::default(),
            sets: FileSets::default(),
            power: Arc::new(Power::default()),
            audio: Arc::new(Audio::default()),
            secure: Arc::new(SecureCtl::default()),
        })
        .invoke_handler(tauri::generate_handler![
            audio_start,
            audio_stop,
            secret_protect,
            secret_unprotect,
            clip_poll,
            clip_seq,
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
            inject_touch,
            set_touch_mode,
            local_idle_ms,
            local_watch,
            release_all_input,
            file_open_write,
            file_write_chunk,
            file_close,
            fileset_snapshot,
            fileset_read,
            fileset_release,
            fileset_open,
            fileset_write,
            fileset_finish,
            fileset_cancel,
            reveal_download,
            recv_dir_get,
            recv_dir_pick,
            recv_dir_reset,
            device_name,
            keep_awake,
            capture_status,
            save_diagnostics,
            updates_disabled,
            get_low_memory,
            set_low_memory,
            autostart_get,
            autostart_set,
            restart_app,
            system_restart,
            blackout_set,
            overlay_pointers,
            blackout_status,
            rec_start,
            rec_frame,
            rec_stop,
            rec_status,
            rec_open_folder,
            app_alive,
            audit_log,
            return_save,
            return_load,
            trust_save,
            devices_save,
            devices_load,
            trust_load,
            watchdog_set,
            watchdog_pause,
            app_hard_restart,
            secure_status,
            secure_request_arm,
            secure_helper_info,
            secure_install,
            secure_uninstall,
            secure_prelogin_set,
            secure_prelogin_clear,
            secure_arm,
            secure_sas,
            lock_workstation,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Zaki Link")
        .run(|_app, event| {
            // a normal exit: the watcher must not treat it as a kill
            if let tauri::RunEvent::Exit = event {
                let _ = blackout::set(false);
                let _ = recorder::stop();
                watchdog::mark_clean(std::process::id());
            }
        });
}
