//! `SWARM WORKTREES` sidebar section and floating `WorktreeDiffBanner` for Zed's `Open IDE` mode.
//!
//! Lists every isolated agent worktree (`swarm/<session>/<agent>`) with live diff stats,
//! FinOps cost, automatic verifier approval detection, and direct `Merge to Main` / `Request Fix` actions.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use swarm_engine::{
    AgentKind, AgentState, BoardFilter, BoardMessage, DiffSummary, Result, SwarmOrchestrator,
    WorkspaceMode,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmWorktreeEntry {
    pub agent_name: String,
    pub branch_name: String,
    pub worktree_path: PathBuf,
    pub workspace_mode: WorkspaceMode,
    pub state: AgentState,
    pub cost_usd: f64,
    pub diff: DiffSummary,
    pub diff_badge: String,
    pub verified_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeDiffBanner {
    pub agent_name: String,
    pub branch_name: String,
    pub verified_by: Option<String>,
    pub diff_badge: String,
    pub cost_usd: f64,
    pub banner_text: String,
    pub can_merge_to_main: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SwarmWorktreesSection {
    pub entries: Vec<SwarmWorktreeEntry>,
    pub active_banner: Option<WorktreeDiffBanner>,
}

impl SwarmWorktreesSection {
    /// Synchronizes the sidebar worktree list and optional active diff banner from `SwarmOrchestrator`.
    pub async fn sync(
        &mut self,
        orch: &SwarmOrchestrator,
        focused_agent: Option<&str>,
    ) -> Result<()> {
        let agents = orch.status().await;
        let verifier_names: HashSet<String> = agents
            .iter()
            .filter(|a| a.kind == AgentKind::Verifier)
            .map(|a| a.name.clone())
            .collect();

        let all_msgs = orch.board().read_board(&BoardFilter {
            since: 0,
            channel: Some("*".into()),
            subscribed_channels: vec![],
        })?;

        let mut entries = Vec::new();
        for agent in agents {
            if !matches!(agent.workspace_mode, WorkspaceMode::Share | WorkspaceMode::Branch) {
                continue;
            }
            let Some(wt_path) = agent.worktree_path.clone() else {
                continue;
            };
            let diff = orch.agent_diff(&agent.name).await.unwrap_or(DiffSummary {
                files_changed: 0,
                insertions: 0,
                deletions: 0,
                changed_files: vec![],
            });
            let diff_badge = format!("+{} -{}", diff.insertions, diff.deletions);
            let branch_name = agent
                .branch_name
                .clone()
                .unwrap_or_else(|| format!("swarm/{}", agent.name));
            let verified_by =
                detect_verifier_approval(&agent.name, &agent.channels, &verifier_names, &all_msgs);

            entries.push(SwarmWorktreeEntry {
                agent_name: agent.name,
                branch_name,
                worktree_path: wt_path,
                workspace_mode: agent.workspace_mode,
                state: agent.state,
                cost_usd: agent.cost_usd,
                diff,
                diff_badge,
                verified_by,
            });
        }
        entries.sort_by(|a, b| a.agent_name.cmp(&b.agent_name));

        self.active_banner = focused_agent.and_then(|name| {
            entries.iter().find(|e| e.agent_name == name).map(|e| {
                let verification_text = match &e.verified_by {
                    Some(v) => format!("Verified by @{}", v),
                    None => "Pending verification".into(),
                };
                WorktreeDiffBanner {
                    agent_name: e.agent_name.clone(),
                    branch_name: e.branch_name.clone(),
                    verified_by: e.verified_by.clone(),
                    diff_badge: e.diff_badge.clone(),
                    cost_usd: e.cost_usd,
                    banner_text: format!(
                        "Worktree: @{} · {} · {} · ${:.3}",
                        e.agent_name, verification_text, e.diff_badge, e.cost_usd
                    ),
                    can_merge_to_main: e.state != AgentState::Working,
                }
            })
        });

        self.entries = entries;
        Ok(())
    }

    /// Merges the focused agent's isolated branch into the main repository and posts a confirmation.
    pub async fn merge_to_main(
        &mut self,
        orch: &SwarmOrchestrator,
        agent_name: &str,
    ) -> Result<String> {
        let merge_output = orch.merge_agent_worktree(agent_name).await?;
        orch.board().post_message(
            Some("main"),
            "user",
            &format!("@coordinator merged @{} worktree into main", agent_name),
        )?;
        self.sync(orch, Some(agent_name)).await?;
        Ok(merge_output)
    }

    /// Sends a structured fix request directly to `@<agent_name>` on the shared Message Board.
    pub async fn request_fix(
        &mut self,
        orch: &SwarmOrchestrator,
        agent_name: &str,
        feedback: &str,
    ) -> Result<BoardMessage> {
        let channel = orch
            .get_agent(agent_name)
            .await
            .and_then(|a| a.channels.iter().find(|c| c.as_str() != "main").cloned())
            .unwrap_or_else(|| "main".into());

        let msg = orch.board().post_message(
            Some(&channel),
            "user",
            &format!("@{} [fix-requested] {}", agent_name, feedback.trim()),
        )?;
        self.sync(orch, Some(agent_name)).await?;
        Ok(msg)
    }
}

/// Checks if any `Verifier` posted a `[done]` approval mentioning `agent_name` or inside its channel.
fn detect_verifier_approval(
    agent_name: &str,
    agent_channels: &[String],
    verifier_names: &HashSet<String>,
    messages: &[BoardMessage],
) -> Option<String> {
    messages.iter().rev().find_map(|m| {
        if !verifier_names.contains(&m.author) || !m.is_done {
            return None;
        }
        let mentions_agent = m.text.contains(agent_name)
            || m.mentions.iter().any(|t| t == agent_name)
            || agent_channels.iter().any(|c| c != "main" && c == &m.channel);
        if mentions_agent {
            Some(m.author.clone())
        } else {
            None
        }
    })
}
