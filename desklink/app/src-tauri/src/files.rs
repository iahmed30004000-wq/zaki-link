//! Receiving files into `Downloads\DeskLink`. The webview never gets to choose
//! a path: it can only open a transfer by name (which is sanitised here) and
//! then append chunks to that transfer id.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

struct Transfer {
    file: File,
    path: PathBuf,
    expected: u64,
    written: u64,
}

#[derive(Default)]
pub struct Transfers {
    open: Mutex<HashMap<u32, Transfer>>,
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1",
    "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub(crate) fn sanitize(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = base
        .chars()
        .map(|c| {
            // control characters and the ones that turn a name around (U+202E «photo<RLO>gpj.exe») are not part of a name
            let flips = matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            if c.is_control() || flips || "<>:\"|?*".contains(c) { '_' } else { c }
        })
        .collect();
    s = s.trim_matches(|c| c == '.' || c == ' ').to_string();
    if s.chars().count() > 120 {
        let ext = Path::new(&s).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let stem: String = s.chars().take(100).collect();
        s = if ext.is_empty() { stem } else { format!("{stem}.{ext}") };
    }
    let stem_upper = s.split('.').next().unwrap_or("").to_uppercase();
    if s.is_empty() || RESERVED.contains(&stem_upper.as_str()) {
        s = format!("_{s}");
    }
    s
}

pub(crate) fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let path = Path::new(name);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 1..10_000 {
        let c = dir.join(format!("{stem} ({n}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    dir.join(format!("{stem}-{}{ext}", std::process::id()))
}

impl Transfers {
    pub fn open(&self, base: &Path, id: u32, name: &str, expected: u64) -> Result<String, String> {
        let dir = base.join("ZakiLink");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = unique_path(&dir, &sanitize(name));
        let file = File::create(&path).map_err(|e| e.to_string())?;
        let shown = path.to_string_lossy().into_owned();
        self.open.lock().unwrap().insert(id, Transfer { file, path, expected, written: 0 });
        Ok(shown)
    }

    pub fn write(&self, id: u32, data: &[u8]) -> Result<(), String> {
        let mut map = self.open.lock().unwrap();
        let t = map.get_mut(&id).ok_or("unknown transfer")?;
        if t.written + data.len() as u64 > t.expected {
            let path = t.path.clone();
            map.remove(&id);
            let _ = fs::remove_file(path);
            return Err("file larger than announced".into());
        }
        t.file.write_all(data).map_err(|e| e.to_string())?;
        t.written += data.len() as u64;
        Ok(())
    }

    /// Finish a transfer. `complete=false` deletes the partial file.
    pub fn close(&self, id: u32, complete: bool) -> Option<String> {
        let t = self.open.lock().unwrap().remove(&id)?;
        let path = t.path.clone();
        drop(t.file);
        if !complete {
            let _ = fs::remove_file(&path);
            return None;
        }
        Some(path.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize("..\\..\\windows\\evil.exe"), "evil.exe");
        assert_eq!(sanitize("a/b/c.txt"), "c.txt");
        assert_eq!(sanitize("CON"), "_CON");
        assert_eq!(sanitize("we:ird?.txt"), "we_ird_.txt");
        assert_eq!(sanitize(""), "_");
        assert_eq!(sanitize("..."), "_");
        assert_eq!(sanitize("a. "), "a");
        assert_eq!(sanitize("photo\u{202e}gpj.exe"), "photo_gpj.exe");
        assert_eq!(sanitize("con.txt"), "_con.txt");
    }
}
