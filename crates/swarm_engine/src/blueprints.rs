use crate::models::{AgentKind, WorkspaceMode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintChannelSpec {
    pub name: String,
    pub topic: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintAgentSpec {
    pub name: String,
    pub kind: AgentKind,
    pub workspace_mode: WorkspaceMode,
    pub channels: Vec<String>,
    pub allowed_mcps: Vec<String>,
    pub default_brief: String,
}

/// 1-click organogram preset shown on the Hero Launch Screen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmBlueprint {
    pub id: String,
    pub name: String,
    pub description: String,
    pub include_narrator: bool,
    pub include_monitor: bool,
    pub channels: Vec<BlueprintChannelSpec>,
    pub agents: Vec<BlueprintAgentSpec>,
}

impl SwarmBlueprint {
    pub fn built_in_presets() -> Vec<Self> {
        vec![
            Self::feature_squad(),
            Self::bug_hunter(),
            Self::security_audit(),
        ]
    }

    pub fn feature_squad() -> Self {
        Self {
            id: "feature-squad".into(),
            name: "Feature Squad".into(),
            description: "Coordinator · #backend + #frontend · 2 Workers + Verifier".into(),
            include_narrator: true,
            include_monitor: true,
            channels: vec![
                BlueprintChannelSpec {
                    name: "backend".into(),
                    topic: "API, domain logic, and persistence".into(),
                },
                BlueprintChannelSpec {
                    name: "frontend".into(),
                    topic: "UI views, state, and interactions".into(),
                },
            ],
            agents: vec![
                BlueprintAgentSpec {
                    name: "backend-dev".into(),
                    kind: AgentKind::Worker,
                    workspace_mode: WorkspaceMode::Share,
                    channels: vec!["backend".into()],
                    allowed_mcps: vec!["fs".into(), "git".into()],
                    default_brief: "Own backend implementation in your isolated worktree. Post @verifier [done] with diff summary and test output when ready.".into(),
                },
                BlueprintAgentSpec {
                    name: "frontend-dev".into(),
                    kind: AgentKind::Worker,
                    workspace_mode: WorkspaceMode::Share,
                    channels: vec!["frontend".into()],
                    allowed_mcps: vec!["fs".into(), "git".into()],
                    default_brief: "Own frontend implementation in your isolated worktree. Post @verifier [done] when UI and tests pass.".into(),
                },
                BlueprintAgentSpec {
                    name: "verifier".into(),
                    kind: AgentKind::Verifier,
                    workspace_mode: WorkspaceMode::Inherit,
                    channels: vec!["backend".into(), "frontend".into()],
                    allowed_mcps: vec!["fs".into(), "playwright".into()],
                    default_brief: "Review diffs and run full test suites for @backend-dev and @frontend-dev. Report issues directly to the author; post @coordinator [done] once verified.".into(),
                },
            ],
        }
    }

    pub fn bug_hunter() -> Self {
        Self {
            id: "bug-hunter".into(),
            name: "Bug Hunter".into(),
            description: "Investigator · 2 Fixers · Auto-Verifier".into(),
            include_narrator: true,
            include_monitor: true,
            channels: vec![BlueprintChannelSpec {
                name: "triage".into(),
                topic: "Root-cause investigation and regression fixes".into(),
            }],
            agents: vec![
                BlueprintAgentSpec {
                    name: "investigator".into(),
                    kind: AgentKind::Worker,
                    workspace_mode: WorkspaceMode::Inherit,
                    channels: vec!["triage".into()],
                    allowed_mcps: vec!["fs".into(), "git".into()],
                    default_brief: "Reproduce the bug, isolate the exact root cause and failing test, and hand off findings to @fixer-1 and @fixer-2.".into(),
                },
                BlueprintAgentSpec {
                    name: "fixer-1".into(),
                    kind: AgentKind::Worker,
                    workspace_mode: WorkspaceMode::Share,
                    channels: vec!["triage".into()],
                    allowed_mcps: vec!["fs".into(), "git".into()],
                    default_brief: "Wait for @investigator's root-cause report, implement the fix in your worktree, and tag @verifier [done].".into(),
                },
                BlueprintAgentSpec {
                    name: "fixer-2".into(),
                    kind: AgentKind::Worker,
                    workspace_mode: WorkspaceMode::Share,
                    channels: vec!["triage".into()],
                    allowed_mcps: vec!["fs".into(), "git".into()],
                    default_brief: "Write comprehensive regression tests covering edge cases and tag @verifier [done].".into(),
                },
                BlueprintAgentSpec {
                    name: "verifier".into(),
                    kind: AgentKind::Verifier,
                    workspace_mode: WorkspaceMode::Inherit,
                    channels: vec!["triage".into()],
                    allowed_mcps: vec!["fs".into()],
                    default_brief: "Verify the bug no longer reproduces and the full test suite is green.".into(),
                },
            ],
        }
    }

    pub fn security_audit() -> Self {
        Self {
            id: "security-audit".into(),
            name: "Security Audit".into(),
            description: "RedTeam · BlueTeam · Auditor".into(),
            include_narrator: true,
            include_monitor: true,
            channels: vec![BlueprintChannelSpec {
                name: "security".into(),
                topic: "Threat modeling, exploit validation, and remediation".into(),
            }],
            agents: vec![
                BlueprintAgentSpec {
                    name: "red-team".into(),
                    kind: AgentKind::Worker,
                    workspace_mode: WorkspaceMode::Inherit,
                    channels: vec!["security".into()],
                    allowed_mcps: vec!["fs".into()],
                    default_brief: "Audit auth, input validation, secrets handling, and dependency surfaces. Report concrete findings to @blue-team.".into(),
                },
                BlueprintAgentSpec {
                    name: "blue-team".into(),
                    kind: AgentKind::Worker,
                    workspace_mode: WorkspaceMode::Share,
                    channels: vec!["security".into()],
                    allowed_mcps: vec!["fs".into(), "git".into()],
                    default_brief: "Propose and implement hardened patches for every confirmed finding from @red-team.".into(),
                },
                BlueprintAgentSpec {
                    name: "auditor".into(),
                    kind: AgentKind::Verifier,
                    workspace_mode: WorkspaceMode::Inherit,
                    channels: vec!["security".into()],
                    allowed_mcps: vec!["fs".into()],
                    default_brief: "Verify every remediation eliminates the vulnerability without regressions and deliver the final report to @coordinator [done].".into(),
                },
            ],
        }
    }
}
