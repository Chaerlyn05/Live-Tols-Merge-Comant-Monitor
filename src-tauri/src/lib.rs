mod config;
mod diag_log;
mod providers;
mod selftest;
mod state;

use config::{apply_saved_window_geometry, load_config};
use providers::{
    tiktok::TikTokProvider, youtube::YouTubeProvider, ChatMessage, ChatProvider, ConnectionStatus,
    IdDeduplicator, ProviderStatusUpdate, TikTokViewerSnapshot,
};
use state::{
    adjust_font_size, apply_lock_state, apply_visibility_state, emit_tiktok_viewers,
    record_window_position, record_window_size, save_current_config, schedule_config_save,
    set_font_size_value, set_opacity_value, set_tiktok_status, set_viewer_font_size_value,
    set_youtube_status, stop_all_providers, stop_tiktok_provider, stop_youtube_provider,
    sync_viewer_panel_geometry, toggle_lock_state, toggle_visibility_state,
    update_settings_draft_values, AppState, OverlayStateSnapshot,
};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{
    menu::{MenuBuilder, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tokio::sync::mpsc;

const BATCH_INTERVAL_MS: u64 = 100; // Maksimal ~10 update/detik
const MAX_BATCH_SIZE: usize = 50;
const CONFIG_SAVE_DEBOUNCE_MS: u64 = 350;

#[tauri::command]
fn get_state(state: tauri::State<'_, AppState>) -> Result<OverlayStateSnapshot, String> {
    let inner = state.inner.lock().map_err(|e| e.to_string())?;
    Ok(inner.snapshot())
}

#[tauri::command]
fn toggle_lock(app: AppHandle) -> Result<OverlayStateSnapshot, String> {
    toggle_lock_state(&app)
}

#[tauri::command]
fn set_opacity(app: AppHandle, opacity: u8) -> Result<OverlayStateSnapshot, String> {
    set_opacity_value(&app, opacity)
}

#[tauri::command]
fn set_font_size(app: AppHandle, font_size: u8) -> Result<OverlayStateSnapshot, String> {
    set_font_size_value(&app, font_size)
}

#[tauri::command]
fn set_viewer_font_size(app: AppHandle, font_size: u8) -> Result<OverlayStateSnapshot, String> {
    set_viewer_font_size_value(&app, font_size)
}

#[tauri::command]
fn update_settings_draft(
    app: AppHandle,
    tiktok_username: String,
    youtube_input: String,
    show_gifts: bool,
    show_joins: bool,
    show_shares: bool,
    show_viewer_panel: bool,
) -> Result<OverlayStateSnapshot, String> {
    update_settings_draft_values(
        &app,
        tiktok_username,
        youtube_input,
        show_gifts,
        show_joins,
        show_shares,
        show_viewer_panel,
    )
}

#[tauri::command]
fn connect_tiktok(
    app: AppHandle,
    username: String,
    show_gifts: Option<bool>,
    show_joins: Option<bool>,
    show_shares: Option<bool>,
) -> Result<OverlayStateSnapshot, String> {
    let clean_username = username.trim().trim_start_matches('@').to_string();

    // Cegah Connect ganda ketika proses koneksi sudah berjalan atau sedang terhubung
    {
        let state = app.state::<AppState>();
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        if matches!(
            inner.tiktok_status,
            ConnectionStatus::Connecting | ConnectionStatus::Connected
        ) {
            return Err("Koneksi TikTok sedang berjalan.".to_string());
        }
    }

    if clean_username.is_empty() {
        let msg = "Username TikTok tidak boleh kosong.".to_string();
        let _ = set_tiktok_status(&app, ConnectionStatus::Error, Some(msg.clone()));
        return Err(msg);
    }

    if clean_username.chars().any(char::is_whitespace) {
        let msg = format!(
            "Username '@{clean_username}' tidak valid (tidak boleh mengandung spasi)."
        );
        let _ = set_tiktok_status(&app, ConnectionStatus::Error, Some(msg.clone()));
        return Err(msg);
    }

    stop_tiktok_provider(&app);

    let (chat_tx, show_gifts_atomic, show_joins_atomic, show_shares_atomic) = {
        let state = app.state::<AppState>();
        if let Some(gifts) = show_gifts {
            state.show_gifts_atomic.store(gifts, Ordering::Relaxed);
        }
        if let Some(joins) = show_joins {
            state.show_joins_atomic.store(joins, Ordering::Relaxed);
        }
        if let Some(shares) = show_shares {
            state.show_shares_atomic.store(shares, Ordering::Relaxed);
        }

        {
            let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
            inner.tiktok_username = clean_username.clone();
            if let Some(gifts) = show_gifts {
                inner.show_gifts = gifts;
            }
            if let Some(joins) = show_joins {
                inner.show_joins = joins;
            }
            if let Some(shares) = show_shares {
                inner.show_shares = shares;
            }
            inner.tiktok_status = ConnectionStatus::Connecting;
            inner.tiktok_status_message = Some(format!("Menghubungkan ke @{clean_username}..."));
        }

        let chat_tx = state
            .chat_tx
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .ok_or_else(|| "Channel pesan belum siap.".to_string())?;

        (
            chat_tx,
            state.show_gifts_atomic.clone(),
            state.show_joins_atomic.clone(),
            state.show_shares_atomic.clone(),
        )
    };

    let snapshot = sync_viewer_panel_geometry(&app)?;
    state::emit_state(&app, &snapshot);
    emit_tiktok_viewers(&app, &TikTokViewerSnapshot::default());
    schedule_config_save(&app);

    let (status_tx, mut status_rx) = mpsc::unbounded_channel::<ProviderStatusUpdate>();
    let app_for_status = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(update) = status_rx.recv().await {
            let _ = set_tiktok_status(&app_for_status, update.status, update.message);
        }
    });

    let (viewer_tx, mut viewer_rx) = mpsc::unbounded_channel::<TikTokViewerSnapshot>();
    let app_for_viewers = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(viewer_snap) = viewer_rx.recv().await {
            emit_tiktok_viewers(&app_for_viewers, &viewer_snap);
        }
    });

    let provider = TikTokProvider::new(
        clean_username,
        show_gifts_atomic,
        show_joins_atomic,
        show_shares_atomic,
        status_tx,
        viewer_tx,
    );
    let handle = tauri::async_runtime::spawn(async move {
        if let Err(err) = provider.run(chat_tx).await {
            eprintln!("TikTokProvider error: {err}");
        }
    });

    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.tiktok_task.lock() {
        *guard = Some(handle);
    };

    Ok(snapshot)
}

#[tauri::command]
fn disconnect_tiktok(app: AppHandle) -> Result<OverlayStateSnapshot, String> {
    stop_tiktok_provider(&app);
    diag_log::record_connection_event("disconnected", 0, "UserDisconnect", "stopped by user");
    diag_log::push_log_line("[INFO][tiktok_provider] Koneksi TikTok dihentikan oleh pengguna.");
    set_tiktok_status(
        &app,
        ConnectionStatus::Disconnected,
        Some("Terputus.".to_string()),
    )
}

#[tauri::command]
fn open_log_folder(app: AppHandle) -> Result<(), String> {
    // Path selalu ditentukan di sisi Rust (tanpa input frontend -> tidak ada risiko path traversal)
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Direktori konfigurasi tidak tersedia: {e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Gagal menyiapkan folder log: {e}"))?;

    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("Gagal membuka folder log: {e}"))?;
        return Ok(());
    }

    #[cfg(not(windows))]
    {
        let _ = dir;
        Err("Membuka folder log hanya didukung di Windows.".to_string())
    }
}

#[tauri::command]
fn connect_youtube(
    app: AppHandle,
    input: String,
    show_gifts: Option<bool>,
) -> Result<OverlayStateSnapshot, String> {
    let clean_input = input.trim().to_string();

    if clean_input.is_empty() {
        let msg = "Input YouTube tidak boleh kosong.".to_string();
        let _ = set_youtube_status(&app, ConnectionStatus::Error, Some(msg.clone()));
        return Err(msg);
    }

    stop_youtube_provider(&app);

    let (chat_tx, show_gifts_atomic) = {
        let state = app.state::<AppState>();
        if let Some(gifts) = show_gifts {
            state.show_gifts_atomic.store(gifts, Ordering::Relaxed);
        }

        {
            let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
            inner.youtube_input = clean_input.clone();
            if let Some(gifts) = show_gifts {
                inner.show_gifts = gifts;
            }
            inner.youtube_status = ConnectionStatus::Connecting;
            inner.youtube_status_message = Some(format!("Menghubungkan ke YouTube ({clean_input})..."));
        }

        let chat_tx = state
            .chat_tx
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .ok_or_else(|| "Channel pesan belum siap.".to_string())?;

        (chat_tx, state.show_gifts_atomic.clone())
    };

    let snapshot = sync_viewer_panel_geometry(&app)?;
    state::emit_state(&app, &snapshot);
    schedule_config_save(&app);

    let (status_tx, mut status_rx) = mpsc::unbounded_channel::<ProviderStatusUpdate>();
    let app_for_status = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(update) = status_rx.recv().await {
            let _ = set_youtube_status(&app_for_status, update.status, update.message);
        }
    });

    let provider = YouTubeProvider::new(clean_input, show_gifts_atomic, status_tx);
    let handle = tauri::async_runtime::spawn(async move {
        if let Err(err) = provider.run(chat_tx).await {
            eprintln!("YouTubeProvider error: {err}");
        }
    });

    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.youtube_task.lock() {
        *guard = Some(handle);
    };

    Ok(snapshot)
}

#[tauri::command]
fn disconnect_youtube(app: AppHandle) -> Result<OverlayStateSnapshot, String> {
    stop_youtube_provider(&app);
    diag_log::push_log_line("[INFO][youtube_provider] Koneksi YouTube dihentikan oleh pengguna.");
    set_youtube_status(
        &app,
        ConnectionStatus::Disconnected,
        Some("Terputus.".to_string()),
    )
}

#[tauri::command]
fn close_window(app: AppHandle, window: tauri::Window) -> Result<(), String> {
    stop_all_providers(&app);
    save_current_config(&app);
    window.close().map_err(|e| e.to_string())
}

fn spawn_config_saver(app: &tauri::App) {
    let state = app.state::<AppState>();
    let notify = state.config_save_notify.clone();
    let app_handle = app.handle().clone();

    tauri::async_runtime::spawn(async move {
        loop {
            notify.notified().await;
            // Debounce agar drag slider/window tidak menulis disk terlalu sering
            tokio::time::sleep(Duration::from_millis(CONFIG_SAVE_DEBOUNCE_MS)).await;
            save_current_config(&app_handle);
        }
    });
}

fn spawn_chat_batch_emitter(app: &tauri::App) -> Result<(), String> {
    let (tx, mut rx) = mpsc::channel::<ChatMessage>(256);
    {
        let state = app.state::<AppState>();
        let mut guard = state.chat_tx.lock().map_err(|e| e.to_string())?;
        *guard = Some(tx);
    }

    let app_handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let mut dedup = IdDeduplicator::new(1000);
        let mut batch: Vec<ChatMessage> = Vec::with_capacity(MAX_BATCH_SIZE);

        loop {
            // Tidur total saat channel kosong (~0% CPU saat idle)
            let Some(first) = rx.recv().await else {
                break;
            };

            if dedup.insert(format!("{:?}:{}", first.platform, first.id)) {
                batch.push(first);
            }

            let deadline =
                tokio::time::Instant::now() + Duration::from_millis(BATCH_INTERVAL_MS);
            while batch.len() < MAX_BATCH_SIZE {
                match tokio::time::timeout_at(deadline, rx.recv()).await {
                    Ok(Some(msg)) => {
                        if dedup.insert(format!("{:?}:{}", msg.platform, msg.id)) {
                            batch.push(msg);
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }

            if !batch.is_empty() {
                let _ = app_handle.emit("chat-batch", &batch);
                batch.clear();
            }
        }
    });

    Ok(())
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let lock_item = MenuItem::with_id(app, "lock_toggle", "Kunci", true, None::<&str>)?;
    let visibility_item =
        MenuItem::with_id(app, "visibility_toggle", "Sembunyikan", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "open_settings", "Pengaturan", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Keluar", true, None::<&str>)?;

    let menu = MenuBuilder::new(app)
        .item(&lock_item)
        .item(&visibility_item)
        .item(&settings_item)
        .separator()
        .item(&quit_item)
        .build()?;

    {
        let state = app.state::<AppState>();
        if let Ok(mut guard) = state.lock_menu_item.lock() {
            *guard = Some(lock_item);
        }
        if let Ok(mut guard) = state.visibility_menu_item.lock() {
            *guard = Some(visibility_item);
        };
    }

    let mut tray_builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("Live Chat Monitor")
        .show_menu_on_left_click(true)
        .on_menu_event(|app_handle, event| match event.id().as_ref() {
            "lock_toggle" => {
                let _ = toggle_lock_state(app_handle);
            }
            "visibility_toggle" => {
                let _ = toggle_visibility_state(app_handle);
            }
            "open_settings" => {
                let _ = apply_visibility_state(app_handle, true);
                let _ = apply_lock_state(app_handle, false);
                let _ = app_handle.emit("open-settings", ());
            }
            "quit" => {
                stop_all_providers(app_handle);
                save_current_config(app_handle);
                app_handle.exit(0);
            }
            _ => {}
        });

    if let Some(icon) = app.default_window_icon() {
        tray_builder = tray_builder.icon(icon.clone());
    }

    tray_builder.build(app)?;
    Ok(())
}

fn setup_shortcuts(app: &tauri::App) -> tauri::Result<()> {
    let mods = Some(Modifiers::CONTROL | Modifiers::SHIFT);
    let lock_shortcut = Shortcut::new(mods, Code::KeyL);
    let font_up_equal = Shortcut::new(mods, Code::Equal);
    let font_up_numpad = Shortcut::new(mods, Code::NumpadAdd);
    let font_down_minus = Shortcut::new(mods, Code::Minus);
    let font_down_numpad = Shortcut::new(mods, Code::NumpadSubtract);

    app.handle().plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(move |app_handle, shortcut, event| {
                if event.state() != ShortcutState::Pressed {
                    return;
                }
                if shortcut == &lock_shortcut {
                    let _ = toggle_lock_state(app_handle);
                } else if shortcut == &font_up_equal || shortcut == &font_up_numpad {
                    let _ = adjust_font_size(app_handle, 1);
                } else if shortcut == &font_down_minus || shortcut == &font_down_numpad {
                    let _ = adjust_font_size(app_handle, -1);
                }
            })
            .build(),
    )?;

    let gs = app.global_shortcut();
    for shortcut in [
        lock_shortcut,
        font_up_equal,
        font_up_numpad,
        font_down_minus,
        font_down_numpad,
    ] {
        if let Err(err) = gs.register(shortcut) {
            eprintln!("Warning: gagal mendaftarkan global shortcut {shortcut:?}: {err}");
        }
    }

    Ok(())
}

fn is_demo_mode_enabled() -> bool {
    std::env::args().any(|arg| arg == "--demo")
        || matches!(
            std::env::var("LIVE_CHAT_DEMO").ok().as_deref(),
            Some("1") | Some("true") | Some("TRUE")
        )
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if let Some(exit_code) = selftest::run_if_requested() {
        std::process::exit(exit_code);
    }

    let demo_mode = is_demo_mode_enabled();

    tauri::Builder::default()
        .manage(AppState::new(demo_mode))
        .on_window_event(|window, event| match event {
            WindowEvent::Moved(pos) => {
                record_window_position(window.app_handle(), pos.x, pos.y);
            }
            WindowEvent::Resized(size) => {
                record_window_size(window.app_handle(), size.width, size.height);
            }
            WindowEvent::CloseRequested { .. } => {
                stop_all_providers(window.app_handle());
                save_current_config(window.app_handle());
            }
            _ => {}
        })
        .setup(|app| {
            diag_log::init(app.handle());

            let cfg = load_config(app.handle());
            {
                let state = app.state::<AppState>();
                state.show_gifts_atomic.store(cfg.show_gifts, Ordering::Relaxed);
                state.show_joins_atomic.store(cfg.show_joins, Ordering::Relaxed);
                state.show_shares_atomic.store(cfg.show_shares, Ordering::Relaxed);
                if let Ok(mut inner) = state.inner.lock() {
                    inner.apply_config(&cfg);
                };
            }

            spawn_chat_batch_emitter(app).map_err(std::io::Error::other)?;
            spawn_config_saver(app);
            setup_tray(app)?;
            #[cfg(desktop)]
            setup_shortcuts(app)?;

            if let Some(window) = app.get_webview_window("main") {
                apply_saved_window_geometry(&window, &cfg);
            }
            let _ = apply_lock_state(app.handle(), cfg.locked);
            let _ = sync_viewer_panel_geometry(app.handle());

            {
                let state = app.state::<AppState>();
                state.config_ready.store(true, Ordering::Relaxed);
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            toggle_lock,
            set_opacity,
            set_font_size,
            set_viewer_font_size,
            update_settings_draft,
            connect_tiktok,
            disconnect_tiktok,
            connect_youtube,
            disconnect_youtube,
            open_log_folder,
            close_window
        ])
        .run(tauri::generate_context!())
        .expect("error while running Live Chat Monitor");
}
