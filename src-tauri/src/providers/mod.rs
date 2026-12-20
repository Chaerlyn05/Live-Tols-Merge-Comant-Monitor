pub mod tiktok;
pub mod youtube;

use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    TikTok,
    YouTube,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    #[default]
    Chat,
    Gift,
    Join,
    Share,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum MessagePart {
    Text { text: String },
    Emoji { url: String, alt: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub platform: Platform,
    #[serde(default)]
    pub kind: MessageKind,
    pub username: String,
    pub display_name: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts: Option<Vec<MessagePart>>,
    pub timestamp: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badges: Option<Vec<String>>,
    #[serde(default)]
    pub is_gift: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Error,
}

#[derive(Debug, Clone)]
pub struct ProviderStatusUpdate {
    pub status: ConnectionStatus,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TikTokViewerEntry {
    pub username: String,
    pub display_name: String,
    pub is_top: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TikTokViewerSnapshot {
    pub viewer_count: u64,
    pub viewer_count_text: String,
    pub source_label: String,
    pub viewers: Vec<TikTokViewerEntry>,
}

impl Default for TikTokViewerSnapshot {
    fn default() -> Self {
        Self {
            viewer_count: 0,
            viewer_count_text: "0".to_string(),
            source_label: "Top penonton".to_string(),
            viewers: Vec::new(),
        }
    }
}

/// Format jumlah penonton secara ringkas menggunakan koma desimal (mis. 1,8K, 2,4M).
pub fn format_viewer_count(count: i64) -> String {
    if count <= 0 {
        return "0".to_string();
    }
    let n = count as u64;
    if n < 1_000 {
        return n.to_string();
    }
    if n < 1_000_000 {
        let tenths = (n + 50) / 100;
        if tenths >= 10_000 {
            return "1M".to_string();
        }
        return format_tenths(tenths, 'K');
    }
    if n < 1_000_000_000 {
        let tenths = (n + 50_000) / 100_000;
        if tenths >= 10_000 {
            return "1B".to_string();
        }
        return format_tenths(tenths, 'M');
    }
    let tenths = (n + 50_000_000) / 100_000_000;
    format_tenths(tenths, 'B')
}

fn format_tenths(tenths: u64, suffix: char) -> String {
    let whole = tenths / 10;
    let frac = tenths % 10;
    if frac == 0 {
        format!("{whole}{suffix}")
    } else {
        format!("{whole},{frac}{suffix}")
    }
}

#[allow(async_fn_in_trait)]
pub trait ChatProvider: Send + Sync {
    async fn run(&self, tx: mpsc::Sender<ChatMessage>) -> Result<(), String>;
}

/// Bounded FIFO deduplicator to drop duplicate message IDs with constant memory.
pub struct IdDeduplicator {
    capacity: usize,
    seen: HashSet<String>,
    order: VecDeque<String>,
}

impl IdDeduplicator {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            seen: HashSet::with_capacity(capacity.max(1)),
            order: VecDeque::with_capacity(capacity.max(1)),
        }
    }

    /// Returns `true` if `id` has not been seen recently, `false` if duplicate.
    pub fn insert(&mut self, id: String) -> bool {
        if self.seen.contains(&id) {
            return false;
        }
        if self.order.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        self.order.push_back(id.clone());
        self.seen.insert(id);
        true
    }
}

pub fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_viewer_count_handles_zero_negative_and_small_numbers() {
        assert_eq!(format_viewer_count(-10), "0");
        assert_eq!(format_viewer_count(0), "0");
        assert_eq!(format_viewer_count(1), "1");
        assert_eq!(format_viewer_count(42), "42");
        assert_eq!(format_viewer_count(999), "999");
    }

    #[test]
    fn format_viewer_count_formats_thousands_and_millions_with_comma() {
        assert_eq!(format_viewer_count(1_000), "1K");
        assert_eq!(format_viewer_count(1_049), "1K");
        assert_eq!(format_viewer_count(1_050), "1,1K");
        assert_eq!(format_viewer_count(1_800), "1,8K");
        assert_eq!(format_viewer_count(1_849), "1,8K");
        assert_eq!(format_viewer_count(1_850), "1,9K");
        assert_eq!(format_viewer_count(12_340), "12,3K");
        assert_eq!(format_viewer_count(999_949), "999,9K");
        assert_eq!(format_viewer_count(999_950), "1M");
        assert_eq!(format_viewer_count(1_200_000), "1,2M");
        assert_eq!(format_viewer_count(2_000_000), "2M");
        assert_eq!(format_viewer_count(999_950_000), "1B");
        assert_eq!(format_viewer_count(1_500_000_000), "1,5B");
    }
}
