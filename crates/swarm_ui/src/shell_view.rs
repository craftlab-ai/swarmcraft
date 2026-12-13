//! SwarmShellView: top-level Agent-First Shell controller bridging `swarm_engine`
//! with the Hero Launch Screen, Swarm Command Center, Organogram Canvas, Message Board,
//! Agent Inspector Drawer, and the instant `Open IDE` <-> `← Swarm View` toggle.

use crate::board_panel::MessageBoardPanelState;
use crate::inspector_drawer::AgentInspectorState;
use crate::organogram_view::{OrganogramScene, OrganogramViewState};
use serde::{Deserialize, Serialize};
use swarm_engine::{
    AgentState, BoardFilter, McpRegistry, Result, SwarmBlueprint, SwarmOrchestrator,
};

/// Top-level IDE mode (wired to Zed's `Workspace` in Phase 4 via `Ctrl+Shift+I`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkbenchMode {
    AgentFirst,
    Ide,
}

/// Sub-view displayed while in `WorkbenchMode::AgentFirst`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentFirstView {
    Hero,
    CommandCenter,
}

/// State for the minimalist Hero Launch Screen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeroScreenState {
    pub greeting: String,
    pub prompt_draft: String,
    pub selected_model: String,
    pub budget_cap_usd: Option<f64>,
    pub voice_recording: bool,
    pub available_blueprints: Vec<SwarmBlueprint>,
}

impl HeroScreenState {
    pub fn new(user_name: &str, default_model: &str, budget_cap_usd: Option<f64>) -> Self {
        Self {
            greeting: format!("Hey {}, what should we build today?", user_name),
            prompt_draft: String::new(),
            selected_model: default_model.to_string(),
            budget_cap_usd,
            voice_recording: false,
            available_blueprints: SwarmBlueprint::built_in_presets(),
        }
    }
}

/// Summary rendered in the custom Zed TitleBar in both `AgentFirst` and `Ide` modes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TitleBarSummary {
    pub mode: WorkbenchMode,
    pub swarm_title: String,
    pub working_count: usize,
    pub waiting_count: usize,
    pub spent_usd: f64,
    pub budget_cap_usd: Option<f64>,
    pub toggle_button_label: String,
    pub is_replaying: bool,
}

/// Complete Agent-First Shell controller (GPUI-ready view state).
pub struct SwarmShellState {
    pub mode: WorkbenchMode,
    pub agent_view: AgentFirstView,
    pub hero: HeroScreenState,
    pub organogram: OrganogramViewState,
    pub board_panel: MessageBoardPanelState,
    pub inspector: AgentInspectorState,
    /// When the user clicks "Open Diff in IDE" from the Inspector, records which agent
    /// worktree should be focused in Zed's MultiBuffer diff view.
    pub ide_focused_agent: Option<String>,
    pub last_scene: Option<OrganogramScene>,
    pub title_bar: TitleBarSummary,
}

impl SwarmShellState {
    pub fn new(user_name: &str, default_model: &str, budget_cap_usd: Option<f64>) -> Self {
        Self {
            mode: WorkbenchMode::AgentFirst,
            agent_view: AgentFirstView::Hero,
            hero: HeroScreenState::new(user_name, default_model, budget_cap_usd),
            organogram: OrganogramViewState::default(),
            board_panel: MessageBoardPanelState::default(),
            inspector: AgentInspectorState::default(),
            ide_focused_agent: None,
            last_scene: None,
            title_bar: TitleBarSummary {
                mode: WorkbenchMode::AgentFirst,
                swarm_title: "Untitled Swarm".into(),
                working_count: 0,
                waiting_count: 1,
                spent_usd: 0.0,
                budget_cap_usd,
                toggle_button_label: "Open IDE".into(),
                is_replaying: false,
            },
        }
    }

    /// Toggles instantaneously between `AgentFirst` and `Ide` (`Ctrl+Shift+I`)
    /// without destroying organogram selection, replay cursor, or swarm state.
    pub fn toggle_workbench_mode(&mut self) -> WorkbenchMode {
        self.mode = match self.mode {
            WorkbenchMode::AgentFirst => WorkbenchMode::Ide,
            WorkbenchMode::Ide => WorkbenchMode::AgentFirst,
        };
        self.update_toggle_label();
        self.mode
    }

    /// Launches a 1-click Swarm Blueprint from the Hero screen and transitions
    /// directly into the Swarm Command Center.
    pub async fn launch_blueprint(
        &mut self,
        orch: &SwarmOrchestrator,
        mcp_registry: &McpRegistry,
        blueprint: &SwarmBlueprint,
        goal: &str,
    ) -> Result<()> {
        orch.apply_blueprint(blueprint, goal, vec![]).await?;
        self.agent_view = AgentFirstView::CommandCenter;
        self.refresh(orch, mcp_registry).await?;
        Ok(())
    }

    /// Rebuilds the OrganogramScene (Live or Time-Travel Replay), Message Board feed,
    /// Narrator Overview, Inspector Drawer, and TitleBar metrics from `SwarmOrchestrator`.
    pub async fn refresh(
        &mut self,
        orch: &SwarmOrchestrator,
        mcp_registry: &McpRegistry,
    ) -> Result<()> {
        let head_seq = orch.board().head_seq()?;
        self.organogram.scrubber.update_head(head_seq);

        let target_seq = self.organogram.scrubber.active_seq();
        let snapshot = orch.replay_at(target_seq).await?;

        let all_msgs = orch.board().read_board(&BoardFilter {
            since: 0,
            channel: Some("*".into()),
            subscribed_channels: vec![],
        })?;
        let visible_msgs: Vec<_> = all_msgs
            .into_iter()
            .filter(|m| m.seq <= target_seq || self.organogram.scrubber.is_live())
            .collect();

        let overview = orch.narrator_overview().await.ok();
        self.board_panel.sync(&visible_msgs, overview);

        let scene = self.organogram.build_scene(&snapshot, &visible_msgs);
        self.last_scene = Some(scene);

        let working_count = snapshot
            .agents
            .iter()
            .filter(|a| a.state == AgentState::Working)
            .count();
        let waiting_count = snapshot
            .agents
            .iter()
            .filter(|a| a.state == AgentState::Waiting)
            .count();

        self.title_bar = TitleBarSummary {
            mode: self.mode,
            swarm_title: snapshot.title.clone(),
            working_count,
            waiting_count,
            spent_usd: snapshot.total_cost_usd,
            budget_cap_usd: snapshot.budget_cap_usd,
            toggle_button_label: String::new(),
            is_replaying: !self.organogram.scrubber.is_live(),
        };
        self.update_toggle_label();

        if let Some(selected) = self.organogram.selected_agent.clone() {
            if let Some(agent) = snapshot.agents.iter().find(|a| a.name == selected).cloned() {
                let registered = mcp_registry.registered_servers().await;
                let diff = orch.agent_diff(&selected).await.ok();
                let history = orch.agent_history(&selected).await.unwrap_or_default();
                self.inspector.inspect(agent, &registered, diff, history);
            } else {
                self.inspector.close();
            }
        }

        Ok(())
    }

    /// Selects an agent node and opens the Agent Inspector Drawer.
    pub async fn select_agent(
        &mut self,
        orch: &SwarmOrchestrator,
        mcp_registry: &McpRegistry,
        agent_name: Option<String>,
    ) -> Result<()> {
        self.organogram.selected_agent = agent_name;
        if self.organogram.selected_agent.is_none() {
            self.inspector.close();
        }
        self.refresh(orch, mcp_registry).await
    }

    /// Toggles an MCP server permission for the inspected agent node.
    pub async fn toggle_agent_mcp(
        &mut self,
        orch: &SwarmOrchestrator,
        mcp_registry: &McpRegistry,
        agent_name: &str,
        server_name: &str,
    ) -> Result<()> {
        if let Some(agent) = orch.get_agent(agent_name).await {
            let mut mcps = agent.allowed_mcps;
            if let Some(pos) = mcps.iter().position(|m| m == server_name) {
                mcps.remove(pos);
            } else {
                mcps.push(server_name.to_string());
                mcps.sort();
            }
            orch.set_agent_mcps(agent_name, mcps).await?;
            self.refresh(orch, mcp_registry).await?;
        }
        Ok(())
    }

    /// Scrubs Time-Travel Replay to `seq` and refreshes the organogram snapshot.
    pub async fn scrub_replay(
        &mut self,
        orch: &SwarmOrchestrator,
        mcp_registry: &McpRegistry,
        seq: u64,
    ) -> Result<()> {
        self.organogram.scrubber.scrub_to(seq);
        self.refresh(orch, mcp_registry).await
    }

    /// Switches to `WorkbenchMode::Ide` focused on `agent_name`'s worktree diff.
    pub fn open_agent_diff_in_ide(&mut self, agent_name: impl Into<String>) {
        self.ide_focused_agent = Some(agent_name.into());
        self.mode = WorkbenchMode::Ide;
        self.update_toggle_label();
    }

    fn update_toggle_label(&mut self) {
        self.title_bar.mode = self.mode;
        self.title_bar.toggle_button_label = match self.mode {
            WorkbenchMode::AgentFirst => "Open IDE".into(),
            WorkbenchMode::Ide => format!("← Swarm View ({} working)", self.title_bar.working_count),
        };
    }
}
