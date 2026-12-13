use crate::error::{Result, SwarmError};
use crate::models::WorkspaceMode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeHandle {
    pub agent_name: String,
    pub mode: WorkspaceMode,
    pub path: PathBuf,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiffSummary {
    pub files_changed: usize,
    pub insertions: usize,
    pub deletions: usize,
    pub changed_files: Vec<String>,
}

/// Manages Git Worktrees (`share`) and local clones (`branch`) so parallel workers never collide.
#[derive(Debug, Clone)]
pub struct WorktreeManager {
    root_repo: PathBuf,
    worktrees_dir: PathBuf,
    session_id: String,
}

impl WorktreeManager {
    pub fn new<P: AsRef<Path>>(root_repo: P, session_id: impl Into<String>) -> Self {
        let root_repo = root_repo.as_ref().to_path_buf();
        let worktrees_dir = root_repo.join(".swarm-worktrees");
        Self {
            root_repo,
            worktrees_dir,
            session_id: session_id.into(),
        }
    }

    pub fn root_repo(&self) -> &Path {
        &self.root_repo
    }

    /// Provisions an isolated workspace according to `WorkspaceMode`.
    pub async fn create(&self, agent_name: &str, mode: WorkspaceMode) -> Result<WorktreeHandle> {
        match mode {
            WorkspaceMode::Inherit => Ok(WorktreeHandle {
                agent_name: agent_name.to_string(),
                mode,
                path: self.root_repo.clone(),
                branch: None,
            }),
            WorkspaceMode::Share => {
                let session_dir = self.worktrees_dir.join(&self.session_id);
                tokio::fs::create_dir_all(&session_dir).await?;
                let target_path = session_dir.join(agent_name);
                let branch = format!("swarm/{}/{}", self.session_id, agent_name);

                run_git(
                    &self.root_repo,
                    &[
                        "worktree",
                        "add",
                        "-b",
                        &branch,
                        target_path.to_str().unwrap_or_default(),
                        "HEAD",
                    ],
                )
                .await?;

                Ok(WorktreeHandle {
                    agent_name: agent_name.to_string(),
                    mode,
                    path: target_path,
                    branch: Some(branch),
                })
            }
            WorkspaceMode::Branch => {
                let session_dir = self.worktrees_dir.join(&self.session_id);
                tokio::fs::create_dir_all(&session_dir).await?;
                let target_path = session_dir.join(format!("{}-clone", agent_name));
                let branch = format!("swarm/{}/{}", self.session_id, agent_name);

                run_git(
                    &self.root_repo,
                    &[
                        "clone",
                        "--local",
                        self.root_repo.to_str().unwrap_or_default(),
                        target_path.to_str().unwrap_or_default(),
                    ],
                )
                .await?;
                run_git(&target_path, &["checkout", "-b", &branch]).await?;

                Ok(WorktreeHandle {
                    agent_name: agent_name.to_string(),
                    mode,
                    path: target_path,
                    branch: Some(branch),
                })
            }
        }
    }

    /// Computes live diff stats (`+insertions -deletions`, changed files) for an agent's workspace,
    /// including both committed branch changes relative to root `HEAD` and uncommitted edits.
    pub async fn diff_summary(&self, handle: &WorktreeHandle) -> Result<DiffSummary> {
        let base_ref = if handle.mode == WorkspaceMode::Inherit {
            "HEAD".to_string()
        } else {
            run_git(&self.root_repo, &["rev-parse", "HEAD"])
                .await
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| "HEAD".to_string())
        };
        let out = run_git(&handle.path, &["diff", "--numstat", &base_ref]).await?;
        let mut summary = DiffSummary::default();
        for line in out.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 {
                summary.insertions += parts[0].parse::<usize>().unwrap_or(0);
                summary.deletions += parts[1].parse::<usize>().unwrap_or(0);
                summary.changed_files.push(parts[2].to_string());
                summary.files_changed += 1;
            }
        }
        // Also count untracked files so new files created by workers show up in the card.
        let untracked =
            run_git(&handle.path, &["ls-files", "--others", "--exclude-standard"]).await?;
        for file in untracked.lines().filter(|l| !l.trim().is_empty()) {
            if !summary.changed_files.iter().any(|f| f == file) {
                summary.changed_files.push(file.to_string());
                summary.files_changed += 1;
            }
        }
        Ok(summary)
    }

    /// Merges a `share` worktree branch back into the root repository's current branch.
    pub async fn merge_into_root(&self, handle: &WorktreeHandle) -> Result<String> {
        let branch = handle
            .branch
            .as_deref()
            .ok_or_else(|| SwarmError::GitWorktree("cannot merge inherit workspace".into()))?;
        run_git(&self.root_repo, &["merge", "--no-ff", branch]).await
    }

    /// Safely removes a worker's isolated workspace on `kill`.
    pub async fn remove(&self, handle: &WorktreeHandle, force: bool) -> Result<()> {
        match handle.mode {
            WorkspaceMode::Inherit => Ok(()),
            WorkspaceMode::Share => {
                let mut args = vec!["worktree", "remove"];
                if force {
                    args.push("--force");
                }
                args.push(handle.path.to_str().unwrap_or_default());
                run_git(&self.root_repo, &args).await?;
                if let Some(branch) = &handle.branch {
                    let flag = if force { "-D" } else { "-d" };
                    let _ = run_git(&self.root_repo, &["branch", flag, branch]).await;
                }
                Ok(())
            }
            WorkspaceMode::Branch => {
                if handle.path.exists() {
                    tokio::fs::remove_dir_all(&handle.path).await?;
                }
                Ok(())
            }
        }
    }
}

async fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(SwarmError::GitWorktree(format!(
            "git {} failed: {}",
            args.join(" "),
            stderr
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}
