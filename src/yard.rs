//! The folders Shipyard works in, the scan, and the record of what it did. Paths can be
//! overridden so the whole thing can be tried on a scratch folder.

use crate::rules::{self, Kind, Naming};
use crate::{extract, platform, same};
use chrono::{DateTime, Datelike, Local};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One thing Shipyard offers to do with a file in Downloads: move an installer (`app` is set) or
/// an extra copy (`same` is set) to the Recycle Bin, or rename a document and perhaps move it
/// to `folder`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proposal {
    pub file: PathBuf,
    pub key: String,
    pub app: Option<String>,
    pub name: Option<String>,
    pub folder: Option<PathBuf>,
    /// A file with exactly the same contents, which stays, and its key when they were compared.
    #[serde(default)]
    pub same: Option<PathBuf>,
    #[serde(default)]
    pub same_key: Option<String>,
}

/// Something in Downloads that Shipyard has no offer for.
#[derive(Debug, Clone)]
pub struct Item {
    pub file: PathBuf,
    pub key: String,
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
    /// `Some` unless this is the real thing: the folder that stands in for the one holding
    /// Videos, Pictures and Music, so a trial never touches the real ones.
    pub media: Option<PathBuf>,
    pub state_file: PathBuf,
    pub skipped: BTreeSet<String>,
    pub history: Vec<Move>,
    /// What the rules made of each file already read, so a file is only read once. Holds
    /// the proposed name, never the file's text.
    known: BTreeMap<String, Option<Naming>>,
    /// Contents already compared, by file key.
    digests: BTreeMap<String, String>,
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

/// Endings browsers give a download that is still arriving.
fn unfinished(name: &str) -> bool {
    let ext = rules::split_ext(name).1.to_lowercase();
    ["crdownload", "download", "part", "partial", "tmp", "opdownload"].contains(&ext.as_str())
}

/// Files that are there but nobody put there.
pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini")
}

/// Moves a file, also across drives, where a plain rename is refused.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    if let Err(e) = fs::copy(from, to) {
        // A full disk halfway through must not leave a broken copy behind.
        let _ = fs::remove_file(to);
        return Err(e);
    }
    fs::remove_file(from)
}

impl Yard {
    pub fn new(downloads: PathBuf, documents: PathBuf, apps: Option<PathBuf>, state_file: PathBuf) -> Yard {
        let saved: Saved = fs::read(&state_file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        let mut yard = Yard {
            media: Some(documents.parent().map(Path::to_path_buf).unwrap_or_default()),
            downloads,
            documents,
            apps,
            state_file,
            skipped: saved.skipped.into_iter().collect(),
            history: saved.history,
            known: BTreeMap::new(),
            digests: BTreeMap::new(),
        };
        yard.known = fs::read(yard.cache_file()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        yard.digests = fs::read(yard.same_file()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        yard
    }

    fn cache_file(&self) -> PathBuf {
        self.state_file.with_file_name("read-cache.json")
    }

    fn same_file(&self) -> PathBuf {
        self.state_file.with_file_name("same-cache.json")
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

    /// Files Shipyard moved out of Downloads lately that are still where it put them, so a second
    /// download of something already filed is noticed too.
    fn filed(&self) -> Vec<same::File> {
        self.history
            .iter()
            .filter(|m| !m.trashed)
            .filter_map(|m| {
                let path = PathBuf::from(&m.to);
                let meta = fs::symlink_metadata(&path).ok()?;
                if !meta.is_file() || path.parent() == Some(self.downloads.as_path()) {
                    return None;
                }
                Some(same::File { key: key_for(&path)?, path, size: meta.len(), arrived: UNIX_EPOCH, filed: true })
            })
            .collect()
    }

    /// Extra copies among the files that have finished arriving, by key.
    fn extra_copies(&mut self, files: &[PathBuf], now: SystemTime) -> HashMap<String, same::File> {
        let mut all = self.filed();
        all.extend(files.iter().filter_map(|path| {
            let name = file_name(path);
            // Links are left out: a link and its target are one file.
            let meta = fs::symlink_metadata(path).ok()?;
            let modified = meta.modified().ok()?;
            let age = now.duration_since(modified).unwrap_or(Duration::ZERO);
            if !meta.is_file() || is_hidden(&name) || unfinished(&name) || age < Duration::from_secs(4) {
                return None;
            }
            let arrived = meta.created().unwrap_or(modified);
            Some(same::File { key: key_for(path)?, path: path.clone(), size: meta.len(), arrived, filed: false })
        }));
        let before = self.digests.clone();
        let extras = same::extras(all, &mut self.digests, same::PATIENCE);
        if self.digests != before {
            if let Ok(data) = serde_json::to_vec(&self.digests) {
                Yard::write(&self.same_file(), &data);
            }
        }
        extras
    }

    /// Every file in Downloads that Shipyard has an offer for, extra copies first.
    pub fn scan(&mut self, now: SystemTime) -> Found {
        let Ok(entries) = fs::read_dir(&self.downloads) else { return Found { proposals: vec![], settled: true } };
        let apps = self.installed_apps();
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort_by_key(|p| file_name(p).to_lowercase());
        let mut settled = true;
        let extras = self.extra_copies(&files, now);
        let mut copies = Vec::new();
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut learned = false;
        for file in files {
            let name = file_name(&file);
            let Ok(meta) = fs::metadata(&file) else { continue };
            if !meta.is_file() || is_hidden(&name) {
                continue;
            }
            if unfinished(&name) {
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

            let app = rules::installed_app(&name, apps.keys());
            // Only when the app was installed after this file arrived. An installer that
            // is newer than the app is an update still waiting to be run.
            if let Some(app) = app.filter(|a| apps[*a] > arrived) {
                out.push(Proposal { file, key, app: Some(app.clone()), name: None, folder: None, same: None, same_key: None });
                continue;
            }
            if let Some(first) = extras.get(&key) {
                let (same, same_key) = (Some(first.path.clone()), Some(first.key.clone()));
                copies.push(Proposal { file, key, app: None, name: None, folder: None, same, same_key });
                continue;
            }
            if app.is_some() {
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
            out.push(Proposal { file, key, app: None, name: Some(naming.name), folder, same: None, same_key: None });
        }
        let before = self.known.len();
        self.known.retain(|k, _| seen.contains(k));
        if learned || self.known.len() != before {
            if let Ok(data) = serde_json::to_vec(&self.known) {
                Yard::write(&self.cache_file(), &data);
            }
        }
        // A copy is not offered while the file it matches is itself on its way to the Recycle Bin,
        // so two clicks can never remove both.
        let leaving: BTreeSet<&String> = out.iter().filter(|p| p.app.is_some()).map(|p| &p.key).collect();
        copies.retain(|p: &Proposal| p.same_key.as_ref().is_none_or(|k| !leaving.contains(k)));
        copies.append(&mut out);
        Found { proposals: copies, settled }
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
        // An extra copy only goes while the file it matches is still there, unchanged.
        if let Some(same) = &p.same {
            let now = key_for(same);
            if now.is_none() || now != p.same_key {
                return Err(format!("{} has been moved or changed, so {name} stays. It will be checked again.", file_name(same)));
            }
        }
        let size = fs::metadata(&p.file).ok().map(|m| m.len());
        let (to, trashed) = if p.app.is_some() || p.same.is_some() {
            trash::delete(&p.file).map_err(|e| format!("{name} could not be moved to the Recycle Bin: {e}"))?;
            ("Recycle Bin".to_string(), true)
        } else {
            let dir = p.folder.clone().or_else(|| p.file.parent().map(Path::to_path_buf)).ok_or("No folder to move to.")?;
            fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
            let to = free(p.name.as_deref().unwrap_or(&name), &dir);
            move_file(&p.file, &to).map_err(|e| format!("{name} could not be moved: {e}"))?;
            (to.display().to_string(), false)
        };
        self.record(&p.file, &to, trashed, size);
        Ok(to)
    }

    fn record(&mut self, from: &Path, to: &str, trashed: bool, size: Option<u64>) {
        self.history.insert(0, Move { from: from.display().to_string(), to: to.to_string(), trashed, size });
        self.history.truncate(20);
        self.save();
    }

    /// Files and folders in Downloads that are not in `offers`, newest arrival first. Downloads
    /// that are still arriving are left out, so one cannot be thrown away halfway.
    pub fn others(&self, offers: &[Proposal]) -> Vec<Item> {
        let mut found: Vec<(SystemTime, Item)> = fs::read_dir(&self.downloads)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let file = entry.path();
                let name = file_name(&file);
                if is_hidden(&name) || unfinished(&name) || offers.iter().any(|p| p.file == file) {
                    return None;
                }
                let meta = fs::metadata(&file).ok()?;
                let arrived = meta.created().or_else(|_| meta.modified()).unwrap_or(UNIX_EPOCH);
                Some((arrived, Item { key: key_for(&file)?, file }))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.into_iter().map(|(_, item)| item).collect()
    }

    /// Where a file goes when it is kept: by its kind. `None` for kinds with no clear home, such
    /// as archives, installers, code and folders.
    pub fn home(&self, item: &Item) -> Option<PathBuf> {
        if !item.file.is_file() {
            return None;
        }
        let kind = rules::file_kind(&file_name(&item.file))?;
        match (&self.media, kind) {
            (_, Kind::Document) => Some(self.documents.clone()),
            (None, _) => platform::media(kind),
            (Some(base), Kind::Video) => Some(base.join("Videos")),
            (Some(base), Kind::Audio) => Some(base.join("Music")),
            (Some(base), Kind::Picture) => Some(base.join("Pictures")),
        }
    }

    /// Keeps something Shipyard has no offer for: moves it, under its own name, to the folder for
    /// its kind. Returns where it went.
    pub fn keep(&mut self, item: &Item) -> Result<String, String> {
        let name = self.check(item)?;
        let dir = self.home(item).ok_or(format!("Shipyard does not know where {name} belongs."))?;
        let size = fs::metadata(&item.file).ok().map(|m| m.len());
        fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
        let to = free(&name, &dir);
        move_file(&item.file, &to).map_err(|e| format!("{name} could not be moved: {e}"))?;
        let to = to.display().to_string();
        self.record(&item.file, &to, false, size);
        Ok(to)
    }

    /// Moves something Shipyard has no offer for to the Recycle Bin.
    pub fn bin(&mut self, item: &Item) -> Result<(), String> {
        let name = self.check(item)?;
        let size = fs::metadata(&item.file).ok().map(|m| m.len());
        trash::delete(&item.file).map_err(|e| format!("{name} could not be moved to the Recycle Bin: {e}"))?;
        self.record(&item.file, "Recycle Bin", true, size);
        Ok(())
    }

    /// The menu may have been open while another file took this name. Returns the name.
    fn check(&self, item: &Item) -> Result<String, String> {
        let name = file_name(&item.file);
        if !item.file.exists() {
            return Err(format!("{name} is no longer in Downloads."));
        }
        if key_for(&item.file).as_deref() != Some(item.key.as_str()) {
            return Err(format!("{name} has changed since the list was made. Look again before moving it."));
        }
        Ok(name)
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
