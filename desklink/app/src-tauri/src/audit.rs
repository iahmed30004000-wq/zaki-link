//! Small per-user files that must survive a restart of the app or of the PC (the page's own memory does not):
//!  * `audit.log`: one line per remote restart / return / kill / restart of the app. Capped (it is cut to its newest half
//!    when it passes 256 KB), plain text, no secrets (never a token, never a password).
//!  * `return.json`: the viewers allowed to come back after a restart (the page keeps the tokens in it protected with DPAPI).
//!    Written and flushed to disk before anything restarts, which the page's own storage cannot promise.
//!  * `devices.json`: the device book (every device this PC connected to, the person's own names, and the passwords they chose to keep,
//!    which the page protects with DPAPI before they get here: this file never holds a plain password). The page also keeps a copy in its
//!    own storage; this one is written and flushed at every change, so a killed app or a wiped page profile loses nothing.
//!  * `trust.json`: the devices the owner chose to trust («ثق بهالجهاز», off by default), protected the same way. A file of its own:
//!    revoking trust never touches the return tokens, and the other way round.

use std::io::Write;
use std::path::{Path, PathBuf};

const LOG_MAX: u64 = 256 * 1024;
const RETURN_MAX: usize = 16 * 1024;
const TRUST_MAX: usize = 16 * 1024;
const DEVICES_MAX: usize = 256 * 1024;

pub fn app_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("TEMP"))?;
    Some(PathBuf::from(base).join("ZakiLink"))
}

fn clean_line(line: &str) -> String {
    line.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect()
}

pub fn append_in(dir: &Path, unix_s: u64, line: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("audit.log");
    if std::fs::metadata(&path).map(|m| m.len() > LOG_MAX).unwrap_or(false) {
        if let Ok(old) = std::fs::read(&path) {
            let keep = &old[old.len() / 2..];
            let start = keep.iter().position(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
            std::fs::write(&path, &keep[start..])?;
        }
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{unix_s} {}", clean_line(line))
}

pub fn log(line: &str) {
    if let Some(d) = app_dir() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = append_in(&d, now, line);
    }
}

/// Atomic and flushed: a hard kill right after this returns still finds the whole file.
pub fn save_return_in(dir: &Path, text: &str) -> Result<(), String> {
    if text.len() > RETURN_MAX {
        return Err("too big".into());
    }
    serde_json::from_str::<serde_json::Value>(text).map_err(|_| "not json".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("return.json.tmp");
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&tmp, dir.join("return.json")).map_err(|e| e.to_string())
}

pub fn load_return_in(dir: &Path) -> Option<String> {
    let s = std::fs::read_to_string(dir.join("return.json")).ok()?;
    (s.len() <= RETURN_MAX).then_some(s)
}

/// Same guarantees as `save_return_in`, for the trusted devices.
pub fn save_trust_in(dir: &Path, text: &str) -> Result<(), String> {
    if text.len() > TRUST_MAX {
        return Err("too big".into());
    }
    serde_json::from_str::<serde_json::Value>(text).map_err(|_| "not json".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("trust.json.tmp");
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&tmp, dir.join("trust.json")).map_err(|e| e.to_string())
}

pub fn load_trust_in(dir: &Path) -> Option<String> {
    let s = std::fs::read_to_string(dir.join("trust.json")).ok()?;
    (s.len() <= TRUST_MAX).then_some(s)
}

/// Same guarantees as `save_return_in`, for the device book.
pub fn save_devices_in(dir: &Path, text: &str) -> Result<(), String> {
    if text.len() > DEVICES_MAX {
        return Err("too big".into());
    }
    serde_json::from_str::<serde_json::Value>(text).map_err(|_| "not json".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("devices.json.tmp");
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&tmp, dir.join("devices.json")).map_err(|e| e.to_string())
}

pub fn load_devices_in(dir: &Path) -> Option<String> {
    let s = std::fs::read_to_string(dir.join("devices.json")).ok()?;
    (s.len() <= DEVICES_MAX).then_some(s)
}

pub fn save_devices(text: &str) -> Result<(), String> {
    save_devices_in(&app_dir().ok_or("no folder")?, text)
}

pub fn load_devices() -> Option<String> {
    load_devices_in(&app_dir()?)
}

pub fn save_trust(text: &str) -> Result<(), String> {
    save_trust_in(&app_dir().ok_or("no folder")?, text)
}

pub fn load_trust() -> Option<String> {
    load_trust_in(&app_dir()?)
}

pub fn save_return(text: &str) -> Result<(), String> {
    save_return_in(&app_dir().ok_or("no folder")?, text)
}

pub fn load_return() -> Option<String> {
    load_return_in(&app_dir()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zl-audit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn log_lines_are_single_line_and_capped() {
        let d = tmp("log");
        append_in(&d, 5, "restart pc\nforce=true\u{0}x").unwrap();
        let s = std::fs::read_to_string(d.join("audit.log")).unwrap();
        assert_eq!(s.lines().count(), 1, "a control character can never fake a second entry");
        assert!(s.starts_with("5 restart pc"));
        append_in(&d, 6, &"x".repeat(1000)).unwrap();
        assert!(std::fs::read_to_string(d.join("audit.log")).unwrap().lines().all(|l| l.len() < 320));
    }

    #[test]
    fn the_log_is_cut_to_its_newest_half_when_it_grows() {
        let d = tmp("cut");
        std::fs::create_dir_all(&d).unwrap();
        let big: String = (0..6000).map(|i| format!("{i} {}\n", "y".repeat(60))).collect();
        std::fs::write(d.join("audit.log"), &big).unwrap();
        assert!(big.len() as u64 > LOG_MAX);
        append_in(&d, 9, "new").unwrap();
        let s = std::fs::read_to_string(d.join("audit.log")).unwrap();
        assert!(s.len() < big.len());
        assert!(s.ends_with("9 new\n"));
        assert!(!s.starts_with("0 "), "the oldest lines are the ones dropped");
        assert!(s.lines().next().unwrap().starts_with(char::is_numeric), "no half line at the start");
    }

    #[test]
    fn return_file_round_trips_and_refuses_junk() {
        let d = tmp("ret");
        assert_eq!(load_return_in(&d), None);
        save_return_in(&d, r#"{"recs":[{"viewer":1}]}"#).unwrap();
        assert_eq!(load_return_in(&d).unwrap(), r#"{"recs":[{"viewer":1}]}"#);
        assert!(save_return_in(&d, "not json").is_err());
        assert!(save_return_in(&d, &format!("\"{}\"", "a".repeat(RETURN_MAX))).is_err(), "size cap");
        assert_eq!(load_return_in(&d).unwrap(), r#"{"recs":[{"viewer":1}]}"#, "a refused save leaves the old file");
    }

    #[test]
    fn trust_file_round_trips_refuses_junk_and_is_not_the_return_file() {
        let d = tmp("trust");
        assert_eq!(load_trust_in(&d), None);
        save_trust_in(&d, r#"{"v":1,"d":"x"}"#).unwrap();
        assert_eq!(load_trust_in(&d).unwrap(), r#"{"v":1,"d":"x"}"#);
        assert_eq!(load_return_in(&d), None, "a separate file: revoking trust never touches the return tokens and the other way round");
        assert!(save_trust_in(&d, "not json").is_err());
        assert!(save_trust_in(&d, &format!("\"{}\"", "a".repeat(TRUST_MAX))).is_err(), "size cap");
        assert_eq!(load_trust_in(&d).unwrap(), r#"{"v":1,"d":"x"}"#, "a refused save leaves the old file");
        save_trust_in(&d, r#"{"v":1,"d":""}"#).unwrap();
        assert_eq!(load_trust_in(&d).unwrap(), r#"{"v":1,"d":""}"#, "revoking everything is a save of an empty list");
    }

    #[test]
    fn the_device_book_is_written_whole_and_read_back() {
        let d = tmp("devices");
        assert_eq!(load_devices_in(&d), None, "nothing yet");
        let text = r#"{"v":1,"at":5,"list":[{"id":111111111,"name":"Office","at":5}]}"#;
        save_devices_in(&d, text).unwrap();
        assert_eq!(load_devices_in(&d).as_deref(), Some(text));
        assert!(!d.join("devices.json.tmp").exists(), "no half-written file is left behind");
        let newer = r#"{"v":1,"at":9,"list":[]}"#;
        save_devices_in(&d, newer).unwrap();
        assert_eq!(load_devices_in(&d).as_deref(), Some(newer), "a clear-all replaces the old book");
    }

    #[test]
    fn the_device_book_refuses_what_is_not_json_or_too_big_and_keeps_the_old_file() {
        let d = tmp("devices-bad");
        let good = r#"{"v":1,"at":5,"list":[]}"#;
        save_devices_in(&d, good).unwrap();
        assert!(save_devices_in(&d, "not json").is_err());
        assert!(save_devices_in(&d, &format!("\"{}\"", "a".repeat(DEVICES_MAX))).is_err(), "size cap");
        assert_eq!(load_devices_in(&d).as_deref(), Some(good), "a refused write never damages the book");
    }

    /// The file holds what the page gives it (protected blobs), and with the real Windows protection the password is nowhere in it as text.
    #[cfg(windows)]
    #[test]
    fn a_real_protected_password_is_not_in_the_device_file_as_text() {
        let secret = "hunter2-Correct-Horse";
        let blob = crate::secret::protect(secret).expect("DPAPI is available on Windows");
        assert!(!blob.contains(secret), "the blob is not the text");
        let d = tmp("devices-dpapi");
        let text = format!(r#"{{"v":1,"at":5,"list":[{{"id":111111111,"name":"Office","at":5,"pwe":"{blob}"}}]}}"#);
        save_devices_in(&d, &text).unwrap();
        let raw = std::fs::read(d.join("devices.json")).unwrap();
        let hay = String::from_utf8_lossy(&raw);
        assert!(!hay.contains(secret), "the password is not in the file as text");
        let utf16: Vec<u8> = secret.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert!(!raw.windows(utf16.len()).any(|w| w == utf16.as_slice()), "...nor as UTF-16");
        // and it comes back to the person who saved it
        let back = load_devices_in(&d).unwrap();
        assert!(back.contains(&blob));
        assert_eq!(crate::secret::unprotect(&blob).as_deref(), Some(secret));
    }
}
