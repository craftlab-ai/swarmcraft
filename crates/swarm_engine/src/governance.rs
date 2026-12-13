use crate::error::{Result, SwarmError};
use crate::llm::TokenUsage;
use crate::models::{AgentKind, AgentNode, AgentState, BoardMessage};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ModelPricing {
    /// USD per 1,000,000 input tokens.
    pub input_per_million: f64,
    /// USD per 1,000,000 output tokens.
    pub output_per_million: f64,
}

impl ModelPricing {
    pub fn cost(&self, usage: &TokenUsage) -> f64 {
        (usage.input_tokens as f64 / 1_000_000.0) * self.input_per_million
            + (usage.output_tokens as f64 / 1_000_000.0) * self.output_per_million
    }
}

/// Real-time FinOps cost tracker & budget cap guard.
#[derive(Debug, Clone)]
pub struct FinOpsTracker {
    pricing: HashMap<String, ModelPricing>,
    pub budget_cap_usd: Option<f64>,
    pub total_spent_usd: f64,
}

impl FinOpsTracker {
    pub fn new(budget_cap_usd: Option<f64>) -> Self {
        let mut pricing = HashMap::new();
        pricing.insert(
            "gemini-2.5-pro".into(),
            ModelPricing {
                input_per_million: 1.25,
                output_per_million: 10.0,
            },
        );
        pricing.insert(
            "gemini-2.5-flash".into(),
            ModelPricing {
                input_per_million: 0.15,
                output_per_million: 0.60,
            },
        );
        pricing.insert(
            "claude-3.7-sonnet".into(),
            ModelPricing {
                input_per_million: 3.0,
                output_per_million: 15.0,
            },
        );
        pricing.insert(
            "gpt-4o".into(),
            ModelPricing {
                input_per_million: 2.5,
                output_per_million: 10.0,
            },
        );
        // Local Ollama models cost $0.00.
        pricing.insert(
            "ollama".into(),
            ModelPricing {
                input_per_million: 0.0,
                output_per_million: 0.0,
            },
        );

        Self {
            pricing,
            budget_cap_usd,
            total_spent_usd: 0.0,
        }
    }

    pub fn set_pricing(&mut self, model: impl Into<String>, price: ModelPricing) {
        self.pricing.insert(model.into(), price);
    }

    pub fn estimate_cost(&self, model: &str, usage: &TokenUsage) -> f64 {
        if model.starts_with("ollama/") || model.starts_with("qwen") || model.starts_with("llama") {
            return 0.0;
        }
        let price = self
            .pricing
            .get(model)
            .copied()
            .unwrap_or(ModelPricing {
                input_per_million: 1.0,
                output_per_million: 3.0,
            });
        price.cost(usage)
    }

    pub fn check_budget(&self) -> Result<()> {
        if let Some(cap) = self.budget_cap_usd {
            if self.total_spent_usd >= cap {
                return Err(SwarmError::BudgetExceeded {
                    spent: self.total_spent_usd,
                    cap,
                });
            }
        }
        Ok(())
    }

    pub fn record(&mut self, model: &str, usage: &TokenUsage) -> Result<f64> {
        let delta = self.estimate_cost(model, usage);
        self.total_spent_usd += delta;
        self.check_budget()?;
        Ok(delta)
    }
}

/// Live executive summary maintained by `@narrator` without polluting the Message Board.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NarratorOverview {
    pub title: String,
    pub total_workers: usize,
    pub working_count: usize,
    pub waiting_count: usize,
    pub completed_tasks: usize,
    pub progress_pct: u8,
    pub recent_milestones: Vec<String>,
}

impl NarratorOverview {
    pub fn recompute(title: &str, agents: &[AgentNode], messages: &[BoardMessage]) -> Self {
        let execution_agents: Vec<&AgentNode> = agents
            .iter()
            .filter(|a| {
                !matches!(
                    a.kind,
                    AgentKind::Coordinator | AgentKind::Narrator | AgentKind::Monitor
                ) && a.state != AgentState::Killed
            })
            .collect();

        let total_workers = execution_agents.len();
        let working_count = execution_agents
            .iter()
            .filter(|a| a.state == AgentState::Working)
            .count();
        let waiting_count = execution_agents
            .iter()
            .filter(|a| a.state == AgentState::Waiting)
            .count();

        let done_msgs: Vec<&BoardMessage> = messages.iter().filter(|m| m.is_done).collect();
        let completed_tasks = done_msgs.len();

        let progress_pct = if total_workers == 0 {
            0
        } else {
            ((completed_tasks as f64 / total_workers as f64).min(1.0) * 100.0).round() as u8
        };

        let recent_milestones = done_msgs
            .iter()
            .rev()
            .take(5)
            .map(|m| format!("#{} @{}: {}", m.seq, m.author, m.text))
            .collect();

        Self {
            title: title.to_string(),
            total_workers,
            working_count,
            waiting_count,
            completed_tasks,
            progress_pct,
            recent_milestones,
        }
    }
}

/// Configuration for the native `@monitor` stall watchdog.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StallMonitorConfig {
    pub idle_threshold: Duration,
}

impl Default for StallMonitorConfig {
    fn default() -> Self {
        Self {
            idle_threshold: Duration::from_secs(60),
        }
    }
}

/// Pure stall detector: returns `Some(reason)` when the swarm has active workers but everyone is idle and no final `[done]` exists.
pub fn detect_stall(agents: &[AgentNode], messages: &[BoardMessage]) -> Option<String> {
    let has_final_done = messages
        .iter()
        .any(|m| m.author == "coordinator" && m.is_done && m.mentions.is_empty());
    if has_final_done {
        return None;
    }

    let workers: Vec<&AgentNode> = agents
        .iter()
        .filter(|a| {
            !matches!(
                a.kind,
                AgentKind::Coordinator | AgentKind::Narrator | AgentKind::Monitor
            ) && a.state != AgentState::Killed
        })
        .collect();

    if workers.is_empty() {
        return None;
    }

    let any_working = workers.iter().any(|a| a.state == AgentState::Working);
    if any_working {
        return None;
    }

    let last_seq = messages.last().map(|m| m.seq).unwrap_or(0);
    let waiting_names: Vec<&str> = workers.iter().map(|w| w.name.as_str()).collect();
    Some(format!(
        "@coordinator [stall] All {} workers ({}) are waiting with no final [done]. Last board post: #{}.",
        waiting_names.len(),
        waiting_names.join(", "),
        last_seq
    ))
}
