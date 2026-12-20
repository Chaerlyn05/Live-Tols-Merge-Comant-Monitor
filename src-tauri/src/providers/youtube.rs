use crate::diag_log;
use crate::providers::{
    current_unix_ms, ChatMessage, ChatProvider, ConnectionStatus, IdDeduplicator, MessageKind,
    MessagePart, Platform, ProviderStatusUpdate,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;

const INITIAL_BACKOFF_SECS: u64 = 2;
const MAX_BACKOFF_SECS: u64 = 60;
const DEFAULT_POLL_TIMEOUT_MS: u64 = 5000;
const MIN_POLL_TIMEOUT_MS: u64 = 1000;
const DEFAULT_CLIENT_VERSION: &str = "2.20260101.00.00";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YouTubeTarget {
    VideoId(String),
    ChannelLiveUrl(String),
}

enum PollOutcome {
    StreamEnded(String),
    PermanentError(String),
    TransientError(String),
    ReceiverClosed,
}

struct LiveChatSession {
    api_key: Option<String>,
    client_name: String,
    client_version: String,
    visitor_data: Option<String>,
    continuation: String,
}

pub struct YouTubeProvider {
    input: String,
    show_gifts: Arc<AtomicBool>,
    status_tx: mpsc::UnboundedSender<ProviderStatusUpdate>,
}

impl YouTubeProvider {
    pub fn new(
        input: String,
        show_gifts: Arc<AtomicBool>,
        status_tx: mpsc::UnboundedSender<ProviderStatusUpdate>,
    ) -> Self {
        Self {
            input: input.trim().to_string(),
            show_gifts,
            status_tx,
        }
    }

    fn emit_status(&self, status: ConnectionStatus, message: Option<String>) {
        let _ = self.status_tx.send(ProviderStatusUpdate { status, message });
    }

    async fn run_single_attempt(
        &self,
        client: &reqwest::Client,
        target: &YouTubeTarget,
        tx: &mpsc::Sender<ChatMessage>,
        dedup: &mut IdDeduplicator,
        fallback_seq: &mut u64,
    ) -> PollOutcome {
        let mut session = match resolve_live_chat_session(client, target).await {
            Ok(session) => session,
            Err(outcome) => return outcome,
        };

        diag_log::push_log_line("[INFO][youtube_provider] Terhubung ke YouTube Live Chat.");
        self.emit_status(
            ConnectionStatus::Connected,
            Some("Terhubung ke YouTube Live Chat.".to_string()),
        );

        let mut is_first_poll = true;

        loop {
            let endpoint = match &session.api_key {
                Some(key) if !key.is_empty() => {
                    format!("https://www.youtube.com/youtubei/v1/live_chat/get_live_chat?key={key}")
                }
                _ => "https://www.youtube.com/youtubei/v1/live_chat/get_live_chat".to_string(),
            };

            let payload = json!({
                "context": {
                    "client": {
                        "clientName": session.client_name,
                        "clientVersion": session.client_version,
                    }
                },
                "continuation": session.continuation,
            });

            let mut req = client
                .post(&endpoint)
                .header("Content-Type", "application/json")
                .header("Origin", "https://www.youtube.com")
                .header("Referer", "https://www.youtube.com/");

            if let Some(visitor) = &session.visitor_data {
                req = req.header("X-Goog-Visitor-Id", visitor);
            }

            let resp = match req.json(&payload).send().await {
                Ok(resp) => resp,
                Err(err) => {
                    return PollOutcome::TransientError(format!(
                        "Gagal polling get_live_chat: {err}"
                    ));
                }
            };

            let status = resp.status();
            if status.as_u16() == 429 || status.as_u16() == 403 {
                return PollOutcome::PermanentError(format!(
                    "YouTube menolak koneksi (HTTP {}). Tunggu beberapa menit lalu coba lagi.",
                    status.as_u16()
                ));
            }
            if status.as_u16() == 400 || status.as_u16() == 404 {
                return PollOutcome::PermanentError(format!(
                    "Live chat tidak tersedia atau sudah berakhir (HTTP {}).",
                    status.as_u16()
                ));
            }
            if !status.is_success() {
                return PollOutcome::TransientError(format!(
                    "Respons YouTube HTTP {} saat polling chat.",
                    status.as_u16()
                ));
            }

            let body: Value = match resp.json().await {
                Ok(v) => v,
                Err(err) => {
                    return PollOutcome::TransientError(format!(
                        "Gagal membaca JSON YouTube live chat: {err}"
                    ));
                }
            };

            let Some(live_chat) = body.pointer("/continuationContents/liveChatContinuation") else {
                return PollOutcome::StreamEnded(
                    "Live chat YouTube telah berakhir atau dinonaktifkan.".to_string(),
                );
            };

            let show_gifts = self.show_gifts.load(Ordering::Relaxed);
            if let Some(actions) = live_chat.get("actions").and_then(Value::as_array) {
                for action in actions {
                    if let Some(msg) =
                        parse_chat_action(action, show_gifts, dedup, fallback_seq)
                    {
                        if tx.send(msg).await.is_err() {
                            return PollOutcome::ReceiverClosed;
                        }
                    }
                }
            }

            let Some((next_cont, server_timeout_ms)) = extract_next_continuation(live_chat) else {
                return PollOutcome::StreamEnded(
                    "Live chat YouTube telah berakhir.".to_string(),
                );
            };

            session.continuation = next_cont;

            // Ikuti timeout yang diberikan server, jangan pernah polling lebih cepat dari yang disarankan
            let wait_ms = if is_first_poll && server_timeout_ms == 0 {
                DEFAULT_POLL_TIMEOUT_MS
            } else {
                server_timeout_ms.max(MIN_POLL_TIMEOUT_MS)
            };
            is_first_poll = false;

            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        }
    }
}

impl ChatProvider for YouTubeProvider {
    async fn run(&self, tx: mpsc::Sender<ChatMessage>) -> Result<(), String> {
        let target = match parse_youtube_target(&self.input) {
            Ok(target) => target,
            Err(msg) => {
                diag_log::push_log_line(&format!("[ERROR][youtube_provider] {msg}"));
                self.emit_status(ConnectionStatus::Error, Some(msg.clone()));
                return Err(msg);
            }
        };

        let client = match reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()
        {
            Ok(c) => c,
            Err(err) => {
                let msg = format!("Gagal membuat HTTP client YouTube: {err}");
                diag_log::push_log_line(&format!("[ERROR][youtube_provider] {msg}"));
                self.emit_status(ConnectionStatus::Error, Some(msg.clone()));
                return Err(msg);
            }
        };

        let mut dedup = IdDeduplicator::new(1000);
        let mut fallback_seq: u64 = 0;
        let mut backoff_secs = INITIAL_BACKOFF_SECS;

        loop {
            diag_log::push_log_line(&format!(
                "[INFO][youtube_provider] Menghubungkan ke YouTube ({})...",
                self.input
            ));
            self.emit_status(
                ConnectionStatus::Connecting,
                Some("Menghubungkan ke YouTube...".to_string()),
            );

            match self
                .run_single_attempt(&client, &target, &tx, &mut dedup, &mut fallback_seq)
                .await
            {
                PollOutcome::ReceiverClosed => break,
                PollOutcome::StreamEnded(msg) => {
                    diag_log::push_log_line(&format!("[INFO][youtube_provider] {msg}"));
                    self.emit_status(ConnectionStatus::Disconnected, Some(msg));
                    break;
                }
                PollOutcome::PermanentError(msg) => {
                    diag_log::push_log_line(&format!("[ERROR][youtube_provider] {msg}"));
                    self.emit_status(ConnectionStatus::Error, Some(msg.clone()));
                    return Err(msg);
                }
                PollOutcome::TransientError(reason) => {
                    let wait_msg = format!(
                        "Koneksi YouTube terputus ({reason}), mencoba ulang dalam {backoff_secs} dtk..."
                    );
                    diag_log::push_log_line(&format!("[WARN][youtube_provider] {wait_msg}"));
                    self.emit_status(ConnectionStatus::Connecting, Some(wait_msg));

                    tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                    backoff_secs = (backoff_secs.saturating_mul(2)).min(MAX_BACKOFF_SECS);
                }
            }
        }

        Ok(())
    }
}

pub fn parse_youtube_target(raw: &str) -> Result<YouTubeTarget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Input YouTube tidak boleh kosong.".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Input YouTube tidak boleh mengandung spasi.".to_string());
    }

    if let Some(handle) = trimmed.strip_prefix('@') {
        if handle.is_empty() || handle.contains('/') {
            return Err(format!("Handle YouTube '@{handle}' tidak valid."));
        }
        return Ok(YouTubeTarget::ChannelLiveUrl(format!(
            "https://www.youtube.com/@{handle}/live"
        )));
    }

    if is_youtube_video_id(trimmed) {
        return Ok(YouTubeTarget::VideoId(trimmed.to_string()));
    }

    let looks_like_url = trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.contains("youtube.com/")
        || trimmed.contains("youtu.be/");

    if !looks_like_url {
        if trimmed.contains('/') || trimmed.contains('.') {
            return Err("Format input YouTube tidak dikenali.".to_string());
        }
        // Input tanpa @ dan bukan ID 11 karakter otomatis dianggap handle
        return Ok(YouTubeTarget::ChannelLiveUrl(format!(
            "https://www.youtube.com/@{trimmed}/live"
        )));
    }

    let normalized = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };

    let url = Url::parse(&normalized)
        .map_err(|_| "Link YouTube tidak valid.".to_string())?;
    let host = url
        .host_str()
        .unwrap_or_default()
        .to_ascii_lowercase();

    if host == "youtu.be" || host == "www.youtu.be" {
        let seg = url
            .path_segments()
            .and_then(|mut s| s.find(|p| !p.is_empty()))
            .unwrap_or_default();
        if is_youtube_video_id(seg) {
            return Ok(YouTubeTarget::VideoId(seg.to_string()));
        }
        return Err("Link youtu.be tidak memuat ID video yang valid.".to_string());
    }

    if !host.ends_with("youtube.com") {
        return Err("URL harus berasal dari youtube.com atau youtu.be.".to_string());
    }

    let path = url.path();
    if path == "/watch" {
        if let Some((_, v)) = url.query_pairs().find(|(k, _)| k == "v") {
            let v = v.trim();
            if is_youtube_video_id(v) {
                return Ok(YouTubeTarget::VideoId(v.to_string()));
            }
        }
        return Err("Parameter video (?v=...) tidak ditemukan pada link YouTube.".to_string());
    }

    let segments: Vec<&str> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();

    match segments.as_slice() {
        ["live", id, ..] if is_youtube_video_id(id) => {
            Ok(YouTubeTarget::VideoId((*id).to_string()))
        }
        [handle, ..] if handle.starts_with('@') && handle.len() > 1 => Ok(
            YouTubeTarget::ChannelLiveUrl(format!("https://www.youtube.com/{handle}/live")),
        ),
        ["channel", id, ..] if !id.is_empty() => Ok(YouTubeTarget::ChannelLiveUrl(format!(
            "https://www.youtube.com/channel/{id}/live"
        ))),
        [prefix @ ("c" | "user"), name, ..] if !name.is_empty() => {
            Ok(YouTubeTarget::ChannelLiveUrl(format!(
                "https://www.youtube.com/{prefix}/{name}/live"
            )))
        }
        _ => Err("Link YouTube tidak dikenali. Gunakan @handle, link /live/, watch?v=, atau youtu.be.".to_string()),
    }
}

fn is_youtube_video_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

async fn resolve_live_chat_session(
    client: &reqwest::Client,
    target: &YouTubeTarget,
) -> Result<LiveChatSession, PollOutcome> {
    let page_url = match target {
        YouTubeTarget::VideoId(id) => format!("https://www.youtube.com/watch?v={id}"),
        YouTubeTarget::ChannelLiveUrl(url) => url.clone(),
    };

    let resp = client
        .get(&page_url)
        .header("Accept-Language", "id-ID,id;q=0.9,en-US;q=0.8,en;q=0.7")
        .header("Cookie", "SOCS=CAESEwgDEgk0ODE3Nzk3MjQaAmVuIAEaBgiA_LyaBg")
        .send()
        .await
        .map_err(|err| PollOutcome::TransientError(format!("Gagal membuka halaman YouTube: {err}")))?;

    let status = resp.status();
    if status.as_u16() == 429 || status.as_u16() == 403 {
        return Err(PollOutcome::PermanentError(format!(
            "YouTube menolak koneksi (HTTP {}). Tunggu beberapa menit lalu coba lagi.",
            status.as_u16()
        )));
    }
    if status.as_u16() == 404 {
        return Err(PollOutcome::PermanentError(match target {
            YouTubeTarget::ChannelLiveUrl(_) => "Channel tidak ditemukan atau tidak sedang live.".to_string(),
            YouTubeTarget::VideoId(_) => "Video tidak ditemukan.".to_string(),
        }));
    }
    if !status.is_success() {
        return Err(PollOutcome::TransientError(format!(
            "Halaman YouTube mengembalikan HTTP {}.",
            status.as_u16()
        )));
    }

    let html = resp
        .text()
        .await
        .map_err(|err| PollOutcome::TransientError(format!("Gagal membaca HTML YouTube: {err}")))?;

    if matches!(target, YouTubeTarget::ChannelLiveUrl(_)) {
        let is_live_watch = html.contains("youtube.com/watch?v=")
            && (html.contains("\"isLive\":true") || html.contains("liveChatRenderer"));
        if !is_live_watch {
            return Err(PollOutcome::PermanentError(
                "Channel tidak sedang live".to_string(),
            ));
        }
    }

    if let Some(player_json) = extract_json_object_after(&html, "var ytInitialPlayerResponse = ") {
        if let Some(play_status) = player_json.pointer("/playabilityStatus/status").and_then(Value::as_str) {
            if play_status == "ERROR" || play_status == "UNPLAYABLE" || play_status == "LOGIN_REQUIRED" {
                let reason = player_json
                    .pointer("/playabilityStatus/reason")
                    .and_then(Value::as_str)
                    .unwrap_or("Video tidak ditemukan atau tidak dapat diputar.");
                return Err(PollOutcome::PermanentError(reason.to_string()));
            }
            if play_status == "LIVE_STREAM_OFFLINE" {
                return Err(PollOutcome::PermanentError(
                    "Channel tidak sedang live".to_string(),
                ));
            }
        }
    }

    let continuation = extract_initial_continuation(&html).ok_or_else(|| {
        if matches!(target, YouTubeTarget::ChannelLiveUrl(_)) {
            PollOutcome::PermanentError("Channel tidak sedang live".to_string())
        } else {
            PollOutcome::PermanentError(
                "Live chat dinonaktifkan atau stream tidak sedang live.".to_string(),
            )
        }
    })?;

    let ytcfg = extract_json_object_after(&html, "ytcfg.set(");
    let api_key = ytcfg
        .as_ref()
        .and_then(|v| v.get("INNERTUBE_API_KEY"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| extract_quoted_field(&html, "\"INNERTUBE_API_KEY\":\""));

    let client_name = ytcfg
        .as_ref()
        .and_then(|v| v.get("INNERTUBE_CLIENT_NAME"))
        .and_then(Value::as_str)
        .unwrap_or("WEB")
        .to_string();

    let client_version = ytcfg
        .as_ref()
        .and_then(|v| v.get("INNERTUBE_CLIENT_VERSION"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| extract_quoted_field(&html, "\"INNERTUBE_CLIENT_VERSION\":\""))
        .unwrap_or_else(|| DEFAULT_CLIENT_VERSION.to_string());

    let visitor_data = ytcfg
        .as_ref()
        .and_then(|v| v.get("VISITOR_DATA"))
        .and_then(Value::as_str)
        .map(str::to_string);

    Ok(LiveChatSession {
        api_key,
        client_name,
        client_version,
        visitor_data,
        continuation,
    })
}

fn extract_initial_continuation(html: &str) -> Option<String> {
    if let Some(initial_data) = extract_json_object_after(html, "var ytInitialData = ") {
        if let Some(conts) = initial_data
            .pointer("/contents/twoColumnWatchNextResults/conversationBar/liveChatRenderer/continuations")
            .and_then(Value::as_array)
        {
            for entry in conts {
                for key in [
                    "reloadContinuationData",
                    "invalidationContinuationData",
                    "timedContinuationData",
                ] {
                    if let Some(token) = entry
                        .get(key)
                        .and_then(|v| v.get("continuation"))
                        .and_then(Value::as_str)
                    {
                        if !token.is_empty() {
                            return Some(token.to_string());
                        }
                    }
                }
            }
        }
    }

    // Fallback bila struktur pembungkus ytInitialData berubah
    if let Some(idx) = html.find("\"liveChatRenderer\"") {
        let slice = &html[idx..html.len().min(idx + 4000)];
        if let Some(token) = extract_quoted_field(slice, "\"continuation\":\"") {
            if !token.is_empty() {
                return Some(token);
            }
        }
    }

    None
}

fn extract_json_object_after(haystack: &str, marker: &str) -> Option<Value> {
    let start = haystack.find(marker)? + marker.len();
    let rest = haystack[start..].trim_start();
    if !rest.starts_with('{') {
        return None;
    }

    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for (idx, ch) in rest.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let json_slice = &rest[..=idx];
                    return serde_json::from_str(json_slice).ok();
                }
            }
            _ => {}
        }
    }

    None
}

fn extract_quoted_field(haystack: &str, prefix: &str) -> Option<String> {
    let start = haystack.find(prefix)? + prefix.len();
    let rest = &haystack[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn extract_next_continuation(live_chat: &Value) -> Option<(String, u64)> {
    let conts = live_chat.get("continuations")?.as_array()?;
    for entry in conts {
        for key in [
            "invalidationContinuationData",
            "timedContinuationData",
            "reloadContinuationData",
        ] {
            if let Some(obj) = entry.get(key) {
                if let Some(token) = obj.get("continuation").and_then(Value::as_str) {
                    if !token.is_empty() {
                        let timeout_ms = obj
                            .get("timeoutMs")
                            .and_then(Value::as_u64)
                            .unwrap_or(DEFAULT_POLL_TIMEOUT_MS);
                        return Some((token.to_string(), timeout_ms));
                    }
                }
            }
        }
    }
    None
}

fn parse_chat_action(
    action: &Value,
    show_gifts: bool,
    dedup: &mut IdDeduplicator,
    fallback_seq: &mut u64,
) -> Option<ChatMessage> {
    let item = action.pointer("/addChatItemAction/item")?;

    if let Some(renderer) = item.get("liveChatTextMessageRenderer") {
        let (text, parts) = parse_runs(renderer.pointer("/message/runs"));
        if text.is_empty() && parts.is_none() {
            return None;
        }
        return build_chat_message(renderer, text, parts, false, dedup, fallback_seq);
    }

    if show_gifts {
        if let Some(renderer) = item.get("liveChatPaidMessageRenderer") {
            let amount = renderer
                .pointer("/purchaseAmountText/simpleText")
                .and_then(Value::as_str)
                .unwrap_or("Super Chat")
                .trim();
            let (body_text, body_parts) = parse_runs(renderer.pointer("/message/runs"));
            let (text, parts) = if body_text.is_empty() && body_parts.is_none() {
                (format!("mengirim Super Chat {amount}"), None)
            } else {
                let prefix = format!("Super Chat {amount}: ");
                let text = format!("{prefix}{body_text}");
                let parts = body_parts.map(|mut p| {
                    prepend_text_part(&mut p, &prefix);
                    p
                });
                (text, parts)
            };
            return build_chat_message(renderer, text, parts, true, dedup, fallback_seq);
        }
    }

    None
}

fn build_chat_message(
    renderer: &Value,
    text: String,
    parts: Option<Vec<MessagePart>>,
    is_gift: bool,
    dedup: &mut IdDeduplicator,
    fallback_seq: &mut u64,
) -> Option<ChatMessage> {
    let display_name = renderer
        .pointer("/authorName/simpleText")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Penonton")
        .to_string();

    let username = renderer
        .pointer("/authorExternalChannelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| display_name.clone());

    let timestamp = renderer
        .pointer("/timestampUsec")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
        .map(|usec| usec / 1000)
        .filter(|&ms| ms > 0)
        .unwrap_or_else(current_unix_ms);

    let msg_id = renderer
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|id| format!("yt-{id}"))
        .unwrap_or_else(|| {
            *fallback_seq += 1;
            format!("yt-seq-{timestamp}-{}", *fallback_seq)
        });

    if !dedup.insert(msg_id.clone()) {
        return None;
    }

    let badges = extract_badges(renderer);

    Some(ChatMessage {
        id: msg_id,
        platform: Platform::YouTube,
        kind: if is_gift {
            MessageKind::Gift
        } else {
            MessageKind::Chat
        },
        username,
        display_name,
        text,
        parts,
        timestamp,
        badges,
        is_gift,
    })
}

fn push_text_part(parts: &mut Vec<MessagePart>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(MessagePart::Text { text: existing }) = parts.last_mut() {
        existing.push_str(text);
    } else {
        parts.push(MessagePart::Text {
            text: text.to_string(),
        });
    }
}

fn prepend_text_part(parts: &mut Vec<MessagePart>, prefix: &str) {
    if prefix.is_empty() {
        return;
    }
    if let Some(MessagePart::Text { text: first }) = parts.first_mut() {
        first.insert_str(0, prefix);
    } else {
        parts.insert(
            0,
            MessagePart::Text {
                text: prefix.to_string(),
            },
        );
    }
}

fn trim_edge_parts(parts: &mut Vec<MessagePart>) {
    while let Some(first) = parts.first_mut() {
        match first {
            MessagePart::Text { text } => {
                let trimmed = text.trim_start().to_string();
                if trimmed.is_empty() {
                    parts.remove(0);
                } else {
                    *text = trimmed;
                    break;
                }
            }
            MessagePart::Emoji { .. } => break,
        }
    }

    while let Some(last) = parts.last_mut() {
        match last {
            MessagePart::Text { text } => {
                let trimmed = text.trim_end().to_string();
                if trimmed.is_empty() {
                    parts.pop();
                } else {
                    *text = trimmed;
                    break;
                }
            }
            MessagePart::Emoji { .. } => break,
        }
    }
}

fn is_valid_http_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn looks_like_unicode_emoji(emoji_id: &str) -> bool {
    !emoji_id.is_empty()
        && !(emoji_id.starts_with(':') && emoji_id.ends_with(':'))
        && !emoji_id.contains('/')
        && !emoji_id.is_ascii()
}

fn extract_emoji_thumbnail_url(emoji: &Value) -> Option<String> {
    let thumbs = emoji.pointer("/image/thumbnails")?.as_array()?;
    thumbs
        .iter()
        .rev()
        .chain(thumbs.iter())
        .filter_map(|t| t.get("url").and_then(Value::as_str))
        .map(str::trim)
        .find(|u| is_valid_http_url(u))
        .map(str::to_string)
}

fn parse_runs(runs: Option<&Value>) -> (String, Option<Vec<MessagePart>>) {
    let Some(runs) = runs.and_then(Value::as_array) else {
        return (String::new(), None);
    };

    let mut plain = String::new();
    let mut parts: Vec<MessagePart> = Vec::new();
    let mut has_image_emoji = false;

    for run in runs {
        if let Some(t) = run.get("text").and_then(Value::as_str) {
            plain.push_str(t);
            push_text_part(&mut parts, t);
            continue;
        }

        let Some(emoji) = run.get("emoji") else {
            continue;
        };

        let is_custom = emoji
            .get("isCustomEmoji")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let emoji_id = emoji
            .get("emojiId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let shortcut = emoji
            .pointer("/shortcuts/0")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let fallback_text = shortcut.unwrap_or(emoji_id);
        let thumb_url = extract_emoji_thumbnail_url(emoji);

        if !is_custom && looks_like_unicode_emoji(emoji_id) {
            plain.push_str(emoji_id);
            push_text_part(&mut parts, emoji_id);
        } else if let Some(url) = thumb_url {
            has_image_emoji = true;
            plain.push_str(fallback_text);
            parts.push(MessagePart::Emoji {
                url,
                alt: fallback_text.to_string(),
            });
        } else if !fallback_text.is_empty() {
            plain.push_str(fallback_text);
            push_text_part(&mut parts, fallback_text);
        }
    }

    let plain_trimmed = plain.trim().to_string();
    if !has_image_emoji {
        return (plain_trimmed, None);
    }

    trim_edge_parts(&mut parts);
    let parts = if parts.is_empty() { None } else { Some(parts) };
    (plain_trimmed, parts)
}

fn extract_badges(renderer: &Value) -> Option<Vec<String>> {
    let arr = renderer.get("authorBadges")?.as_array()?;
    let mut badges = Vec::new();
    for badge in arr {
        if let Some(tip) = badge
            .pointer("/liveChatAuthorBadgeRenderer/tooltip")
            .and_then(Value::as_str)
        {
            if !tip.is_empty() {
                badges.push(tip.to_string());
            }
        }
    }
    if badges.is_empty() {
        None
    } else {
        Some(badges)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_various_youtube_inputs() {
        assert_eq!(
            parse_youtube_target("@LofiGirl").unwrap(),
            YouTubeTarget::ChannelLiveUrl("https://www.youtube.com/@LofiGirl/live".to_string())
        );
        assert_eq!(
            parse_youtube_target("lofigirl").unwrap(),
            YouTubeTarget::ChannelLiveUrl("https://www.youtube.com/@lofigirl/live".to_string())
        );
        assert_eq!(
            parse_youtube_target("jfKfPfyJRdk").unwrap(),
            YouTubeTarget::VideoId("jfKfPfyJRdk".to_string())
        );
        assert_eq!(
            parse_youtube_target("https://www.youtube.com/watch?v=jfKfPfyJRdk").unwrap(),
            YouTubeTarget::VideoId("jfKfPfyJRdk".to_string())
        );
        assert_eq!(
            parse_youtube_target("https://youtu.be/jfKfPfyJRdk?si=abc").unwrap(),
            YouTubeTarget::VideoId("jfKfPfyJRdk".to_string())
        );
        assert_eq!(
            parse_youtube_target("https://www.youtube.com/live/jfKfPfyJRdk?feature=share")
                .unwrap(),
            YouTubeTarget::VideoId("jfKfPfyJRdk".to_string())
        );
        assert_eq!(
            parse_youtube_target("https://www.youtube.com/channel/UCSJ4gkVC6NrvII8umztf0Ow")
                .unwrap(),
            YouTubeTarget::ChannelLiveUrl(
                "https://www.youtube.com/channel/UCSJ4gkVC6NrvII8umztf0Ow/live".to_string()
            )
        );
        assert!(parse_youtube_target("").is_err());
    }

    #[test]
    fn extracts_actions_and_super_chats() {
        let sample = json!({
            "continuationContents": {
                "liveChatContinuation": {
                    "continuations": [{
                        "timedContinuationData": {
                            "continuation": "next-tok-123",
                            "timeoutMs": 4200
                        }
                    }],
                    "actions": [
                        {
                            "addChatItemAction": {
                                "item": {
                                    "liveChatTextMessageRenderer": {
                                        "id": "msg1",
                                        "authorName": { "simpleText": "Budi" },
                                        "authorExternalChannelId": "UC123",
                                        "timestampUsec": "1700000000000000",
                                        "message": { "runs": [{ "text": "Halo semua!" }] }
                                    }
                                }
                            }
                        },
                        {
                            "addChatItemAction": {
                                "item": {
                                    "liveChatPaidMessageRenderer": {
                                        "id": "sc1",
                                        "authorName": { "simpleText": "Sultan" },
                                        "authorExternalChannelId": "UC999",
                                        "purchaseAmountText": { "simpleText": "Rp50.000" },
                                        "message": { "runs": [{ "text": "Semangat!" }] }
                                    }
                                }
                            }
                        }
                    ]
                }
            }
        });

        let live_chat = sample
            .pointer("/continuationContents/liveChatContinuation")
            .unwrap();
        let (cont, timeout) = extract_next_continuation(live_chat).unwrap();
        assert_eq!(cont, "next-tok-123");
        assert_eq!(timeout, 4200);

        let actions = live_chat.get("actions").unwrap().as_array().unwrap();
        let mut dedup = IdDeduplicator::new(100);
        let mut seq = 0;

        // Gift toggle off -> only text message
        let m1 = parse_chat_action(&actions[0], false, &mut dedup, &mut seq).unwrap();
        assert_eq!(m1.platform, Platform::YouTube);
        assert_eq!(m1.text, "Halo semua!");
        assert!(!m1.is_gift);
        assert!(parse_chat_action(&actions[1], false, &mut dedup, &mut seq).is_none());

        // Gift toggle on -> Super Chat parsed as small gift row
        let m2 = parse_chat_action(&actions[1], true, &mut dedup, &mut seq).unwrap();
        assert!(m2.is_gift);
        assert_eq!(m2.text, "Super Chat Rp50.000: Semangat!");
    }

    #[test]
    fn parses_text_unicode_and_custom_emojis_in_runs() {
        let action = json!({
            "addChatItemAction": {
                "item": {
                    "liveChatTextMessageRenderer": {
                        "id": "msg-emoji-1",
                        "authorName": { "simpleText": "Rina" },
                        "authorExternalChannelId": "UC_rina",
                        "timestampUsec": "1700000000000000",
                        "message": {
                            "runs": [
                                { "text": "Mantap " },
                                {
                                    "emoji": {
                                        "emojiId": "💛",
                                        "shortcuts": [":yellow_heart:"],
                                        "image": {
                                            "thumbnails": [{ "url": "https://yt3.ggpht.com/yellow.png" }]
                                        }
                                    }
                                },
                                { "text": " gass " },
                                {
                                    "emoji": {
                                        "emojiId": "UCkszU2WH9gy1mb0dV-11VOg/custom1",
                                        "shortcuts": [":face-red-heart-shape:"],
                                        "isCustomEmoji": true,
                                        "image": {
                                            "thumbnails": [
                                                { "url": "https://yt3.ggpht.com/heart-24.png", "width": 24 },
                                                { "url": "https://yt3.ggpht.com/heart-48.png", "width": 48 }
                                            ]
                                        }
                                    }
                                },
                                { "text": " " },
                                {
                                    "emoji": {
                                        "emojiId": "UC_missing_thumb",
                                        "shortcuts": [":no_img:"],
                                        "isCustomEmoji": true
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        });

        let mut dedup = IdDeduplicator::new(100);
        let mut seq = 0;
        let msg = parse_chat_action(&action, false, &mut dedup, &mut seq).unwrap();

        assert_eq!(msg.text, "Mantap 💛 gass :face-red-heart-shape: :no_img:");
        let parts = msg.parts.expect("expected structured parts for custom emoji");
        assert_eq!(
            parts,
            vec![
                MessagePart::Text {
                    text: "Mantap 💛 gass ".to_string(),
                },
                MessagePart::Emoji {
                    url: "https://yt3.ggpht.com/heart-48.png".to_string(),
                    alt: ":face-red-heart-shape:".to_string(),
                },
                MessagePart::Text {
                    text: " :no_img:".to_string(),
                },
            ]
        );
    }

    #[test]
    fn unicode_only_emojis_stay_lightweight_without_parts() {
        let action = json!({
            "addChatItemAction": {
                "item": {
                    "liveChatTextMessageRenderer": {
                        "id": "msg-unicode-only",
                        "authorName": { "simpleText": "Andi" },
                        "authorExternalChannelId": "UC_andi",
                        "message": {
                            "runs": [
                                { "text": "Semangat " },
                                {
                                    "emoji": {
                                        "emojiId": "🔥",
                                        "shortcuts": [":fire:"]
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        });

        let mut dedup = IdDeduplicator::new(100);
        let mut seq = 0;
        let msg = parse_chat_action(&action, false, &mut dedup, &mut seq).unwrap();
        assert_eq!(msg.text, "Semangat 🔥");
        assert!(msg.parts.is_none());
    }
}
