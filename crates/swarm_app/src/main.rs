//! SwarmCraft Standalone Executable (`swarmcraft.exe`)
//!
//! Launches the pure-Rust `swarm_engine` + `swarm_ui` + `swarm_zed_bridge` stack
//! with an embedded dark Agent-First + Interactive Organogram + Open IDE web UI.

mod provider;

use axum::{
    extract::State,
    http::StatusCode,
    response::{Html, IntoResponse, Json},
    routing::{get, post},
    Router,
};
use provider::{ByokConfigRequest, DynamicProviderRouter};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use swarm_engine::{
    AddAgentRequest, AgentKind, BoardFilter, LlmRouter, McpRegistry, MessageBoard,
    SwarmBlueprint, SwarmOrchestrator, WorkspaceMode,
};
use swarm_zed_bridge::{ZedSwarmAction, ZedWorkspaceBridge};
use tokio::sync::Mutex;

const INDEX_HTML: &str = include_str!("../ui/index.html");

struct AppInner {
    repo_path: PathBuf,
    orchestrator: SwarmOrchestrator,
    bridge: ZedWorkspaceBridge,
    mcp_registry: McpRegistry,
    demo_step: usize,
    user_name: String,
    default_model: String,
    budget_cap_usd: Option<f64>,
}

#[derive(Clone)]
struct AppState {
    inner: Arc<Mutex<AppInner>>,
    router: Arc<DynamicProviderRouter>,
}

impl AppInner {
    fn new(
        repo_path: PathBuf,
        user_name: String,
        default_model: String,
        budget_cap_usd: Option<f64>,
        dyn_router: Arc<DynamicProviderRouter>,
    ) -> Result<Self, String> {
        let board = Arc::new(MessageBoard::in_memory().map_err(|e| e.to_string())?);
        let mut llm_router = LlmRouter::new();
        for model in [
            "gemini-2.5-pro",
            "gemini-2.5-flash",
            "claude-sonnet-4",
            "gpt-4o",
            "ollama/qwen2.5-coder",
        ] {
            llm_router.register_model(model, dyn_router.clone());
        }

        let orchestrator = SwarmOrchestrator::new(
            repo_path.clone(),
            default_model.clone(),
            budget_cap_usd,
            board,
            Arc::new(llm_router),
        )
        .map_err(|e| e.to_string())?;

        let bridge = ZedWorkspaceBridge::new(&user_name, &default_model, budget_cap_usd);
        let mcp_registry = McpRegistry::new();

        Ok(Self {
            repo_path,
            orchestrator,
            bridge,
            mcp_registry,
            demo_step: 0,
            user_name,
            default_model,
            budget_cap_usd,
        })
    }

    async fn sync(&mut self) -> Result<(), String> {
        self.bridge
            .sync_all(&self.orchestrator, &self.mcp_registry)
            .await
            .map_err(|e| e.to_string())
    }
}

#[derive(Serialize)]
struct StatePayload {
    repo_path: String,
    title_bar: swarm_ui::TitleBarSummary,
    mode: swarm_ui::WorkbenchMode,
    agent_view: swarm_ui::AgentFirstView,
    hero: swarm_ui::HeroScreenState,
    scene: Option<swarm_ui::OrganogramScene>,
    scrubber: swarm_ui::TimeTravelScrubber,
    board: BoardPayload,
    inspector: Option<swarm_ui::InspectorSnapshot>,
    worktrees_panel: swarm_zed_bridge::SwarmWorktreesSection,
    open_editor_tabs: Vec<String>,
    agent_terminals: Vec<(String, String)>,
    demo_step: usize,
    byok_status: provider::ByokStatus,
    diff_preview: Option<String>,
}

#[derive(Serialize)]
struct BoardPayload {
    messages: Vec<swarm_engine::BoardMessage>,
    overview: Option<swarm_engine::NarratorOverview>,
    channels: Vec<String>,
}

async fn build_state_payload(app: &mut AppInner, router: &DynamicProviderRouter) -> Result<StatePayload, String> {
    app.sync().await?;
    let messages = app
        .orchestrator
        .board()
        .read_board(&BoardFilter {
            since: 0,
            channel: Some("*".into()),
            subscribed_channels: vec![],
        })
        .map_err(|e| e.to_string())?;
    let channels = app
        .orchestrator
        .board()
        .list_channels()
        .map(|chs| chs.into_iter().map(|c| c.name).collect())
        .unwrap_or_else(|_| vec!["main".into()]);
    let overview = app.orchestrator.narrator_overview().await.ok();

    let diff_preview = if let Some(agent_name) = app.bridge.shell.ide_focused_agent.as_deref()
        .or(app.bridge.shell.organogram.selected_agent.as_deref())
    {
        compute_git_diff_text(&app.orchestrator, agent_name).await
    } else {
        None
    };

    Ok(StatePayload {
        repo_path: app.repo_path.display().to_string(),
        title_bar: app.bridge.shell.title_bar.clone(),
        mode: app.bridge.shell.mode,
        agent_view: app.bridge.shell.agent_view,
        hero: app.bridge.shell.hero.clone(),
        scene: app.bridge.shell.last_scene.clone(),
        scrubber: app.bridge.shell.organogram.scrubber.clone(),
        board: BoardPayload {
            messages,
            overview,
            channels,
        },
        inspector: app.bridge.shell.inspector.current.clone(),
        worktrees_panel: app.bridge.worktrees_panel.clone(),
        open_editor_tabs: app
            .bridge
            .open_editor_tabs
            .iter()
            .map(|p| p.display().to_string())
            .collect(),
        agent_terminals: app
            .bridge
            .agent_terminals
            .iter()
            .map(|(k, v)| (k.clone(), v.display().to_string()))
            .collect(),
        demo_step: app.demo_step,
        byok_status: router.status().await,
        diff_preview,
    })
}

async fn compute_git_diff_text(orch: &SwarmOrchestrator, agent_name: &str) -> Option<String> {
    let agent = orch.get_agent(agent_name).await?;
    let wt = agent.worktree_path?;
    let root = orch.root_repo_path().await;
    let base_sha = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "HEAD".into());

    let out = Command::new("git")
        .args(["diff", &base_sha])
        .current_dir(&wt)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

async fn index_handler() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn get_state_handler(State(state): State<AppState>) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct LaunchRequest {
    blueprint_id: Option<String>,
    goal: String,
    model: Option<String>,
    budget_cap_usd: Option<f64>,
}

async fn launch_handler(
    State(state): State<AppState>,
    Json(req): Json<LaunchRequest>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    if let Some(m) = req.model.filter(|s| !s.trim().is_empty()) {
        inner.default_model = m.clone();
        inner.bridge.shell.hero.selected_model = m;
    }
    if req.budget_cap_usd.is_some() {
        inner.budget_cap_usd = req.budget_cap_usd;
        inner.bridge.shell.hero.budget_cap_usd = req.budget_cap_usd;
    }

    let bp_id = req.blueprint_id.unwrap_or_else(|| "feature_squad".into());
    let blueprint = SwarmBlueprint::built_in_presets()
        .into_iter()
        .find(|b| b.id == bp_id)
        .unwrap_or_else(SwarmBlueprint::feature_squad);

    let goal = if req.goal.trim().is_empty() {
        format!("Execute {} on {}", blueprint.name, inner.repo_path.display())
    } else {
        req.goal.trim().to_string()
    };

    let launch_res = {
        let AppInner {
            orchestrator,
            bridge,
            mcp_registry,
            ..
        } = &mut *inner;
        bridge
            .shell
            .launch_blueprint(orchestrator, mcp_registry, &blueprint, &goal)
            .await
    };
    if let Err(e) = launch_res {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
    }

    // Run initial coordinator turn (real BYOK LLM if configured, or smart local simulation)
    let _ = inner
        .orchestrator
        .run_agent_turn(
            "coordinator",
            &format!(
                "New Swarm Goal: {}. Blueprint '{}' is active. Coordinate the team briefly and mention the first worker.",
                goal, blueprint.name
            ),
            Some("Initializing Swarm Blueprint"),
        )
        .await;

    inner.demo_step = 0;

    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct PromptRequest {
    target: Option<String>,
    text: String,
    channel: Option<String>,
}

async fn prompt_handler(
    State(state): State<AppState>,
    Json(req): Json<PromptRequest>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    let target = req.target.unwrap_or_else(|| "coordinator".into());
    let formatted = if req.text.trim_start().starts_with('@') {
        req.text.trim().to_string()
    } else {
        format!("@{} {}", target, req.text.trim())
    };

    if let Err(e) = inner
        .orchestrator
        .board()
        .post_message(req.channel.as_deref(), "user", &formatted)
    {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
    }

    // Trigger target agent turn so the user gets an immediate live response on the board
    if inner.orchestrator.get_agent(&target).await.is_some() {
        if let Ok(resp) = inner
            .orchestrator
            .run_agent_turn(&target, &formatted, Some("Processing user prompt"))
            .await
        {
            if !resp.content.trim().is_empty() {
                let _ = inner
                    .orchestrator
                    .board()
                    .post_message(req.channel.as_deref(), &target, &resp.content);
            }
        }
    }

    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct SelectAgentRequest {
    name: Option<String>,
}

async fn select_agent_handler(
    State(state): State<AppState>,
    Json(req): Json<SelectAgentRequest>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    inner.bridge.shell.organogram.selected_agent = req.name;
    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct SwitchModelRequest {
    name: String,
    model: String,
    reason: Option<String>,
}

async fn switch_model_handler(
    State(state): State<AppState>,
    Json(req): Json<SwitchModelRequest>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    if let Err(e) = inner
        .orchestrator
        .switch_model(
            "coordinator",
            &req.name,
            &req.model,
            req.reason.unwrap_or_else(|| "User hot-swap via Inspector".into()),
            false,
        )
        .await
    {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
    }

    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct ToggleMcpRequest {
    name: String,
    mcp: String,
}

async fn toggle_mcp_handler(
    State(state): State<AppState>,
    Json(req): Json<ToggleMcpRequest>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    let Some(agent) = inner.orchestrator.get_agent(&req.name).await else {
        return (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "Agent not found" }))).into_response();
    };
    let mut mcps = agent.allowed_mcps;
    if let Some(pos) = mcps.iter().position(|m| m == &req.mcp) {
        mcps.remove(pos);
    } else {
        mcps.push(req.mcp);
    }
    if let Err(e) = inner.orchestrator.set_agent_mcps(&req.name, mcps).await {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
    }

    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct KillAgentRequest {
    name: String,
}

async fn kill_agent_handler(
    State(state): State<AppState>,
    Json(req): Json<KillAgentRequest>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    if let Err(e) = inner
        .orchestrator
        .kill_agent("coordinator", &req.name, true)
        .await
    {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
    }

    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct AddAgentApiRequest {
    name: String,
    kind: String,
    parent: Option<String>,
    channel: Option<String>,
    workspace: Option<String>,
    brief: String,
}

async fn add_agent_handler(
    State(state): State<AppState>,
    Json(req): Json<AddAgentApiRequest>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    let kind = match req.kind.as_str() {
        "verifier" => AgentKind::Verifier,
        "helper" => AgentKind::Helper,
        "narrator" => AgentKind::Narrator,
        "monitor" => AgentKind::Monitor,
        _ => AgentKind::Worker,
    };
    let workspace_mode = match req.workspace.as_deref() {
        Some("share") => WorkspaceMode::Share,
        Some("branch") => WorkspaceMode::Branch,
        _ => WorkspaceMode::Inherit,
    };
    let channels = req
        .channel
        .filter(|c| !c.trim().is_empty())
        .map(|c| vec![c])
        .unwrap_or_default();

    let add_req = AddAgentRequest {
        caller: req.parent.unwrap_or_else(|| "coordinator".into()),
        name: req.name,
        kind,
        brief: req.brief,
        model: None,
        fallback_chain: vec!["gemini-2.5-flash".into(), "ollama/qwen2.5-coder".into()],
        workspace_mode,
        channels,
        allowed_mcps: vec!["fs".into(), "git".into()],
        fork_from: None,
        count: None,
        tasks: None,
    };

    if let Err(e) = inner.orchestrator.add_agent(add_req).await {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
    }

    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct ReplayRequest {
    seq: Option<u64>,
}

async fn replay_handler(
    State(state): State<AppState>,
    Json(req): Json<ReplayRequest>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    match req.seq {
        Some(s) => inner.bridge.shell.organogram.scrubber.scrub_to(s),
        None => inner.bridge.shell.organogram.scrubber.return_to_live(),
    }
    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

async fn ide_action_handler(
    State(state): State<AppState>,
    Json(action): Json<ZedSwarmAction>,
) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    let res = {
        let AppInner {
            orchestrator,
            bridge,
            mcp_registry,
            ..
        } = &mut *inner;
        bridge.dispatch(orchestrator, mcp_registry, action).await
    };
    if let Err(e) = res {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
    }
    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

/// Executes one realistic multi-agent Swarm step (real Git Worktree edits, commits,
/// `@mention` handoffs, FinOps tokens, and Verifier `[done]` approval) for instant live demos.
async fn demo_step_handler(State(state): State<AppState>) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    let agents = inner.orchestrator.status().await;
    let share_workers: Vec<_> = agents
        .iter()
        .filter(|a| a.kind == AgentKind::Worker && a.workspace_mode != WorkspaceMode::Inherit)
        .cloned()
        .collect();
    let verifier = agents.iter().find(|a| a.kind == AgentKind::Verifier).cloned();

    inner.demo_step += 1;
    let step = inner.demo_step;

    match step {
        1 => {
            if let Some(w) = share_workers.first() {
                if let Some(wt) = &w.worktree_path {
                    let target_file = wt.join("src").join("parser.rs");
                    let _ = std::fs::create_dir_all(wt.join("src"));
                    let _ = std::fs::write(
                        &target_file,
                        "// Updated by SwarmCraft worker in isolated Git Worktree\npub fn parse_token(input: &str) -> Result<Vec<&str>, &'static str> {\n    if input.trim().is_empty() {\n        return Err(\"empty input\");\n    }\n    Ok(input.split_whitespace().collect())\n}\n",
                    );
                    git_commit_all(wt, &format!("feat({}): implement parser token handler", w.name));
                }
                let _ = inner
                    .orchestrator
                    .run_agent_turn(
                        &w.name,
                        "Implement core module changes in your isolated worktree and hand off to verifier.",
                        Some("Writing src/parser.rs in worktree"),
                    )
                    .await;
                let v_name = verifier.as_ref().map(|v| v.name.as_str()).unwrap_or("coordinator");
                let ch = w.channels.first().map(|s| s.as_str());
                let _ = inner.orchestrator.board().post_message(
                    ch,
                    &w.name,
                    &format!("@{} [done] Implemented parser.rs in isolated worktree & committed. Ready for review.", v_name),
                );
            }
        }
        2 => {
            if let Some(w) = share_workers.get(1).or(share_workers.first()) {
                if let Some(wt) = &w.worktree_path {
                    let target_file = wt.join("src").join("ui_state.rs");
                    let _ = std::fs::create_dir_all(wt.join("src"));
                    let _ = std::fs::write(
                        &target_file,
                        "// Updated by SwarmCraft worker in isolated Git Worktree\npub struct OrganogramTheme {\n    pub background: &'static str,\n    pub accent: &'static str,\n}\n\npub const DARK_THEME: OrganogramTheme = OrganogramTheme {\n    background: \"#0A0A0C\",\n    accent: \"#3B82F6\",\n};\n",
                    );
                    git_commit_all(wt, &format!("feat({}): add dark organogram theme tokens", w.name));
                }
                let _ = inner
                    .orchestrator
                    .run_agent_turn(
                        &w.name,
                        "Add UI state updates in your isolated worktree and notify verifier.",
                        Some("Writing src/ui_state.rs in worktree"),
                    )
                    .await;
                let v_name = verifier.as_ref().map(|v| v.name.as_str()).unwrap_or("coordinator");
                let ch = w.channels.first().map(|s| s.as_str());
                let _ = inner.orchestrator.board().post_message(
                    ch,
                    &w.name,
                    &format!("@{} [done] Committed ui_state.rs in worktree. Please verify diff & tests.", v_name),
                );
            }
        }
        _ => {
            if let Some(v) = &verifier {
                let _ = inner
                    .orchestrator
                    .run_agent_turn(
                        &v.name,
                        "Verify all worker diffs and report approval to @coordinator.",
                        Some("Auditing worker diffs & tests"),
                    )
                    .await;
                let w_names: Vec<_> = share_workers.iter().map(|w| format!("@{}", w.name)).collect();
                let _ = inner.orchestrator.board().post_message(
                    Some("main"),
                    &v.name,
                    &format!(
                        "@coordinator [done] Verified {} worktrees: zero conflicts, tests green. Ready for Merge to Main in Open IDE.",
                        w_names.join(" & ")
                    ),
                );
            } else {
                let _ = inner.orchestrator.board().post_message(
                    Some("main"),
                    "coordinator",
                    "[done] Swarm cycle completed. Open IDE to inspect worktree diffs.",
                );
            }
        }
    }

    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

async fn byok_handler(
    State(state): State<AppState>,
    Json(req): Json<ByokConfigRequest>,
) -> impl IntoResponse {
    state.router.configure(req).await;
    let mut inner = state.inner.lock().await;
    match build_state_payload(&mut inner, &state.router).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

async fn reset_handler(State(state): State<AppState>) -> impl IntoResponse {
    let mut inner = state.inner.lock().await;
    let repo_path = inner.repo_path.clone();
    let user_name = inner.user_name.clone();
    let default_model = inner.default_model.clone();
    let budget_cap_usd = inner.budget_cap_usd;

    match AppInner::new(
        repo_path,
        user_name,
        default_model,
        budget_cap_usd,
        state.router.clone(),
    ) {
        Ok(fresh) => {
            *inner = fresh;
            match build_state_payload(&mut inner, &state.router).await {
                Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
                Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
            }
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e }))).into_response(),
    }
}

fn git_commit_all(dir: &Path, msg: &str) {
    let _ = Command::new("git").args(["add", "."]).current_dir(dir).output();
    let _ = Command::new("git")
        .args(["commit", "-m", msg])
        .current_dir(dir)
        .output();
}

fn ensure_sandbox_repo() -> PathBuf {
    let dir = std::env::temp_dir().join("swarmcraft-sandbox");
    if !dir.join(".git").exists() {
        let _ = std::fs::create_dir_all(dir.join("src"));
        let _ = std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"sandbox_demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        );
        let _ = std::fs::write(
            dir.join("src").join("main.rs"),
            "fn main() {\n    println!(\"Hello from SwarmCraft Sandbox!\");\n}\n",
        );
        let _ = std::fs::write(
            dir.join("src").join("parser.rs"),
            "pub fn parse_token(input: &str) -> Vec<&str> {\n    input.split_whitespace().collect()\n}\n",
        );
        let _ = Command::new("git").args(["init", "-b", "main"]).current_dir(&dir).output();
        let _ = Command::new("git")
            .args(["config", "user.name", "SwarmCraft"])
            .current_dir(&dir)
            .output();
        let _ = Command::new("git")
            .args(["config", "user.email", "swarm@craftlab.ai"])
            .current_dir(&dir)
            .output();
        git_commit_all(&dir, "chore: init swarmcraft sandbox repo");
    }
    dir
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter("info,swarm_app=info")
        .init();

    let args: Vec<String> = std::env::args().collect();
    let mut port: u16 = 7878;
    let mut repo_path: Option<PathBuf> = None;
    let mut auto_open = true;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--port" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse::<u16>() {
                    port = p;
                }
                i += 2;
            }
            "--repo" if i + 1 < args.len() => {
                repo_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--no-open" => {
                auto_open = false;
                i += 1;
            }
            _ => i += 1,
        }
    }

    let repo = repo_path.unwrap_or_else(ensure_sandbox_repo);
    let dyn_router = Arc::new(DynamicProviderRouter::from_env());
    let inner = AppInner::new(
        repo.clone(),
        "Marlon".into(),
        "gemini-2.5-pro".into(),
        Some(2.0),
        dyn_router.clone(),
    )
    .expect("Failed to initialize SwarmCraft engine");

    let state = AppState {
        inner: Arc::new(Mutex::new(inner)),
        router: dyn_router,
    };

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/api/state", get(get_state_handler))
        .route("/api/launch", post(launch_handler))
        .route("/api/prompt", post(prompt_handler))
        .route("/api/agent/select", post(select_agent_handler))
        .route("/api/agent/switch-model", post(switch_model_handler))
        .route("/api/agent/toggle-mcp", post(toggle_mcp_handler))
        .route("/api/agent/kill", post(kill_agent_handler))
        .route("/api/agent/add", post(add_agent_handler))
        .route("/api/replay", post(replay_handler))
        .route("/api/ide/action", post(ide_action_handler))
        .route("/api/demo/step", post(demo_step_handler))
        .route("/api/settings/byok", post(byok_handler))
        .route("/api/reset", post(reset_handler))
        .with_state(state);

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let url = format!("http://{}", addr);
    println!("SwarmCraft IDE running at {}", url);
    println!("Workspace repo: {}", repo.display());

    if auto_open {
        #[cfg(target_os = "windows")]
        {
            let _ = Command::new("cmd").args(["/C", "start", "", &url]).spawn();
        }
    }

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("Failed to bind port");
    axum::serve(listener, app).await.expect("Server error");
}
