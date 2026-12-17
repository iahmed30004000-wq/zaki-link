//! Secure-desktop helper (lock screen / UAC / Ctrl+Alt+Del): the app side.
//!
//! The helper is an OPT-IN Windows service (installed from Settings, behind a UAC prompt) that is
//! DISARMED by default: it captures nothing, injects nothing and offers this app no pipe. It is armed
//! only by an administrator's consent (`request_arm`: the app launches the helper elevated, Windows
//! shows UAC on the secure desktop; or, if an administrator installed it in unattended mode, without
//! a prompt). The app itself never writes system state.
//!
//! Once armed, this module connects to the session agent over a locked-down named pipe, keeps a
//! heartbeat lease alive, routes the secure desktop's frames to a SEPARATE channel (the UI hands them
//! only to viewers granted `secure`) and routes input through the single gate in `route.rs`. All
//! I/O is event driven (overlapped read event + a wake event): no polling loop, ~0 CPU when idle.
//! If the helper goes quiet for 5 s while the secure desktop is shown, the app falls back to the
//! normal capture and says so.
//!
//! The wire protocol, the input event type and the pipe client are the helper crate's own shared
//! sources (`../../helper/src/shared`), so there is exactly one definition of each.

use crate::capture::CaptureState;
use crate::elevate::{self, Elevated};
use crate::helper_shared::client::{self, ctl_request, Conn, Incoming};
use crate::helper_shared::ctl::CtlReq;
use crate::helper_shared::hash;
use crate::helper_shared::input_event::InputEvent;
use crate::helper_shared::trust;
use crate::helper_shared::paths;
use crate::helper_shared::proto::{Cfg, HelperMsg, BEAT_MS, PROTO};
use crate::input::{self, HeldState};
use crate::route::{InputRouter, Route, Side};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::collections::VecDeque;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};

const PIPE_NAME: &str = "zakilink-helper";
const SERVICE_NAME: &str = "ZakiLinkHelper";
/// Oldest helper build this app is happy with (`--status` reports the installed version).
const MIN_HELPER_VERSION: (u32, u32, u32) = (0, 4, 0);
/// After arming, the agent needs a moment to start: try to connect for this long.
const CONNECT_WINDOW: Duration = Duration::from_secs(12);
const CONNECT_STEP: Duration = Duration::from_millis(500);
/// No message from the helper (frames, desk reports, heartbeats) for this long while the secure
/// desktop is shown = the helper is stuck: fall back to the normal capture.
pub const STALE_AFTER: Duration = Duration::from_secs(5);
const SAS_MIN_GAP: Duration = Duration::from_secs(3);
/// `--status` must answer quickly or it is treated as "not available".
const STATUS_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Serialize, Clone, Default, Debug)]
pub struct SecureStatus {
    /// installed, running, in a trusted location and of a compatible version: it can be armed
    pub ok: bool,
    pub installed: bool,
    pub running: bool,
    pub trusted: bool,
    /// armed right now (an administrator consented / unattended mode) and for how long
    pub armed: bool,
    pub remaining_s: u64,
    /// installed in unattended mode (arming needs no UAC prompt: a documented trade-off)
    pub unattended: bool,
    /// Windows lets the service send Ctrl+Alt+Del (SoftwareSASGeneration = 1 or 3)
    pub sas_ready: bool,
    pub ver: String,
    /// installed but too old for this app
    pub update_needed: bool,
    /// the installer ships a helper next to the app (so "install" can work)
    pub bundled: bool,
    /// when the installed helper was signed (unix seconds, 0 = unknown)
    pub pkg_ts: u64,
    /// the installed helper has the pre-login bridge and zakilink-net.exe is installed beside it (the settings switch needs both)
    pub bridge_ready: bool,
    /// the separate «allow before sign-in» switch is on
    pub prelogin: bool,
    /// the pre-login net process: off | connecting | online | refused | offline | yielded
    pub net: String,
}

#[derive(Deserialize, Default)]
struct RawStatus {
    #[serde(default)]
    ver: String,
    #[serde(default)]
    installed: bool,
    #[serde(default)]
    running: bool,
    #[serde(default)]
    trusted: bool,
    #[serde(default)]
    armed: bool,
    #[serde(default)]
    remaining_s: u64,
    #[serde(default)]
    unattended: bool,
    #[serde(default)]
    sas_ready: bool,
    /// signing time of the installed helper (0 = unknown / an older helper that does not report it)
    #[serde(default)]
    pkg_ts: u64,
    #[serde(default)]
    bridge: bool,
    #[serde(default)]
    net_exe: bool,
    #[serde(default)]
    prelogin: bool,
    #[serde(default)]
    net: String,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArmOutcome {
    Armed,
    /// the person at the PC declined the UAC prompt
    Declined,
    /// not installed / not running / not trusted / too old
    Unavailable,
    /// the service said no (for example: not the console session)
    Refused,
    Failed,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallOutcome {
    Done,
    Declined,
    Failed,
    /// the installer did not ship the helper
    Missing,
    /// the installed helper is not in an admin-only location (checked in-process): never elevated
    Untrusted,
    /// the bundled exe is not the one the person confirmed (its SHA-256 changed)
    Changed,
}

enum Out {
    Cfg(Cfg),
    Input(InputEvent),
    Refresh,
    Release,
    Sas,
}

/// Requests to the helper wait here (a bounded queue: a stuck helper cannot make the app's memory grow).
/// When it is full, mouse moves / wheel / old refreshes and configs go first; a key or button UP, a
/// release or a Ctrl+Alt+Del request is never dropped (a lost "up" leaves a key stuck on the lock screen).
struct OutQueue {
    q: VecDeque<Out>,
}

const QUEUE_SOFT_CAP: usize = 512;
const QUEUE_HARD_CAP: usize = 4096;

impl OutQueue {
    fn new() -> OutQueue {
        OutQueue { q: VecDeque::new() }
    }

    fn lossy(o: &Out) -> bool {
        matches!(o, Out::Input(InputEvent::MouseMove { .. }) | Out::Input(InputEvent::Wheel { .. }) | Out::Refresh | Out::Cfg(_))
    }

    fn critical(o: &Out) -> bool {
        matches!(o, Out::Input(InputEvent::KeyUp { .. }) | Out::Input(InputEvent::MouseUp { .. }) | Out::Release | Out::Sas)
    }

    /// False = the new request was dropped.
    fn push(&mut self, o: Out) -> bool {
        if self.q.len() < QUEUE_SOFT_CAP {
            self.q.push_back(o);
            return true;
        }
        if matches!(o, Out::Input(InputEvent::MouseMove { .. }) | Out::Input(InputEvent::Wheel { .. })) {
            return false; // the newest move is the least valuable one of a backlog
        }
        if let Some(i) = self.q.iter().position(Self::lossy) {
            self.q.remove(i);
            self.q.push_back(o);
            return true;
        }
        if self.q.len() < QUEUE_HARD_CAP || Self::critical(&o) {
            self.q.push_back(o);
            return true;
        }
        false
    }

    fn pop(&mut self) -> Option<Out> {
        self.q.pop_front()
    }
}

/// Auto-reset event that wakes the manager thread.
struct WakeEvent(HANDLE);
unsafe impl Send for WakeEvent {}
unsafe impl Sync for WakeEvent {}
impl WakeEvent {
    fn new() -> Option<WakeEvent> {
        unsafe { CreateEventW(None, false, false, windows::core::PCWSTR::null()).ok().map(WakeEvent) }
    }
    fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }
}
impl Drop for WakeEvent {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Default)]
struct Inner {
    /// a manager thread is (or should be) connected
    armed: bool,
    connected: bool,
    q: Option<Arc<Mutex<OutQueue>>>,
    wake: Option<Arc<WakeEvent>>,
}

#[derive(Default)]
pub struct SecureCtl {
    inner: Mutex<Inner>,
    gen: AtomicU64,
    last_sas: Mutex<Option<Instant>>,
    cfg: Mutex<Cfg>,
    router: Mutex<InputRouter>,
}

/// The secret the helper was armed with (the agent requires it in Hello). Set by `request_arm`.
static NONCE: Mutex<Option<String>> = Mutex::new(None);

/// 16 random bytes from the OS RNG, hex.
fn new_nonce() -> Option<String> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut b = [0u8; 16];
    let st = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if st.0 != 0 {
        return None;
    }
    Some(hash::hex(&b))
}

fn dev_pipe() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Ok(n) = std::env::var("ZAKILINK_HELPER_PIPE") {
        if !n.is_empty() {
            return Some(n);
        }
    }
    None
}

fn pipe_name() -> String {
    dev_pipe().unwrap_or_else(|| PIPE_NAME.to_string())
}

/// The pipe server must be exactly the installed helper (`<known Program Files>\Zaki Link Helper\...`,
/// admin-writable only), otherwise another local user could squat the pipe name and read the viewer's
/// keystrokes. Debug builds with ZAKILINK_HELPER_PIPE set skip the check (dev agent).
fn expected_server() -> Option<PathBuf> {
    if dev_pipe().is_some() {
        return None;
    }
    paths::installed_exe()
}

fn parse_ver(v: &str) -> (u32, u32, u32) {
    let mut it = v.split('.').map(|p| p.trim().parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

fn status_from_raw(r: RawStatus) -> SecureStatus {
    let too_old = parse_ver(&r.ver) < MIN_HELPER_VERSION;
    SecureStatus {
        ok: r.installed && r.running && r.trusted && !too_old,
        installed: r.installed,
        running: r.running,
        trusted: r.trusted,
        armed: r.armed,
        remaining_s: r.remaining_s,
        unattended: r.unattended,
        sas_ready: r.sas_ready,
        update_needed: r.installed && too_old,
        pkg_ts: r.pkg_ts,
        bridge_ready: r.installed && r.unattended && r.bridge && r.net_exe && !too_old,
        prelogin: r.prelogin,
        net: r.net,
        ver: r.ver,
        bundled: false,
    }
}

/// Run the installed helper's `--status` (read-only, no elevation) and parse its one JSON line.
fn run_status(exe: &Path) -> Option<RawStatus> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(exe).arg("--status").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        let _ = (&mut out).take(8192).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let got = rx.recv_timeout(STATUS_TIMEOUT).ok();
    let _ = child.kill(); // our own child (a no-op when it already exited)
    let _ = child.wait();
    serde_json::from_slice(&got?).ok()
}

/// Status of the (opt-in) helper. Cheap: one short-lived process.
pub fn status(bundled: bool) -> SecureStatus {
    if dev_pipe().is_some() {
        // dev agent (debug builds only): behaves like an installed, armed helper
        return SecureStatus { ok: true, installed: true, running: true, trusted: true, armed: true, ver: env!("CARGO_PKG_VERSION").into(), bundled, ..Default::default() };
    }
    // the location is judged HERE, from the real DACL, before the installed exe is even run: the
    // `trusted` it reports about itself is not taken on faith
    let exe = paths::installed_exe().filter(|p| p.exists());
    let trusted = exe.as_ref().map(|p| trust::verify_trusted_location(p).is_ok()).unwrap_or(false);
    let mut st = match exe.as_ref().filter(|_| trusted).and_then(|p| run_status(p)) {
        Some(mut r) => {
            r.trusted = true;
            status_from_raw(r)
        }
        None => SecureStatus { installed: exe.is_some(), trusted, ..Default::default() },
    };
    st.bundled = bundled;
    st
}

/// May the arming raise a UAC prompt? Only when somebody at the PC asked for the grant (`interactive`) AND the
/// helper is the consent-mode one. With the unattended helper the service is asked directly and a prompt is
/// never shown, not even as a fallback; a viewer that came back by itself (after an update / restart) or an
/// automatic grant is never `interactive`, so nothing pops up on a PC nobody is sitting at.
pub fn may_prompt(unattended: bool, interactive: bool) -> bool {
    !unattended && interactive
}

/// Ask for the arming. Without unattended mode and with a person asking (`interactive`) this shows the UAC
/// prompt (the consent); with the unattended helper the service is asked directly, never a prompt.
/// Blocks until the answer (up to the UAC timeout): call it off the UI thread.
pub fn request_arm(minutes: u32, interactive: bool) -> ArmOutcome {
    if dev_pipe().is_some() {
        return ArmOutcome::Armed;
    }
    let st = status(false);
    if !st.ok {
        return ArmOutcome::Unavailable;
    }
    let (Some(exe), Ok(me)) = (paths::installed_exe(), std::env::current_exe()) else { return ArmOutcome::Failed };
    // never elevate anything that a normal user could have replaced (re-checked right before use)
    if trust::verify_trusted_location(&exe).is_err() {
        return ArmOutcome::Unavailable;
    }
    let minutes = minutes.clamp(1, 480);
    let image = me.to_string_lossy().into_owned();
    let Some(nonce) = new_nonce() else { return ArmOutcome::Failed };
    let outcome = (|| {
        if st.unattended {
            // the administrator chose this at install time: no UAC prompt
            let req = CtlReq::Arm { minutes, image: Some(image.clone()), nonce: Some(nonce.clone()) };
            match ctl_request(&format!("{SERVICE_NAME}-usr"), &req, Duration::from_secs(5), Some(&exe)) {
                Ok(r) if r.ok => return ArmOutcome::Armed,
                Ok(_) => return ArmOutcome::Refused,
                Err(_) => return ArmOutcome::Unavailable, // not reachable: no prompt as a fallback, the viewer is told
            }
        }
        if !may_prompt(st.unattended, interactive) {
            return ArmOutcome::Unavailable;
        }
        // `--client-image=<path>` is ONE token (the helper dispatches on its first argument only)
        let Some(q) = elevate::quote_arg(&image) else { return ArmOutcome::Failed };
        let token = format!("\"--client-image={}\"", &q[1..q.len() - 1]);
        match elevate::run_elevated(&exe, &format!("--arm {minutes} {token} --nonce={nonce}"), 120_000) {
            Elevated::Exited(0) => ArmOutcome::Armed,
            Elevated::Exited(4) => ArmOutcome::Refused,
            Elevated::Exited(3) => ArmOutcome::Unavailable,
            Elevated::Exited(_) => ArmOutcome::Failed,
            Elevated::Declined => ArmOutcome::Declined,
            Elevated::Failed(_) => ArmOutcome::Failed,
        }
    })();
    *NONCE.lock().unwrap() = if outcome == ArmOutcome::Armed { Some(nonce) } else { None };
    outcome
}

/// First helper build that can replace itself (`{"op":"upgrade"}`); an older one is left alone and keeps working as before.
const SELF_UPGRADE_FROM: (u32, u32, u32) = (0, 5, 0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeOutcome {
    /// nothing to do (not installed / not the service mode / the installed one is already as new / an older helper)
    NotNeeded,
    /// the service accepted the file and restarts itself
    Done,
    /// the service said no (the code is its own: busy, not_newer, bad_signature ...)
    Refused(String),
    Unavailable,
}

/// Service mode only (unattended helper): offer the helper that ships with this app to the running service, which checks the release
/// signature, that it is strictly newer and that nobody is driving the secure desktop, then replaces itself and restarts. No UAC prompt.
/// Never elevates, never installs: with anything else (consent mode, an older helper, not installed) it does nothing.
pub fn offer_upgrade(bundled: Option<PathBuf>) -> UpgradeOutcome {
    use crate::helper_shared::upgrade;
    if dev_pipe().is_some() {
        return UpgradeOutcome::NotNeeded;
    }
    let Some(src) = bundled.filter(|p| p.exists()) else { return UpgradeOutcome::NotNeeded };
    // this build carries no service key (the owner has not added one): the service would refuse anyway, so do not even ask
    if upgrade::service_pubkey().is_none() {
        return UpgradeOutcome::NotNeeded;
    }
    let st = status(true);
    if !st.ok || !st.unattended || st.armed || parse_ver(&st.ver) < SELF_UPGRADE_FROM {
        return UpgradeOutcome::NotNeeded;
    }
    let mut sigp = src.as_os_str().to_owned();
    sigp.push(".sig");
    let ts = std::fs::read_to_string(Path::new(&sigp)).ok().filter(|s| s.len() <= upgrade::MAX_SIG).and_then(|s| upgrade::sig_timestamp(&s));
    if !ts.is_some_and(|ts| upgrade::is_newer(st.pkg_ts, ts)) {
        return UpgradeOutcome::NotNeeded;
    }
    let Some(exe) = paths::installed_exe() else { return UpgradeOutcome::Unavailable };
    if trust::verify_trusted_location(&exe).is_err() {
        return UpgradeOutcome::Unavailable;
    }
    let req = CtlReq::Upgrade { exe: src.to_string_lossy().into_owned() };
    match ctl_request(&format!("{SERVICE_NAME}-usr"), &req, Duration::from_secs(20), Some(&exe)) {
        Ok(r) if r.ok => UpgradeOutcome::Done,
        Ok(r) => UpgradeOutcome::Refused(r.err.unwrap_or_else(|| "refused".into())),
        Err(_) => UpgradeOutcome::Unavailable,
    }
}

/// What the person is asked to confirm before the bundled helper is installed: where it is and its SHA-256.
#[derive(Serialize, Clone, Debug)]
pub struct HelperInfo {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

pub fn helper_info(source: Option<PathBuf>) -> Option<HelperInfo> {
    let p = source.filter(|p| p.exists())?;
    let sha256 = hash::sha256_file(&p).ok()?;
    let size = std::fs::metadata(&p).ok()?.len();
    Some(HelperInfo { path: p.to_string_lossy().into_owned(), sha256, size })
}

/// Install (copy into Program Files, create the service) through a UAC prompt. `source` is the helper
/// that ships with the app, which sits in a user-writable folder: so the person confirms its path and
/// SHA-256 first (`helper_info`), the digest is checked again here, and the elevated process re-checks
/// the digest of the very bytes it installs (`--expect-sha256=`), so a swap in between is refused.
pub fn install(source: Option<PathBuf>, unattended: bool, sas_policy: bool, expect_sha256: &str) -> InstallOutcome {
    let Some(src) = source.filter(|p| p.exists()) else { return InstallOutcome::Missing };
    let now = match hash::sha256_file(&src) {
        Ok(h) => h,
        Err(_) => return InstallOutcome::Failed,
    };
    if !hash::same_digest(&now, expect_sha256) {
        return InstallOutcome::Changed;
    }
    let mut args = format!("--install-service --expect-sha256={now}");
    if unattended {
        args.push_str(" --unattended");
    }
    if sas_policy {
        args.push_str(" --enable-sas-policy");
    }
    // the pre-login host's relay process rides along when it ships next to the helper; the elevated installer only takes it if it is signed
    // with the service key (otherwise it skips it and the install is exactly what it was)
    if src.with_file_name("zakilink-net.exe").exists() {
        args.push_str(" --with-net");
    }
    match elevate::run_elevated(&src, &args, 180_000) {
        Elevated::Exited(0) => InstallOutcome::Done,
        Elevated::Declined => InstallOutcome::Declined,
        _ => InstallOutcome::Failed,
    }
}

/// Uninstall through a UAC prompt. Runs the INSTALLED copy (Program Files, admin-only: checked in-process
/// first), never the bundled one from the user-writable app folder.
pub fn uninstall() -> InstallOutcome {
    let Some(exe) = paths::installed_exe().filter(|p| p.exists()) else { return InstallOutcome::Missing };
    if trust::verify_trusted_location(&exe).is_err() {
        return InstallOutcome::Untrusted;
    }
    match elevate::run_elevated(&exe, "--uninstall-service", 180_000) {
        Elevated::Exited(0) => InstallOutcome::Done,
        Elevated::Declined => InstallOutcome::Declined,
        _ => InstallOutcome::Failed,
    }
}

/// «Allow before sign-in» ON (8-3d): hand the PC's id, key and a pre-login password to the installed, admin-only helper through ONE UAC prompt.
/// The secrets travel in a file in this user's own LocalAppData (a UAC-elevated process cannot be fed through a pipe), which exists only for
/// the length of the call and is overwritten and removed afterwards; the elevated helper reads exactly that path, keeps the secret under
/// machine-scope DPAPI in a SYSTEM + Administrators only file, and restarts the service. Never printed, never put on a command line.
pub fn prelogin_set(relay: &str, id: u32, key: &str, password: &str, name: &str) -> InstallOutcome {
    use crate::helper_shared::netproto::{start_ok, NetStart};
    use crate::helper_shared::prelogin_store::HANDOFF_FILE;
    let st = status(false);
    if !st.ok || !st.unattended || !st.bridge_ready {
        return InstallOutcome::Missing;
    }
    let start = NetStart { relay: relay.into(), id, key: key.into(), password: password.into(), name: name.chars().take(64).collect(), max_sessions: 1 };
    if !start_ok(&start) {
        return InstallOutcome::Failed;
    }
    let (Some(exe), Some(base)) = (paths::installed_exe(), paths::local_app_data()) else { return InstallOutcome::Failed };
    if trust::verify_trusted_location(&exe).is_err() {
        return InstallOutcome::Untrusted;
    }
    let dir = base.join("ZakiLink");
    let file = dir.join(HANDOFF_FILE);
    let Ok(body) = serde_json::to_vec(&start) else { return InstallOutcome::Failed };
    if std::fs::create_dir_all(&dir).is_err() || std::fs::write(&file, &body).is_err() {
        return InstallOutcome::Failed;
    }
    let args = format!("--prelogin-set \"--handoff={}\"", file.display());
    let out = match elevate::run_elevated(&exe, &args, 180_000) {
        Elevated::Exited(0) => InstallOutcome::Done,
        Elevated::Declined => InstallOutcome::Declined,
        _ => InstallOutcome::Failed,
    };
    // the secret leaves the disk whatever happened: overwrite, then remove
    let _ = std::fs::write(&file, vec![0u8; body.len()]);
    let _ = std::fs::remove_file(&file);
    out
}

/// «Allow before sign-in» OFF: the stored credentials are deleted and the net process stops (one UAC prompt, the installed copy).
pub fn prelogin_clear() -> InstallOutcome {
    let Some(exe) = paths::installed_exe().filter(|p| p.exists()) else { return InstallOutcome::Missing };
    if trust::verify_trusted_location(&exe).is_err() {
        return InstallOutcome::Untrusted;
    }
    match elevate::run_elevated(&exe, "--prelogin-clear", 180_000) {
        Elevated::Exited(0) => InstallOutcome::Done,
        Elevated::Declined => InstallOutcome::Declined,
        _ => InstallOutcome::Failed,
    }
}

impl SecureCtl {
    fn is_current(&self, gen: u64) -> bool {
        self.gen.load(Ordering::SeqCst) == gen && self.inner.lock().unwrap().armed
    }

    /// Connected to an agent right now (the only state in which Ctrl+Alt+Del can work).
    pub fn is_connected(&self) -> bool {
        let g = self.inner.lock().unwrap();
        g.armed && g.connected
    }

    /// Start (or stop) talking to the helper. Call it only after `request_arm` succeeded; it stops by
    /// itself when the connection ends (the helper then disarms itself too).
    pub fn arm(
        self: &Arc<Self>,
        on: bool,
        capture: &Arc<CaptureState>,
        held: &Arc<HeldState>,
        on_state: Option<Channel<Value>>,
        on_frame: Option<Channel<InvokeResponseBody>>,
    ) {
        let mut g = self.inner.lock().unwrap();
        if on {
            if g.armed {
                return;
            }
            let Some(wake) = WakeEvent::new().map(Arc::new) else { return };
            let rx = Arc::new(Mutex::new(OutQueue::new()));
            g.armed = true;
            g.connected = false;
            g.q = Some(rx.clone());
            g.wake = Some(wake.clone());
            let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
            drop(g);
            let (ctl, cap, held) = (self.clone(), capture.clone(), held.clone());
            let spawned = std::thread::Builder::new()
                .name("zakilink-secure".into())
                .spawn(move || manager(ctl, gen, rx, wake, cap, held, on_state, on_frame));
            if spawned.is_err() {
                let mut g = self.inner.lock().unwrap();
                g.armed = false;
                g.q = None;
                g.wake = None;
            }
        } else {
            g.armed = false;
            g.connected = false;
            g.q = None; // the manager sees the channel close, sends Disable and exits
            let wake = g.wake.take();
            drop(g);
            self.gen.fetch_add(1, Ordering::SeqCst);
            if let Some(w) = wake {
                w.signal();
            }
            capture.set_secure(false);
            // the injecting side is back to the user desktop: lift whatever the helper side held (it
            // releases its own on exit) and whatever we hold locally
            self.router.lock().unwrap().on_desktop(false);
        }
    }

    fn send(&self, o: Out) -> bool {
        let g = self.inner.lock().unwrap();
        match (&g.q, &g.wake) {
            (Some(q), Some(w)) => {
                let ok = q.lock().unwrap().push(o);
                w.signal();
                ok
            }
            _ => false,
        }
    }

    /// Capture settings follow the normal capture's (the helper clamps them to its own limits).
    pub fn set_cfg(&self, fps: u32, quality: u8, scale: f32) {
        let cfg = Cfg::clamped(fps.min(255) as u8, quality, (scale.clamp(0.0, 1.0) * 100.0).round() as u8);
        *self.cfg.lock().unwrap() = cfg;
        self.send(Out::Cfg(cfg));
    }

    pub fn release(&self) {
        self.send(Out::Release);
    }
    pub fn refresh(&self) {
        self.send(Out::Refresh);
    }

    /// The ONE gate for remote input. `secure_ok` = the viewer that drives right now holds
    /// `perms.secure` (the UI computes it from that viewer's own session, per event).
    pub fn inject(&self, ev: InputEvent, secure_ok: bool, capture: &CaptureState, held: &HeldState) {
        if matches!(ev, InputEvent::NextLayout) {
            input::apply(held, capture.geometry(), ev); // layout switching is local only
            return;
        }
        let secure_desktop = capture.secure.load(Ordering::Relaxed);
        let (release, route) = self.router.lock().unwrap().step(secure_desktop, secure_ok);
        match release {
            Some(Side::Local) => input::release_all(held),
            Some(Side::Helper) => {
                self.release();
            }
            None => {}
        }
        match route {
            Route::Local => input::apply(held, capture.geometry(), ev),
            Route::Helper => {
                self.send(Out::Input(ev));
            }
            Route::Drop => {}
        }
    }

    /// The helper reported a desktop change: lift what the side that just lost the input still holds.
    fn on_desktop(&self, secure: bool, held: &HeldState) {
        if secure {
            crate::touch::release_all(); // a finger cannot follow onto the lock screen / UAC: lift them before they become ghosts
        }
        if let Some(Side::Local) = self.router.lock().unwrap().on_desktop(secure) {
            input::release_all(held);
        }
    }

    /// Ctrl+Alt+Del. Err = it was NOT sent (not armed / not connected / rate limited); Ok means queued:
    /// the real outcome arrives later as `{sas:{ok,code}}` on the state channel.
    pub fn sas(&self) -> Result<(), &'static str> {
        if !self.is_connected() {
            return Err("unavailable");
        }
        let mut last = self.last_sas.lock().unwrap();
        if last.map(|t| t.elapsed() < SAS_MIN_GAP).unwrap_or(false) {
            return Err("rate");
        }
        *last = Some(Instant::now());
        drop(last);
        if self.send(Out::Sas) { Ok(()) } else { Err("unavailable") }
    }

    fn set_connected(&self, gen: u64, on: bool) {
        if self.gen.load(Ordering::SeqCst) == gen {
            self.inner.lock().unwrap().connected = on;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum End {
    Disarmed,
    Lost,
    Stale,
    Rejected,
}

fn wait_two(a: HANDLE, b: HANDLE, timeout: Duration) {
    let ms = timeout.as_millis().clamp(1, u32::MAX as u128 - 1) as u32;
    unsafe {
        let r = WaitForMultipleObjects(&[a, b], false, ms);
        let _ = r == WAIT_OBJECT_0;
    }
}

#[allow(clippy::too_many_arguments)]
fn manager(
    ctl: Arc<SecureCtl>,
    gen: u64,
    rx: Arc<Mutex<OutQueue>>,
    wake: Arc<WakeEvent>,
    capture: Arc<CaptureState>,
    held: Arc<HeldState>,
    on_state: Option<Channel<Value>>,
    on_frame: Option<Channel<InvokeResponseBody>>,
) {
    let report = |v: Value| {
        if let Some(ch) = &on_state {
            let _ = ch.send(v);
        }
    };

    // 1. connect (the agent needs a moment to start after arming)
    let t0 = Instant::now();
    let mut conn: Option<Conn> = None;
    let mut fail: &str = "unavailable";
    while ctl.is_current(gen) && t0.elapsed() < CONNECT_WINDOW {
        match client::connect(&pipe_name(), expected_server().as_deref()) {
            Ok(mut c) => {
                let nonce = NONCE.lock().unwrap().clone();
                let ack = c.hello_with(nonce.as_deref()).ok().and_then(|_| c.recv(Duration::from_secs(2)).ok().flatten());
                match ack {
                    Some(Incoming::Ctrl(HelperMsg::HelloAck { proto, ver, .. })) => {
                        if proto == PROTO && parse_ver(&ver) >= MIN_HELPER_VERSION {
                            conn = Some(c);
                            break;
                        }
                        fail = "update_needed";
                        break;
                    }
                    Some(Incoming::Ctrl(HelperMsg::Err { code })) if code == "client_rejected" => {
                        fail = "rejected";
                        break;
                    }
                    _ => {}
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                fail = "unavailable"; // the pipe is not served by the installed helper
                break;
            }
            Err(_) => {}
        }
        // sleep until the next attempt, but wake at once on disarm (the wake event)
        unsafe {
            let _ = windows::Win32::System::Threading::WaitForSingleObject(wake.0, CONNECT_STEP.as_millis() as u32);
        }
    }
    let Some(mut conn) = conn else {
        if ctl.is_current(gen) {
            report(json!({ "err": fail }));
            let mut g = ctl.inner.lock().unwrap();
            if ctl.gen.load(Ordering::SeqCst) == gen {
                g.armed = false;
                g.q = None;
                g.wake = None;
            }
        }
        return;
    };

    // 2. enable capture and serve
    let cfg = *ctl.cfg.lock().unwrap();
    let end = if conn.enable(cfg).is_ok() {
        ctl.set_connected(gen, true);
        report(json!({ "ready": true }));
        session(&ctl, gen, &mut conn, &rx, &wake, &capture, &held, &report, on_frame.as_ref())
    } else {
        End::Lost
    };
    ctl.set_connected(gen, false);

    // whatever happened, the helper's picture and input are no longer ours to show / drive
    if capture.secure.load(Ordering::Relaxed) {
        capture.set_secure(false);
        report(json!({ "desk": "user" }));
    }
    ctl.on_desktop(false, &held);
    match end {
        End::Disarmed => {
            let _ = conn.disable();
        }
        End::Lost | End::Stale | End::Rejected => {
            // the helper disarms itself when the connection ends: the viewer-facing state resets
            report(json!({ "err": if end == End::Stale { "stale" } else { "lost" } }));
            let mut g = ctl.inner.lock().unwrap();
            if ctl.gen.load(Ordering::SeqCst) == gen {
                g.armed = false;
                g.connected = false;
                g.q = None;
                g.wake = None;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn session(
    ctl: &Arc<SecureCtl>,
    gen: u64,
    conn: &mut Conn,
    rx: &Arc<Mutex<OutQueue>>,
    wake: &Arc<WakeEvent>,
    capture: &Arc<CaptureState>,
    held: &Arc<HeldState>,
    report: &dyn Fn(Value),
    on_frame: Option<&Channel<InvokeResponseBody>>,
) -> End {
    let beat_every = Duration::from_millis(BEAT_MS);
    let mut last_send = Instant::now();
    let mut last_rx = Instant::now();
    loop {
        if !ctl.is_current(gen) {
            return End::Disarmed;
        }
        // outgoing requests
        loop {
            let Some(o) = rx.lock().unwrap().pop() else { break };
            let r = match o {
                Out::Cfg(c) => conn.enable(c),
                Out::Input(ev) => conn.input(ev),
                Out::Refresh => conn.refresh(),
                Out::Release => conn.release(),
                Out::Sas => conn.sas(),
            };
            if r.is_err() {
                return End::Lost;
            }
            last_send = Instant::now(); // any message renews the lease
        }
        // incoming messages
        loop {
            match conn.pump() {
                Ok(Some(msg)) => {
                    last_rx = Instant::now();
                    match msg {
                        Incoming::Frame(mut f) => {
                            // only while the helper says the secure desktop is up, and only to the
                            // dedicated channel (the UI hands it to viewers granted `secure` only)
                            if capture.secure.load(Ordering::Relaxed) {
                                if let Some(ch) = on_frame {
                                    f[4] = 1; // kind byte: JPEG
                                    let _ = ch.send(InvokeResponseBody::Raw(f));
                                }
                            }
                        }
                        Incoming::Ctrl(HelperMsg::Desk { secure }) => {
                            // lift what the old side holds BEFORE the route flips
                            ctl.on_desktop(secure, held);
                            capture.set_secure(secure);
                            report(json!({ "desk": if secure { "secure" } else { "user" } }));
                        }
                        Incoming::Ctrl(HelperMsg::Sas { ok, code }) => report(json!({ "sas": { "ok": ok, "code": code } })),
                        Incoming::Ctrl(HelperMsg::Err { code }) => {
                            if code == "client_rejected" {
                                return End::Rejected;
                            }
                            report(json!({ "err": code }));
                        }
                        Incoming::Ctrl(HelperMsg::Alive) | Incoming::Ctrl(HelperMsg::HelloAck { .. }) => {}
                    }
                }
                Ok(None) => break,
                Err(_) => return End::Lost,
            }
        }
        let now = Instant::now();
        if now.duration_since(last_send) >= beat_every {
            if conn.beat().is_err() {
                return End::Lost;
            }
            last_send = now;
        }
        let secure = capture.secure.load(Ordering::Relaxed);
        if secure && now.duration_since(last_rx) >= STALE_AFTER {
            return End::Stale;
        }
        // sleep until something happens: the helper wrote, a request was queued, or a timer is due
        let mut t = beat_every.saturating_sub(now.duration_since(last_send));
        if secure {
            t = t.min(STALE_AFTER.saturating_sub(now.duration_since(last_rx)));
        }
        wait_two(conn.read_event(), wake.0, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(installed: bool, running: bool, trusted: bool, ver: &str) -> RawStatus {
        RawStatus { ver: ver.into(), installed, running, trusted, ..Default::default() }
    }

    #[test]
    fn the_prelogin_switch_needs_service_mode_the_bridge_and_the_net_process() {
        let mk = |unattended: bool, bridge: bool, net_exe: bool, ver: &str| {
            let mut r = raw(true, true, true, ver);
            r.unattended = unattended;
            r.bridge = bridge;
            r.net_exe = net_exe;
            status_from_raw(r).bridge_ready
        };
        assert!(mk(true, true, true, "0.6.0"));
        assert!(!mk(false, true, true, "0.6.0"), "not in service mode");
        assert!(!mk(true, false, true, "0.6.0"), "an older helper without the bridge");
        assert!(!mk(true, true, false, "0.6.0"), "zakilink-net.exe not installed (it needs the service signing key)");
        assert!(!mk(true, true, true, "0.3.0"), "a helper too old for this app");
    }

    #[test]
    fn a_uac_prompt_for_arming_needs_a_person_and_a_helper_that_wants_one() {
        // unattended helper: the service is asked directly, never a prompt (also not as a fallback)
        assert!(!may_prompt(true, true));
        assert!(!may_prompt(true, false));
        // consent-mode helper: only when somebody at the PC asked for it (ticked the grant / pressed the button) ...
        assert!(may_prompt(false, true));
        // ... never for a viewer that came back by itself (after an update or restart) or an automatic grant
        assert!(!may_prompt(false, false));
    }

    #[test]
    fn the_secure_grant_is_only_offered_for_an_installed_running_trusted_compatible_helper() {
        assert!(status_from_raw(raw(true, true, true, "0.5.0")).ok);
        assert!(!status_from_raw(raw(false, true, true, "0.5.0")).ok, "not installed");
        assert!(!status_from_raw(raw(true, false, true, "0.5.0")).ok, "stopped");
        assert!(!status_from_raw(raw(true, true, false, "0.5.0")).ok, "location not admin-only");
        let old = status_from_raw(raw(true, true, true, "0.3.9"));
        assert!(!old.ok && old.update_needed);
        assert!(!status_from_raw(raw(false, false, false, "")).update_needed, "nothing installed: nothing to update");
    }

    #[test]
    fn versions_parse_leniently() {
        assert_eq!(parse_ver("0.5.0"), (0, 5, 0));
        assert_eq!(parse_ver("1.2"), (1, 2, 0));
        assert_eq!(parse_ver("garbage"), (0, 0, 0));
        assert!(parse_ver("0.10.0") > parse_ver("0.9.9"));
    }

    fn mv() -> Out {
        Out::Input(InputEvent::MouseMove { x: 0.5, y: 0.5 })
    }
    fn up(c: &str) -> Out {
        Out::Input(InputEvent::KeyUp { code: c.into() })
    }
    fn down(c: &str) -> Out {
        Out::Input(InputEvent::KeyDown { code: c.into() })
    }

    #[test]
    fn the_queue_is_bounded_and_drops_mouse_moves_first() {
        let mut q = OutQueue::new();
        for _ in 0..QUEUE_SOFT_CAP {
            assert!(q.push(mv()));
        }
        assert!(!q.push(mv()), "a full queue drops the newest mouse move");
        assert_eq!(q.q.len(), QUEUE_SOFT_CAP);
        // a key up still gets in: it evicts the oldest droppable item
        assert!(q.push(up("ShiftLeft")));
        assert_eq!(q.q.len(), QUEUE_SOFT_CAP);
        assert!(matches!(q.q.back(), Some(Out::Input(InputEvent::KeyUp { .. }))));
    }

    #[test]
    fn key_and_button_ups_are_never_dropped_even_when_everything_is_critical() {
        let mut q = OutQueue::new();
        for _ in 0..QUEUE_SOFT_CAP {
            q.push(up("KeyA"));
        }
        // nothing droppable left: a new key DOWN may be refused beyond the hard cap, an UP never
        for _ in 0..(QUEUE_HARD_CAP - QUEUE_SOFT_CAP) {
            q.push(down("KeyB"));
        }
        assert_eq!(q.q.len(), QUEUE_HARD_CAP);
        assert!(!q.push(down("KeyC")), "a down beyond the hard cap is dropped");
        assert!(q.push(up("KeyC")), "an up is always queued");
        assert!(q.push(Out::Release));
        assert!(q.push(Out::Sas));
        assert!(q.q.len() <= QUEUE_HARD_CAP + 3);
        assert!(matches!(q.pop(), Some(Out::Input(InputEvent::KeyUp { .. }))));
    }

    #[test]
    fn stale_threshold_is_five_seconds() {
        assert_eq!(STALE_AFTER, Duration::from_secs(5));
        // the helper heartbeats every 2 s and the lease is 6 s: a live helper is never "stale"
        assert!(Duration::from_millis(BEAT_MS) < STALE_AFTER);
    }
}
