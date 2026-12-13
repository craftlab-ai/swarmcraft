//! Message Board Panel state: chronological `#seq` feed, channel filtering,
//! `@mention` / `[done]` / `[stall]` badges, and `@narrator` Overview tab.

use serde::{Deserialize, Serialize};
use swarm_engine::{BoardMessage, NarratorOverview};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoardPanelTab {
    Feed,
    Overview,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardFeedItem {
    pub seq: u64,
    pub channel: String,
    pub author: String,
    pub text: String,
    pub mentions: Vec<String>,
    pub channel_mentions: Vec<String>,
    pub is_done: bool,
    pub is_stall: bool,
    pub is_voice: bool,
}

impl From<&BoardMessage> for BoardFeedItem {
    fn from(m: &BoardMessage) -> Self {
        Self {
            seq: m.seq,
            channel: m.channel.clone(),
            author: m.author.clone(),
            text: m.text.clone(),
            mentions: m.mentions.clone(),
            channel_mentions: m.channel_mentions.clone(),
            is_done: m.is_done,
            is_stall: m.is_stall,
            is_voice: m.text.contains("[voice]"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MessageBoardPanelState {
    pub active_tab: BoardPanelTab,
    pub active_channel: Option<String>,
    pub search_query: String,
    pub feed: Vec<BoardFeedItem>,
    pub overview: Option<NarratorOverview>,
}

impl Default for MessageBoardPanelState {
    fn default() -> Self {
        Self {
            active_tab: BoardPanelTab::Feed,
            active_channel: None,
            search_query: String::new(),
            feed: Vec::new(),
            overview: None,
        }
    }
}

impl MessageBoardPanelState {
    pub fn sync(&mut self, messages: &[BoardMessage], overview: Option<NarratorOverview>) {
        self.feed = messages.iter().map(BoardFeedItem::from).collect();
        self.overview = overview;
    }

    pub fn visible_items(&self) -> Vec<&BoardFeedItem> {
        let q = self.search_query.trim().to_lowercase();
        self.feed
            .iter()
            .filter(|item| match &self.active_channel {
                None | Some(_) if self.active_channel.as_deref() == Some("all") => true,
                None => true,
                Some(ch) => &item.channel == ch,
            })
            .filter(|item| {
                if q.is_empty() {
                    return true;
                }
                item.text.to_lowercase().contains(&q)
                    || item.author.to_lowercase().contains(&q)
                    || format!("#{}", item.seq).contains(&q)
            })
            .collect()
    }
}
