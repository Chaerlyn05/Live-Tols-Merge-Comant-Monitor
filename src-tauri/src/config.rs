use crate::state::{
    DEFAULT_FONT_SIZE, DEFAULT_OPACITY, DEFAULT_VIEWER_FONT_SIZE, MAX_FONT_SIZE, MAX_OPACITY,
    MAX_VIEWER_FONT_SIZE, MIN_FONT_SIZE, MIN_OPACITY, MIN_VIEWER_FONT_SIZE,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

pub const DEFAULT_WINDOW_WIDTH: u32 = 380;
pub const DEFAULT_WINDOW_HEIGHT: u32 = 540;
pub const MIN_WINDOW_WIDTH: u32 = 260;
pub const MIN_WINDOW_HEIGHT: u32 = 200;

fn default_show_joins() -> bool {
    true
}

fn default_show_shares() -> bool {
    true
}

fn default_show_viewer_panel() -> bool {
    true
}

fn default_viewer_font_size() -> u8 {
    DEFAULT_VIEWER_FONT_SIZE
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub tiktok_username: String,
    pub youtube_input: String,
    pub opacity: u8,
    pub font_size: u8,
    #[serde(default = "default_viewer_font_size")]
    pub viewer_font_size: u8,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub window_width: u32,
    pub window_height: u32,
    pub locked: bool,
    pub show_gifts: bool,
    #[serde(default = "default_show_joins")]
    pub show_joins: bool,
    #[serde(default = "default_show_shares")]
    pub show_shares: bool,
    #[serde(default = "default_show_viewer_panel")]
    pub show_viewer_panel: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            tiktok_username: String::new(),
            youtube_input: String::new(),
            opacity: DEFAULT_OPACITY,
            font_size: DEFAULT_FONT_SIZE,
            viewer_font_size: DEFAULT_VIEWER_FONT_SIZE,
            window_x: None,
            window_y: None,
            window_width: DEFAULT_WINDOW_WIDTH,
            window_height: DEFAULT_WINDOW_HEIGHT,
            locked: false,
            show_gifts: false,
            show_joins: true,
            show_shares: true,
            show_viewer_panel: true,
        }
    }
}

impl AppConfig {
    pub fn sanitized(mut self) -> Self {
        self.tiktok_username = self
            .tiktok_username
            .trim()
            .trim_start_matches('@')
            .to_string();
        self.youtube_input = self.youtube_input.trim().to_string();
        self.opacity = self.opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        self.font_size = self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.viewer_font_size = self
            .viewer_font_size
            .clamp(MIN_VIEWER_FONT_SIZE, MAX_VIEWER_FONT_SIZE);
        self.window_width = self.window_width.max(MIN_WINDOW_WIDTH);
        self.window_height = self.window_height.max(MIN_WINDOW_HEIGHT);
        self
    }
}

pub fn config_file_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("config.json"))
}

pub fn load_config(app: &AppHandle) -> AppConfig {
    let Some(path) = config_file_path(app) else {
        return AppConfig::default();
    };
    load_config_from_path(&path)
}

pub fn load_config_from_path(path: &Path) -> AppConfig {
    let Ok(raw) = fs::read_to_string(path) else {
        return AppConfig::default();
    };
    match serde_json::from_str::<AppConfig>(&raw) {
        Ok(cfg) => cfg.sanitized(),
        Err(err) => {
            eprintln!(
                "Peringatan: file konfigurasi korup di {} ({err}), kembali ke default.",
                path.display()
            );
            AppConfig::default()
        }
    }
}

pub fn save_config(app: &AppHandle, config: &AppConfig) -> Result<(), String> {
    let Some(path) = config_file_path(app) else {
        return Err("Direktori konfigurasi aplikasi tidak tersedia.".to_string());
    };
    save_config_to_path(&path, config)
}

pub fn save_config_to_path(path: &Path, config: &AppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let clean = config.clone().sanitized();
    let bytes = serde_json::to_vec_pretty(&clean).map_err(|e| e.to_string())?;
    let tmp_path = path.with_extension("json.tmp");

    fs::write(&tmp_path, bytes).map_err(|e| e.to_string())?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(path);
        if let Err(err2) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Gagal rename config sementara ({err}; {err2})"));
        }
    }

    Ok(())
}

/// Pastikan ukuran dan posisi window tersimpan berada dalam monitor yang tersedia saat ini.
pub fn apply_saved_window_geometry(window: &WebviewWindow, config: &AppConfig) {
    let monitors = window.available_monitors().unwrap_or_default();
    let primary = window
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| monitors.first().cloned());

    let mut width = config.window_width.max(MIN_WINDOW_WIDTH);
    let mut height = config.window_height.max(MIN_WINDOW_HEIGHT);

    if let Some(ref mon) = primary {
        let mon_size = mon.size();
        width = width.min(mon_size.width.max(MIN_WINDOW_WIDTH));
        height = height.min(mon_size.height.max(MIN_WINDOW_HEIGHT));
    }

    let _ = window.set_size(PhysicalSize::new(width, height));

    if let (Some(x), Some(y)) = (config.window_x, config.window_y) {
        let valid_pos = clamp_position_to_monitors(x, y, width, height, &monitors, primary.as_ref());
        if let Some((vx, vy)) = valid_pos {
            let _ = window.set_position(PhysicalPosition::new(vx, vy));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl MonitorRect {
    fn from_monitor(mon: &tauri::Monitor) -> Self {
        let pos = mon.position();
        let size = mon.size();
        Self {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
        }
    }

    fn right(&self) -> i32 {
        self.x + self.width as i32
    }

    fn bottom(&self) -> i32 {
        self.y + self.height as i32
    }

    fn contains_point(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
}

/// Pastikan seluruh persegi window (setelah ekspansi/kolaps panel) tetap berada dalam area monitor.
pub fn clamp_rect_to_monitors(
    anchor_x: i32,
    anchor_y: i32,
    anchor_width: u32,
    anchor_height: u32,
    target_x: i32,
    target_y: i32,
    target_width: u32,
    target_height: u32,
    monitors: &[MonitorRect],
    primary: Option<MonitorRect>,
) -> (i32, i32, u32, u32) {
    if monitors.is_empty() && primary.is_none() {
        return (target_x, target_y, target_width, target_height);
    }

    // Jika kedua sudut atas (kiri & kanan) dan bawah-kiri/kanan berada pada monitor yang tersedia
    // (mis. melintasi dua monitor berdampingan), biarkan posisi target apa adanya.
    let tw = target_width as i32;
    let th = target_height as i32;
    if tw > 0 && th > 0 {
        let corners = [
            (target_x, target_y),
            (target_x + tw - 1, target_y),
            (target_x, target_y + th - 1),
            (target_x + tw - 1, target_y + th - 1),
        ];
        let all_corners_visible = corners
            .iter()
            .all(|&(cx, cy)| monitors.iter().any(|m| m.contains_point(cx, cy)));
        if all_corners_visible {
            return (target_x, target_y, target_width, target_height);
        }
    }

    // Pilih monitor dengan irisan terbesar terhadap posisi window sebelumnya (anchor)
    let chosen = monitors
        .iter()
        .copied()
        .max_by_key(|m| {
            let ox = ((anchor_x + anchor_width as i32).min(m.right()) - anchor_x.max(m.x)).max(0) as i64;
            let oy = ((anchor_y + anchor_height as i32).min(m.bottom()) - anchor_y.max(m.y)).max(0) as i64;
            ox * oy
        })
        .filter(|m| {
            let ox = (anchor_x + anchor_width as i32).min(m.right()) - anchor_x.max(m.x);
            let oy = (anchor_y + anchor_height as i32).min(m.bottom()) - anchor_y.max(m.y);
            ox > 0 && oy > 0
        })
        .or(primary)
        .or_else(|| monitors.first().copied());

    let Some(mon) = chosen else {
        return (target_x, target_y, target_width, target_height);
    };

    let clamped_w = target_width.min(mon.width.max(MIN_WINDOW_WIDTH));
    let clamped_h = target_height.min(mon.height.max(MIN_WINDOW_HEIGHT));
    let max_x = mon.x + (mon.width as i32 - clamped_w as i32).max(0);
    let max_y = mon.y + (mon.height as i32 - clamped_h as i32).max(0);

    (
        target_x.clamp(mon.x, max_x),
        target_y.clamp(mon.y, max_y),
        clamped_w,
        clamped_h,
    )
}

pub fn clamp_window_rect_for_window(
    window: &WebviewWindow,
    anchor_x: i32,
    anchor_y: i32,
    anchor_width: u32,
    anchor_height: u32,
    target_x: i32,
    target_y: i32,
    target_width: u32,
    target_height: u32,
) -> (i32, i32, u32, u32) {
    let monitors: Vec<MonitorRect> = window
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(MonitorRect::from_monitor)
        .collect();
    let primary = window
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| MonitorRect::from_monitor(&m))
        .or_else(|| monitors.first().copied());

    clamp_rect_to_monitors(
        anchor_x,
        anchor_y,
        anchor_width,
        anchor_height,
        target_x,
        target_y,
        target_width,
        target_height,
        &monitors,
        primary,
    )
}

fn clamp_position_to_monitors(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    monitors: &[tauri::Monitor],
    primary: Option<&tauri::Monitor>,
) -> Option<(i32, i32)> {
    let w = width as i32;
    let h = height as i32;

    // Pastikan minimal area header (80x40 px) terlihat di salah satu monitor yang aktif
    let fits_any = monitors.iter().any(|mon| {
        let pos = mon.position();
        let size = mon.size();
        let left = pos.x;
        let top = pos.y;
        let right = pos.x + size.width as i32;
        let bottom = pos.y + size.height as i32;

        let overlap_x = (x + w).min(right) - x.max(left);
        let overlap_y = (y + 40.min(h)).min(bottom) - y.max(top);
        overlap_x >= 80 && overlap_y >= 32
    });

    if fits_any {
        return Some((x, y));
    }

    let mon = primary?;
    let pos = mon.position();
    let size = mon.size();
    let max_x = pos.x + (size.width as i32 - w).max(0);
    let max_y = pos.y + (size.height as i32 - h).max(0);

    Some((x.clamp(pos.x, max_x), y.clamp(pos.y, max_y)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_config_falls_back_to_default() {
        let tmp = std::env::temp_dir().join("live_chat_monitor_corrupt_test.json");
        fs::write(&tmp, "{ ini bukan json valid !!!").unwrap();
        let loaded = load_config_from_path(&tmp);
        let _ = fs::remove_file(&tmp);
        assert_eq!(loaded.opacity, DEFAULT_OPACITY);
        assert_eq!(loaded.font_size, DEFAULT_FONT_SIZE);
        assert_eq!(loaded.window_width, DEFAULT_WINDOW_WIDTH);
    }

    #[test]
    fn atomic_save_and_load_roundtrip() {
        let tmp = std::env::temp_dir().join("live_chat_monitor_roundtrip_test.json");
        let cfg = AppConfig {
            tiktok_username: " @streamer_test ".to_string(),
            youtube_input: " @LofiGirl ".to_string(),
            opacity: 65,
            font_size: 18,
            viewer_font_size: 15,
            window_x: Some(120),
            window_y: Some(80),
            window_width: 400,
            window_height: 600,
            locked: true,
            show_gifts: true,
            show_joins: false,
            show_shares: false,
            show_viewer_panel: false,
        };
        save_config_to_path(&tmp, &cfg).unwrap();
        let loaded = load_config_from_path(&tmp);
        let _ = fs::remove_file(&tmp);

        assert_eq!(loaded.tiktok_username, "streamer_test");
        assert_eq!(loaded.youtube_input, "@LofiGirl");
        assert_eq!(loaded.opacity, 65);
        assert_eq!(loaded.font_size, 18);
        assert_eq!(loaded.viewer_font_size, 15);
        assert_eq!(loaded.window_x, Some(120));
        assert_eq!(loaded.window_y, Some(80));
        assert_eq!(loaded.window_width, 400);
        assert_eq!(loaded.window_height, 600);
        assert!(loaded.locked);
        assert!(loaded.show_gifts);
        assert!(!loaded.show_joins);
        assert!(!loaded.show_shares);
        assert!(!loaded.show_viewer_panel);
    }

    #[test]
    fn legacy_config_with_bg_color_and_resize_grip_color_loads_cleanly() {
        let tmp = std::env::temp_dir().join("live_chat_monitor_legacy_test.json");
        fs::write(
            &tmp,
            r##"{"tiktok_username":"lama","opacity":80,"font_size":15,"bg_color":"#1f242d","resize_grip_color":"brown"}"##,
        )
        .unwrap();
        let loaded = load_config_from_path(&tmp);
        let _ = fs::remove_file(&tmp);
        assert_eq!(loaded.tiktok_username, "lama");
        assert_eq!(loaded.youtube_input, "");
        assert_eq!(loaded.opacity, 80);
        assert_eq!(loaded.font_size, 15);
        assert_eq!(loaded.viewer_font_size, DEFAULT_VIEWER_FONT_SIZE);
        assert!(loaded.show_joins);
        assert!(loaded.show_shares);
        assert!(loaded.show_viewer_panel);
    }

    #[test]
    fn viewer_font_size_clamps_to_valid_range() {
        let low = AppConfig {
            viewer_font_size: 4,
            ..AppConfig::default()
        }
        .sanitized();
        assert_eq!(low.viewer_font_size, MIN_VIEWER_FONT_SIZE);

        let high = AppConfig {
            viewer_font_size: 42,
            ..AppConfig::default()
        }
        .sanitized();
        assert_eq!(high.viewer_font_size, MAX_VIEWER_FONT_SIZE);

        let mid = AppConfig {
            viewer_font_size: 14,
            ..AppConfig::default()
        }
        .sanitized();
        assert_eq!(mid.viewer_font_size, 14);
    }

    #[test]
    fn clamp_rect_keeps_expanded_window_inside_monitor_bounds() {
        let mon = MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // Normal case: cukup ruang di kiri -> geser ke kiri utuh
        let (x, y, w, h) = clamp_rect_to_monitors(
            1200, 100, 380, 540, 1038, 100, 542, 540, &[mon], Some(mon),
        );
        assert_eq!((x, y, w, h), (1038, 100, 542, 540));

        // Dekat tepi kiri layar: tidak boleh negatif / keluar layar
        let (x2, y2, w2, h2) = clamp_rect_to_monitors(
            40, 100, 380, 540, -122, 100, 542, 540, &[mon], Some(mon),
        );
        assert_eq!((x2, y2, w2, h2), (0, 100, 542, 540));
    }
}
