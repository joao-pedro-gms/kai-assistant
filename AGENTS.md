# kAI Assistant — guia do agente

Rust workspace (16 crates). Agente de IA local-first: daemon central + clientes finos (CLI/TUI/GUI) via Unix socket. Termos do domínio em `GLOSSARY.md` (Sessão ≠ chat, Turno, Run ≠ Job).

## Comandos (ordem do CI, pare no 1º erro)

Gate completo: `bash scripts/check.sh` — fonte única do CI local (fmt, clippy, testes, frontend (`npm ci`/`test`/`build` + frescor do `dist` versionado), build release, sintaxe shell, release-source e YAML; respeita `CARGO_BUILD_JOBS` do ambiente).

Focado: `cargo test -p <crate> --locked [nome_do_teste]`. GUI: `cargo test -p kai-gui --locked` cobre só os testes Rust do backend Tauri (bridge/prefs/sons — não abre janela); os testes de UI do frontend são vitest/tsc em `crates/kai-gui/frontend` (`npm test` / `npm run build`), também sem janela.

**Antes de build/teste pesado:** rode `openchamber-heavy wait "<rótulo>"` na sessão e só então o comando com o ticket admitido. Sem isso, a máquina trava — build do workspace concorre com outras sessões.

Rodar sem chave de API: o 1º `kai` cria config com provedor `mock` (offline) — conversa, aprovação e auditoria exercitáveis. `./target/release/kai daemon start|doctor|run "olá"`.

## Arquitetura — invariantes (quebrar = regressão)

- **Clientes só falam protocolo.** `kai-cli`/`kai-tui` dependem apenas de `kai-protocol`, `kai-client`, `kai-widgets` (+`kai-motion` na TUI); o Rust do `kai-gui`, só de `kai-protocol`/`kai-client` (+ Tauri/plugins), expondo comandos Tauri ao frontend, que não importa crate de domínio. Nunca `kai-store`/`kai-core`/adaptadores. Só `kai-daemon` abre o SQLite.
- **`kai-core` não faz I/O** (sem disco/rede/relógio): efeitos entram por portas — trait `TurnHost` + `Registry` de provedores. Testar o loop com fakes, sem daemon.
- **Fluxo:** `kai-daemon/src/server.rs::dispatch` (método) → `run.rs::spawn_run`/`RunHost` (thread, 1 run/sessão) → `kai-core::run_turn` → cada tool call vira Ação → `kai-policy` classifica **antes** de executar → executa → evento com `seq` persistido (replay por `last_seq`).
- **Política fail-closed:** `Allow|Ask|Deny`; timeout de aprovação = negar. Perfil `job`: Ask vira Deny (nunca escala privilégio por ausência). Segredo em `secret://nome` (Secret Service) ou `env://VAR` opt-in — nunca texto puro em config/log/erro.
- **Shell MVP não é sandbox** (ADR-0009): mesmo usuário, cwd no workspace, env allowlist, timeout. Não prometer isolamento.
- **Verdade dividida:** SQLite (`kai-store`, WAL) = operacional; arquivos MD/YAML do usuário = conhecimento. Daemon nunca reescreve arquivo do usuário; `kai-memory` só indexa (FTS5/BM25).
- **Protocolo aditivo:** framing u32 LE + JSON (`kai-protocol`), `PROTOCOL_VERSION=1`, teto 16 MiB/frame. Método novo entra em `methods::ALL` + handler em `server.rs`.
- **GUI Tauri v2 + React 19/TS** (ADR-0018, substitui o ADR-0016/Slint): o Rust do `kai-gui` fala só `kai-client`/`kai-protocol` e expõe comandos Tauri; o frontend (`crates/kai-gui/frontend/src`) não importa crate de domínio. `frontend/dist` é **versionado** — regenerar a cada mudança de frontend (`npm run build`); o `build.rs` da GUI só invoca `tauri-build` para embutir os assets. Testes de UI: vitest/tsc no frontend, sem janela. Não bumpar o Tauri sem ADR.

## Convenções

- Identificadores em inglês; comentários, strings de UX e nomes de teste em português. Edição `.rs` roda `rustfmt --edition 2021` (hook).
- **Nunca editar à mão:** `Cargo.lock`, `target/` (hook bloqueia). Deps novas vão no `[workspace.dependencies]` da raiz.
- Widgets declarativos do modelo (`kai-widgets`) nunca aprovam ações.
- Paths XDG: `$XDG_RUNTIME_DIR/kai/daemon.sock`; overrides `KAI_CONFIG`, `KAI_CONFIG_DIR`, `KAI_DATA_DIR` (ver `kai-client::paths`).

## Extras do repo

- `.claude/skills/check` = este pipeline do CI; `.claude/agents/security-reviewer` (policy/tools/mcp/daemon/providers), `test-writer` (padrão e2e).
- **Hermes (sessões aqui):** skill `kai-assistant-dev` (instalada) resume estas regras; MCP Context7 ativo no Hermes (`mcp_servers.context7` em `~/.hermes/config.yaml`, espelha o `.mcp.json`); GitHub via `gh` autenticado. Skills úteis já instaladas: `slint`, `github`, `test-driven-development`, `systematic-debugging`, `requesting-code-review`, `simplify-code`, `spike`, `codebase-inspection`, `dogfood`. `security-best-practices` está instalada, mas o gatilho dela cobre Python/JS/Go — em Rust prevalece `.claude/agents/security-reviewer`. **Disciplina Hermes:** não encerrar turno com resumo de status havendo pendência contornável; seguir com tool calls até verificar no artefato real ou até bloqueio genuíno que exija decisão do usuário.
- Testes e2e do daemon sobem servidor real: socket + SQLite temporários + provedor mock (`crates/kai-daemon/tests/e2e*.rs`). Sem rede/serviço externo.
- Docs: `SPEC.md` (requisitos), `ARCHITECTURE.md` (desenho), `docs/adr/` (decisões — ler antes de mudar uma). **Drift conhecido:** ADR-0014 (egui) e ADR-0016 (Slint/Liquid Glass) foram supersedidos pelo ADR-0018 (Tauri v2 + React 19, novo-brutalista; `kai-motion` segue só na TUI); `kai-ipc` não existe (é `kai-protocol` + `server.rs`). Em conflito, ganha o código/config.

## Graphify

Knowledge graph do repo em `graphify-out/` (gitignored, regenerável). Para perguntas estruturais, consulte o grafo **antes** de varrer arquivos:

```bash
graphify query "<pergunta>" --budget 1500   # BFS focado
graphify path "A" "B"                        # caminho mais curto
graphify explain "Símbolo"
graphify update .                            # re-extrai código (sem LLM) após mudanças estruturais
```

Skill `/graphify` instalada (OpenCode + Claude). Reinstalar: `uv tool install graphifyy && graphify install --platform opencode|claude`.

## graphify

This project has a knowledge graph at graphify-out/ with god nodes, community structure, and cross-file relationships.

When the user types `/graphify`, use the installed graphify skill or instructions before doing anything else.

Rules:
- When graphify-out/graph.json exists, use the graph before your first grep, search or source-file read for a codebase question, and put this rule in every subagent prompt that explores code. For a precise structural lookup, run a terse `file:line` command — `graphify def NAME`, `graphify callers NAME` / `graphify callees NAME` (add `--depth 3` for callers of callers), `graphify chain FROM TO`, `graphify importers FILE`, `graphify tests NAME`, or `graphify outline FILE`; `callers` already cross-checks with rg, so do not grep again to confirm. Use `graphify query "<question>"` for a broad question about how a feature spans files. Read raw files only for the lines these commands point to. Use `graphify path "<A>" "<B>"` for relationships and `graphify explain "<concept>"` for focused concepts. When the answer is under a Markdown heading, `graphify section "<heading>"` prints that section's text, so the .md need not be opened. These return a scoped subgraph, usually much smaller than GRAPH_REPORT.md or raw grep output.
- Dirty graphify-out/ files are expected after hooks or incremental updates; dirty graph files are not a reason to skip graphify. Only skip graphify if the task is about stale or incorrect graph output, or the user explicitly says not to use it.
- If graphify-out/wiki/index.md exists, use it for broad navigation instead of raw source browsing.
- Read graphify-out/GRAPH_REPORT.md only for broad architecture review or when query/path/explain do not surface enough context.
- After modifying code, run `graphify update .` to keep the graph current (AST-only, no API cost).
- A committed graphify-out/graph.json is rewritten whole on every build, so a large diff to it in a pull request is expected. Do not flag it as churn or suggest skipping the graph rebuild or its hooks.
