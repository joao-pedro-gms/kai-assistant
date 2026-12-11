# kAI Assistant

[![CI](https://github.com/joao-pedro-gms/kai-assistant/actions/workflows/ci.yml/badge.svg)](https://github.com/joao-pedro-gms/kai-assistant/actions/workflows/ci.yml)
[![Release](https://github.com/joao-pedro-gms/kai-assistant/actions/workflows/release.yml/badge.svg)](https://github.com/joao-pedro-gms/kai-assistant/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Made with Tauri](https://img.shields.io/badge/Made%20with-Tauri%20v2-24C8DB.svg)](https://tauri.app)


Agente de IA local para Linux, com daemon central e três clientes (CLI, TUI e GUI). Desenhado para CachyOS/KDE Plasma/Wayland, com política de ações fail-closed, aprovação humana e auditoria append-only.

> **Estado:** v0.1 funcional do núcleo e da GUI em Tauri v2 + React (novo-brutalismo, ADR-0018). Extensões WASM e sandbox de shell são fases posteriores (ver [Estado](#estado-da-implementação)). A especificação, a arquitetura e as decisões estão em [`SPEC.md`](SPEC.md), [`ARCHITECTURE.md`](ARCHITECTURE.md), [`SABATINA.md`](SABATINA.md) e [`docs/adr/`](docs/adr/).

## O que já funciona

- **Daemon** `kai-daemon` sobre Unix socket (JSON-RPC com framing, lease de controle, replay por `seq`), SQLite (WAL) como verdade operacional.
- **CLI** `kai`: chat interativo com streaming, execução one-shot, sessões, aprovações, jobs, memória, diagnóstico (`kai doctor`), ponte MCP.
- **GUI** `kai-gui` / `kai gui` (**Tauri v2 + React 19 + TypeScript, ADR-0018**): design novo-brutalista "Gráfica de Comando" (papel off-white, tinta preta, limão ácido, bordas 2–3px, sombras duras, zero vidro/gradiente), janela sem decoração nativa com barra própria (arrasto, duplo clique para maximizar, minimizar/maximizar/fechar e alças de resize), tema claro/escuro ao vivo, atalhos (Ctrl+N, Ctrl+G, Ctrl+, e Ctrl+1…9/P), 3 breakpoints (gaveta `<760px`, trilho `<1024px`, barra recolhível), 16 telas com paridade CLI/TUI (Conversa, **Assistente de configuração**, Aprovações, Sessões, Projetos, Jobs, Memória, Provedores, Ferramentas e roteamento, Tokens, Mídia, Daemon e diagnóstico, Auditoria, Configurações, Sobre e Onboarding), assistente que entrevista o usuário, lê a config sem segredos e propõe seções/provedores/projetos/política aplicáveis com confirmação (ADR-0020), seletores de modelo alimentados por `provider.models` (com busca/fallback manual), editor de rotas por linhas (provedor/modelo + reordenar), projetos que agrupam sessões pela pasta e fixam o workspace por sessão, chat com autocomplete de `/skill` e `@arquivo` (expansão no daemon), presets de potência (Econômico/Equilibrado/Poderoso: até 64 passos, 4M tokens, 6 subagentes), edição ao vivo de provedores, segredos e política via daemon, widgets e gráficos SVG declarativos (`kai-widgets`) que nunca aprovam ações, 4 efeitos sonoros embutidos (ElevenLabs), redução de movimento (`prefers-reduced-motion` / `KAI_REDUCED_MOTION=1`), fontes Archivo/Archivo Black/JetBrains Mono (OFL) e acessibilidade por HTML semântico/ARIA. O binário Rust fala só `kai-client`/`kai-protocol`; o frontend fala só os comandos Tauri.
- **TUI animada** `kai tui` (**ratatui** + `kai-motion`): breakpoints por colunas (compacto/standard/wide com inspector), spinner braille, barra shimmer, caret piscando, burst ao concluir, shake ao errar, overlay de ajuda (`?`), markdown-lite, mouse (scroll/clique), painel de detalhes, sessões, streaming e aprovações (`kai-motion` segue exclusivo da TUI).
- **Governança**: classificação Permitir/Perguntar/Negar por classe de efeito, regras do usuário, "lembrar" por escopo (uma vez/sessão/sempre), timeout fail-closed, perfil autônomo que converte "Perguntar" em "Negar", auditoria de toda ação.
- **Provedores**: OpenAI-compatível (OpenAI, OpenRouter, vLLM, llama.cpp-server), Anthropic, Gemini (endpoint compatível) e Ollama; IR canônica, streaming SSE, tool calling, fallback pré-token, circuit breaker simples, orçamento por run, compactação de contexto.
- **Multimodal (OpenRouter e compatíveis)**: catálogo de modelos por modalidade, entrada de imagem/áudio no chat, geração de imagem, TTS, transcrição, embeddings (com busca híbrida na memória) e decisões tipadas — ver seção abaixo. O roteador filtra modelos declaradamente incapazes de atender a modalidade do turno (fail-closed em vez de downgrade silencioso).
- **Ferramentas**: arquivos confinados ao workspace (anti-`..`/symlink), busca textual, shell com ambiente limpo/timeout, HTTP; resultados truncados com rastro.
- **MCP**: cliente stdio supervisionado (namespace `mcp:<servidor>:<tool>`) e servidor MCP stdio (`kai mcp-serve`) com ferramentas de leitura e `kai.ask` opt-in.
- **Memória**: arquivos Markdown/YAML versionáveis, chunking por heading, índice FTS5/BM25 com citações, Skills com front matter, watcher de reindexação; o daemon nunca reescreve arquivo do usuário.
- **Jobs**: agendador persistente com retomada, perfil autônomo estreito.
- **Segredos**: `secret://nome` via Secret Service (`secret-tool`/KWallet), `env://VAR` como opt-in.
- **Empacotamento**: `PKGBUILD`, unit `systemd --user`, `.desktop`, ícone.

## Instalação rápida (a partir do fonte)

```bash
git clone <repo> kai-assistant && cd kai-assistant
cargo build --release --workspace
./target/release/kai daemon start
./target/release/kai doctor
./target/release/kai run "olá"
```

O primeiro `kai` cria `~/.config/kai/config.yaml` com o provedor **mock** (offline). Sem chave de API você já consegue exercitar conversa, aprovação e auditoria.

## Configuração

`~/.config/kai/config.yaml` (ou `$KAI_CONFIG`):

```yaml
workspace: ~/projetos/meu-repo

providers:
  - name: openai
    kind: openai                  # openai | anthropic | gemini | ollama | mock
    model: gpt-4o-mini
    api_key: secret://openai      # NUNCA em texto puro
  - name: local
    kind: ollama
    base_url: http://127.0.0.1:11434/v1
    model: qwen2.5-coder

routing:
  default:
    - provider: openai
      model: gpt-4o-mini
    - provider: local
      model: qwen2.5-coder       # fallback só antes do primeiro token
  local_only:
    - provider: local
      model: qwen2.5-coder
  rules:
    - task_type: coding
      chain:
        - provider: local
          model: qwen2.5-coder

policy:
  rules:
    - starts_with: "cargo "
      effect: allow
      reason: builds do projeto
    - contains: "git push"
      effect: ask

limits:
  max_steps: 16
  compact_at_tokens: 24000
  budget_tokens: 200000

memory:
  dirs: [~/.local/share/kai/memory]
  skills_dir: ~/.config/kai/skills

mcp_servers:
  - name: files
    command: npx
    args: ["-y", "@modelcontextprotocol/server-filesystem", "~/projetos/meu-repo"]
```

Chaves no chaveiro:

```bash
secret-tool store --label="kAI OpenAI" service kai name openai
# cole a chave; o daemon lê via org.freedesktop.secrets (KWallet no Plasma)
```

Para desenvolvimento/CI, `env://OPENAI_API_KEY` é aceito explicitamente, com aviso em `kai doctor`.

## Uso

`kai providers` mostra o `configured_kind` de cada preset, o estilo de auth resolvido e quantos modelos foram declarados.

```bash
kai chat                     # conversa interativa com aprovações
kai run "explique este repo" # um turno e sai
kai tui                      # interface de terminal
kai gui                      # ou binário `kai-gui` (interface Tauri v2 + React)
kai sessions                 # lista sessões
kai session show <id>        # histórico completo
kai approvals list           # pendências
kai approvals approve <id> --session-scope
kai jobs add --name diario --every-secs 86400 --prompt "resuma o repo"
kai memory add notas.md && kai memory search café
kai providers && kai tools && kai doctor
kai config show              # configuração efetiva em JSON (sem valores de segredo)
kai secret set openai        # grava segredo sem eco / via stdin no Secret Service
kai secret rm openai         # remove segredo do Secret Service
kai reload                   # recarrega config.yaml no daemon sem reiniciar
kai audit --limit 50         # últimos registros de auditoria
```

`kai run` é para turnos sem ação sensível (ele não tem como aprovar). Se o modelo propuser shell/escrita, o comando avisa e você usa `kai chat` ou `kai send` + `kai approvals approve`.

### Provedores prontos (presets)

| `kind` | Protocolo | Base URL padrão | Chave (env / `secret://`) |
|---|---|---|---|
| `opencode-go` | OpenAI Chat Completions | `https://opencode.ai/zen/go/v1` | `OPENCODE_API_KEY` / `secret://opencode-go` |
| `ollama-cloud` | OpenAI Chat Completions | `https://ollama.com/v1` | `OLLAMA_API_KEY` / `secret://ollama-cloud` |
| `minimax` (`minimax-token-plan`) | OpenAI Chat Completions | `https://api.minimax.io/v1` | `MINIMAX_API_KEY` / `secret://minimax` |
| `kimi` (`kimi-for-coding`) | Anthropic Messages | `https://api.moonshot.ai/anthropic` | `MOONSHOT_API_KEY` / `KIMI_API_KEY` |
| `claude-agent` (`claude`) | Anthropic Messages | `https://api.anthropic.com` | `ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_API_KEY` |
| `openai`, `anthropic`, `gemini`, `ollama`, `openrouter`, `mock` | — | já documentados | — |

Tudo é sobrescrevível por provedor: `base_url` (inclusive regiões China da MiniMax,
`https://api.minimax.io/anthropic` para o protocolo Messages), `auth: bearer|api_key|none|header:<Nome>`,
`headers:` extras e `models:` declarados à mão (id, contexto, modalidades de entrada/saída e
parâmetros) — necessário quando o plano não expõe catálogo ou usa IDs que mudam. Sem `models:`,
provedores OpenAI-compatíveis tentam `GET /models`; provedores Anthropic usam a lista estática.

```yaml
providers:
  - name: go
    kind: opencode-go
    model: deepseek-v4-pro
    api_key: secret://opencode-go
    models:
      - id: deepseek-v4-pro
        context: 200000
        input: [text]
        output: [text]
        params: [tools]
  - name: kimi
    kind: kimi-for-coding
    model: kimi-k2.7-code
    api_key: secret://kimi
  - name: claude
    kind: claude-agent
    model: claude-sonnet-4-5
    api_key: secret://claude-agent
    auth: bearer            # Claude Agent/Claude Code usam Bearer; use api_key no direct Anthropic
```

### Roteamento por modelo de decisão

Além das regras determinísticas (`routing.rules`), o roteamento pode ser **decidido por
um modelo** (OpenRouter Decisions / Jev ou qualquer provedor que implemente `decisions`):

```yaml
routing:
  decision:
    enabled: true
    provider: openrouter
    model: typesafe/jev-1.13
    min_confidence: 0.55
    cache_secs: 300
    fallback_route: chat
    efforts: [low, medium, high]
    default_effort: medium
    effort_instructions: Use low para conversa curta, medium para o normal e high para arquitetura e debugging.
    routes:
      - name: coding
        description: editar código, compilar, rodar testes, depurar
        needs_tools: true
        effort: high
        chain: [{provider: local, model: qwen2.5-coder}]
      - name: deep
        description: arquitetura, comparações e decisões difíceis
        effort: high
        chain: [{provider: openrouter, model: anthropic/claude-sonnet-4}]
      - name: chat
        description: conversa simples e perguntas gerais
        effort: low
        chain: [{provider: openai, model: gpt-4o-mini}]
```

Como funciona:

1. **Guardas estáticas** filtram rotas antes de qualquer chamada (modalidade, `local_only`,
   `task_type`, `needs_tools`). Se sobrar uma só, o modelo nem é consultado (`source: guards`).
2. O modelo de decisão responde uma pergunta `choice` com as descrições das rotas e o
   estado do turno (texto + flags de modalidade) e, quando `efforts` está configurado, uma
   segunda pergunta `choice` para o esforço de raciocínio. O esforço escolhido vira
   `reasoning.effort` no chat (OpenRouter); cada rota também pode fixar um `effort` como
   fallback.
3. Confiança abaixo de `min_confidence`, escolha inválida, provedor ausente ou erro →
   volta para `default`/`rules` (nunca quebra a run; `source: rules` + motivo no detalhe).
4. A decisão é **cacheada** por prompt+flags durante `cache_secs` (chamadas de decisão
   custam dinheiro).
5. Cada run emite `routing.decided` (rota, fonte, confiança, cadeia) para a UI e para o
   log de eventos.

```bash
kai route "preciso compilar e testar o projeto"     # mostra rota, confiança e cadeia
kai route --vision "o que há nesta imagem?" 
kai --json route "resuma este texto"
```

### Mídia e OpenRouter

```bash
kai media models --provider openrouter --modality image   # ou embeddings|speech|transcription|decisions|rerank
kai media image "um gato astronauta" --out gato.png --aspect 16:9 --model bytedance-seed/seedream-4.5
kai media tts "olá mundo" --out fala.mp3 --voice alloy
kai media transcribe audio.wav --language pt --out transcricao.txt
kai media describe foto.png "o que aparece nesta imagem?"
kai media listen reuniao.mp3 "resuma as decisões"
kai media embed "texto para vetorizar" --out vetor.json
kai media decide --questions decisoes.json --state-text "o checkout quebrou ao pagar"
kai run --image foto.png "descreva esta imagem"           # anexo multimodal no turno
```

O agente também pode usar isso como ferramentas (`media.image_generate`, `media.tts`,
`media.transcribe`, `media.describe_image`, `media.listen`, `media.embed`,
`media.decide`, `media.models`, `media.rerank`) — sempre classificadas pela Política:
geração salva arquivo no workspace e pede aprovação; transcrição/descrição enviam o
arquivo ao provedor e são classificadas pelo domínio dele. Em Jobs, nada disso executa
sem regra permissiva prévia.

Configuração (`media:` no YAML) define provedor/modelos padrão por operação; a memória
pode usar embeddings + rerank para busca híbrida (`memory.embedding_model`,
`memory.rerank_model`). Chave do OpenRouter: `secret://openrouter` no KWallet.

Comandos dentro do `kai chat`: `/approve <id> [sempre|sessao]`, `/deny <id>`, `/approvals`, `/cancel`, `/exit`.

### MCP

Cliente (o daemon consome servidores do `config.yaml`):

```
ferramenta exposta ao modelo: mcp:files:read_file
```

Servidor (outro agente/editor consome o kAI):

```bash
kai mcp-serve        # MCP 2025-11-25 sobre stdio; kai.ask só com KAI_MCP_EXPOSE_ASK=1
```

### Otimização de tokens (Ponytail + RTK + Headroom)

Três camadas independentes, configuráveis em `token_opt:` (todas ligadas por padrão):

```yaml
token_opt:
  ponytail: full            # off | lite | full | ultra
  rtk: auto                 # auto | off | require
  headroom: native          # off | native | external
  headroom_min_tokens: 250
```

- **Ponytail** (de [DietrichGebert/ponytail](https://github.com/DietrichGebert/ponytail), MIT):
  disciplina de prompt "sênior preguiçoso" — escada reuse → stdlib → plataforma → dependência
  instalada → uma linha → mínimo que funciona, com teste em lógica não-trivial e relato do que
  foi omitido. Níveis `lite/full/ultra` entram no fim do system prompt; `kai tokens ponytail-install`
  grava a skill completa em `~/.config/kai/skills/ponytail.md` para edição.
- **RTK** ([rtk-ai/rtk](https://github.com/rtk-ai/rtk)): se o binário `rtk` estiver no PATH, comandos
  simples do shell (`git status`, `cargo test`, `rg`, `cat arquivo` → `rtk read`) são reescritos
  transparentemente antes de executar (`tokens.rtk`), e a economia real aparece via `rtk gain`.
  Comandos compostos (pipes, redirects) nunca são reescritos.
- **Headroom** ([headroomlabs-ai/headroom](https://github.com/headroomlabs-ai/headroom)): resultados de
  ferramentas são comprimidos antes de voltar ao modelo. Modo `native` é nosso SmartCrusher em Rust
  (JSON: erros/fronteiras/outliers preservados; logs: dedup + linhas de erro intactas; diffs:
  só contexto mínimo). Modo `external` usa a biblioteca Python real (`headroom-ai`) num venv
  gerenciado — instale com `kai tokens headroom-install` (uv). Comprimir é **reversível**: o original
  fica no CCR local e volta com a ferramenta `headroom.retrieve` ou `kai tokens retrieve <id>`.
  Cada compressão emite `tokens.saved` e entra no ledger.

```bash
kai tokens                                # ponytail/rtk/headroom + ledger + rtk gain
kai tokens retrieve hr_320f4c710a         # original de um resultado comprimido
kai tokens ponytail-install               # skill completa em ~/.config/kai/skills/
kai tokens headroom-install               # venv Python com headroom-ai (uv)
```

## Segurança (resumo honesto)

- Leitura no workspace: permitida. Escrita no workspace e shell: **Perguntar**. Segredos do sistema, `sudo`, destruição ampla, escrita fora do workspace: **Negar** (não contornável por aprovação).
- Timeout de aprovação = **Negar**. Job nunca ganha privilégio por ausência do usuário; o que exigiria aprovação vira negado + revisão.
- Conteúdo de arquivo/web/MCP é dado não confiável: não rebaixa classificação de ação.
- **O shell do MVP não é sandbox**: roda como o usuário, com política e auditoria. Contenção real (bubblewrap/Landlock) é a fase de hardening — a comunicação do produto não promete isolamento que ainda não existe.

## Testes

```bash
cargo test --workspace          # unitários + integração
cargo test -p kai-daemon --test e2e       # daemon real, socket real, SQLite real
cargo test -p kai-daemon --test e2e_mcp   # servidor MCP stdio real (python3)
```

Os testes de integração cobrem: streaming, persistência, aprovação permitida/negada, bloqueio de `sudo`, fuga de workspace, replay de eventos, concorrência de runs, memória FTS5, descoberta e chamada de ferramenta MCP.

## Estado da implementação

| Área | Estado |
|---|---|
| Daemon, IPC, lease, replay, SQLite, auditoria | implementado e testado |
| CLI, TUI, aprovações, streaming | implementado e testado |
| Provedores (OpenAI-compat, Anthropic, Gemini, Ollama, mock) | implementado; adaptadores cobertos por testes com servidor HTTP local |
| Política, perfis, jobs autônomos | implementado e testado |
| Memória FTS5, Skills | implementado e testado |
| MCP cliente e servidor stdio | implementado e testado (revisão de mudança de esquema de tool ainda pendente) |
| OpenRouter multimodal (imagem, áudio, embeddings, TTS, transcrição, decisions, rerank) | implementado e testado offline (mock + servidor stub); chamadas reais exigem chave/créditos do usuário |
| Roteamento por modelo de decisão (rotas nomeadas, guardas, confiança, cache, fallback) | implementado e testado (unit + e2e com provedor `decisions` mock) |
| Presets de planos: OpenCode Go, Ollama Cloud, MiniMax Token Plan, Kimi for Coding, Claude Agent | implementado e testado (stub HTTP real: protocolo, base URL, auth e headers por preset) |
| Otimização de tokens: Ponytail + RTK + Headroom (nativo e externo) com ledger e CCR | implementado e testado (compressão real 20031→95 tok via headroom-ai instalado; RTK real do ambiente) |
| Skills sob demanda: índice no prompt + corpo via `skills.load`, `@skill:<nome>` ou `/skill <nome>` | implementado e testado (ADR-0017; antes/depois em `docs/token-audit.md`; e2e mock) |
| Composição `@caminho/arquivo` e `@caminho/pasta` resolvida pelo daemon (tetos 16 KiB/ref, 64 KiB/turno) | implementado e testado (unit `compose` + e2e com provedor mock; comandos locais `/help`/`/skills`/`/projects` só no chat da CLI) |
| Projetos por pasta: `kai project add/list/use/show/remove` + `@project:<nome>` (um ativo global, ver ADR-0017) | implementado e testado (persistência na config + troca de workspace em e2e) |
| Subagentes delimitados | `agent.spawn` (1 tarefa) e `agent.parallel` (2–8 tarefas em ondas, sessão/run próprios, perfil Job, profundidade 1, cancelamento compartilhado, retorno truncado); padrão de 6 subagentes × 32 passos, configurável | implementado e testado (e2e mock: spawn, paralelo, profundidade e auditoria) |
| `fs.edit` (match único ou `replace_all`) e `fs.glob` (`*`/`?`/`**`, máx. 500) | implementado e testado (unit em `kai-tools`) |
| GUI nativa | implementada em **Tauri v2 + React 19/TS** (ADR-0018, substitui Slint/ADR-0016): design novo-brutalista claro/escuro ao vivo, breakpoints (`<760px` gaveta / `<1024px` trilho / amplo recolhível), **16 telas** com paridade CLI/TUI (inclui **Assistente** de configuração conversacional e **Projetos** por pasta), seletores de modelo via `provider.models`, editor de rotas estruturado, presets de potência e limites de subagentes, chat com `/skill` e `@arquivo`, edição ao vivo de config/segredos/política via daemon, entrevista que propõe config com confirmação (ADR-0020), onboarding guiado, `kai-widgets` (blocos interativos e gráficos SVG sem permissão de aprovação), sons ElevenLabs embutidos, fontes OFL e acessibilidade por HTML/ARIA; `kai-motion` mantido na TUI. Tray (`StatusNotifierItem`) ainda não; notificações vêm do daemon |
| Extensões WASM (Wasmtime/WIT) | **não implementado** — Fase 7 |
| Embeddings locais | via provedor (OpenRouter/OpenAI/mock); modelo local embutido não (ADR-0010/0011) |
| Sandbox de shell (bubblewrap/Landlock) | **não implementado** — Fase 8 |

## Empacotamento (Arch/CachyOS)

```bash
cd packaging
makepkg -si          # requer o tarball de fonte (ver packaging/README.md)
systemctl --user enable --now kai-daemon.service
```

## Licença

MIT.
