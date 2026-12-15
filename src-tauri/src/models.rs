//! Data transfer objects shared with the React frontend.
//! Every struct is serialized in camelCase so the TypeScript types line up 1:1.

use serde::Serialize;

/// A single transfer as shown in the "Téléchargements" tab.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    /// Stable identity, survives a restart (downloads are persisted).
    pub id: String,
    /// aria2c gid. Empty for history entries, which aria2c no longer tracks.
    pub gid: String,
    /// Url given to aria2c (after resolution).
    pub url: String,
    /// Url the user copied.
    pub source_url: String,
    pub filename: String,
    pub host: String,
    pub dir: String,
    /// active | waiting | paused | complete | error
    pub status: String,
    pub total_length: u64,
    pub completed_length: u64,
    pub speed: u64,
    pub eta_seconds: Option<u64>,
    pub error: Option<String>,
    /// Reason the automatic unpacking failed, when it did.
    pub extract_error: Option<String>,
    /// `true` for a completed volume of a multi-volume RAR whose set is not
    /// ready to unpack yet: the row says it waits for the other parts.
    pub waiting_for_parts: bool,
    /// `true` while the automatic unpacking of this RAR is running.
    pub extracting: bool,
    pub added_at: u64,
    pub finished_at: Option<u64>,
}

/// One polling snapshot: the tracked queue plus global engine counters.
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsSnapshot {
    pub items: Vec<DownloadItem>,
    pub download_speed: u64,
    pub active: u32,
    pub waiting: u32,
    pub stopped: u32,
}

/// Live engine counters, polled by the header (`get_global_stats`).
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct GlobalStats {
    pub download_speed: u64,
    pub upload_speed: u64,
    pub active: u32,
    pub waiting: u32,
    pub stopped: u32,
}

/// Health of the local aria2c daemon.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DaemonStatus {
    pub running: bool,
    pub port: u16,
    /// Human readable reason when the daemon is not usable.
    pub error: Option<String>,
    pub log_path: String,
    /// `true` when the watchdog spent its restart budget: the engine stays down
    /// until the user acts.
    pub restarts_exhausted: bool,
}

/// Per-URL result of `add_urls`, so the UI can show partial failures.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AddOutcome {
    pub url: String,
    pub gid: Option<String>,
    pub filename: Option<String>,
    pub error: Option<String>,
}

/// A link found in the clipboard.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CapturedLink {
    pub url: String,
    pub filename: String,
    pub host: String,
}
