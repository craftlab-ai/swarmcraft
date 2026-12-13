use crate::blueprints::SwarmBlueprint;
use crate::board::{BoardFilter, MessageBoard};
use crate::error::{Result, SwarmError};
use crate::governance::{detect_stall, FinOpsTracker, NarratorOverview};
use crate::llm::{ChatMessage, ChatRole, LlmRequest, LlmResponse, LlmRouter};
use crate::models::{
    AgentKind, AgentNode, AgentState, BoardMessage, QuotaStatus, SwarmEvent, SwarmSession,
    SwarmSnapshot, WorkspaceMode,
};
use crate::replay::ReplayEngine;
use crate::worktree::{DiffSummary, WorktreeHandle, WorktreeManager};
use chrono::Utc;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct AddAgentRequest {
    pub caller: String,
    pub name: String,
    pub kind: AgentKind,
    pub brief: String,
    pub model: Option<String>,
    pub fallback_chain: Vec<String>,
    pub workspace_mode: WorkspaceMode,
    pub channels: Vec<String>,
    pub allowed_mcps: Vec<String>,
    pub fork_from: Option<String>,
    /// Optional homogeneous copies (`<name>-1..n`).
    pub count: Option<usize>,
    /// Optional sharded slices (`<name>-1..tasks.len()`).
    pub tasks: Option<Vec<String>>,
}

struct OrchestratorState {
    session: SwarmSession,
    agents: HashMap<String, AgentNode>,
    histories: HashMap<String, Vec<ChatMessage>>,
    worktrees: HashMap<String, WorktreeHandle>,
    finops: FinOpsTracker,
}

/// Core Swarm Orchestrator managing the agent organogram, shared Message Board,
/// Git Worktrees, Multi-LLM FinOps/Auto-Fallback, Governance, and Time-Travel Replay.
pub struct SwarmOrchestrator {
    board: Arc<MessageBoard>,
    worktree_mgr: WorktreeManager,
    llm_router: Arc<LlmRouter>,
    state: RwLock<OrchestratorState>,
}

impl SwarmOrchestrator {
    pub fn new(
        root_repo_path: PathBuf,
        default_model: impl Into<String>,
        budget_cap_usd: Option<f64>,
        board: Arc<MessageBoard>,
        llm_router: Arc<LlmRouter>,
    ) -> Result<Self> {
        let session_id = Uuid::new_v4().to_string()[..8].to_string();
        let default_model = default_model.into();
        let now = Utc::now();

        let session = SwarmSession {
            id: session_id.clone(),
            title: "Untitled Swarm".into(),
            root_repo_path: root_repo_path.clone(),
            default_model: default_model.clone(),
            budget_cap_usd,
            total_cost_usd: 0.0,
            created_at: now,
        };

        let coordinator = AgentNode {
            name: "coordinator".into(),
            kind: AgentKind::Coordinator,
            parent: None,
            state: AgentState::Waiting,
            model: default_model,
            fallback_chain: vec![],
            channels: vec!["main".into()],
            workspace_mode: WorkspaceMode::Inherit,
            worktree_path: Some(root_repo_path.clone()),
            branch_name: None,
            allowed_mcps: vec![],
            current_activity: None,
            last_read_seq: 0,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: 0.0,
            quota_status: QuotaStatus::Ok,
            created_at: now,
        };

        board.record_event(SwarmEvent::AgentAdded {
            agent: coordinator.clone(),
        })?;

        let mut agents = HashMap::new();
        agents.insert("coordinator".into(), coordinator);

        let mut histories = HashMap::new();
        histories.insert(
            "coordinator".into(),
            vec![ChatMessage {
                role: ChatRole::System,
                content: "You are the Swarm Coordinator. Do not write code yourself: split work, delegate to workers, judge results, and report to the user.".into(),
                tool_call_id: None,
            }],
        );

        let worktree_mgr = WorktreeManager::new(root_repo_path, session_id);

        Ok(Self {
            board,
            worktree_mgr,
            llm_router,
            state: RwLock::new(OrchestratorState {
                session,
                agents,
                histories,
                worktrees: HashMap::new(),
                finops: FinOpsTracker::new(budget_cap_usd),
            }),
        })
    }

    pub fn board(&self) -> &Arc<MessageBoard> {
        &self.board
    }

    pub async fn get_agent(&self, name: &str) -> Option<AgentNode> {
        self.state.read().await.agents.get(name).cloned()
    }

    pub async fn root_repo_path(&self) -> PathBuf {
        self.state.read().await.session.root_repo_path.clone()
    }

    pub async fn set_title(&self, caller: &str, title: impl Into<String>) -> Result<()> {
        if caller != "coordinator" {
            return Err(SwarmError::PermissionDenied(
                "only the coordinator can set the swarm title".into(),
            ));
        }
        let title = title.into();
        {
            let mut st = self.state.write().await;
            st.session.title = title.clone();
        }
        self.board.record_event(SwarmEvent::TitleChanged { title })?;
        Ok(())
    }

    /// Spawns one or more agents (`count` or `tasks`), wires channels, optional `fork`, and Git Worktrees.
    pub async fn add_agent(&self, req: AddAgentRequest) -> Result<Vec<AgentNode>> {
        let targets: Vec<(String, String)> = if let Some(tasks) = &req.tasks {
            tasks
                .iter()
                .enumerate()
                .map(|(i, slice)| {
                    (
                        format!("{}-{}", req.name, i + 1),
                        format!("{} — Slice: {}", req.brief, slice),
                    )
                })
                .collect()
        } else if let Some(n) = req.count.filter(|&n| n > 1) {
            (1..=n)
                .map(|i| (format!("{}-{}", req.name, i), req.brief.clone()))
                .collect()
        } else {
            vec![(req.name.clone(), req.brief.clone())]
        };

        let mut created = Vec::with_capacity(targets.len());

        for (agent_name, full_brief) in targets {
            validate_agent_name(&agent_name)?;

            let (model, fork_history, effective_channels) = {
                let st = self.state.read().await;
                if st.agents.contains_key(&agent_name) {
                    return Err(SwarmError::AgentAlreadyExists(agent_name));
                }
                let model = req
                    .model
                    .clone()
                    .unwrap_or_else(|| st.session.default_model.clone());

                let fork_history = if let Some(src) = &req.fork_from {
                    let h = st
                        .histories
                        .get(src)
                        .ok_or_else(|| SwarmError::AgentNotFound(src.clone()))?;
                    h.clone()
                } else {
                    vec![]
                };

                let channels = if req.channels.is_empty() {
                    if let Some(caller_node) = st.agents.get(&req.caller) {
                        caller_node
                            .channels
                            .iter()
                            .filter(|c| c.as_str() != "main")
                            .cloned()
                            .collect()
                    } else {
                        vec![]
                    }
                } else {
                    req.channels.clone()
                };

                (model, fork_history, channels)
            };

            let handle = self
                .worktree_mgr
                .create(&agent_name, req.workspace_mode)
                .await?;

            // Subscribe agent to requested channels.
            for ch in &effective_channels {
                self.board.set_subscription(ch, &agent_name, true)?;
            }

            let primary_channel = effective_channels
                .first()
                .cloned()
                .unwrap_or_else(|| "main".into());

            // Post public brief on the board (narrator/monitor briefs do not wake them as normal workers unless mentioned).
            let post_text = format!("@{} {}", agent_name, full_brief);
            let brief_msg = self
                .board
                .post_message(Some(&primary_channel), &req.caller, &post_text)?;

            let mut all_channels = vec!["main".to_string()];
            for ch in effective_channels {
                if !all_channels.contains(&ch) {
                    all_channels.push(ch);
                }
            }

            let node = AgentNode {
                name: agent_name.clone(),
                kind: req.kind,
                parent: Some(req.caller.clone()),
                state: AgentState::Waiting,
                model,
                fallback_chain: req.fallback_chain.clone(),
                channels: all_channels,
                workspace_mode: req.workspace_mode,
                worktree_path: Some(handle.path.clone()),
                branch_name: handle.branch.clone(),
                allowed_mcps: req.allowed_mcps.clone(),
                current_activity: None,
                last_read_seq: brief_msg.seq,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: 0.0,
                quota_status: QuotaStatus::Ok,
                created_at: Utc::now(),
            };

            let mut history = fork_history;
            history.push(ChatMessage {
                role: ChatRole::User,
                content: full_brief,
                tool_call_id: None,
            });

            {
                let mut st = self.state.write().await;
                st.agents.insert(agent_name.clone(), node.clone());
                st.histories.insert(agent_name.clone(), history);
                st.worktrees.insert(agent_name.clone(), handle);
            }

            self.board.record_event(SwarmEvent::AgentAdded {
                agent: node.clone(),
            })?;
            created.push(node);
        }

        Ok(created)
    }

    /// Materializes a full 1-click `SwarmBlueprint` (channels, workers, verifiers, narrator & monitor).
    pub async fn apply_blueprint(
        &self,
        blueprint: &SwarmBlueprint,
        goal_prompt: &str,
        fallback_chain: Vec<String>,
    ) -> Result<Vec<AgentNode>> {
        self.set_title("coordinator", format!("{}: {}", blueprint.name, goal_prompt))
            .await?;

        for ch in &blueprint.channels {
            let _ = self
                .board
                .create_channel(&ch.name, &ch.topic, "coordinator");
        }

        let mut spawned = Vec::new();

        if blueprint.include_narrator {
            spawned.extend(
                self.add_agent(AddAgentRequest {
                    caller: "coordinator".into(),
                    name: "narrator".into(),
                    kind: AgentKind::Narrator,
                    brief: "Maintain live executive Overview of the swarm without posting to the board.".into(),
                    model: None,
                    fallback_chain: fallback_chain.clone(),
                    workspace_mode: WorkspaceMode::Inherit,
                    channels: vec![],
                    allowed_mcps: vec![],
                    fork_from: None,
                    count: None,
                    tasks: None,
                })
                .await?,
            );
        }

        if blueprint.include_monitor {
            spawned.extend(
                self.add_agent(AddAgentRequest {
                    caller: "coordinator".into(),
                    name: "monitor".into(),
                    kind: AgentKind::Monitor,
                    brief: "Watch for swarm stalls and notify @coordinator [stall] only to break a stall.".into(),
                    model: None,
                    fallback_chain: fallback_chain.clone(),
                    workspace_mode: WorkspaceMode::Inherit,
                    channels: vec![],
                    allowed_mcps: vec![],
                    fork_from: None,
                    count: None,
                    tasks: None,
                })
                .await?,
            );
        }

        for spec in &blueprint.agents {
            let brief = format!("Goal: {}. {}", goal_prompt, spec.default_brief);
            spawned.extend(
                self.add_agent(AddAgentRequest {
                    caller: "coordinator".into(),
                    name: spec.name.clone(),
                    kind: spec.kind,
                    brief,
                    model: None,
                    fallback_chain: fallback_chain.clone(),
                    workspace_mode: spec.workspace_mode,
                    channels: spec.channels.clone(),
                    allowed_mcps: spec.allowed_mcps.clone(),
                    fork_from: None,
                    count: None,
                    tasks: None,
                })
                .await?,
            );
        }

        Ok(spawned)
    }

    /// Hot-switches a `Waiting` or `Stopped` agent to another model while preserving full conversation history.
    pub async fn switch_model(
        &self,
        caller: &str,
        target: &str,
        new_model: impl Into<String>,
        reason: impl Into<String>,
        auto_fallback: bool,
    ) -> Result<()> {
        let new_model = new_model.into();
        let reason = reason.into();
        let from_model = {
            let mut st = self.state.write().await;
            let agent = st
                .agents
                .get_mut(target)
                .ok_or_else(|| SwarmError::AgentNotFound(target.into()))?;

            if caller != "coordinator"
                && caller != target
                && agent.parent.as_deref() != Some(caller)
            {
                return Err(SwarmError::PermissionDenied(format!(
                    "'{}' cannot switch model of '{}'",
                    caller, target
                )));
            }
            if agent.state == AgentState::Killed {
                return Err(SwarmError::AgentKilled(target.into()));
            }
            if agent.state == AgentState::Working && !auto_fallback {
                return Err(SwarmError::AgentBusy(target.into()));
            }

            let old = agent.model.clone();
            agent.model = new_model.clone();
            agent.quota_status = QuotaStatus::Ok;
            old
        };

        self.board.record_event(SwarmEvent::AgentModelSwitched {
            name: target.into(),
            from_model,
            to_model: new_model,
            reason,
            auto_fallback,
        })?;
        Ok(())
    }

    /// Updates MCP server permissions for a specific organogram node.
    pub async fn set_agent_mcps(&self, target: &str, allowed_mcps: Vec<String>) -> Result<()> {
        {
            let mut st = self.state.write().await;
            let agent = st
                .agents
                .get_mut(target)
                .ok_or_else(|| SwarmError::AgentNotFound(target.into()))?;
            agent.allowed_mcps = allowed_mcps.clone();
        }
        self.board.record_event(SwarmEvent::AgentMcpUpdated {
            name: target.into(),
            allowed_mcps,
        })?;
        Ok(())
    }

    /// Permanently kills an agent and cleans up its isolated worktree.
    pub async fn kill_agent(&self, caller: &str, target: &str, force_worktree: bool) -> Result<()> {
        if target == "coordinator" {
            return Err(SwarmError::PermissionDenied(
                "cannot kill the coordinator".into(),
            ));
        }

        let worktree = {
            let mut st = self.state.write().await;
            let agent = st
                .agents
                .get_mut(target)
                .ok_or_else(|| SwarmError::AgentNotFound(target.into()))?;

            if caller != "coordinator" && agent.parent.as_deref() != Some(caller) {
                return Err(SwarmError::PermissionDenied(format!(
                    "'{}' may only kill helpers it added",
                    caller
                )));
            }
            if agent.state == AgentState::Killed {
                return Err(SwarmError::AgentKilled(target.into()));
            }

            agent.state = AgentState::Killed;
            agent.current_activity = None;
            st.worktrees.remove(target)
        };

        if let Some(handle) = worktree {
            self.worktree_mgr.remove(&handle, force_worktree).await?;
        }

        self.board.record_event(SwarmEvent::AgentKilled {
            name: target.into(),
        })?;
        Ok(())
    }

    /// Runs one LLM turn for `agent_name`, with automatic FinOps tracking and HTTP 429 Auto-Fallback.
    pub async fn run_agent_turn(
        &self,
        agent_name: &str,
        prompt: &str,
        activity_label: Option<&str>,
    ) -> Result<LlmResponse> {
        let (model, fallback_chain, messages) = {
            let mut st = self.state.write().await;
            st.finops.check_budget()?;

            let agent = st
                .agents
                .get_mut(agent_name)
                .ok_or_else(|| SwarmError::AgentNotFound(agent_name.into()))?;
            if agent.state == AgentState::Killed {
                return Err(SwarmError::AgentKilled(agent_name.into()));
            }
            agent.state = AgentState::Working;
            agent.current_activity = activity_label.map(|s| s.to_string());

            let model = agent.model.clone();
            let fallback_chain = agent.fallback_chain.clone();

            let hist = st.histories.entry(agent_name.into()).or_default();
            hist.push(ChatMessage {
                role: ChatRole::User,
                content: prompt.to_string(),
                tool_call_id: None,
            });
            (model, fallback_chain, hist.clone())
        };

        self.board.record_event(SwarmEvent::AgentStateChanged {
            name: agent_name.into(),
            state: AgentState::Working,
            activity: activity_label.map(|s| s.to_string()),
        })?;

        let req = LlmRequest {
            model: model.clone(),
            messages,
            tools: vec![],
            temperature: Some(0.2),
        };

        let result = self
            .llm_router
            .complete_with_fallback(&req, &fallback_chain)
            .await;

        match result {
            Ok((resp, switched_model)) => {
                if let Some(new_model) = switched_model {
                    self.switch_model(
                        "coordinator",
                        agent_name,
                        new_model.clone(),
                        format!("HTTP 429 rate limit on {}", model),
                        true,
                    )
                    .await?;
                    let _ = self.board.post_message(
                        Some("main"),
                        "monitor",
                        &format!(
                            "Auto-fallback triggered on @{}: {} -> {} due to rate limit.",
                            agent_name, model, new_model
                        ),
                    );
                }

                let (in_tok, out_tok, agent_cost, session_total) = {
                    let mut st = self.state.write().await;
                    let delta = st.finops.record(&resp.model, &resp.usage)?;
                    st.session.total_cost_usd = st.finops.total_spent_usd;

                    let (in_tok, out_tok, agent_cost) = {
                        let agent = st.agents.get_mut(agent_name).unwrap();
                        agent.input_tokens += resp.usage.input_tokens;
                        agent.output_tokens += resp.usage.output_tokens;
                        agent.cost_usd += delta;
                        agent.state = AgentState::Waiting;
                        agent.current_activity = None;
                        (agent.input_tokens, agent.output_tokens, agent.cost_usd)
                    };

                    if let Some(hist) = st.histories.get_mut(agent_name) {
                        hist.push(ChatMessage {
                            role: ChatRole::Assistant,
                            content: resp.content.clone(),
                            tool_call_id: None,
                        });
                    }

                    (in_tok, out_tok, agent_cost, st.finops.total_spent_usd)
                };

                self.board.record_event(SwarmEvent::AgentCostUpdated {
                    name: agent_name.into(),
                    input_tokens: in_tok,
                    output_tokens: out_tok,
                    cost_usd: agent_cost,
                    session_total_usd: session_total,
                })?;
                self.board.record_event(SwarmEvent::AgentStateChanged {
                    name: agent_name.into(),
                    state: AgentState::Waiting,
                    activity: None,
                })?;

                Ok(resp)
            }
            Err(SwarmError::QuotaExhausted { model: m, detail }) => {
                {
                    let mut st = self.state.write().await;
                    if let Some(agent) = st.agents.get_mut(agent_name) {
                        agent.state = AgentState::Waiting;
                        agent.quota_status = QuotaStatus::Exhausted;
                        agent.current_activity = Some("Quota exhausted".into());
                    }
                }
                self.board.record_event(SwarmEvent::AgentQuotaChanged {
                    name: agent_name.into(),
                    quota_status: QuotaStatus::Exhausted,
                })?;
                Err(SwarmError::QuotaExhausted { model: m, detail })
            }
            Err(e) => {
                {
                    let mut st = self.state.write().await;
                    if let Some(agent) = st.agents.get_mut(agent_name) {
                        agent.state = AgentState::Waiting;
                        agent.current_activity = None;
                    }
                }
                Err(e)
            }
        }
    }

    pub async fn agent_diff(&self, agent_name: &str) -> Result<DiffSummary> {
        let handle = {
            let st = self.state.read().await;
            st.worktrees
                .get(agent_name)
                .cloned()
                .ok_or_else(|| SwarmError::AgentNotFound(agent_name.into()))?
        };
        self.worktree_mgr.diff_summary(&handle).await
    }

    pub async fn merge_agent_worktree(&self, agent_name: &str) -> Result<String> {
        let handle = {
            let st = self.state.read().await;
            st.worktrees
                .get(agent_name)
                .cloned()
                .ok_or_else(|| SwarmError::AgentNotFound(agent_name.into()))?
        };
        self.worktree_mgr.merge_into_root(&handle).await
    }

    pub async fn status(&self) -> Vec<AgentNode> {
        let st = self.state.read().await;
        let mut nodes: Vec<AgentNode> = st.agents.values().cloned().collect();
        nodes.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        nodes
    }

    pub async fn agent_history(&self, agent_name: &str) -> Result<Vec<ChatMessage>> {
        let st = self.state.read().await;
        st.histories
            .get(agent_name)
            .cloned()
            .ok_or_else(|| SwarmError::AgentNotFound(agent_name.into()))
    }

    pub async fn narrator_overview(&self) -> Result<NarratorOverview> {
        let (title, agents) = {
            let st = self.state.read().await;
            (
                st.session.title.clone(),
                st.agents.values().cloned().collect::<Vec<_>>(),
            )
        };
        let messages = self.board.read_board(&BoardFilter {
            since: 0,
            channel: Some("*".into()),
            subscribed_channels: vec![],
        })?;
        Ok(NarratorOverview::recompute(&title, &agents, &messages))
    }

    /// Runs the `@monitor` stall check and posts `@coordinator [stall]` if the swarm is stuck.
    pub async fn check_stall_and_notify(&self) -> Result<Option<BoardMessage>> {
        let agents = self.status().await;
        let messages = self.board.read_board(&BoardFilter {
            since: 0,
            channel: Some("*".into()),
            subscribed_channels: vec![],
        })?;
        if let Some(alert) = detect_stall(&agents, &messages) {
            let msg = self.board.post_message(Some("main"), "monitor", &alert)?;
            return Ok(Some(msg));
        }
        Ok(None)
    }

    /// Time-Travel Replay: returns the full organogram state at any historical `#seq`.
    pub async fn replay_at(&self, target_seq: u64) -> Result<SwarmSnapshot> {
        let cap = self.state.read().await.session.budget_cap_usd;
        ReplayEngine::snapshot_at(&self.board, target_seq, cap)
    }
}

pub fn validate_agent_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 24
        || name == "all"
        || name == "coordinator"
        || name.starts_with("coordinator-")
    {
        return Err(SwarmError::InvalidAgentName(name.to_string()));
    }
    let mut chars = name.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !first_ok || !rest_ok {
        return Err(SwarmError::InvalidAgentName(name.to_string()));
    }
    Ok(())
}
