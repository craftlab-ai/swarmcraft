//! Agent Inspector Drawer state: FinOps + Auto-Fallback chain, granular per-node MCP
//! permission toggles, worktree diff summary, and node control actions.

use serde::{Deserialize, Serialize};
use swarm_engine::{AgentNode, ChatMessage, DiffSummary, QuotaStatus, WorkspaceMode};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToggleItem {
    pub server_name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectorSnapshot {
    pub agent: AgentNode,
    pub mcp_toggles: Vec<McpToggleItem>,
    pub fallback_chain: Vec<String>,
    pub diff_summary: Option<DiffSummary>,
    pub recent_history: Vec<ChatMessage>,
    pub can_open_diff_in_ide: bool,
    pub can_merge_to_main: bool,
    pub can_switch_model: bool,
    pub needs_quota_attention: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AgentInspectorState {
    pub is_open: bool,
    pub current: Option<InspectorSnapshot>,
}

impl AgentInspectorState {
    pub fn inspect(
        &mut self,
        agent: AgentNode,
        registered_mcps: &[String],
        diff_summary: Option<DiffSummary>,
        history: Vec<ChatMessage>,
    ) {
        let mut all_mcps: Vec<String> = registered_mcps.to_vec();
        for m in &agent.allowed_mcps {
            if !all_mcps.contains(m) {
                all_mcps.push(m.clone());
            }
        }
        all_mcps.sort();

        let mcp_toggles = all_mcps
            .into_iter()
            .map(|server_name| {
                let enabled = agent.allowed_mcps.iter().any(|m| m == &server_name);
                McpToggleItem {
                    server_name,
                    enabled,
                }
            })
            .collect();

        let has_isolated_worktree =
            matches!(agent.workspace_mode, WorkspaceMode::Share | WorkspaceMode::Branch);
        let has_changes = diff_summary
            .as_ref()
            .map(|d| d.files_changed > 0)
            .unwrap_or(false);
        let can_switch_model = agent.state != swarm_engine::AgentState::Working
            && agent.state != swarm_engine::AgentState::Killed;
        let needs_quota_attention = agent.quota_status != QuotaStatus::Ok;
        let fallback_chain = agent.fallback_chain.clone();

        self.current = Some(InspectorSnapshot {
            agent,
            mcp_toggles,
            fallback_chain,
            diff_summary,
            recent_history: history.into_iter().rev().take(20).rev().collect(),
            can_open_diff_in_ide: has_isolated_worktree || has_changes,
            can_merge_to_main: has_isolated_worktree && has_changes,
            can_switch_model,
            needs_quota_attention,
        });
        self.is_open = true;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.current = None;
    }
}
