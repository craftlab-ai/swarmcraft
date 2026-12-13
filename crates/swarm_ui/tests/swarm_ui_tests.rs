use std::process::Command;
use std::sync::Arc;
use swarm_engine::{
    AddAgentRequest, AgentKind, LlmRouter, McpRegistry, MessageBoard, SwarmBlueprint,
    SwarmOrchestrator, WorkspaceMode,
};
use swarm_ui::{AgentFirstView, EdgeKind, SwarmShellState, WorkbenchMode};
use tempfile::tempdir;

fn init_temp_git_repo(path: &std::path::Path) {
    assert!(Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(path)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["config", "user.email", "test@swarmcraft.dev"])
        .current_dir(path)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["config", "user.name", "SwarmCraft Test"])
        .current_dir(path)
        .status()
        .unwrap()
        .success());
    std::fs::write(path.join("README.md"), "# test\n").unwrap();
    assert!(Command::new("git")
        .args(["add", "."])
        .current_dir(path)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(path)
        .status()
        .unwrap()
        .success());
}

#[tokio::test]
async fn hero_blueprint_organogram_inspector_replay_and_mode_toggle() {
    let dir = tempdir().unwrap();
    init_temp_git_repo(dir.path());

    let board = Arc::new(MessageBoard::in_memory().unwrap());
    let router = Arc::new(LlmRouter::new());
    let orch = SwarmOrchestrator::new(
        dir.path().to_path_buf(),
        "gemini-2.5-pro",
        Some(2.0),
        board,
        router,
    )
    .unwrap();
    let mcp_registry = McpRegistry::new();

    let mut shell = SwarmShellState::new("Marlon", "gemini-2.5-pro", Some(2.0));
    assert_eq!(shell.mode, WorkbenchMode::AgentFirst);
    assert_eq!(shell.agent_view, AgentFirstView::Hero);
    assert_eq!(shell.hero.available_blueprints.len(), 3);

    // 1. Launch Feature Squad blueprint (1-click from Hero) with real Git Worktrees
    let blueprint = SwarmBlueprint::built_in_presets().remove(0);
    shell
        .launch_blueprint(&orch, &mcp_registry, &blueprint, "Build SwarmCraft parser")
        .await
        .unwrap();
    assert_eq!(shell.agent_view, AgentFirstView::CommandCenter);

    let seq_after_blueprint = orch.board().head_seq().unwrap();

    // 2. Worker spawns a child Helper + sends an @mention to verifier-1
    orch.add_agent(AddAgentRequest {
        caller: "backend-dev".into(),
        name: "lexer-helper".into(),
        kind: AgentKind::Helper,
        brief: "Tokenize UTF-8 identifiers".into(),
        model: None,
        fallback_chain: vec![],
        workspace_mode: WorkspaceMode::Inherit,
        channels: vec!["backend".into()],
        allowed_mcps: vec![],
        fork_from: None,
        count: None,
        tasks: None,
    })
    .await
    .unwrap();

    orch.board()
        .post_message(
            Some("backend"),
            "backend-dev",
            "@verifier [done] lexer ready",
        )
        .unwrap();

    shell.refresh(&orch, &mcp_registry).await.unwrap();
    let scene = shell.last_scene.as_ref().expect("scene built");

    // Verify hierarchy levels & channel boxes
    let coord = scene.cards.iter().find(|c| c.name == "coordinator").unwrap();
    let backend = scene.cards.iter().find(|c| c.name == "backend-dev").unwrap();
    let helper = scene.cards.iter().find(|c| c.name == "lexer-helper").unwrap();
    assert!(coord.bounds.y < backend.bounds.y);
    assert!(backend.bounds.y < helper.bounds.y);
    assert!(scene.channel_boxes.iter().any(|b| b.channel == "backend"));
    assert!(backend.worktree_pill.is_some());

    // Verify both Hierarchy and animated @mention edges exist
    assert!(scene.edges.iter().any(|e| e.kind == EdgeKind::Hierarchy));
    assert!(scene
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Mention && e.from == "backend-dev" && e.to == "verifier"));

    // Verify SVG export
    let svg = shell.organogram.scene_to_svg(scene);
    assert!(svg.starts_with("<svg"));
    assert!(svg.contains("@coordinator"));
    assert!(svg.contains("@backend-dev"));
    assert!(svg.contains("@lexer-helper"));

    // 3. Hit-test click on @backend-dev opens Agent Inspector & toggles MCP
    let click_pt = backend.bounds.center();
    let hit = shell.organogram.click_at(click_pt);
    assert_eq!(hit.as_deref(), Some("backend-dev"));
    shell
        .select_agent(&orch, &mcp_registry, hit)
        .await
        .unwrap();
    assert!(shell.inspector.is_open);

    shell
        .toggle_agent_mcp(&orch, &mcp_registry, "backend-dev", "postgres")
        .await
        .unwrap();
    let inspected = shell.inspector.current.as_ref().unwrap();
    assert!(inspected.agent.allowed_mcps.contains(&"postgres".to_string()));

    // 4. Time-Travel Replay scrubber rewinds before lexer-helper existed
    shell
        .scrub_replay(&orch, &mcp_registry, seq_after_blueprint)
        .await
        .unwrap();
    assert!(shell.title_bar.is_replaying);
    let replayed = shell.last_scene.as_ref().unwrap();
    assert!(!replayed.is_live);

    shell.organogram.scrubber.return_to_live();
    shell.refresh(&orch, &mcp_registry).await.unwrap();
    assert!(!shell.title_bar.is_replaying);

    // 5. Instant toggle Open IDE <-> Swarm View preserves state
    shell.open_agent_diff_in_ide("backend-dev");
    assert_eq!(shell.mode, WorkbenchMode::Ide);
    assert_eq!(shell.ide_focused_agent.as_deref(), Some("backend-dev"));
    assert!(shell.title_bar.toggle_button_label.contains("Swarm View"));

    shell.toggle_workbench_mode();
    assert_eq!(shell.mode, WorkbenchMode::AgentFirst);
    assert_eq!(shell.title_bar.toggle_button_label, "Open IDE");
    assert_eq!(
        shell.organogram.selected_agent.as_deref(),
        Some("backend-dev")
    );
}
