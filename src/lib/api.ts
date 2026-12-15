import { invoke } from "@tauri-apps/api/core";
import type {
  AddOutcome,
  DaemonStatus,
  DownloadEngineConfig,
  DownloadsSnapshot,
  GlobalStats,
  Settings,
} from "./types";

/** Thin typed wrapper around the Rust commands. */
export const api = {
  daemonStatus: () => invoke<DaemonStatus>("get_daemon_status"),
  globalStats: () => invoke<GlobalStats>("get_global_stats"),
  getSettings: () => invoke<Settings>("get_settings"),
  activeEngineConfig: () => invoke<DownloadEngineConfig>("get_active_engine_config"),
  restartEngine: () => invoke<void>("restart_engine"),
  updateEngineConfig: (config: DownloadEngineConfig) =>
    invoke<DownloadEngineConfig>("update_engine_config", { config }),
  resetEngineConfig: () => invoke<DownloadEngineConfig>("reset_engine_config"),
  setDownloadDir: (path: string) => invoke<Settings>("set_download_dir", { path }),
  setClipboardWatcher: (enabled: boolean) =>
    invoke<Settings>("set_clipboard_watcher", { enabled }),
  setExtractOptions: (auto: boolean, keepArchive: boolean) =>
    invoke<Settings>("set_extract_options", { auto, keepArchive }),
  addUrls: (urls: string[], dir?: string | null) =>
    invoke<AddOutcome[]>("add_urls", { urls, dir: dir ?? null }),
  downloadsStatus: () => invoke<DownloadsSnapshot>("get_downloads_status"),
  pause: (id: string) => invoke<void>("pause_download", { id }),
  resume: (id: string) => invoke<void>("resume_download", { id }),
  remove: (id: string) => invoke<void>("remove_download", { id }),
  retry: (id: string) => invoke<void>("retry_download", { id }),
};
