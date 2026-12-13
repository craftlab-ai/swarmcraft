use thiserror::Error;

pub type Result<T> = std::result::Result<T, SwarmError>;

#[derive(Debug, Error)]
pub enum SwarmError {
    #[error("invalid agent name '{0}': must be lowercase alphanumeric/hyphen/underscore, max 24 chars, and not reserved")]
    InvalidAgentName(String),

    #[error("agent '{0}' already exists (killed names cannot be reused)")]
    AgentAlreadyExists(String),

    #[error("agent '{0}' not found")]
    AgentNotFound(String),

    #[error("agent '{0}' is killed and cannot be revived")]
    AgentKilled(String),

    #[error("agent '{0}' is currently working; wait until it is waiting before switching model")]
    AgentBusy(String),

    #[error("permission denied: {0}")]
    PermissionDenied(String),

    #[error("channel '{0}' not found")]
    ChannelNotFound(String),

    #[error("channel '{0}' already exists")]
    ChannelAlreadyExists(String),

    #[error("channel '{0}' is archived and read-only")]
    ChannelArchived(String),

    #[error("invalid channel mention '@#main': use '@all' instead")]
    MainChannelMentionRefused,

    #[error("quota exhausted for model '{model}': {detail}")]
    QuotaExhausted { model: String, detail: String },

    #[error("session budget exceeded: spent ${spent:.4} >= cap ${cap:.4}")]
    BudgetExceeded { spent: f64, cap: f64 },

    #[error("provider '{0}' is not configured")]
    ProviderNotConfigured(String),

    #[error("LLM HTTP error ({status}): {body}")]
    LlmHttp { status: u16, body: String },

    #[error("git worktree error: {0}")]
    GitWorktree(String),

    #[error("tool execution error: {0}")]
    ToolExecution(String),

    #[error("MCP error: {0}")]
    Mcp(String),

    #[error("voice error: {0}")]
    Voice(String),

    #[error("sqlite error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("http client error: {0}")]
    Http(#[from] reqwest::Error),
}
