//! Tauri commands exposed to the React frontend.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use tauri::{Manager, State};
use url::Url;

use crate::aria2::client::{Aria2GlobalStat, RpcError};
use crate::aria2::{Aria2Rpc, Aria2Status, DownloadEngineConfig};
use crate::extract;
use crate::models::{AddOutcome, DaemonStatus, DownloadItem, DownloadsSnapshot, GlobalStats};
use crate::state::{
    now_secs, AppState, ExtractJob, RarReadyCache, ReplayMark, Settings, StoredItem,
    TrackedDownload,
};

// ---------------------------------------------------------------------------
// Daemon / settings
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_daemon_status(state: State<'_, AppState>) -> DaemonStatus {
    // The process alone decides: `status()` reads the child and reaps it when it
    // is gone. The UI polls this command, so it stays cheap: no RPC call.
    state.daemon.status()
}

/// Live engine counters for the header: global speed in bytes per second.
#[tauri::command]
pub async fn get_global_stats(state: State<'_, AppState>) -> Result<GlobalStats, String> {
    let stat = state.rpc.global_stat().await.map_err(|e| e.to_string())?;
    Ok(GlobalStats {
        download_speed: stat.speed(),
        upload_speed: stat.upload_speed(),
        active: stat.active(),
        waiting: stat.waiting(),
        stopped: stat.stopped(),
    })
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<Settings, String> {
    state
        .settings
        .lock()
        .map(|settings| settings.clone())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub fn set_download_dir(path: String, state: State<'_, AppState>) -> Result<Settings, String> {
    if path.trim().is_empty() {
        return Err("Dossier invalide".to_string());
    }
    ensure_dir(&path)?;

    let mut settings = state.settings.lock().map_err(|e| e.to_string())?;
    settings.download_dir = path;
    settings.save(&state.settings_path);
    Ok(settings.clone())
}

/// Restarts aria2c with the saved profile, then gives the queue back to the new
/// process. This is the only way to apply the startup-only settings such as the
/// disk cache. History entries are left as they are.
#[tauri::command]
pub async fn restart_engine(state: State<'_, AppState>) -> Result<(), String> {
    let (engine, download_dir) = state.launch_profile();

    // The engine swap and the replay form one step: the watchdog waits on the
    // gate, so it cannot relaunch aria2c under a replay that is still running.
    state
        .replay_gate
        .alone(async {
            // Marked before the swap: the new engine does not know the old gids
            // yet, and a pass must not take them for lost.
            let _replaying = ReplayMark::start(&state.replaying);
            state.daemon.restart(&engine, &download_dir)?;
            replay_tracks(&state).await;
            Ok::<(), String>(())
        })
        .await
}

/// Gives the queue back to a fresh aria2c process. A manual restart and an
/// automatic one both call it: the old gids are stale, so every unfinished
/// transfer is added again. The replay works on a copy and the queue stays in
/// place, so a poll during the RPC calls still sees every transfer and can
/// never save an empty queue. The caller holds a `ReplayMark` around the swap
/// and this call.
pub(crate) async fn replay_tracks(state: &AppState) {
    let mut replay: Vec<TrackedDownload> = {
        let guard = match state.tracks.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard
            .iter()
            .filter(|track| !track.item.is_history())
            .cloned()
            .collect()
    };

    replay_queue(&state.rpc, &mut replay).await;

    {
        let mut guard = match state.tracks.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        merge_replayed(&mut guard, replay);
    }

    state.persist();
}

/// Puts the replayed transfers back in the queue, matched by id. A transfer
/// added or removed while the replay ran keeps its own state.
fn merge_replayed(queue: &mut [TrackedDownload], replay: Vec<TrackedDownload>) {
    for updated in replay {
        if let Some(track) = queue.iter_mut().find(|track| track.item.id == updated.item.id) {
            *track = updated;
        }
    }
}

/// Gives every unfinished transfer back to a fresh aria2c process, at the start
/// of the app and after a restart. A transfer that was paused is added paused,
/// so it stays paused; the others resume at once. History entries are skipped.
pub(crate) async fn replay_queue(rpc: &Aria2Rpc, tracks: &mut [TrackedDownload]) {
    for track in tracks.iter_mut().filter(|track| !track.item.is_history()) {
        let paused = track.item.status == "paused";
        let outcome = rpc
            .add_uri(
                &track.item.url,
                Some(&track.item.filename),
                &track.item.headers,
                &track.item.dir,
                paused,
            )
            .await;

        match outcome {
            Ok(gid) => {
                track.gid = gid;
                track.item.status = if paused { "paused" } else { "waiting" }.to_string();
                track.item.error = None;
                track.item.finished_at = None;
            }
            Err(err) => {
                track.gid.clear();
                track.item.status = "error".to_string();
                track.item.error = Some(format!("Reprise impossible : {err}"));
                track.item.finished_at = Some(now_secs());
            }
        }
    }
}

/// What the running engine really uses, read from `aria2.getGlobalOption`.
#[tauri::command]
pub async fn get_active_engine_config(
    state: State<'_, AppState>,
) -> Result<DownloadEngineConfig, String> {
    let options = state.rpc.global_option().await.map_err(|e| e.to_string())?;
    DownloadEngineConfig::from_global_option(&options)
}

/// Stores the profile, saves it for the next aria2c launch, and applies it to the
/// running daemon through `aria2.changeGlobalOption`.
#[tauri::command]
pub async fn update_engine_config(
    config: DownloadEngineConfig,
    state: State<'_, AppState>,
) -> Result<DownloadEngineConfig, String> {
    config.validate()?;

    state
        .rpc
        .change_global_option(config.to_global_options())
        .await
        .map_err(|err| format!("aria2c a refusé le profil : {err}"))?;

    let mut settings = state.settings.lock().map_err(|e| e.to_string())?;
    settings.engine = config.clone();
    settings.save(&state.settings_path);
    Ok(config)
}

#[tauri::command]
pub async fn reset_engine_config(
    state: State<'_, AppState>,
) -> Result<DownloadEngineConfig, String> {
    update_engine_config(DownloadEngineConfig::default(), state).await
}

#[tauri::command]
pub fn set_extract_options(
    auto: bool,
    keep_archive: bool,
    state: State<'_, AppState>,
) -> Result<Settings, String> {
    let mut settings = state.settings.lock().map_err(|e| e.to_string())?;
    settings.auto_extract = auto;
    settings.keep_archive = keep_archive;
    settings.save(&state.settings_path);
    Ok(settings.clone())
}

#[tauri::command]
pub fn set_clipboard_watcher(enabled: bool, state: State<'_, AppState>) -> Result<Settings, String> {
    state.watcher.set_enabled(enabled);

    let mut settings = state.settings.lock().map_err(|e| e.to_string())?;
    settings.clipboard_watcher = enabled;
    settings.save(&state.settings_path);
    Ok(settings.clone())
}

// ---------------------------------------------------------------------------
// Queue
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn add_urls(
    urls: Vec<String>,
    dir: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<AddOutcome>, String> {
    let target_dir = match dir.map(|d| d.trim().to_string()) {
        Some(dir) if !dir.is_empty() => dir,
        _ => state.download_dir(),
    };
    if target_dir.is_empty() {
        return Err("Aucun dossier de destination défini".to_string());
    }
    ensure_dir(&target_dir)?;

    let mut outcomes = Vec::with_capacity(urls.len());

    for raw in urls {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }

        let parsed = match Url::parse(trimmed) {
            Ok(url) => url,
            Err(_) => {
                outcomes.push(failure(trimmed, "URL invalide"));
                continue;
            }
        };

        if !matches!(parsed.scheme(), "http" | "https") {
            outcomes.push(failure(trimmed, "Seuls les liens http(s) sont pris en charge"));
            continue;
        }

        // Future plugins (yt-dlp, AllDebrid, Real-Debrid) hook in here.
        let resolved = match state.resolvers.resolve(&parsed) {
            Ok(link) => link,
            Err(err) => {
                outcomes.push(failure(trimmed, &err.message));
                continue;
            }
        };

        let filename = resolved
            .filename
            .clone()
            .unwrap_or_else(|| crate::resolver::guess_filename(&parsed));

        // The queue decides first, without touching the disk. Only a finished
        // row of the same file needs the file check: a new URL never waits on
        // the target folder.
        let (clash, finished) = {
            let tracks = match state.tracks.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            queue_match(&tracks, &target_dir, &resolved.url, &filename)
        };
        let present = finished && file_on_disk(&Path::new(&target_dir).join(&filename));
        if let Some(reason) = refusal(clash, finished, present) {
            outcomes.push(failure(trimmed, reason));
            continue;
        }

        match state
            .rpc
            .add_uri(
                &resolved.url,
                resolved.filename.as_deref(),
                &resolved.headers,
                &target_dir,
                false,
            )
            .await
        {
            Ok(gid) => {
                let host = parsed.host_str().unwrap_or_default().to_string();

                // The resolved link and its headers are what a retry must
                // replay, otherwise a debrided link is lost.
                let item = StoredItem::new(
                    parsed.as_str().to_string(),
                    resolved.url.clone(),
                    host,
                    filename.clone(),
                    target_dir.clone(),
                    resolved.headers.clone(),
                );

                if let Ok(mut tracks) = state.tracks.lock() {
                    // One row per file: a re-download takes the place of the
                    // finished entry it replaces.
                    replace_finished(&mut tracks, &target_dir, &resolved.url, &filename);
                    tracks.push(TrackedDownload { gid: gid.clone(), item });
                }

                outcomes.push(AddOutcome {
                    url: parsed.as_str().to_string(),
                    gid: Some(gid),
                    filename: Some(filename),
                    error: None,
                });
            }
            Err(err) => outcomes.push(failure(trimmed, &err.to_string())),
        }
    }

    state.persist();
    Ok(outcomes)
}

/// Queue state for a new entry: the reason it clashes already, and `true` when
/// a finished row of the same file is there. An unfinished transfer is a clash.
fn queue_match(
    tracks: &[TrackedDownload],
    dir: &str,
    url: &str,
    filename: &str,
) -> (Option<&'static str>, bool) {
    let mut finished = false;
    for track in tracks.iter().filter(|t| same_target(t, dir, url, filename)) {
        if !track.item.is_history() {
            return (Some("Ce fichier est déjà dans la file d'attente"), false);
        }
        if track.item.status == "complete" {
            finished = true;
        }
    }
    (None, finished)
}

/// Why this entry must be refused, if it must. A finished row only counts
/// while its file is still on disk: then the download would just overwrite it.
/// A file the user deleted can be fetched again.
fn refusal(clash: Option<&'static str>, finished: bool, file_on_disk: bool) -> Option<&'static str> {
    clash.or_else(|| (finished && file_on_disk).then_some("Ce fichier est déjà téléchargé"))
}

/// Short wait for a folder operation. On macOS a protected folder can hold a
/// call until the permission prompt is answered; the Add action must go on
/// meanwhile.
const FOLDER_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// Runs `job` on its own named thread. `None` when the thread cannot start.
fn spawn_job<T: Send + 'static>(
    name: &str,
    job: impl FnOnce() -> T + Send + 'static,
) -> Option<std::sync::mpsc::Receiver<T>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let _ = sender.send(job());
        })
        .ok()?;
    Some(receiver)
}

/// Runs `job` on its own thread and waits at most `FOLDER_WAIT` for its
/// result. `None` when it did not answer in time: the job keeps running, so a
/// slow folder or a pending macOS permission never holds the caller.
fn short_wait<T: Send + 'static>(
    name: &str,
    job: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    spawn_job(name, job)?.recv_timeout(FOLDER_WAIT).ok()
}

/// Creates the target folder when it is missing. A folder that cannot be
/// created gives an error; a folder that does not answer in time keeps being
/// created on its own thread and the caller goes on.
fn ensure_dir(path: &str) -> Result<(), String> {
    let target = path.to_string();
    match short_wait("siphon-mkdir", move || fs::create_dir_all(&target)) {
        Some(Err(error)) => Err(format!("Dossier inutilisable : {error}")),
        _ => Ok(()),
    }
}

/// Creates a folder on its own thread and returns at once: the app start and
/// the folder picker must not wait for a macOS permission prompt.
pub(crate) fn create_dir_later(path: &str) {
    let target = path.to_string();
    let _ = spawn_job("siphon-mkdir", move || {
        let _ = fs::create_dir_all(target);
    });
}

/// `true` when `path` is a regular file. Without a timely answer — a protected
/// folder waiting on its permission prompt — the file is taken as present, so
/// a finished duplicate is refused instead of overwritten.
fn file_on_disk(path: &Path) -> bool {
    let target = path.to_path_buf();
    short_wait("siphon-file-check", move || target.is_file()).unwrap_or(true)
}

/// Drops the finished row of this file, so a re-download replaces it instead of
/// leaving two identical lines. A running or failed row stays.
fn replace_finished(queue: &mut Vec<TrackedDownload>, dir: &str, url: &str, filename: &str) {
    queue.retain(|track| {
        track.item.status != "complete" || !same_target(track, dir, url, filename)
    });
}

/// Same folder, and either the same link or the same file name: the two entries
/// would write one file.
fn same_target(track: &TrackedDownload, dir: &str, url: &str, filename: &str) -> bool {
    track.item.dir.eq_ignore_ascii_case(dir)
        && (track.item.url.eq_ignore_ascii_case(url)
            || track.item.filename.eq_ignore_ascii_case(filename))
}

fn failure(url: &str, message: &str) -> AddOutcome {
    AddOutcome {
        url: url.to_string(),
        gid: None,
        filename: None,
        error: Some(message.to_string()),
    }
}

/// gid of a tracked item, or an explicit error for history entries.
fn gid_of(state: &AppState, id: &str) -> Result<String, String> {
    let tracks = state.tracks.lock().map_err(|e| e.to_string())?;
    let track = tracks
        .iter()
        .find(|track| track.item.id == id)
        .ok_or_else(|| "Transfert introuvable".to_string())?;
    if track.gid.is_empty() {
        return Err("Ce transfert n'est plus suivi par aria2c".to_string());
    }
    Ok(track.gid.clone())
}

#[tauri::command]
pub async fn pause_download(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let gid = gid_of(&state, &id)?;
    state
        .rpc
        .force_pause(&gid)
        .await
        .map_err(|e| e.to_string())?;

    if let Ok(mut tracks) = state.tracks.lock() {
        if let Some(track) = tracks.iter_mut().find(|track| track.item.id == id) {
            track.item.status = "paused".to_string();
        }
    }
    state.persist();
    Ok(())
}

#[tauri::command]
pub async fn resume_download(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let gid = gid_of(&state, &id)?;
    state.rpc.unpause(&gid).await.map_err(|e| e.to_string())?;

    if let Ok(mut tracks) = state.tracks.lock() {
        if let Some(track) = tracks.iter_mut().find(|track| track.item.id == id) {
            track.item.status = "waiting".to_string();
            track.item.error = None;
        }
    }
    state.persist();
    Ok(())
}

#[tauri::command]
pub async fn remove_download(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let gid = gid_of(&state, &id).unwrap_or_default();
    if !gid.is_empty() {
        state.rpc.remove(&gid).await.map_err(|e| e.to_string())?;
    }

    if let Ok(mut tracks) = state.tracks.lock() {
        tracks.retain(|track| track.item.id != id);
    }
    state.persist();
    Ok(())
}

/// Drops the failed aria2c entry, then queues the same transfer again.
///
/// The old gid is purged first so a stopped result entry never stays behind in
/// aria2c, and the resolver's URL and headers are replayed so a resolved
/// (debrided) link keeps working. aria2c `continue` is on, so a partial file
/// resumes instead of starting from zero.
pub(crate) async fn restart_transfer(
    rpc: &Aria2Rpc,
    old_gid: &str,
    url: &str,
    filename: &str,
    headers: &[(String, String)],
    dir: &str,
) -> Result<String, RpcError> {
    if !old_gid.is_empty() {
        rpc.remove(old_gid).await?;
    }
    rpc.add_uri(url, Some(filename), headers, dir, false).await
}

#[tauri::command]
pub async fn retry_download(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let (gid, url, filename, dir, headers) = {
        let tracks = state.tracks.lock().map_err(|e| e.to_string())?;
        let track = tracks
            .iter()
            .find(|track| track.item.id == id)
            .ok_or_else(|| "Transfert introuvable".to_string())?;
        (
            track.gid.clone(),
            track.item.url.clone(),
            track.item.filename.clone(),
            track.item.dir.clone(),
            track.item.headers.clone(),
        )
    };

    let new_gid = restart_transfer(&state.rpc, &gid, &url, &filename, &headers, &dir)
        .await
        .map_err(|e| e.to_string())?;

    if let Ok(mut tracks) = state.tracks.lock() {
        if let Some(track) = tracks.iter_mut().find(|track| track.item.id == id) {
            track.gid = new_gid;
            track.item.status = "waiting".to_string();
            track.item.error = None;
            track.item.finished_at = None;
        }
    }
    state.persist();
    Ok(())
}

#[tauri::command]
pub async fn get_downloads_status(
    state: State<'_, AppState>,
) -> Result<DownloadsSnapshot, String> {
    let items = poll_downloads(&state).await?;
    let global: Option<Aria2GlobalStat> = state.rpc.global_stat().await.ok();

    let active = items.iter().filter(|i| i.status == "active").count() as u32;
    let waiting = items
        .iter()
        .filter(|i| matches!(i.status.as_str(), "waiting" | "paused"))
        .count() as u32;
    let stopped = items.iter().filter(|i| is_done(&i.status)).count() as u32;

    Ok(DownloadsSnapshot {
        items,
        download_speed: global.map(|g| g.speed()).unwrap_or(0),
        active,
        waiting,
        stopped,
    })
}

/// Reads the live aria2c statuses and writes them into the queue. No folder or
/// RAR header is read here, so the UI poll answers even when a folder is slow
/// or a macOS permission is pending. An archive that just completed is put
/// aside for the background pass, which reads the disk outside the queue lock.
pub(crate) async fn poll_downloads(state: &AppState) -> Result<Vec<DownloadItem>, String> {
    // A poisoned lock is taken back: a panic must not stop the watcher for good.
    let (auto_extract, keep_archive) = {
        let settings = match state.settings.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        (settings.auto_extract, settings.keep_archive)
    };

    // Collect live gids first, then release the lock before awaiting.
    let live_gids: Vec<String> = {
        let tracks = match state.tracks.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        tracks
            .iter()
            .filter(|track| track.resumable())
            .map(|track| track.gid.clone())
            .collect()
    };

    // An empty list makes no RPC call.
    let statuses = state
        .rpc
        .tell_status_multi(&live_gids)
        .await
        .map_err(|e| e.to_string())?;

    let by_gid: HashMap<&str, Option<Aria2Status>> = live_gids
        .iter()
        .map(String::as_str)
        .zip(statuses)
        .collect();

    let replaying = state.replaying.load(Ordering::SeqCst);
    let now = now_secs();
    let mut items = Vec::new();

    // The waiting labels of the last background read: no folder is touched.
    let known_waiting: HashMap<String, bool> = match state.rar_waiting_cache.lock() {
        Ok(cache) => cache.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };

    // Applies the live statuses under the queue lock. Only memory work here:
    // folders and RAR headers are read by the background pass.
    {
        let mut tracks = match state.tracks.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut candidates = Vec::new();
        for track in tracks.iter_mut() {
            if track.gid.is_empty() {
                items.push(to_item(&track.item, "", 0));
                continue;
            }

            let queried = match by_gid.get(track.gid.as_str()) {
                Some(Some(status)) => Snapshot::Status(status),
                Some(None) => Snapshot::Forgotten,
                None => Snapshot::NotQueried,
            };
            let (item, job) =
                apply_live(track, queried, now, auto_extract, keep_archive, replaying);
            if let Some(job) = job {
                candidates.push(job);
            }
            items.push(item);
        }
        // A completion is caught under the queue lock: the first pass takes
        // the job, the other sees the transfer already complete. The job waits
        // for the background pass, which reads the folder and the headers.
        if !candidates.is_empty() {
            let mut pending = match state.pending_extracts.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            pending.extend(candidates);
        }
        if auto_extract {
            mark_waiting_fast(&mut items, &tracks, &known_waiting);
        }
    }

    mark_extracting(&mut items, &state.extracting);

    items.sort_by(|a, b| {
        let a_done = is_done(&a.status);
        let b_done = is_done(&b.status);
        a_done.cmp(&b_done).then(b.added_at.cmp(&a.added_at))
    });

    // Progress and final states are worth keeping across restarts. During a
    // replay the queue is left alone: the replay saves it when it is done.
    if !replaying {
        state.persist();
    }

    Ok(items)
}

/// Background pass: polls the queue, then reads folders and RAR headers with
/// no queue lock held and starts each unpacking that is ready. Only the
/// watcher calls it, every second, even when the window is hidden; the UI poll
/// reads the labels this pass leaves behind.
pub(crate) async fn sync_downloads(
    app: &tauri::AppHandle,
    state: &AppState,
) -> Result<Vec<DownloadItem>, String> {
    let result = poll_downloads(state).await;
    // Even when the engine does not answer, an archive that just completed is
    // still unpacked.
    probe_downloads(app, state);
    result
}

/// Reads the folders and the RAR headers of the completed archives outside
/// the queue lock, refreshes the waiting labels and starts the unpacking of
/// the archives that just completed and are ready. A slow folder or a pending
/// macOS permission only holds this background pass, never the queue.
fn probe_downloads(app: &tauri::AppHandle, state: &AppState) {
    let auto_extract = {
        let settings = match state.settings.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        settings.auto_extract
    };

    // One copy of the queue for the reads below: the lock is free again before
    // any folder or RAR header is touched.
    let (queue, mut items) = {
        let tracks = match state.tracks.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let items: Vec<DownloadItem> = tracks
            .iter()
            .filter(|track| track.item.status == "complete")
            .map(|track| to_item(&track.item, "", 0))
            .collect();
        (tracks.clone(), items)
    };

    let candidates: Vec<ExtractJob> = {
        let mut pending = match state.pending_extracts.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        std::mem::take(&mut *pending)
    };

    // Folder and header reads happen here, with no queue lock held.
    let probes: Vec<(ExtractJob, JobProbe)> = candidates
        .into_iter()
        .map(|job| {
            let probe = probe_job(&job, &queue);
            (job, probe)
        })
        .collect();
    mark_waiting_parts(&mut items, &queue, auto_extract, &state.rar_ready_cache);

    // Labels the poll shows without touching the disk.
    let labels: HashMap<String, bool> = if auto_extract {
        items
            .iter()
            .filter(|item| item.extract_error.is_none())
            .filter_map(|item| {
                rar_set_key(&item.dir, &item.filename).map(|key| (key, item.waiting_for_parts))
            })
            .collect()
    } else {
        HashMap::new()
    };
    if let Ok(mut cache) = state.rar_waiting_cache.lock() {
        *cache = labels;
    }

    // The queue may have changed while the folder was read: a row retried or
    // removed meanwhile must not start the unpacking of an old file.
    let archives = {
        let tracks = match state.tracks.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        decide_ready_jobs(probes, &tracks)
    };

    // Mark the rows before the unpacking starts: the next snapshot shows it.
    for job in archives.iter().filter(|job| job.rar) {
        insert_extracting(&state.extracting, &job.ids);
    }

    // A big archive must not hold the caller back: unpack in the background.
    for job in archives {
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || run_extract(&handle, job));
    }
}

fn is_done(status: &str) -> bool {
    matches!(status, "complete" | "error")
}

/// The job for a completed item, or `None` when its file is not an archive.
fn extract_job(item: &StoredItem, keep_archive: bool) -> Option<ExtractJob> {
    if !extract::is_archive(&item.filename) {
        return None;
    }
    let dir = PathBuf::from(&item.dir);
    Some(ExtractJob {
        ids: vec![item.id.clone()],
        rar: extract::is_rar(&item.filename),
        archive: dir.join(&item.filename),
        dir,
        keep_archive,
    })
}

/// What a folder and header read found for a candidate archive.
struct JobProbe {
    /// First volume of the set, when the archive is a `.partN.rar` volume.
    first: Option<PathBuf>,
    /// `true` when UnRAR can read the whole set now.
    ready: bool,
}

/// Reads a candidate's folder and RAR headers. No queue lock is held here.
fn probe_job(job: &ExtractJob, queue: &[TrackedDownload]) -> JobProbe {
    let Some(first) = extract::rar_first_part(&job.archive) else {
        return JobProbe {
            first: None,
            ready: false,
        };
    };
    // A part still in the queue blocks the set: skip the header read.
    let ready = !rar_set_has_unfinished(&first, queue) && extract::rar_set_ready(&first);
    JobProbe {
        first: Some(first),
        ready,
    }
}

/// Keeps the jobs that can start now, from the probes read outside the lock
/// and the live queue. A multi-volume RAR waits until no part of its set is
/// unfinished and every volume it needs is on disk; the rows come from the
/// live queue, and one archive gives one job only. A row retried or removed
/// while the folder was read does not start an unpacking of an old file.
fn decide_ready_jobs(
    candidates: Vec<(ExtractJob, JobProbe)>,
    tracks: &[TrackedDownload],
) -> Vec<ExtractJob> {
    let mut jobs: Vec<ExtractJob> = Vec::new();
    for (mut job, probe) in candidates {
        if !rows_still_complete(&job.ids, tracks) {
            continue;
        }
        if let Some(first) = probe.first {
            if !probe.ready || rar_set_has_unfinished(&first, tracks) {
                continue;
            }
            let ids = rar_set_ids(&job.dir, &first, tracks);
            if ids.is_empty() {
                continue;
            }
            job.archive = first;
            job.rar = true;
            job.ids = ids;
        }
        if !jobs.iter().any(|queued| queued.archive == job.archive) {
            jobs.push(job);
        }
    }
    jobs
}

/// `true` when every row id is still a completed transfer in the queue.
fn rows_still_complete(ids: &[String], tracks: &[TrackedDownload]) -> bool {
    ids.iter().all(|id| {
        tracks
            .iter()
            .any(|track| &track.item.id == id && track.item.status == "complete")
    })
}

/// `true` when `track` is a row of the RAR set named `set` in `dir_text`.
fn same_rar_set(track: &TrackedDownload, dir_text: &str, set: &str) -> bool {
    track.item.dir.eq_ignore_ascii_case(dir_text)
        && extract::rar_set_name(Path::new(&track.item.filename))
            .is_some_and(|other| other.eq_ignore_ascii_case(set))
}

/// `true` while a part of this RAR set is still downloading in the queue.
/// An old `error` row does not block the set: a retried part can finish while
/// that row stays in the history.
fn rar_set_has_unfinished(first: &Path, tracks: &[TrackedDownload]) -> bool {
    let Some(dir) = first.parent() else {
        return false;
    };
    let Some(set) = extract::rar_set_name(first) else {
        return false;
    };
    let dir_text = dir.to_string_lossy();
    tracks.iter().any(|track| {
        matches!(track.item.status.as_str(), "active" | "waiting" | "paused")
            && same_rar_set(track, &dir_text, &set)
    })
}

/// Rows of the completed volumes of this set: all of them show the unpacking
/// in progress, not only the volume that finished last.
fn rar_set_ids(dir: &Path, first: &Path, tracks: &[TrackedDownload]) -> Vec<String> {
    let Some(set) = extract::rar_set_name(first) else {
        return Vec::new();
    };
    let dir_text = dir.to_string_lossy();
    tracks
        .iter()
        .filter(|track| track.item.status == "complete" && same_rar_set(track, &dir_text, &set))
        .map(|track| track.item.id.clone())
        .collect()
}

/// Identity of the set a queue row belongs to: folder and name without the
/// volume number. `None` for a single archive.
fn rar_set_key(dir: &str, filename: &str) -> Option<String> {
    let set = extract::rar_set_name(Path::new(filename))?;
    Some(format!("{}\u{0}{}", dir.to_lowercase(), set.to_lowercase()))
}

/// Signature of the volume files: a new, removed or changed part gives another
/// signature, so the cached readiness is dropped.
fn rar_parts_signature(first: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    for part in extract::rar_parts(first) {
        part.hash(&mut hasher);
        if let Ok(meta) = fs::metadata(&part) {
            meta.len().hash(&mut hasher);
            if let Ok(modified) = meta.modified() {
                if let Ok(age) = modified.duration_since(std::time::UNIX_EPOCH) {
                    age.as_nanos().hash(&mut hasher);
                }
            }
        }
    }
    hasher.finish()
}

/// Readiness of a set, cached until its files change. The queue state is
/// checked first: it changes without touching the files.
fn rar_set_waiting_cached(
    key: &str,
    first: &Path,
    tracks: &[TrackedDownload],
    cache: &RarReadyCache,
) -> bool {
    if rar_set_has_unfinished(first, tracks) {
        return true;
    }
    let signature = rar_parts_signature(first);
    if let Ok(cache) = cache.lock() {
        if let Some((cached, ready)) = cache.get(key) {
            if *cached == signature {
                return !*ready;
            }
        }
    }
    let ready = extract::rar_set_ready(first);
    if let Ok(mut cache) = cache.lock() {
        cache.insert(key.to_string(), (signature, ready));
    }
    !ready
}

/// Marks the completed volumes of a multi-volume RAR whose set cannot be
/// unpacked yet. The row then says it waits for the other parts instead of
/// showing a bare "Terminé". A volume that is gone was removed after a
/// successful unpacking: it is not waiting for anything.
fn mark_waiting_parts(
    items: &mut [DownloadItem],
    tracks: &[TrackedDownload],
    auto_extract: bool,
    cache: &RarReadyCache,
) {
    if !auto_extract {
        return;
    }

    // One entry per set: the first volume is resolved once, not once per part.
    let mut sets: HashMap<String, PathBuf> = HashMap::new();
    for item in items.iter() {
        if item.status != "complete" || item.extract_error.is_some() {
            continue;
        }
        let archive = Path::new(&item.dir).join(&item.filename);
        if !archive.is_file() {
            continue;
        }
        let Some(key) = rar_set_key(&item.dir, &item.filename) else {
            continue;
        };
        sets.entry(key).or_insert(archive);
    }

    let mut waiting: HashMap<String, bool> = HashMap::new();
    for (key, archive) in sets {
        let Some(first) = extract::rar_first_part(&archive) else {
            continue;
        };
        waiting.insert(
            key.clone(),
            rar_set_waiting_cached(&key, &first, tracks, cache),
        );
    }

    for item in items.iter_mut() {
        if item.status != "complete" || item.extract_error.is_some() {
            continue;
        }
        let Some(key) = rar_set_key(&item.dir, &item.filename) else {
            continue;
        };
        if let Some(value) = waiting.get(&key) {
            item.waiting_for_parts = *value;
        }
    }
}

/// Waiting label the UI poll shows without reading any folder: a part of the
/// set is still downloading in the queue, or the last background read said a
/// volume is missing. The background pass refreshes the cached labels.
fn mark_waiting_fast(
    items: &mut [DownloadItem],
    tracks: &[TrackedDownload],
    known: &HashMap<String, bool>,
) {
    let unfinished: HashSet<String> = tracks
        .iter()
        .filter(|track| matches!(track.item.status.as_str(), "active" | "waiting" | "paused"))
        .filter_map(|track| rar_set_key(&track.item.dir, &track.item.filename))
        .collect();
    for item in items.iter_mut() {
        if item.status != "complete" || item.extract_error.is_some() {
            continue;
        }
        let Some(key) = rar_set_key(&item.dir, &item.filename) else {
            continue;
        };
        item.waiting_for_parts =
            unfinished.contains(&key) || known.get(&key).copied().unwrap_or(false);
    }
}

/// Marks the rows whose RAR is being unpacked right now.
fn mark_extracting(items: &mut [DownloadItem], extracting: &Mutex<HashSet<String>>) {
    let ids = match extracting.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    for item in items {
        item.extracting = ids.contains(&item.id);
    }
}

/// Adds row ids to the set whose RAR is being unpacked right now.
fn insert_extracting(extracting: &Mutex<HashSet<String>>, ids: &[String]) {
    if let Ok(mut set) = extracting.lock() {
        for id in ids {
            set.insert(id.clone());
        }
    }
}

/// Keeps the "dézippage en cours" mark for as long as the unpacking runs,
/// including when it fails or panics.
struct ExtractMark<'a> {
    ids: Vec<String>,
    extracting: &'a Mutex<HashSet<String>>,
}

impl<'a> ExtractMark<'a> {
    fn start(extracting: &'a Mutex<HashSet<String>>, ids: Vec<String>) -> Self {
        insert_extracting(extracting, &ids);
        Self { ids, extracting }
    }
}

impl Drop for ExtractMark<'_> {
    fn drop(&mut self) {
        if let Ok(mut set) = self.extracting.lock() {
            for id in &self.ids {
                set.remove(id);
            }
        }
    }
}

/// Files to remove after a successful extraction: every volume of a RAR set,
/// or the single archive.
fn archive_files(archive: &Path) -> Vec<PathBuf> {
    if extract::rar_first_part(archive).is_some() {
        extract::rar_parts(archive)
    } else {
        vec![archive.to_path_buf()]
    }
}

/// Unpacks the archive into the folder of the transfer, then removes it unless
/// the user asked to keep it. A failure is kept on the row so the UI can show it.
/// Writes the unpacking result on every row of the archive.
fn set_extract_note(tracks: &mut [TrackedDownload], ids: &[String], note: Option<String>) {
    for track in tracks.iter_mut() {
        if ids.contains(&track.item.id) {
            track.item.extract_error = note.clone();
        }
    }
}

fn run_extract(app: &tauri::AppHandle, job: ExtractJob) {
    let state = app.state::<AppState>();
    let _extracting = if job.rar {
        Some(ExtractMark::start(&state.extracting, job.ids.clone()))
    } else {
        None
    };
    let outcome = extract::extract(&job.archive, &job.dir);

    // The row is already complete: whatever went wrong is told on its own line.
    let mut note = outcome
        .as_ref()
        .err()
        .map(|error| format!("Dézippage impossible : {error}"));

    if outcome.is_ok() && !job.keep_archive {
        let mut failure = None;
        for file in archive_files(&job.archive) {
            if let Err(error) = fs::remove_file(&file) {
                failure.get_or_insert(error);
            }
        }
        if let Some(error) = failure {
            note = Some(format!("Archive non supprimée : {error}"));
        }
    }

    if let Ok(mut tracks) = state.tracks.lock() {
        set_extract_note(&mut tracks, &job.ids, note);
    }

    state.persist();
}

fn to_item(item: &StoredItem, gid: &str, speed: u64) -> DownloadItem {
    let eta_seconds = if speed > 0 && item.total_length > item.completed_length {
        Some((item.total_length - item.completed_length) / speed)
    } else {
        None
    };

    DownloadItem {
        id: item.id.clone(),
        gid: gid.to_string(),
        url: item.url.clone(),
        source_url: item.source_url.clone(),
        filename: item.filename.clone(),
        host: item.host.clone(),
        dir: item.dir.clone(),
        status: item.status.clone(),
        total_length: item.total_length,
        completed_length: item.completed_length,
        speed,
        eta_seconds,
        error: item.error.clone(),
        extract_error: item.extract_error.clone(),
        waiting_for_parts: false,
        extracting: false,
        added_at: item.added_at,
        finished_at: item.finished_at,
    }
}

/// Copies an aria2c status into the persisted item.
fn apply_status(item: &mut StoredItem, status: &Aria2Status, now: u64) {
    // aria2c answers 0 bytes for a transfer it added already paused: it has not
    // read the partial file yet. Keep the progress the item already knows.
    if status.status != "paused" || status.completed() != 0 {
        item.total_length = status.total();
        item.completed_length = status.completed();
    }

    item.status = status.status.clone();

    if let Some(path) = status.path() {
        if let Some(name) = Path::new(path).file_name() {
            let name = name.to_string_lossy().to_string();
            if !name.is_empty() {
                item.filename = name;
            }
        }
    }
    if !status.dir.trim().is_empty() {
        item.dir = status.dir.clone();
    }

    match item.status.as_str() {
        "complete" => {
            item.error = None;
            item.finished_at.get_or_insert(now);
            if item.total_length == 0 {
                item.total_length = item.completed_length;
            }
        }
        "error" => {
            item.error = status.error();
            item.finished_at.get_or_insert(now);
        }
        _ => {
            item.error = None;
            // A retried transfer will unpack its new file from scratch.
            item.extract_error = None;
            item.finished_at = None;
        }
    }
}

/// Applies one live status to a stored item. When the transfer just completed
/// and automatic unpacking is on, gives back the archive to unpack. The status
/// write and the check happen together under the queue lock, so one pass only
/// starts the same archive.
fn note_status(
    item: &mut StoredItem,
    status: &Aria2Status,
    now: u64,
    auto_extract: bool,
    keep_archive: bool,
) -> Option<ExtractJob> {
    let was_complete = item.status == "complete";
    apply_status(item, status, now);
    if auto_extract && !was_complete && item.status == "complete" {
        extract_job(item, keep_archive)
    } else {
        None
    }
}

/// Where a tracked transfer stood in one status snapshot.
enum Snapshot<'a> {
    /// aria2c answered with a live status.
    Status(&'a Aria2Status),
    /// aria2c no longer knows this gid.
    Forgotten,
    /// The gid changed after the snapshot was taken (added, retried or put back
    /// by a replay): this pass has nothing to say, the next one reads it.
    NotQueried,
}

/// Applies one snapshot entry to a tracked transfer. Gives back the row for the
/// UI and, when an archive just completed, the unpacking job.
fn apply_live(
    track: &mut TrackedDownload,
    queried: Snapshot<'_>,
    now: u64,
    auto_extract: bool,
    keep_archive: bool,
    replaying: bool,
) -> (DownloadItem, Option<ExtractJob>) {
    match queried {
        Snapshot::Status(status) => {
            let job = note_status(&mut track.item, status, now, auto_extract, keep_archive);
            let item = to_item(&track.item, &track.gid, status.speed());
            (item, job)
        }
        Snapshot::Forgotten => {
            // While a replay runs, aria2c is putting this transfer back: a gid
            // it does not know yet is stale, not lost.
            if !replaying {
                // aria2c forgot this gid (removed outside the app).
                track.gid.clear();
                if !track.item.is_history() {
                    track.item.status = "error".to_string();
                    track.item.error = Some("Transfert perdu par aria2c".to_string());
                    track.item.finished_at = Some(now);
                }
            }
            (to_item(&track.item, &track.gid, 0), None)
        }
        Snapshot::NotQueried => (to_item(&track.item, &track.gid, 0), None),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use super::{
        apply_live, apply_status, archive_files, create_dir_later, decide_ready_jobs, ensure_dir,
        extract_job, file_on_disk, mark_extracting, mark_waiting_fast, mark_waiting_parts,
        merge_replayed, note_status, probe_job, queue_match, refusal, replace_finished,
        same_target, set_extract_note, to_item, ExtractMark, JobProbe, Snapshot,
    };
    use crate::aria2::Aria2Status;
    use crate::state::{ExtractJob, StoredItem, TrackedDownload};

    const TOTAL: u64 = 400 * 1024 * 1024;

    /// A paused transfer as stored in `queue.json`, with known progress.
    fn paused_item(completed: u64) -> StoredItem {
        let mut item = StoredItem::new(
            "http://host/f.bin".to_string(),
            "http://host/f.bin".to_string(),
            "host".to_string(),
            "f.bin".to_string(),
            "/tmp".to_string(),
            Vec::new(),
        );
        item.status = "paused".to_string();
        item.total_length = TOTAL;
        item.completed_length = completed;
        item
    }

    fn status(name: &str, total: u64, completed: u64) -> Aria2Status {
        Aria2Status {
            status: name.to_string(),
            total_length: total.to_string(),
            completed_length: completed.to_string(),
            ..Default::default()
        }
    }

    /// aria2c reads nothing of a transfer it added paused, so it answers 0
    /// bytes: the progress already on disk must survive that answer.
    #[test]
    fn paused_transfer_keeps_its_progress_when_aria2c_answers_zero() {
        let mut item = paused_item(35_897_344);
        apply_status(&mut item, &status("paused", 0, 0), 1_000);

        assert_eq!(item.status, "paused");
        assert_eq!(item.completed_length, 35_897_344);
        assert_eq!(item.total_length, TOTAL);
        assert_eq!(item.finished_at, None);
    }

    /// The rule only covers the 0-byte answer: a real value still wins.
    #[test]
    fn aria2c_values_are_used_when_it_reports_them() {
        let mut paused = paused_item(35_897_344);
        apply_status(&mut paused, &status("paused", TOTAL, 40_000_000), 1_000);
        assert_eq!(paused.completed_length, 40_000_000);

        let mut active = paused_item(35_897_344);
        apply_status(&mut active, &status("active", TOTAL, 50_000_000), 1_000);
        assert_eq!(active.status, "active");
        assert_eq!(active.completed_length, 50_000_000);
    }

    fn tracked(id: &str) -> TrackedDownload {
        let mut item = StoredItem::new(
            "http://host/f.bin".to_string(),
            "http://host/f.bin".to_string(),
            "host".to_string(),
            "f.bin".to_string(),
            "/tmp".to_string(),
            Vec::new(),
        );
        item.id = id.to_string();
        TrackedDownload {
            gid: "old-gid".to_string(),
            item,
        }
    }

    /// Two entries that would write the same file point at one target: the same
    /// link, or the same name, in the same folder.
    #[test]
    fn two_entries_writing_one_file_share_a_target() {
        let mut track = tracked("a");
        track.item.dir = "/tmp/dl".to_string();
        track.item.url = "http://host/f.bin".to_string();
        track.item.filename = "f.bin".to_string();

        assert!(same_target(&track, "/tmp/dl", "http://host/f.bin", "f.bin"));
        assert!(same_target(&track, "/tmp/dl", "http://host/F.BIN", "F.BIN"));
        assert!(same_target(&track, "/tmp/dl", "http://other/f.bin", "f.bin"));

        assert!(!same_target(&track, "/tmp/other", "http://host/f.bin", "f.bin"));
        assert!(!same_target(&track, "/tmp/dl", "http://host/g.bin", "g.bin"));
    }

    /// A new entry for the same file takes the place of the finished row: the
    /// history keeps one line per file, and a running or failed row stays.
    #[test]
    fn a_new_entry_replaces_the_finished_row_of_the_same_file() {
        let mut finished = tracked("old");
        finished.item.dir = "/tmp/dl".to_string();
        finished.item.url = "http://host/f.bin".to_string();
        finished.item.filename = "f.bin".to_string();
        finished.item.status = "complete".to_string();

        let mut elsewhere = tracked("elsewhere");
        elsewhere.item.dir = "/tmp/autre".to_string();
        elsewhere.item.filename = "f.bin".to_string();
        elsewhere.item.status = "complete".to_string();

        let mut running = tracked("running");
        running.item.dir = "/tmp/dl".to_string();
        running.item.filename = "f.bin".to_string();
        running.item.status = "active".to_string();

        let mut queue = vec![finished, elsewhere, running];
        replace_finished(&mut queue, "/tmp/dl", "http://host/f.bin", "f.bin");

        let ids: Vec<&str> = queue.iter().map(|t| t.item.id.as_str()).collect();
        assert_eq!(ids, vec!["elsewhere", "running"]);
    }

    /// An unfinished copy blocks the entry, a finished one only while its file
    /// is still on disk, and an error never blocks.
    #[test]
    fn the_queue_refuses_what_it_already_holds() {
        let mut track = tracked("a");
        track.item.dir = "/tmp/dl".to_string();
        track.item.url = "http://host/f.bin".to_string();
        track.item.filename = "f.bin".to_string();
        let ask = |track: &TrackedDownload, file_on_disk| {
            let (clash, finished) = queue_match(
                std::slice::from_ref(track),
                "/tmp/dl",
                "http://host/f.bin",
                "f.bin",
            );
            refusal(clash, finished, file_on_disk)
        };

        assert_eq!(
            ask(&track, false),
            Some("Ce fichier est déjà dans la file d'attente")
        );

        track.item.status = "complete".to_string();
        assert_eq!(ask(&track, true), Some("Ce fichier est déjà téléchargé"));
        assert_eq!(ask(&track, false), None, "le fichier a été supprimé");

        track.item.status = "error".to_string();
        assert_eq!(ask(&track, true), None, "une erreur se réessaie");
    }

    /// The disk check is only needed for a finished row of the same file: a new
    /// URL or an unfinished copy never waits on the target folder.
    #[test]
    fn only_a_finished_row_needs_the_file_check() {
        let mut track = tracked("a");
        track.item.dir = "/tmp/dl".to_string();
        track.item.url = "http://host/f.bin".to_string();
        track.item.filename = "f.bin".to_string();

        let (clash, finished) = queue_match(
            std::slice::from_ref(&track),
            "/tmp/dl",
            "http://host/f.bin",
            "f.bin",
        );
        assert!(clash.is_some());
        assert!(!finished);

        let (clash, finished) = queue_match(
            std::slice::from_ref(&track),
            "/tmp/dl",
            "http://host/g.bin",
            "g.bin",
        );
        assert!(clash.is_none());
        assert!(!finished);

        track.item.status = "complete".to_string();
        let (clash, finished) = queue_match(
            std::slice::from_ref(&track),
            "/tmp/dl",
            "http://host/f.bin",
            "f.bin",
        );
        assert!(clash.is_none());
        assert!(finished);
    }

    /// A blocked folder operation gives up after the short wait and keeps
    /// running on its thread: the Add action is not held by it.
    #[test]
    fn a_blocked_folder_job_does_not_hold_the_add_action() {
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let started = std::time::Instant::now();
        let result: Option<()> = super::short_wait("test-block", move || {
            let _ = hold.recv();
        });
        assert!(result.is_none());
        assert!(started.elapsed() < std::time::Duration::from_millis(700));
        release.send(()).unwrap();
    }

    /// The folder helpers answer normally when the folder is accessible.
    #[test]
    fn the_add_helpers_answer_on_a_normal_folder() {
        let dir = std::env::temp_dir().join(format!("siphon-add-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.to_string_lossy().to_string();
        ensure_dir(&path).expect("le dossier se crée");
        fs::write(dir.join("f.bin"), b"x").unwrap();
        assert!(file_on_disk(&dir.join("f.bin")));
        assert!(!file_on_disk(&dir.join("absent.bin")));

        let file = dir.join("not-a-dir");
        fs::write(&file, b"x").unwrap();
        let error = ensure_dir(&file.to_string_lossy()).expect_err("un fichier n'est pas un dossier");
        assert!(error.starts_with("Dossier inutilisable"));

        let _ = fs::remove_dir_all(&dir);
    }

    /// Startup and the folder picker create the folder on a background thread:
    /// the folder appears without the caller waiting on it.
    #[test]
    fn a_folder_created_later_appears() {
        let dir = std::env::temp_dir().join(format!("siphon-later-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create_dir_later(&dir.to_string_lossy());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !dir.is_dir() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(dir.is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    /// A replay never empties the queue: it works on a copy, and the results go
    /// back by id. A transfer removed during the replay stays removed.
    #[test]
    fn a_replay_never_empties_the_queue() {
        let mut queue = vec![tracked("a")];

        let mut replayed = tracked("a");
        replayed.gid = "new-gid".to_string();
        replayed.item.status = "waiting".to_string();

        merge_replayed(&mut queue, vec![replayed, tracked("gone")]);

        assert_eq!(queue.len(), 1, "the queue lost its transfer");
        assert_eq!(queue[0].gid, "new-gid");
        assert_eq!(queue[0].item.status, "waiting");
    }

    #[test]
    fn a_completed_archive_gives_one_job() {
        let mut item = paused_item(0);
        item.status = "complete".to_string();
        item.filename = "paquet.ZIP".to_string();
        item.dir = "/tmp/sortie".to_string();

        let job = extract_job(&item, false).expect("une archive donne un travail");
        assert_eq!(job.ids, vec![item.id.clone()]);
        assert!(!job.rar);
        assert_eq!(job.archive, PathBuf::from("/tmp/sortie/paquet.ZIP"));
        assert_eq!(job.dir, PathBuf::from("/tmp/sortie"));
        assert!(!job.keep_archive);

        item.filename = "paquet.rar".to_string();
        let rar = extract_job(&item, true).expect("un .rar donne un travail");
        assert!(rar.rar);
        assert_eq!(rar.ids, vec![item.id.clone()]);

        item.filename = "film.mkv".to_string();
        assert!(extract_job(&item, true).is_none());
    }

    #[test]
    fn a_retried_transfer_forgets_its_extract_error() {
        let mut item = paused_item(0);
        item.status = "complete".to_string();
        item.extract_error = Some("Dézippage impossible : test".to_string());

        apply_status(&mut item, &status("waiting", TOTAL, 0), 2_000);

        assert!(item.extract_error.is_none());
    }

    /// The pass that sees a transfer finish takes the job; a later pass (the UI
    /// poll or the watcher) finds it already complete and does nothing.
    #[test]
    fn a_completion_gives_one_job_only() {
        let mut item = paused_item(0);
        item.status = "active".to_string();
        item.filename = "paquet.zip".to_string();

        let done = status("complete", 100, 100);
        let job = note_status(&mut item, &done, 2_000, true, true)
            .expect("la fin du téléchargement donne un travail");
        assert_eq!(job.ids, vec![item.id.clone()]);
        assert!(!job.rar);
        assert!(job.keep_archive);
        assert_eq!(item.status, "complete");

        assert!(note_status(&mut item, &done, 2_001, true, true).is_none());
    }

    /// Automatic unpacking off: the transfer completes without a job.
    #[test]
    fn no_job_when_automatic_unpacking_is_off() {
        let mut item = paused_item(0);
        item.status = "active".to_string();
        item.filename = "paquet.zip".to_string();

        assert!(note_status(&mut item, &status("complete", 100, 100), 2_000, false, true).is_none());
        assert_eq!(item.status, "complete");
    }

    /// A gid added or retried after the snapshot was taken is absent from it:
    /// the pass leaves that transfer alone instead of calling it lost.
    #[test]
    fn a_gid_missing_from_the_snapshot_is_left_alone() {
        let mut track = tracked("a");
        track.gid = "new-gid".to_string();
        track.item.status = "waiting".to_string();

        let (item, job) = apply_live(&mut track, Snapshot::NotQueried, 2_000, true, true, false);

        assert_eq!(item.status, "waiting");
        assert_eq!(item.gid, "new-gid");
        assert!(item.error.is_none());
        assert_eq!(track.gid, "new-gid");
        assert!(job.is_none());
    }

    /// A gid aria2c no longer knows is lost, unless a replay is putting the
    /// transfers back.
    #[test]
    fn a_forgotten_gid_is_lost_only_outside_a_replay() {
        let mut track = tracked("a");
        track.item.status = "active".to_string();

        let (item, job) = apply_live(&mut track, Snapshot::Forgotten, 2_000, true, true, true);
        assert_eq!(item.status, "active");
        assert!(item.error.is_none());
        assert_eq!(item.gid, "old-gid");
        assert_eq!(track.gid, "old-gid");
        assert!(job.is_none());

        let (item, _) = apply_live(&mut track, Snapshot::Forgotten, 2_001, true, true, false);
        assert_eq!(item.status, "error");
        assert!(item.error.is_some());
        assert!(track.gid.is_empty());
    }

    fn rar_part_item(dir: &Path, filename: &str, status: &str) -> TrackedDownload {
        let mut item = StoredItem::new(
            format!("http://host/{filename}"),
            format!("http://host/{filename}"),
            "host".to_string(),
            filename.to_string(),
            dir.to_string_lossy().to_string(),
            Vec::new(),
        );
        item.status = status.to_string();
        item.finished_at = Some(1);
        TrackedDownload {
            gid: String::new(),
            item,
        }
    }

    /// RAR volumes wait until the whole set is done and on disk, then give one
    /// job only, always started from the first volume.
    #[test]
    fn rar_volumes_wait_for_the_whole_set_and_give_one_job() {
        let dir = std::env::temp_dir().join(format!("siphon-ready-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let part1 = rar_part_item(&dir, "paquet.part1.rar", "complete");
        let mut part2 = rar_part_item(&dir, "paquet.part2.rar", "active");
        let job1 = extract_job(&part1.item, true).expect("partie 1");
        let job2 = extract_job(&part2.item, true).expect("partie 2");
        let first = dir.join("paquet.part1.rar");

        // Part 1 is done but part 2 is still downloading: wait.
        assert!(ready_jobs(vec![job1.clone()], &[part1.clone(), part2.clone()]).is_empty());

        // The queue says both are done, but the second file is missing: wait.
        part2.item.status = "complete".to_string();
        assert!(ready_jobs(vec![job2.clone()], &[part1.clone(), part2.clone()]).is_empty());

        // Both files are on disk. An old `error` row for part 2 must not block
        // the set: a retried part can finish while that row stays.
        fs::write(
            &first,
            include_bytes!("../tests/fixtures/multi/paquet.part1.rar"),
        )
        .unwrap();
        fs::write(
            dir.join("paquet.part2.rar"),
            include_bytes!("../tests/fixtures/multi/paquet.part2.rar"),
        )
        .unwrap();
        let mut failed = part2.clone();
        failed.item.status = "error".to_string();
        let jobs = ready_jobs(vec![job1.clone()], &[part1.clone(), failed]);
        assert_eq!(jobs.len(), 1, "une ancienne erreur ne bloque pas l'ensemble");

        // Both completions in the same pass: one job only, from the first part.
        let jobs = ready_jobs(vec![job1, job2], &[part1.clone(), part2.clone()]);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].archive, first);
        assert_eq!(jobs[0].ids.len(), 2);
        assert!(jobs[0].ids.contains(&part1.item.id));
        assert!(jobs[0].ids.contains(&part2.item.id));

        // A RAR row gets the unpacking state; another format keeps one row for
        // its result but never shows that state.
        let single = rar_part_item(&dir, "paquet.rar", "complete");
        let single_job = extract_job(&single.item, true).expect("rar");
        assert!(single_job.rar);
        assert_eq!(single_job.ids, vec![single.item.id.clone()]);
        let zip = rar_part_item(&dir, "paquet.zip", "complete");
        let zip_job = extract_job(&zip.item, true).expect("zip");
        assert!(!zip_job.rar);
        assert_eq!(zip_job.ids, vec![zip.item.id.clone()]);

        // A job triggered by the second part starts from the first one too.
        let job2 = extract_job(&part2.item, true).expect("partie 2");
        let jobs = ready_jobs(vec![job2], &[part1.clone(), part2.clone()]);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].archive, first);
        assert_eq!(jobs[0].ids.len(), 2);
        assert!(jobs[0].ids.contains(&part1.item.id));
        assert!(jobs[0].ids.contains(&part2.item.id));

        let _ = fs::remove_dir_all(&dir);
    }

    /// Runs the two steps of the background pass on one queue snapshot.
    fn ready_jobs(candidates: Vec<ExtractJob>, tracks: &[TrackedDownload]) -> Vec<ExtractJob> {
        let probes = candidates
            .into_iter()
            .map(|job| {
                let probe = probe_job(&job, tracks);
                (job, probe)
            })
            .collect();
        decide_ready_jobs(probes, tracks)
    }

    /// A row retried or removed while the folder is read must not start its
    /// unpacking: the file may be fetched again.
    #[test]
    fn a_retried_or_removed_row_does_not_start_its_unpacking() {
        let dir = std::env::temp_dir();
        let mut track = rar_part_item(&dir, "paquet.zip", "complete");
        let job = extract_job(&track.item, true).expect("archive");
        let probe = || JobProbe {
            first: None,
            ready: false,
        };

        let kept = decide_ready_jobs(vec![(job.clone(), probe())], &[track.clone()]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].ids, job.ids);

        // Retried while the folder was read: no unpacking of the old file.
        track.item.status = "waiting".to_string();
        assert!(
            decide_ready_jobs(vec![(job.clone(), probe())], &[track.clone()]).is_empty()
        );

        track.item.status = "complete".to_string();
        assert_eq!(
            decide_ready_jobs(vec![(job.clone(), probe())], &[track.clone()]).len(),
            1
        );

        // Removed while the folder was read.
        assert!(decide_ready_jobs(vec![(job, probe())], &[]).is_empty());
    }

    /// A RAR set checks the live queue again when the decision is made: a part
    /// downloading again blocks the set, and the rows written with the result
    /// come from the live queue.
    #[test]
    fn a_rar_set_is_decided_against_the_live_queue() {
        let dir = std::env::temp_dir().join(format!("siphon-decide-{}", std::process::id()));
        let part1 = rar_part_item(&dir, "paquet.part1.rar", "complete");
        let part2 = rar_part_item(&dir, "paquet.part2.rar", "complete");
        let first = dir.join("paquet.part1.rar");
        let job1 = extract_job(&part1.item, true).expect("archive");
        let probe = || JobProbe {
            first: Some(first.clone()),
            ready: true,
        };

        // Both volumes are done: one job from the first volume, for both rows.
        let kept = decide_ready_jobs(
            vec![(job1.clone(), probe())],
            &[part1.clone(), part2.clone()],
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].archive, first);
        assert_eq!(kept[0].ids.len(), 2);
        assert!(kept[0].ids.contains(&part1.item.id));
        assert!(kept[0].ids.contains(&part2.item.id));

        // Part 2 downloads again while the headers are read: wait.
        let mut retried = part2.clone();
        retried.item.status = "active".to_string();
        assert!(
            decide_ready_jobs(vec![(job1.clone(), probe())], &[part1.clone(), retried])
                .is_empty()
        );

        // A row removed meanwhile is not used for the result.
        let kept = decide_ready_jobs(vec![(job1.clone(), probe())], &[part1.clone()]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].ids, vec![part1.item.id.clone()]);

        // The trigger row is gone: no unpacking.
        assert!(decide_ready_jobs(vec![(job1.clone(), probe())], &[]).is_empty());

        // Two jobs of one set still give one job only.
        let job2 = extract_job(&part2.item, true).expect("archive");
        let kept = decide_ready_jobs(
            vec![(job1, probe()), (job2, probe())],
            &[part1.clone(), part2],
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].ids.len(), 2);
    }

    /// The UI poll marks a RAR set as waiting from the queue alone, and uses
    /// the last background label for a set whose volumes are missing: it never
    /// reads a folder.
    #[test]
    fn a_poll_marks_waiting_without_reading_the_folder() {
        let dir = Path::new("/tmp/siphon-poll");
        let part1 = rar_part_item(dir, "paquet.part1.rar", "complete");
        let mut part2 = rar_part_item(dir, "paquet.part2.rar", "active");
        let mut items = vec![to_item(&part1.item, "", 0), to_item(&part2.item, "", 0)];
        let known = HashMap::new();

        // Part 2 is still downloading: waiting, from the queue alone.
        mark_waiting_fast(&mut items, &[part1.clone(), part2.clone()], &known);
        assert!(items[0].waiting_for_parts);
        assert!(!items[1].waiting_for_parts);

        // No part downloading and no cached label: nothing waits.
        part2.item.status = "complete".to_string();
        let mut ready = vec![to_item(&part1.item, "", 0)];
        mark_waiting_fast(&mut ready, &[part1.clone(), part2.clone()], &known);
        assert!(!ready[0].waiting_for_parts);

        // The last background read said the set is missing a volume.
        let key = super::rar_set_key("/tmp/siphon-poll", "paquet.part1.rar").unwrap();
        let known = HashMap::from([(key, true)]);
        let mut waiting = vec![to_item(&part1.item, "", 0)];
        mark_waiting_fast(&mut waiting, &[part1.clone(), part2], &known);
        assert!(waiting[0].waiting_for_parts);

        // A single archive never waits for parts.
        let single = rar_part_item(dir, "paquet.rar", "complete");
        let mut single_items = vec![to_item(&single.item, "", 0)];
        mark_waiting_fast(&mut single_items, &[single], &known);
        assert!(!single_items[0].waiting_for_parts);
    }

    /// The unpacking mark is removed on every path, including a panic.
    #[test]
    fn the_extracting_mark_is_cleared_on_drop() {
        let set = Mutex::new(HashSet::new());
        {
            let _mark = ExtractMark::start(&set, vec!["a".to_string(), "b".to_string()]);
            assert!(set.lock().unwrap().contains("a"));
            assert!(set.lock().unwrap().contains("b"));
        }
        assert!(set.lock().unwrap().is_empty());

        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _mark = ExtractMark::start(&set, vec!["c".to_string()]);
            panic!("boom");
        }));
        std::panic::set_hook(previous);
        assert!(panicked.is_err());
        assert!(set.lock().unwrap().is_empty());
    }

    /// The unpacking result is written on every row of the archive.
    #[test]
    fn an_unpacking_result_is_written_on_every_volume() {
        let dir = std::env::temp_dir();
        let part1 = rar_part_item(&dir, "paquet.part1.rar", "complete");
        let part2 = rar_part_item(&dir, "paquet.part2.rar", "complete");
        let ids = vec![part1.item.id.clone(), part2.item.id.clone()];
        let mut tracks = vec![part1, part2];

        set_extract_note(&mut tracks, &ids, Some("Dézippage impossible : boom".to_string()));
        assert!(tracks.iter().all(|track| track.item.extract_error.is_some()));

        set_extract_note(&mut tracks, &ids, None);
        assert!(tracks.iter().all(|track| track.item.extract_error.is_none()));
    }

    /// A row shows the unpacking in progress while its id is marked.
    #[test]
    fn a_row_shows_the_unpacking_in_progress() {
        let item = rar_part_item(&std::env::temp_dir(), "paquet.rar", "complete");
        let mut items = vec![to_item(&item.item, "", 0)];
        let extracting = Mutex::new(HashSet::from([item.item.id.clone()]));

        mark_extracting(&mut items, &extracting);
        assert!(items[0].extracting);

        extracting.lock().unwrap().clear();
        mark_extracting(&mut items, &extracting);
        assert!(!items[0].extracting);
    }

    /// A completed volume says it waits for the other parts, until the whole
    /// set is on disk. A volume removed after unpacking says nothing.
    #[test]
    fn a_completed_volume_says_it_waits_for_the_other_parts() {
        let dir = std::env::temp_dir().join(format!("siphon-wait-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let cache: Mutex<HashMap<String, (u64, bool)>> = Mutex::new(HashMap::new());
        let part1 = rar_part_item(&dir, "paquet.part1.rar", "complete");
        let mut part2 = rar_part_item(&dir, "paquet.part2.rar", "active");
        let first = dir.join("paquet.part1.rar");
        let second = dir.join("paquet.part2.rar");
        fs::write(
            &first,
            include_bytes!("../tests/fixtures/multi/paquet.part1.rar"),
        )
        .unwrap();

        let mut items = vec![to_item(&part1.item, "", 0), to_item(&part2.item, "", 0)];

        // Part 1 is done, part 2 is still downloading.
        mark_waiting_parts(&mut items, &[part1.clone(), part2.clone()], true, &cache);
        assert!(items[0].waiting_for_parts);
        assert!(!items[1].waiting_for_parts);

        // A queued or paused part blocks the set too.
        for status in ["waiting", "paused"] {
            part2.item.status = status.to_string();
            mark_waiting_parts(&mut items, &[part1.clone(), part2.clone()], true, &cache);
            assert!(items[0].waiting_for_parts, "statut {status}");
        }
        part2.item.status = "active".to_string();

        // Automatic unpacking is off: no message.
        let mut off = vec![to_item(&part1.item, "", 0)];
        mark_waiting_parts(&mut off, &[part1.clone(), part2.clone()], false, &cache);
        assert!(!off[0].waiting_for_parts);

        // Both volumes are on disk: the set is ready, no message. The same row
        // goes from waiting to ready.
        fs::write(
            &first,
            include_bytes!("../tests/fixtures/multi/paquet.part1.rar"),
        )
        .unwrap();
        fs::write(
            &second,
            include_bytes!("../tests/fixtures/multi/paquet.part2.rar"),
        )
        .unwrap();
        part2.item.status = "complete".to_string();
        mark_waiting_parts(&mut items, &[part1.clone(), part2.clone()], true, &cache);
        assert!(!items[0].waiting_for_parts);
        assert!(!items[1].waiting_for_parts);

        // The last volume can finish first: it waits for part 1.
        let mut part1_active = part1.clone();
        part1_active.item.status = "active".to_string();
        let mut part2_done = part2.clone();
        part2_done.item.status = "complete".to_string();
        let mut last = vec![to_item(&part2_done.item, "", 0)];
        mark_waiting_parts(&mut last, &[part1_active, part2_done], true, &cache);
        assert!(last[0].waiting_for_parts);

        // A ready set next to a waiting one keeps its own state.
        let autre1 = rar_part_item(&dir, "autre.part1.rar", "complete");
        let autre2 = rar_part_item(&dir, "autre.part2.rar", "complete");
        fs::write(
            dir.join("autre.part1.rar"),
            include_bytes!("../tests/fixtures/multi/paquet.part1.rar"),
        )
        .unwrap();
        fs::write(
            dir.join("autre.part2.rar"),
            include_bytes!("../tests/fixtures/multi/paquet.part2.rar"),
        )
        .unwrap();
        fs::remove_file(&second).unwrap();
        let mut mixed = vec![to_item(&part1.item, "", 0), to_item(&autre1.item, "", 0)];
        mark_waiting_parts(
            &mut mixed,
            &[part1.clone(), autre1.clone(), autre2],
            true,
            &cache,
        );
        assert!(mixed[0].waiting_for_parts);
        assert!(!mixed[1].waiting_for_parts);

        // Part 1 alone: the second volume is missing, so it waits.
        let mut alone = vec![to_item(&part1.item, "", 0)];
        mark_waiting_parts(&mut alone, &[part1.clone()], true, &cache);
        assert!(alone[0].waiting_for_parts);

        // After a successful unpacking with keepArchive off, the volumes are
        // gone: the row must not claim it waits for them.
        fs::remove_file(&first).unwrap();
        let mut gone = vec![to_item(&part1.item, "", 0)];
        mark_waiting_parts(&mut gone, &[part1.clone()], true, &cache);
        assert!(!gone[0].waiting_for_parts);

        // A single archive never waits for parts.
        let single = rar_part_item(&dir, "paquet.rar", "complete");
        fs::write(dir.join("paquet.rar"), b"x").unwrap();
        let mut single_items = vec![to_item(&single.item, "", 0)];
        mark_waiting_parts(&mut single_items, &[single], true, &cache);
        assert!(!single_items[0].waiting_for_parts);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_volume_is_removed_with_the_archive() {
        let dir = std::env::temp_dir().join(format!("siphon-remove-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let first = dir.join("paquet.part1.rar");
        let second = dir.join("paquet.part2.rar");
        fs::write(
            &first,
            include_bytes!("../tests/fixtures/multi/paquet.part1.rar"),
        )
        .unwrap();
        fs::write(
            &second,
            include_bytes!("../tests/fixtures/multi/paquet.part2.rar"),
        )
        .unwrap();

        let files = archive_files(&first);
        assert_eq!(files, vec![first.clone(), second.clone()]);
        for file in files {
            fs::remove_file(file).unwrap();
        }
        assert!(!first.exists() && !second.exists());

        // A single archive is removed on its own.
        let single = dir.join("paquet.rar");
        fs::write(&single, b"x").unwrap();
        assert_eq!(archive_files(&single), vec![single]);

        let _ = fs::remove_dir_all(&dir);
    }
}
