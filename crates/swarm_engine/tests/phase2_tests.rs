use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use swarm_engine::{
    tool_definitions_for, AddAgentRequest, AgentKind, AudioClip, LlmRouter, McpCallResult,
    McpClient, McpRegistry, McpToolInfo, MessageBoard, Result, ScopedToolRunner, SwarmError,
    SwarmOrchestrator, SwarmToolDispatcher, ToolCall, TranscriptionResult, VoiceCoordinatorBridge,
    VoiceTranscriber, WorkspaceMode,
};
use tempfile::tempdir;

struct MockMcpServer {
    server: String,
    tool: String,
}

#[async_trait]
impl McpClient for MockMcpServer {
    async fn initialize(&self) -> Result<Value> {
        Ok(json!({ "serverInfo": { "name": self.server } }))
    }

    async fn list_tools(&self) -> Result<Vec<McpToolInfo>> {
        Ok(vec![McpToolInfo {
            server: self.server.clone(),
            name: self.tool.clone(),
            description: format!("Mock tool on {}", self.server),
            input_schema: json!({ "type": "object" }),
        }])
    }

    async fn call_tool(&self, tool_name: &str, arguments: Value) -> Result<McpCallResult> {
        Ok(McpCallResult {
            server: self.server.clone(),
            tool: tool_name.into(),
            is_error: false,
            content: json!({ "echo": arguments }),
        })
    }
}

struct MockTranscriber {
    transcript: String,
}

#[async_trait]
impl VoiceTranscriber for MockTranscriber {
    async fn transcribe(&self, clip: &AudioClip) -> Result<TranscriptionResult> {
        Ok(TranscriptionResult {
            text: self.transcript.clone(),
            language: Some("pt-BR".into()),
            duration_ms: clip.duration_ms(),
            backend: "mock-whisper".into(),
        })
    }
}

#[tokio::test]
async fn scoped_tools_and_role_isolation() {
    let dir = tempdir().unwrap();
    let runner = ScopedToolRunner::new(dir.path().to_path_buf());

    // Write, edit, read with line range, list, search
    runner
        .write_file("src/parser.rs", "fn parse() {\n    todo!()\n}\n")
        .await
        .unwrap();
    runner
        .edit_file("src/parser.rs", "todo!()", "println!(\"ok\")")
        .await
        .unwrap();

    let excerpt = runner
        .read_file("src/parser.rs", Some(1), Some(2))
        .await
        .unwrap();
    assert!(excerpt.contains("1: fn parse()"));
    assert!(excerpt.contains("2:     println!(\"ok\")"));

    let entries = runner.list_dir(Some("src")).await.unwrap();
    assert_eq!(entries, vec!["parser.rs"]);

    let hits = runner.search_files("println", None, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].contains("src/parser.rs:2:"));

    // Path traversal must be blocked
    let escape = runner.read_file("../outside.txt", None, None).await;
    assert!(matches!(escape, Err(SwarmError::PermissionDenied(_))));

    // Verify tool definitions per role
    let coord_tools: Vec<String> = tool_definitions_for(AgentKind::Coordinator)
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert!(coord_tools.contains(&"swarm".to_string()));
    assert!(!coord_tools.contains(&"write_file".to_string()));
    assert!(!coord_tools.contains(&"run_command".to_string()));

    let verifier_tools: Vec<String> = tool_definitions_for(AgentKind::Verifier)
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert!(verifier_tools.contains(&"run_command".to_string()));
    assert!(!verifier_tools.contains(&"write_file".to_string()));

    // Verify SwarmToolDispatcher runtime enforcement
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

    // Coordinator cannot write files
    let deny_write = SwarmToolDispatcher::execute(
        &orch,
        "coordinator",
        &ToolCall {
            id: "tc1".into(),
            name: "write_file".into(),
            arguments: json!({ "path": "hack.rs", "content": "nope" }),
        },
    )
    .await;
    assert!(!deny_write.ok);
    assert!(deny_write.output.contains("permission denied"));

    // Coordinator adds a worker via the `swarm` tool
    let add_out = SwarmToolDispatcher::execute(
        &orch,
        "coordinator",
        &ToolCall {
            id: "tc2".into(),
            name: "swarm".into(),
            arguments: json!({
                "action": "add",
                "name": "parser",
                "brief": "Implement parser.rs",
                "workspace": "inherit"
            }),
        },
    )
    .await;
    assert!(add_out.ok, "swarm add failed: {}", add_out.output);

    // Worker CAN write files inside its workspace
    let allow_write = SwarmToolDispatcher::execute(
        &orch,
        "parser",
        &ToolCall {
            id: "tc3".into(),
            name: "write_file".into(),
            arguments: json!({ "path": "src/lexer.rs", "content": "pub fn lex() {}\n" }),
        },
    )
    .await;
    assert!(allow_write.ok, "worker write failed: {}", allow_write.output);
    assert!(dir.path().join("src/lexer.rs").exists());
}

#[tokio::test]
async fn mcp_registry_enforces_per_node_allowlist() {
    let dir = tempdir().unwrap();
    let board = Arc::new(MessageBoard::in_memory().unwrap());
    let router = Arc::new(LlmRouter::new());
    let orch = SwarmOrchestrator::new(
        dir.path().to_path_buf(),
        "gemini-2.5-pro",
        None,
        board,
        router,
    )
    .unwrap();

    let db_worker = orch
        .add_agent(AddAgentRequest {
            caller: "coordinator".into(),
            name: "db-worker".into(),
            kind: AgentKind::Worker,
            brief: "Run migrations".into(),
            model: None,
            fallback_chain: vec![],
            workspace_mode: WorkspaceMode::Inherit,
            channels: vec![],
            allowed_mcps: vec!["postgres".into()],
            fork_from: None,
            count: None,
            tasks: None,
        })
        .await
        .unwrap()
        .remove(0);

    let registry = McpRegistry::new();
    registry
        .register_client(
            "postgres",
            Arc::new(MockMcpServer {
                server: "postgres".into(),
                tool: "query".into(),
            }),
        )
        .await;
    registry
        .register_client(
            "playwright",
            Arc::new(MockMcpServer {
                server: "playwright".into(),
                tool: "screenshot".into(),
            }),
        )
        .await;

    // Only postgres tools are visible to @db-worker
    let visible = registry.list_tools_for_agent(&db_worker).await.unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].server, "postgres");
    assert_eq!(visible[0].name, "query");

    // Calling allowed MCP succeeds
    let ok = registry
        .call_tool_for_agent(&db_worker, "postgres", "query", json!({ "sql": "SELECT 1" }))
        .await
        .unwrap();
    assert!(!ok.is_error);
    assert_eq!(ok.server, "postgres");

    // Calling disallowed MCP is denied
    let denied = registry
        .call_tool_for_agent(&db_worker, "playwright", "screenshot", json!({}))
        .await;
    assert!(matches!(denied, Err(SwarmError::PermissionDenied(_))));
}

#[tokio::test]
async fn voice_wav_encoding_and_coordinator_bridge() {
    // 0.5 seconds of 16kHz mono PCM
    let clip = AudioClip::new(16_000, vec![0i16; 8_000]);
    assert_eq!(clip.duration_ms(), 500);

    let wav = clip.to_wav_bytes();
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(wav.len(), 44 + 8_000 * 2);

    let board = MessageBoard::in_memory().unwrap();
    let bridge = VoiceCoordinatorBridge::new(Arc::new(MockTranscriber {
        transcript: "Crie um squad com parser e verifier para refatorar o lexer".into(),
    }));

    let (tr, msg) = bridge
        .send_voice_to_coordinator(&board, &clip)
        .await
        .unwrap();
    assert_eq!(tr.backend, "mock-whisper");
    assert_eq!(msg.author, "user");
    assert_eq!(msg.channel, "main");
    assert!(msg.mentions.contains(&"coordinator".to_string()));
    assert!(msg.text.contains("[voice]"));
}
