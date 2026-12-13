use crate::error::{Result, SwarmError};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Gemini,
    Anthropic,
    OpenAiCompatible,
    Ollama,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolDefinition>,
    pub temperature: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmResponse {
    pub model: String,
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: TokenUsage,
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn complete(&self, req: &LlmRequest) -> Result<LlmResponse>;
}

/// Routes model names to configured BYOK providers and handles HTTP 429 Auto-Fallback.
pub struct LlmRouter {
    providers: HashMap<String, Arc<dyn LlmProvider>>,
}

impl Default for LlmRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl LlmRouter {
    pub fn new() -> Self {
        Self {
            providers: HashMap::new(),
        }
    }

    pub fn register_model(
        &mut self,
        model_id: impl Into<String>,
        provider: Arc<dyn LlmProvider>,
    ) {
        self.providers.insert(model_id.into(), provider);
    }

    pub fn register_byok(&mut self, model_id: impl Into<String>, config: ProviderConfig) {
        let provider: Arc<dyn LlmProvider> = Arc::new(HttpLlmProvider::new(config));
        self.register_model(model_id, provider);
    }

    pub fn list_models(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.providers.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// Executes a request; if `QuotaExhausted` (HTTP 429) occurs, automatically tries `fallback_chain`.
    /// Returns `(response, switched_to_model_if_fallback)`.
    pub async fn complete_with_fallback(
        &self,
        req: &LlmRequest,
        fallback_chain: &[String],
    ) -> Result<(LlmResponse, Option<String>)> {
        let mut candidates = Vec::with_capacity(1 + fallback_chain.len());
        candidates.push(req.model.clone());
        for fb in fallback_chain {
            if !candidates.contains(fb) {
                candidates.push(fb.clone());
            }
        }

        let mut last_err: Option<SwarmError> = None;
        for (idx, model_id) in candidates.iter().enumerate() {
            let provider = match self.providers.get(model_id) {
                Some(p) => p,
                None => {
                    last_err = Some(SwarmError::ProviderNotConfigured(model_id.clone()));
                    continue;
                }
            };

            let mut attempt_req = req.clone();
            attempt_req.model = model_id.clone();

            match provider.complete(&attempt_req).await {
                Ok(resp) => {
                    let switched = if idx > 0 {
                        Some(model_id.clone())
                    } else {
                        None
                    };
                    return Ok((resp, switched));
                }
                Err(SwarmError::QuotaExhausted { model, detail }) => {
                    last_err = Some(SwarmError::QuotaExhausted { model, detail });
                    continue;
                }
                Err(other) => return Err(other),
            }
        }

        Err(last_err.unwrap_or_else(|| SwarmError::ProviderNotConfigured(req.model.clone())))
    }
}

/// Real HTTP BYOK provider for Gemini, Anthropic Claude, OpenAI-compatible APIs, and local Ollama.
pub struct HttpLlmProvider {
    client: Client,
    config: ProviderConfig,
}

impl HttpLlmProvider {
    pub fn new(config: ProviderConfig) -> Self {
        Self {
            client: Client::new(),
            config,
        }
    }
}

#[async_trait]
impl LlmProvider for HttpLlmProvider {
    async fn complete(&self, req: &LlmRequest) -> Result<LlmResponse> {
        match self.config.kind {
            ProviderKind::OpenAiCompatible => self.complete_openai(req).await,
            ProviderKind::Anthropic => self.complete_anthropic(req).await,
            ProviderKind::Gemini => self.complete_gemini(req).await,
            ProviderKind::Ollama => self.complete_ollama(req).await,
        }
    }
}

impl HttpLlmProvider {
    async fn complete_openai(&self, req: &LlmRequest) -> Result<LlmResponse> {
        let base = self
            .config
            .base_url
            .as_deref()
            .unwrap_or("https://api.openai.com/v1");
        let api_key = self
            .config
            .api_key
            .as_deref()
            .ok_or_else(|| SwarmError::ProviderNotConfigured("openai api_key missing".into()))?;

        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|m| {
                serde_json::json!({
                    "role": match m.role {
                        ChatRole::System => "system",
                        ChatRole::User => "user",
                        ChatRole::Assistant => "assistant",
                        ChatRole::Tool => "tool",
                    },
                    "content": m.content,
                })
            })
            .collect();

        let body = serde_json::json!({
            "model": req.model,
            "messages": messages,
            "temperature": req.temperature.unwrap_or(0.2),
        });

        let resp = self
            .client
            .post(format!("{}/chat/completions", base.trim_end_matches('/')))
            .bearer_auth(api_key)
            .json(&body)
            .send()
            .await?;

        let status = resp.status().as_u16();
        let text = resp.text().await?;
        if status == 429 {
            return Err(SwarmError::QuotaExhausted {
                model: req.model.clone(),
                detail: text,
            });
        }
        if status >= 400 {
            return Err(SwarmError::LlmHttp { status, body: text });
        }

        let json: Value = serde_json::from_str(&text)?;
        let content = json["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let usage = TokenUsage {
            input_tokens: json["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
            output_tokens: json["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        };

        Ok(LlmResponse {
            model: req.model.clone(),
            content,
            tool_calls: vec![],
            usage,
        })
    }

    async fn complete_anthropic(&self, req: &LlmRequest) -> Result<LlmResponse> {
        let base = self
            .config
            .base_url
            .as_deref()
            .unwrap_or("https://api.anthropic.com/v1");
        let api_key = self
            .config
            .api_key
            .as_deref()
            .ok_or_else(|| SwarmError::ProviderNotConfigured("anthropic api_key missing".into()))?;

        let system_prompt: String = req
            .messages
            .iter()
            .filter(|m| m.role == ChatRole::System)
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");

        let messages: Vec<Value> = req
            .messages
            .iter()
            .filter(|m| m.role != ChatRole::System)
            .map(|m| {
                serde_json::json!({
                    "role": if m.role == ChatRole::Assistant { "assistant" } else { "user" },
                    "content": m.content,
                })
            })
            .collect();

        let body = serde_json::json!({
            "model": req.model,
            "max_tokens": 4096,
            "system": system_prompt,
            "messages": messages,
        });

        let resp = self
            .client
            .post(format!("{}/messages", base.trim_end_matches('/')))
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send()
            .await?;

        let status = resp.status().as_u16();
        let text = resp.text().await?;
        if status == 429 {
            return Err(SwarmError::QuotaExhausted {
                model: req.model.clone(),
                detail: text,
            });
        }
        if status >= 400 {
            return Err(SwarmError::LlmHttp { status, body: text });
        }

        let json: Value = serde_json::from_str(&text)?;
        let content = json["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let usage = TokenUsage {
            input_tokens: json["usage"]["input_tokens"].as_u64().unwrap_or(0),
            output_tokens: json["usage"]["output_tokens"].as_u64().unwrap_or(0),
        };

        Ok(LlmResponse {
            model: req.model.clone(),
            content,
            tool_calls: vec![],
            usage,
        })
    }

    async fn complete_gemini(&self, req: &LlmRequest) -> Result<LlmResponse> {
        let base = self
            .config
            .base_url
            .as_deref()
            .unwrap_or("https://generativelanguage.googleapis.com/v1beta");
        let api_key = self
            .config
            .api_key
            .as_deref()
            .ok_or_else(|| SwarmError::ProviderNotConfigured("gemini api_key missing".into()))?;

        let contents: Vec<Value> = req
            .messages
            .iter()
            .map(|m| {
                serde_json::json!({
                    "role": if m.role == ChatRole::Assistant { "model" } else { "user" },
                    "parts": [{ "text": m.content }]
                })
            })
            .collect();

        let url = format!(
            "{}/models/{}:generateContent?key={}",
            base.trim_end_matches('/'),
            req.model,
            api_key
        );

        let resp = self
            .client
            .post(url)
            .json(&serde_json::json!({ "contents": contents }))
            .send()
            .await?;

        let status = resp.status().as_u16();
        let text = resp.text().await?;
        if status == 429 {
            return Err(SwarmError::QuotaExhausted {
                model: req.model.clone(),
                detail: text,
            });
        }
        if status >= 400 {
            return Err(SwarmError::LlmHttp { status, body: text });
        }

        let json: Value = serde_json::from_str(&text)?;
        let content = json["candidates"][0]["content"]["parts"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let usage = TokenUsage {
            input_tokens: json["usageMetadata"]["promptTokenCount"]
                .as_u64()
                .unwrap_or(0),
            output_tokens: json["usageMetadata"]["candidatesTokenCount"]
                .as_u64()
                .unwrap_or(0),
        };

        Ok(LlmResponse {
            model: req.model.clone(),
            content,
            tool_calls: vec![],
            usage,
        })
    }

    async fn complete_ollama(&self, req: &LlmRequest) -> Result<LlmResponse> {
        let base = self
            .config
            .base_url
            .as_deref()
            .unwrap_or("http://127.0.0.1:11434");

        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|m| {
                serde_json::json!({
                    "role": match m.role {
                        ChatRole::System => "system",
                        ChatRole::User => "user",
                        ChatRole::Assistant => "assistant",
                        ChatRole::Tool => "tool",
                    },
                    "content": m.content,
                })
            })
            .collect();

        let resp = self
            .client
            .post(format!("{}/api/chat", base.trim_end_matches('/')))
            .json(&serde_json::json!({
                "model": req.model,
                "messages": messages,
                "stream": false
            }))
            .send()
            .await?;

        let status = resp.status().as_u16();
        let text = resp.text().await?;
        if status >= 400 {
            return Err(SwarmError::LlmHttp { status, body: text });
        }

        let json: Value = serde_json::from_str(&text)?;
        let content = json["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let usage = TokenUsage {
            input_tokens: json["prompt_eval_count"].as_u64().unwrap_or(0),
            output_tokens: json["eval_count"].as_u64().unwrap_or(0),
        };

        Ok(LlmResponse {
            model: req.model.clone(),
            content,
            tool_calls: vec![],
            usage,
        })
    }
}
