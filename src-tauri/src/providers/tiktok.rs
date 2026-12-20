use crate::diag_log;
use crate::providers::{
    current_unix_ms, format_viewer_count, ChatMessage, ChatProvider, ConnectionStatus,
    IdDeduplicator, MessageKind, Platform, ProviderStatusUpdate, TikTokViewerEntry,
    TikTokViewerSnapshot,
};
use piratetok_live_rs::errors::TikTokLiveError;
use piratetok_live_rs::structs::proto::messages::WebcastRoomUserSeqMessage;
use piratetok_live_rs::structs::proto::user::UserIdentity;
use piratetok_live_rs::structs::TikTokLiveEvent;
use piratetok_live_rs::TikTokLive;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const INITIAL_RETRY_DELAYS_SECS: [u64; 3] = [5, 15, 45];
const MAX_JOINS_PER_SEC: usize = 3;
const JOIN_DEDUP_WINDOW: Duration = Duration::from_secs(30);
const SHARE_DEDUP_WINDOW: Duration = Duration::from_secs(30);
const JOIN_RATE_WINDOW: Duration = Duration::from_secs(1);
const MAX_PANEL_VIEWERS: usize = 50;
const MAX_ACTIVE_VIEWER_HISTORY: usize = 80;
const ACTIVE_VIEWER_TTL: Duration = Duration::from_secs(300);
const VIEWER_EMIT_MIN_INTERVAL: Duration = Duration::from_secs(2);
const REJECTION_MESSAGE: &str = "TikTok menolak koneksi. Tunggu beberapa menit lalu coba lagi.";

fn initial_retry_delay_secs(retry_number: u32) -> Option<u64> {
    let idx = retry_number.checked_sub(1)? as usize;
    INITIAL_RETRY_DELAYS_SECS.get(idx).copied()
}

struct WsNotifierGuard;

impl Drop for WsNotifierGuard {
    fn drop(&mut self) {
        diag_log::set_ws_open_notifier(None);
    }
}

enum AttemptOutcome {
    TransientDisconnect {
        stage: &'static str,
        error_kind: &'static str,
        detail: String,
        was_connected: bool,
    },
    PermanentError {
        stage: &'static str,
        error_kind: &'static str,
        user_message: String,
        detail: String,
    },
    StreamEnded(String),
    ReceiverClosed,
}

struct ShareGate {
    recent_names: HashMap<String, Instant>,
}

impl ShareGate {
    fn new() -> Self {
        Self {
            recent_names: HashMap::new(),
        }
    }

    fn allow_at(&mut self, username_key: &str, now: Instant) -> bool {
        let normalized = username_key.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return false;
        }
        if self.recent_names.len() > 256 {
            self.recent_names
                .retain(|_, seen_at| now.saturating_duration_since(*seen_at) < SHARE_DEDUP_WINDOW);
        }
        if let Some(&seen_at) = self.recent_names.get(&normalized) {
            if now.saturating_duration_since(seen_at) < SHARE_DEDUP_WINDOW {
                return false;
            }
        }
        self.recent_names.insert(normalized, now);
        true
    }
}

struct JoinGate {
    recent_timestamps: VecDeque<Instant>,
    recent_names: HashMap<String, Instant>,
}

impl JoinGate {
    fn new() -> Self {
        Self {
            recent_timestamps: VecDeque::with_capacity(MAX_JOINS_PER_SEC),
            recent_names: HashMap::new(),
        }
    }

    fn allow_at(&mut self, username_key: &str, now: Instant) -> bool {
        let normalized = username_key.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return false;
        }

        if self.recent_names.len() > 256 {
            self.recent_names
                .retain(|_, seen_at| now.saturating_duration_since(*seen_at) < JOIN_DEDUP_WINDOW);
        }

        if let Some(&seen_at) = self.recent_names.get(&normalized) {
            if now.saturating_duration_since(seen_at) < JOIN_DEDUP_WINDOW {
                return false;
            }
        }

        while let Some(&front) = self.recent_timestamps.front() {
            if now.saturating_duration_since(front) >= JOIN_RATE_WINDOW {
                self.recent_timestamps.pop_front();
            } else {
                break;
            }
        }

        if self.recent_timestamps.len() >= MAX_JOINS_PER_SEC {
            return false;
        }

        self.recent_timestamps.push_back(now);
        self.recent_names.insert(normalized, now);
        true
    }
}

struct ViewerTracker {
    viewer_count: u64,
    has_room_user_seq: bool,
    top_viewers: Vec<TikTokViewerEntry>,
    recent_active: VecDeque<(String, String, String, Instant)>,
    last_emitted: Option<TikTokViewerSnapshot>,
    last_emit_at: Option<Instant>,
    dirty: bool,
}

impl ViewerTracker {
    fn new() -> Self {
        Self {
            viewer_count: 0,
            has_room_user_seq: false,
            top_viewers: Vec::new(),
            recent_active: VecDeque::with_capacity(MAX_ACTIVE_VIEWER_HISTORY),
            last_emitted: None,
            last_emit_at: None,
            dirty: false,
        }
    }

    fn on_room_user_seq(&mut self, msg: &WebcastRoomUserSeqMessage) {
        self.has_room_user_seq = true;
        self.viewer_count = msg.viewer_count.max(0) as u64;

        let mut next_top = Vec::new();
        let mut seen = HashSet::new();
        for contributor in msg.top_viewers() {
            let Some(user) = contributor.user.as_ref() else {
                continue;
            };
            let Some((username, display_name)) = extract_top_viewer_identity(user) else {
                continue;
            };
            let key = username.to_ascii_lowercase();
            if seen.insert(key) {
                next_top.push(TikTokViewerEntry {
                    username,
                    display_name,
                    is_top: true,
                });
                if next_top.len() >= MAX_PANEL_VIEWERS {
                    break;
                }
            }
        }
        self.top_viewers = next_top;
        self.dirty = true;
    }

    fn on_member_count(&mut self, member_count: i32) {
        if !self.has_room_user_seq && member_count > 0 {
            let count = member_count as u64;
            if self.viewer_count != count {
                self.viewer_count = count;
                self.dirty = true;
            }
        }
    }

    fn record_active_user(&mut self, user: Option<&UserIdentity>, now: Instant) {
        let Some((username, display_name, _)) = extract_real_join_user(user) else {
            return;
        };
        let key = username.to_ascii_lowercase();
        if let Some(pos) = self.recent_active.iter().position(|(k, _, _, _)| k == &key) {
            self.recent_active.remove(pos);
        }
        self.recent_active
            .push_front((key, username, display_name, now));
        while self.recent_active.len() > MAX_ACTIVE_VIEWER_HISTORY {
            self.recent_active.pop_back();
        }
        self.dirty = true;
    }

    fn next_flush_deadline(&self) -> Option<Instant> {
        if !self.dirty {
            return None;
        }
        match self.last_emit_at {
            None => Some(Instant::now()),
            Some(last) => Some(last + VIEWER_EMIT_MIN_INTERVAL),
        }
    }

    fn build_snapshot(&mut self, now: Instant) -> TikTokViewerSnapshot {
        self.recent_active
            .retain(|(_, _, _, seen_at)| now.saturating_duration_since(*seen_at) < ACTIVE_VIEWER_TTL);

        let mut viewers = Vec::with_capacity(MAX_PANEL_VIEWERS);
        let mut seen = HashSet::with_capacity(MAX_PANEL_VIEWERS);
        let mut top_count = 0usize;
        let mut active_count = 0usize;

        for entry in &self.top_viewers {
            if viewers.len() >= MAX_PANEL_VIEWERS {
                break;
            }
            let key = entry.username.to_ascii_lowercase();
            if seen.insert(key) {
                viewers.push(entry.clone());
                top_count += 1;
            }
        }

        for (key, username, display_name, _) in &self.recent_active {
            if viewers.len() >= MAX_PANEL_VIEWERS {
                break;
            }
            if seen.insert(key.clone()) {
                viewers.push(TikTokViewerEntry {
                    username: username.clone(),
                    display_name: display_name.clone(),
                    is_top: false,
                });
                active_count += 1;
            }
        }

        let source_label = match (top_count > 0, active_count > 0) {
            (true, true) => "Top & aktif",
            (true, false) => "Top penonton",
            (false, true) => "Aktif terbaru",
            (false, false) => "Top penonton",
        }
        .to_string();

        TikTokViewerSnapshot {
            viewer_count: self.viewer_count,
            viewer_count_text: format_viewer_count(self.viewer_count as i64),
            source_label,
            viewers,
        }
    }

    fn take_if_ready(&mut self, now: Instant) -> Option<TikTokViewerSnapshot> {
        if !self.dirty {
            return None;
        }
        if let Some(last) = self.last_emit_at {
            if now.saturating_duration_since(last) < VIEWER_EMIT_MIN_INTERVAL {
                return None;
            }
        }
        self.dirty = false;
        let snapshot = self.build_snapshot(now);
        if self.last_emitted.as_ref() == Some(&snapshot) {
            return None;
        }
        self.last_emit_at = Some(now);
        self.last_emitted = Some(snapshot.clone());
        Some(snapshot)
    }
}

pub struct TikTokProvider {
    username: String,
    show_gifts: Arc<AtomicBool>,
    show_joins: Arc<AtomicBool>,
    show_shares: Arc<AtomicBool>,
    status_tx: mpsc::UnboundedSender<ProviderStatusUpdate>,
    viewer_tx: mpsc::UnboundedSender<TikTokViewerSnapshot>,
}

impl TikTokProvider {
    pub fn new(
        username: String,
        show_gifts: Arc<AtomicBool>,
        show_joins: Arc<AtomicBool>,
        show_shares: Arc<AtomicBool>,
        status_tx: mpsc::UnboundedSender<ProviderStatusUpdate>,
        viewer_tx: mpsc::UnboundedSender<TikTokViewerSnapshot>,
    ) -> Self {
        Self {
            username: username.trim().trim_start_matches('@').to_string(),
            show_gifts,
            show_joins,
            show_shares,
            status_tx,
            viewer_tx,
        }
    }

    fn emit_status(&self, status: ConnectionStatus, message: Option<String>) {
        let _ = self.status_tx.send(ProviderStatusUpdate { status, message });
    }

    fn maybe_emit_viewers(&self, tracker: &mut ViewerTracker, now: Instant) {
        if let Some(snapshot) = tracker.take_if_ready(now) {
            let _ = self.viewer_tx.send(snapshot);
        }
    }

    async fn run_single_attempt(
        &self,
        attempt: u32,
        tx: &mpsc::Sender<ChatMessage>,
        dedup: &mut IdDeduplicator,
        join_gate: &mut JoinGate,
        share_gate: &mut ShareGate,
        fallback_seq: &mut u64,
    ) -> AttemptOutcome {
        diag_log::clear_last_reason();

        let (ws_open_tx, mut ws_open_rx) = mpsc::unbounded_channel::<()>();
        diag_log::set_ws_open_notifier(Some(ws_open_tx));
        let _guard = WsNotifierGuard;

        // max_retries(0): kontrol retry terbatas & klasifikasi error sepenuhnya ada di outer loop kita
        let mut stream = match TikTokLive::builder(&self.username).max_retries(0).connect().await {
            Ok(stream) => stream,
            Err(err) => {
                return classify_connect_error(&err);
            }
        };

        let mut ws_confirmed = false;
        let mut viewer_tracker = ViewerTracker::new();

        loop {
            let flush_deadline = viewer_tracker.next_flush_deadline();
            tokio::select! {
                biased;
                Some(()) = ws_open_rx.recv(), if !ws_confirmed => {
                    ws_confirmed = true;
                    diag_log::clear_last_reason();
                    diag_log::record_connection_event("connected", attempt, "None", "websocket confirmed");
                    diag_log::push_log_line(&format!(
                        "[INFO][tiktok_provider] WebSocket terbuka, terhubung ke @{}",
                        self.username
                    ));
                    self.emit_status(
                        ConnectionStatus::Connected,
                        Some(format!("Terhubung ke @{}", self.username)),
                    );
                }
                _ = async {
                    if let Some(deadline) = flush_deadline {
                        tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                    }
                }, if flush_deadline.is_some() => {
                    self.maybe_emit_viewers(&mut viewer_tracker, Instant::now());
                }
                event_res = stream.next_event() => {
                    match event_res {
                        Ok(TikTokLiveEvent::Connected { room_id }) => {
                            // Room ID ditemukan; tunggu WebSocket benar-benar terbuka sebelum status Terhubung
                            diag_log::push_log_line(&format!(
                                "[INFO][tiktok_provider] Room ditemukan untuk @{} (room_id={room_id}), membuka WebSocket...",
                                self.username
                            ));
                            if !ws_confirmed {
                                self.emit_status(
                                    ConnectionStatus::Connecting,
                                    Some(format!("Room ditemukan, membuka WebSocket @{ }...", self.username)),
                                );
                            }
                        }
                        Ok(TikTokLiveEvent::Reconnecting { .. }) => {
                            // Tidak dipakai karena max_retries(0)
                        }
                        Ok(TikTokLiveEvent::RoomUserSeq(seq)) => {
                            if !ws_confirmed {
                                ws_confirmed = true;
                                diag_log::clear_last_reason();
                                self.emit_status(
                                    ConnectionStatus::Connected,
                                    Some(format!("Terhubung ke @{}", self.username)),
                                );
                            }
                            viewer_tracker.on_room_user_seq(&seq);
                            self.maybe_emit_viewers(&mut viewer_tracker, Instant::now());
                        }
                        Ok(TikTokLiveEvent::Chat(chat)) => {
                            if !ws_confirmed {
                                ws_confirmed = true;
                                diag_log::clear_last_reason();
                                self.emit_status(
                                    ConnectionStatus::Connected,
                                    Some(format!("Terhubung ke @{}", self.username)),
                                );
                            }

                            let now = Instant::now();
                            viewer_tracker.record_active_user(chat.user.as_ref(), now);
                            self.maybe_emit_viewers(&mut viewer_tracker, now);

                            let text = chat.comment.trim();
                            if text.is_empty() {
                                continue;
                            }

                            let (username, display_name, badges) = extract_user_info(chat.user.as_ref());
                            let timestamp = chat
                                .common
                                .as_ref()
                                .map(|c| c.create_time)
                                .filter(|&t| t > 0)
                                .unwrap_or_else(current_unix_ms);

                            let msg_id = chat
                                .common
                                .as_ref()
                                .map(|c| c.msg_id)
                                .filter(|&id| id != 0)
                                .map(|id| format!("tt-chat-{id}"))
                                .unwrap_or_else(|| {
                                    *fallback_seq += 1;
                                    format!("tt-chat-seq-{timestamp}-{}", *fallback_seq)
                                });

                            if !dedup.insert(msg_id.clone()) {
                                continue;
                            }

                            let message = ChatMessage {
                                id: msg_id,
                                platform: Platform::TikTok,
                                kind: MessageKind::Chat,
                                username,
                                display_name,
                                text: text.to_string(),
                                parts: None,
                                timestamp,
                                badges,
                                is_gift: false,
                            };

                            if tx.send(message).await.is_err() {
                                return AttemptOutcome::ReceiverClosed;
                            }
                        }
                        Ok(TikTokLiveEvent::Gift(gift)) => {
                            if !ws_confirmed {
                                ws_confirmed = true;
                                diag_log::clear_last_reason();
                                self.emit_status(
                                    ConnectionStatus::Connected,
                                    Some(format!("Terhubung ke @{}", self.username)),
                                );
                            }

                            let now = Instant::now();
                            viewer_tracker.record_active_user(gift.user.as_ref(), now);
                            self.maybe_emit_viewers(&mut viewer_tracker, now);

                            if !self.show_gifts.load(Ordering::Relaxed) {
                                continue;
                            }
                            if gift.is_combo_gift() && !gift.is_streak_over() {
                                continue;
                            }

                            let (username, display_name, badges) = extract_user_info(gift.user.as_ref());
                            let gift_name = gift
                                .gift_details
                                .as_ref()
                                .map(|g| g.gift_name.as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Gift");
                            let count = gift.repeat_count.max(1);
                            let diamonds = gift.diamond_total();
                            let text = if diamonds > 0 {
                                format!("mengirim {gift_name} x{count} ({diamonds} koin)")
                            } else {
                                format!("mengirim {gift_name} x{count}")
                            };

                            let timestamp = gift
                                .common
                                .as_ref()
                                .map(|c| c.create_time)
                                .filter(|&t| t > 0)
                                .unwrap_or_else(current_unix_ms);

                            let msg_id = gift
                                .common
                                .as_ref()
                                .map(|c| c.msg_id)
                                .filter(|&id| id != 0)
                                .map(|id| format!("tt-gift-{id}"))
                                .unwrap_or_else(|| {
                                    *fallback_seq += 1;
                                    format!("tt-gift-seq-{timestamp}-{}", *fallback_seq)
                                });

                            if !dedup.insert(msg_id.clone()) {
                                continue;
                            }

                            let message = ChatMessage {
                                id: msg_id,
                                platform: Platform::TikTok,
                                kind: MessageKind::Gift,
                                username,
                                display_name,
                                text,
                                parts: None,
                                timestamp,
                                badges,
                                is_gift: true,
                            };

                            if tx.send(message).await.is_err() {
                                return AttemptOutcome::ReceiverClosed;
                            }
                        }
                        Ok(TikTokLiveEvent::Join(member)) => {
                            if !ws_confirmed {
                                ws_confirmed = true;
                                diag_log::clear_last_reason();
                                self.emit_status(
                                    ConnectionStatus::Connected,
                                    Some(format!("Terhubung ke @{}", self.username)),
                                );
                            }

                            let now = Instant::now();
                            viewer_tracker.on_member_count(member.member_count);
                            viewer_tracker.record_active_user(member.user.as_ref(), now);
                            self.maybe_emit_viewers(&mut viewer_tracker, now);

                            if !self.show_joins.load(Ordering::Relaxed) {
                                continue;
                            }

                            let Some((username, display_name, badges)) =
                                extract_real_join_user(member.user.as_ref())
                            else {
                                continue;
                            };

                            if !join_gate.allow_at(&username, now) {
                                continue;
                            }

                            let timestamp = member
                                .common
                                .as_ref()
                                .map(|c| c.create_time)
                                .filter(|&t| t > 0)
                                .unwrap_or_else(current_unix_ms);

                            let msg_id = member
                                .common
                                .as_ref()
                                .map(|c| c.msg_id)
                                .filter(|&id| id != 0)
                                .map(|id| format!("tt-join-{id}"))
                                .unwrap_or_else(|| {
                                    *fallback_seq += 1;
                                    format!("tt-join-seq-{timestamp}-{}", *fallback_seq)
                                });

                            if !dedup.insert(msg_id.clone()) {
                                continue;
                            }

                            let message = ChatMessage {
                                id: msg_id,
                                platform: Platform::TikTok,
                                kind: MessageKind::Join,
                                username,
                                display_name,
                                text: "Joined live".to_string(),
                                parts: None,
                                timestamp,
                                badges,
                                is_gift: false,
                            };

                            if tx.send(message).await.is_err() {
                                return AttemptOutcome::ReceiverClosed;
                            }
                        }
                        Ok(TikTokLiveEvent::Share(social)) => {
                            if !ws_confirmed {
                                ws_confirmed = true;
                                diag_log::clear_last_reason();
                                diag_log::record_connection_event("connected", attempt, "None", "share event received");
                                self.emit_status(
                                    ConnectionStatus::Connected,
                                    Some(format!("Terhubung ke @{}", self.username)),
                                );
                            }

                            let now = Instant::now();
                            viewer_tracker.record_active_user(social.user.as_ref(), now);
                            self.maybe_emit_viewers(&mut viewer_tracker, now);

                            if !self.show_shares.load(Ordering::Relaxed) {
                                continue;
                            }

                            let Some((username, display_name, badges)) =
                                extract_real_join_user(social.user.as_ref())
                            else {
                                continue;
                            };

                            if !share_gate.allow_at(&username, now) {
                                continue;
                            }

                            let timestamp = social
                                .common
                                .as_ref()
                                .map(|c| c.create_time)
                                .filter(|&t| t > 0)
                                .unwrap_or_else(current_unix_ms);

                            let msg_id = social
                                .common
                                .as_ref()
                                .map(|c| c.msg_id)
                                .filter(|&id| id != 0)
                                .map(|id| format!("tt-share-{id}"))
                                .unwrap_or_else(|| {
                                    *fallback_seq += 1;
                                    format!("tt-share-seq-{timestamp}-{}", *fallback_seq)
                                });

                            if !dedup.insert(msg_id.clone()) {
                                continue;
                            }

                            let message = ChatMessage {
                                id: msg_id,
                                platform: Platform::TikTok,
                                kind: MessageKind::Share,
                                username,
                                display_name,
                                text: "Shared live".to_string(),
                                parts: None,
                                timestamp,
                                badges,
                                is_gift: false,
                            };

                            if tx.send(message).await.is_err() {
                                return AttemptOutcome::ReceiverClosed;
                            }
                        }
                        Ok(TikTokLiveEvent::Like(like)) => {
                            let now = Instant::now();
                            viewer_tracker.record_active_user(like.user.as_ref(), now);
                            self.maybe_emit_viewers(&mut viewer_tracker, now);
                        }
                        Ok(TikTokLiveEvent::Social(social)) => {
                            let now = Instant::now();
                            viewer_tracker.record_active_user(social.user.as_ref(), now);
                            self.maybe_emit_viewers(&mut viewer_tracker, now);
                        }
                        Ok(TikTokLiveEvent::LiveEnded(ctrl)) => {
                            let msg = format!(
                                "Live @{} telah berakhir (action={}).",
                                self.username, ctrl.action
                            );
                            diag_log::push_log_line(&format!("[INFO][tiktok_provider] {msg}"));
                            diag_log::record_connection_event(
                                "live_ended",
                                attempt,
                                "LiveEnded",
                                &format!("action={}", ctrl.action),
                            );
                            return AttemptOutcome::StreamEnded(msg);
                        }
                        Ok(TikTokLiveEvent::Disconnected) => {
                            let detail = diag_log::last_reason();
                            return classify_disconnect_reason(ws_confirmed, detail.as_deref(), None);
                        }
                        Ok(_) => {
                            // Abaikan follow, UnauthorizedMember, heartbeat, dll.
                        }
                        Err(TikTokLiveError::ConnectionClosed) => {
                            let detail = diag_log::last_reason();
                            return classify_disconnect_reason(ws_confirmed, detail.as_deref(), None);
                        }
                        Err(err) => {
                            let detail = diag_log::last_reason();
                            return classify_disconnect_reason(
                                ws_confirmed,
                                detail.as_deref(),
                                Some(&err),
                            );
                        }
                    }
                }
            }
        }
    }
}

impl ChatProvider for TikTokProvider {
    async fn run(&self, tx: mpsc::Sender<ChatMessage>) -> Result<(), String> {
        if self.username.is_empty() {
            let msg = "Username TikTok tidak boleh kosong.".to_string();
            diag_log::push_log_line(&format!("[ERROR][tiktok_provider] {msg}"));
            self.emit_status(ConnectionStatus::Error, Some(msg.clone()));
            return Err(msg);
        }

        if self.username.chars().any(char::is_whitespace) {
            let msg = format!(
                "Format username '{}' tidak valid (tidak boleh mengandung spasi).",
                self.username
            );
            diag_log::push_log_line(&format!("[ERROR][tiktok_provider] {msg}"));
            self.emit_status(ConnectionStatus::Error, Some(msg.clone()));
            return Err(msg);
        }

        let mut dedup = IdDeduplicator::new(1000);
        let mut join_gate = JoinGate::new();
        let mut share_gate = ShareGate::new();
        let mut fallback_seq: u64 = 0;
        let mut attempt: u32 = 1;
        let mut retry_count: u32 = 0;

        loop {
            diag_log::push_log_line(&format!(
                "[INFO][tiktok_provider] Menghubungkan ke @{} (percobaan #{attempt})...",
                self.username
            ));
            if retry_count == 0 {
                self.emit_status(
                    ConnectionStatus::Connecting,
                    Some(format!("Menghubungkan ke @{}...", self.username)),
                );
            } else {
                self.emit_status(
                    ConnectionStatus::Connecting,
                    Some(format!("Mencoba ulang ({retry_count}/3)...")),
                );
            }

            match self
                .run_single_attempt(
                    attempt,
                    &tx,
                    &mut dedup,
                    &mut join_gate,
                    &mut share_gate,
                    &mut fallback_seq,
                )
                .await
            {
                AttemptOutcome::ReceiverClosed => break,
                AttemptOutcome::StreamEnded(msg) => {
                    self.emit_status(ConnectionStatus::Disconnected, Some(msg));
                    break;
                }
                AttemptOutcome::PermanentError {
                    stage,
                    error_kind,
                    user_message,
                    detail,
                } => {
                    diag_log::record_connection_event(stage, attempt, error_kind, &detail);
                    diag_log::push_log_line(&format!(
                        "[ERROR][tiktok_provider] {user_message} [{error_kind}]"
                    ));
                    self.emit_status(ConnectionStatus::Error, Some(user_message.clone()));
                    return Err(user_message);
                }
                AttemptOutcome::TransientDisconnect {
                    stage,
                    error_kind,
                    detail,
                    was_connected,
                } => {
                    if was_connected {
                        retry_count = 0;
                    }
                    diag_log::record_connection_event(stage, attempt, error_kind, &detail);
                    retry_count += 1;

                    let Some(delay_secs) = initial_retry_delay_secs(retry_count) else {
                        let exhausted_msg = format!(
                            "Gagal terhubung ke TikTok setelah 3 percobaan ulang ({error_kind}). Coba lagi nanti."
                        );
                        diag_log::record_connection_event(
                            "retry_exhausted",
                            attempt,
                            error_kind,
                            &detail,
                        );
                        diag_log::push_log_line(&format!(
                            "[ERROR][tiktok_provider] {exhausted_msg}"
                        ));
                        self.emit_status(ConnectionStatus::Error, Some(exhausted_msg.clone()));
                        return Err(exhausted_msg);
                    };

                    let wait_msg = format!(
                        "Mencoba ulang ({retry_count}/3) dalam {delay_secs} dtk..."
                    );
                    diag_log::record_connection_event(
                        "retry_scheduled",
                        retry_count,
                        error_kind,
                        &format!("delay={delay_secs}s"),
                    );
                    diag_log::push_log_line(&format!(
                        "[WARN][tiktok_provider] {wait_msg} [{error_kind}]"
                    ));
                    self.emit_status(ConnectionStatus::Connecting, Some(wait_msg));

                    tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                    attempt += 1;
                }
            }
        }

        Ok(())
    }
}

fn is_explicit_block_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("device_blocked")
        || lower.contains("device blocked")
        || lower.contains("http 403")
        || lower.contains("http 429")
        || lower.contains("status 403")
        || lower.contains("status 429")
        || lower.contains("403 forbidden")
        || lower.contains("429 too many")
        || lower.contains("tiktok blocked")
}

fn classify_connect_error(err: &TikTokLiveError) -> AttemptOutcome {
    let detail_raw = diag_log::last_reason();
    let err_str = err.to_string();

    match err {
        TikTokLiveError::UserNotFound(_) | TikTokLiveError::ProfileNotFound(_) => {
            AttemptOutcome::PermanentError {
                stage: "fetch_room_id",
                error_kind: "UserNotFound",
                user_message: "Username TikTok tidak ditemukan.".to_string(),
                detail: "user or profile not found".to_string(),
            }
        }
        TikTokLiveError::HostNotOnline(_) => AttemptOutcome::PermanentError {
            stage: "fetch_room_id",
            error_kind: "HostNotOnline",
            user_message: "Akun TikTok sedang tidak live saat ini.".to_string(),
            detail: "host not online".to_string(),
        },
        TikTokLiveError::ProfilePrivate(_) => AttemptOutcome::PermanentError {
            stage: "fetch_room_id",
            error_kind: "ProfilePrivate",
            user_message: "Profil TikTok bersifat privat.".to_string(),
            detail: "profile private".to_string(),
        },
        TikTokLiveError::AgeRestricted(_) | TikTokLiveError::SessionRequired(_) => {
            AttemptOutcome::PermanentError {
                stage: "fetch_room_id",
                error_kind: "RestrictedOrLogin",
                user_message: "Live dibatasi usia atau memerlukan login TikTok.".to_string(),
                detail: "age restricted or session required".to_string(),
            }
        }
        TikTokLiveError::TikTokBlocked(_) | TikTokLiveError::DeviceBlocked => {
            AttemptOutcome::PermanentError {
                stage: "fetch_room_id",
                error_kind: "Blocked",
                user_message: REJECTION_MESSAGE.to_string(),
                detail: err_str,
            }
        }
        TikTokLiveError::Http(http_err)
            if matches!(http_err.status().map(|s| s.as_u16()), Some(403 | 429)) =>
        {
            AttemptOutcome::PermanentError {
                stage: "fetch_room_id",
                error_kind: "HttpBlocked",
                user_message: REJECTION_MESSAGE.to_string(),
                detail: err_str,
            }
        }
        TikTokLiveError::ApiError(code) => AttemptOutcome::PermanentError {
            stage: "fetch_room_id",
            error_kind: "ApiError",
            user_message: format!("TikTok API menolak permintaan (statusCode={code})."),
            detail: err_str,
        },
        TikTokLiveError::Http(http_err) if http_err.is_timeout() => {
            AttemptOutcome::TransientDisconnect {
                stage: "fetch_room_id",
                error_kind: "Timeout",
                detail: err_str,
                was_connected: false,
            }
        }
        TikTokLiveError::Http(_) | TikTokLiveError::Io(_) | TikTokLiveError::WebSocket(_) => {
            AttemptOutcome::TransientDisconnect {
                stage: "fetch_room_id",
                error_kind: "Network",
                detail: err_str,
                was_connected: false,
            }
        }
        _ => {
            if is_explicit_block_text(&err_str)
                || detail_raw.as_deref().is_some_and(is_explicit_block_text)
            {
                AttemptOutcome::PermanentError {
                    stage: "fetch_room_id",
                    error_kind: "Blocked",
                    user_message: REJECTION_MESSAGE.to_string(),
                    detail: detail_raw.unwrap_or(err_str),
                }
            } else {
                let combined = match detail_raw {
                    Some(d) => format!("{err_str} ({d})"),
                    None => err_str,
                };
                let lower = combined.to_ascii_lowercase();
                let error_kind = if lower.contains("ttwid") {
                    "TtwidMissing"
                } else if lower.contains("timeout") || lower.contains("timed out") {
                    "Timeout"
                } else {
                    "TransientConnect"
                };
                AttemptOutcome::TransientDisconnect {
                    stage: "fetch_room_id",
                    error_kind,
                    detail: combined,
                    was_connected: false,
                }
            }
        }
    }
}

fn classify_disconnect_reason(
    was_connected: bool,
    detail: Option<&str>,
    err: Option<&TikTokLiveError>,
) -> AttemptOutcome {
    let stage = if was_connected {
        "ws_stream"
    } else {
        "ttwid_or_ws"
    };

    if let Some(err) = err {
        let err_str = err.to_string();
        if matches!(
            err,
            TikTokLiveError::TikTokBlocked(_) | TikTokLiveError::DeviceBlocked
        ) || is_explicit_block_text(&err_str)
            || detail.is_some_and(is_explicit_block_text)
        {
            return AttemptOutcome::PermanentError {
                stage,
                error_kind: "Blocked",
                user_message: REJECTION_MESSAGE.to_string(),
                detail: detail
                    .map(|d| format!("{err_str} ({d})"))
                    .unwrap_or(err_str),
            };
        }

        let combined = match detail {
            Some(d) => format!("{err_str} ({d})"),
            None => err_str,
        };
        let lower = combined.to_ascii_lowercase();
        let error_kind = if lower.contains("ttwid") {
            "TtwidMissing"
        } else if lower.contains("timeout") || lower.contains("timed out") {
            "Timeout"
        } else {
            "NetworkOrWs"
        };
        return AttemptOutcome::TransientDisconnect {
            stage,
            error_kind,
            detail: combined,
            was_connected,
        };
    }

    if let Some(d) = detail {
        if is_explicit_block_text(d) {
            return AttemptOutcome::PermanentError {
                stage,
                error_kind: "Blocked",
                user_message: REJECTION_MESSAGE.to_string(),
                detail: d.to_string(),
            };
        }
        let lower = d.to_ascii_lowercase();
        let error_kind = if lower.contains("ttwid") {
            "TtwidMissing"
        } else if lower.contains("timeout") || lower.contains("timed out") {
            "Timeout"
        } else if was_connected {
            "StreamClosed"
        } else {
            "NetworkOrWs"
        };
        return AttemptOutcome::TransientDisconnect {
            stage,
            error_kind,
            detail: d.to_string(),
            was_connected,
        };
    }

    AttemptOutcome::TransientDisconnect {
        stage,
        error_kind: if was_connected {
            "StreamClosed"
        } else {
            "NetworkOrWs"
        },
        detail: "websocket closed without reason".to_string(),
        was_connected,
    }
}

fn extract_user_info(user: Option<&UserIdentity>) -> (String, String, Option<Vec<String>>) {
    let Some(user) = user else {
        return ("penonton".to_string(), "Penonton".to_string(), None);
    };

    let username = if !user.unique_id.is_empty() {
        user.unique_id.clone()
    } else if !user.nickname.is_empty() {
        user.nickname.clone()
    } else {
        format!("user_{}", user.user_id)
    };

    let display_name = if !user.nickname.is_empty() {
        user.nickname.clone()
    } else {
        username.clone()
    };

    let mut badges = Vec::new();
    if user.verified {
        badges.push("verified".to_string());
    }
    if user.user_attr.as_ref().is_some_and(|attr| attr.is_admin) {
        badges.push("mod".to_string());
    }

    let badges = if badges.is_empty() { None } else { Some(badges) };
    (username, display_name, badges)
}

fn is_anonymous_join_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("viewer")
        || lower.starts_with("user_")
        || lower == "penonton"
        || lower == "anonymous"
}

fn extract_top_viewer_identity(user: &UserIdentity) -> Option<(String, String)> {
    let nick = user.nickname.trim();
    let uid = user.unique_id.trim();
    if nick.is_empty() && uid.is_empty() {
        return None;
    }
    let display_name = if !nick.is_empty() {
        nick.to_string()
    } else {
        uid.to_string()
    };
    let username = if !uid.is_empty() {
        uid.to_string()
    } else {
        display_name.clone()
    };
    Some((username, display_name))
}

fn extract_real_join_user(
    user: Option<&UserIdentity>,
) -> Option<(String, String, Option<Vec<String>>)> {
    let user = user?;

    let nick_valid = !is_anonymous_join_name(&user.nickname);
    let uid_valid = !is_anonymous_join_name(&user.unique_id);

    if !nick_valid && !uid_valid {
        return None;
    }

    // Jika nickname ada tetapi berupa nama anonim (mis. "Viewer123" / angka), tolak
    if !user.nickname.trim().is_empty() && !nick_valid {
        return None;
    }

    let display_name = if nick_valid {
        user.nickname.trim().to_string()
    } else {
        user.unique_id.trim().to_string()
    };

    let username = if uid_valid {
        user.unique_id.trim().to_string()
    } else {
        display_name.clone()
    };

    let mut badges = Vec::new();
    if user.verified {
        badges.push("verified".to_string());
    }
    if user.user_attr.as_ref().is_some_and(|attr| attr.is_admin) {
        badges.push("mod".to_string());
    }

    let badges = if badges.is_empty() { None } else { Some(badges) };
    Some((username, display_name, badges))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejection_detection_catches_explicit_blocks_but_not_transient_ttwid() {
        assert!(is_explicit_block_text("handshake rejected: http 403"));
        assert!(is_explicit_block_text("http 429 too many requests"));
        assert!(is_explicit_block_text("DEVICE_BLOCKED"));
        assert!(is_explicit_block_text("tiktok blocked the request"));
        assert!(!is_explicit_block_text(
            "ttwid acquisition failed | error=invalid response: ttwid: no ttwid cookie after 8 attempts (last http 200)"
        ));
        assert!(!is_explicit_block_text(
            "websocket read error: Connection reset by peer"
        ));
    }

    #[test]
    fn initial_retry_schedule_is_5_15_45_max_3() {
        assert_eq!(initial_retry_delay_secs(1), Some(5));
        assert_eq!(initial_retry_delay_secs(2), Some(15));
        assert_eq!(initial_retry_delay_secs(3), Some(45));
        assert_eq!(initial_retry_delay_secs(4), None);
    }

    #[test]
    fn transient_ttwid_is_retryable_while_403_and_host_offline_are_permanent() {
        let ttwid_out = classify_disconnect_reason(
            false,
            Some("ttwid acquisition failed | error=invalid response: ttwid: no ttwid cookie after 8 attempts (last http 200)"),
            None,
        );
        assert!(matches!(
            ttwid_out,
            AttemptOutcome::TransientDisconnect { error_kind: "TtwidMissing", .. }
        ));

        let ttwid_403_out = classify_disconnect_reason(
            false,
            Some("ttwid acquisition failed | error=invalid response: ttwid: no ttwid cookie (last http 403)"),
            None,
        );
        assert!(matches!(ttwid_403_out, AttemptOutcome::PermanentError { .. }));

        let host_offline = classify_connect_error(&TikTokLiveError::HostNotOnline("status=4".into()));
        assert!(matches!(host_offline, AttemptOutcome::PermanentError { .. }));

        let user_not_found = classify_connect_error(&TikTokLiveError::UserNotFound("secret_acc".into()));
        assert!(matches!(
            user_not_found,
            AttemptOutcome::PermanentError { ref detail, .. } if !detail.contains("secret_acc")
        ));

        let blocked = classify_connect_error(&TikTokLiveError::TikTokBlocked("http 403".into()));
        assert!(matches!(blocked, AttemptOutcome::PermanentError { .. }));
    }

    #[test]
    fn share_gate_dedups_same_user_for_30s() {
        let mut gate = ShareGate::new();
        let t0 = Instant::now();
        assert!(gate.allow_at("Rina_Putri", t0));
        assert!(!gate.allow_at("rina_putri", t0 + Duration::from_secs(10)));
        assert!(gate.allow_at("budi_01", t0 + Duration::from_secs(10)));
        assert!(gate.allow_at("rina_putri", t0 + Duration::from_secs(31)));
    }

    #[test]
    fn join_filter_drops_anonymous_and_numeric_users() {
        assert!(extract_real_join_user(None).is_none());

        let anon_viewer = UserIdentity {
            nickname: "Viewer12345".to_string(),
            unique_id: "viewer_99".to_string(),
            ..Default::default()
        };
        assert!(extract_real_join_user(Some(&anon_viewer)).is_none());

        let numeric_only = UserIdentity {
            nickname: "123456789".to_string(),
            unique_id: "123456789".to_string(),
            ..Default::default()
        };
        assert!(extract_real_join_user(Some(&numeric_only)).is_none());

        let empty_user = UserIdentity {
            user_id: 999,
            ..Default::default()
        };
        assert!(extract_real_join_user(Some(&empty_user)).is_none());

        let real_user = UserIdentity {
            nickname: "Rizky Pratama".to_string(),
            unique_id: "rizky_99".to_string(),
            ..Default::default()
        };
        let (uname, dname, _) = extract_real_join_user(Some(&real_user)).unwrap();
        assert_eq!(uname, "rizky_99");
        assert_eq!(dname, "Rizky Pratama");
    }

    #[test]
    fn join_gate_throttles_3_per_sec_and_dedups_30s() {
        let mut gate = JoinGate::new();
        let t0 = Instant::now();

        assert!(gate.allow_at("user_a", t0));
        // Nama sama dalam < 30 detik harus ditolak dan tidak menghabiskan kuota per detik
        assert!(!gate.allow_at("User_A", t0 + Duration::from_millis(100)));
        assert!(gate.allow_at("user_b", t0 + Duration::from_millis(200)));
        assert!(gate.allow_at("user_c", t0 + Duration::from_millis(300)));
        // Join ke-4 dalam 1 detik ditolak
        assert!(!gate.allow_at("user_d", t0 + Duration::from_millis(400)));

        // Setelah 1 detik berlalu, user baru (user_d) diizinkan lagi
        assert!(gate.allow_at("user_d", t0 + Duration::from_millis(1050)));
        // Tetapi user_a masih di-dedup karena belum lewat 30 detik
        assert!(!gate.allow_at("user_a", t0 + Duration::from_secs(10)));
        // Setelah >= 30 detik, user_a boleh masuk lagi
        assert!(gate.allow_at("user_a", t0 + Duration::from_secs(31)));
    }

    #[test]
    fn viewer_tracker_throttles_2s_dedups_and_merges_top_and_active() {
        use piratetok_live_rs::structs::proto::messages::Contributor;

        let mut tracker = ViewerTracker::new();
        let t0 = Instant::now();

        let seq = WebcastRoomUserSeqMessage {
            viewer_count: 1840,
            ranks_list: vec![
                Contributor {
                    rank: 2,
                    score: 50,
                    user: Some(UserIdentity {
                        nickname: "Budi".to_string(),
                        unique_id: "budi_2".to_string(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                Contributor {
                    rank: 1,
                    score: 100,
                    user: Some(UserIdentity {
                        nickname: "Andi".to_string(),
                        unique_id: "andi_1".to_string(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        tracker.on_room_user_seq(&seq);
        let first = tracker.take_if_ready(t0).expect("first emit should pass immediately");
        assert_eq!(first.viewer_count, 1840);
        assert_eq!(first.viewer_count_text, "1,8K");
        assert_eq!(first.source_label, "Top penonton");
        assert_eq!(first.viewers.len(), 2);
        assert_eq!(first.viewers[0].display_name, "Andi");
        assert_eq!(first.viewers[1].display_name, "Budi");

        // Update dalam < 2 detik harus ditahan (throttle 2 detik)
        let active_user = UserIdentity {
            nickname: "Citra".to_string(),
            unique_id: "citra_3".to_string(),
            ..Default::default()
        };
        tracker.record_active_user(Some(&active_user), t0 + Duration::from_millis(500));
        assert!(tracker.take_if_ready(t0 + Duration::from_millis(500)).is_none());

        // Setelah >= 2 detik, snapshot baru terbit dengan label "Top & aktif"
        let second = tracker
            .take_if_ready(t0 + Duration::from_secs(2))
            .expect("should emit after 2s window");
        assert_eq!(second.source_label, "Top & aktif");
        assert_eq!(second.viewers.len(), 3);
        assert_eq!(second.viewers[2].display_name, "Citra");

        // Jika data persis sama lagi setelah 2 detik, tidak boleh re-emit
        tracker.on_room_user_seq(&seq);
        assert!(tracker.take_if_ready(t0 + Duration::from_secs(5)).is_none());

        // Tambah 60 user aktif baru: hasil harus dibatasi maks 50 nama dengan top viewers tetap di atas
        for idx in 1..=60 {
            let u = UserIdentity {
                nickname: format!("Penonton {idx}"),
                unique_id: format!("aktif_{idx}"),
                ..Default::default()
            };
            tracker.record_active_user(Some(&u), t0 + Duration::from_secs(6));
        }
        let capped = tracker
            .take_if_ready(t0 + Duration::from_secs(6))
            .expect("should emit capped snapshot");
        assert_eq!(capped.viewers.len(), 50);
        assert_eq!(capped.viewers[0].display_name, "Andi");
        assert_eq!(capped.viewers[1].display_name, "Budi");
        assert!(capped.viewers[0].is_top);
        assert!(capped.viewers[1].is_top);
        assert!(!capped.viewers[2].is_top);
    }
}
