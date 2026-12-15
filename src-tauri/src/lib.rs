mod aria2;
mod clipboard;
mod commands;
mod extract;
mod models;
mod resolver;
mod state;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::Duration;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::Manager;

use crate::aria2::{locate_binary, Aria2Daemon, Aria2Rpc};
use crate::clipboard::ClipboardWatcher;
use crate::resolver::ResolverRegistry;
use crate::state::{load_queue, AppState, ReplayGate, ReplayMark, Settings, TrackedDownload};

/// How often the watchdog looks at the engine process.
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(2);

/// How often the background watch reads the transfers of the engine.
const DOWNLOAD_WATCH_INTERVAL: Duration = Duration::from_secs(1);

/// Runs `pass` on its own thread every `interval`. The thread ends with the app.
fn spawn_every<F>(name: &str, interval: Duration, handle: tauri::AppHandle, pass: F)
where
    F: Fn(tauri::AppHandle, &AppState) + Send + 'static,
{
    let _ = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || loop {
            std::thread::sleep(interval);

            let Some(state) = handle.try_state::<AppState>() else {
                continue;
            };
            pass(handle.clone(), &state);
        });
}

/// Reads the transfers on its own, without the UI: an archive that finishes
/// while the window is hidden or minimized is still unpacked.
fn spawn_download_watcher(handle: tauri::AppHandle) {
    spawn_every(
        "siphon-download-watcher",
        DOWNLOAD_WATCH_INTERVAL,
        handle,
        |handle, state| {
            // The engine may be down or restarting: the next pass tries again.
            let _ = tauri::async_runtime::block_on(commands::sync_downloads(&handle, state));
        },
    );
}

/// Brings a dead `aria2c` back and gives the queue to the new process, so the
/// transfers resume without a click. The restart budget belongs to the daemon.
fn spawn_engine_watchdog(handle: tauri::AppHandle) {
    spawn_every(
        "siphon-engine-watchdog",
        WATCHDOG_INTERVAL,
        handle,
        |_handle, state| {
            // Same critical section as a manual restart: a relaunch and the
            // replay that follows it never overlap with another one.
            tauri::async_runtime::block_on(state.replay_gate.alone(async {
                // The saved settings drive the relaunch, so a profile changed
                // since the first launch is applied.
                let (engine, download_dir) = state.launch_profile();
                // Marked before the swap: the new engine does not know the old
                // gids yet, and a pass must not take them for lost.
                let _replaying = ReplayMark::start(&state.replaying);
                if state.daemon.supervise(&engine, &download_dir) {
                    commands::replay_tracks(state).await;
                }
            }));
        },
    );
}

/// Tray icon. The window can be hidden, so the tray is the way back in, and on
/// Windows it holds the only Quit: closing the window keeps the app alive.
fn build_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Ouvrir Siphon", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quitter", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;

    let mut tray = TrayIconBuilder::new()
        .tooltip("Siphon")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // First, so the second launch is turned away before the rest of the
        // setup runs: two instances would start two engines and write the same
        // queue.json. The instance already running keeps the work; it shows its
        // window instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_daemon_status,
            commands::get_global_stats,
            commands::get_settings,
            commands::get_active_engine_config,
            commands::restart_engine,
            commands::update_engine_config,
            commands::reset_engine_config,
            commands::set_download_dir,
            commands::set_clipboard_watcher,
            commands::set_extract_options,
            commands::add_urls,
            commands::pause_download,
            commands::resume_download,
            commands::remove_download,
            commands::retry_download,
            commands::get_downloads_status,
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Closing the window keeps the app (and its downloads) alive.
                // The tray brings it back; on macOS the Dock icon works too.
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .setup(|app| {
            let handle = app.handle().clone();

            // --- Data + download directories -------------------------------
            let data_dir = handle
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| PathBuf::from(".siphon"));
            let _ = fs::create_dir_all(&data_dir);

            let settings_path = data_dir.join("settings.json");
            let fallback_dir = handle
                .path()
                .download_dir()
                .unwrap_or_else(|_| data_dir.clone())
                .join("Siphon");

            let settings = Settings::load(&settings_path, &fallback_dir);
            // The folder is created on its own thread: a macOS permission
            // prompt for the download folder must not hold the app start.
            commands::create_dir_later(&settings.download_dir);

            // --- aria2c daemon (RPC on a free loopback port) ----------------
            // Speed profile persisted in settings.json (defaults on first run),
            // also replayed on the live daemon below so the settings are
            // guaranteed even for a restored session.
            let engine = settings.engine.clone();
            let binary = locate_binary();
            let daemon = Aria2Daemon::spawn(binary, &data_dir, &settings.download_dir, &engine);
            let rpc = Aria2Rpc::new(daemon.port(), daemon.secret());
            let _ = tauri::async_runtime::block_on(
                rpc.change_global_option(engine.to_global_options()),
            );

            // --- Restore the queue and the history -------------------------
            let queue_path = data_dir.join("queue.json");
            let mut tracks: Vec<TrackedDownload> = load_queue(&queue_path)
                .into_iter()
                .map(|item| TrackedDownload {
                    gid: String::new(),
                    item,
                })
                .collect();
            // Unfinished transfers go back to aria2c; paused ones stay paused.
            tauri::async_runtime::block_on(commands::replay_queue(&rpc, &mut tracks));

            // --- Clipboard watcher ----------------------------------------
            let watcher = ClipboardWatcher::start(handle.clone(), settings.clipboard_watcher);

            app.manage(AppState {
                daemon,
                rpc,
                settings: Mutex::new(settings),
                settings_path,
                tracks: Mutex::new(tracks),
                queue_path,
                last_saved: Mutex::new(String::new()),
                rar_ready_cache: Mutex::new(HashMap::new()),
                pending_extracts: Mutex::new(Vec::new()),
                rar_waiting_cache: Mutex::new(HashMap::new()),
                extracting: Mutex::new(HashSet::new()),
                watcher,
                resolvers: ResolverRegistry::with_defaults(),
                replay_gate: ReplayGate::new(),
                replaying: AtomicBool::new(false),
                data_dir,
            });

            spawn_engine_watchdog(handle.clone());
            spawn_download_watcher(handle.clone());
            build_tray(&handle)?;

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("échec du démarrage de Siphon")
        .run(|handle, event| match event {
            // The child process must never outlive the app. `shutdown` also
            // switches the watchdog off, so it cannot relaunch aria2c meanwhile.
            tauri::RunEvent::Exit => {
                if let Some(state) = handle.try_state::<AppState>() {
                    // A clean exit makes aria2c flush its control files: the
                    // only way to keep progress on Windows, which has no SIGTERM.
                    let _ = tauri::async_runtime::block_on(state.rpc.shutdown());
                    state.daemon.shutdown();
                }
            }
            // Dock icon click after the window was hidden.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => show_main_window(handle),
            _ => {}
        });
}
