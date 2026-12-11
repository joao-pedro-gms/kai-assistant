# Arquitetura — kAI Assistant

Desenho consolidado da sabatina (`SABATINA.md`); requisitos em `SPEC.md`. Decisões com ADR são marcadas 🔒 e vivem em `docs/adr/`.

## 1. Visão de componentes

Um daemon (`kai-daemon`, `systemd --user`) concentra núcleo do agente, estado, política e integrações. GUI, TUI e CLI são clientes finos intercambiáveis sobre o mesmo protocolo. Subprocessos externos só onde a fronteira de confiança exige (servidores MCP stdio, builds de Extensão, e no hardening, shell via bubblewrap).

```mermaid
flowchart LR
    subgraph Clientes["Clientes (processos separados)"]
        GUI["kai-gui<br/>Tauri v2 + React 19/TS<br/>frontend/dist embutido"]
        TUI["kai-tui<br/>ratatui · kai-motion"]
        CLI["kai<br/>clap · --json"]
        WIDGETS["kai-widgets<br/>vocabulário fechado · SVG"]
        EXT["Cliente MCP externo<br/>(editor/agente)"]
    end
    subgraph Daemon["kai-daemon (systemd --user)"]
        IPC["kai-protocol + server.rs<br/>UDS + JSON-RPC<br/>lease · replay por seq"]
        CORE["kai-core<br/>sessões · loop do agente<br/>rota · compactação"]
        POL["kai-policy<br/>classificar · aprovar<br/>auditoria"]
        PROV["kai-providers<br/>OpenAI-compat · Anthropic<br/>Gemini · Ollama"]
        TOOLS["kai-tools<br/>fs · shell · http embutidos"]
        STORE[("kai-store<br/>SQLite WAL<br/>sessões · jobs · audit")]
        MEM["kai-memory<br/>arquivos · watcher<br/>chunks · FTS5 · skills"]
        MCP["kai-mcp<br/>cliente stdio/HTTP<br/>servidor próprio"]
        SEC["segredos (função)<br/>secret-tool → Secret Service"]
        JOBS["scheduler<br/>timers · watchers · fila"]
    end
    subgraph Mundo["Fora do daemon"]
        P["Provedores / modelos locais"]
        SRV["Servidores MCP<br/>externos (stdio/HTTP)"]
        DBUS["D-Bus da sessão<br/>segredos · notificações<br/>portal · tray"]
        WASM["kai-ext (Fase 7)<br/>Wasmtime + WIT"]
    end
    TUI --> WIDGETS
    CLI --> WIDGETS
    GUI --> IPC
    TUI --> IPC
    CLI --> IPC
    EXT --> MCP
    IPC --> CORE
    CORE --> POL
    CORE --> PROV
    CORE --> TOOLS
    CORE --> MCP
    CORE --> MEM
    CORE --> WASM
    POL --> STORE
    STORE --- CORE
    MEM --> STORE
    JOBS --> CORE
    PROV --> P
    MCP --> SRV
    SEC --> DBUS
    Daemon -.-> DBUS
    GUI -.-> DBUS
```

### Regras de dependência
- Clientes (`kai`, `kai-tui`) dependem **só** de `kai-protocol`, `kai-client` e `kai-widgets` (mais `kai-motion` apenas em `kai-tui`) + preferências locais mínimas. O Rust do `kai-gui` depende só de `kai-protocol`/`kai-client` (+ Tauri/plugins) e expõe comandos Tauri; o frontend React (`crates/kai-gui/frontend/src`) só chama esses comandos, não importa crate de domínio e parseia/renderiza localmente os blocos `kai-widget`. Nunca de `kai-store`, `kai-core` ou dos adaptadores.
- `kai-core` não fala com provedor, disco ou rede diretamente: recebe portas (`trait`s) implementadas por `kai-providers`, `kai-tools`, `kai-store`, `kai-memory`, `kai-mcp`. Núcleo testável com fakes, sem rede e sem relógio real.
- `kai-store` é o único dono do arquivo SQLite (writer único); clientes jamais o abrem.

## 2. Layout do Cargo workspace (proposto; nenhum código criado nesta etapa)

```
Cargo.toml                    # workspace (resolver 2)
Cargo.lock                    # builds reproduzíveis (--locked)
crates/
  kai-protocol/               # frames + DTOs + ToolSpec (sem runtime)
  kai-client/                 # cliente IPC bloqueante (respostas + eventos); paths XDG
  kai-store/                  # SQLite (rusqlite bundled, WAL), migrações, FTS5, auditoria, fila
  kai-policy/                 # classificação 3-vias, regras, escopos lembrados, perfis
  kai-providers/              # IR canônica, adaptadores OpenAI-compat/Anthropic/mock, router
  kai-tools/                  # fs/shell/http/memória, confinamento, limites
  kai-memory/                 # chunking Markdown, hashes, Skills (front matter YAML)
  kai-core/                   # loop do agente (portas via TurnHost), compactação, orçamento
  kai-mcp/                    # fachada MCP: cliente stdio supervisionado + servidor stdio
  kai-daemon/                 # lib (app, run, server) + bin `kai-daemon`
  kai-cli/                    # bin `kai` (chat, run, send, jobs, memory, doctor, mcp-serve, tui)
  kai-tui/                    # lib ratatui consumida por `kai tui` (animada, responsiva)
  kai-motion/                 # easing + Motion por ocasião + MotionPrefs (TUI)
  kai-tokens/                 # Ponytail + bridge RTK + Headroom (nativo/externo) + CCR
  kai-widgets/                # blocos declarativos (linha/barra/pizza/tabela/métrica/escolhas/botões), SVG e texto simples
  kai-gui/                    # bin `kai-gui` (Tauri v2 + React 19/TS/Vite; ver ADR-0018)
                              #   src/ Rust (main/bridge/local/prefs/audio/sound: só kai-client/kai-protocol + comandos Tauri)
                              #   frontend/ React/TS (dist/ versionado e embutido pelo Tauri)
docs/adr/                     # ADRs 0001–0020
examples/config.yaml          # configuração comentada
packaging/                    # PKGBUILD, unit systemd, .desktop, ícone, make-source.sh

# Planejado, ainda não criado:
#   kai-secrets  (hoje: resolução secret:// dentro do daemon via secret-tool)
#   kai-ext      (host Wasmtime/WIT — Fase 7)
#   kai-desktop  (adaptador de tema/notificações — junto da GUI)
```
Fronteiras duras: `kai-core` sem I/O (portas por trait, testado com provedor/host falsos); `kai-protocol` sem dependências de runtime; nenhum binário importa `kai-store` exceto `kai-daemon`. `kai-daemon` é lib + bin: os testes de integração sobem o servidor real com socket e banco temporários.

## 3. IPC daemon↔clientes 🔒 ADR-0001

- Transporte: Unix Domain Socket `$XDG_RUNTIME_DIR/kai/daemon.sock`; diretório 0700; UID conferido por `SO_PEERCRED` (≠ UID do daemon ⇒ recusado).
- Enquadramento: u32 LE de comprimento + JSON (serde). Mensagens JSON-RPC 2.0 dirigidas por `kai-protocol`; handshake com `protocolVersion` e capacidades; evolução só aditiva.
- Padrões: request/response para comandos; **notificações server→client** para eventos de Sessão/Run/Aprovação; envio de turno retorna `run_id` e o resto é evento.
- Concorrência: eventos com `seq` monotônico por Sessão; cliente reconecta com `last_seq` e recebe replay do log persistido. Lease de direção por Sessão com heartbeat; observadores recebem tudo, dirigem nada. Aprovações idempotentes por `action_id` (primeiro-vence).
- Backpressure: canal limitado por conexão; cliente lento é desconectado com evento de retomada, nunca trava o produtor (streaming de modelo escreve primeiro no store/event-log).
- Limites: tamanho máximo de mensagem e de lote de replay negociados; payloads grandes (artefatos de tool) trafegam como referência, não inline.

Métodos em `kai-protocol` (`methods::ALL`):
- Sessões, eventos e execuções: `session.create/list/get/send/cancel/rename/take_control/ask`, `events.subscribe` (stream de notificações), `run.get`.
- Aprovações e auditoria: `approval.list/decide`, `audit.list`.
- Jobs e memória: `job.list/add/cancel`, `memory.index/search`.
- Provedores, ferramentas e roteamento: `provider.list/presets/test/models`, `tool.list`, `routing.explain`, `files.search`. Projetos por pasta (ADR-0019): `project.list/add/use/show/remove`.
- Configuração e segredos (daemon valida, audita sem valores, grava 0600 + `.bak` e recarrega): `config.get`, `config.provider_upsert/provider_remove`, `config.policy_set/policy_preview`, `config.section_set`, `secret.set/delete/status`. O assistente de configuração (`setup.chat`, ADR-0020) lê um snapshot sem segredos e devolve propostas validadas; a GUI as aplica pelos RPCs acima, nunca por escrita direta.
- Mídia e tokens: `media.models/image/tts/transcribe/embed/describe/listen/decide/rerank`, `tokens.stats/retrieve/headroom_install/ponytail_install`.
- Daemon: `daemon.status`, `daemon.doctor`, `daemon.reload`, `daemon.shutdown`.

## 4. Loop do agente e provedores 🔒 ADR-0003

Loop por Run (ator da Sessão serializa um turno por vez):

```
Turno → montar contexto (resumo compactado + voltas recentes
        + memória/skills recuperadas, com orçamento)
      → Rota (regras sobre tipo de tarefa, privacidade, capacidades, teto)
      → tentativa no provedor (streaming normalizado)
      → tool calls? → cada uma vira Ação → Política:
             Permitir → executa e anexa ToolResult
             Perguntar → aguarda Aprovação (timeout = Negar) → idem
             Negar → ToolResult de erro para o modelo, segue o turno
      → texto final / teto de passos / teto de orçamento → persiste desfecho
```

- IR canônica de blocos (`Text`, `ToolCall`, `ToolResult`, `Thinking`, `Usage`, erro tipado) nas bordas; adaptadores traduzem provedor↔IR; núcleo nunca vê JSON de provedor.
- Adaptadores MVP: OpenAI-compatível genérico (OpenRouter/vLLM/llama.cpp-server), Anthropic, Gemini, Ollama — HTTP via `reqwest`, SSE parseado à mão, segredos resolvidos de `secret://` na borda.
- Fallback por classe de falha (§FR-M4): pré-token livre; pós-token só retomada; pós-Ação executada nunca. Circuit breaker por provedor; `Usage` normalizado por chamada.
- Compactação: contador de tokens (de modelo quando houver tokenizer disponível; estimador calibrado como fallback), gatilho ~70%, resumo persistido como bloco de sistema na Sessão, pares tool-call/result nunca separados, trechos fixados pelo usuário sobrevivem.

## 5. Política, auditoria e execução 🔒 ADR-0004, ADR-0009

- `kai-policy` classifica **antes** de executar; executores (`kai-tools`, MCP, WASM) só recebem Ações `Permitir` ou aprovadas. Ação nasce persistida (`action_id`, proposta, proveniência, classificação) **antes** da execução — base do anti-replay do fallback e da auditoria.
- Regras do usuário são ordenadas e específicas (comando exato/prefixo, glob de caminho, domínio, ferramenta namespaceada); defaults seguros da SPEC §6.1; `Negar` duro não é contornável por Aprovação.
- Perfis: `interactive` (Perguntar bloqueia aguardando humano) e `job` (Perguntar ⇒ Negar + item de revisão). Mesma máquina de regras, consequência diferente por perfil.
- Tools embutidas fs: canonicalização com resolução de symlink, confinamento de escrita ao Workspace, tetos de tamanho, hash pré/pós-escrita na auditoria.
- Shell MVP: execução direta como o mesmo usuário, cwd no Workspace, ambiente por allowlist, timeout, comando exato auditado. **Não é sandbox**; bubblewrap/Landlock entram na fase de hardening.

## 6. Memória e persistência 🔒 ADR-0005, ADR-0010

| Camada | Dono | Conteúdo | Escrita |
|---|---|---|---|
| SQLite (WAL, migrações numeradas) | `kai-store` (só o daemon) | sessões, turnos, runs, ações, aprovações, jobs/fila, auditoria, índice FTS5, manifesto de arquivos (path+sha256) | daemon, transações curtas |
| Arquivos MD/YAML (dirs XDG, Git do usuário) | usuário (e agente via Ação) | Memória de Longo Prazo, Skills, Política declarativa | usuário à mão; agente com CAS por hash |

- Sincronização arquivo→SQLite: watcher (`notify`) + manifesto de hashes; arquivo mudou ⇒ reindexa chunks (§) e atualiza manifesto. SQLite→arquivo não existe como fluxo automático (exportação de Sessão é ação explícita sob demanda).
- Chunking Markdown por headings/parágrafos (~500 tokens, overlap ~50); FTS5/BM25 ranqueia chunks e trechos de Sessão; top-k entra no contexto com citação `arquivo#seção`; teto de tokens de memória por turno configurável.
- Skills: carregadas/validadas no boot e por watcher; inválida ⇒ desabilitada com aviso; skill ativa injeta instrução+restrições e pode declarar tipo de tarefa para a Rota e ferramentas sugeridas (ainda governadas pela Política).
- Backup: cópia consistente do banco sob comando + exportação Markdown de Sessões/Memória; sem backup automático no MVP. Restore documentado (substituir arquivo com daemon parado).

## 7. MCP bidirecional 🔒 ADR-0006

- Fachada `kai-mcp` sobre o SDK (`rmcp` como candidato) — transporte/versão isolados; núcleo consome traits próprias (`McpClientPort`, `McpServerPort`).
- Cliente: supervisor por servidor stdio (ambiente allowlist, cwd Workspace, timeouts, stderr→log com teto, stdout validado como JSON-RPC, restart com backoff+disjuntor de crash-loop, ciclo de vida do daemon — servidor nunca é filho de Run). Streamable HTTP com timeouts e auth por referência de segredo.
- Servidor próprio: stdio sob demanda para clientes locais; HTTP desabilitado por padrão (loopback + token + `Origin` validado quando ligado). Leitura livre; Ação governada; Run autônoma nova proibida por padrão; `sampling` off; proveniência + profundidade (default máx. 1) em toda chamada.
- Tools externas entram namespaceadas, com esquema validado e resultado limitado/artefatado; mudança de esquema entre conexões exige revisão antes de voltar à Rota.

## 8. Extensões WASM (Fase 7) 🔒 ADR-0007

- Host: Wasmtime com Component Model; mundo WIT mínimo próprio (`kai:host` consulta, `kai:tools` execução) em vez de WASI ambiente. Imports concedidos na linkagem conforme Capacidades do manifesto aprovado.
- Limites por invocação: fuel, interrupt por epoch/deadline, `StoreLimiter` de memória; sem rede/FS ambientes — só as capacidades nomeadas.
- Pipeline de autoria do agente conforme SPEC FR-E2 (proposta → build isolado sem rede → testes → aprovação humana → hash pinado). Nada de Extensão no MVP.

## 9. Integração desktop (KDE/Wayland) e systemd

- **Tema GUI:** preferência local `light`/`dark` do frontend (padrão `light`), persistida em `gui.json` pelo Rust do `kai-gui` (`prefs.rs`; override `KAI_GUI_THEME`) e aplicada por tokens CSS (`data-theme`) nos dois temas do design novo-brutalista (`crates/kai-gui/DESIGN.md`) — a GUI Tauri não lê portal/`kdeglobals`. A janela é sem decoração nativa (`decorations: false` em `tauri.conf.json`), com barra própria (arrasto, duplo clique para maximizar, minimizar/maximizar/fechar e alças de resize no frontend).
- **Tray:** ainda não presente na GUI Tauri (sem tray, o resto funciona); `ksni` (StatusNotifierItem) é o caminho previsto quando entrar.
- **Notificações:** daemon chama `notify-send` (libnotify → `org.freedesktop.Notifications`) para aprovações pendentes; funciona sem GUI aberta. Botões de ação na notificação ficam para depois do MVP.
- **Segredos:** Secret Service (`org.freedesktop.secrets`) resolvido com `secret-tool` (libsecret) no processo do daemon — KWallet6 no Plasma fala o protocolo; `env://VAR` é opt-in explícito. Chaveiro travado ⇒ provedor marcado sem segredo em `kai doctor`.
- **systemd --user:** `kai-daemon.service` simples (`Type=simple`, `Restart=on-failure`); unit instalada sem ser habilitada automaticamente; env via `environment.d` quando necessário (ex.: `QT_QPA_PLATFORMTHEME` só importa se algum componente Qt existir — não no caminho Rust puro).

## 10. Observabilidade e erros

- Logs estruturados do daemon para o journal da unit (`journalctl --user -u kai-daemon`); eventos de produto (Ações) vivem na auditoria SQLite, não no log.
- Erros tipados por camada (`kai-protocol` define códigos estáveis de IPC; núcleo usa enum próprio; adaptadores traduzem erros de provedor para classes de falha do §4).
- `kai doctor` agrega: daemon acessível?, segredos destraváveis?, provedores configurados/tipo de chave, schema do banco, permissões do socket — toda saída acionável, nada de stack trace cru como UX.

## 11. Decisões registradas (ADRs)

| ADR | Decisão |
|---|---|
| 0001 | IPC: UDS + JSON-RPC com lease/replay; sem gRPC/D-Bus no caminho de chat |
| 0002 | GUI: Slint-alvo condicionado a portão de Fase 0 (fallback Iced; Qt fora da v1) *(superseded na GUI por ADR-0018)* |
| 0003 | IR de provedor, rota por regras, fallback por classe de falha |
| 0004 | Política fail-closed; job nunca escala privilégio por ausência |
| 0005 | Verdade dividida: SQLite operacional × arquivos de conhecimento, CAS na escrita do agente |
| 0006 | MCP alvo 2025-11-25 atrás de fachada; anti-loop por proveniência/profundidade |
| 0007 | Extensões: Wasmtime + WIT próprio (Extism rejeitado); pipeline com aprovação+hash |
| 0008 | Segredos somente no Secret Service; env só como fallback explícito |
| 0009 | Shell sem sandbox no MVP (honestidade de comunicação); contenção no hardening |
| 0010 | Busca FTS5 antes de embeddings |
| 0011 | Adaptador OpenRouter dedicado para multimodalidade; chat delega ao adaptador OpenAI-compatível |
| 0012 | Roteamento por modelo de decisão com guardas, confiança e fallback para regras |
| 0013 | Presets de provedor para planos de assinatura, com protocolo visível e tudo sobrescrevível |
| 0014 | GUI em egui com sistema de motion compartilhado (`kai-motion`); TUI animada com o mesmo vocabulário *(superseded na GUI por ADR-0016 e depois por ADR-0018; `kai-motion` segue restrito à TUI)* |
| 0015 | Otimização de tokens em três camadas — Ponytail (prompt), RTK (shell), Headroom (resultados) |
| 0016 | GUI reescrita em Slint 1.19 + Skia, com vidro translúcido, paridade total e configuração pelo daemon *(superseded por ADR-0018)* |
| 0017 | Skills sob demanda/composição (`/` e `@`), projetos e subagente único |
| 0018 | GUI reescrita em Tauri v2 + React 19/TS, design novo-brutalista (sem gradiente/vidro/blur); `frontend/dist` versionado e embutido, Rust só `kai-client`/`kai-protocol` |
| 0019 | Modelos por API (`provider.models`), `files.search`, subagentes paralelos e workspace por projeto/sessão |
| 0020 | Assistente de configuração conversacional (`setup.chat`): daemon propõe sem segredos, GUI aplica só após confirmação por cartão |
