//! Autosave, backups and recovery after a crash.
//!
//! - Every few minutes (adjustable), open work with unsaved changes is copied into the backups
//!   folder. The user's own files are never touched by an autosave.
//! - Before a file is saved over, its previous version is copied into the backups folder.
//! - While the app runs it keeps a small "session" note up to date. If the app ends without
//!   closing properly (crash, power cut), the next start finds the note and offers the last
//!   autosave back.

use bm_core::safety::{Backup, BackupKind, Backups};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How often the session note is refreshed; a note older than `STALE` belongs to an app that
/// is no longer running.
const HEARTBEAT: Duration = Duration::from_secs(20);
const STALE: Duration = Duration::from_secs(90);

/// Something to keep a copy of.
pub struct Item {
    pub name: String,
    pub ext: &'static str,
    pub data: String,
}

/// What a running app writes about itself, to be found after a crash.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct SessionNote {
    /// Newest autosave of each open piece of work (map, scheme) that had unsaved changes.
    pub unsaved: Vec<(String, PathBuf)>,
}

/// Work from an app that did not close properly, offered back on the next start.
#[derive(Clone, Debug)]
pub struct Recovery {
    pub name: String,
    pub path: PathBuf,
    pub when: SystemTime,
}

pub struct Safekeeping {
    pub backups: Backups,
    sessions: PathBuf,
    my_note: PathBuf,
    note: SessionNote,
    last_autosave: Instant,
    last_heartbeat: Option<Instant>,
    /// Hash of what was last autosaved for each name (nothing new = no new copy).
    saved_hash: HashMap<String, u64>,
    /// Background writes in progress.
    jobs: Vec<std::thread::JoinHandle<Result<(String, PathBuf), String>>>,
    /// Short status for the corner (last autosave, or a problem).
    pub status: Option<String>,
    pub last_ok: Option<SystemTime>,
    /// Found at start: work from an app that ended without closing properly.
    pub recover: Vec<Recovery>,
}

impl Safekeeping {
    pub fn new(data_dir: &Path, keep: usize) -> Self {
        Self::with_id(data_dir, keep, &std::process::id().to_string())
    }

    fn with_id(data_dir: &Path, keep: usize, id: &str) -> Self {
        let sessions = data_dir.join("sessions");
        let _ = std::fs::create_dir_all(&sessions);
        let my_note = sessions.join(format!("{id}.json"));
        let mut s = Self {
            backups: Backups { dir: data_dir.join("backups"), keep },
            sessions,
            my_note,
            note: SessionNote::default(),
            last_autosave: Instant::now(),
            last_heartbeat: None,
            saved_hash: HashMap::new(),
            jobs: Vec::new(),
            status: None,
            last_ok: None,
            recover: Vec::new(),
        };
        s.recover = s.find_stale();
        s
    }

    /// Notes of apps that stopped without closing (not refreshed for a while), with their work.
    fn find_stale(&self) -> Vec<Recovery> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(&self.sessions) else { return out };
        for e in rd.flatten() {
            let p = e.path();
            if p == self.my_note || p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or(Duration::ZERO);
            if age < STALE {
                continue; // another copy of the app that is still running
            }
            let note: SessionNote = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            for (name, path) in note.unsaved {
                if let Ok(when) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                    out.push(Recovery { name, path, when });
                }
            }
            let _ = std::fs::remove_file(&p);
        }
        out.sort_by(|a, b| b.when.cmp(&a.when));
        out
    }

    fn write_note(&mut self) {
        if let Ok(t) = serde_json::to_string(&self.note) {
            let _ = bm_core::safety::write_verified(&self.my_note, t.as_bytes(), |_| Ok(()));
        }
        self.last_heartbeat = Some(Instant::now());
    }

    /// Called every frame: finishes background writes, refreshes the session note, and says
    /// whether an autosave is due (`every` = interval, None = autosave off).
    pub fn tick(&mut self, every: Option<Duration>) -> bool {
        self.collect_jobs();
        if self.last_heartbeat.is_none_or(|t| t.elapsed() >= HEARTBEAT) {
            self.write_note();
        }
        match every {
            Some(every) if self.last_autosave.elapsed() >= every => {
                self.last_autosave = Instant::now();
                true
            }
            _ => false,
        }
    }

    /// A due autosave: `items` is the open work with unsaved changes.
    pub fn autosave_work(&mut self, items: Vec<Item>) {
        // Work that is saved (or closed) needs no rescue any more.
        self.note.unsaved.retain(|(n, _)| items.iter().any(|i| &i.name == n));
        self.autosave(items);
    }

    /// Copies the items into the backups folder in the background (skipping unchanged ones).
    pub fn autosave(&mut self, items: Vec<Item>) {
        for it in items {
            let h = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                it.data.hash(&mut h);
                h.finish()
            };
            if self.saved_hash.get(&it.name) == Some(&h) {
                continue;
            }
            self.saved_hash.insert(it.name.clone(), h);
            let b = self.backups.clone();
            self.jobs.push(std::thread::spawn(move || {
                b.store(&it.name, BackupKind::Autosave, it.ext, it.data.as_bytes()).map(|p| (it.name, p))
            }));
        }
    }

    fn collect_jobs(&mut self) {
        let mut i = 0;
        let mut changed = false;
        while i < self.jobs.len() {
            if !self.jobs[i].is_finished() {
                i += 1;
                continue;
            }
            match self.jobs.swap_remove(i).join() {
                Ok(Ok((name, path))) => {
                    self.note.unsaved.retain(|(n, _)| n != &name);
                    self.note.unsaved.push((name, path));
                    self.last_ok = Some(SystemTime::now());
                    self.status = None;
                    changed = true;
                }
                Ok(Err(e)) => {
                    crate::log(&format!("Autosave failed: {e}"));
                    self.status = Some(format!("Autosave failed: {e}"));
                }
                Err(_) => self.status = Some("Autosave failed".into()),
            }
        }
        if changed {
            self.write_note();
        }
    }

    /// Writes items right away (on this thread), e.g. to rescue work after a problem.
    pub fn store_now(&mut self, items: Vec<Item>, kind: BackupKind) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for it in items {
            match self.backups.store(&it.name, kind, it.ext, it.data.as_bytes()) {
                Ok(p) => {
                    self.note.unsaved.retain(|(n, _)| n != &it.name);
                    self.note.unsaved.push((it.name.clone(), p.clone()));
                    out.push(p);
                }
                Err(e) => crate::log(&format!("Could not store a backup of {}: {e}", it.name)),
            }
        }
        self.write_note();
        out
    }

    /// The work was saved or closed: nothing of it needs rescuing.
    pub fn forget(&mut self, name: &str) {
        self.note.unsaved.retain(|(n, _)| n != name);
        self.saved_hash.remove(name);
        self.write_note();
    }

    /// Before saving over a file: keep its previous version.
    pub fn keep_previous(&self, name: &str, file: &Path) {
        if let Err(e) = self.backups.store_file(name, BackupKind::BeforeSave, file) {
            crate::log(&format!("Could not back up {} before saving: {e}", file.display()));
        }
    }

    pub fn list(&self) -> Vec<Backup> {
        self.backups.list()
    }

    /// Waits for background writes (when closing).
    pub fn finish(&mut self) {
        for j in self.jobs.drain(..) {
            let _ = j.join();
        }
    }
}

impl Drop for Safekeeping {
    /// Closing properly: the session note goes, so the next start offers nothing back.
    fn drop(&mut self) {
        self.finish();
        let _ = std::fs::remove_file(&self.my_note);
    }
}

/// "3 minutes ago" and the like.
pub fn ago(t: SystemTime) -> String {
    let s = t.elapsed().map_or(0, |d| d.as_secs());
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// Shows a folder in the system's file manager.
pub fn show_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(dir).spawn();
    if let Err(e) = r {
        crate::log(&format!("Could not show {}: {e}", dir.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bm-keep-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn item(name: &str, data: &str) -> Item {
        Item { name: name.into(), ext: "bmap", data: data.into() }
    }

    fn wait(k: &mut Safekeeping) {
        for j in std::mem::take(&mut k.jobs) {
            let r = j.join().unwrap();
            let (name, path) = r.unwrap();
            k.note.unsaved.retain(|(n, _)| n != &name);
            k.note.unsaved.push((name, path));
        }
        k.write_note();
    }

    #[test]
    fn autosave_skips_unchanged_work() {
        let d = dir("skip");
        let mut k = Safekeeping::new(&d, 5);
        k.autosave(vec![item("Map", "a")]);
        wait(&mut k);
        k.autosave(vec![item("Map", "a")]);
        wait(&mut k);
        assert_eq!(k.list().len(), 1, "same contents: no second copy");
        k.autosave(vec![item("Map", "b")]);
        wait(&mut k);
        assert_eq!(k.list().len(), 2);
        drop(k);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_crashed_session_is_offered_back_and_a_closed_one_is_not() {
        let d = dir("crash");
        // A session that closed properly leaves nothing behind.
        {
            let mut k = Safekeeping::with_id(&d, 5, "a");
            k.autosave(vec![item("Closed map", "x")]);
            wait(&mut k);
        }
        // A session that "crashed": its note stays, and is old.
        let crashed = {
            let mut k = Safekeeping::with_id(&d, 5, "b");
            k.autosave(vec![item("Lost map", "y")]);
            wait(&mut k);
            let note = k.my_note.clone();
            std::mem::forget(k); // no proper close
            note
        };
        let old = SystemTime::now() - Duration::from_secs(600);
        std::fs::File::options().write(true).open(&crashed).unwrap().set_modified(old).unwrap();
        // A note under another name = another app that is still running: left alone.
        let running = d.join("sessions/999999.json");
        std::fs::write(&running, r#"{"unsaved":[]}"#).unwrap();
        let k = Safekeeping::new(&d, 5);
        assert_eq!(k.recover.len(), 1, "{:?}", k.recover);
        assert_eq!(k.recover[0].name, "Lost map");
        assert_eq!(std::fs::read_to_string(&k.recover[0].path).unwrap(), "y");
        assert!(!crashed.exists(), "a found note is cleared so it is offered once");
        assert!(running.exists());
        drop(k);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn saved_work_is_not_offered_back() {
        let d = dir("saved");
        let note = {
            let mut k = Safekeeping::with_id(&d, 5, "a");
            k.autosave(vec![item("Map", "z")]);
            wait(&mut k);
            k.forget("Map");
            let n = k.my_note.clone();
            std::mem::forget(k);
            n
        };
        std::fs::File::options().write(true).open(&note).unwrap().set_modified(SystemTime::now() - Duration::from_secs(600)).unwrap();
        let k = Safekeeping::new(&d, 5);
        assert!(k.recover.is_empty());
        drop(k);
        let _ = std::fs::remove_dir_all(d);
    }
}
