use crate::diag_log::{self, SelftestTraceEvent};
use crate::providers::tiktok::TikTokProvider;
use crate::providers::{
    ChatMessage, ChatProvider, ConnectionStatus, MessageKind, ProviderStatusUpdate,
    TikTokViewerSnapshot,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub const SELFTEST_POST_CONNECT_SECS: u64 = 60;
pub const SELFTEST_TOTAL_TIMEOUT_SECS: u64 = 120;
const APP_IDENTIFIER: &str = "com.comantmonitor.livechat";

struct SelftestTraceGuard;

impl Drop for SelftestTraceGuard {
    fn drop(&mut self) {
        diag_log::set_selftest_trace_notifier(None);
    }
}

pub fn parse_selftest_arg<I, S>(args: I) -> Option<Result<String, String>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let s = arg.as_ref();
        if s == "--selftest" {
            let Some(next) = iter.next() else {
                return Some(Err("Argumen --selftest memerlukan username TikTok.".to_string()));
            };
            return Some(validate_selftest_username(next.as_ref()));
        }
        if let Some(value) = s.strip_prefix("--selftest=") {
            return Some(validate_selftest_username(value));
        }
    }
    None
}

fn validate_selftest_username(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("--") {
        return Err("Username untuk --selftest tidak valid atau kosong.".to_string());
    }
    let clean = trimmed.trim_start_matches('@').trim();
    if clean.is_empty() {
        return Err("Username untuk --selftest tidak boleh kosong.".to_string());
    }
    if clean.chars().any(char::is_whitespace) {
        return Err("Username untuk --selftest tidak boleh mengandung spasi.".to_string());
    }
    Ok(clean.to_string())
}

pub fn resolve_app_config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join(APP_IDENTIFIER);
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join(APP_IDENTIFIER);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join(APP_IDENTIFIER);
    }
    PathBuf::from(".").join(APP_IDENTIFIER)
}

pub fn parse_retry_number(message: &str) -> Option<u32> {
    let rest = message.split("Mencoba ulang (").nth(1)?;
    let num_str = rest.split('/').next()?;
    num_str.trim().parse::<u32>().ok()
}

fn redact_ascii_key_value(input: &str, key: &str) -> String {
    let mut out = input.to_string();
    let lower_key = key.to_ascii_lowercase();
    let mut search_from = 0usize;

    while search_from < out.len() {
        let slice_lower = out[search_from..].to_ascii_lowercase();
        let Some(rel_idx) = slice_lower.find(&lower_key) else {
            break;
        };
        let val_start = search_from + rel_idx + key.len();
        let val_end = out[val_start..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .map(|offset| val_start + offset)
            .unwrap_or(out.len());
        out.replace_range(val_start..val_end, "[redacted]");
        search_from = val_start + "[redacted]".len();
    }
    out
}

fn redact_target_case_insensitive(input: &str, target: &str) -> String {
    let needle = target.trim().trim_start_matches('@');
    if needle.is_empty() {
        return input.to_string();
    }

    let needle_lower = needle.to_ascii_lowercase();
    if !needle_lower.is_ascii() {
        return input.replace(needle, "[redacted]");
    }

    let mut out = input.to_string();
    let mut search_from = 0usize;
    while search_from < out.len() {
        let tail = &out[search_from..];
        let mut found_pos = None;
        for (byte_idx, _) in tail.char_indices() {
            let candidate_end = byte_idx + needle_lower.len();
            if candidate_end <= tail.len()
                && tail.is_char_boundary(candidate_end)
                && tail[byte_idx..candidate_end].eq_ignore_ascii_case(&needle_lower)
            {
                found_pos = Some((search_from + byte_idx, search_from + candidate_end));
                break;
            }
        }
        let Some((start, end)) = found_pos else {
            break;
        };
        out.replace_range(start..end, "[redacted]");
        search_from = start + "[redacted]".len();
    }
    out
}

pub fn sanitize_selftest_text(raw: &str, target_username: &str) -> String {
    let step1 = diag_log::sanitize_log_detail(raw);
    let step2 = redact_ascii_key_value(&step1, "room_id=");
    redact_target_case_insensitive(&step2, target_username)
}

#[derive(Debug, Clone)]
pub struct SelftestStats {
    pub started_utc: String,
    pub timeline: Vec<String>,
    pub connected: bool,
    pub retry_count: u32,
    pub events_chat: u64,
    pub events_join: u64,
    pub events_share: u64,
    pub events_gift: u64,
    pub viewer_snapshots: u64,
    pub viewer_count_first: Option<u64>,
    pub viewer_count_last: Option<u64>,
    pub top_viewers_count_last: usize,
    pub top_viewers_count_max: usize,
    pub last_error: Option<String>,
    pub end_reason: String,
    pub duration_secs: f64,
    target_username: String,
}

impl SelftestStats {
    pub fn new(target_username: String) -> Self {
        Self {
            started_utc: diag_log::format_utc_timestamp(),
            timeline: Vec::new(),
            connected: false,
            retry_count: 0,
            events_chat: 0,
            events_join: 0,
            events_share: 0,
            events_gift: 0,
            viewer_snapshots: 0,
            viewer_count_first: None,
            viewer_count_last: None,
            top_viewers_count_last: 0,
            top_viewers_count_max: 0,
            last_error: None,
            end_reason: "unknown".to_string(),
            duration_secs: 0.0,
            target_username,
        }
    }

    pub fn record_stage(&mut self, elapsed: Duration, stage: &str, detail: Option<&str>) {
        let secs = elapsed.as_secs_f64();
        let line = match detail {
            Some(d) if !d.is_empty() => {
                let clean = sanitize_selftest_text(d, &self.target_username);
                format!("[+{secs:6.2}s] stage={stage} detail={clean}")
            }
            _ => format!("[+{secs:6.2}s] stage={stage}"),
        };
        self.timeline.push(line);
    }

    pub fn record_chat_message(&mut self, kind: MessageKind) {
        match kind {
            MessageKind::Chat => self.events_chat += 1,
            MessageKind::Join => self.events_join += 1,
            MessageKind::Share => self.events_share += 1,
            MessageKind::Gift => self.events_gift += 1,
        }
    }

    pub fn record_viewer_snapshot(&mut self, snap: &TikTokViewerSnapshot) {
        self.viewer_snapshots += 1;
        if snap.viewer_count > 0 && self.viewer_count_first.is_none() {
            self.viewer_count_first = Some(snap.viewer_count);
        }
        self.viewer_count_last = Some(snap.viewer_count);

        let top_count = snap.viewers.iter().filter(|v| v.is_top).count();
        self.top_viewers_count_last = top_count;
        self.top_viewers_count_max = self.top_viewers_count_max.max(top_count);
    }

    pub fn is_pass(&self) -> bool {
        let total_data = self.events_chat
            + self.events_join
            + self.events_share
            + self.events_gift
            + self.viewer_snapshots;
        self.connected && total_data > 0
    }

    pub fn exit_code(&self) -> i32 {
        if self.is_pass() {
            0
        } else {
            1
        }
    }

    pub fn render_log(&self) -> String {
        use std::fmt::Write;

        let mut out = String::new();
        let _ = writeln!(out, "=== Live Chat Monitor Selftest ===");
        let _ = writeln!(out, "started_utc={}", self.started_utc);
        let _ = writeln!(
            out,
            "limits=post_connect:{}s total_timeout:{}s",
            SELFTEST_POST_CONNECT_SECS, SELFTEST_TOTAL_TIMEOUT_SECS
        );
        let _ = writeln!(out, "duration_secs={:.2}", self.duration_secs);
        let _ = writeln!(out);
        let _ = writeln!(out, "--- Timeline ---");
        if self.timeline.is_empty() {
            let _ = writeln!(out, "(empty)");
        } else {
            for line in &self.timeline {
                let _ = writeln!(out, "{line}");
            }
        }
        let _ = writeln!(out);
        let _ = writeln!(out, "--- Summary ---");
        let _ = writeln!(out, "connected={}", self.connected);
        let _ = writeln!(out, "retry_count={}", self.retry_count);
        let _ = writeln!(out, "events_chat={}", self.events_chat);
        let _ = writeln!(out, "events_join={}", self.events_join);
        let _ = writeln!(out, "events_share={}", self.events_share);
        let _ = writeln!(out, "events_gift={}", self.events_gift);
        let _ = writeln!(out, "viewer_snapshots={}", self.viewer_snapshots);
        let first_text = match self.viewer_count_first {
            Some(v) => v.to_string(),
            None if self.viewer_snapshots > 0 => "0".to_string(),
            None => "none".to_string(),
        };
        let last_text = match self.viewer_count_last {
            Some(v) => v.to_string(),
            None => "none".to_string(),
        };
        let _ = writeln!(out, "viewer_count_first={first_text}");
        let _ = writeln!(out, "viewer_count_last={last_text}");
        let _ = writeln!(out, "top_viewers_count_last={}", self.top_viewers_count_last);
        let _ = writeln!(out, "top_viewers_count_max={}", self.top_viewers_count_max);
        let err_text = self.last_error.as_deref().unwrap_or("none");
        let _ = writeln!(out, "error={err_text}");
        let _ = writeln!(out, "end_reason={}", self.end_reason);
        let result_label = if self.is_pass() { "LULUS" } else { "GAGAL" };
        let _ = writeln!(out, "result={result_label}");
        let _ = writeln!(out, "exit_code={}", self.exit_code());
        out
    }
}

pub fn write_selftest_log(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(path, content.as_bytes()).map_err(|e| e.to_string())
}

pub fn run_if_requested() -> Option<i32> {
    let parsed = parse_selftest_arg(std::env::args().skip(1))?;
    let config_dir = resolve_app_config_dir();
    let log_path = config_dir.join("selftest.log");

    let username = match parsed {
        Ok(u) => u,
        Err(err) => {
            let mut stats = SelftestStats::new(String::new());
            stats.record_stage(Duration::ZERO, "error", Some(&err));
            stats.last_error = Some(err);
            stats.end_reason = "invalid_argument".to_string();
            let _ = write_selftest_log(&log_path, &stats.render_log());
            return Some(1);
        }
    };

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            let mut stats = SelftestStats::new(username);
            stats.last_error = Some(format!("runtime init failed: {err}"));
            stats.end_reason = "runtime_error".to_string();
            let _ = write_selftest_log(&log_path, &stats.render_log());
            return Some(1);
        }
    };

    let code = rt.block_on(run_selftest_async(username, config_dir));
    Some(code)
}

async fn run_selftest_async(username: String, config_dir: PathBuf) -> i32 {
    let connection_log_path = config_dir.join("connection.log");
    let selftest_log_path = config_dir.join("selftest.log");
    diag_log::init_headless(connection_log_path);

    let (trace_tx, mut trace_rx) = mpsc::unbounded_channel::<SelftestTraceEvent>();
    diag_log::set_selftest_trace_notifier(Some(trace_tx));
    let _trace_guard = SelftestTraceGuard;

    let (chat_tx, mut chat_rx) = mpsc::channel::<ChatMessage>(256);
    let (status_tx, mut status_rx) = mpsc::unbounded_channel::<ProviderStatusUpdate>();
    let (viewer_tx, mut viewer_rx) = mpsc::unbounded_channel::<TikTokViewerSnapshot>();

    let show_gifts = Arc::new(AtomicBool::new(true));
    let show_joins = Arc::new(AtomicBool::new(true));
    let show_shares = Arc::new(AtomicBool::new(true));

    let started = Instant::now();
    let mut stats = SelftestStats::new(username.clone());
    stats.record_stage(Duration::ZERO, "selftest_start", None);

    let provider = TikTokProvider::new(
        username,
        show_gifts,
        show_joins,
        show_shares,
        status_tx,
        viewer_tx,
    );
    let mut provider_handle = tokio::spawn(async move { provider.run(chat_tx).await });
    let mut provider_finished = false;

    let total_deadline = tokio::time::sleep(Duration::from_secs(SELFTEST_TOTAL_TIMEOUT_SECS));
    tokio::pin!(total_deadline);
    let mut post_connect_deadline: Option<Pin<Box<tokio::time::Sleep>>> = None;

    loop {
        tokio::select! {
            biased;
            Some(trace) = trace_rx.recv() => {
                handle_trace_event(&mut stats, started.elapsed(), trace);
            }
            Some(status) = status_rx.recv() => {
                handle_status_update(
                    &mut stats,
                    started.elapsed(),
                    status,
                    &mut post_connect_deadline,
                );
            }
            Some(msg) = chat_rx.recv() => {
                stats.record_chat_message(msg.kind);
            }
            Some(snap) = viewer_rx.recv() => {
                stats.record_viewer_snapshot(&snap);
            }
            res = &mut provider_handle, if !provider_finished => {
                provider_finished = true;
                match res {
                    Ok(Ok(())) => {
                        stats.end_reason = "provider_ended".to_string();
                        stats.record_stage(started.elapsed(), "provider_ended", None);
                    }
                    Ok(Err(err)) => {
                        let clean = sanitize_selftest_text(&err, &stats.target_username);
                        stats.last_error = Some(clean.clone());
                        stats.end_reason = "provider_error".to_string();
                        stats.record_stage(started.elapsed(), "error", Some(&clean));
                    }
                    Err(join_err) => {
                        let clean = sanitize_selftest_text(&join_err.to_string(), &stats.target_username);
                        stats.last_error = Some(clean.clone());
                        stats.end_reason = "provider_panicked".to_string();
                        stats.record_stage(started.elapsed(), "error", Some(&clean));
                    }
                }
                break;
            }
            () = async {
                if let Some(sleep) = post_connect_deadline.as_mut() {
                    sleep.as_mut().await;
                }
            }, if post_connect_deadline.is_some() => {
                stats.end_reason = "window_60s_complete".to_string();
                stats.record_stage(started.elapsed(), "window_60s_complete", None);
                break;
            }
            () = &mut total_deadline => {
                stats.end_reason = "timeout_total_120s".to_string();
                stats.record_stage(started.elapsed(), "timeout_total_120s", None);
                break;
            }
        }
    }

    if !provider_finished {
        provider_handle.abort();
        let _ = provider_handle.await;
    }

    while let Ok(trace) = trace_rx.try_recv() {
        handle_trace_event(&mut stats, started.elapsed(), trace);
    }
    while let Ok(status) = status_rx.try_recv() {
        handle_status_update(&mut stats, started.elapsed(), status, &mut post_connect_deadline);
    }
    while let Ok(msg) = chat_rx.try_recv() {
        stats.record_chat_message(msg.kind);
    }
    while let Ok(snap) = viewer_rx.try_recv() {
        stats.record_viewer_snapshot(&snap);
    }

    stats.duration_secs = started.elapsed().as_secs_f64();
    let _ = write_selftest_log(&selftest_log_path, &stats.render_log());
    stats.exit_code()
}

fn handle_trace_event(stats: &mut SelftestStats, elapsed: Duration, event: SelftestTraceEvent) {
    match event {
        SelftestTraceEvent::FetchingRoomId => stats.record_stage(elapsed, "fetching_room_id", None),
        SelftestTraceEvent::RoomFound => stats.record_stage(elapsed, "room_found", None),
        SelftestTraceEvent::TtwidRetry { detail } => {
            stats.record_stage(elapsed, "ttwid_retry", Some(&detail))
        }
        SelftestTraceEvent::TtwidFailed { detail } => {
            stats.record_stage(elapsed, "ttwid_failed", Some(&detail))
        }
        SelftestTraceEvent::WebSocketOpen => stats.record_stage(elapsed, "websocket_open", None),
        SelftestTraceEvent::RoomEntryConfirmed => {
            stats.record_stage(elapsed, "room_entry_confirmed", None)
        }
        SelftestTraceEvent::Error { detail } => {
            stats.record_stage(elapsed, "trace_error", Some(&detail))
        }
    }
}

fn handle_status_update(
    stats: &mut SelftestStats,
    elapsed: Duration,
    update: ProviderStatusUpdate,
    post_connect_deadline: &mut Option<Pin<Box<tokio::time::Sleep>>>,
) {
    let msg = update.message.unwrap_or_default();
    match update.status {
        ConnectionStatus::Connected => {
            if !stats.connected {
                stats.connected = true;
                stats.record_stage(elapsed, "status_connected", None);
                *post_connect_deadline = Some(Box::pin(tokio::time::sleep(Duration::from_secs(
                    SELFTEST_POST_CONNECT_SECS,
                ))));
            }
        }
        ConnectionStatus::Connecting => {
            if let Some(n) = parse_retry_number(&msg) {
                stats.retry_count = stats.retry_count.max(n);
                stats.record_stage(elapsed, "retry_attempt", Some(&format!("{n}/3")));
            }
        }
        ConnectionStatus::Error => {
            let clean = sanitize_selftest_text(&msg, &stats.target_username);
            stats.last_error = Some(clean.clone());
            stats.record_stage(elapsed, "error", Some(&clean));
        }
        ConnectionStatus::Disconnected => {
            stats.record_stage(elapsed, "disconnected", None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::TikTokViewerEntry;

    #[test]
    fn parse_selftest_arg_handles_valid_missing_and_invalid_inputs() {
        assert_eq!(parse_selftest_arg(["--demo"]), None);
        assert_eq!(parse_selftest_arg(Vec::<&str>::new()), None);
        assert_eq!(
            parse_selftest_arg(["--selftest", " @streamer_ok "]),
            Some(Ok("streamer_ok".to_string()))
        );
        assert_eq!(
            parse_selftest_arg(["--selftest=streamer_eq"]),
            Some(Ok("streamer_eq".to_string()))
        );
        assert!(matches!(parse_selftest_arg(["--selftest"]), Some(Err(_))));
        assert!(matches!(
            parse_selftest_arg(["--selftest", "--demo"]),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_selftest_arg(["--selftest", "bad name"]),
            Some(Err(_))
        ));
    }

    #[test]
    fn parse_retry_number_extracts_attempt_count() {
        assert_eq!(parse_retry_number("Mencoba ulang (1/3) dalam 5 dtk..."), Some(1));
        assert_eq!(parse_retry_number("Mencoba ulang (3/3)..."), Some(3));
        assert_eq!(parse_retry_number("Menghubungkan ke @abc..."), None);
    }

    #[test]
    fn sanitize_selftest_text_redacts_target_username_and_room_id() {
        let cleaned = sanitize_selftest_text(
            "failed for Rahasia_Streamer room_id=765432109876 @viewer_lain",
            "rahasia_streamer",
        );
        assert!(!cleaned.to_ascii_lowercase().contains("rahasia_streamer"));
        assert!(!cleaned.contains("765432109876"));
        assert!(!cleaned.contains("viewer_lain"));
        assert!(cleaned.contains("[redacted]"));
    }

    #[test]
    fn selftest_stats_requires_connected_and_data_to_pass_and_excludes_pii() {
        let mut stats = SelftestStats::new("rahasia_streamer".to_string());
        assert!(!stats.is_pass());
        assert_eq!(stats.exit_code(), 1);

        // Data saja tanpa status connected -> tetap gagal
        stats.record_chat_message(MessageKind::Chat);
        assert!(!stats.is_pass());

        // Connected dengan 0 data -> tetap gagal
        let mut only_conn = SelftestStats::new("rahasia_streamer".to_string());
        only_conn.connected = true;
        assert!(!only_conn.is_pass());
        assert_eq!(only_conn.exit_code(), 1);

        // Skenario lengkap lulus
        stats.connected = true;
        stats.retry_count = 2;
        stats.record_stage(Duration::from_millis(500), "room_found", None);
        stats.record_stage(Duration::from_millis(1200), "ttwid_retry", Some("attempt=1 status=200"));
        stats.record_stage(Duration::from_millis(2400), "websocket_open", None);
        stats.record_chat_message(MessageKind::Join);
        stats.record_chat_message(MessageKind::Share);
        stats.record_chat_message(MessageKind::Gift);

        // Snapshot awal 0 dari event chat sebelum RoomUserSeq
        stats.record_viewer_snapshot(&TikTokViewerSnapshot {
            viewer_count: 0,
            viewer_count_text: "0".to_string(),
            source_label: "Aktif terbaru".to_string(),
            viewers: vec![TikTokViewerEntry {
                username: "rahasia_penonton".to_string(),
                display_name: "Rahasia Penonton".to_string(),
                is_top: false,
            }],
        });
        stats.record_viewer_snapshot(&TikTokViewerSnapshot {
            viewer_count: 150,
            viewer_count_text: "150".to_string(),
            source_label: "Top & aktif".to_string(),
            viewers: vec![
                TikTokViewerEntry {
                    username: "rahasia_top1".to_string(),
                    display_name: "Rahasia Top1".to_string(),
                    is_top: true,
                },
                TikTokViewerEntry {
                    username: "rahasia_top2".to_string(),
                    display_name: "Rahasia Top2".to_string(),
                    is_top: true,
                },
            ],
        });
        stats.record_viewer_snapshot(&TikTokViewerSnapshot {
            viewer_count: 185,
            viewer_count_text: "185".to_string(),
            source_label: "Top & aktif".to_string(),
            viewers: vec![TikTokViewerEntry {
                username: "rahasia_top1".to_string(),
                display_name: "Rahasia Top1".to_string(),
                is_top: true,
            }],
        });
        stats.last_error = Some(sanitize_selftest_text(
            "transient error for rahasia_streamer",
            "rahasia_streamer",
        ));
        stats.end_reason = "window_60s_complete".to_string();
        stats.duration_secs = 62.4;

        assert!(stats.is_pass());
        assert_eq!(stats.exit_code(), 0);
        assert_eq!(stats.viewer_count_first, Some(150));
        assert_eq!(stats.viewer_count_last, Some(185));
        assert_eq!(stats.top_viewers_count_last, 1);
        assert_eq!(stats.top_viewers_count_max, 2);

        let log = stats.render_log();
        assert!(log.contains("stage=room_found"));
        assert!(log.contains("stage=ttwid_retry"));
        assert!(log.contains("stage=websocket_open"));
        assert!(log.contains("retry_count=2"));
        assert!(log.contains("events_chat=1"));
        assert!(log.contains("events_join=1"));
        assert!(log.contains("events_share=1"));
        assert!(log.contains("events_gift=1"));
        assert!(log.contains("viewer_count_first=150"));
        assert!(log.contains("viewer_count_last=185"));
        assert!(log.contains("top_viewers_count_last=1"));
        assert!(log.contains("top_viewers_count_max=2"));
        assert!(log.contains("result=LULUS"));
        assert!(log.contains("exit_code=0"));
        assert!(!log.to_ascii_lowercase().contains("rahasia_streamer"));
        assert!(!log.to_ascii_lowercase().contains("rahasia_penonton"));
        assert!(!log.to_ascii_lowercase().contains("rahasia_top1"));
        assert!(!log.to_ascii_lowercase().contains("rahasia_top2"));
    }

    #[test]
    fn write_selftest_log_writes_content_creating_parent_dir() {
        let dir = std::env::temp_dir().join("live_chat_monitor_selftest_write");
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("selftest.log");
        write_selftest_log(&path, "result=LULUS\n").unwrap();
        let read_back = fs::read_to_string(&path).unwrap();
        assert_eq!(read_back, "result=LULUS\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
