# Plano de Implementação: Swarm IDE (Fork do Zed em 100% Rust + GPUI)

## Objetivo

Construir a **Swarm IDE**, um fork direto do **Zed (`zed-industries/zed`)** em **100% Rust + GPUI** (zero Electron, renderização nativa em GPU a 120fps), focado em uma experiência **Agent-First** onde o desenvolvedor orquestra um enxame de agentes exibidos em **Organogramas Interativos em Tempo Real**.

O motor segue fielmente o **Protocolo Swarm**: um `Coordinator` que apenas planeja, delega e julga (sem editar código), `Workers` isolados em Git Worktrees (`workspace:"share"`/`"branch"`), `Helpers` sub-delegados, `Verifiers` dedicados à revisão, **Shared Message Board** com `@mentions`, `#canais` e `swarm_wait` (custo zero enquanto `waiting`), além de alternância instantânea para o editor completo do Zed pelo botão **`Open IDE`**.

---

## Demo Visual da Swarm IDE v2 (100% Rust + GPUI + Recursos Avançados)

![Tela 1 — Hero Launch Screen: Swarm Blueprints em 1 clique (Feature Squad, Bug Hunter, Security Audit), Budget Cap FinOps, Auto-Fallback e Microfone Voice-to-Coordinator](assets/01-hero-blueprints.jpg)

![Tela 2 — Swarm Command Center: Organograma Vivo com @narrator, @monitor, Canais (#parser e #ui), MCP por nó, Auto-Fallback 429, FinOps ($0.18/$2.00) e barra de Time-Travel Replay](assets/02-organogram-command-center.jpg)

![Tela 3 — Agent Inspector Drawer: FinOps + cadeia de Auto-Fallback, toggles de permissão MCP por nó (fs, git, postgres, playwright), timeline de tools e diff Rust](assets/03-agent-inspector.jpg)

![Tela 4 — Modo Open IDE (Zed Fork Rust + GPUI 120fps): SWARM WORKTREES, Diff Rust lado a lado com custo e verificação do @verifier-1, Merge to Main e retorno rápido para Swarm View](assets/04-open-ide-mode.jpg)

---

## Decisões Arquiteturais & Ambiente Detectado

> [!IMPORTANT]
> **Stack 100% Rust (Zero Electron):**
> - **Base:** Fork do `zed-industries/zed` (Cargo Workspace nativo em Rust + GPUI em DirectX 11 / Vulkan no Windows).
> - **Motor Swarm (`crates/swarm_engine`):** Crate Rust assíncrona (`tokio`, `rusqlite`, `reqwest`, `serde_json`, `ignore`/ripgrep) com **Multi-LLM BYOK** (Gemini, Claude, OpenAI e Ollama local).
> - **UI Agent-First & Organograma (`crates/swarm_ui`):** Views nativas em **GPUI** (`canvas()` para curvas Bézier, setas animadas de `@mention` e dot-grid + cards interativos GPUI com pan/zoom a 120fps).
> - **Escopo Completo (v1 + Recursos Avançados):**
  - Shell Agent-First + Organograma vivo + Motor Swarm completo (`Coordinator`, `Workers`, `Verifiers`, `Helpers`, Message Board, `swarm_wait`, `fork`, Git Worktrees) + Toggle instantâneo **`Open IDE`**.
  - **Narrator & Stall Monitor nativos** (`@narrator` + `@monitor`).
  - **FinOps em tempo real + Auto-Fallback de modelo** (HTTP 429 / teto de custo → modelo reserva mantendo o histórico).
  - **Time-Travel / Replay do Organograma** (timeline scrubber sobre os `#seq` do SQLite).
  - **MCP nativo com permissões granulares por nó** (cada agente acessa apenas os servidores MCP atribuídos ao seu papel).
  - **Swarm Blueprints** (organogramas pré-configurados em 1 clique na tela inicial + templates customizados).
  - **Voice-to-Coordinator** (captura de áudio nativa em Rust com transcrição local via `whisper-rs` ou API direto para o `@coordinator`).

> [!WARNING]
> **Checagem do ambiente Windows atual:**
> - `rustc 1.100.0` e `cargo 1.100.0`: **Instalados**
> - `git 2.55.0`: **Instalado**
> - `cmake` / `clang`: **Não encontrados no PATH** (para compilar o fork completo do Zed no Windows são necessários Visual Studio Build Tools 2022 com C++ & Windows SDK e `cmake` para algumas dependências C/C++ nativas).
> - **Estratégia inteligente:** Começaremos construindo e validando `crates/swarm_engine` (100% Rust puro, compila e testa em segundos com seu `cargo` atual) em paralelo à preparação do toolchain C++/CMake para compilar o fork completo do Zed.

---

## Arquitetura Geral (100% Rust / Cargo Workspace)

```mermaid
flowchart TB
    subgraph ZedApp["Swarm IDE — Binário Nativo Único (Rust + GPUI)"]
        subgraph UI["Camada GPUI (GPU 120fps)"]
            Mode["WorkspaceMode Toggle<br/>AgentFirst <-> Ide"]
            TitleBar["TitleBar Customizada<br/>('Open IDE' / '<- Swarm View')"]
            Shell["crates/swarm_ui::SwarmShellView"]
            Org["OrganogramCanvas<br/>(GPUI canvas() + Layout Hierárquico)"]
            BoardUI["MessageBoardPanel<br/>(main, #canais, #seq, @mentions)"]
            Inspector["AgentInspectorDrawer<br/>(Tools, Diff, Switch Model, Kill)"]
            ZedEditor["Zed Core Workspace<br/>(Editor, MultiBuffer Diff, Terminal)"]
        end

        subgraph Engine["crates/swarm_engine (Tokio Async Runtime)"]
            Orch["SwarmOrchestrator<br/>(State Machine + 4 Swarm Tools)"]
            BoardDB["MessageBoard Store<br/>(SQLite + tokio::sync::broadcast)"]
            LLM["Multi-LLM Router (reqwest)<br/>Gemini | Claude | OpenAI | Ollama"]
            Worktree["WorktreeManager<br/>(git worktree: inherit | share | branch)"]
            Tools["Scoped Tool Runner<br/>(fs, ripgrep/ignore, shell por worktree)"]
        end
    end

    Mode --> Shell
    Mode --> ZedEditor
    TitleBar --> Mode
    Shell --> Org
    Shell --> BoardUI
    Org --> Inspector
    Inspector -. "Abrir Diff no MultiBuffer / Terminal" .-> ZedEditor

    Shell <-->|"GPUI Entity / Async Channel"| Orch
    Orch <--> BoardDB
    Orch <--> LLM
    Orch <--> Worktree
    Orch <--> Tools
```

---

## Mudanças Propostas

> [!NOTE]
> Diretório do projeto: `C:\Users\marlo\.gemini\antigravity\scratch\swarm-ide` (contendo o fork do `zed-industries/zed` e nossas crates `crates/swarm_engine` e `crates/swarm_ui`).

### 1. Motor Swarm em Rust (`crates/swarm_engine`)

Crate independente no Cargo workspace do fork, 100% testável via `cargo test -p swarm_engine`.

#### [NEW] `crates/swarm_engine/Cargo.toml`
- Dependências principais: `tokio`, `rusqlite` (com feature `bundled` para não exigir SQLite externo no Windows), `reqwest` (streaming SSE), `serde`, `serde_json`, `uuid`, `chrono`, `ignore` (busca rápida estilo ripgrep), `thiserror`, `tracing`.

#### [NEW] `crates/swarm_engine/src/models.rs`
- Estruturas centrais do protocolo Swarm:
  - `SwarmSession`, `AgentNode`, `AgentKind` (`Coordinator`, `Worker`, `Verifier`, `Helper`, `Narrator`, `Monitor`), `AgentState` (`Waiting`, `Working`, `Stopped`, `Killed`).
  - `WorkspaceMode` (`Inherit`, `Share`, `Branch`), `QuotaStatus` (`Ok`, `Low`, `Exhausted`).
  - `Channel`, `BoardMessage` (`seq: u64`, `channel`, `author`, `text`, `mentions`, `channel_mentions`, `is_done`, `timestamp`).
  - `SwarmEvent` (enum enviado em tempo real para o GPUI atualizar nós, arestas de `@mention`, contadores de tokens e status).

#### [NEW] `crates/swarm_engine/src/board.rs`
- **Message Board persistente em SQLite** com `seq` monotônico imutável (`#1`, `#2`, `#3`...).
- Parser de endereçamento fiel ao protocolo:
  - `@name` (agente único ou grupo numerado `<name>-1..k`), `@all` (broadcast), `@#channel` (acorda todos do canal; recusa `@#main`).
  - Detecção de `[done]` após `@mention` e referências `#seq`.
- **Zero-Polling `swarm_wait`:** usa `tokio::sync::broadcast` + `Notify`. Agentes em estado `Waiting` ficam suspensos em uma `Future` com 0% CPU e 0 tokens até receberem um evento compatível com `since` e `mentions_only`.

#### [NEW] `crates/swarm_engine/src/worktree.rs`
- `WorktreeManager` usando `tokio::process::Command("git")`:
  - `WorkspaceMode::Inherit`: opera no diretório raiz (leitores e `Verifiers`).
  - `WorkspaceMode::Share`: executa `git worktree add -b swarm/<session>/<agent> .swarm-worktrees/<session>/<agent> HEAD`.
  - `WorkspaceMode::Branch`: `git clone --local` para isolamento completo de `target/` ou builds pesados.
  - `diff_summary(agent)` (retorna `+added -removed` e lista de arquivos para o card do organograma e Inspector) e `merge_to_main(agent)`.
  - Proteção no `kill`: impede apagar worktree com commits não integrados sem confirmação.

#### [NEW] `crates/swarm_engine/src/llm.rs`
- **Multi-LLM BYOK** unificado via `reqwest` (trait `LlmProvider` com tool calling e streaming):
  - `GeminiProvider` (Google AI Studio API)
  - `AnthropicProvider` (Claude Messages API)
  - `OpenAiCompatibleProvider` (OpenAI, OpenRouter, DeepSeek)
  - `OllamaProvider` (`http://localhost:11434`)
- Detecção nativa de **HTTP 429 / Quota Exhausted**: pausa o turno sem perder o histórico, atualiza `quota_status = Exhausted` e dispara alerta no nó do organograma para hot-swap (`swarm model`).

#### [NEW] `crates/swarm_engine/src/orchestrator.rs`
- Implementa o loop de agentes e as **4 ferramentas do protocolo Swarm**:
  - `swarm` (`status`, `models`, `add` com `name`/`brief`/`model`/`workspace`/`fork`/`n`/`tasks`/`channels`, `model`, `kill`, `title`, `channel`).
  - `post_message`, `read_board`, `swarm_wait`.
- **Isolamento de permissões:**
  - `Coordinator` recebe apenas leitura + as 4 ferramentas Swarm (nunca edita código diretamente).
  - `Workers` recebem `read_file`, `write_file`, `edit_file`, `list_dir`, `search_files`, `run_command` confinados ao seu `worktree_path`, além de poderem spawnar/gerenciar seus próprios `Helpers`.
  - `fork` clona o `Vec<ChatMessage>` do membro origem para iniciar com contexto quente.

#### [NEW] `crates/swarm_engine/src/governance.rs` (`@narrator`, `@monitor` & FinOps)
- **`@narrator` nativo:** observa o stream de eventos do board (sem postar no board) e mantém um resumo executivo estruturado em tempo real (`OverviewState`: objetivo, grupos de trabalho, progresso % e últimas entregas).
- **`@monitor` nativo (Stall Watchdog):** timer assíncrono em `tokio::time::sleep` que detecta quando todos os agentes ficam parados sem `[done]` e injeta automaticamente `@coordinator [stall]` indicando os `#seq` travados.
- **FinOps & Auto-Fallback:** tabela de preços por modelo (input/output tokens), cálculo de custo em tempo real por nó e teto configurável por sessão (`session_budget_usd`). Ao detectar HTTP 429 ou limite atingido, executa automaticamente `switch_model()` usando a cadeia de fallback configurada (ex: `Claude Sonnet → Gemini Pro → Ollama local`) sem perder o histórico.

#### [NEW] `crates/swarm_engine/src/blueprints.rs` (Swarm Blueprints)
- Carrega e salva organogramas pré-montados em TOML/JSON (`~/.swarm-ide/blueprints/`), já embarcando 3 presets oficiais:
  1. **Feature Squad:** `Coordinator` + canais `#backend` / `#frontend` + 2 `Workers` (`share`) + 1 `Verifier` (`inherit`).
  2. **Bug Hunter:** `Coordinator` + 1 `Investigator` (`inherit`) + 2 `Fixers` (`share`) + 1 `Verifier`.
  3. **Security & Code Audit:** `Coordinator` + `RedTeam` + `BlueTeam` + `Auditor` (todos `inherit`).

#### [NEW] `crates/swarm_engine/src/mcp.rs` (MCP Nativo com Escopo por Nó)
- Cliente **Model Context Protocol (MCP)** em Rust suportando transporte `stdio` e `SSE/HTTP`.
- Cada `AgentNode` declara `allowed_mcps: Vec<String>` (ex: `["postgres"]` no `@db-worker`, `["playwright"]` no `@verifier-1`, `[]` no `@parser`), garantindo princípio do menor privilégio e exibindo badges dos MCPs ativos no card do nó.

#### [NEW] `crates/swarm_engine/src/replay.rs` (Time-Travel / Replay)
- Reconstrói o estado completo do grafo (`SwarmSnapshot`) em qualquer `#seq` histórico a partir do log append-only do SQLite (`events` + `messages`), permitindo navegar pela linha do tempo sem afetar a sessão ao vivo.

#### [NEW] `crates/swarm_engine/src/voice.rs` (Voice-to-Coordinator)
- Captura de áudio nativa em Rust (`cpal`) acionada pelo botão de microfone na prompt bar, com transcrição plugável: **local** (`whisper-rs`, 100% offline) ou **nuvem** (OpenAI Whisper / Gemini Audio API), enviando o texto transcrito direto para o `@coordinator`.

---

### 2. Interface Agent-First & Organograma em GPUI (`crates/swarm_ui`)

#### [NEW] `crates/swarm_ui/src/layout_engine.rs`
- Algoritmo determinístico em Rust de layout hierárquico (Sugiyama simplificado) que posiciona:
  - Nível 0: `Coordinator` no topo central (com nós de governança `@narrator` e `@monitor` ancorados nas laterais do topo).
  - Nível 1: Caixas agrupadoras de Canais (`#parser`, `#ui`) quando ativos.
  - Nível 2: `Workers` e `Verifiers`.
  - Nível 3: `Helpers` abaixo do Worker que os criou.
- Recalcula coordenadas suavemente sempre que um agente é adicionado (`swarm add`) ou filtrado por canal.

#### [NEW] `crates/swarm_ui/src/organogram_view.rs`
- Canvas interativo em **GPUI** (`canvas()` + elementos posicionados):
  - Fundo escuro `#0A0A0C` com dot-grid renderizado via `paint_quad`.
  - **Arestas Sólidas** (curvas Bézier via `PathBuilder`) para hierarquia de criação.
  - **Arestas Tracejadas Animadas** em ciano quando há `@mention` recente no board, exibindo o pill `@verifier-1 check #12`.
  - **Cards de Nó:** ícone de papel, `@nome`, badge pulsando (`working`/`waiting`/`stopped`/`killed`), modelo ativo, custo FinOps (`$0.04 · 18k tok`), pills de **MCPs ativos**, pill do worktree (`share: swarm/parser`) e linha da tool em execução.
  - **Barra de Time-Travel / Replay:** slider no rodapé do canvas (`#1 ────●──── #42 [Live]`) para rebobinar e inspecionar visualmente toda a evolução do enxame.
  - Pan (arrastar fundo), Zoom (`Ctrl + Scroll` / controles `+ - 100%`) e seleção de nó com brilho azul elétrico.

#### [NEW] `crates/swarm_ui/src/board_panel.rs` & `inspector_drawer.rs`
- **MessageBoardPanel:** feed cronológico (`#11`, `#12`, `#13`), badges `[done]`, filtros por canal, aba **Overview** alimentada pelo `@narrator` e destaque de `@mentions`.
- **AgentInspectorDrawer:** painel lateral ao clicar em qualquer nó com `Open Diff in IDE`, `Terminal`, `Switch Model`, `MCPs`, `Kill`, timeline de ferramentas executadas e preview de diff com syntax highlighting.

#### [NEW] `crates/swarm_ui/src/shell_view.rs`
- Gerencia os dois estados do modo `AgentFirst`:
  - **Hero View:** tela minimalista escura (*"Hey Marlon, what should we build today?"*), chips de **Swarm Blueprints** (1 clique) e prompt bar inferior com seletor de projeto, modelo, teto FinOps e botão de **Microfone (Voice-to-Coordinator)**.
  - **Swarm Command Center:** Organograma (70%) + Message Board / Overview / Inspector (30%) + barra inferior direta para `@coordinator` com microfone.

---

### 3. Integração no Core do Zed Fork

#### [MODIFY] `Cargo.toml` (raiz do fork do Zed)
- Registrar `crates/swarm_engine` e `crates/swarm_ui` nos `members` do workspace.

#### [MODIFY] `crates/workspace/src/workspace.rs`
- Adicionar `pub enum WorkbenchMode { AgentFirst, Ide }` (padrão `AgentFirst`).
- Alternar renderização entre `SwarmShellView` e os painéis tradicionais do `Workspace` sem destruir buffers, terminais ou sessões do Swarm.
- Registrar ações globais `swarm::ToggleWorkbenchMode` (`Ctrl+Shift+I`), `swarm::OpenAgentDiff` e `swarm::OpenAgentTerminal`.

#### [MODIFY] `crates/title_bar/src/title_bar.rs`
- Exibir na barra superior:
  - Modo `AgentFirst`: logo Swarm, título do swarm, pills de canal, contador `3 working · 2 waiting`, custo da sessão (`$0.18 / $2.00`) e botão **`Open IDE`**.
  - Modo `Ide`: botão pill **`← Swarm View (3 working)`** para voltar instantaneamente ao organograma.

#### [MODIFY] `crates/git_ui/src/git_panel.rs` (ou novo `SwarmWorktreesSection`)
- Adicionar a seção **`SWARM WORKTREES`** na sidebar do modo `Open IDE` listando cada branch `swarm/<agent> (+3 -1)` e exibindo o banner flutuante `Worktree: @parser · Verified by @verifier-1 · [Merge to Main] [Request Fix]` acima do diff.

---

## Roadmap de Execução (Fases)

1. **Fase 1 — Motor Swarm 100% Rust (`crates/swarm_engine`):**
   - Criar o projeto em `C:\Users\marlo\.gemini\antigravity\scratch\swarm-ide` e implementar o `swarm_engine` completo: SQLite Board + Time-Travel Replay, `swarm_wait`, `WorktreeManager`, Multi-LLM BYOK + FinOps/Auto-Fallback, `SwarmOrchestrator`, `@narrator` / `@monitor` e `Swarm Blueprints`.
   - Validar 100% da lógica com `cargo test` (usando seu `rustc 1.100` já instalado).
2. **Fase 2 — Fork do Zed, MCP Nativo & Voice-to-Coordinator:**
   - Clonar `zed-industries/zed` (shallow clone), verificar/instalar pré-requisitos nativos no Windows (`cmake` / VS Build Tools) e confirmar `cargo build`.
   - Implementar `mcp.rs` (cliente MCP com escopo por nó) e `voice.rs` (captura de áudio + transcrição).
3. **Fase 3 — Shell Agent-First & Organograma GPUI (`crates/swarm_ui`):**
   - Construir `SwarmShellView` (Hero com Blueprints + Microfone), `OrganogramCanvas` (120fps + `@narrator`/`@monitor` + badges FinOps/MCP + barra Time-Travel), `MessageBoardPanel` e `AgentInspectorDrawer`.
4. **Fase 4 — Toggle `Open IDE` & Integração Profunda com Diff/Worktrees:**
   - Ligar `WorkspaceMode`, `TitleBar`, `SWARM WORKTREES` na sidebar e o banner `Merge to Main` no diff nativo do Zed + validação E2E completa.

---

## Plano de Verificação

### Testes Automatizados (Rust)
```powershell
# 1. Testes unitários e de integração do motor Swarm (Board, @mentions, canais, swarm_wait, fork, kill, quota 429)
cargo test -p swarm_engine

# 2. Testes de isolamento com Git Worktrees em repositório temporário
cargo test -p swarm_engine worktree

# 3. Verificação de compilação da UI GPUI e do workspace completo
cargo check -p swarm_ui
cargo build --bin zed
```

### Verificação Manual (E2E na Swarm IDE)
1. Abrir o binário nativo da **Swarm IDE** e validar abertura instantânea (< 1s) na tela escura Agent-First com botão **`Open IDE`**.
2. Testar o toggle **`Open IDE` ↔ `← Swarm View`** verificando preservação de estado.
3. Executar uma tarefa real multi-arquivo com 1 `Coordinator`, 2 `Workers` (`workspace:"share"`) e 1 `Verifier`:
   - Confirmar criação dos nós em tempo real no Organograma GPUI e animação da seta `@verifier-1 check #seq`.
   - Clicar em `@parser`, abrir o Inspector, clicar em **`Open Diff in IDE`** e validar o diff lado a lado + **`Merge to Main`**.
   - Simular erro 429 em um worker, usar **`Switch Model`** no Inspector e confirmar retomada sem perda de contexto.
