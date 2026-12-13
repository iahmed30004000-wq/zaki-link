//! Where the helper lives. Never derived from environment variables (`%ProgramFiles%` is just a
//! string any process can change for itself and its children): the real known-folder API is asked.

use std::path::PathBuf;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramData, FOLDERID_ProgramFiles, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG};
use windows::core::GUID;

/// Directory name under Program Files.
pub const HELPER_DIR_NAME: &str = "Zaki Link Helper";
pub const HELPER_EXE: &str = "zakilink-helper.exe";
/// Directory name under ProgramData (machine-wide state: admin-write, Users read-only).
pub const DATA_DIR_NAME: &str = "ZakiLink";

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty()).map(PathBuf::from)
    }
}

pub fn program_files() -> Option<PathBuf> {
    known_folder(&FOLDERID_ProgramFiles)
}

/// The LocalAppData of the account this process runs as (the hand-over file of 8-3c lives under it).
pub fn local_app_data() -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData)
}

pub fn program_data() -> Option<PathBuf> {
    known_folder(&FOLDERID_ProgramData)
}

/// `C:\Program Files\Zaki Link Helper`
pub fn install_dir() -> Option<PathBuf> {
    program_files().map(|p| p.join(HELPER_DIR_NAME))
}

/// `C:\Program Files\Zaki Link Helper\zakilink-helper.exe`
pub fn installed_exe() -> Option<PathBuf> {
    install_dir().map(|p| p.join(HELPER_EXE))
}

/// `C:\ProgramData\ZakiLink`: config.json (written only by the elevated installer) and status.json.
pub fn data_dir() -> Option<PathBuf> {
    program_data().map(|p| p.join(DATA_DIR_NAME))
}

/// Case-insensitive, separator-insensitive path equality (no file-system access).
pub fn same_path(a: &str, b: &str) -> bool {
    fn norm(p: &str) -> String {
        p.trim_start_matches(r"\\?\").replace('/', "\\").trim_end_matches('\\').to_lowercase()
    }
    norm(a) == norm(b)
}
