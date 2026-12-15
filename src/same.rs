//! Finds files with exactly the same contents. Names never count: "report (1).pdf" is only an
//! extra copy when every byte matches.

use crate::yard::key_for;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Reading stops after this long, so huge files can never hold up the rest of a scan. What was
/// read is kept, and the next scan goes on from there.
pub const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct File {
    pub path: PathBuf,
    pub key: String,
    pub size: u64,
    pub arrived: SystemTime,
    /// Filed earlier by Shipyard. It is always the copy that stays.
    pub filed: bool,
}

/// For each extra copy, by key, the file it is the same as. One copy of every set is never in the
/// answer: the filed one, else the one that arrived first, else the shorter name. `digests` holds
/// contents already worked out, so a large file is only read once.
pub fn extras(files: Vec<File>, digests: &mut BTreeMap<String, String>, patience: Duration) -> HashMap<String, File> {
    let deadline = Instant::now() + patience;
    let mut by_size: HashMap<u64, Vec<File>> = HashMap::new();
    for file in files.into_iter().filter(|f| f.size > 0) {
        by_size.entry(file.size).or_default().push(file);
    }
    let mut out = HashMap::new();
    let mut used = HashSet::new();
    for group in by_size.into_values().filter(|g| g.len() > 1) {
        let mut sets: HashMap<String, Vec<File>> = HashMap::new();
        for file in group {
            let Some(digest) = digest(&file, digests, deadline) else { continue };
            used.insert(file.key.clone());
            sets.entry(digest).or_default().push(file);
        }
        for mut same in sets.into_values().filter(|s| s.len() > 1) {
            same.sort_by(stays_first);
            let first = same.remove(0);
            for extra in same.into_iter().filter(|f| !f.filed) {
                out.insert(extra.key, first.clone());
            }
        }
    }
    digests.retain(|key, _| used.contains(key));
    out
}

fn stays_first(a: &File, b: &File) -> Ordering {
    let seconds = |f: &File| f.arrived.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = |f: &File| f.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    (b.filed.cmp(&a.filed))
        .then(seconds(a).cmp(&seconds(b)))
        .then(name(a).chars().count().cmp(&name(b).chars().count()))
        .then(name(a).cmp(&name(b)))
}

fn digest(file: &File, digests: &mut BTreeMap<String, String>, deadline: Instant) -> Option<String> {
    if let Some(known) = digests.get(&file.key) {
        return Some(known.clone());
    }
    if !is_on_this_pc(&file.path) {
        return None;
    }
    let mut handle = fs::File::open(&file.path).ok()?;
    let mut hash = Sha256::new();
    let mut part = vec![0u8; 1 << 20];
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        match handle.read(&mut part).ok()? {
            0 => break,
            n => hash.update(&part[..n]),
        }
    }
    // It may have been written to while it was being read.
    if key_for(&file.path).as_deref() != Some(file.key.as_str()) {
        return None;
    }
    let text: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    digests.insert(file.key.clone(), text.clone());
    Some(text)
}

/// False for a file OneDrive keeps online only: reading it would download it.
#[cfg(windows)]
fn is_on_this_pc(file: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    fs::symlink_metadata(file).is_ok_and(|m| m.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) == 0)
}

#[cfg(not(windows))]
fn is_on_this_pc(_: &Path) -> bool {
    true
}
