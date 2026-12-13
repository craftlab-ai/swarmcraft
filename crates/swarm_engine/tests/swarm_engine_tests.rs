use async_trait::async_trait;
use std::process::Command;
use std::sync::Arc;
use swarm_engine::{
    AddAgentRequest, AgentKind, AgentState, BoardFilter, LlmProvider, LlmRequest, LlmResponse,
    LlmRouter, MessageBoard, SwarmBlueprint, SwarmError, SwarmOrchestrator, TokenUsage,
    WorkspaceMode,
};
use tempfile::TempDir;

struct MockProvider {
    fail_with_429: bool,
    reply_prefix: String,
}

#[async_trait]
impl LlmProvider for MockProvider {
    async fn complete(&self, req: &LlmRequest) -> swarm_engine::Result<LlmResponse> {
        if self.fail_with_429 {
            return Err(SwarmError::QuotaExhausted {
                model: req.model.clone(),
                detail: "429 Too Many Requests".into(),
            });
        }
        Ok(LlmResponse {
            model: req.model.clone(),
            content: format!("[{}] handled: {}", self.reply_prefix, req.messages.len()),
            tool_calls: vec![],
            usage: TokenUsage {
                input_tokens: 1_000,
                output_tokens: 500,
            },
        })
    }
}

fn init_temp_git_repo() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.email", "test@swarmcraft.dev"]);
    run(&["config", "user.name", "SwarmCraft Test"]);
    std::fs::write(dir.path().join("README.md"), "# Test Repo\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "initial commit"]);
    dir
}

#[tokio::test]
async fn board_mentions_channels_and_zero_polling_wait() {
    let board = Arc::new(MessageBoard::in_memory().unwrap());
    board
        .create_channel("parser", "lexer and AST", "coordinator")
        .unwrap();
    board.set_subscription("parser", "parser", true).unwrap();
    board
        .set_subscription("parser", "verifier-1", true)
        .unwrap();

    // @#main must be refused per Swarm protocol
    let err = board
        .post_message(Some("main"), "coordinator", "@#main hello")
        .unwrap_err();
    assert!(matches!(err, SwarmError::MainChannelMentionRefused));

    // Spawn a zero-polling waiter for @verifier-1
    let board_clone = Arc::clone(&board);
    let waiter = tokio::spawn(async move {
        board_clone
            .swarm_wait("verifier-1", &["parser".into()], 0, true)
            .await
            .unwrap()
    });

    tokio::task::yield_now().await;
    board
        .post_message(
            Some("parser"),
            "parser",
            "@verifier-1 [done] Fixed 3 AST edge cases",
        )
        .unwrap();

    let woken = waiter.await.unwrap();
    assert_eq!(woken.seq, 1);
    assert!(woken.is_done);
    assert_eq!(woken.mentions, vec!["verifier-1".to_string()]);
}

#[tokio::test]
async fn git_worktrees_isolation_diff_and_merge() {
    let repo = init_temp_git_repo();
    let board = Arc::new(MessageBoard::in_memory().unwrap());
    let router = Arc::new(LlmRouter::new());
    let orch = SwarmOrchestrator::new(
        repo.path().to_path_buf(),
        "gemini-2.5-pro",
        Some(2.0),
        board,
        router,
    )
    .unwrap();

    let created = orch
        .add_agent(AddAgentRequest {
            caller: "coordinator".into(),
            name: "parser".into(),
            kind: AgentKind::Worker,
            brief: "Implement AST parser".into(),
            model: None,
            fallback_chain: vec![],
            workspace_mode: WorkspaceMode::Share,
            channels: vec![],
            allowed_mcps: vec!["fs".into()],
            fork_from: None,
            count: None,
            tasks: None,
        })
        .await
        .unwrap();

    let wt_path = created[0].worktree_path.clone().unwrap();
    assert_ne!(wt_path, repo.path());
    assert!(wt_path.join("README.md").exists());

    // Edit file inside worker's isolated worktree — root repo stays untouched!
    std::fs::write(wt_path.join("parser.rs"), "pub fn parse() -> i32 { 42 }\n").unwrap();
    assert!(!repo.path().join("parser.rs").exists());

    let diff = orch.agent_diff("parser").await.unwrap();
    assert_eq!(diff.files_changed, 1);
    assert!(diff.changed_files.contains(&"parser.rs".to_string()));

    // Commit in worktree and merge back into root
    let commit = Command::new("git")
        .current_dir(&wt_path)
        .args(["add", "."])
        .status()
        .unwrap();
    assert!(commit.success());
    let commit = Command::new("git")
        .current_dir(&wt_path)
        .args(["commit", "-m", "feat: add parser"])
        .status()
        .unwrap();
    assert!(commit.success());

    orch.merge_agent_worktree("parser").await.unwrap();
    assert!(repo.path().join("parser.rs").exists());

    // Kill removes worktree and permanently blocks reusing the name
    orch.kill_agent("coordinator", "parser", true)
        .await
        .unwrap();
    let reuse_err = orch
        .add_agent(AddAgentRequest {
            caller: "coordinator".into(),
            name: "parser".into(),
            kind: AgentKind::Worker,
            brief: "duplicate".into(),
            model: None,
            fallback_chain: vec![],
            workspace_mode: WorkspaceMode::Inherit,
            channels: vec![],
            allowed_mcps: vec![],
            fork_from: None,
            count: None,
            tasks: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(reuse_err, SwarmError::AgentAlreadyExists(_)));
}

#[tokio::test]
async fn auto_fallback_finops_fork_blueprints_governance_and_replay() {
    let repo = init_temp_git_repo();
    let board = Arc::new(MessageBoard::in_memory().unwrap());

    let mut router = LlmRouter::new();
    router.register_model(
        "claude-3.7-sonnet",
        Arc::new(MockProvider {
            fail_with_429: true,
            reply_prefix: "claude".into(),
        }),
    );
    router.register_model(
        "gemini-2.5-pro",
        Arc::new(MockProvider {
            fail_with_429: false,
            reply_prefix: "gemini".into(),
        }),
    );

    let orch = SwarmOrchestrator::new(
        repo.path().to_path_buf(),
        "claude-3.7-sonnet",
        Some(2.0),
        Arc::clone(&board),
        Arc::new(router),
    )
    .unwrap();

    // 1-click Feature Squad blueprint
    let blueprint = SwarmBlueprint::feature_squad();
    let spawned = orch
        .apply_blueprint(&blueprint, "Build parser v2", vec!["gemini-2.5-pro".into()])
        .await
        .unwrap();
    assert_eq!(spawned.len(), 5); // narrator, monitor, backend-dev, frontend-dev, verifier

    let seq_after_blueprint = board.head_seq().unwrap();

    // Run turn on backend-dev: Claude hits HTTP 429 -> Auto-Fallback switches to Gemini seamlessly!
    let resp = orch
        .run_agent_turn("backend-dev", "Start AST rewrite", Some("Editing parser.rs"))
        .await
        .unwrap();
    assert_eq!(resp.model, "gemini-2.5-pro");

    // Verify FinOps recorded cost and model was switched
    let nodes = orch.status().await;
    let backend = nodes.iter().find(|n| n.name == "backend-dev").unwrap();
    assert_eq!(backend.model, "gemini-2.5-pro");
    assert!(backend.cost_usd > 0.0);
    assert_eq!(backend.state, AgentState::Waiting);

    // Fork backend-dev into a helper with warm conversation history
    orch.add_agent(AddAgentRequest {
        caller: "backend-dev".into(),
        name: "parser-helper".into(),
        kind: AgentKind::Helper,
        brief: "Write edge-case tests".into(),
        model: Some("gemini-2.5-pro".into()),
        fallback_chain: vec![],
        workspace_mode: WorkspaceMode::Inherit,
        channels: vec![],
        allowed_mcps: vec!["fs".into()],
        fork_from: Some("backend-dev".into()),
        count: None,
        tasks: None,
    })
    .await
    .unwrap();
    let helper_hist = orch.agent_history("parser-helper").await.unwrap();
    assert!(helper_hist.len() >= 3);

    // Stall monitor detects everyone waiting with no final [done]
    let stall_msg = orch.check_stall_and_notify().await.unwrap();
    assert!(stall_msg.is_some());
    assert!(stall_msg.unwrap().is_stall);

    // Narrator overview reflects progress
    board
        .post_message(Some("backend"), "backend-dev", "@verifier [done] Ready")
        .unwrap();
    let overview = orch.narrator_overview().await.unwrap();
    assert_eq!(overview.completed_tasks, 1);
    assert!(overview.progress_pct > 0);

    // Time-Travel Replay: snapshot at `seq_after_blueprint` does NOT have `parser-helper` yet!
    let past = orch.replay_at(seq_after_blueprint).await.unwrap();
    assert!(!past.agents.iter().any(|a| a.name == "parser-helper"));
    let latest = orch.replay_at(board.head_seq().unwrap()).await.unwrap();
    assert!(latest.agents.iter().any(|a| a.name == "parser-helper"));

    // Verify monitor auto-fallback notice was posted to main
    let main_msgs = board
        .read_board(&BoardFilter {
            since: 0,
            channel: Some("main".into()),
            subscribed_channels: vec![],
        })
        .unwrap();
    assert!(main_msgs
        .iter()
        .any(|m| m.author == "monitor" && m.text.contains("Auto-fallback")));
}
