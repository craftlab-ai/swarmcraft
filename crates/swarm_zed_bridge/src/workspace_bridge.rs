//! Deep Zed `Workspace` & `TitleBar` bridge for SwarmCraft IDE.
//!
//! Coordinates instant `WorkbenchMode::{AgentFirst, Ide}` switching (`Ctrl+Shift+I`),
//! preserves open editor tabs and per-worktree terminals across mode toggles, and dispatches
//! global `swarm::*` actions to `SwarmOrchestrator` and `SwarmShellState`.

use crate::worktrees_panel::SwarmWorktreesSection;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use swarm_engine::{McpRegistry, Result, SwarmError, SwarmOrchestrator};
use swarm_ui::{SwarmShellState, TitleBarSummary, WorkbenchMode};

/// Global actions registered in Zed's keymap (`Ctrl+Shift+I`, Command Palette, and TitleBar).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ZedSwarmAction {
    /// `swarm::ToggleWorkbenchMode` (`Ctrl+Shift+I`)
    ToggleWorkbenchMode,
    /// `swarm::OpenAgentDiff` — switches to `Ide` mode focused on `agent_name`'s worktree diff
    OpenAgentDiff { agent_name: String },
    /// `swarm::OpenAgentTerminal` — opens/focuses a terminal rooted at `agent_name`'s worktree
    OpenAgentTerminal { agent_name: String },
    /// `swarm::MergeAgentWorktree` — merges `agent_name`'s isolated branch into main
    MergeAgentWorktree { agent_name: String },
    /// `swarm::RequestAgentFix` — posts fix feedback to `@<agent_name>` on the board
    RequestAgentFix {
        agent_name: String,
        feedback: String,
    },
}

/// Top-level bridge mounted inside Zed's `Workspace` (`crates/workspace/src/workspace.rs`).
pub struct ZedWorkspaceBridge {
    pub shell: SwarmShellState,
    pub worktrees_panel: SwarmWorktreesSection,
    /// Preserved IDE editor tabs when switching back and forth between `Ide` and `AgentFirst`.
    pub open_editor_tabs: Vec<PathBuf>,
    /// Per-agent terminal working directories (confined to each agent's worktree).
    pub agent_terminals: HashMap<String, PathBuf>,
}

impl ZedWorkspaceBridge {
    pub fn new(user_name: &str, default_model: &str, budget_cap_usd: Option<f64>) -> Self {
        Self {
            shell: SwarmShellState::new(user_name, default_model, budget_cap_usd),
            worktrees_panel: SwarmWorktreesSection::default(),
            open_editor_tabs: Vec::new(),
            agent_terminals: HashMap::new(),
        }
    }

    pub fn mode(&self) -> WorkbenchMode {
        self.shell.mode
    }

    pub fn title_bar(&self) -> &TitleBarSummary {
        &self.shell.title_bar
    }

    /// Synchronizes both the Agent-First Shell (`Organogram`, `Board`, `Inspector`)
    /// and the IDE-mode `SWARM WORKTREES` sidebar / Diff banner.
    pub async fn sync_all(
        &mut self,
        orch: &SwarmOrchestrator,
        mcp_registry: &McpRegistry,
    ) -> Result<()> {
        self.shell.refresh(orch, mcp_registry).await?;
        self.worktrees_panel
            .sync(orch, self.shell.ide_focused_agent.as_deref())
            .await?;
        Ok(())
    }

    /// Dispatches a global `ZedSwarmAction` and keeps all views synchronized.
    pub async fn dispatch(
        &mut self,
        orch: &SwarmOrchestrator,
        mcp_registry: &McpRegistry,
        action: ZedSwarmAction,
    ) -> Result<String> {
        match action {
            ZedSwarmAction::ToggleWorkbenchMode => {
                let mode = self.shell.toggle_workbench_mode();
                self.sync_all(orch, mcp_registry).await?;
                Ok(format!("workbench mode -> {:?}", mode))
            }
            ZedSwarmAction::OpenAgentDiff { agent_name } => {
                let agent = orch
                    .get_agent(&agent_name)
                    .await
                    .ok_or_else(|| SwarmError::AgentNotFound(agent_name.clone()))?;
                if let Some(wt) = agent.worktree_path {
                    if !self.open_editor_tabs.contains(&wt) {
                        self.open_editor_tabs.push(wt);
                    }
                }
                self.shell.open_agent_diff_in_ide(&agent_name);
                self.sync_all(orch, mcp_registry).await?;
                Ok(format!("opened diff for @{} in IDE mode", agent_name))
            }
            ZedSwarmAction::OpenAgentTerminal { agent_name } => {
                let agent = orch
                    .get_agent(&agent_name)
                    .await
                    .ok_or_else(|| SwarmError::AgentNotFound(agent_name.clone()))?;
                let cwd = match agent.worktree_path {
                    Some(p) => p,
                    None => orch.root_repo_path().await,
                };
                self.agent_terminals.insert(agent_name.clone(), cwd.clone());
                self.shell.mode = WorkbenchMode::Ide;
                self.sync_all(orch, mcp_registry).await?;
                Ok(format!(
                    "opened terminal for @{} at {}",
                    agent_name,
                    cwd.display()
                ))
            }
            ZedSwarmAction::MergeAgentWorktree { agent_name } => {
                let out = self
                    .worktrees_panel
                    .merge_to_main(orch, &agent_name)
                    .await?;
                self.sync_all(orch, mcp_registry).await?;
                Ok(out)
            }
            ZedSwarmAction::RequestAgentFix {
                agent_name,
                feedback,
            } => {
                let msg = self
                    .worktrees_panel
                    .request_fix(orch, &agent_name, &feedback)
                    .await?;
                self.sync_all(orch, mcp_registry).await?;
                Ok(format!("posted fix request #{} to @{}", msg.seq, agent_name))
            }
        }
    }
}
