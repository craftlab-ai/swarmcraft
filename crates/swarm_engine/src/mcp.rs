//! Native Model Context Protocol (MCP) client with per-node permission scoping.
//!
//! Supports both `stdio` (JSON-RPC 2.0 over child process stdin/stdout) and
//! `HTTP/SSE` transports. Every tool listing and invocation is strictly gated by
//! `AgentNode.allowed_mcps` so each organogram node operates under least privilege.

use crate::error::{Result, SwarmError};
use crate::models::AgentNode;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, RwLock};

/// Transport configuration for an MCP server.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpTransport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: HashMap<String, String>,
    },
    HttpSse {
        endpoint: String,
        #[serde(default)]
        headers: HashMap<String, String>,
    },
}

/// Declarative MCP server entry registered in `McpRegistry`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    pub description: String,
    pub transport: McpTransport,
}

/// Metadata for a single tool exposed by an MCP server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Normalized result returned by an MCP `tools/call` invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpCallResult {
    pub server: String,
    pub tool: String,
    pub is_error: bool,
    pub content: Value,
}

/// Abstract MCP client interface (implemented by stdio, HTTP/SSE, and mock test clients).
#[async_trait]
pub trait McpClient: Send + Sync {
    async fn initialize(&self) -> Result<Value>;
    async fn list_tools(&self) -> Result<Vec<McpToolInfo>>;
    async fn call_tool(&self, tool_name: &str, arguments: Value) -> Result<McpCallResult>;
}

struct StdioProcess {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// JSON-RPC 2.0 MCP client over child-process `stdio`.
pub struct StdioMcpClient {
    server_name: String,
    next_id: AtomicU64,
    proc: Mutex<StdioProcess>,
}

impl StdioMcpClient {
    pub fn spawn(
        server_name: impl Into<String>,
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
    ) -> Result<Self> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|e| {
            SwarmError::Mcp(format!("failed to spawn MCP server '{}': {}", command, e))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| SwarmError::Mcp("MCP child stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| SwarmError::Mcp("MCP child stdout unavailable".into()))?;

        Ok(Self {
            server_name: server_name.into(),
            next_id: AtomicU64::new(1),
            proc: Mutex::new(StdioProcess {
                _child: child,
                stdin,
                stdout: BufReader::new(stdout),
            }),
        })
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let mut line = serde_json::to_string(&payload)?;
        line.push('\n');

        let mut guard = self.proc.lock().await;
        guard.stdin.write_all(line.as_bytes()).await?;
        guard.stdin.flush().await?;

        let mut resp_line = String::new();
        let read = guard.stdout.read_line(&mut resp_line).await?;
        if read == 0 {
            return Err(SwarmError::Mcp(format!(
                "MCP server '{}' closed stdout unexpectedly",
                self.server_name
            )));
        }

        let resp: Value = serde_json::from_str(resp_line.trim())?;
        if let Some(err) = resp.get("error") {
            return Err(SwarmError::Mcp(format!(
                "MCP '{}' RPC error: {}",
                self.server_name, err
            )));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }
}

#[async_trait]
impl McpClient for StdioMcpClient {
    async fn initialize(&self) -> Result<Value> {
        self.rpc(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "swarmcraft", "version": "0.1.0" }
            }),
        )
        .await
    }

    async fn list_tools(&self) -> Result<Vec<McpToolInfo>> {
        let res = self.rpc("tools/list", json!({})).await?;
        Ok(parse_mcp_tool_list(&self.server_name, &res))
    }

    async fn call_tool(&self, tool_name: &str, arguments: Value) -> Result<McpCallResult> {
        let res = self
            .rpc(
                "tools/call",
                json!({ "name": tool_name, "arguments": arguments }),
            )
            .await?;
        let is_error = res
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let content = res.get("content").cloned().unwrap_or(res);
        Ok(McpCallResult {
            server: self.server_name.clone(),
            tool: tool_name.into(),
            is_error,
            content,
        })
    }
}

/// JSON-RPC 2.0 MCP client over HTTP/SSE.
pub struct HttpMcpClient {
    server_name: String,
    endpoint: String,
    headers: HashMap<String, String>,
    http: reqwest::Client,
    next_id: AtomicU64,
}

impl HttpMcpClient {
    pub fn new(
        server_name: impl Into<String>,
        endpoint: impl Into<String>,
        headers: HashMap<String, String>,
    ) -> Self {
        Self {
            server_name: server_name.into(),
            endpoint: endpoint.into(),
            headers,
            http: reqwest::Client::new(),
            next_id: AtomicU64::new(1),
        }
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let mut req = self
            .http
            .post(&self.endpoint)
            .header("content-type", "application/json")
            .json(&payload);
        for (k, v) in &self.headers {
            req = req.header(k, v);
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(SwarmError::Mcp(format!(
                "MCP HTTP '{}' failed ({}): {}",
                self.server_name, status, text
            )));
        }
        let body: Value = serde_json::from_str(&text)?;
        if let Some(err) = body.get("error") {
            return Err(SwarmError::Mcp(format!(
                "MCP '{}' RPC error: {}",
                self.server_name, err
            )));
        }
        Ok(body.get("result").cloned().unwrap_or(Value::Null))
    }
}

#[async_trait]
impl McpClient for HttpMcpClient {
    async fn initialize(&self) -> Result<Value> {
        self.rpc(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "swarmcraft", "version": "0.1.0" }
            }),
        )
        .await
    }

    async fn list_tools(&self) -> Result<Vec<McpToolInfo>> {
        let res = self.rpc("tools/list", json!({})).await?;
        Ok(parse_mcp_tool_list(&self.server_name, &res))
    }

    async fn call_tool(&self, tool_name: &str, arguments: Value) -> Result<McpCallResult> {
        let res = self
            .rpc(
                "tools/call",
                json!({ "name": tool_name, "arguments": arguments }),
            )
            .await?;
        let is_error = res
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let content = res.get("content").cloned().unwrap_or(res);
        Ok(McpCallResult {
            server: self.server_name.clone(),
            tool: tool_name.into(),
            is_error,
            content,
        })
    }
}

fn parse_mcp_tool_list(server: &str, result: &Value) -> Vec<McpToolInfo> {
    result
        .get("tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let name = item.get("name")?.as_str()?.to_string();
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let input_schema = item
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object" }));
                    Some(McpToolInfo {
                        server: server.into(),
                        name,
                        description,
                        input_schema,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Central registry managing MCP servers and enforcing per-node `allowed_mcps` permissions.
#[derive(Default)]
pub struct McpRegistry {
    clients: RwLock<HashMap<String, Arc<dyn McpClient>>>,
    configs: RwLock<HashMap<String, McpServerConfig>>,
}

impl McpRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a pre-built `McpClient` (useful for tests or custom adapters).
    pub async fn register_client(&self, name: impl Into<String>, client: Arc<dyn McpClient>) {
        self.clients.write().await.insert(name.into(), client);
    }

    /// Connects and registers an MCP server from declarative config.
    pub async fn connect_server(&self, cfg: McpServerConfig) -> Result<()> {
        let client: Arc<dyn McpClient> = match &cfg.transport {
            McpTransport::Stdio { command, args, env } => {
                Arc::new(StdioMcpClient::spawn(&cfg.name, command, args, env)?)
            }
            McpTransport::HttpSse { endpoint, headers } => {
                Arc::new(HttpMcpClient::new(&cfg.name, endpoint, headers.clone()))
            }
        };
        client.initialize().await?;
        self.clients.write().await.insert(cfg.name.clone(), client);
        self.configs.write().await.insert(cfg.name.clone(), cfg);
        Ok(())
    }

    pub async fn registered_servers(&self) -> Vec<String> {
        let mut names: Vec<String> = self.clients.read().await.keys().cloned().collect();
        names.sort();
        names
    }

    /// Lists only the MCP tools belonging to servers explicitly allowed for `agent`.
    pub async fn list_tools_for_agent(&self, agent: &AgentNode) -> Result<Vec<McpToolInfo>> {
        let clients = self.clients.read().await;
        let mut out = Vec::new();
        for server_name in &agent.allowed_mcps {
            if let Some(client) = clients.get(server_name) {
                let mut tools = client.list_tools().await?;
                out.append(&mut tools);
            }
        }
        Ok(out)
    }

    /// Invokes a tool on `server_name` only if `agent.allowed_mcps` explicitly grants access.
    pub async fn call_tool_for_agent(
        &self,
        agent: &AgentNode,
        server_name: &str,
        tool_name: &str,
        arguments: Value,
    ) -> Result<McpCallResult> {
        if !agent.allowed_mcps.iter().any(|m| m == server_name) {
            return Err(SwarmError::PermissionDenied(format!(
                "agent '@{}' is not permitted to access MCP server '{}' (allowed: {:?})",
                agent.name, server_name, agent.allowed_mcps
            )));
        }
        let client = self
            .clients
            .read()
            .await
            .get(server_name)
            .cloned()
            .ok_or_else(|| {
                SwarmError::Mcp(format!("MCP server '{}' is not registered", server_name))
            })?;
        client.call_tool(tool_name, arguments).await
    }
}
