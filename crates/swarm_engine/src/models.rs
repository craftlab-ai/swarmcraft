use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Coordinator,
    Worker,
    Verifier,
    Helper,
    Narrator,
    Monitor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Waiting,
    Working,
    Stopped,
    Killed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    Inherit,
    Share,
    Branch,
}

impl Default for WorkspaceMode {
    fn default() -> Self {
        Self::Inherit
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaStatus {
    Ok,
    Low,
    Exhausted,
}

impl Default for QuotaStatus {
    fn default() -> Self {
        Self::Ok
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentNode {
    pub name: String,
    pub kind: AgentKind,
    pub parent: Option<String>,
    pub state: AgentState,
    pub model: String,
    pub fallback_chain: Vec<String>,
    pub channels: Vec<String>,
    pub workspace_mode: WorkspaceMode,
    pub worktree_path: Option<PathBuf>,
    pub branch_name: Option<String>,
    pub allowed_mcps: Vec<String>,
    pub current_activity: Option<String>,
    pub last_read_seq: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub quota_status: QuotaStatus,
    pub created_at: DateTime<Utc>,
}

impl AgentNode {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Channel {
    pub name: String,
    pub topic: String,
    pub creator: String,
    pub subscribers: Vec<String>,
    pub archived: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardMessage {
    pub seq: u64,
    pub channel: String,
    pub author: String,
    pub text: String,
    pub mentions: Vec<String>,
    pub channel_mentions: Vec<String>,
    pub is_done: bool,
    pub is_stall: bool,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmSession {
    pub id: String,
    pub title: String,
    pub root_repo_path: PathBuf,
    pub default_model: String,
    pub budget_cap_usd: Option<f64>,
    pub total_cost_usd: f64,
    pub created_at: DateTime<Utc>,
}

/// Complete point-in-time snapshot used both for live GPUI rendering and Time-Travel Replay.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmSnapshot {
    pub at_seq: u64,
    pub title: String,
    pub agents: Vec<AgentNode>,
    pub channels: Vec<Channel>,
    pub recent_messages: Vec<BoardMessage>,
    pub total_cost_usd: f64,
    pub budget_cap_usd: Option<f64>,
}

/// Real-time events emitted to the GPUI Organogram & persisted for Time-Travel Replay.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SwarmEvent {
    TitleChanged {
        title: String,
    },
    AgentAdded {
        agent: AgentNode,
    },
    AgentStateChanged {
        name: String,
        state: AgentState,
        activity: Option<String>,
    },
    AgentModelSwitched {
        name: String,
        from_model: String,
        to_model: String,
        reason: String,
        auto_fallback: bool,
    },
    AgentQuotaChanged {
        name: String,
        quota_status: QuotaStatus,
    },
    AgentCostUpdated {
        name: String,
        input_tokens: u64,
        output_tokens: u64,
        cost_usd: f64,
        session_total_usd: f64,
    },
    AgentMcpUpdated {
        name: String,
        allowed_mcps: Vec<String>,
    },
    AgentKilled {
        name: String,
    },
    ChannelCreated {
        channel: Channel,
    },
    ChannelMembershipChanged {
        channel: String,
        agent: String,
        subscribed: bool,
    },
    ChannelArchived {
        channel: String,
    },
    MessagePosted {
        message: BoardMessage,
    },
}
