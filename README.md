# SwarmCraft

> **Agent-First IDE em 100% Rust + GPUI (Fork do Zed)** — Orquestre enxames de agentes autônomos em **Organogramas Vivos a 120fps**, com **Message Board compartilhado**, isolamento via **Git Worktrees**, **FinOps + Auto-Fallback**, **MCP granular por nó**, **Time-Travel Replay** e alternância instantânea para o modo **`Open IDE`**.

---

## Quick Start (Rodar Agora em 1 Comando)

```powershell
# Compila e inicia o executável standalone (abre http://127.0.0.1:7878)
cargo run --bin swarmcraft

# Ou apontando para um repositório Git específico:
cargo run --bin swarmcraft -- --repo "C:\caminho\do\seu\repo" --port 7878
```

- **BYOK (Opcional):** defina `GEMINI_API_KEY`, `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` ou `OLLAMA_HOST` (ou configure direto pelo botão **🔑 Local Demo** na barra superior).
- **Atalho global:** `Ctrl+Shift+I` alterna instantaneamente entre **Swarm View (Organograma)** e **`Open IDE` (Worktrees & Diff)**.

---

## Demo Visual (Protótipo das Telas)

### 1. Hero Launch Screen — Blueprints em 1 Clique, Budget Cap & Voz
![Hero Launch Screen](docs/assets/01-hero-blueprints.jpg)

### 2. Swarm Command Center — Organograma Vivo, `@narrator`, `@monitor` & Time-Travel
![Swarm Command Center](docs/assets/02-organogram-command-center.jpg)

### 3. Agent Inspector Drawer — FinOps/Fallback, Permissões MCP por Nó & Diff Preview
![Agent Inspector Drawer](docs/assets/03-agent-inspector.jpg)

### 4. Modo `Open IDE` — Fork do Zed (Rust + GPUI) com `SWARM WORKTREES` & Diff Verificado
![Open IDE Mode](docs/assets/04-open-ide-mode.jpg)

---

## Arquitetura & Diferenciais

- **100% Rust + GPUI (Zero Electron):** Fork nativo do `zed-industries/zed` renderizado em GPU a 120fps.
- **Protocolo Swarm Completo (`crates/swarm_engine`):**
  - `Coordinator` (não escreve código — planeja, delega e julga) + `Workers` (`share`/`branch`) + `Helpers` + `Verifiers`.
  - **Shared Message Board** em SQLite com `#seq` monotônico, `@mentions`, `#canais` e `swarm_wait` (zero polling, custo zero enquanto `waiting`).
  - **Git Worktrees Automáticos:** isolamento real de arquivos entre workers paralelos com `Merge to Main` guiado.
- **Governança & Observabilidade:**
  - **`@narrator`** (Overview executivo ao vivo) e **`@monitor`** (Stall Watchdog em Tokio).
  - **FinOps + Auto-Fallback:** custo por nó em tempo real, teto de sessão e troca automática de modelo em HTTP 429 (`Claude → Gemini → Ollama`) sem perder o contexto.
  - **Time-Travel / Replay:** linha do tempo sobre os `#seq` para rebobinar e inspecionar a evolução do enxame.
- **Extensibilidade & UX:**
  - **MCP Nativo com Permissão por Nó** (`fs`, `git`, `postgres`, `playwright` configuráveis por agente).
  - **Swarm Blueprints:** organogramas prontos em 1 clique (*Feature Squad*, *Bug Hunter*, *Security Audit*).
  - **Voice-to-Coordinator:** captura de áudio nativa em Rust (`cpal` + `whisper-rs` / API).

---

## Roadmap

- [x] **Fase 1:** Motor Swarm 100% Rust (`crates/swarm_engine` — SQLite Board, `swarm_wait`, Git Worktrees, Multi-LLM BYOK, FinOps/Auto-Fallback, `@narrator`, `@monitor`, Blueprints, Replay) + suite `cargo test`.
- [x] **Fase 2:** Scoped Tools (`tools.rs`), cliente MCP nativo com permissão por nó (`mcp.rs`), Voice-to-Coordinator (`voice.rs`) + script de bootstrap do fork do Zed (`scripts/bootstrap-zed-fork.ps1`).
- [x] **Fase 3:** Shell Agent-First & Organograma Interativo GPUI-ready (`crates/swarm_ui` — Layout Hierárquico, Curvas Bézier + `@mention` beams, Message Board, Agent Inspector Drawer, Hero com Blueprints e Time-Travel Replay).
- [x] **Fase 4:** Integração profunda com o fork do Zed (`crates/swarm_zed_bridge` — Toggle `Open IDE` ↔ `← Swarm View`, seção `SWARM WORKTREES`, Diff Banner verificado com `Merge to Main` / `Request Fix`, script `scripts/apply-zed-integration.ps1` e validação E2E).

Veja a especificação completa em [docs/IMPLEMENTATION_PLAN.md](docs/IMPLEMENTATION_PLAN.md) e o guia de integração do fork do Zed em [docs/ZED_FORK_INTEGRATION.md](docs/ZED_FORK_INTEGRATION.md).
