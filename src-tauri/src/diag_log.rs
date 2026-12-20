use std::fmt::{self, Write};
use std::fs::{self, OpenOptions};
use std::io::Write as IoWrite;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

pub const CONNECTION_LOG_MAX_BYTES: u64 = 200 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelftestTraceEvent {
    FetchingRoomId,
    RoomFound,
    TtwidRetry { detail: String },
    TtwidFailed { detail: String },
    WebSocketOpen,
    RoomEntryConfirmed,
    Error { detail: String },
}

static APP_HANDLE: OnceLock<Mutex<Option<AppHandle>>> = OnceLock::new();
static LAST_REASON: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static WS_OPEN_TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<()>>>> = OnceLock::new();
static SELFTEST_TRACE_TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<SelftestTraceEvent>>>> =
    OnceLock::new();
static CONNECTION_LOG_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static CONNECTION_LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub fn install_subscriber() {
    let _ = LAST_REASON.get_or_init(|| Mutex::new(None));
    let _ = WS_OPEN_TX.get_or_init(|| Mutex::new(None));
    let _ = SELFTEST_TRACE_TX.get_or_init(|| Mutex::new(None));
    let _ = CONNECTION_LOG_PATH.get_or_init(|| Mutex::new(None));
    let _ = CONNECTION_LOG_LOCK.get_or_init(|| Mutex::new(()));
    let _ = tracing::subscriber::set_global_default(DiagSubscriber);
}

pub fn init(app: &AppHandle) {
    let handle_cell = APP_HANDLE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = handle_cell.lock() {
        *guard = Some(app.clone());
    }
    let log_path = app
        .path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("connection.log"));
    let path_cell = CONNECTION_LOG_PATH.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = path_cell.lock() {
        *guard = log_path;
    }
    install_subscriber();
}

/// Inisialisasi logging tanpa window/AppHandle untuk mode `--selftest`.
pub fn init_headless(connection_log_path: PathBuf) {
    let path_cell = CONNECTION_LOG_PATH.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = path_cell.lock() {
        *guard = Some(connection_log_path);
    }
    install_subscriber();
}

pub fn set_selftest_trace_notifier(tx: Option<mpsc::UnboundedSender<SelftestTraceEvent>>) {
    let cell = SELFTEST_TRACE_TX.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = tx;
    }
}

fn send_selftest_trace(event: SelftestTraceEvent) {
    if let Some(cell) = SELFTEST_TRACE_TX.get() {
        if let Ok(guard) = cell.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(event);
            }
        }
    }
}

pub fn connection_log_path_string() -> Option<String> {
    CONNECTION_LOG_PATH
        .get()
        .and_then(|cell| cell.lock().ok())
        .and_then(|guard| guard.as_ref().map(|p| p.display().to_string()))
}

pub fn format_utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400);
    let hour = sec_of_day / 3_600;
    let minute = (sec_of_day % 3_600) / 60;
    let second = sec_of_day % 60;

    // Algoritma kalender sipil proleptik Gregorian (Howard Hinnant)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };

    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// Bersihkan detail log dari karakter baris baru dan potensi nama akun (@username / uniqueId=...).
pub fn sanitize_log_detail(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(240));
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if out.len() >= 240 {
            out.push_str("...");
            break;
        }
        if ch == '\r' || ch == '\n' {
            out.push(' ');
            continue;
        }
        if ch == '@' {
            out.push_str("@[redacted]");
            while let Some(&next) = chars.peek() {
                if next.is_ascii_alphanumeric() || next == '_' || next == '.' || next == '-' {
                    chars.next();
                } else {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }

    if let Some(idx) = out.find("uniqueId=") {
        let after = &out[idx + 9..];
        let end = after
            .find(|c: char| c == '&' || c.is_whitespace())
            .unwrap_or(after.len());
        let mut scrubbed = String::with_capacity(out.len());
        scrubbed.push_str(&out[..idx + 9]);
        scrubbed.push_str("[redacted]");
        scrubbed.push_str(&after[end..]);
        out = scrubbed;
    }

    out.trim().to_string()
}

pub fn append_connection_log_to_path(
    path: &Path,
    stage: &str,
    attempt: u32,
    error_kind: &str,
    detail: &str,
) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    if let Ok(meta) = fs::metadata(path) {
        if meta.len() >= CONNECTION_LOG_MAX_BYTES {
            let rotated = path.with_extension("log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(path, &rotated);
        }
    }

    let ts = format_utc_timestamp();
    let clean_detail = sanitize_log_detail(detail);
    let line = format!(
        "[{ts}] stage={stage} attempt={attempt} error_kind={error_kind} detail={clean_detail}\n"
    );

    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

pub fn record_connection_event(stage: &str, attempt: u32, error_kind: &str, detail: &str) {
    let lock = CONNECTION_LOG_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock.lock().ok();
    let path = CONNECTION_LOG_PATH
        .get()
        .and_then(|cell| cell.lock().ok())
        .and_then(|guard| guard.clone());
    if let Some(path) = path {
        append_connection_log_to_path(&path, stage, attempt, error_kind, detail);
    }
}

pub fn set_ws_open_notifier(tx: Option<mpsc::UnboundedSender<()>>) {
    let cell = WS_OPEN_TX.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = tx;
    }
}

pub fn clear_last_reason() {
    if let Some(cell) = LAST_REASON.get() {
        if let Ok(mut guard) = cell.lock() {
            *guard = None;
        }
    }
}

pub fn last_reason() -> Option<String> {
    LAST_REASON
        .get()
        .and_then(|cell| cell.lock().ok())
        .and_then(|guard| guard.clone())
}

pub fn push_log_line(line: &str) {
    eprintln!("{line}");
    if SELFTEST_TRACE_TX.get().is_some() && line.contains("Room ditemukan untuk") {
        send_selftest_trace(SelftestTraceEvent::RoomFound);
    }
    if let Some(cell) = APP_HANDLE.get() {
        if let Ok(guard) = cell.lock() {
            if let Some(app) = guard.as_ref() {
                let _ = app.emit("provider-log", line);
            }
        }
    }
}

fn is_important_message(level: &Level, target: &str, message: &str, body: &str) -> bool {
    if target.starts_with("live_chat_monitor") || target == "tiktok_provider" {
        return true;
    }
    if *level <= Level::WARN {
        return true;
    }
    body.contains("fetching room id")
        || body.contains("websocket connected")
        || body.contains("room entry confirmed")
        || body.contains("reconnecting")
        || body.contains("max retries")
        || body.contains("close frame")
        || body.contains("stale:")
        || body.contains("websocket stream ended")
        || message.contains("connected")
}

struct FieldVisitor {
    message: String,
    fields: Vec<(String, String)>,
}

impl FieldVisitor {
    fn new() -> Self {
        Self {
            message: String::new(),
            fields: Vec::new(),
        }
    }

    fn format_line(self) -> String {
        let mut out = String::new();
        if !self.message.is_empty() {
            out.push_str(&self.message);
        }
        for (k, v) in self.fields {
            if !out.is_empty() {
                out.push_str(" | ");
            }
            let _ = write!(out, "{k}={v}");
        }
        out
    }
}

impl Visit for FieldVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let formatted = format!("{value:?}");
        if field.name() == "message" {
            self.message = formatted;
        } else {
            self.fields.push((field.name().to_string(), formatted));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            self.fields.push((field.name().to_string(), value.to_string()));
        }
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields.push((field.name().to_string(), value.to_string()));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields.push((field.name().to_string(), value.to_string()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields.push((field.name().to_string(), value.to_string()));
    }
}

struct DiagSubscriber;

impl Subscriber for DiagSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let target = metadata.target();
        if target.starts_with("piratetok_live_rs") || target.starts_with("live_chat_monitor") {
            *metadata.level() <= Level::INFO
        } else {
            false
        }
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        if !self.enabled(meta) {
            return;
        }

        let mut visitor = FieldVisitor::new();
        event.record(&mut visitor);

        // Lewati noise heartbeat/ack/payload type hb agar log tetap bersih
        if visitor.message == "heartbeat sent"
            || visitor.message == "ack sent"
            || visitor.message.starts_with("payload type ")
        {
            return;
        }

        let message = visitor.message.clone();
        let body = visitor.format_line();
        if body.is_empty() {
            return;
        }

        let level = meta.level();
        let target = meta.target();

        if target.starts_with("piratetok_live_rs::websocket")
            && (message == "websocket connected" || message == "room entry confirmed")
        {
            if let Some(cell) = WS_OPEN_TX.get() {
                if let Ok(guard) = cell.lock() {
                    if let Some(tx) = guard.as_ref() {
                        let _ = tx.send(());
                    }
                }
            }
        }

        if SELFTEST_TRACE_TX.get().is_some() {
            if body.contains("fetching room id") {
                send_selftest_trace(SelftestTraceEvent::FetchingRoomId);
            } else if body.contains("no ttwid cookie in response, retrying") {
                let status_detail = body
                    .split('|')
                    .map(str::trim)
                    .find(|part| part.starts_with("status=") || part.starts_with("attempt="))
                    .map(|_| {
                        body.split('|')
                            .map(str::trim)
                            .filter(|part| part.starts_with("attempt=") || part.starts_with("status="))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_else(|| "retrying".to_string());
                send_selftest_trace(SelftestTraceEvent::TtwidRetry {
                    detail: status_detail,
                });
            } else if body.contains("ttwid acquisition failed") {
                send_selftest_trace(SelftestTraceEvent::TtwidFailed {
                    detail: sanitize_log_detail(&body),
                });
            } else if target.starts_with("piratetok_live_rs::websocket")
                && message == "websocket connected"
            {
                send_selftest_trace(SelftestTraceEvent::WebSocketOpen);
            } else if target.starts_with("piratetok_live_rs::websocket")
                && message == "room entry confirmed"
            {
                send_selftest_trace(SelftestTraceEvent::RoomEntryConfirmed);
            } else if *level <= Level::ERROR || body.contains("DEVICE_BLOCKED") {
                send_selftest_trace(SelftestTraceEvent::Error {
                    detail: sanitize_log_detail(&body),
                });
            }
        }

        let is_failure_detail = *level <= Level::WARN
            || body.contains("close frame")
            || body.contains("stale:")
            || body.contains("websocket stream ended")
            || body.contains("max retries");

        if is_failure_detail {
            if let Some(cell) = LAST_REASON.get() {
                if let Ok(mut guard) = cell.lock() {
                    *guard = Some(body.clone());
                }
            }
        }

        if is_important_message(level, target, &message, &body) {
            let line = format!("[{level}][{target}] {body}");
            push_log_line(&line);
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_log_rotates_around_200kb_and_excludes_usernames() {
        let dir = std::env::temp_dir().join("live_chat_monitor_connlog_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("connection.log");
        let rotated_path = dir.join("connection.log.1");

        // Isi file mendekati batas 200 KB agar penulisan berikutnya memicu rotasi
        std::fs::write(&log_path, vec![b'x'; CONNECTION_LOG_MAX_BYTES as usize]).unwrap();

        append_connection_log_to_path(
            &log_path,
            "ttwid_or_ws",
            1,
            "TtwidMissing",
            "no ttwid cookie for @secret_user_123 (http 200)",
        );

        assert!(rotated_path.exists(), "file lama harus dipindah ke connection.log.1");
        let content = std::fs::read_to_string(&log_path).unwrap();
        assert!(content.contains("stage=ttwid_or_ws"));
        assert!(content.contains("attempt=1"));
        assert!(content.contains("error_kind=TtwidMissing"));
        assert!(
            !content.contains("secret_user_123"),
            "log tidak boleh memuat username pribadi"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
