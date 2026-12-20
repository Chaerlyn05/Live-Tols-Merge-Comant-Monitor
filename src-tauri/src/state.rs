use crate::config::{
    clamp_window_rect_for_window, save_config, AppConfig, DEFAULT_WINDOW_HEIGHT,
    DEFAULT_WINDOW_WIDTH, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
};
use crate::diag_log;
use crate::providers::{ChatMessage, ConnectionStatus, TikTokViewerSnapshot};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tauri::{
    async_runtime::JoinHandle, menu::MenuItem, AppHandle, Emitter, LogicalSize, Manager,
    PhysicalPosition, PhysicalSize, WebviewWindow, Wry,
};
use tokio::sync::{mpsc, Notify};

pub const MIN_FONT_SIZE: u8 = 10;
pub const MAX_FONT_SIZE: u8 = 28;
pub const DEFAULT_FONT_SIZE: u8 = 14;
pub const MIN_VIEWER_FONT_SIZE: u8 = 9;
pub const MAX_VIEWER_FONT_SIZE: u8 = 20;
pub const DEFAULT_VIEWER_FONT_SIZE: u8 = 11;
pub const MIN_OPACITY: u8 = 30;
pub const MAX_OPACITY: u8 = 100;
pub const DEFAULT_OPACITY: u8 = 78;
/// Lebar logis panel penonton TikTok (156px panel + 6px jarak ke kolom chat).
pub const VIEWER_PANEL_LOGICAL_WIDTH: f64 = 162.0;
const PROGRAMMATIC_GEOMETRY_GUARD_MS: u64 = 280;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayStateSnapshot {
    pub locked: bool,
    pub visible: bool,
    pub font_size: u8,
    pub viewer_font_size: u8,
    pub opacity: u8,
    pub tiktok_username: String,
    pub youtube_input: String,
    pub show_gifts: bool,
    pub show_joins: bool,
    pub show_shares: bool,
    pub show_viewer_panel: bool,
    pub viewer_panel_active: bool,
    pub demo_mode: bool,
    pub connection_log_path: Option<String>,
    pub tiktok_status: ConnectionStatus,
    pub tiktok_status_message: Option<String>,
    pub youtube_status: ConnectionStatus,
    pub youtube_status_message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InnerState {
    pub locked: bool,
    pub visible: bool,
    pub font_size: u8,
    pub viewer_font_size: u8,
    pub opacity: u8,
    pub tiktok_username: String,
    pub youtube_input: String,
    pub show_gifts: bool,
    pub show_joins: bool,
    pub show_shares: bool,
    pub show_viewer_panel: bool,
    pub viewer_panel_active: bool,
    pub panel_applied_extra_width: u32,
    pub panel_applied_x_shift: i32,
    pub programmatic_geometry_until: Option<Instant>,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub window_width: u32,
    pub window_height: u32,
    pub demo_mode: bool,
    pub tiktok_status: ConnectionStatus,
    pub tiktok_status_message: Option<String>,
    pub youtube_status: ConnectionStatus,
    pub youtube_status_message: Option<String>,
}

impl Default for InnerState {
    fn default() -> Self {
        Self {
            locked: false,
            visible: true,
            font_size: DEFAULT_FONT_SIZE,
            viewer_font_size: DEFAULT_VIEWER_FONT_SIZE,
            opacity: DEFAULT_OPACITY,
            tiktok_username: String::new(),
            youtube_input: String::new(),
            show_gifts: false,
            show_joins: true,
            show_shares: true,
            show_viewer_panel: true,
            viewer_panel_active: false,
            panel_applied_extra_width: 0,
            panel_applied_x_shift: 0,
            programmatic_geometry_until: None,
            window_x: None,
            window_y: None,
            window_width: DEFAULT_WINDOW_WIDTH,
            window_height: DEFAULT_WINDOW_HEIGHT,
            demo_mode: false,
            tiktok_status: ConnectionStatus::Disconnected,
            tiktok_status_message: None,
            youtube_status: ConnectionStatus::Disconnected,
            youtube_status_message: None,
        }
    }
}

impl InnerState {
    pub fn desired_viewer_panel_active(&self) -> bool {
        if !self.show_viewer_panel {
            return false;
        }
        self.tiktok_status == ConnectionStatus::Connected
            || (self.demo_mode
                && self.tiktok_status == ConnectionStatus::Disconnected
                && self.youtube_status == ConnectionStatus::Disconnected)
    }

    pub fn snapshot(&self) -> OverlayStateSnapshot {
        OverlayStateSnapshot {
            locked: self.locked,
            visible: self.visible,
            font_size: self.font_size,
            viewer_font_size: self.viewer_font_size,
            opacity: self.opacity,
            tiktok_username: self.tiktok_username.clone(),
            youtube_input: self.youtube_input.clone(),
            show_gifts: self.show_gifts,
            show_joins: self.show_joins,
            show_shares: self.show_shares,
            show_viewer_panel: self.show_viewer_panel,
            viewer_panel_active: self.viewer_panel_active,
            demo_mode: self.demo_mode,
            connection_log_path: diag_log::connection_log_path_string(),
            tiktok_status: self.tiktok_status,
            tiktok_status_message: self.tiktok_status_message.clone(),
            youtube_status: self.youtube_status,
            youtube_status_message: self.youtube_status_message.clone(),
        }
    }

    pub fn to_config(&self) -> AppConfig {
        AppConfig {
            tiktok_username: self.tiktok_username.clone(),
            youtube_input: self.youtube_input.clone(),
            opacity: self.opacity,
            font_size: self.font_size,
            viewer_font_size: self.viewer_font_size,
            window_x: self.window_x,
            window_y: self.window_y,
            window_width: self.window_width,
            window_height: self.window_height,
            locked: self.locked,
            show_gifts: self.show_gifts,
            show_joins: self.show_joins,
            show_shares: self.show_shares,
            show_viewer_panel: self.show_viewer_panel,
        }
    }

    pub fn apply_config(&mut self, cfg: &AppConfig) {
        self.tiktok_username = cfg.tiktok_username.clone();
        self.youtube_input = cfg.youtube_input.clone();
        self.opacity = cfg.opacity;
        self.font_size = cfg.font_size;
        self.viewer_font_size = cfg.viewer_font_size;
        self.window_x = cfg.window_x;
        self.window_y = cfg.window_y;
        self.window_width = cfg.window_width;
        self.window_height = cfg.window_height;
        self.locked = cfg.locked;
        self.show_gifts = cfg.show_gifts;
        self.show_joins = cfg.show_joins;
        self.show_shares = cfg.show_shares;
        self.show_viewer_panel = cfg.show_viewer_panel;
    }
}

pub struct AppState {
    pub inner: Mutex<InnerState>,
    pub lock_menu_item: Mutex<Option<MenuItem<Wry>>>,
    pub visibility_menu_item: Mutex<Option<MenuItem<Wry>>>,
    pub show_gifts_atomic: Arc<AtomicBool>,
    pub show_joins_atomic: Arc<AtomicBool>,
    pub show_shares_atomic: Arc<AtomicBool>,
    pub config_ready: AtomicBool,
    pub config_save_notify: Arc<Notify>,
    pub chat_tx: Mutex<Option<mpsc::Sender<ChatMessage>>>,
    pub tiktok_task: Mutex<Option<JoinHandle<()>>>,
    pub youtube_task: Mutex<Option<JoinHandle<()>>>,
}

impl AppState {
    pub fn new(demo_mode: bool) -> Self {
        let mut inner = InnerState::default();
        inner.demo_mode = demo_mode;
        Self {
            inner: Mutex::new(inner),
            lock_menu_item: Mutex::new(None),
            visibility_menu_item: Mutex::new(None),
            show_gifts_atomic: Arc::new(AtomicBool::new(false)),
            show_joins_atomic: Arc::new(AtomicBool::new(true)),
            show_shares_atomic: Arc::new(AtomicBool::new(true)),
            config_ready: AtomicBool::new(false),
            config_save_notify: Arc::new(Notify::new()),
            chat_tx: Mutex::new(None),
            tiktok_task: Mutex::new(None),
            youtube_task: Mutex::new(None),
        }
    }
}

pub fn emit_state(app: &AppHandle, snapshot: &OverlayStateSnapshot) {
    let _ = app.emit("overlay-state", snapshot);
}

pub fn emit_tiktok_viewers(app: &AppHandle, snapshot: &TikTokViewerSnapshot) {
    let _ = app.emit("tiktok-viewers", snapshot);
}

pub fn schedule_config_save(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.config_ready.load(Ordering::Relaxed) {
        state.config_save_notify.notify_one();
    }
}

pub fn save_current_config(app: &AppHandle) {
    let state = app.state::<AppState>();
    if !state.config_ready.load(Ordering::Relaxed) {
        return;
    }
    let cfg = {
        let Ok(inner) = state.inner.lock() else {
            return;
        };
        inner.to_config()
    };
    if let Err(err) = save_config(app, &cfg) {
        eprintln!("Gagal menyimpan konfigurasi: {err}");
    }
}

pub fn record_window_position(app: &AppHandle, x: i32, y: i32) {
    // Abaikan koordinat sentinel saat window diminimize di Windows (-32000)
    if x < -10000 || y < -10000 {
        return;
    }
    let state = app.state::<AppState>();
    let should_save = if let Ok(mut inner) = state.inner.lock() {
        if inner
            .programmatic_geometry_until
            .is_some_and(|until| Instant::now() < until)
        {
            false
        } else {
            inner.window_x = Some(x + inner.panel_applied_x_shift);
            inner.window_y = Some(y);
            true
        }
    } else {
        false
    };
    if should_save {
        schedule_config_save(app);
    }
}

pub fn record_window_size(app: &AppHandle, width: u32, height: u32) {
    let state = app.state::<AppState>();
    let should_save = if let Ok(mut inner) = state.inner.lock() {
        if inner
            .programmatic_geometry_until
            .is_some_and(|until| Instant::now() < until)
        {
            false
        } else {
            let base_width = width.saturating_sub(inner.panel_applied_extra_width);
            if base_width < MIN_WINDOW_WIDTH || height < MIN_WINDOW_HEIGHT {
                false
            } else {
                inner.window_width = base_width;
                inner.window_height = height;
                true
            }
        }
    } else {
        false
    };
    if should_save {
        schedule_config_save(app);
    }
}

/// Ubah posisi dan ukuran window dalam satu panggilan Win32 SetWindowPos atomik
/// sehingga tidak ada frame perantara saat panel penonton dibuka/ditutup.
fn apply_window_rect_atomic(window: &WebviewWindow, x: i32, y: i32, width: u32, height: u32) {
    #[cfg(windows)]
    {
        const SWP_NOZORDER: u32 = 0x0004;
        const SWP_NOACTIVATE: u32 = 0x0010;
        const SWP_NOOWNERZORDER: u32 = 0x0200;

        #[link(name = "user32")]
        extern "system" {
            fn SetWindowPos(
                hwnd: *mut std::ffi::c_void,
                hwnd_insert_after: *mut std::ffi::c_void,
                x: i32,
                y: i32,
                cx: i32,
                cy: i32,
                u_flags: u32,
            ) -> i32;
        }

        if let Ok(hwnd) = window.hwnd() {
            let ok = unsafe {
                SetWindowPos(
                    hwnd.0 as *mut std::ffi::c_void,
                    std::ptr::null_mut(),
                    x,
                    y,
                    width as i32,
                    height as i32,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                )
            };
            if ok != 0 {
                return;
            }
        }
    }

    let _ = window.set_position(PhysicalPosition::new(x, y));
    let _ = window.set_size(PhysicalSize::new(width, height));
}

/// Sesuaikan ukuran & posisi window saat panel penonton TikTok tampil/tersembunyi
/// tanpa menyimpan lebar tambahan panel sebagai ukuran dasar di config.json.
pub fn sync_viewer_panel_geometry(app: &AppHandle) -> Result<OverlayStateSnapshot, String> {
    let state = app.state::<AppState>();
    let (
        desired,
        currently_active,
        applied_extra,
        applied_shift,
        saved_x,
        saved_y,
        saved_w,
        saved_h,
    ) = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        (
            inner.desired_viewer_panel_active(),
            inner.viewer_panel_active,
            inner.panel_applied_extra_width,
            inner.panel_applied_x_shift,
            inner.window_x,
            inner.window_y,
            inner.window_width,
            inner.window_height,
        )
    };

    if desired == currently_active {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        return Ok(inner.snapshot());
    }

    if let Some(window) = app.get_webview_window("main") {
        let raw_pos = window.outer_position().ok().filter(|p| p.x >= -10000 && p.y >= -10000);
        let raw_size = window
            .outer_size()
            .ok()
            .filter(|s| s.width >= MIN_WINDOW_WIDTH && s.height >= MIN_WINDOW_HEIGHT);

        if desired {
            let scale = window.scale_factor().unwrap_or(1.0);
            let extra_w = (VIEWER_PANEL_LOGICAL_WIDTH * scale).round().max(1.0) as u32;

            let base_w = raw_size
                .map(|s| s.width)
                .unwrap_or(saved_w)
                .max(MIN_WINDOW_WIDTH);
            let base_h = raw_size
                .map(|s| s.height)
                .unwrap_or(saved_h)
                .max(MIN_WINDOW_HEIGHT);
            let chat_x = raw_pos.map(|p| p.x).or(saved_x).unwrap_or(0);
            let chat_y = raw_pos.map(|p| p.y).or(saved_y).unwrap_or(0);

            let ideal_w = base_w.saturating_add(extra_w);
            let ideal_x = chat_x - extra_w as i32;

            let (target_x, target_y, target_w, target_h) = clamp_window_rect_for_window(
                &window, chat_x, chat_y, base_w, base_h, ideal_x, chat_y, ideal_w, base_h,
            );
            let next_applied_extra = target_w.saturating_sub(base_w);
            let next_applied_shift = chat_x - target_x;

            {
                let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
                inner.window_x = Some(chat_x);
                inner.window_y = Some(chat_y);
                inner.window_width = base_w;
                inner.window_height = base_h;
                inner.viewer_panel_active = true;
                inner.panel_applied_extra_width = next_applied_extra;
                inner.panel_applied_x_shift = next_applied_shift;
                inner.programmatic_geometry_until =
                    Some(Instant::now() + Duration::from_millis(PROGRAMMATIC_GEOMETRY_GUARD_MS));
            }

            // Terapkan rect baru secara atomik dulu baru naikkan min_size agar tidak ada loncatan awal
            apply_window_rect_atomic(&window, target_x, target_y, target_w, target_h);
            let _ = window.set_min_size(Some(LogicalSize::new(
                MIN_WINDOW_WIDTH as f64 + VIEWER_PANEL_LOGICAL_WIDTH,
                MIN_WINDOW_HEIGHT as f64,
            )));
        } else {
            let cur_w = raw_size
                .map(|s| s.width)
                .unwrap_or_else(|| saved_w.saturating_add(applied_extra));
            let cur_h = raw_size
                .map(|s| s.height)
                .unwrap_or(saved_h)
                .max(MIN_WINDOW_HEIGHT);
            let cur_x = raw_pos
                .map(|p| p.x)
                .unwrap_or_else(|| saved_x.unwrap_or(0) - applied_shift);
            let cur_y = raw_pos.map(|p| p.y).or(saved_y).unwrap_or(0);

            let ideal_w = cur_w.saturating_sub(applied_extra).max(MIN_WINDOW_WIDTH);
            let ideal_x = cur_x + applied_shift;

            let (target_x, target_y, target_w, target_h) = clamp_window_rect_for_window(
                &window, cur_x, cur_y, cur_w, cur_h, ideal_x, cur_y, ideal_w, cur_h,
            );

            {
                let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
                inner.viewer_panel_active = false;
                inner.panel_applied_extra_width = 0;
                inner.panel_applied_x_shift = 0;
                inner.window_x = Some(target_x);
                inner.window_y = Some(target_y);
                inner.window_width = target_w;
                inner.window_height = target_h;
                inner.programmatic_geometry_until =
                    Some(Instant::now() + Duration::from_millis(PROGRAMMATIC_GEOMETRY_GUARD_MS));
            }

            // Turunkan min_size dulu (tidak mengubah ukuran) lalu kolaps secara atomik
            let _ = window.set_min_size(Some(LogicalSize::new(
                MIN_WINDOW_WIDTH as f64,
                MIN_WINDOW_HEIGHT as f64,
            )));
            apply_window_rect_atomic(&window, target_x, target_y, target_w, target_h);
        }
    } else {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.viewer_panel_active = desired;
        if !desired {
            inner.panel_applied_extra_width = 0;
            inner.panel_applied_x_shift = 0;
        }
    }

    let inner = state.inner.lock().map_err(|e| e.to_string())?;
    Ok(inner.snapshot())
}

pub fn apply_lock_state(app: &AppHandle, locked: bool) -> Result<OverlayStateSnapshot, String> {
    let state = app.state::<AppState>();
    let snapshot = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.locked = locked;
        inner.snapshot()
    };

    if let Some(window) = app.get_webview_window("main") {
        window
            .set_ignore_cursor_events(locked)
            .map_err(|e| e.to_string())?;
    }

    if let Ok(guard) = state.lock_menu_item.lock() {
        if let Some(item) = guard.as_ref() {
            let label = if locked { "Buka Kunci" } else { "Kunci" };
            let _ = item.set_text(label);
        }
    }

    emit_state(app, &snapshot);
    schedule_config_save(app);
    Ok(snapshot)
}

pub fn toggle_lock_state(app: &AppHandle) -> Result<OverlayStateSnapshot, String> {
    let next_locked = {
        let state = app.state::<AppState>();
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        !inner.locked
    };
    apply_lock_state(app, next_locked)
}

pub fn apply_visibility_state(
    app: &AppHandle,
    visible: bool,
) -> Result<OverlayStateSnapshot, String> {
    let state = app.state::<AppState>();
    let snapshot = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.visible = visible;
        inner.snapshot()
    };

    if let Some(window) = app.get_webview_window("main") {
        if visible {
            let _ = window.show();
            let _ = window.set_focus();
        } else {
            let _ = window.hide();
        }
    }

    if let Ok(guard) = state.visibility_menu_item.lock() {
        if let Some(item) = guard.as_ref() {
            let label = if visible {
                "Sembunyikan"
            } else {
                "Tampilkan"
            };
            let _ = item.set_text(label);
        }
    }

    emit_state(app, &snapshot);
    Ok(snapshot)
}

pub fn toggle_visibility_state(app: &AppHandle) -> Result<OverlayStateSnapshot, String> {
    let next_visible = {
        let state = app.state::<AppState>();
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        !inner.visible
    };
    apply_visibility_state(app, next_visible)
}

pub fn set_font_size_value(app: &AppHandle, size: u8) -> Result<OverlayStateSnapshot, String> {
    let clamped = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    let state = app.state::<AppState>();
    let snapshot = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.font_size = clamped;
        inner.snapshot()
    };
    emit_state(app, &snapshot);
    schedule_config_save(app);
    Ok(snapshot)
}

pub fn set_viewer_font_size_value(
    app: &AppHandle,
    size: u8,
) -> Result<OverlayStateSnapshot, String> {
    let clamped = size.clamp(MIN_VIEWER_FONT_SIZE, MAX_VIEWER_FONT_SIZE);
    let state = app.state::<AppState>();
    let snapshot = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.viewer_font_size = clamped;
        inner.snapshot()
    };
    emit_state(app, &snapshot);
    schedule_config_save(app);
    Ok(snapshot)
}

pub fn adjust_font_size(app: &AppHandle, delta: i8) -> Result<OverlayStateSnapshot, String> {
    let current = {
        let state = app.state::<AppState>();
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.font_size
    };
    let next = (current as i16 + delta as i16)
        .clamp(MIN_FONT_SIZE as i16, MAX_FONT_SIZE as i16) as u8;
    set_font_size_value(app, next)
}

pub fn set_opacity_value(app: &AppHandle, opacity: u8) -> Result<OverlayStateSnapshot, String> {
    let clamped = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
    let state = app.state::<AppState>();
    let snapshot = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.opacity = clamped;
        inner.snapshot()
    };
    emit_state(app, &snapshot);
    schedule_config_save(app);
    Ok(snapshot)
}

pub fn update_settings_draft_values(
    app: &AppHandle,
    tiktok_username: String,
    youtube_input: String,
    show_gifts: bool,
    show_joins: bool,
    show_shares: bool,
    show_viewer_panel: bool,
) -> Result<OverlayStateSnapshot, String> {
    let clean_tiktok = tiktok_username.trim().trim_start_matches('@').to_string();
    let clean_youtube = youtube_input.trim().to_string();
    let state = app.state::<AppState>();
    state.show_gifts_atomic.store(show_gifts, Ordering::Relaxed);
    state.show_joins_atomic.store(show_joins, Ordering::Relaxed);
    state
        .show_shares_atomic
        .store(show_shares, Ordering::Relaxed);
    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.tiktok_username = clean_tiktok;
        inner.youtube_input = clean_youtube;
        inner.show_gifts = show_gifts;
        inner.show_joins = show_joins;
        inner.show_shares = show_shares;
        inner.show_viewer_panel = show_viewer_panel;
    }
    let snapshot = sync_viewer_panel_geometry(app)?;
    emit_state(app, &snapshot);
    schedule_config_save(app);
    Ok(snapshot)
}

pub fn set_tiktok_status(
    app: &AppHandle,
    status: ConnectionStatus,
    message: Option<String>,
) -> Result<OverlayStateSnapshot, String> {
    let state = app.state::<AppState>();
    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.tiktok_status = status;
        inner.tiktok_status_message = message;
    }
    let snapshot = sync_viewer_panel_geometry(app)?;
    emit_state(app, &snapshot);
    if status != ConnectionStatus::Connected {
        emit_tiktok_viewers(app, &TikTokViewerSnapshot::default());
    }
    Ok(snapshot)
}

pub fn set_youtube_status(
    app: &AppHandle,
    status: ConnectionStatus,
    message: Option<String>,
) -> Result<OverlayStateSnapshot, String> {
    let state = app.state::<AppState>();
    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.youtube_status = status;
        inner.youtube_status_message = message;
    }
    let snapshot = sync_viewer_panel_geometry(app)?;
    emit_state(app, &snapshot);
    Ok(snapshot)
}

pub fn stop_tiktok_provider(app: &AppHandle) {
    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.tiktok_task.lock() {
        if let Some(handle) = guard.take() {
            handle.abort();
        }
    };
}

pub fn stop_youtube_provider(app: &AppHandle) {
    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.youtube_task.lock() {
        if let Some(handle) = guard.take() {
            handle.abort();
        }
    };
}

pub fn stop_all_providers(app: &AppHandle) {
    stop_tiktok_provider(app);
    stop_youtube_provider(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_panel_visibility_rules_match_tiktok_and_demo_mode() {
        let mut s = InnerState::default();
        // Default: disconnected, non-demo -> hidden
        assert!(!s.desired_viewer_panel_active());

        // YouTube saja terhubung -> tetap tersembunyi
        s.youtube_status = ConnectionStatus::Connected;
        assert!(!s.desired_viewer_panel_active());

        // TikTok terhubung -> tampil
        s.tiktok_status = ConnectionStatus::Connected;
        assert!(s.desired_viewer_panel_active());

        // Checkbox dimatikan -> tersembunyi meski TikTok terhubung
        s.show_viewer_panel = false;
        assert!(!s.desired_viewer_panel_active());

        // Mode demo: tampil saat keduanya terputus dan checkbox aktif
        s.show_viewer_panel = true;
        s.demo_mode = true;
        s.tiktok_status = ConnectionStatus::Disconnected;
        s.youtube_status = ConnectionStatus::Disconnected;
        assert!(s.desired_viewer_panel_active());

        // Mode demo tapi YouTube terhubung -> tersembunyi (bukan TikTok)
        s.youtube_status = ConnectionStatus::Connected;
        assert!(!s.desired_viewer_panel_active());
    }

    #[test]
    fn to_config_never_persists_viewer_panel_extra_width() {
        let mut s = InnerState::default();
        s.window_width = 400;
        s.window_x = Some(500);
        s.viewer_panel_active = true;
        s.panel_applied_extra_width = 162;
        s.panel_applied_x_shift = 162;

        let cfg = s.to_config();
        assert_eq!(cfg.window_width, 400);
        assert_eq!(cfg.window_x, Some(500));
        assert!(cfg.show_viewer_panel);
    }
}
