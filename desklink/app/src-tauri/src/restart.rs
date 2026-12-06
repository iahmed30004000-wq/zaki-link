//! Restarting this PC on the owner's order (a viewer with control asked for it and the owner left that option on).
//!
//! The work is done by Windows' own `shutdown.exe` from System32 (never found through PATH): it enables the shutdown privilege
//! itself and shows the usual Windows restart screen. Without `force` programs are asked to close and may refuse (unsaved work);
//! with `force` they are closed even if they are hung. There is no countdown and nothing to cancel on this PC.

/// The command line of `shutdown.exe` (pure, so it is unit tested on every platform).
pub fn shutdown_args(force: bool) -> Vec<String> {
    let mut a = vec!["/r".to_string(), "/t".to_string(), "0".to_string()];
    if force {
        a.push("/f".to_string());
    }
    a.push("/c".to_string());
    a.push("Zaki Link: remote restart".to_string());
    a
}

#[cfg(windows)]
pub fn system_restart(force: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").ok_or("no SystemRoot")?;
    let exe = std::path::Path::new(&root).join("System32").join("shutdown.exe");
    if !exe.exists() {
        return Err("shutdown.exe not found".into());
    }
    let out = std::process::Command::new(exe)
        .args(shutdown_args(force))
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("shutdown.exe exit {}", out.status.code().unwrap_or(-1)))
    }
}

#[cfg(not(windows))]
pub fn system_restart(_force: bool) -> Result<(), String> {
    Err("Windows only".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_now_without_force() {
        assert_eq!(shutdown_args(false)[..3], ["/r", "/t", "0"]);
        assert!(!shutdown_args(false).iter().any(|a| a == "/f"));
    }

    #[test]
    fn force_closes_hung_programs_too() {
        let a = shutdown_args(true);
        assert!(a.iter().any(|x| x == "/f"));
        assert_eq!(a[..3], ["/r", "/t", "0"], "never a countdown");
    }
}
