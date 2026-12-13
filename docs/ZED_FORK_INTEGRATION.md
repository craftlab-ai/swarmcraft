# Zed Fork Integration Guide (`swarm_zed_bridge`)

Este guia documenta os 4 pontos de integração direta entre as crates 100% Rust da **SwarmCraft** (`swarm_engine`, `swarm_ui`, `swarm_zed_bridge`) e o fork nativo do `zed-industries/zed`.

## 1. Pré-requisitos no Windows

```powershell
# Instala CMake + LLVM/Clang via winget e faz shallow clone de zed-industries/zed em upstream/zed
.\scripts\bootstrap-zed-fork.ps1 -InstallToolchain

# Sincroniza crates/swarm_* para dentro de upstream/zed e valida compilação
.\scripts\apply-zed-integration.ps1 -RunBuild
```

## 2. Os 4 Hooks no Fork do Zed

1. **`Cargo.toml` (raiz do Zed):**
   - Registra `crates/swarm_engine`, `crates/swarm_ui` e `crates/swarm_zed_bridge` nos `members` do workspace.
2. **`crates/workspace/src/workspace.rs`:**
   - Monta `swarm_bridge: ZedWorkspaceBridge` no `Workspace`.
   - Alterna renderização entre `SwarmShellView` (`WorkbenchMode::AgentFirst`) e o layout tradicional do editor (`WorkbenchMode::Ide`) sem destruir buffers abertos (`open_editor_tabs`) ou terminais por worktree (`agent_terminals`).
   - Registra a keybind `Ctrl+Shift+I` → `ZedSwarmAction::ToggleWorkbenchMode`.
3. **`crates/title_bar/src/title_bar.rs`:**
   - Consome `bridge.title_bar()` (`TitleBarSummary`) para exibir título do swarm, contador `working/waiting`, custo FinOps (`$spent / $cap`), badge de Time-Travel Replay e o botão pill **`Open IDE`** ↔ **`← Swarm View (N working)`**.
4. **`crates/git_ui/src/git_panel.rs`:**
   - Renderiza a seção **`SWARM WORKTREES`** (`bridge.worktrees_panel.entries`) listando cada branch isolada `swarm/<session>/<agent>` com `+ins -del` e status de aprovação do `@verifier`.
   - Exibe o banner flutuante `bridge.worktrees_panel.active_banner` (`Worktree: @<agent> · Verified by @verifier · [Merge to Main] [Request Fix]`) acima do diff lado a lado do Zed.
