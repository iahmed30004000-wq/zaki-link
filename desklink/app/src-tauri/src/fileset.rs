//! Files copied in Explorer (CF_HDROP) travelling to the other PC as ONE ordinary file transfer.
//!
//! Sender: `snapshot` reads the copied paths from the clipboard itself, walks folders and keeps the
//! absolute paths in a registry keyed by the transfer id. The manifest (relative path, size, dir flag)
//! goes to the receiver inside the offer; the bytes of all files are then streamed back-to-back with
//! `read`, in 64 KB chunks, through the normal chunk / ack / cancel code of the UI.
//!
//! Receiver: `open` validates the whole manifest and creates `Downloads\ZakiLink\Clipboard[ (n)]`,
//! `write` splits the incoming byte stream across the files, and `finish` puts a CF_HDROP of the
//! container's top-level entries on the clipboard so an Explorer paste just works.
//!
//! The webview never supplies a path in either direction: the sender's paths come from the clipboard
//! (read here), the receiver's paths are chosen here after sanitising every component.

use crate::clipboard;
use crate::files::{sanitize, unique_path};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_ENTRIES: usize = 2000;
pub const MAX_DEPTH: usize = 16;
pub const MAX_TOTAL: u64 = 4 * 1024 * 1024 * 1024;
/// Longest relative path (characters) the sender will announce.
pub const MAX_REL: usize = 150;
/// Longest absolute path (characters) the receiver will create (MAX_PATH is 260).
pub const MAX_ABS: usize = 240;
const MAX_SRC_PATH: usize = 400;
const WALK_BUDGET: Duration = Duration::from_secs(3);
/// Registered sets are RAM-light (paths only), but bounded so a stuck UI can't grow them.
const MAX_OUT: usize = 4;
const MAX_IN: usize = 2;
/// The receiver refuses a transfer unless the disk keeps this much free beyond the transfer itself.
pub const MIN_FREE_MARGIN: u64 = 500 * 1024 * 1024;
/// `Clipboard*` folders we created are swept at startup once they are older than this.
pub const STALE_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Item {
    /// Relative path, `/`-separated.
    pub p: String,
    /// Size in bytes (0 for directories).
    pub s: u64,
    /// Directory?
    #[serde(default)]
    pub d: bool,
}

#[derive(Serialize, Debug)]
pub struct Snapshot {
    pub items: Vec<Item>,
    pub total: u64,
    /// Number of top-level entries.
    pub top: usize,
    pub files: usize,
    /// Entries left out (symlinks/junctions, cloud-only placeholders, unreadable, too long).
    pub skipped: usize,
}

#[derive(Serialize, Debug)]
pub struct Finished {
    pub path: String,
    /// Clipboard sequence number after our write (None when the clipboard was not touched).
    pub seq: Option<u32>,
}

pub struct Limits {
    pub entries: usize,
    pub depth: usize,
    pub total: u64,
    pub budget: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { entries: MAX_ENTRIES, depth: MAX_DEPTH, total: MAX_TOTAL, budget: WALK_BUDGET }
    }
}

struct OutSet {
    files: Vec<(PathBuf, u64)>,
    idx: usize,
    off: u64,
    cur: Option<File>,
}

struct InSet {
    zl: PathBuf,
    container: PathBuf,
    files: Vec<(PathBuf, u64)>,
    top: Vec<PathBuf>,
    idx: usize,
    off: u64,
    cur: Option<File>,
    total: u64,
    written: u64,
}

#[derive(Default)]
pub struct FileSets {
    /// Each set has its own lock, so a slow disk read never blocks the registry (or another set).
    /// id -> (birth order, set)
    out: Mutex<HashMap<u32, (u64, Arc<Mutex<OutSet>>)>>,
    /// A snapshot is walking the disk (possibly stuck on a dead network share): only one at a time.
    walking: AtomicBool,
    inc: Mutex<HashMap<u32, InSet>>,
    born: AtomicU64,
}

/* ------------------------------------------------------------------ shared path rules */

/// A path component we are willing to announce / accept (before `sanitize`).
fn valid_comp(c: &str) -> bool {
    !c.is_empty() && c != "." && c != ".." && !c.contains(':') && !c.contains(['/', '\\']) && !c.chars().any(|ch| ch.is_control())
}

fn split_comps(p: &str) -> Result<Vec<String>, String> {
    if p.is_empty() || p.chars().count() > MAX_SRC_PATH {
        return Err("bad".into());
    }
    let comps: Vec<String> = p.split(['/', '\\']).map(|s| s.to_string()).collect();
    if comps.len() > MAX_DEPTH {
        return Err("deep".into());
    }
    if !comps.iter().all(|c| valid_comp(c)) {
        return Err("bad".into());
    }
    Ok(comps)
}

fn pick_name(base: &str, is_dir: bool, used: &HashSet<String>) -> String {
    if !used.contains(&base.to_lowercase()) {
        return base.to_string();
    }
    let (stem, ext) = if is_dir {
        (base.to_string(), String::new())
    } else {
        let p = Path::new(base);
        (
            p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| base.to_string()),
            p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default(),
        )
    };
    for n in 2.. {
        let cand = format!("{stem} ({n}){ext}");
        if !used.contains(&cand.to_lowercase()) {
            return cand;
        }
    }
    unreachable!()
}

pub struct PlanEntry {
    /// Resolved (sanitised, collision-free) path components below the container.
    pub rel: Vec<String>,
    pub size: u64,
    pub dir: bool,
}

pub struct Plan {
    pub entries: Vec<PlanEntry>,
    pub total: u64,
    /// Resolved names of the top-level entries (what goes on the clipboard).
    pub top: Vec<String>,
}

/// Validates a manifest and decides the final name of every entry. Pure: no file system access.
/// `container_len` = characters of the container's absolute path, for the MAX_ABS check.
/// Error strings: "bad" (malformed / hostile), "deep", "many", "big", "long".
pub fn resolve(items: &[Item], container_len: usize) -> Result<Plan, String> {
    if items.is_empty() {
        return Err("bad".into());
    }
    if items.len() > MAX_ENTRIES {
        return Err("many".into());
    }
    let mut total = 0u64;
    let mut declared: HashSet<String> = HashSet::new();
    // exact source prefix -> (resolved name, is a directory)
    let mut map: HashMap<String, (String, bool)> = HashMap::new();
    // lower-cased resolved parent -> lower-cased names already used inside it
    let mut used: HashMap<String, HashSet<String>> = HashMap::new();
    let mut top = Vec::new();
    let mut entries = Vec::with_capacity(items.len());
    for it in items {
        let comps = split_comps(&it.p)?;
        if it.d && it.s != 0 {
            return Err("bad".into());
        }
        if it.s > MAX_TOTAL {
            return Err("big".into());
        }
        total = total.checked_add(it.s).ok_or("big")?;
        if total > MAX_TOTAL {
            return Err("big".into());
        }
        if !declared.insert(comps.join("/")) {
            return Err("bad".into()); // the same source path twice
        }
        let mut resolved: Vec<String> = Vec::with_capacity(comps.len());
        let mut key = String::new();
        for (i, c) in comps.iter().enumerate() {
            if i > 0 {
                key.push('/');
            }
            key.push_str(c);
            let is_dir = i + 1 < comps.len() || it.d;
            if let Some((name, was_dir)) = map.get(&key) {
                if *was_dir != is_dir {
                    return Err("bad".into()); // a file and a folder with the same path
                }
                resolved.push(name.clone());
                continue;
            }
            let parent_key = resolved.join("/").to_lowercase();
            let set = used.entry(parent_key).or_default();
            let name = pick_name(&sanitize(c), is_dir, set);
            set.insert(name.to_lowercase());
            map.insert(key.clone(), (name.clone(), is_dir));
            if i == 0 {
                top.push(name.clone());
            }
            resolved.push(name);
        }
        let abs = container_len + resolved.iter().map(|c| 1 + c.chars().count()).sum::<usize>();
        if abs > MAX_ABS {
            return Err("long".into());
        }
        entries.push(PlanEntry { rel: resolved, size: it.s, dir: it.d });
    }
    Ok(Plan { entries, total, top })
}

/// Is `name` one of the folder names we create for received sets (`Clipboard`, `Clipboard (2)`)?
fn is_our_container_name(name: &str) -> bool {
    match name.strip_prefix("Clipboard") {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix(" (")
            .and_then(|r| r.strip_suffix(')'))
            .map(|n| !n.is_empty() && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(false),
        None => false,
    }
}

/// Startup cleanup: deletes `Clipboard*` folders directly inside `Downloads\ZakiLink` that we created
/// (exact naming) and nobody touched for `max_age`. Never follows links. Returns how many were removed.
pub fn sweep_old(zl: &Path, max_age: Duration) -> usize {
    let Ok(rd) = fs::read_dir(zl) else { return 0 };
    let mut removed = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !is_our_container_name(&name) {
            continue;
        }
        let path = e.path();
        let Ok(md) = fs::symlink_metadata(&path) else { continue };
        const REPARSE_POINT: u32 = 0x400;
        if !md.is_dir() || md.file_type().is_symlink() || attrs(&md) & REPARSE_POINT != 0 {
            continue;
        }
        let stamp = [md.modified().ok(), md.created().ok()].into_iter().flatten().max();
        let old = stamp.and_then(|t| t.elapsed().ok()).map(|age| age >= max_age).unwrap_or(false);
        if old && fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Free bytes on the volume that holds `dir` (None when it cannot be asked).
#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut avail = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut avail), None, None).ok()? };
    Some(avail)
}
#[cfg(not(windows))]
pub fn free_space(_dir: &Path) -> Option<u64> {
    None
}

/// Err("space") unless `dir`'s volume keeps `need` bytes plus the safety margin free.
pub fn check_space(dir: &Path, need: u64) -> Result<(), String> {
    match free_space(dir) {
        Some(free) if free < need.saturating_add(MIN_FREE_MARGIN) => Err("space".into()),
        _ => Ok(()),
    }
}

/// Deletes a container we created. Refuses anything that is not a direct child of `Downloads\ZakiLink`.
fn remove_container(container: &Path, zl: &Path) {
    let name_ok = container.file_name().map(|n| n.to_string_lossy().starts_with("Clipboard")).unwrap_or(false);
    if container.parent() == Some(zl) && container.starts_with(zl) && name_ok {
        let _ = fs::remove_dir_all(container);
    }
}

/* ------------------------------------------------------------------ sender: walking */

pub struct Walked {
    pub items: Vec<Item>,
    pub files: Vec<(PathBuf, u64)>,
    pub total: u64,
    pub top: usize,
    pub skipped: usize,
}

#[cfg(windows)]
fn attrs(md: &fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    md.file_attributes()
}
#[cfg(not(windows))]
fn attrs(_md: &fs::Metadata) -> u32 {
    0
}

/// Symlinks / junctions, and cloud-only placeholders (reading them would trigger a download).
fn skip_entry(md: &fs::Metadata) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x40000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
    md.file_type().is_symlink() || attrs(md) & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

/// Walks the copied paths (iteratively, with a time budget). Error strings:
/// "none" (nothing usable), "many", "big", "busy" (took too long), "long" (only over-long paths).
pub fn walk(roots: &[PathBuf], lim: &Limits) -> Result<Walked, String> {
    let started = Instant::now();
    let mut items: Vec<Item> = Vec::new();
    let mut files: Vec<(PathBuf, u64)> = Vec::new();
    let mut total = 0u64;
    let mut skipped = 0usize;
    let mut long = 0usize;
    let mut tops: HashSet<String> = HashSet::new();
    let mut seen_roots: HashSet<String> = HashSet::new();
    let mut stack: Vec<(PathBuf, String, usize)> = Vec::new(); // (dir, rel, depth in components)
    let mut top_count = 0usize;

    macro_rules! push_item {
        ($path:expr, $rel:expr, $md:expr) => {{
            if items.len() >= lim.entries {
                return Err("many".into());
            }
            if $md.is_dir() {
                items.push(Item { p: $rel.clone(), s: 0, d: true });
            } else {
                let size = $md.len();
                total = total.saturating_add(size);
                if total > lim.total {
                    return Err("big".into());
                }
                items.push(Item { p: $rel.clone(), s: size, d: false });
                files.push(($path.clone(), size));
            }
        }};
    }

    for root in roots {
        if started.elapsed() >= lim.budget {
            return Err("busy".into());
        }
        if !seen_roots.insert(root.to_string_lossy().to_lowercase()) {
            continue;
        }
        let md = match fs::symlink_metadata(root) {
            Ok(m) => m,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if skip_entry(&md) || !valid_comp(&name) || !(md.is_dir() || md.is_file()) {
            skipped += 1;
            continue;
        }
        let name = pick_name(&name, md.is_dir(), &tops);
        if name.chars().count() > MAX_REL {
            skipped += 1;
            long += 1;
            continue;
        }
        tops.insert(name.to_lowercase());
        top_count += 1;
        push_item!(root, name, md);
        if md.is_dir() {
            stack.push((root.clone(), name, 1));
        }
    }

    while let Some((dir, rel, depth)) = stack.pop() {
        if started.elapsed() >= lim.budget {
            return Err("busy".into());
        }
        let rd = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let mut kids: Vec<(String, PathBuf, fs::Metadata)> = Vec::new();
        for e in rd {
            let Ok(e) = e else {
                skipped += 1;
                continue;
            };
            let Ok(md) = e.metadata() else {
                skipped += 1;
                continue;
            };
            kids.push((e.file_name().to_string_lossy().into_owned(), e.path(), md));
            if kids.len() > lim.entries {
                return Err("many".into());
            }
        }
        kids.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        for (name, path, md) in kids {
            if skip_entry(&md) || !valid_comp(&name) || !(md.is_dir() || md.is_file()) || depth + 1 > lim.depth {
                skipped += 1;
                continue;
            }
            let child = format!("{rel}/{name}");
            if child.chars().count() > MAX_REL {
                skipped += 1;
                long += 1;
                continue;
            }
            push_item!(path, child, md);
            if md.is_dir() {
                stack.push((path, child, depth + 1));
            }
        }
    }
    if items.is_empty() {
        return Err(if long > 0 { "long" } else { "none" }.into());
    }
    Ok(Walked { items, files, total, top: top_count, skipped })
}

/* ------------------------------------------------------------------ the registry */

impl FileSets {
    /// Sender: reads what Explorer copied, walks it and registers the absolute paths under `id`.
    pub fn snapshot(&self, id: u32) -> Result<Snapshot, String> {
        let roots = clipboard::get_files().ok_or("none")?;
        let roots: Vec<PathBuf> = roots.into_iter().filter(|p| p.is_absolute()).collect();
        self.snapshot_paths(id, &roots, &Limits::default())
    }

    pub fn snapshot_paths(&self, id: u32, roots: &[PathBuf], lim: &Limits) -> Result<Snapshot, String> {
        if roots.is_empty() {
            return Err("none".into());
        }
        if self.walking.swap(true, Ordering::AcqRel) {
            return Err("busy".into());
        }
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let walked = {
            let _reset = Reset(&self.walking);
            walk(roots, lim)
        };
        let w = walked?;
        let mut out = self.out.lock().unwrap();
        while out.len() >= MAX_OUT {
            let Some(oldest) = out.iter().min_by_key(|(_, s)| s.0).map(|(k, _)| *k) else { break };
            out.remove(&oldest);
        }
        let n_files = w.files.len();
        let born = self.born.fetch_add(1, Ordering::Relaxed);
        out.insert(id, (born, Arc::new(Mutex::new(OutSet { files: w.files, idx: 0, off: 0, cur: None }))));
        Ok(Snapshot { items: w.items, total: w.total, top: w.top, files: n_files, skipped: w.skipped })
    }

    /// Sender: the next `len` bytes of the concatenated stream (filling across file boundaries).
    /// Any inconsistency (a file shrank, vanished, is locked) drops the set and returns Err.
    pub fn read(&self, id: u32, len: usize) -> Result<Vec<u8>, String> {
        // the registry lock is only held to find the set; the disk reads happen under the set's own lock
        let set = self.out.lock().unwrap().get(&id).map(|e| e.1.clone()).ok_or("unknown set")?;
        let res = Self::read_inner(&mut set.lock().unwrap(), len);
        if res.is_err() {
            self.out.lock().unwrap().remove(&id);
        }
        res
    }

    fn read_inner(set: &mut OutSet, len: usize) -> Result<Vec<u8>, String> {
        let mut out: Vec<u8> = Vec::with_capacity(len);
        while out.len() < len {
            let Some((path, size)) = set.files.get(set.idx) else {
                return Err("stream ended early".into());
            };
            let size = *size;
            if set.off >= size {
                set.cur = None;
                set.idx += 1;
                set.off = 0;
                continue;
            }
            if set.cur.is_none() {
                let f = File::open(path).map_err(|e| e.to_string())?;
                let real = f.metadata().map_err(|e| e.to_string())?.len();
                if real < size {
                    return Err("file shrank".into());
                }
                set.cur = Some(f);
            }
            let want = (len - out.len()).min((size - set.off) as usize);
            let at = out.len();
            out.resize(at + want, 0);
            let f = set.cur.as_mut().unwrap();
            let mut got = 0;
            while got < want {
                let n = f.read(&mut out[at + got..at + want]).map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err("short read".into());
                }
                got += n;
            }
            set.off += want as u64;
        }
        Ok(out)
    }

    pub fn release(&self, id: u32) {
        self.out.lock().unwrap().remove(&id);
    }

    /// Receiver: validates the manifest, creates the container (+ folders and empty files) and returns its path.
    /// `base` is the user's Downloads folder.
    pub fn open(&self, base: &Path, id: u32, items: &[Item]) -> Result<String, String> {
        {
            let inc = self.inc.lock().unwrap();
            if inc.len() >= MAX_IN || inc.contains_key(&id) {
                return Err("busy".into());
            }
        }
        let zl = base.join("ZakiLink");
        fs::create_dir_all(&zl).map_err(|e| e.to_string())?;
        let container = unique_path(&zl, "Clipboard");
        let plan = resolve(items, container.to_string_lossy().chars().count())?;
        check_space(&zl, plan.total)?;
        fs::create_dir(&container).map_err(|e| e.to_string())?;
        let built = Self::build_container(&container, &plan);
        let files = match built {
            Ok(f) => f,
            Err(e) => {
                remove_container(&container, &zl);
                return Err(e);
            }
        };
        let top = plan.top.iter().map(|n| container.join(n)).collect();
        let shown = container.to_string_lossy().into_owned();
        self.inc.lock().unwrap().insert(
            id,
            InSet { zl, container, files, top, idx: 0, off: 0, cur: None, total: plan.total, written: 0 },
        );
        Ok(shown)
    }

    /// Creates folders and zero-byte files now; non-empty files are created lazily when their bytes arrive.
    fn build_container(container: &Path, plan: &Plan) -> Result<Vec<(PathBuf, u64)>, String> {
        let mut files = Vec::new();
        for e in &plan.entries {
            let mut p = container.to_path_buf();
            for c in &e.rel {
                p.push(c);
            }
            if e.dir {
                fs::create_dir_all(&p).map_err(|e| e.to_string())?;
            } else {
                if e.size == 0 {
                    if let Some(parent) = p.parent() {
                        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    OpenOptions::new().write(true).create_new(true).open(&p).map_err(|e| e.to_string())?;
                }
                files.push((p, e.size));
            }
        }
        Ok(files)
    }

    /// Receiver: appends the next piece of the byte stream, splitting it across files.
    pub fn write(&self, id: u32, data: &[u8]) -> Result<(), String> {
        let mut map = self.inc.lock().unwrap();
        let set = map.get_mut(&id).ok_or("unknown set")?;
        let res = if set.written + data.len() as u64 > set.total {
            Err("more data than announced".to_string())
        } else {
            Self::write_inner(set, data)
        };
        if res.is_err() {
            let set = map.remove(&id).unwrap();
            drop(set.cur);
            remove_container(&set.container, &set.zl);
        }
        res
    }

    fn write_inner(set: &mut InSet, data: &[u8]) -> Result<(), String> {
        let mut rest = data;
        while !rest.is_empty() {
            // skip finished and zero-byte files
            while set.idx < set.files.len() && set.off >= set.files[set.idx].1 {
                set.cur = None;
                set.idx += 1;
                set.off = 0;
            }
            let Some((path, size)) = set.files.get(set.idx) else {
                return Err("no file left".into());
            };
            let size = *size;
            if set.cur.is_none() {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                set.cur = Some(OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| e.to_string())?);
            }
            let n = rest.len().min((size - set.off) as usize);
            set.cur.as_mut().unwrap().write_all(&rest[..n]).map_err(|e| e.to_string())?;
            set.off += n as u64;
            set.written += n as u64;
            rest = &rest[n..];
            if set.off >= size {
                set.cur = None; // closes the handle as soon as the file is complete
                set.idx += 1;
                set.off = 0;
            }
        }
        Ok(())
    }

    /// Receiver: all bytes arrived. Optionally puts the container's top-level entries on the clipboard.
    /// `expect_seq` = the clipboard sequence number seen when the transfer was accepted: the clipboard is
    /// only overwritten if it is still that (the user copied nothing since). None = never touch it.
    pub fn finish(&self, id: u32, expect_seq: Option<u32>) -> Result<Finished, String> {
        let set = self.inc.lock().unwrap().remove(&id).ok_or("unknown set")?;
        if set.written != set.total {
            drop(set.cur);
            remove_container(&set.container, &set.zl);
            return Err("incomplete".into());
        }
        drop(set.cur);
        let seq = match expect_seq {
            Some(e) if clipboard::current_seq() == e => Some(clipboard::set_files(&set.top)).filter(|s| *s != 0),
            _ => None,
        };
        Ok(Finished { path: set.container.to_string_lossy().into_owned(), seq })
    }

    /// Receiver: aborted or failed - closes the handle and removes everything created so far.
    pub fn cancel(&self, id: u32) {
        let set = self.inc.lock().unwrap().remove(&id);
        if let Some(set) = set {
            drop(set.cur);
            remove_container(&set.container, &set.zl);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(p: &str, s: u64) -> Item {
        Item { p: p.into(), s, d: false }
    }
    fn dir(p: &str) -> Item {
        Item { p: p.into(), s: 0, d: true }
    }
    fn res(items: &[Item]) -> Result<Plan, String> {
        resolve(items, 40)
    }
    fn names(p: &Plan) -> Vec<String> {
        p.entries.iter().map(|e| e.rel.join("/")).collect()
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zl-fileset-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn rejects_hostile_paths() {
        let bad = [
            "..", "a/../../b", "../x", "/abs", "\\abs", "C:", "C:foo", "C:\\x", "//server/share", "\\\\server\\share\\f",
            "f.txt:s", "a\0b", "a\u{1}b", "a//b", "a/", ".", "a/./b", "", "x\ny",
        ];
        for p in bad {
            assert!(res(&[it(p, 1)]).is_err(), "should reject {p:?}");
        }
    }

    #[test]
    fn sanitises_and_accepts_odd_but_safe() {
        let p = res(&[it("CON/x", 1), it("tr. /y.", 1), it("ملف/عربي.txt", 2)]).unwrap();
        assert_eq!(names(&p), vec!["_CON/x", "tr/y", "ملف/عربي.txt"]);
        assert_eq!(p.top, vec!["_CON", "tr", "ملف"]);
        assert_eq!(p.total, 4);
        // backslash separators are the same as slashes
        let p = res(&[it("a\\b\\c.txt", 1)]).unwrap();
        assert_eq!(names(&p), vec!["a/b/c.txt"]);
    }

    #[test]
    fn depth_and_length_limits() {
        let ok = vec!["d"; 15].join("/") + "/f";
        assert!(res(&[it(&ok, 1)]).is_ok());
        let deep = vec!["d"; 16].join("/") + "/f";
        assert_eq!(res(&[it(&deep, 1)]).err().unwrap(), "deep");
        // absolute length: container 40 + path
        let name = "n".repeat(100);
        assert!(resolve(&[it(&format!("{name}/{}", "m".repeat(90)), 1)], 40).is_ok()); // 40+101+91 = 232
        assert_eq!(resolve(&[it(&format!("{name}/{}", "m".repeat(100)), 1)], 40).err().unwrap(), "long"); // 242
    }

    #[test]
    fn count_and_size_limits() {
        let many: Vec<Item> = (0..=MAX_ENTRIES).map(|i| it(&format!("f{i}"), 0)).collect();
        assert_eq!(res(&many).err().unwrap(), "many");
        let max: Vec<Item> = (0..MAX_ENTRIES).map(|i| it(&format!("f{i}"), 0)).collect();
        assert!(res(&max).is_ok());
        assert!(res(&[it("a", MAX_TOTAL)]).is_ok());
        assert_eq!(res(&[it("a", MAX_TOTAL + 1)]).err().unwrap(), "big");
        assert_eq!(res(&[it("a", MAX_TOTAL), it("b", 1)]).err().unwrap(), "big");
        assert_eq!(res(&[it("a", u64::MAX), it("b", u64::MAX)]).err().unwrap(), "big");
        assert!(res(&[]).is_err());
        assert!(res(&[Item { p: "d".into(), s: 5, d: true }]).is_err(), "a directory has no size");
    }

    #[test]
    fn collisions_are_resolved_case_insensitively() {
        // duplicate source path is hostile
        assert!(res(&[it("a.txt", 1), it("a.txt", 1)]).is_err());
        assert!(res(&[it("a/b", 1), it("a\\b", 1)]).is_err());
        // A.txt vs a.TXT: both kept
        let p = res(&[it("A.txt", 1), it("a.TXT", 2)]).unwrap();
        assert_eq!(names(&p), vec!["A.txt", "a (2).TXT"]);
        // the sanitised forms collide ("x." -> "x", "x" )
        let p = res(&[it("x.", 1), it("x", 1)]).unwrap();
        assert_eq!(names(&p), vec!["x", "x (2)"]);
        // two over-120-char names with the same prefix
        let (a, b) = (format!("{}A.txt", "p".repeat(130)), format!("{}B.txt", "p".repeat(130)));
        let p = res(&[it(&a, 1), it(&b, 1)]).unwrap();
        let n = names(&p);
        assert_ne!(n[0].to_lowercase(), n[1].to_lowercase());
        assert!(n[0].chars().count() < 125 && n[1].chars().count() < 125);
        // the folder rename is applied consistently to the children
        let p = res(&[dir("Dir"), it("Dir/f", 1), dir("dir"), it("dir/f", 1)]).unwrap();
        assert_eq!(names(&p), vec!["Dir", "Dir/f", "dir (2)", "dir (2)/f"]);
        assert_eq!(p.top, vec!["Dir", "dir (2)"]);
        // a file and a folder with the same path
        assert!(res(&[it("a", 1), it("a/b", 1)]).is_err());
        assert!(res(&[it("a/b", 1), it("a", 1)]).is_err());
        // but implied parents and an explicit dir entry agree
        assert!(res(&[it("a/b", 1), dir("a")]).is_ok());
    }

    #[test]
    fn walk_limits_and_skips() {
        let d = scratch("walk");
        let root = d.join("root");
        fs::create_dir_all(root.join("a/b/c")).unwrap();
        fs::write(root.join("f1.txt"), b"1234").unwrap();
        fs::write(root.join("a/f2.txt"), b"12").unwrap();
        fs::write(root.join("a/b/c/deep.txt"), b"x").unwrap();
        let lim = Limits::default();
        let w = walk(&[root.clone()], &lim).unwrap();
        assert_eq!(w.top, 1);
        assert_eq!(w.total, 7);
        assert_eq!(w.files.len(), 3);
        assert_eq!(w.skipped, 0);
        assert_eq!(w.items[0], dir("root"));
        // every directory is announced before its contents
        let pos = |p: &str| w.items.iter().position(|i| i.p == p).unwrap();
        assert!(pos("root/a") < pos("root/a/f2.txt") && pos("root/a/b") < pos("root/a/b/c/deep.txt"));
        // depth limit: root(1)/a(2) only
        let shallow = walk(&[root.clone()], &Limits { depth: 2, ..Limits::default() }).unwrap();
        assert!(shallow.items.iter().all(|i| i.p.split('/').count() <= 2));
        assert!(shallow.skipped > 0);
        // entry cap
        assert_eq!(walk(&[root.clone()], &Limits { entries: 3, ..Limits::default() }).err().unwrap(), "many");
        // size cap
        assert_eq!(walk(&[root.clone()], &Limits { total: 5, ..Limits::default() }).err().unwrap(), "big");
        // time budget
        assert_eq!(walk(&[root.clone()], &Limits { budget: Duration::ZERO, ..Limits::default() }).err().unwrap(), "busy");
        // missing path / nothing usable
        assert_eq!(walk(&[d.join("nope")], &lim).err().unwrap(), "none");
        // duplicate top-level names (same name from two folders) are made unique
        fs::create_dir_all(d.join("one")).unwrap();
        fs::create_dir_all(d.join("two")).unwrap();
        fs::write(d.join("one/same.txt"), b"1").unwrap();
        fs::write(d.join("two/same.txt"), b"22").unwrap();
        let w = walk(&[d.join("one/same.txt"), d.join("two/same.txt")], &lim).unwrap();
        assert_eq!(w.items.iter().map(|i| i.p.as_str()).collect::<Vec<_>>(), vec!["same.txt", "same (2).txt"]);
        // over-long relative path is skipped, not fatal
        let longname = "L".repeat(148);
        fs::create_dir_all(d.join("lg").join(&longname)).unwrap();
        fs::write(d.join("lg").join(&longname).join("file-with-a-longer-name.txt"), b"1").unwrap();
        let w = walk(&[d.join("lg")], &lim).unwrap();
        assert_eq!(w.items.len(), 1, "only the top folder survives");
        assert!(w.skipped >= 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(windows)]
    #[test]
    fn walk_skips_junctions() {
        let d = scratch("junction");
        let root = d.join("root");
        let target = d.join("target");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("secret.txt"), b"s").unwrap();
        fs::write(root.join("real.txt"), b"r").unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("link"))
            .arg(&target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("mklink /J failed here: junction case not exercised");
            let _ = fs::remove_dir_all(&d);
            return;
        }
        let w = walk(&[root.clone()], &Limits::default()).unwrap();
        let paths: Vec<&str> = w.items.iter().map(|i| i.p.as_str()).collect();
        assert_eq!(paths, vec!["root", "root/real.txt"], "junction must not be followed");
        assert_eq!(w.skipped, 1);
        // a junction copied as a root is skipped too
        assert_eq!(walk(&[root.join("link")], &Limits::default()).err().unwrap(), "none");
        // remove the junction itself first so nothing can ever recurse into the target
        let _ = fs::remove_dir(root.join("link"));
        let _ = fs::remove_dir_all(&d);
    }

    fn tree_listing(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap() {
                let e = e.unwrap();
                let rel = e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if e.path().is_dir() {
                    out.push((rel, None));
                    stack.push(e.path());
                } else {
                    out.push((rel, Some(fs::read(e.path()).unwrap())));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn pump(sets: &FileSets, out_id: u32, in_id: u32, total: u64) -> Result<(), String> {
        let mut off = 0u64;
        while off < total {
            let n = (total - off).min(64 * 1024) as usize;
            let chunk = sets.read(out_id, n)?;
            assert_eq!(chunk.len(), n);
            sets.write(in_id, &chunk)?;
            off += n as u64;
        }
        Ok(())
    }

    fn make_source(d: &Path) -> Vec<PathBuf> {
        let top = d.join("مجلد");
        fs::create_dir_all(top.join("sub/inner")).unwrap();
        fs::create_dir_all(top.join("empty")).unwrap();
        fs::write(top.join("zero.dat"), b"").unwrap();
        fs::write(top.join("ملف.txt"), "مرحبا بالعالم".as_bytes()).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i.wrapping_mul(31) >> 3) as u8).collect();
        fs::write(top.join("sub/big.bin"), &big).unwrap();
        fs::write(top.join("sub/inner/tiny.txt"), b"t").unwrap();
        fs::write(d.join("top.txt"), b"top level file").unwrap();
        vec![top, d.join("top.txt")]
    }

    #[test]
    fn sender_to_receiver_round_trip() {
        let d = scratch("rt");
        let roots = make_source(&d);
        let dl = d.join("Downloads");
        let sets = FileSets::default();
        let snap = sets.snapshot_paths(1, &roots, &Limits::default()).unwrap();
        assert_eq!(snap.top, 2);
        assert_eq!(snap.files, 5);
        assert_eq!(snap.skipped, 0);
        let shown = sets.open(&dl, 2, &snap.items).unwrap();
        let container = PathBuf::from(&shown);
        assert_eq!(container, dl.join("ZakiLink").join("Clipboard"));
        // the empty dir and the 0-byte file exist before any byte arrives
        assert!(container.join("مجلد/empty").is_dir());
        assert_eq!(fs::metadata(container.join("مجلد/zero.dat")).unwrap().len(), 0);
        pump(&sets, 1, 2, snap.total).unwrap();
        let fin = sets.finish(2, None).unwrap();
        assert_eq!(fin.seq, None);
        assert_eq!(PathBuf::from(&fin.path), container);
        // byte-for-byte, including structure
        let mut want = tree_listing(&d.join("مجلد"));
        want = want.into_iter().map(|(p, c)| (format!("مجلد/{p}"), c)).collect();
        want.push(("مجلد".into(), None));
        want.push(("top.txt".into(), Some(b"top level file".to_vec())));
        want.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(tree_listing(&container), want);
        // a second copy goes to "Clipboard (1)"
        let snap2 = sets.snapshot_paths(3, &roots, &Limits::default()).unwrap();
        let shown2 = sets.open(&dl, 4, &snap2.items).unwrap();
        assert!(shown2.ends_with("Clipboard (1)"));
        sets.cancel(4);
        assert!(!Path::new(&shown2).exists(), "cancel removes the container");
        assert!(container.exists(), "...and only that one");
        sets.release(1);
        sets.release(3);
        assert!(sets.read(1, 1).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn short_read_fails_and_cleans_up() {
        let d = scratch("short");
        let roots = make_source(&d);
        let dl = d.join("Downloads");
        let sets = FileSets::default();
        let snap = sets.snapshot_paths(1, &roots, &Limits::default()).unwrap();
        let shown = sets.open(&dl, 2, &snap.items).unwrap();
        // the big file shrinks between the snapshot and the transfer
        let f = OpenOptions::new().write(true).open(d.join("مجلد/sub/big.bin")).unwrap();
        f.set_len(1000).unwrap();
        drop(f);
        let r = pump(&sets, 1, 2, snap.total);
        assert!(r.is_err(), "a short file must fail the transfer");
        assert!(sets.read(1, 1).is_err(), "the sender's set is dropped on error");
        sets.cancel(2); // what the UI does next
        assert!(!Path::new(&shown).exists(), "no partial folder is left");
        // a vanished file fails as well
        let snap = sets.snapshot_paths(5, &roots, &Limits::default()).unwrap();
        fs::remove_file(d.join("top.txt")).unwrap();
        let mut got = Ok(Vec::new());
        let mut left = snap.total;
        while left > 0 && got.is_ok() {
            let n = left.min(64 * 1024) as usize;
            got = sets.read(5, n);
            left -= n as u64;
        }
        assert!(got.is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn receiver_rejects_overrun_incomplete_and_hostile() {
        let d = scratch("rx");
        let dl = d.join("Downloads");
        let sets = FileSets::default();
        let zl = dl.join("ZakiLink");
        // more bytes than announced: fails and removes the container
        let shown = sets.open(&dl, 1, &[it("a/f.bin", 10)]).unwrap();
        sets.write(1, &[1; 6]).unwrap();
        assert!(sets.write(1, &[1; 6]).is_err());
        assert!(!Path::new(&shown).exists());
        assert!(sets.write(1, &[1]).is_err(), "the set is gone");
        // finish before everything arrived: incomplete
        let shown = sets.open(&dl, 2, &[it("a.bin", 10)]).unwrap();
        sets.write(2, &[1; 4]).unwrap();
        assert_eq!(sets.finish(2, None).err().unwrap(), "incomplete");
        assert!(!Path::new(&shown).exists());
        // a hostile manifest creates nothing
        let before = fs::read_dir(&zl).map(|r| r.count()).unwrap_or(0);
        assert!(sets.open(&dl, 3, &[it("../evil.txt", 1)]).is_err());
        assert!(sets.open(&dl, 3, &[it("ok.txt", 1), it("C:\\evil", 1)]).is_err());
        assert_eq!(fs::read_dir(&zl).map(|r| r.count()).unwrap_or(0), before);
        assert!(!d.join("evil.txt").exists() && !dl.join("evil.txt").exists());
        // at most 2 sets at once
        sets.open(&dl, 10, &[it("a", 1)]).unwrap();
        sets.open(&dl, 11, &[it("a", 1)]).unwrap();
        assert_eq!(sets.open(&dl, 12, &[it("a", 1)]).err().unwrap(), "busy");
        assert_eq!(sets.open(&dl, 10, &[it("a", 1)]).err().unwrap(), "busy", "same id twice");
        sets.cancel(10);
        sets.cancel(11);
        // empty-only manifest (folders and 0-byte files) finishes with no data
        let shown = sets.open(&dl, 13, &[dir("only"), it("only/z", 0)]).unwrap();
        let fin = sets.finish(13, None).unwrap();
        assert_eq!(fin.path, shown);
        assert!(Path::new(&shown).join("only/z").exists());
        // remove_container refuses anything outside ZakiLink
        let outside = d.join("Clipboard");
        fs::create_dir_all(&outside).unwrap();
        remove_container(&outside, &zl);
        assert!(outside.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sweep_deletes_only_our_old_folders() {
        let d = scratch("sweep");
        for n in ["Clipboard", "Clipboard (2)", "Clipboard (12)", "Clipboard backup", "Clipboard (x)", "Clipboard ()", "Mine"] {
            fs::create_dir_all(d.join(n).join("sub")).unwrap();
            fs::write(d.join(n).join("sub/f.txt"), b"x").unwrap();
        }
        fs::write(d.join("Clipboard (3)"), b"a plain file with our name").unwrap();
        // young folders survive
        assert_eq!(sweep_old(&d, Duration::from_secs(3600)), 0);
        // old ones: only exact `Clipboard` / `Clipboard (n)` directories go
        assert_eq!(sweep_old(&d, Duration::ZERO), 3);
        for gone in ["Clipboard", "Clipboard (2)", "Clipboard (12)"] {
            assert!(!d.join(gone).exists(), "{gone} should be removed");
        }
        for kept in ["Clipboard backup", "Clipboard (x)", "Clipboard ()", "Mine", "Clipboard (3)"] {
            assert!(d.join(kept).exists(), "{kept} must stay");
        }
        assert_eq!(sweep_old(&d.join("missing"), Duration::ZERO), 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn space_check_and_walk_guard() {
        let d = scratch("space");
        assert!(check_space(&d, 1).is_ok());
        #[cfg(windows)]
        {
            assert!(free_space(&d).is_some());
            assert_eq!(check_space(&d, u64::MAX / 2).err().unwrap(), "space");
        }
        // a second snapshot while one is walking is refused instead of piling up threads
        fs::write(d.join("f.txt"), b"x").unwrap();
        let sets = FileSets::default();
        sets.walking.store(true, Ordering::SeqCst);
        assert_eq!(sets.snapshot_paths(1, &[d.join("f.txt")], &Limits::default()).err().unwrap(), "busy");
        sets.walking.store(false, Ordering::SeqCst);
        sets.snapshot_paths(1, &[d.join("f.txt")], &Limits::default()).unwrap();
        assert!(!sets.walking.load(Ordering::SeqCst), "the flag is released after a walk");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn registry_is_bounded() {
        let d = scratch("reg");
        fs::write(d.join("f.txt"), b"x").unwrap();
        let sets = FileSets::default();
        for id in 0..10u32 {
            sets.snapshot_paths(id, &[d.join("f.txt")], &Limits::default()).unwrap();
        }
        assert_eq!(sets.out.lock().unwrap().len(), MAX_OUT);
        assert!(sets.read(0, 1).is_err(), "the oldest was evicted");
        assert!(sets.read(9, 1).is_ok());
        let _ = fs::remove_dir_all(&d);
    }
}
