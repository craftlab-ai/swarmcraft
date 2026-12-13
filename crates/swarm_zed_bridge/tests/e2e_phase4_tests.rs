use std::process::Command;
use std::sync::Arc;
use swarm_engine::{
    LlmRouter, McpRegistry, MessageBoard, ScopedToolRunner, SwarmBlueprint, SwarmOrchestrator,
};
use swarm_ui::WorkbenchMode;
use swarm_zed_bridge::{ZedSwarmAction, ZedWorkspaceBridge};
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
        .args(["config", "user.name", "SwarmCraft E2E"])
        .current_dir(path)
        .status()
        .unwrap()
        .success());
    std::fs::write(path.join("README.md"), "# SwarmCraft E2E\n").unwrap();
    assert!(Command::new("git")
        .args(["add", "."])
        .current_dir(path)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["commit", "-m", "chore: initial commit"])
        .current_dir(path)
        .status()
        .unwrap()
        .success());
}

#[tokio::test]
async fn e2e_agent_first_to_open_ide_verified_diff_request_fix_and_merge_to_main() {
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

    let mut bridge = ZedWorkspaceBridge::new("Marlon", "gemini-2.5-pro", Some(2.0));
    assert_eq!(bridge.mode(), WorkbenchMode::AgentFirst);
    assert_eq!(bridge.title_bar().toggle_button_label, "Open IDE");

    // 1. Launch Feature Squad Blueprint from Hero (spawns real isolated Git Worktrees)
    let blueprint = SwarmBlueprint::feature_squad();
    bridge
        .shell
        .launch_blueprint(&orch, &mcp_registry, &blueprint, "Implement Rust parser")
        .await
        .unwrap();

    // 2. @backend-dev writes and commits a Rust file inside its isolated worktree
    let backend_node = orch.get_agent("backend-dev").await.unwrap();
    let wt_path = backend_node.worktree_path.expect("share worktree path");
    assert_ne!(wt_path, dir.path());

    let runner = ScopedToolRunner::new(wt_path.clone());
    runner
        .write_file(
            "src/parser.rs",
            "pub fn parse(input: &str) -> Vec<&str> {\n    input.split_whitespace().collect()\n}\n",
        )
        .await
        .unwrap();

    assert!(Command::new("git")
        .args(["add", "src/parser.rs"])
        .current_dir(&wt_path)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["commit", "-m", "feat(parser): add whitespace tokenizer"])
        .current_dir(&wt_path)
        .status()
        .unwrap()
        .success());

    // 3. @verifier verifies backend-dev and posts [done]
    orch.board()
        .post_message(
            Some("backend"),
            "verifier",
            "@coordinator [done] verified backend-dev parser tests pass",
        )
        .unwrap();

    // 4. User clicks "Open Diff in IDE" -> switches to WorkbenchMode::Ide with verified banner
    let open_msg = bridge
        .dispatch(
            &orch,
            &mcp_registry,
            ZedSwarmAction::OpenAgentDiff {
                agent_name: "backend-dev".into(),
            },
        )
        .await
        .unwrap();
    assert!(open_msg.contains("backend-dev"));
    assert_eq!(bridge.mode(), WorkbenchMode::Ide);
    assert!(bridge
        .title_bar()
        .toggle_button_label
        .contains("Swarm View"));
    assert_eq!(bridge.open_editor_tabs.len(), 1);

    // Check SWARM WORKTREES sidebar & floating WorktreeDiffBanner
    let backend_entry = bridge
        .worktrees_panel
        .entries
        .iter()
        .find(|e| e.agent_name == "backend-dev")
        .expect("backend-dev in SWARM WORKTREES sidebar");
    assert_eq!(backend_entry.verified_by.as_deref(), Some("verifier"));
    assert!(backend_entry.diff.insertions >= 3);

    let banner = bridge
        .worktrees_panel
        .active_banner
        .as_ref()
        .expect("floating diff banner active");
    assert!(banner.banner_text.contains("Worktree: @backend-dev"));
    assert!(banner.banner_text.contains("Verified by @verifier"));
    assert!(banner.can_merge_to_main);

    // 5. Open terminal scoped to @backend-dev worktree
    bridge
        .dispatch(
            &orch,
            &mcp_registry,
            ZedSwarmAction::OpenAgentTerminal {
                agent_name: "backend-dev".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        bridge.agent_terminals.get("backend-dev"),
        Some(&wt_path)
    );

    // 6. Test "Request Fix" posts structured feedback mentioning @backend-dev
    let fix_res = bridge
        .dispatch(
            &orch,
            &mcp_registry,
            ZedSwarmAction::RequestAgentFix {
                agent_name: "backend-dev".into(),
                feedback: "Add doc comment to parse()".into(),
            },
        )
        .await
        .unwrap();
    assert!(fix_res.contains("@backend-dev"));

    // 7. Test "Merge to Main" lands src/parser.rs into the root main branch
    assert!(!dir.path().join("src/parser.rs").exists());
    bridge
        .dispatch(
            &orch,
            &mcp_registry,
            ZedSwarmAction::MergeAgentWorktree {
                agent_name: "backend-dev".into(),
            },
        )
        .await
        .unwrap();
    assert!(dir.path().join("src/parser.rs").exists());

    // 8. Toggle back to AgentFirst (Ctrl+Shift+I) preserving editor tabs & terminals
    bridge
        .dispatch(&orch, &mcp_registry, ZedSwarmAction::ToggleWorkbenchMode)
        .await
        .unwrap();
    assert_eq!(bridge.mode(), WorkbenchMode::AgentFirst);
    assert_eq!(bridge.title_bar().toggle_button_label, "Open IDE");
    assert_eq!(bridge.open_editor_tabs.len(), 1);
    assert!(bridge.agent_terminals.contains_key("backend-dev"));
}
