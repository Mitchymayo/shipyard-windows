//! The folders Shipyard works in, the scan, and the record of what it did. Paths can be
//! overridden so the whole thing can be tried on a scratch folder.

use crate::rules::{self, Naming};
use crate::{extract, platform};
use chrono::{DateTime, Datelike, Local};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One thing Shipyard offers to do with a file in Downloads: move an installer to the
/// Recycle Bin (`app` is set), or rename a document and perhaps move it to `folder`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proposal {
    pub file: PathBuf,
    pub key: String,
    pub app: Option<String>,
    pub name: Option<String>,
    pub folder: Option<PathBuf>,
}

/// One finished move, kept so it can be put back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Move {
    pub from: String,
    pub to: String,
    pub trashed: bool,
    /// The file's size when it was moved, to tell it from another file that later takes its place.
    pub size: Option<u64>,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    skipped: Vec<String>,
    history: Vec<Move>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Found {
    pub proposals: Vec<Proposal>,
    /// False when a file was still being written, so the caller knows to look again shortly.
    pub settled: bool,
}

pub struct Yard {
    pub downloads: PathBuf,
    pub documents: PathBuf,
    /// `Some` in tests and trials: a folder whose entries stand in for installed apps.
    pub apps: Option<PathBuf>,
    pub state_file: PathBuf,
    pub skipped: BTreeSet<String>,
    pub history: Vec<Move>,
    /// What the rules made of each file already read, so a file is only read once. Holds
    /// the proposed name, never the file's text.
    known: BTreeMap<String, Option<Naming>>,
}

fn seconds(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Identifies one version of one file: its path, when it last changed and its size.
pub fn key_for(file: &Path) -> Option<String> {
    let m = fs::metadata(file).ok()?;
    Some(format!("{}|{}|{}", file.display(), seconds(m.modified().ok()?), m.len()))
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A path in `folder` that is free: "name.pdf", then "name 2.pdf", and so on.
fn free(name: &str, folder: &Path) -> PathBuf {
    let (stem, ext) = rules::split_ext(name);
    let mut candidate = folder.join(name);
    let mut n = 2;
    while candidate.exists() {
        candidate = folder.join(if ext.is_empty() { format!("{stem} {n}") } else { format!("{stem} {n}.{ext}") });
        n += 1;
    }
    candidate
}

/// Moves a file, also across drives, where a plain rename is refused.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to)?;
    fs::remove_file(from)
}

impl Yard {
    pub fn new(downloads: PathBuf, documents: PathBuf, apps: Option<PathBuf>, state_file: PathBuf) -> Yard {
        let saved: Saved = fs::read(&state_file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        let mut yard = Yard {
            downloads,
            documents,
            apps,
            state_file,
            skipped: saved.skipped.into_iter().collect(),
            history: saved.history,
            known: BTreeMap::new(),
        };
        yard.known = fs::read(yard.cache_file()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        yard
    }

    fn cache_file(&self) -> PathBuf {
        self.state_file.with_file_name("read-cache.json")
    }

    fn write(path: &Path, data: &[u8]) {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        // Written beside the real file and then renamed, so a crash never leaves half a file.
        let temp = path.with_extension("tmp");
        if fs::write(&temp, data).is_ok() {
            let _ = fs::rename(&temp, path);
        }
    }

    fn save(&mut self) {
        // Skips for files that are gone are dropped, so the list cannot grow without end.
        self.skipped.retain(|k| {
            let parts: Vec<&str> = k.split('|').collect();
            parts.len() >= 3 && Path::new(&parts[..parts.len() - 2].join("|")).exists()
        });
        let saved = Saved { skipped: self.skipped.iter().cloned().collect(), history: self.history.clone() };
        if let Ok(data) = serde_json::to_vec(&saved) {
            Yard::write(&self.state_file, &data);
        }
    }

    /// Installed apps by name, with when each was last installed or updated.
    fn installed_apps(&self) -> HashMap<String, SystemTime> {
        let Some(folder) = &self.apps else { return platform::installed_apps() };
        let mut out = HashMap::new();
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = file_name(&entry.path());
            let name = name.strip_suffix(".app").unwrap_or(&name).to_string();
            let changed = entry.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
            out.insert(name, changed);
        }
        out
    }

    /// Every file in Downloads that Shipyard has an offer for.
    pub fn scan(&mut self, now: SystemTime) -> Found {
        let Ok(entries) = fs::read_dir(&self.downloads) else { return Found { proposals: vec![], settled: true } };
        let apps = self.installed_apps();
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort_by_key(|p| file_name(p).to_lowercase());
        let mut settled = true;
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut learned = false;
        for file in files {
            let name = file_name(&file);
            let Ok(meta) = fs::metadata(&file) else { continue };
            if !meta.is_file() || name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let ext = rules::split_ext(&name).1.to_lowercase();
            if ["crdownload", "download", "part", "partial", "tmp", "opdownload"].contains(&ext.as_str()) {
                settled = false;
                continue;
            }
            let modified = meta.modified().unwrap_or(now);
            if now.duration_since(modified).unwrap_or(Duration::ZERO) < Duration::from_secs(4) {
                settled = false;
                continue;
            }
            let Some(key) = key_for(&file) else { continue };
            seen.insert(key.clone());
            if self.skipped.contains(&key) {
                continue;
            }
            let arrived = meta.created().unwrap_or(modified);

            if let Some(app) = rules::installed_app(&name, apps.keys()) {
                // Only when the app was installed after this file arrived. An installer that
                // is newer than the app is an update still waiting to be run.
                if apps[app] > arrived {
                    out.push(Proposal { file, key, app: Some(app.clone()), name: None, folder: None });
                }
                continue;
            }
            if !extract::can_read(&file) {
                continue;
            }
            let naming = match self.known.get(&key) {
                Some(cached) => cached.clone(),
                None => {
                    let day: DateTime<Local> = arrived.into();
                    let text = extract::text(&file);
                    let naming = rules::propose(&name, text.as_deref(), (day.year(), day.month(), day.day()));
                    self.known.insert(key.clone(), naming.clone());
                    learned = true;
                    naming
                }
            };
            let Some(naming) = naming else { continue };
            let folder = naming.folder.as_ref().map(|f| self.documents.join(f).join(naming.year.to_string()));
            if folder.is_none() && naming.name == name {
                continue;
            }
            out.push(Proposal { file, key, app: None, name: Some(naming.name), folder });
        }
        let before = self.known.len();
        self.known.retain(|k, _| seen.contains(k));
        if learned || self.known.len() != before {
            if let Ok(data) = serde_json::to_vec(&self.known) {
                Yard::write(&self.cache_file(), &data);
            }
        }
        Found { proposals: out, settled }
    }

    /// Does what the proposal offers and records it. Returns where the file went.
    pub fn accept(&mut self, p: &Proposal) -> Result<String, String> {
        let name = file_name(&p.file);
        if !p.file.exists() {
            return Err(format!("{name} is no longer in Downloads."));
        }
        // The offer was made for one version of the file. If it has been replaced since,
        // the name and folder no longer describe it.
        if key_for(&p.file).as_deref() != Some(p.key.as_str()) {
            return Err(format!("{name} has changed since Shipyard read it. It will be read again."));
        }
        let size = fs::metadata(&p.file).ok().map(|m| m.len());
        let (to, trashed) = if p.app.is_some() {
            trash::delete(&p.file).map_err(|e| format!("{name} could not be moved to the Recycle Bin: {e}"))?;
            ("Recycle Bin".to_string(), true)
        } else {
            let dir = p.folder.clone().or_else(|| p.file.parent().map(Path::to_path_buf)).ok_or("No folder to move to.")?;
            fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
            let to = free(p.name.as_deref().unwrap_or(&name), &dir);
            move_file(&p.file, &to).map_err(|e| format!("{name} could not be moved: {e}"))?;
            (to.display().to_string(), false)
        };
        self.history.insert(0, Move { from: p.file.display().to_string(), to: to.clone(), trashed, size });
        self.history.truncate(20);
        self.save();
        Ok(to)
    }

    /// Drops moves that can no longer be undone because the file is gone: deleted, moved
    /// away, or lost when the Recycle Bin was emptied. Something deleted for good never
    /// stays in the list.
    pub fn prune_history(&mut self) {
        let before = self.history.len();
        self.history.retain(|m| {
            if m.trashed {
                // Kept when the Recycle Bin cannot be read: better a stale line than a lost undo.
                platform::in_bin(Path::new(&m.from)).unwrap_or(true)
            } else {
                Path::new(&m.to).exists()
            }
        });
        if self.history.len() != before {
            self.save();
        }
    }

    /// Leaves the file alone and stops offering it, until the file changes.
    pub fn skip(&mut self, p: &Proposal) {
        self.skipped.insert(p.key.clone());
        self.save();
    }

    fn forget(&mut self, mv: &Move) {
        self.history.retain(|m| !(m.to == mv.to && m.from == mv.from));
        self.save();
    }

    /// Puts a moved file back where it was, under its old name, or "name 2" if another file
    /// has taken that name since. Returns where it went.
    pub fn undo(&mut self, mv: &Move) -> Result<String, String> {
        let from = PathBuf::from(&mv.from);
        let name = file_name(&from);
        if mv.trashed {
            if from.exists() {
                return Err(format!("Another {name} is in Downloads now. Move it, then undo again."));
            }
            return match platform::restore_from_bin(&from) {
                Ok(true) => {
                    self.forget(mv);
                    Ok(mv.from.clone())
                }
                Ok(false) => {
                    self.forget(mv);
                    Err(format!("{name} is no longer in the Recycle Bin, so it cannot be put back."))
                }
                Err(e) => Err(format!("{name} could not be restored: {e}")),
            };
        }
        let to = PathBuf::from(&mv.to);
        let size_now = fs::metadata(&to).ok().map(|m| m.len());
        if size_now.is_none() || (mv.size.is_some() && mv.size != size_now) {
            self.forget(mv);
            return Err(format!("{} has been moved, changed or deleted since, so it cannot be put back.", file_name(&to)));
        }
        let dir = from.parent().ok_or("No folder to put it back in.")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let back = free(&name, dir);
        move_file(&to, &back).map_err(|e| format!("{name} could not be put back: {e}"))?;
        // The same offer comes back on the next scan; that is the point of undo.
        self.forget(mv);
        Ok(back.display().to_string())
    }
}
