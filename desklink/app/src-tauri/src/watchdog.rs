//! A watcher for this app, so a kill, a crash or a hang does not leave the PC without its remote-access app.
//!
//! `zakilink.exe --watchdog <pid>` is the same program started in a tiny mode (no window). It runs at user level (no service,
//! no administrator rights, no pipe to the SYSTEM helper) and watches ONE process, the app that started it:
//!  * the app ended without saying it was leaving on purpose (End task in Task Manager, a crash, "restart the app" from the
//!    phone): it starts the app again (`--autostart`: minimised, no focus steal);
//!  * the app is running but its page stopped answering (it beats every 5 s through `app_alive`, 60 s without a beat after a
//!    start-up grace): the whole process tree is killed (like Task Manager's "End process tree") and the app is started again;
//!  * a normal exit (the window's Exit, an update, a restart by Tauri) writes `clean` first: the watcher then simply ends. The
//!    updater and the uninstaller close the app on purpose, so they are never "fixed": see the pause marker below.
//!
//! Update and removal: the installer kills every `zakilink.exe` (the watcher is the same image, so it goes down with the app),
//! the app writes `pause` before it hands over to the updater, and the watcher also ends by itself when the exe it guards was
//! replaced or deleted (a new version starts its own watcher). It gives up after 5 restarts in 10 minutes (a crash loop).
//! It only ever kills a process whose image is this very exe.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub const FLAG: &str = "--watchdog";
pub const BEAT_EVERY_MS: u64 = 5_000;
pub const HANG_AFTER_MS: u64 = 60_000;
pub const START_GRACE_MS: u64 = 120_000;
pub const RELAUNCH_DELAY_MS: u64 = 3_000;
pub const POLL_MS: u64 = 1_000;
pub const MAX_RESTARTS: usize = 5;
pub const RESTART_WINDOW_MS: u64 = 10 * 60_000;
pub const PAUSE_MAX_MIN: u64 = 30;

/// `--watchdog <pid>`: the pid to guard.
pub fn requested<I: IntoIterator<Item = String>>(args: I) -> Option<u32> {
    let mut it = args.into_iter().skip(1);
    while let Some(a) = it.next() {
        if a == FLAG {
            return it.next()?.parse::<u32>().ok().filter(|p| *p > 4);
        }
    }
    None
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Verdict {
    /// keep watching
    Wait,
    /// nothing more to do (normal exit, update in progress, supervision switched off)
    Stop,
    /// the app is gone: start it
    Relaunch,
    /// the app is alive but stuck: kill it (with its tree), then start it
    KillAndRelaunch,
}

#[derive(Debug, Clone, Copy)]
pub struct Inputs {
    pub alive: bool,
    /// the app wrote `clean` for THIS pid (a normal exit, or supervision switched off)
    pub clean: bool,
    /// a pause is in force (an update / uninstall is closing the app on purpose)
    pub paused: bool,
    pub now_ms: u64,
    /// when this watcher started watching this pid
    pub watching_since_ms: u64,
    /// the app's last beat for THIS pid
    pub last_beat_ms: Option<u64>,
}

pub fn judge(i: &Inputs) -> Verdict {
    if i.clean {
        return Verdict::Stop;
    }
    if !i.alive {
        return if i.paused { Verdict::Stop } else { Verdict::Relaunch };
    }
    if i.paused {
        return Verdict::Wait;
    }
    match i.last_beat_ms {
        Some(b) if i.now_ms.saturating_sub(b) > HANG_AFTER_MS => Verdict::KillAndRelaunch,
        Some(_) => Verdict::Wait,
        // never beat yet: the page may still be loading
        None if i.now_ms.saturating_sub(i.watching_since_ms) > START_GRACE_MS => Verdict::KillAndRelaunch,
        None => Verdict::Wait,
    }
}

/// How many restarts are allowed: 5 in 10 minutes, then the watcher gives up (a crash loop must not spin forever).
#[derive(Default)]
pub struct Budget {
    times: VecDeque<u64>,
}

impl Budget {
    pub fn allow(&mut self, now_ms: u64) -> bool {
        while self.times.front().is_some_and(|t| now_ms.saturating_sub(*t) > RESTART_WINDOW_MS) {
            self.times.pop_front();
        }
        if self.times.len() >= MAX_RESTARTS {
            return false;
        }
        self.times.push_back(now_ms);
        true
    }
}

/* ------------------------------------------------------------------ the little files (all in one per-user folder) */

pub fn dir() -> Option<PathBuf> {
    Some(crate::audit::app_dir()?.join("watchdog"))
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn write_file(dir: &Path, name: &str, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, dir.join(name))
}

fn read_file(dir: &Path, name: &str) -> Option<String> {
    let s = std::fs::read_to_string(dir.join(name)).ok()?;
    (s.len() < 64).then_some(s)
}

/// "<pid>:<unix ms>" -> the beat time, only when it is the beat of `pid`
pub fn parse_beat(text: &str, pid: u32) -> Option<u64> {
    let (p, t) = text.trim().split_once(':')?;
    (p.parse::<u32>().ok()? == pid).then(|| t.parse::<u64>().ok()).flatten()
}

/// The pause file holds the unix ms until which the app is expected to be closed on purpose.
pub fn pause_active(text: &str, now_ms: u64) -> bool {
    text.trim().parse::<u64>().map(|until| until > now_ms).unwrap_or(false)
}

pub fn beat(pid: u32) {
    if let Some(d) = dir() {
        let _ = write_file(&d, "beat", &format!("{pid}:{}", now_ms()));
    }
}

pub fn pause_for(minutes: u64) {
    if minutes == 0 {
        if let Some(d) = dir() {
            let _ = std::fs::remove_file(d.join("pause"));
        }
        return;
    }
    if let Some(d) = dir() {
        let until = now_ms() + minutes.clamp(1, PAUSE_MAX_MIN) * 60_000;
        let _ = write_file(&d, "pause", &until.to_string());
    }
}

/// A normal exit of THIS process (or: supervision of it is switched off).
pub fn mark_clean(pid: u32) {
    if let Some(d) = dir() {
        let _ = write_file(&d, "clean", &pid.to_string());
    }
}

/// Supervision of this process is wanted again.
pub fn clear_clean() {
    if let Some(d) = dir() {
        let _ = std::fs::remove_file(d.join("clean"));
    }
}

fn read_inputs_files(pid: u32) -> (bool, bool, Option<u64>) {
    let Some(d) = dir() else { return (false, false, None) };
    let clean = read_file(&d, "clean").and_then(|s| s.trim().parse::<u32>().ok()) == Some(pid);
    let paused = read_file(&d, "pause").map(|s| pause_active(&s, now_ms())).unwrap_or(false);
    let beat = read_file(&d, "beat").and_then(|s| parse_beat(&s, pid));
    (clean, paused, beat)
}

/* ------------------------------------------------------------------ Windows */

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_TIMEOUT};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Threading::{
        CreateMutexW, OpenMutexW, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, SYNCHRONIZATION_SYNCHRONIZE,
    };

    /// One watcher per guarded process: the name carries the pid, so "a watcher exists" can never be mistaken for "a watcher guards
    /// THIS app" (two copies of the app can run side by side: one started with the user's sign-in, one opened by hand).
    fn mutex_name(pid: u32) -> String {
        format!("Local\\ZakiLinkWatchdog-{pid}")
    }
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct Guard(HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// Is a watcher already guarding `pid`?
    pub fn guarding(pid: u32) -> bool {
        unsafe {
            let n = wide(&mutex_name(pid));
            match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(n.as_ptr())) {
                Ok(h) => {
                    let _ = CloseHandle(h);
                    true
                }
                Err(_) => false,
            }
        }
    }

    fn image_of(h: HANDLE) -> Option<String> {
        unsafe {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    /// Opens `pid` only when it is a process of THIS exe (a wrong pid on the command line can never make us touch anything else).
    fn open_own(pid: u32, exe: &str) -> Option<Guard> {
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let g = Guard(h);
            let img = image_of(h)?;
            (img.eq_ignore_ascii_case(exe)).then_some(g)
        }
    }

    fn alive(g: &Guard) -> bool {
        unsafe { WaitForSingleObject(g.0, 0) == WAIT_TIMEOUT }
    }

    /// pid and every process below it (the page's own processes), deepest first
    fn tree(pid: u32) -> Vec<u32> {
        let mut all: Vec<(u32, u32)> = vec![];
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![pid] };
            let _g = Guard(snap);
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    all.push((e.th32ProcessID, e.th32ParentProcessID));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
        }
        let mut out = vec![pid];
        let mut i = 0;
        while i < out.len() {
            let p = out[i];
            for (c, par) in &all {
                if *par == p && *c != p && !out.contains(c) {
                    out.push(*c);
                }
            }
            i += 1;
        }
        out.reverse();
        out
    }

    fn kill_tree(pid: u32) {
        for p in tree(pid) {
            unsafe {
                if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, p) {
                    let _ = TerminateProcess(h, 1);
                    let _ = CloseHandle(h);
                }
            }
        }
    }

    fn mtime(p: &Path) -> Option<std::time::SystemTime> {
        std::fs::metadata(p).ok()?.modified().ok()
    }

    /// Starts the watcher for `pid` unless one already guards it. It is started through `cmd /c start`, so its parent is a
    /// short-lived cmd and "End process tree" on the app does not take the watcher with it.
    pub fn ensure(pid: u32) -> Result<bool, String> {
        if guarding(pid) {
            return Ok(false);
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe.to_string_lossy().into_owned();
        if exe.contains('"') {
            return Err("bad path".into());
        }
        let root = std::env::var_os("SystemRoot").ok_or("no SystemRoot")?;
        let cmd = Path::new(&root).join("System32").join("cmd.exe");
        std::process::Command::new(cmd)
            .raw_arg(format!("/C start \"\" /B \"{exe}\" {FLAG} {pid}"))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn run(pid: u32) -> i32 {
        let Ok(exe_path) = std::env::current_exe() else { return 1 };
        let exe = exe_path.to_string_lossy().into_owned();
        // one watcher per guarded process (it moves on to the new process each time it starts the app again)
        let claim = |pid: u32| -> Option<Guard> {
            unsafe {
                let n = wide(&mutex_name(pid));
                let h = CreateMutexW(None, true, PCWSTR(n.as_ptr())).ok()?;
                let g = Guard(h);
                (GetLastError() != ERROR_ALREADY_EXISTS).then_some(g)
            }
        };
        let Some(mut _mutex) = claim(pid) else { return 0 };
        let stamp = mtime(&exe_path);
        let mut pid = pid;
        let mut since = now_ms();
        let mut budget = Budget::default();
        loop {
            let now = now_ms();
            let proc = open_own(pid, &exe);
            let is_alive = proc.as_ref().map(alive).unwrap_or(false);
            let (clean, paused, last_beat) = read_inputs_files(pid);
            // the exe was replaced (an update) or removed: a new version starts its own watcher
            if !exe_path.exists() || mtime(&exe_path) != stamp {
                return 0;
            }
            let v = judge(&Inputs { alive: is_alive, clean, paused, now_ms: now, watching_since_ms: since, last_beat_ms: last_beat });
            match v {
                Verdict::Wait => std::thread::sleep(Duration::from_millis(POLL_MS)),
                Verdict::Stop => return 0,
                Verdict::Relaunch | Verdict::KillAndRelaunch => {
                    crate::audit::log(&format!("watchdog: {} pid {pid}", if v == Verdict::KillAndRelaunch { "page stopped answering, killing the app" } else { "app ended without a normal exit" }));
                    if v == Verdict::KillAndRelaunch {
                        kill_tree(pid);
                        for _ in 0..50 {
                            if !open_own(pid, &exe).map(|g| alive(&g)).unwrap_or(false) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                    drop(proc);
                    std::thread::sleep(Duration::from_millis(RELAUNCH_DELAY_MS));
                    // a pause or a clean exit may have appeared during the pause: honour it
                    let (clean2, paused2, _) = read_inputs_files(pid);
                    if clean2 || paused2 {
                        return 0;
                    }
                    if !budget.allow(now_ms()) {
                        crate::audit::log("watchdog: 5 restarts in 10 minutes, giving up");
                        return 2;
                    }
                    match std::process::Command::new(&exe).arg(crate::autostart::FLAG).creation_flags(DETACHED_PROCESS).spawn() {
                        Ok(child) => {
                            pid = child.id();
                            since = now_ms();
                            match claim(pid) {
                                Some(g) => _mutex = g,   // the new app is guarded by this watcher from now on (the old claim is released)
                                None => return 0,        // another watcher already took it
                            }
                            crate::audit::log(&format!("watchdog: app started again, pid {pid}"));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(5_000)),
                    }
                }
            }
        }
    }
}

/// Is a watcher running that guards THIS process?
#[cfg(windows)]
pub fn guarding_me() -> bool {
    win::guarding(std::process::id())
}

#[cfg(not(windows))]
pub fn guarding_me() -> bool {
    false
}

/// Starts the watcher for this process when none guards it. `Ok(true)` = started now, `Ok(false)` = already there.
#[cfg(windows)]
pub fn ensure() -> Result<bool, String> {
    clear_clean();
    win::ensure(std::process::id())
}

#[cfg(not(windows))]
pub fn ensure() -> Result<bool, String> {
    Err("Windows only".into())
}

/// Entry point of `--watchdog <pid>`; the exit code of the process.
pub fn run_main(pid: u32) -> i32 {
    #[cfg(windows)]
    {
        win::run(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Inputs {
        Inputs { alive: true, clean: false, paused: false, now_ms: 1_000_000, watching_since_ms: 900_000, last_beat_ms: Some(999_000) }
    }

    #[test]
    fn a_healthy_app_is_left_alone() {
        assert_eq!(judge(&base()), Verdict::Wait);
    }

    #[test]
    fn killed_or_crashed_app_is_started_again() {
        assert_eq!(judge(&Inputs { alive: false, ..base() }), Verdict::Relaunch);
    }

    #[test]
    fn a_normal_exit_ends_the_watch() {
        assert_eq!(judge(&Inputs { alive: false, clean: true, ..base() }), Verdict::Stop);
        assert_eq!(judge(&Inputs { alive: true, clean: true, ..base() }), Verdict::Stop, "supervision switched off while it runs");
    }

    #[test]
    fn an_update_or_removal_closing_the_app_is_not_fought() {
        assert_eq!(judge(&Inputs { alive: false, paused: true, ..base() }), Verdict::Stop);
        assert_eq!(judge(&Inputs { alive: true, paused: true, last_beat_ms: Some(1), ..base() }), Verdict::Wait, "no kill during an update");
    }

    #[test]
    fn a_hung_page_is_killed_and_restarted() {
        assert_eq!(judge(&Inputs { last_beat_ms: Some(1_000_000 - HANG_AFTER_MS - 1), ..base() }), Verdict::KillAndRelaunch);
        assert_eq!(judge(&Inputs { last_beat_ms: Some(1_000_000 - HANG_AFTER_MS), ..base() }), Verdict::Wait, "exactly at the limit is still fine");
    }

    #[test]
    fn start_up_gets_a_grace_before_the_first_beat() {
        let i = Inputs { last_beat_ms: None, watching_since_ms: 1_000_000 - START_GRACE_MS, ..base() };
        assert_eq!(judge(&i), Verdict::Wait);
        assert_eq!(judge(&Inputs { watching_since_ms: 1_000_000 - START_GRACE_MS - 1, ..i }), Verdict::KillAndRelaunch);
    }

    #[test]
    fn a_crash_loop_is_given_up_on() {
        let mut b = Budget::default();
        for i in 0..MAX_RESTARTS as u64 {
            assert!(b.allow(i * 1000));
        }
        assert!(!b.allow(10_000), "the 6th restart within 10 minutes is refused");
        assert!(b.allow(RESTART_WINDOW_MS + 10_000), "the old ones are forgotten after the window");
    }

    #[test]
    fn command_line_and_markers_are_parsed_strictly() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(requested(a(&["x.exe", "--watchdog", "1234"])), Some(1234));
        assert_eq!(requested(a(&["x.exe", "--autostart", "--watchdog", "99"])), Some(99));
        assert_eq!(requested(a(&["x.exe", "--watchdog"])), None);
        assert_eq!(requested(a(&["x.exe", "--watchdog", "abc"])), None);
        assert_eq!(requested(a(&["x.exe", "--watchdog", "0"])), None, "system pids are never accepted");
        assert_eq!(requested(a(&["x.exe"])), None);
        assert_eq!(parse_beat("42:1000", 42), Some(1000));
        assert_eq!(parse_beat("42:1000", 43), None, "a beat of another run does not count");
        assert_eq!(parse_beat("junk", 42), None);
        assert!(pause_active("2000", 1000));
        assert!(!pause_active("2000", 2000));
        assert!(!pause_active("junk", 1));
    }
}
