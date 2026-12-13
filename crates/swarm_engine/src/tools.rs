//! Scoped workspace tool runner & Swarm protocol tool dispatcher.
//!
//! Enforces strict role isolation:
//! - `Coordinator`: read-only repo tools + the 4 Swarm protocol tools (`swarm`, `post_message`, `read_board`, `swarm_wait`). Never writes files or runs shell commands.
//! - `Verifier`: read-only repo tools + `run_command` (for tests/checks) + board tools. Never modifies source files.
//! - `Worker` / `Helper`: full workspace tools strictly confined to their `worktree_path` + board/helper tools.
//! - `Narrator` / `Monitor`: read-only visibility.

use crate::board::BoardFilter;
use crate::error::{Result, SwarmError};
use crate::llm::{ToolCall, ToolDefinition};
use crate::models::{AgentKind, WorkspaceMode};
use crate::orchestrator::{AddAgentRequest, SwarmOrchestrator};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

/// Result of executing a single tool call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolOutput {
    pub tool_call_id: String,
    pub tool_name: String,
    pub ok: bool,
    pub output: String,
}

/// Executes filesystem, search, and command tools strictly confined to `root_dir`.
#[derive(Debug, Clone)]
pub struct ScopedToolRunner {
    root_dir: PathBuf,
}

impl ScopedToolRunner {
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Resolves a relative path inside `root_dir`, rejecting path traversal (`..`)
    /// or absolute paths pointing outside the worktree.
    pub fn resolve_scoped_path(&self, rel: &str) -> Result<PathBuf> {
        let candidate = Path::new(rel);
        if candidate.is_absolute() {
            let canon_root = self
                .root_dir
                .canonicalize()
                .unwrap_or_else(|_| self.root_dir.clone());
            let canon_target = if candidate.exists() {
                candidate.canonicalize().map_err(SwarmError::Io)?
            } else {
                candidate.to_path_buf()
            };
            if !canon_target.starts_with(&canon_root) {
                return Err(SwarmError::PermissionDenied(format!(
                    "path '{}' escapes worktree '{}'",
                    rel,
                    self.root_dir.display()
                )));
            }
            return Ok(canon_target);
        }

        let mut normalized = PathBuf::new();
        for comp in candidate.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(seg) => normalized.push(seg),
                Component::ParentDir => {
                    if !normalized.pop() {
                        return Err(SwarmError::PermissionDenied(format!(
                            "path traversal '{}' escapes worktree root",
                            rel
                        )));
                    }
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(SwarmError::PermissionDenied(format!(
                        "disallowed path prefix in '{}'",
                        rel
                    )));
                }
            }
        }

        Ok(self.root_dir.join(normalized))
    }

    pub async fn read_file(
        &self,
        rel_path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
    ) -> Result<String> {
        let path = self.resolve_scoped_path(rel_path)?;
        let content = tokio::fs::read_to_string(&path).await?;
        if start_line.is_none() && end_line.is_none() {
            return Ok(content);
        }
        let lines: Vec<&str> = content.lines().collect();
        let start = start_line.unwrap_or(1).saturating_sub(1).min(lines.len());
        let end = end_line.unwrap_or(lines.len()).min(lines.len());
        if start >= end {
            return Ok(String::new());
        }
        let numbered = lines[start..end]
            .iter()
            .enumerate()
            .map(|(idx, line)| format!("{}: {}", start + idx + 1, line))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(numbered)
    }

    pub async fn write_file(&self, rel_path: &str, content: &str) -> Result<String> {
        let path = self.resolve_scoped_path(rel_path)?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&path, content).await?;
        Ok(format!("wrote {} bytes to {}", content.len(), rel_path))
    }

    pub async fn edit_file(
        &self,
        rel_path: &str,
        target: &str,
        replacement: &str,
    ) -> Result<String> {
        let path = self.resolve_scoped_path(rel_path)?;
        let content = tokio::fs::read_to_string(&path).await?;
        if !content.contains(target) {
            return Err(SwarmError::ToolExecution(format!(
                "target snippet not found in '{}'",
                rel_path
            )));
        }
        let occurrences = content.matches(target).count();
        let updated = content.replace(target, replacement);
        tokio::fs::write(&path, updated).await?;
        Ok(format!(
            "replaced {} occurrence(s) in {}",
            occurrences, rel_path
        ))
    }

    pub async fn list_dir(&self, rel_path: Option<&str>) -> Result<Vec<String>> {
        let dir = match rel_path {
            Some(p) if !p.is_empty() && p != "." => self.resolve_scoped_path(p)?,
            _ => self.root_dir.clone(),
        };
        let mut entries = Vec::new();
        let mut rd = tokio::fs::read_dir(&dir).await?;
        while let Some(entry) = rd.next_entry().await? {
            let name = entry.file_name().to_string_lossy().to_string();
            let ft = entry.file_type().await?;
            if ft.is_dir() {
                entries.push(format!("{}/", name));
            } else {
                entries.push(name);
            }
        }
        entries.sort();
        Ok(entries)
    }

    /// Ripgrep-style search respecting `.gitignore` using the `ignore` crate.
    pub fn search_files(
        &self,
        query: &str,
        rel_path: Option<&str>,
        max_results: usize,
    ) -> Result<Vec<String>> {
        let search_root = match rel_path {
            Some(p) if !p.is_empty() && p != "." => self.resolve_scoped_path(p)?,
            _ => self.root_dir.clone(),
        };
        let mut matches = Vec::new();
        let walker = WalkBuilder::new(&search_root)
            .hidden(false)
            .git_ignore(true)
            .build();

        for entry in walker.flatten() {
            if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            let rel = entry
                .path()
                .strip_prefix(&self.root_dir)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .replace('\\', "/");

            for (idx, line) in text.lines().enumerate() {
                if line.contains(query) {
                    matches.push(format!("{}:{}: {}", rel, idx + 1, line.trim()));
                    if matches.len() >= max_results {
                        return Ok(matches);
                    }
                }
            }
        }
        Ok(matches)
    }

    /// Executes a shell command confined to `root_dir` with a timeout.
    pub async fn run_command(&self, command: &str, timeout_secs: u64) -> Result<String> {
        let mut cmd = if cfg!(target_os = "windows") {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-Command", command]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-lc", command]);
            c
        };
        cmd.current_dir(&self.root_dir);

        let output = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output())
            .await
            .map_err(|_| {
                SwarmError::ToolExecution(format!(
                    "command timed out after {}s: {}",
                    timeout_secs, command
                ))
            })??;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let exit_code = output.status.code().unwrap_or(-1);

        let mut combined = format!("exit_code: {}\n", exit_code);
        if !stdout.trim().is_empty() {
            combined.push_str("stdout:\n");
            combined.push_str(stdout.trim_end());
            combined.push('\n');
        }
        if !stderr.trim().is_empty() {
            combined.push_str("stderr:\n");
            combined.push_str(stderr.trim_end());
            combined.push('\n');
        }
        Ok(combined)
    }
}

/// Returns the JSON-Schema tool definitions allowed for a given `AgentKind`.
pub fn tool_definitions_for(kind: AgentKind) -> Vec<ToolDefinition> {
    let mut defs = vec![
        ToolDefinition {
            name: "read_file".into(),
            description: "Read a file inside the agent's workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "end_line": { "type": "integer" }
                },
                "required": ["path"]
            }),
        },
        ToolDefinition {
            name: "list_dir".into(),
            description: "List files and directories inside the agent's workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "path": { "type": "string" } }
            }),
        },
        ToolDefinition {
            name: "search_files".into(),
            description: "Search for a text query across workspace files respecting .gitignore.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "path": { "type": "string" },
                    "max_results": { "type": "integer" }
                },
                "required": ["query"]
            }),
        },
    ];

    if matches!(kind, AgentKind::Worker | AgentKind::Helper) {
        defs.push(ToolDefinition {
            name: "write_file".into(),
            description: "Create or overwrite a file inside the worker's isolated worktree.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        });
        defs.push(ToolDefinition {
            name: "edit_file".into(),
            description: "Replace an exact target snippet inside a file in the worker's worktree.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "target": { "type": "string" },
                    "replacement": { "type": "string" }
                },
                "required": ["path", "target", "replacement"]
            }),
        });
    }

    if matches!(
        kind,
        AgentKind::Worker | AgentKind::Helper | AgentKind::Verifier
    ) {
        defs.push(ToolDefinition {
            name: "run_command".into(),
            description: "Run a shell command inside the agent's workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string" },
                    "timeout_secs": { "type": "integer" }
                },
                "required": ["command"]
            }),
        });
    }

    if !matches!(kind, AgentKind::Narrator) {
        defs.push(ToolDefinition {
            name: "post_message".into(),
            description: "Post a message to the shared Swarm Message Board.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "channel": { "type": "string" },
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }),
        });
        defs.push(ToolDefinition {
            name: "read_board".into(),
            description: "Read messages from the shared Swarm Message Board.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "channel": { "type": "string" },
                    "since": { "type": "integer" }
                }
            }),
        });
        defs.push(ToolDefinition {
            name: "swarm_wait".into(),
            description: "Sleep at zero cost until a matching message arrives on the board.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "since": { "type": "integer" },
                    "mentions_only": { "type": "boolean" }
                },
                "required": ["since"]
            }),
        });
    }

    if matches!(
        kind,
        AgentKind::Coordinator | AgentKind::Worker | AgentKind::Helper
    ) {
        defs.push(ToolDefinition {
            name: "swarm".into(),
            description: "Manage the swarm: status, add, model, kill, title, channel.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "add", "model", "kill", "title", "channel"] },
                    "name": { "type": "string" },
                    "brief": { "type": "string" },
                    "model": { "type": "string" },
                    "workspace": { "type": "string", "enum": ["inherit", "share", "branch"] },
                    "title": { "type": "string" },
                    "channels": { "type": "array", "items": { "type": "string" } },
                    "fork": { "type": "string" }
                },
                "required": ["action"]
            }),
        });
    }

    defs
}

/// Dispatches tool calls for any agent while strictly enforcing role boundaries and worktree scoping.
pub struct SwarmToolDispatcher;

impl SwarmToolDispatcher {
    pub async fn execute(
        orchestrator: &SwarmOrchestrator,
        caller: &str,
        call: &ToolCall,
    ) -> ToolOutput {
        match Self::execute_inner(orchestrator, caller, call).await {
            Ok(out) => ToolOutput {
                tool_call_id: call.id.clone(),
                tool_name: call.name.clone(),
                ok: true,
                output: out,
            },
            Err(err) => ToolOutput {
                tool_call_id: call.id.clone(),
                tool_name: call.name.clone(),
                ok: false,
                output: err.to_string(),
            },
        }
    }

    async fn execute_inner(
        orchestrator: &SwarmOrchestrator,
        caller: &str,
        call: &ToolCall,
    ) -> Result<String> {
        let agent = orchestrator
            .get_agent(caller)
            .await
            .ok_or_else(|| SwarmError::AgentNotFound(caller.into()))?;

        let workspace_dir = match agent.worktree_path.clone() {
            Some(p) => p,
            None => orchestrator.root_repo_path().await,
        };
        let runner = ScopedToolRunner::new(workspace_dir);
        let args = &call.arguments;

        match call.name.as_str() {
            "read_file" => {
                let path = req_str(args, "path")?;
                let start = args
                    .get("start_line")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let end = args
                    .get("end_line")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                runner.read_file(path, start, end).await
            }
            "list_dir" => {
                let path = args.get("path").and_then(Value::as_str);
                let entries = runner.list_dir(path).await?;
                Ok(serde_json::to_string_pretty(&entries)?)
            }
            "search_files" => {
                let query = req_str(args, "query")?;
                let path = args.get("path").and_then(Value::as_str);
                let max_results = args
                    .get("max_results")
                    .and_then(Value::as_u64)
                    .unwrap_or(50) as usize;
                let hits = runner.search_files(query, path, max_results)?;
                Ok(hits.join("\n"))
            }
            "write_file" => {
                if !matches!(agent.kind, AgentKind::Worker | AgentKind::Helper) {
                    return Err(SwarmError::PermissionDenied(format!(
                        "{:?} '{}' cannot write files; delegate to a worker",
                        agent.kind, caller
                    )));
                }
                let path = req_str(args, "path")?;
                let content = req_str(args, "content")?;
                runner.write_file(path, content).await
            }
            "edit_file" => {
                if !matches!(agent.kind, AgentKind::Worker | AgentKind::Helper) {
                    return Err(SwarmError::PermissionDenied(format!(
                        "{:?} '{}' cannot edit files; delegate to a worker",
                        agent.kind, caller
                    )));
                }
                let path = req_str(args, "path")?;
                let target = req_str(args, "target")?;
                let replacement = req_str(args, "replacement")?;
                runner.edit_file(path, target, replacement).await
            }
            "run_command" => {
                if matches!(
                    agent.kind,
                    AgentKind::Coordinator | AgentKind::Narrator | AgentKind::Monitor
                ) {
                    return Err(SwarmError::PermissionDenied(format!(
                        "{:?} '{}' cannot execute shell commands",
                        agent.kind, caller
                    )));
                }
                let command = req_str(args, "command")?;
                let timeout = args
                    .get("timeout_secs")
                    .and_then(Value::as_u64)
                    .unwrap_or(60);
                runner.run_command(command, timeout).await
            }
            "post_message" => {
                if agent.kind == AgentKind::Narrator {
                    return Err(SwarmError::PermissionDenied(
                        "narrator must never post to the message board".into(),
                    ));
                }
                let text = req_str(args, "text")?;
                let channel = args
                    .get("channel")
                    .and_then(Value::as_str)
                    .or_else(|| agent.channels.first().map(String::as_str))
                    .unwrap_or("main");
                let msg = orchestrator
                    .board()
                    .post_message(Some(channel), caller, text)?;
                Ok(format!("posted #{} in #{}", msg.seq, msg.channel))
            }
            "read_board" => {
                let since = args.get("since").and_then(Value::as_u64).unwrap_or(0);
                let is_global_viewer = matches!(
                    agent.kind,
                    AgentKind::Coordinator | AgentKind::Narrator | AgentKind::Monitor
                );
                let channel = args
                    .get("channel")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .or_else(|| if is_global_viewer { Some("*".into()) } else { None });
                let msgs = orchestrator.board().read_board(&BoardFilter {
                    since,
                    channel,
                    subscribed_channels: if is_global_viewer {
                        vec![]
                    } else {
                        agent.channels.clone()
                    },
                })?;
                Ok(serde_json::to_string_pretty(&msgs)?)
            }
            "swarm_wait" => {
                let since = args.get("since").and_then(Value::as_u64).unwrap_or(0);
                let mentions_only = args
                    .get("mentions_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let msg = orchestrator
                    .board()
                    .swarm_wait(caller, &agent.channels, since, mentions_only)
                    .await?;
                Ok(serde_json::to_string_pretty(&msg)?)
            }
            "swarm" => Self::dispatch_swarm_tool(orchestrator, caller, agent.kind, args).await,
            other => Err(SwarmError::ToolExecution(format!("unknown tool '{}'", other))),
        }
    }

    async fn dispatch_swarm_tool(
        orchestrator: &SwarmOrchestrator,
        caller: &str,
        caller_kind: AgentKind,
        args: &Value,
    ) -> Result<String> {
        let action = req_str(args, "action")?;
        match action {
            "status" => {
                let nodes = orchestrator.status().await;
                Ok(serde_json::to_string_pretty(&nodes)?)
            }
            "title" => {
                let title = req_str(args, "title")?;
                orchestrator.set_title(caller, title).await?;
                Ok(format!("swarm title updated to '{}'", title))
            }
            "add" => {
                let name = req_str(args, "name")?.to_string();
                let brief = req_str(args, "brief")?.to_string();
                let workspace_mode = match args.get("workspace").and_then(Value::as_str) {
                    Some("share") => WorkspaceMode::Share,
                    Some("branch") => WorkspaceMode::Branch,
                    _ => WorkspaceMode::Inherit,
                };
                let kind = if caller_kind == AgentKind::Coordinator {
                    if name.starts_with("verifier") {
                        AgentKind::Verifier
                    } else {
                        AgentKind::Worker
                    }
                } else {
                    AgentKind::Helper
                };
                let channels = args
                    .get("channels")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                let added = orchestrator
                    .add_agent(AddAgentRequest {
                        caller: caller.into(),
                        name,
                        kind,
                        brief,
                        model: args.get("model").and_then(Value::as_str).map(String::from),
                        fallback_chain: vec![],
                        workspace_mode,
                        channels,
                        allowed_mcps: vec![],
                        fork_from: args.get("fork").and_then(Value::as_str).map(String::from),
                        count: args.get("n").and_then(Value::as_u64).map(|v| v as usize),
                        tasks: None,
                    })
                    .await?;
                Ok(serde_json::to_string_pretty(&added)?)
            }
            "model" => {
                let target = args
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(caller);
                let model = req_str(args, "model")?;
                let reason = args
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("switched via swarm tool");
                orchestrator
                    .switch_model(caller, target, model, reason, false)
                    .await?;
                Ok(format!("switched '{}' to '{}'", target, model))
            }
            "kill" => {
                let target = req_str(args, "name")?;
                let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
                orchestrator.kill_agent(caller, target, force).await?;
                Ok(format!("killed '{}'", target))
            }
            other => Err(SwarmError::ToolExecution(format!(
                "unsupported swarm action '{}'",
                other
            ))),
        }
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| SwarmError::ToolExecution(format!("missing required string argument '{}'", key)))
}
