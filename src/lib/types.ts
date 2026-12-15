/** Types mirroring the Rust models (serde camelCase). */

export type DownloadStatus =
  | "active"
  | "waiting"
  | "paused"
  | "complete"
  | "error"
  | "removed";

export interface DownloadItem {
  /** Stable identity, survives a restart. */
  id: string;
  /** aria2c id, empty for history entries. */
  gid: string;
  /** Url given to aria2c (after resolution). */
  url: string;
  /** Url the user copied. */
  sourceUrl: string;
  filename: string;
  host: string;
  dir: string;
  status: DownloadStatus;
  totalLength: number;
  completedLength: number;
  speed: number;
  etaSeconds: number | null;
  error: string | null;
  /** Why the automatic unpacking failed, when it did. */
  extractError: string | null;
  /** A completed RAR volume whose set still waits for other parts. */
  waitingForParts: boolean;
  /** The automatic unpacking of this RAR is running. */
  extracting: boolean;
  addedAt: number;
  finishedAt: number | null;
}

export interface DownloadsSnapshot {
  items: DownloadItem[];
  downloadSpeed: number;
  active: number;
  waiting: number;
  stopped: number;
}

export interface DaemonStatus {
  running: boolean;
  port: number;
  error: string | null;
  logPath: string;
  restartsExhausted: boolean;
}

export interface AddOutcome {
  url: string;
  gid: string | null;
  filename: string | null;
  error: string | null;
}

export interface CapturedLink {
  url: string;
  filename: string;
  host: string;
}

export interface Settings {
  downloadDir: string;
  clipboardWatcher: boolean;
  /** Unpack a completed archive into the folder of the transfer. */
  autoExtract: boolean;
  /** Keep the archive once it is unpacked. */
  keepArchive: boolean;
  engine: DownloadEngineConfig;
}

/** aria2c speed profile, persisted in settings.json. */
export interface DownloadEngineConfig {
  maxConnectionPerServer: number;
  split: number;
  minSplitSize: string;
  maxConcurrentDownloads: number;
  fileAllocation: string;
  diskCache: string;
  enableHttpPipelining: boolean;
  enableHttpKeepAlive: boolean;
  /** `"0"` = no cap, otherwise a size spec such as `"12M"`. */
  maxOverallDownloadLimit: string;
  /** `"0"` = no cap, otherwise a size spec such as `"12M"`. */
  maxDownloadLimit: string;
  continueDownload: boolean;
  connectTimeout: number;
  timeout: number;
  maxTries: number;
  retryWait: number;
}

/** Live engine counters, used by the header. */
export interface GlobalStats {
  downloadSpeed: number;
  uploadSpeed: number;
  active: number;
  waiting: number;
  stopped: number;
}

/** A link waiting for validation in the collector. */
export interface CollectorItem extends CapturedLink {
  id: string;
  selected: boolean;
}
