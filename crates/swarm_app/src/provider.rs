//! Dynamic Multi-LLM BYOK router with seamless live fallback for offline/demo usage.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use swarm_engine::llm::HttpLlmProvider;
use swarm_engine::{
    LlmProvider, LlmRequest, LlmResponse, ProviderConfig, ProviderKind, Result, TokenUsage,
};
use tokio::sync::RwLock;

#[derive(Debug, Clone, Default, Serialize)]
pub struct ByokStatus {
    pub gemini_configured: bool,
    pub anthropic_configured: bool,
    pub openai_configured: bool,
    pub ollama_url: Option<String>,
    pub mode: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ByokConfigRequest {
    pub gemini_api_key: Option<String>,
    pub anthropic_api_key: Option<String>,
    pub openai_api_key: Option<String>,
    pub ollama_url: Option<String>,
}

#[derive(Default)]
struct KeysState {
    gemini_key: Option<String>,
    anthropic_key: Option<String>,
    openai_key: Option<String>,
    ollama_url: Option<String>,
}

pub struct DynamicProviderRouter {
    keys: RwLock<KeysState>,
}

impl DynamicProviderRouter {
    pub fn from_env() -> Self {
        let keys = KeysState {
            gemini_key: std::env::var("GEMINI_API_KEY").ok().filter(|s| !s.is_empty()),
            anthropic_key: std::env::var("ANTHROPIC_API_KEY").ok().filter(|s| !s.is_empty()),
            openai_key: std::env::var("OPENAI_API_KEY").ok().filter(|s| !s.is_empty()),
            ollama_url: std::env::var("OLLAMA_HOST").ok().filter(|s| !s.is_empty()),
        };
        Self {
            keys: RwLock::new(keys),
        }
    }

    pub async fn configure(&self, req: ByokConfigRequest) {
        let mut guard = self.keys.write().await;
        if let Some(k) = req.gemini_api_key {
            guard.gemini_key = if k.trim().is_empty() { None } else { Some(k.trim().to_string()) };
        }
        if let Some(k) = req.anthropic_api_key {
            guard.anthropic_key = if k.trim().is_empty() { None } else { Some(k.trim().to_string()) };
        }
        if let Some(k) = req.openai_api_key {
            guard.openai_key = if k.trim().is_empty() { None } else { Some(k.trim().to_string()) };
        }
        if let Some(u) = req.ollama_url {
            guard.ollama_url = if u.trim().is_empty() { None } else { Some(u.trim().to_string()) };
        }
    }

    pub async fn status(&self) -> ByokStatus {
        let g = self.keys.read().await;
        let has_any = g.gemini_key.is_some()
            || g.anthropic_key.is_some()
            || g.openai_key.is_some()
            || g.ollama_url.is_some();
        ByokStatus {
            gemini_configured: g.gemini_key.is_some(),
            anthropic_configured: g.anthropic_key.is_some(),
            openai_configured: g.openai_key.is_some(),
            ollama_url: g.ollama_url.clone(),
            mode: if has_any {
                "BYOK Live".into()
            } else {
                "Local Demo (Configure BYOK for Live LLM)".into()
            },
        }
    }

    async fn resolve_provider(&self, model: &str) -> Option<HttpLlmProvider> {
        let g = self.keys.read().await;
        let lower = model.to_lowercase();
        if lower.contains("gemini") {
            g.gemini_key.as_ref().map(|k| {
                HttpLlmProvider::new(ProviderConfig {
                    kind: ProviderKind::Gemini,
                    base_url: None,
                    api_key: Some(k.clone()),
                })
            })
        } else if lower.contains("claude") {
            g.anthropic_key.as_ref().map(|k| {
                HttpLlmProvider::new(ProviderConfig {
                    kind: ProviderKind::Anthropic,
                    base_url: None,
                    api_key: Some(k.clone()),
                })
            })
        } else if lower.starts_with("ollama/") {
            g.ollama_url.as_ref().map(|u| {
                HttpLlmProvider::new(ProviderConfig {
                    kind: ProviderKind::Ollama,
                    base_url: Some(u.clone()),
                    api_key: None,
                })
            })
        } else {
            g.openai_key.as_ref().map(|k| {
                HttpLlmProvider::new(ProviderConfig {
                    kind: ProviderKind::OpenAiCompatible,
                    base_url: None,
                    api_key: Some(k.clone()),
                })
            })
        }
    }
}

#[async_trait]
impl LlmProvider for DynamicProviderRouter {
    async fn complete(&self, req: &LlmRequest) -> Result<LlmResponse> {
        if let Some(http_provider) = self.resolve_provider(&req.model).await {
            return http_provider.complete(req).await;
        }

        // Local responsive demo simulation when no BYOK API key is configured yet
        let last_user = req
            .messages
            .iter()
            .rev()
            .find(|m| !m.content.trim().is_empty())
            .map(|m| m.content.as_str())
            .unwrap_or("Proceeding with swarm assignment.");

        let reply = if last_user.contains("New Swarm Goal:") {
            "Swarm initialized. Worktrees isolated and channels active. Ready to execute — click 'Step Swarm' or send an @mention below."
        } else if last_user.to_lowercase().contains("verify") {
            "@coordinator [done] Verification passed: diffs clean, zero regressions."
        } else {
            "Acknowledged. Task tracked on the shared Message Board — waiting for next @mention."
        };

        Ok(LlmResponse {
            model: req.model.clone(),
            content: reply.to_string(),
            tool_calls: vec![],
            usage: TokenUsage {
                input_tokens: 1_850,
                output_tokens: 420,
            },
        })
    }
}
