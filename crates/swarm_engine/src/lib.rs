//! `swarm_engine`: Core 100% Rust asynchronous Swarm runtime for SwarmCraft IDE.
//!
//! Implements the Swarm protocol:
//! - Persistent append-only SQLite Message Board with `#seq`, `@mentions`, `#channels`, and zero-polling `swarm_wait`
//! - Isolated Git Worktrees (`inherit`, `share`, `branch`) with diff summaries and merge helpers
//! - Multi-LLM BYOK router (Gemini, Anthropic Claude, OpenAI-compatible, Ollama) with FinOps & HTTP 429 Auto-Fallback
//! - Coordinator/Worker/Verifier/Helper state machine + `@narrator` & `@monitor` governance
//! - Swarm Blueprints (1-click organogram presets) and Time-Travel Replay

pub mod blueprints;
pub mod board;
pub mod error;
pub mod governance;
pub mod llm;
pub mod mcp;
pub mod models;
pub mod orchestrator;
pub mod replay;
pub mod tools;
pub mod voice;
pub mod worktree;

pub use blueprints::{BlueprintAgentSpec, BlueprintChannelSpec, SwarmBlueprint};
pub use board::{BoardFilter, MessageBoard};
pub use error::{Result, SwarmError};
pub use governance::{FinOpsTracker, ModelPricing, NarratorOverview, StallMonitorConfig};
pub use llm::{
    ChatMessage, ChatRole, LlmProvider, LlmRequest, LlmResponse, LlmRouter, ProviderConfig,
    ProviderKind, TokenUsage, ToolCall, ToolDefinition,
};
pub use mcp::{
    HttpMcpClient, McpCallResult, McpClient, McpRegistry, McpServerConfig, McpToolInfo,
    McpTransport, StdioMcpClient,
};
pub use models::{
    AgentKind, AgentNode, AgentState, BoardMessage, Channel, QuotaStatus, SwarmEvent,
    SwarmSession, SwarmSnapshot, WorkspaceMode,
};
pub use orchestrator::{AddAgentRequest, SwarmOrchestrator};
pub use replay::ReplayEngine;
pub use tools::{tool_definitions_for, ScopedToolRunner, SwarmToolDispatcher, ToolOutput};
pub use voice::{
    AudioClip, GeminiAudioTranscriber, OpenAiWhisperTranscriber, TranscriptionResult,
    VoiceCoordinatorBridge, VoiceTranscriber,
};
pub use worktree::{DiffSummary, WorktreeHandle, WorktreeManager};
