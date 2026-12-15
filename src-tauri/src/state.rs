//! Shared application state: daemon, RPC client, settings, download queue.
//!
//! The queue and the history live in `queue.json` next to the settings, so a
//! restart keeps both. Entries that finished (`complete`) or failed (`error`)
//! are history: aria2c no longer knows them, but the UI keeps showing them.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rand::{distr::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use tauri::async_runtime::Mutex as AsyncMutex;

use crate::aria2::{Aria2Daemon, Aria2Rpc, DownloadEngineConfig};
use crate::clipboard::ClipboardWatcher;
use crate::resolver::ResolverRegistry;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub download_dir: String,
    pub clipboard_watcher: bool,
    /// Unpack an archive as soon as its transfer completes.
    pub auto_extract: bool,
    /// Keep the archive once it is unpacked.
    pub keep_archive: bool,
    /// aria2c speed profile, editable from the Settings page.
    pub engine: DownloadEngineConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_dir: String::new(),
            clipboard_watcher: false,
            auto_extract: false,
            // Losing an archive the user did not look at yet is worse than
            // keeping a duplicate: the safe choice is to keep it.
            keep_archive: true,
            engine: DownloadEngineConfig::default(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path, fallback_dir: &Path) -> Self {
        let mut settings = fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Settings>(&raw).ok())
            .unwrap_or_default();

        if settings.download_dir.trim().is_empty() {
            settings.download_dir = fallback_dir.to_string_lossy().to_string();
        }
        settings
    }

    /// Replaces the settings file in one step, like the queue: a cut write must
    /// never leave a file the next start cannot read.
    pub fn save(&self, path: &Path) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = write_atomic(path, &json);
        }
    }
}

/// One download as written to `queue.json`.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StoredItem {
    pub id: String,
    /// Link the user copied. Kept for dedupe and for a future "source" column.
    pub source_url: String,
    /// Link aria2c actually downloads (possibly resolved by a plugin), so a
    /// retry does not lose a debrided link.
    pub url: String,
    pub host: String,
    pub filename: String,
    pub dir: String,
    /// Headers produced by the resolver, replayed on every retry.
    pub headers: Vec<(String, String)>,
    pub added_at: u64,
    pub finished_at: Option<u64>,
    /// active | waiting | paused | complete | error
    pub status: String,
    pub total_length: u64,
    pub completed_length: u64,
    pub error: Option<String>,
    /// Why the automatic unpacking failed, when it did. Kept apart from `error`,
    /// which the poll rewrites on every snapshot.
    pub extract_error: Option<String>,
}

impl StoredItem {
    pub fn new(
        source_url: String,
        url: String,
        host: String,
        filename: String,
        dir: String,
        headers: Vec<(String, String)>,
    ) -> Self {
        Self {
            id: new_id(),
            source_url,
            url,
            host,
            filename,
            dir,
            headers,
            added_at: now_secs(),
            finished_at: None,
            status: "waiting".to_string(),
            total_length: 0,
            completed_length: 0,
            error: None,
            extract_error: None,
        }
    }

    /// `true` once aria2c no longer tracks the transfer.
    pub fn is_history(&self) -> bool {
        matches!(self.status.as_str(), "complete" | "error")
    }
}

/// In-memory association between a persisted item and its aria2c gid.
#[derive(Clone)]
pub struct TrackedDownload {
    /// Empty for history entries.
    pub gid: String,
    pub item: StoredItem,
}

impl TrackedDownload {
    pub fn resumable(&self) -> bool {
        !self.gid.is_empty()
    }
}

/// Serialises "swap the engine, then give it the queue". A manual restart and
/// the watchdog both go through it. Two replays at once could take the queue,
/// find it empty and write it back empty, or add the same transfer twice.
pub struct ReplayGate(AsyncMutex<()>);

impl ReplayGate {
    pub fn new() -> Self {
        Self(AsyncMutex::new(()))
    }

    /// Runs `job` alone: any other caller waits until it is over.
    pub async fn alone<F: std::future::Future>(&self, job: F) -> F::Output {
        let _guard = self.0.lock().await;
        job.await
    }
}

/// Marks the engine as being swapped and the queue put back for as long as it
/// lives. The mark is cleared on every path, including an early return.
pub struct ReplayMark<'a>(&'a AtomicBool);

impl<'a> ReplayMark<'a> {
    pub fn start(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self(flag)
    }
}

impl Drop for ReplayMark<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Last readiness of a multi-volume RAR set, keyed by folder and set name.
/// The signature covers the volume files, so a new, removed or changed part
/// invalidates it and the headers are not listed on every poll.
pub type RarReadyCache = Mutex<HashMap<String, (u64, bool)>>;

/// One archive to unpack, taken from a transfer that just completed.
#[derive(Clone)]
pub struct ExtractJob {
    /// Rows that belong to the archive: every completed volume for a RAR set,
    /// the single row otherwise. A result is written on all of them.
    pub ids: Vec<String>,
    /// `true` for a RAR: only those rows show the unpacking state.
    pub rar: bool,
    pub archive: PathBuf,
    pub dir: PathBuf,
    pub keep_archive: bool,
}

pub struct AppState {
    pub daemon: Aria2Daemon,
    pub rpc: Aria2Rpc,
    pub settings: Mutex<Settings>,
    pub settings_path: PathBuf,
    pub tracks: Mutex<Vec<TrackedDownload>>,
    pub queue_path: PathBuf,
    /// Last content written to disk, to skip identical writes on every poll.
    pub last_saved: Mutex<String>,
    /// Readiness of the RAR sets shown in the queue.
    pub rar_ready_cache: RarReadyCache,
    /// Archives that just completed and wait for the background pass to read
    /// their folder and RAR headers.
    pub pending_extracts: Mutex<Vec<ExtractJob>>,
    /// Last waiting label of each RAR set, written by the background pass and
    /// read by the UI poll without touching any folder.
    pub rar_waiting_cache: Mutex<HashMap<String, bool>>,
    /// Rows whose RAR is being unpacked right now. Kept in memory: a restart
    /// must not leave a row stuck on "dézippage en cours".
    pub extracting: Mutex<HashSet<String>>,
    pub watcher: ClipboardWatcher,
    pub resolvers: ResolverRegistry,
    /// Held while the engine is swapped and the queue replayed.
    pub replay_gate: ReplayGate,
    /// `true` while the engine is swapped and the queue put back. The gids are
    /// stale or unknown for that moment, so a pass must not read them as lost.
    pub replaying: AtomicBool,
    #[allow(dead_code)]
    pub data_dir: PathBuf,
}

impl AppState {
    /// Engine profile and folder of the saved settings, for a launch.
    pub fn launch_profile(&self) -> (DownloadEngineConfig, String) {
        let settings = match self.settings.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        (settings.engine, settings.download_dir)
    }

    pub fn download_dir(&self) -> String {
        self.settings
            .lock()
            .map(|s| s.download_dir.clone())
            .unwrap_or_default()
    }

    /// Writes the queue and the history, only when the content changed.
    pub fn persist(&self) {
        let tracks = match self.tracks.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let items: Vec<&StoredItem> = tracks.iter().map(|track| &track.item).collect();
        let Ok(json) = serde_json::to_string(&items) else {
            return;
        };
        // Keep the queue lock until the save is over: two passes saving at the
        // same time must not write an older snapshot after a newer one.
        let mut last = match self.last_saved.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if *last == json {
            return;
        }
        // Only a write that reached the disk counts as saved, so a failed one
        // is tried again on the next poll instead of being forgotten.
        if write_atomic(&self.queue_path, &json).is_ok() {
            *last = json;
        }
    }
}

/// Writes a file in one step: the content goes to a temporary file next to the
/// target, then a rename puts it in place. A crash mid-write, a full disk or a
/// locked file leaves the previous version intact instead of a cut file.
fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    // `queue.json` gets `queue.tmp` next to it, on the same disk, so the rename
    // below is a single step.
    let temp = path.with_extension("tmp");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let written = fs::write(&temp, content).and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

pub fn load_queue(path: &Path) -> Vec<StoredItem> {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<StoredItem>>(&raw).ok())
        .unwrap_or_default()
}

pub fn new_id() -> String {
    rand::rng()
        .sample_iter(&Alphanumeric)
        .take(12)
        .map(char::from)
        .collect()
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use std::path::{Path, PathBuf};

    use super::{write_atomic, ReplayGate, ReplayMark};

    /// The gate is the only thing that keeps two replays apart, so it must never
    /// let two jobs run at the same time.
    #[tokio::test]
    async fn the_gate_lets_one_job_in_at_a_time() {
        let gate = Arc::new(ReplayGate::new());
        let inside = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));

        let mut tasks = Vec::new();
        for _ in 0..4 {
            let gate = gate.clone();
            let inside = inside.clone();
            let peak = peak.clone();
            tasks.push(tokio::spawn(async move {
                gate.alone(async {
                    let running = inside.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(running, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    inside.fetch_sub(1, Ordering::SeqCst);
                })
                .await;
            }));
        }

        for task in tasks {
            task.await.expect("job");
        }

        assert_eq!(peak.load(Ordering::SeqCst), 1, "two jobs overlapped");
    }

    /// A restart that fails must not leave the mark on: no pass would report a
    /// lost transfer again.
    #[test]
    fn the_replay_mark_is_cleared_on_drop() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        {
            let _mark = ReplayMark::start(&flag);
            assert!(flag.load(Ordering::SeqCst));
        }
        assert!(!flag.load(Ordering::SeqCst));
    }

    fn scratch_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("siphon-{}", super::new_id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// Names of the temporary files the writer left in `dir`.
    fn temp_files(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .expect("list")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".tmp"))
            .collect()
    }

    /// The queue is replaced in one step, and no temporary file stays behind.
    #[test]
    fn the_queue_is_replaced_in_one_step() {
        let dir = scratch_dir();
        let path = dir.join("queue.json");

        write_atomic(&path, "[1]").expect("first write");
        write_atomic(&path, "[1,2]").expect("second write");

        assert_eq!(std::fs::read_to_string(&path).expect("read"), "[1,2]");
        let leftovers = temp_files(&dir);
        assert!(leftovers.is_empty(), "temporary file left: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The settings are replaced in one step as well, so a cut write cannot
    /// leave a settings file the app fails to read.
    #[test]
    fn the_settings_are_replaced_in_one_step() {
        let dir = scratch_dir();
        let path = dir.join("settings.json");

        let mut settings = super::Settings::default();
        settings.download_dir = "/tmp/a".to_string();
        settings.save(&path);
        settings.download_dir = "/tmp/b".to_string();
        settings.save(&path);

        let reloaded = super::Settings::load(&path, std::path::Path::new("/tmp"));
        assert_eq!(reloaded.download_dir, "/tmp/b");
        assert!(temp_files(&dir).is_empty(), "temporary file left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A write that cannot land keeps what was there and leaves nothing behind.
    #[test]
    fn a_failed_write_leaves_the_file_alone() {
        let dir = scratch_dir();
        let path = dir.join("queue.json");
        write_atomic(&path, "[1]").expect("first write");

        // A non-empty directory in place of the file makes the rename fail.
        std::fs::remove_file(&path).expect("remove");
        std::fs::create_dir_all(path.join("blocker")).expect("blocking dir");

        assert!(write_atomic(&path, "[2]").is_err(), "the write should fail");
        assert!(path.is_dir(), "the target was changed");
        assert!(temp_files(&dir).is_empty(), "temporary file left");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
