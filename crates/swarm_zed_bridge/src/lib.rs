//! `swarm_zed_bridge`: Deep Zed Fork integration layer for SwarmCraft IDE.
//!
//! Bridges `swarm_engine` and `swarm_ui` into Zed's core crates:
//! - `crates/workspace/src/workspace.rs` (`WorkbenchMode::{AgentFirst, Ide}` + `Ctrl+Shift+I`)
//! - `crates/title_bar/src/title_bar.rs` (`Open IDE` <-> `← Swarm View` pill + FinOps/status)
//! - `crates/git_ui/src/git_panel.rs` (`SWARM WORKTREES` sidebar + verified Diff Banner + `Merge to Main`)

pub mod workspace_bridge;
pub mod worktrees_panel;

pub use workspace_bridge::{ZedSwarmAction, ZedWorkspaceBridge};
pub use worktrees_panel::{SwarmWorktreeEntry, SwarmWorktreesSection, WorktreeDiffBanner};
