//! Spawns and supervises the local `aria2c` JSON-RPC daemon.

use std::fs::File;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rand::{distr::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use crate::models::DaemonStatus;

/// How long we wait for the RPC port to accept connections after spawning.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(8);

/// How many times the watchdog brings a dead engine back before it gives up.
const MAX_AUTO_RESTARTS: u32 = 3;

/// A restarted engine that lived this long is healthy: the attempt counter goes
/// back to zero, so one crash a month never uses up the budget.
const RESTART_RESET_AFTER: Duration = Duration::from_secs(60);

/// What to say when no `aria2c` was found. The bundled file has a different
/// name and a different origin on each system, so the hint follows the system.
fn missing_binary_message() -> String {
    let name = if cfg!(windows) {
        "aria2c-x86_64-pc-windows-msvc.exe"
    } else if cfg!(target_arch = "aarch64") {
        "aria2c-aarch64-apple-darwin"
    } else {
        "aria2c-x86_64-apple-darwin"
    };

    message_for(cfg!(windows), name)
}

/// The text for one system. Kept apart from the system test above so a test can
/// read the Windows text on macOS and the macOS text on Windows.
fn message_for(windows: bool, name: &str) -> String {
    if windows {
        format!(
            "aria2c introuvable. L'installateur le place à côté de Siphon.exe ; \
             sinon, copiez `aria2c.exe` dans ce dossier. Pour construire l'app \
             vous-même, placez `{name}` dans src-tauri/binaries/ (voir README)."
        )
    } else {
        format!(
            "aria2c introuvable. Placez `{name}` dans src-tauri/binaries/ \
             (voir README), ou installez-le avec `brew install aria2`. Le script \
             scripts/build-aria2.sh le produit."
        )
    }
}

/// Speed profile of the aria2c engine: a fast default tuned for a multi-gigabit
/// fibre line and an NVMe SSD. It is persisted in `settings.json` and edited
/// from the Settings page.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadEngineConfig {
    /// Connections to a single server (`-x`).
    pub max_connection_per_server: u16,
    /// Segments per file (`-s`).
    pub split: u16,
    /// Smallest segment; aria2c never splits below twice this size.
    pub min_split_size: String,
    /// Downloads running at the same time (`-j`).
    pub max_concurrent_downloads: u16,
    /// `none` on APFS: no preallocation, so the transfer starts at once.
    pub file_allocation: String,
    /// RAM buffer in front of the disk writes.
    pub disk_cache: String,
    pub enable_http_pipelining: bool,
    pub enable_http_keep_alive: bool,
    /// `0` = no bandwidth cap.
    pub max_overall_download_limit: String,
    /// `0` = no per-transfer cap.
    pub max_download_limit: String,
    /// Resume interrupted transfers automatically.
    pub continue_download: bool,
    pub connect_timeout: u16,
    pub timeout: u16,
    pub max_tries: u16,
    pub retry_wait: u16,
}

impl Default for DownloadEngineConfig {
    fn default() -> Self {
        Self {
            max_connection_per_server: 16,
            split: 16,
            min_split_size: "1M".to_string(),
            max_concurrent_downloads: 5,
            file_allocation: "none".to_string(),
            disk_cache: "64M".to_string(),
            enable_http_pipelining: true,
            enable_http_keep_alive: true,
            max_overall_download_limit: "0".to_string(),
            max_download_limit: "0".to_string(),
            continue_download: true,
            connect_timeout: 10,
            timeout: 15,
            max_tries: 5,
            retry_wait: 2,
        }
    }
}

fn bool_str(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// Parses an aria2 size spec (`"0"`, `"128M"`, `"1G"`, or plain bytes).
fn parse_size(raw: &str) -> Option<u64> {
    let text = raw.trim();
    let last = text.chars().last()?;
    let (digits, multiplier) = match last {
        'k' | 'K' => (&text[..text.len() - 1], 1024),
        'm' | 'M' => (&text[..text.len() - 1], 1024 * 1024),
        'g' | 'G' => (&text[..text.len() - 1], 1024 * 1024 * 1024),
        _ => (text, 1),
    };
    digits.trim().parse::<u64>().ok().map(|value| value * multiplier)
}

/// Byte count back to the compact spec used by the profile (`"0"`, `"1M"`).
fn human_size(bytes: u64) -> String {
    const K: u64 = 1024;
    const M: u64 = 1024 * K;
    const G: u64 = 1024 * M;
    if bytes == 0 {
        "0".to_string()
    } else if bytes % G == 0 {
        format!("{}G", bytes / G)
    } else if bytes % M == 0 {
        format!("{}M", bytes / M)
    } else if bytes % K == 0 {
        format!("{}K", bytes / K)
    } else {
        bytes.to_string()
    }
}

impl DownloadEngineConfig {
    /// Reads what the running engine really uses, from an
    /// `aria2.getGlobalOption` result. aria2c answers with byte counts and
    /// `"true"`/`"false"` flags; the result is normalized like the profile.
    pub fn from_global_option(options: &Value) -> Result<Self, String> {
        let map = options
            .as_object()
            .ok_or_else(|| "Réponse de aria2c illisible.".to_string())?;

        let text = |key: &str| {
            map.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let number = |key: &str| -> Result<u16, String> {
            text(key)
                .parse::<u16>()
                .map_err(|_| format!("Option aria2c illisible : {key}"))
        };
        let size = |key: &str| -> Result<String, String> {
            text(key)
                .parse::<u64>()
                .map(human_size)
                .map_err(|_| format!("Option aria2c illisible : {key}"))
        };
        let flag = |key: &str| text(key) == "true";

        Ok(Self {
            max_connection_per_server: number("max-connection-per-server")?,
            split: number("split")?,
            min_split_size: size("min-split-size")?,
            max_concurrent_downloads: number("max-concurrent-downloads")?,
            file_allocation: text("file-allocation"),
            disk_cache: size("disk-cache")?,
            enable_http_pipelining: flag("enable-http-pipelining"),
            enable_http_keep_alive: flag("enable-http-keep-alive"),
            max_overall_download_limit: size("max-overall-download-limit")?,
            max_download_limit: size("max-download-limit")?,
            continue_download: flag("continue"),
            connect_timeout: number("connect-timeout")?,
            timeout: number("timeout")?,
            max_tries: number("max-tries")?,
            retry_wait: number("retry-wait")?,
        })
    }

    /// Rejects values aria2c would refuse, with a French message for the UI.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=16).contains(&self.max_connection_per_server) {
            return Err("Les connexions par serveur doivent être entre 1 et 16.".to_string());
        }
        if !(1..=16).contains(&self.split) {
            return Err("Le nombre de segments doit être entre 1 et 16.".to_string());
        }
        if !(1..=16).contains(&self.max_concurrent_downloads) {
            return Err(
                "Les téléchargements simultanés doivent être entre 1 et 16.".to_string(),
            );
        }

        let min_split = parse_size(&self.min_split_size)
            .ok_or_else(|| "Taille de segment invalide.".to_string())?;
        if !(1024 * 1024..=1024 * 1024 * 1024).contains(&min_split) {
            return Err("La taille d'un segment doit être entre 1 Mo et 1 Go.".to_string());
        }
        for (label, spec) in [
            ("du cache disque", &self.disk_cache),
            ("de la limite globale", &self.max_overall_download_limit),
            ("de la limite par fichier", &self.max_download_limit),
        ] {
            if parse_size(spec).is_none() {
                return Err(format!("La valeur {label} est invalide."));
            }
        }

        if !(1..=600).contains(&self.connect_timeout) {
            return Err("Le délai de connexion doit être entre 1 et 600 secondes.".to_string());
        }
        if !(1..=600).contains(&self.timeout) {
            return Err("Le délai d'inactivité doit être entre 1 et 600 secondes.".to_string());
        }
        if !(1..=100).contains(&self.max_tries) {
            return Err("Les tentatives doivent être entre 1 et 100.".to_string());
        }
        if self.retry_wait > 600 {
            return Err(
                "L'attente entre deux tentatives doit être au maximum de 600 secondes.".to_string(),
            );
        }
        if !matches!(
            self.file_allocation.as_str(),
            "none" | "prealloc" | "trunc" | "falloc"
        ) {
            return Err("Allocation de fichier invalide.".to_string());
        }
        Ok(())
    }

    /// The profile as (aria2 option name, value) pairs. The command line and
    /// the RPC payload share this list, so they cannot drift apart.
    fn options(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "max-connection-per-server",
                self.max_connection_per_server.to_string(),
            ),
            ("split", self.split.to_string()),
            ("min-split-size", self.min_split_size.clone()),
            (
                "max-concurrent-downloads",
                self.max_concurrent_downloads.to_string(),
            ),
            ("file-allocation", self.file_allocation.clone()),
            ("disk-cache", self.disk_cache.clone()),
            (
                "enable-http-pipelining",
                bool_str(self.enable_http_pipelining).to_string(),
            ),
            (
                "enable-http-keep-alive",
                bool_str(self.enable_http_keep_alive).to_string(),
            ),
            (
                "max-overall-download-limit",
                self.max_overall_download_limit.clone(),
            ),
            ("max-download-limit", self.max_download_limit.clone()),
            ("continue", bool_str(self.continue_download).to_string()),
            ("connect-timeout", self.connect_timeout.to_string()),
            ("timeout", self.timeout.to_string()),
            ("max-tries", self.max_tries.to_string()),
            ("retry-wait", self.retry_wait.to_string()),
        ]
    }

    /// Command line arguments for the child process.
    pub fn to_args(&self) -> Vec<String> {
        self.options()
            .into_iter()
            .map(|(key, value)| format!("--{key}={value}"))
            .collect()
    }

    /// Same profile as a `aria2.changeGlobalOption` payload. aria2c accepts
    /// these keys at runtime; the startup-only ones (`disk-cache`) keep their
    /// launch value.
    pub fn to_global_options(&self) -> Value {
        Value::Object(
            self.options()
                .into_iter()
                .map(|(key, value)| (key.to_string(), Value::String(value)))
                .collect(),
        )
    }
}

struct Inner {
    child: Option<Child>,
    port: u16,
    secret: String,
    binary: Option<PathBuf>,
    log_path: PathBuf,
    error: Option<String>,
    /// Automatic restarts used since the engine was last healthy.
    auto_restarts: u32,
    /// When the last automatic restart succeeded, to reset the counter later.
    restarted_at: Option<Instant>,
    /// `false` once the app quits: the watchdog must not relaunch anything.
    supervised: bool,
}

pub struct Aria2Daemon {
    inner: Mutex<Inner>,
}

impl Aria2Daemon {
    /// Starts `aria2c` on a free loopback port with a random RPC secret.
    ///
    /// Never panics: if the binary is missing or refuses to start, the error is
    /// reported through [`DaemonStatus`], and RPC calls fail gracefully.
    pub fn spawn(
        binary: Option<PathBuf>,
        data_dir: &Path,
        download_dir: &str,
        engine: &DownloadEngineConfig,
    ) -> Self {
        let mut inner = Inner {
            child: None,
            port: free_port().unwrap_or(6800),
            secret: random_secret(),
            binary,
            log_path: data_dir.join("aria2.log"),
            error: None,
            auto_restarts: 0,
            restarted_at: None,
            supervised: true,
        };

        if inner.binary.is_none() {
            inner.error = Some(missing_binary_message());
        } else {
            // A launch failure is reported through `status()`.
            let _ = start_locked(&mut inner, engine, download_dir);
        }

        Self {
            inner: Mutex::new(inner),
        }
    }

    /// Restarts aria2c with the given profile. The port and the RPC secret are
    /// kept, so the existing client stays valid and only the gids of the queue
    /// have to be replayed.
    pub fn restart(
        &self,
        engine: &DownloadEngineConfig,
        download_dir: &str,
    ) -> Result<(), String> {
        let mut inner = self.lock();

        // A manual restart starts the automatic budget from zero.
        inner.auto_restarts = 0;
        inner.restarted_at = None;

        stop_locked(&mut inner);
        start_locked(&mut inner, engine, download_dir)
    }

    pub fn port(&self) -> u16 {
        self.lock().port
    }

    pub fn secret(&self) -> String {
        self.lock().secret.clone()
    }

    /// Reads the child process and reaps it when it is gone, so `running` is the
    /// truth of the moment. No RPC call: the UI polls this.
    pub fn status(&self) -> DaemonStatus {
        let mut inner = self.lock();
        let running = engine_is_running(&mut inner);

        DaemonStatus {
            running,
            port: inner.port,
            error: inner.error.clone(),
            log_path: inner.log_path.display().to_string(),
            // A spent budget means no relaunch will come: the banner has to say
            // it, and not look like an ordinary crash.
            restarts_exhausted: !running && inner.auto_restarts >= MAX_AUTO_RESTARTS,
        }
    }

    /// One watchdog pass. A dead engine is relaunched on the same port and with
    /// the same secret, so the existing client keeps working. The profile and
    /// the folder come from the caller: the settings saved by the app, not the
    /// ones of the first launch. The restart budget is shared by every pass and
    /// refilled once a restart has stayed up for a while.
    ///
    /// Returns `true` only when the engine was relaunched: the caller then has
    /// to give the queue back to the new process.
    pub fn supervise(&self, engine: &DownloadEngineConfig, download_dir: &str) -> bool {
        let mut inner = self.lock();
        if !inner.supervised {
            return false;
        }

        if engine_is_running(&mut inner) {
            if inner
                .restarted_at
                .is_some_and(|at| at.elapsed() >= RESTART_RESET_AFTER)
            {
                inner.auto_restarts = 0;
                inner.restarted_at = None;
            }
            return false;
        }

        if inner.auto_restarts >= MAX_AUTO_RESTARTS {
            return false;
        }

        inner.auto_restarts += 1;
        if start_locked(&mut inner, engine, download_dir).is_err() {
            return false;
        }
        inner.restarted_at = Some(Instant::now());
        true
    }

    /// Stops the child process for good: the watchdog leaves it down. Used when
    /// the app quits and by the tests.
    pub fn shutdown(&self) {
        let mut inner = self.lock();
        inner.supervised = false;
        stop_locked(&mut inner);
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

/// SIGTERM first (aria2c flushes its control file), SIGKILL if it does not exit
/// in time.
fn stop_locked(inner: &mut Inner) {
    let Some(child) = inner.child.as_mut() else {
        return;
    };

    #[cfg(unix)]
    {
        // Safe: the pid comes from a live Child we own.
        unsafe {
            libc::kill(child.id() as i32, libc::SIGTERM);
        }
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break,
        }
    }

    let _ = child.kill();
    let _ = child.wait();
    inner.child = None;
}

impl Drop for Aria2Daemon {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Arguments shared by the first start and by a restart.
fn engine_args(
    port: u16,
    secret: &str,
    download_dir: &str,
    engine: &DownloadEngineConfig,
) -> Vec<String> {
    let mut args = vec![
        "--enable-rpc".to_string(),
        "--rpc-listen-all=false".to_string(),
        format!("--rpc-listen-port={port}"),
        format!("--rpc-secret={secret}"),
        format!("--dir={download_dir}"),
        "--summary-interval=0".to_string(),
        "--console-log-level=notice".to_string(),
        "--auto-save-interval=30".to_string(),
    ];
    // Throughput profile (connections, splits, cache, timeouts, no cap).
    args.extend(engine.to_args());
    args
}

/// Checks the child process and reaps it when it is gone. Returns `true` while
/// it runs, and also when its state cannot be read: a doubtful process must not
/// trigger a second aria2c.
fn engine_is_running(inner: &mut Inner) -> bool {
    let Some(child) = inner.child.as_mut() else {
        return false;
    };

    match child.try_wait() {
        Ok(None) => true,
        Ok(Some(status)) => {
            inner.child = None;
            inner.error = Some(format!(
                "aria2c s'est arrêté ({status}). Journal : {}",
                inner.log_path.display()
            ));
            false
        }
        Err(err) => {
            inner.error = Some(format!("État de aria2c inconnu : {err}"));
            true
        }
    }
}

/// Launches the engine with the given profile and folder, on the same port and
/// with the same secret, and reports the launch error, if any.
fn start_locked(
    inner: &mut Inner,
    engine: &DownloadEngineConfig,
    download_dir: &str,
) -> Result<(), String> {
    let Some(binary) = inner.binary.clone() else {
        return Err(missing_binary_message());
    };

    let args = engine_args(inner.port, &inner.secret, download_dir, engine);
    launch(inner, &binary, &args);
    match inner.error.clone() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Starts the child process and waits for its RPC port.
fn launch(inner: &mut Inner, binary: &Path, args: &[String]) {
    let mut command = Command::new(binary);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // Windows would open a console window for aria2c, which is a console
    // program. The app is a GUI: keep it hidden.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    // Engine logs go to a file so the UI can point at something useful.
    if let Ok(file) = File::create(&inner.log_path) {
        if let Ok(err) = file.try_clone() {
            command.stdout(Stdio::from(file));
            command.stderr(Stdio::from(err));
        }
    }

    match command.spawn() {
        Ok(child) => {
            inner.child = Some(child);
            inner.error = if wait_for_port(inner.port, STARTUP_TIMEOUT) {
                None
            } else {
                Some(format!(
                    "aria2c ne répond pas sur le port {}. Journal : {}",
                    inner.port,
                    inner.log_path.display()
                ))
            };
        }
        Err(err) => {
            inner.error = Some(format!(
                "Impossible de lancer {} : {err}",
                binary.display()
            ));
        }
    }
}

/// Ask the OS for an unused loopback port.
fn free_port() -> Option<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    drop(listener);
    Some(port)
}

fn random_secret() -> String {
    let secret: String = rand::rng()
        .sample_iter(&Alphanumeric)
        .take(32)
        .map(char::from)
        .collect();
    secret
}

fn wait_for_port(port: u16, timeout: Duration) -> bool {
    let addr = ([127, 0, 0, 1], port).into();
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    false
}

/// Finds `aria2c`, in this order:
/// 1. `SIPHON_ARIA2C` environment variable,
/// 2. the sidecar next to the app binary (bundled by Tauri),
/// 3. `src-tauri/binaries/aria2c-<triple>` during development,
/// 4. the system `PATH` (`brew install aria2` on macOS, `aria2c.exe` next to
///    `Siphon.exe` on Windows).
pub fn locate_binary() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("SIPHON_ARIA2C") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["aria2c", "aria2c.exe"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    let dev_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries");
    if let Ok(entries) = std::fs::read_dir(&dev_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("aria2c") {
                continue;
            }
            // The folder holds one sidecar per system: a Windows build cannot
            // run here, and the reverse.
            if name.ends_with(".exe") != cfg!(windows) {
                continue;
            }
            return Some(path);
        }
    }

    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(if cfg!(windows) { "aria2c.exe" } else { "aria2c" });
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        locate_binary, missing_binary_message, Aria2Daemon, DownloadEngineConfig,
        MAX_AUTO_RESTARTS,
    };

    /// The Windows text must not send the user to Homebrew, and the macOS text
    /// must not talk about `Siphon.exe`. Both are checked here, whatever the
    /// machine running the tests.
    #[test]
    fn each_system_gets_its_own_message() {
        let windows = super::message_for(true, "aria2c-x86_64-pc-windows-msvc.exe");
        assert!(windows.contains("Siphon.exe"));
        assert!(windows.contains("aria2c-x86_64-pc-windows-msvc.exe"));
        assert!(!windows.contains("brew"), "Homebrew n'existe pas sous Windows");
        assert!(!windows.contains("apple-darwin"));

        let mac = super::message_for(false, "aria2c-aarch64-apple-darwin");
        assert!(mac.contains("src-tauri/binaries/"));
        assert!(mac.contains("brew install aria2"));
        assert!(!mac.contains("Siphon.exe"));
        assert!(!mac.contains("pc-windows-msvc"));
    }

    /// The message the app really shows names the sidecar of this system.
    #[test]
    fn the_running_message_names_the_sidecar_of_this_system() {
        let message = missing_binary_message();
        if cfg!(windows) {
            assert!(message.contains("aria2c-x86_64-pc-windows-msvc.exe"));
        } else if cfg!(target_arch = "aarch64") {
            assert!(message.contains("aria2c-aarch64-apple-darwin"));
        } else {
            assert!(message.contains("aria2c-x86_64-apple-darwin"));
        }
    }

    /// The default profile is the contract: these flags must reach the process.
    #[test]
    fn default_profile_passes_the_fast_flags() {
        let args = DownloadEngineConfig::default().to_args();
        for expected in [
            "--max-connection-per-server=16",
            "--split=16",
            "--min-split-size=1M",
            "--max-concurrent-downloads=5",
            "--file-allocation=none",
            "--disk-cache=64M",
            "--enable-http-pipelining=true",
            "--enable-http-keep-alive=true",
            "--max-overall-download-limit=0",
            "--max-download-limit=0",
            "--continue=true",
            "--connect-timeout=10",
            "--timeout=15",
            "--max-tries=5",
            "--retry-wait=2",
        ] {
            assert!(
                args.iter().any(|arg| arg == expected),
                "missing argument {expected}"
            );
        }
    }

    #[test]
    fn out_of_range_values_are_rejected() {
        let mut connections = DownloadEngineConfig::default();
        connections.max_connection_per_server = 0;
        assert!(connections.validate().is_err());

        let mut tries = DownloadEngineConfig::default();
        tries.max_tries = 0;
        assert!(tries.validate().is_err());

        let mut segment = DownloadEngineConfig::default();
        segment.min_split_size = "512K".to_string();
        assert!(segment.validate().is_err());
    }

    #[test]
    fn live_values_are_read_from_the_rpc_payload() {
        // Shape of an `aria2.getGlobalOption` answer: bytes and "true"/"false".
        let payload = serde_json::json!({
            "max-connection-per-server": "16",
            "split": "16",
            "min-split-size": "1048576",
            "max-concurrent-downloads": "5",
            "file-allocation": "none",
            "disk-cache": "67108864",
            "enable-http-pipelining": "true",
            "enable-http-keep-alive": "true",
            "max-overall-download-limit": "0",
            "max-download-limit": "0",
            "continue": "true",
            "connect-timeout": "10",
            "timeout": "15",
            "max-tries": "5",
            "retry-wait": "2"
        });

        let live = DownloadEngineConfig::from_global_option(&payload).expect("parse");
        assert_eq!(live, DownloadEngineConfig::default());
    }

    #[test]
    fn profile_survives_a_json_round_trip() {
        let profile = DownloadEngineConfig::default();
        let raw = serde_json::to_string(&profile).expect("serialize");
        assert!(raw.contains("\"maxConnectionPerServer\":16"));

        let back: DownloadEngineConfig = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(back, profile);

        // Partial file (old settings.json) falls back to the defaults.
        let partial: DownloadEngineConfig =
            serde_json::from_str("{\"split\":8}").expect("deserialize partial");
        assert_eq!(partial.split, 8);
        assert_eq!(partial.min_split_size, "1M");
    }

    /// A restart keeps the RPC port and the secret, so a client built before
    /// the restart still drives the new process.
    #[tokio::test]
    async fn restart_keeps_the_port_and_the_secret() {
        use crate::aria2::client::Aria2Rpc;

        let Some(binary) = locate_binary() else {
            eprintln!("aria2c sidecar absent: test skipped");
            return;
        };

        let dir = std::env::temp_dir().join(format!("siphon-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let download_dir = dir.to_str().unwrap().to_string();
        let engine = DownloadEngineConfig::default();

        let daemon = Aria2Daemon::spawn(Some(binary), &dir, &download_dir, &engine);
        let port = daemon.port();
        let secret = daemon.secret();
        let rpc = Aria2Rpc::new(port, secret.clone());
        assert!(
            rpc.global_stat().await.is_ok(),
            "client cannot reach aria2c"
        );

        daemon.restart(&engine, &download_dir).expect("restart");

        assert_eq!(daemon.port(), port);
        assert_eq!(daemon.secret(), secret);
        rpc.global_stat()
            .await
            .expect("the same client must reach the new aria2c");
        assert!(daemon.status().running);

        daemon.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Waits for a killed engine to be reaped. `try_wait` caches its answer, so
    /// the status is still there when the supervisor looks.
    #[cfg(unix)]
    fn kill_engine(daemon: &Aria2Daemon) {
        let pid = daemon.lock().child.as_ref().expect("aria2c child").id();
        // Safe: the pid comes from a live Child we own.
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }

        for _ in 0..100 {
            let exited = daemon
                .lock()
                .child
                .as_mut()
                .and_then(|child| child.try_wait().ok())
                .flatten()
                .is_some();
            if exited {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("aria2c did not die");
    }

    /// A crashed engine is brought back by the watchdog alone, on the same port
    /// with the same secret, so the client built before the crash still works.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_dead_engine_is_restarted_automatically() {
        use crate::aria2::client::Aria2Rpc;

        let Some(binary) = locate_binary() else {
            eprintln!("aria2c sidecar absent: test skipped");
            return;
        };

        let dir = std::env::temp_dir().join(format!("siphon-watchdog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let download_dir = dir.to_str().unwrap().to_string();

        let daemon = Aria2Daemon::spawn(
            Some(binary),
            &dir,
            &download_dir,
            &DownloadEngineConfig::default(),
        );
        let port = daemon.port();
        let secret = daemon.secret();
        let rpc = Aria2Rpc::new(port, secret.clone());
        assert!(
            rpc.global_stat().await.is_ok(),
            "client cannot reach aria2c"
        );

        kill_engine(&daemon);
        assert!(
            daemon.supervise(&DownloadEngineConfig::default(), &download_dir),
            "the watchdog must relaunch aria2c"
        );

        assert_eq!(daemon.port(), port);
        assert_eq!(daemon.secret(), secret);
        rpc.global_stat()
            .await
            .expect("the same client must reach the new aria2c");
        assert!(
            !daemon.supervise(&DownloadEngineConfig::default(), &download_dir),
            "a live engine needs no restart"
        );

        daemon.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A spent restart budget is reported: the banner must not let the user wait
    /// for a relaunch that will not come. A manual restart fills it again.
    #[cfg(unix)]
    #[test]
    fn an_exhausted_watchdog_is_reported() {
        let Some(binary) = locate_binary() else {
            eprintln!("aria2c sidecar absent: test skipped");
            return;
        };

        let dir = std::env::temp_dir().join(format!("siphon-budget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let download_dir = dir.to_str().unwrap().to_string();
        let engine = DownloadEngineConfig::default();

        let daemon = Aria2Daemon::spawn(Some(binary), &dir, &download_dir, &engine);

        for round in 1..=MAX_AUTO_RESTARTS {
            kill_engine(&daemon);
            assert!(
                daemon.supervise(&engine, &download_dir),
                "restart {round} must happen"
            );
            assert!(!daemon.status().restarts_exhausted);
        }

        kill_engine(&daemon);
        assert!(
            !daemon.supervise(&engine, &download_dir),
            "the budget is spent"
        );
        let status = daemon.status();
        assert!(!status.running);
        assert!(
            status.restarts_exhausted,
            "the banner must say that Siphon gave up"
        );

        // "Redémarrer le moteur" fills the budget again.
        daemon.restart(&engine, &download_dir).expect("restart");
        let status = daemon.status();
        assert!(status.running);
        assert!(!status.restarts_exhausted);

        daemon.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An automatic restart takes the profile and the folder it is given, so a
    /// setting changed since the first launch is applied.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_automatic_restart_uses_the_given_profile() {
        use crate::aria2::client::Aria2Rpc;

        let Some(binary) = locate_binary() else {
            eprintln!("aria2c sidecar absent: test skipped");
            return;
        };

        let dir = std::env::temp_dir().join(format!("siphon-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let download_dir = dir.to_str().unwrap().to_string();

        let daemon = Aria2Daemon::spawn(
            Some(binary),
            &dir,
            &download_dir,
            &DownloadEngineConfig::default(),
        );
        let rpc = Aria2Rpc::new(daemon.port(), daemon.secret());

        let mut saved = DownloadEngineConfig::default();
        saved.max_concurrent_downloads = 2;
        saved.split = 4;

        kill_engine(&daemon);
        assert!(
            daemon.supervise(&saved, &download_dir),
            "the watchdog must relaunch aria2c"
        );

        let options = rpc.global_option().await.expect("global options");
        assert_eq!(options["max-concurrent-downloads"], "2");
        assert_eq!(options["split"], "4");

        daemon.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The budget is bounded: after `MAX_AUTO_RESTARTS` the watchdog gives up
    /// instead of spawning aria2c in a loop.
    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_restarts_are_bounded() {
        let Some(binary) = locate_binary() else {
            eprintln!("aria2c sidecar absent: test skipped");
            return;
        };

        let dir = std::env::temp_dir().join(format!("siphon-budget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let download_dir = dir.to_str().unwrap().to_string();

        let daemon = Aria2Daemon::spawn(
            Some(binary),
            &dir,
            &download_dir,
            &DownloadEngineConfig::default(),
        );

        for _ in 0..MAX_AUTO_RESTARTS {
            kill_engine(&daemon);
            assert!(
                daemon.supervise(&DownloadEngineConfig::default(), &download_dir),
                "restart {MAX_AUTO_RESTARTS} expected"
            );
        }

        kill_engine(&daemon);
        assert!(
            !daemon.supervise(&DownloadEngineConfig::default(), &download_dir),
            "the budget must stop the restarts"
        );

        daemon.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn global_options_carry_the_same_profile() {
        let options = DownloadEngineConfig::default().to_global_options();
        assert_eq!(options["split"], "16");
        assert_eq!(options["max-concurrent-downloads"], "5");
        assert_eq!(options["max-connection-per-server"], "16");
        assert_eq!(options["disk-cache"], "64M");
        assert_eq!(options["enable-http-keep-alive"], "true");
        assert_eq!(options["retry-wait"], "2");
    }
}
