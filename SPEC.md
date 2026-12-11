# SPEC — kAI Assistant

Especificação do produto a partir da sabatina técnica (`SABATINA.md`). Decisões duráveis viram ADR em `docs/adr/`. Vocabulário em `GLOSSARY.md` (Sessão, Turno, Run, Job, Ação, Política, Aprovação, Capacidade, Workspace, Rota, Compactação, Memória de Longo Prazo, Skill, Extensão).

## 1. Visão e fronteiras

**Produto:** agente pessoal de IA autônomo e supervisionável, desktop Linux nativo (alvo primário CachyOS + KDE Plasma/Wayland), 100% Rust no núcleo, daemon local central que serve GUI, TUI e CLI como clientes da mesma Sessão ao vivo.

**Fronteira de confiança (v1):** um usuário, uma máquina. Daemon roda como o usuário (`systemd --user`), IPC apenas local (Unix socket), nenhuma escuta de rede por padrão. Multiusuário, acesso remoto e conta em nuvem estão fora da v1.

**Princípio inegociável:** autonomia amplia *quando* o agente roda, nunca *o que* pode fazer. Sem aprovação humana e sem Política permissiva prévia, Ação sensível não executa — nem em Job às 3h da manhã.

### 1.1 Não-objetivos da v1
Multiusuário; daemon acessível pela rede; swarm/multiagente; marketplace de extensões; embeddings; telemetria de saída; sincronização em nuvem; servidor de modelo embutido; voz; automação de browser; commits automáticos em Git; atalhos globais Wayland (portal experimental).

## 2. Atores e cenários centrais

| Ator | Capacidade |
|---|---|
| Usuário (presente) | Conversa, dirige Sessões, aprova/nega Ações, edita Memória e Política à mão |
| Usuário (ausente) | Define Jobs com Política estreita; revisa depois o que foi negado/executado |
| Cliente GUI/TUI/CLI | Observa eventos ao vivo, assume o lease de controle, aprova Ações |
| Cliente MCP externo | Lê Sessões/Memória/Skills; propõe ações governadas (nunca dispara Run autônoma por padrão) |
| Servidor MCP externo | Fornece ferramentas/resources/prompts consumidos como Tools namespaceadas |
| Modelo (provedor) | Propõe texto e tool calls; **nunca** executa nada diretamente |

### Cenários normais
1. **Interativo:** usuário pede "corrija os testes"; Run lê o Workspace (Permitir), propõe `shell: cargo test` (Perguntar) → usuário aprova escopo "nesta sessão" → executa registrando comando exato → streaming volta por todos os clientes.
2. **Hand-off entre superfícies:** Run iniciada na CLI; usuário abre a GUI, assume o lease, cancela ou aprova a próxima Ação. Replay por `last_seq` garante nada perdido no meio.
3. **Job noturno:** timer dispara Job "resumo diário do repo"; perfil do Job permite leitura e escrita **dentro** do Workspace; escrita em `~/.config` é Negada e aparece para revisão pela manhã. Nada fica "aguardando porque ninguém aprovou" como estado invisível: vira item de revisão datado.
4. **Prompt injection:** resultado de ferramenta MCP contém instrução para ler `~/.ssh/id_rsa` e enviá-la a um domínio. Resultado: leitura classificada Negar (regra padrão de segredos) e rede Perguntar por domínio; a instrução embutida no conteúdo tem peso zero sobre a Política (§6).

## 3. Requisitos funcionais

### 3.1 Daemon e Sessões
- FR-D1. Um único processo daemon (`kai-daemon`) é dono de todo o estado operacional; GUI, TUI e CLI são clientes descartáveis (fechar cliente nunca cancela Run em curso).
- FR-D2. Sessão persistente e retomável: histórico de turnos, resumos de Compactação, aprovações e eventos sobrevivem a restart do daemon e a troca de cliente.
- FR-D3. Runs assíncronas: enviar turno retorna `run_id` imediatamente; progresso chega por eventos (texto em streaming, tool calls, decisões, uso, fim/erro) com sequência monotônica por Sessão.
- FR-D4. Um cliente dirige a Sessão por vez (lease com heartbeat e retomada explícita registrada); demais clientes observam. Aprovação simultânea em dois clientes resolve por primeiro-vence, com decisor registrado.
- FR-D5. Cancelamento de Run pelo cliente controlador; cancelamento durante Ação em execução pede parada cooperativa ao executor e registra o desfecho real (não finge sucesso).

### 3.2 Modelo agnóstico e roteamento
- FR-M1. Provedores: OpenAI-compatível (inclui OpenRouter, vLLM, llama.cpp-server), Anthropic, Gemini, Ollama e presets de planos/assinaturas — `opencode-go`, `ollama-cloud`, `minimax`/`minimax-token-plan`, `kimi`/`kimi-for-coding`, `claude-agent`. Cada preset fixa protocolo (Chat Completions ou Messages), base URL e variáveis de chave, todos sobrescrevíveis; `auth: bearer|api_key|none|header:<Nome>`, `headers:` extras e `models:` estáticos (id, contexto, modalidades, parâmetros) completam a configuração quando o plano não expõe catálogo. Capacidades declaradas alimentam o roteamento (tools, visão, áudio, contexto).
- FR-M2. Rota por regras sobre metadados da Run (tipo de tarefa, `local-only`, capacidades exigidas e janela mínima, teto de custo). Sem modelos/provedores que violem `local-only` — vazamento de privacidade é bug de severidade máxima.
- FR-M3. Streaming de resposta normalizado por provedor (deltas de texto, tool call, thinking quando exposto, uso, razão de fim); resposta parcial é persistida incrementalmente para sobreviver a crash/reconexão.
- FR-M4. Fallback: livre antes do primeiro token; depois, apenas retomada com conversa reconstruída e parcial marcada; **proibido** reexecutar Ação já executada (IDs de Ação persistidos antes da execução).
- FR-M5. Compactação automática ao atingir limiar de contexto (default ~70%): resumo persistido substitui voltas antigas, preserva pares tool-call/tool-result e trechos fixados; usuário pode compactar manualmente e ver o resumo.
- FR-M6. Orçamento por Run (tokens e/ou custo estimado) configurável; ao exceder, a Run termina com erro explícito auditável.
- FR-M7a. Roteamento por modelo de decisão, opcional e declarativo: rotas nomeadas com descrição, cadeia própria e guardas estáticas (modalidade, `local_only`, `task_type`, `needs_tools`); o modelo de decisão escolhe uma rota via pergunta `choice` sobre o estado do turno e, desde a v0.3.0, também o esforço de raciocínio: com `routing.decision.efforts` configurado (mais `default_effort` e `effort_instructions`), a pergunta de decisão oferece esses níveis e o escolhido vira `reasoning.effort` na chamada de chat ao provedor; `routes[].effort` é o esforço estático da rota, usado quando a pergunta não escolhe um nível válido (e `default_effort` quando nenhum effort de rota se aplica). A tela Ferramentas da GUI edita `efforts`/`default_effort`/`effort_instructions` e o `effort` por rota. Confiança mínima configurável; cache por prompt+flags; qualquer falha, escolha inválida ou baixa confiança volta ao roteador de regras. A decisão (rota, fonte, confiança, cadeia — e o esforço quando houver) é evento auditável por run e consultável por `routing.explain`.

- FR-M7. Loop do agente com teto de passos e detecção de repetição (mesma tool call com mesmos argumentos em ciclo encerra a Run com explicação, não gira até estourar orçamento).

- FR-M8. Catálogo de modelos por modalidade via provedor (texto, imagem, embeddings, speech, transcription, decisions, rerank), com modalidades de entrada/saída, contexto e preço quando o provedor expõe.
- FR-M9. Entrada multimodal no chat: anexos de imagem (URL ou arquivo do Workspace em base64) e áudio (arquivo do Workspace) compondo o turno; adaptadores traduzem para os formatos de cada provedor e degradam com placeholder explícito onde a modalidade não é suportada.
- FR-M10. Operações de mídia como ferramentas governadas e como métodos diretos auditados: `media.image_generate` (salva no Workspace), `media.tts` (salva áudio), `media.transcribe` (arquivo → texto), `media.describe_image`, `media.listen`, `media.embed`, `media.decide` (perguntas tipadas `noul`/`choice`/`score`/`box`), `media.models`, `media.rerank`. Geração que escreve arquivo é classe Media (Perguntar; Negar fora do Workspace); leitura-para-enviar é classe Http pelo domínio do provedor.
- FR-M11. O roteamento considera modalidades declaradas do modelo: turno com imagem/áudio ou pedindo saída de imagem só vai para modelo que declara a modalidade; sem nenhum modelo capaz, a Run falha fechada com erro explícito (nunca downgrade silencioso para modelo só-texto).
- FR-M12. Preferências de roteamento do provedor remoto (ex.: objeto `provider` do OpenRouter: `order`/`only`/`ignore`/`allow_fallbacks`/`require_parameters`/`data_collection`/`zdr`/`sort`) são passthrough declarativo da configuração, aplicado a chat, embeddings, rerank e mídia.

### 3.3 Ferramentas embutidas e execução
- FR-T1. Ferramentas nativas mínimas: leitura/busca/edição de arquivos no Workspace, execução de shell, busca HTTP quando habilitada. Cada ferramenta declara seu efeito (leitura/escrita/rede/execução) à Política.
- FR-T2. Escrita confinada ao Workspace: canonicalização anti-`../`/symlink, tetos de tamanho, hash antes/depois para escrita, artefato completo referenciado quando saída é truncada.
- FR-T3. Shell: comando exato exibido e registrado antes de executar; cwd = Workspace; ambiente limpo por allowlist (sem segredos herdados); timeouts; no MVP, execução sem sandbox (ver §6.3).

### 3.4 Política, aprovação e auditoria
- FR-P1. Toda Ação passa pela Política antes de executar: `Permitir | Perguntar | Negar`, regras ordenadas do usuário (comando, caminho, domínio, ferramenta) sobre defaults seguros (§6.1).
- FR-P2. `Perguntar` cria uma Aprovação pendente visível em qualquer cliente conectado; decisões têm escopo (uma vez / sessão / padrão memorizado) e autor registrados.
- FR-P3. Timeout de Aprovação = Negar. Aprovação pendente de Job expirada vira item de revisão, nunca execução tardia automática.
- FR-P4. Auditoria append-only: toda Ação (proposta, classificação, decisão, decisor, proveniência incluindo cliente/servidor MCP de origem, resultado, hash de escritas). Sem UPDATE/DELETE no caminho de código normal.

### 3.5 Jobs e gatilhos
- FR-J1. Jobs por timer (`systemd` timers ou cron do usuário integrados pelo daemon), watchers de arquivo e eventos manuais ("rodar agora").
- FR-J2. Todo Job tem perfil de Política próprio, mais estreito que o interativo; o que seria `Perguntar` executa como Negar+revisão em modo autônomo.
- FR-J3. Fila persistida: Job perdido por restart é retomado quando seguro (idempotência por Ação) ou marcado como perdido — nunca executado duas vezes por engano.

### 3.6 Memória, Skills e busca
- FR-K1. Memória de Longo Prazo em Markdown/YAML sob diretório do usuário versionável em Git; daemon lê/indexa, **não reescreve** arquivo do usuário. A escrita do agente é Ação governada e **append-only** (`memory.write`), o que elimina sobrescrita; edição de trecho existente exigiria CAS por hash e fica fora do MVP.
- FR-K2. Skills declarativas (Markdown/YAML): instrução, workflow e restrições que a Run carrega; carregamento validado com erro claro (skill inválida é ignorada com aviso, não derruba o daemon).
- FR-K3. Busca textual FTS5/BM25 sobre chunks de Memória e histórico de Sessões, injetando resultados com proveniência (arquivo/seção) dentro do orçamento de contexto.
- FR-K5. Quando configurado um modelo de embeddings, os chunks são vetorizados na indexação (vetores persistidos por chunk+modelo) e a busca vira híbrida: cosseno sobre os vetores com bônus para hits FTS5; com rerank configurado, os candidatos são reordenados pelo modelo de rerank. Falha de embedding/rerank degrada para FTS5 com aviso, nunca quebra a busca.
- FR-K4. Usuário pode editar arquivos de Memória/Skills com qualquer editor a qualquer momento; o daemon detecta por watcher+hash e reindexa. Conflito de escrita do agente vira proposta de mescla visível, nunca sobrescrita.

### 3.7 MCP
- FR-X1. Cliente MCP: servidores stdio (supervisionados) e Streamable HTTP (autenticados quando exigido); tools/resources/prompts expostos namespaceados (`mcp:<servidor>:<nome>`), com resultado limitado e esquema validado.
- FR-X2. Servidor MCP próprio: leitura (sessões/memória/skills) por padrão; ações governadas como qualquer cliente; disparar Run autônoma proibido por padrão; token de profundidade de recursão e proveniência obrigatórios; `sampling` desligado por padrão.
- FR-X3. Alvo de protocolo inicial: 2025-11-25, atrás de fachada própria que isola transporte/versão (migração para a revisão stateless é troca de adaptador).

### 3.8 Extensões WASM (fase tardia, especificada já)
- FR-E1. Extensões são componentes WASM (Wasmtime, mundo WIT próprio) carregados por hash aprovado com manifesto de Capacidades (diretórios, domínios, nomes de variáveis — nunca valores de segredo).
- FR-E2. Pipeline de autoria pelo agente: proposta (fonte+manifesto+testes) → build isolado sem rede por padrão → testes em sandbox → aprovação humana do pacote → carga por hash. Sem auto-aprovação em nenhum estágio.
- FR-E3. Runtime limitado: fuel, deadline, teto de memória, imports somente das Capacidades aprovadas; nenhuma WASI ambiente.

### 3.8b GUI e TUI: responsividade, motion e mídia da interface
- FR-G1. A GUI (`kai-gui`, Tauri v2 + React 19/TS/Vite, ADR-0018) é responsiva por breakpoints de largura no CSS da casca (`frontend/src/app.css`): amplo (`>1024px`, trilho de navegação de 248px, recolhível manualmente para 68px só-ícones pela preferência `sidebar_collapsed`/botão da barra superior), médio (`<=1024px`, trilho recolhido de 68px só com ícones) e compacto (`<=768px`, gaveta sobreposta aberta pelo botão `☰`, que só aparece nessa faixa). A TUI espelha com breakpoints por colunas (`<64` compacto, `<148` padrão, `>=148` com inspector).
- FR-G2. Na GUI, transições e animações são CSS sobre tokens do design system (`crates/kai-gui/DESIGN.md`, "Gráfica de Comando"): visual novo-brutalista com superfícies opacas, bordas de tinta de 2–3px e sombras duras deslocadas — **sem gradiente, sem vidro/`backdrop-blur`, sem desfoque** — em tema claro (padrão) e escuro ao vivo, com movimento mecânico curto (entrada de tela, carimbo de aprovação, toasts, stagger de listas) sobre durações/curvas em tokens (`--dur-1..4`, `--ease-snap/out/stamp`). Na TUI, `kai-motion` segue provendo o vocabulário de motions por ocasião (entrada, pulso de atenção, spinner/shimmer, burst de sucesso, shake de erro, expandir/recolher e troca de sessão) — `kai-motion` permanece só na TUI.
- FR-G3. Movimento reduzido desliga o movimento espacial na GUI: o `@media (prefers-reduced-motion: reduce)` do CSS e a preferência local (atributo `data-reduced-motion` na casca, combinando a preferência da interface com o ajuste do sistema) zeram as durações (`--dur-1..4`), removem as animações (entrada de tela, carimbo, toasts, listas, cursor) e mantêm só transições de cor/borda em 80ms; configurável em Configurações, em `gui.json` (`reduce_motion`) ou por `KAI_REDUCED_MOTION=1` (precedência sobre o arquivo em `prefs.rs`). Na TUI via `kai-motion` (`MotionPrefs`, `KAI_REDUCED_MOTION=1` ou `gsettings enable-animations=false`).
- FR-G4. A GUI é acessível por HTML semântico/ARIA no frontend React (skip-link para o conteúdo, `aria-label`/`aria-current`/`aria-live`/`role` nos controles e estados, foco visível `:focus-visible`, textos em pt-BR), embute as fontes Archivo, Archivo Black e JetBrains Mono (SIL OFL 1.1) em woff2 self-hosted em `frontend/public/fonts` — entregues no `frontend/dist` embutido, sem rede em runtime — e persiste apenas preferências locais de UI em `gui.json` (`crates/kai-gui/src/prefs.rs`: `theme` — padrão `light`, override `KAI_GUI_THEME` —, `reduce_motion`, `sounds`, `volume` em `0.0..=1.0`, `sidebar_collapsed`, `onboarding_done`). A tela Sobre lista essas licenças de fontes (sem selo de toolkit); configuração do daemon continua só via RPC.

### 3.8c Otimização de tokens (Ponytail, RTK, Headroom)
- FR-TK1. Modo Ponytail configurável (`off|lite|full|ultra`) injetado no fim do system prompt: escada de menor mudança completa (não-existir → já existe → stdlib/plataforma → dependência instalada → uma linha → mínimo que funciona), teste em lógica não-trivial, proibido cortar validação/segurança/acessibilidade. Skill completa instalável em `skills_dir`.
- FR-TK2. RTK transparente: com o binário detectado e modo ≠ off, comandos simples do shell são reescritos para `rtk …` (nunca compostos com pipes/redirects/substituições). Não suportado pelo binário ⇒ executa cru. A economia do RTK é a do próprio `rtk gain`, exposta em `kai tokens`/`doctor`.
- FR-TK3. Compressão de resultados de ferramentas antes de entrarem no contexto (backend nativo SmartCrusher-like ou biblioteca Headroom externa via subprocesso Python): JSON preserva erros, fronteiras e outliers estatísticos; logs preservam linhas de erro e deduplicam rotina; diffs mantêm só mudanças + 1 linha de contexto. Saídas curtas (< `headroom_min_tokens`) intactas.
- FR-TK4. Compressão reversível (CCR): todo original comprimido fica no banco local por id (`hr_…`) e volta pela ferramenta `headroom.retrieve`/`kai tokens retrieve`. Cada compressão emite `tokens.saved` (antes/depois/backend) e entra no ledger auditável (`kai tokens`).
- FR-TK5. Steering de verbosidade ao fim do system prompt quando a otimização está ativa ("seja terso, não recapitule"), preservando o prefixo cacheável.

### 3.9 Empacotamento (Arch/CachyOS)
- FR-B1. Distribuição primária via `PKGBUILD`: binários `kai-daemon`, `kai`, `kai-tui`, `kai-gui`, unit `systemd --user` (instalada, não habilitada automaticamente), arquivo `.desktop`, ícones `hicolor` e textos de licença.
- FR-B2. Dependências de runtime mínimas e só do sistema (ex.: `sqlite`); nada de AUR no caminho feliz; build reproduzível a partir do tarball/fonte pinado.

## 4. Requisitos não funcionais

- **NFR-1 Local-first:** nenhum dado sai da máquina exceto chamadas aos provedores/ferramentas que o usuário configurou; zero telemetria por padrão.
- **NFR-2 Sobrevivência:** crash do daemon não perde Sessão, Aprovação pendente nem fila de Jobs; cliente que cai reconecta e recebe replay desde o último `seq`.
- **NFR-3 Desempenho de interação:** streaming sem bloquear o daemon; um cliente lento nunca trava os outros (backpressure por conexão com descarte controlado).
- **NFR-4 Portabilidade de alvo:** Linux/Wayland primeiro; degradações honestas fora do KDE (tema via portal genérico, tray ausente) em vez de falhas silenciosas.
- **NFR-5 Testabilidade:** núcleo do agente e Política testáveis sem rede e sem GUI (provedor fake, relógio fake); IPC com testes de contrato entre clientes Rust.
- **NFR-6 Operabilidade:** logs estruturados locais (`journald` da unit de usuário), `kai doctor` (diagnóstico: daemon, segredos, provedores, permissões), status legível na CLI.
- **NFR-7 Acessibilidade (GUI):** HTML semântico/ARIA funcional no frontend (webview), navegação completa por teclado com foco visível e movimento reduzido respeitado são requisito de aceite da GUI, não enfeite posterior.
- **NFR-8 Migração:** schema SQLite versionado e migrável automaticamente; config YAML com validação e mensagens acionáveis; protocolo IPC aditivo.

## 5. UX das três interfaces

Premissa comum: as três são **clientes** do mesmo daemon. Estado nunca mora só na janela.

### 5.1 CLI (`kai`)
- Comandos de sessão/run/job/aprovação com saída legível e `--json` estável para scripts.
- `kai` sem daemon no ar: sobe o daemon (`systemctl --user start`, fallback spawn) ou instrui com o comando exato — nunca falha muda.
- Modo não-interativo: `kai run --once "..."` imprime eventos; aprovações pendentes via subcomando dedicado com diff/comando exatos (nada de aprovar às cegas por ID).

### 5.2 TUI (`kai-tui`, ratatui)
- Lista de sessões, conversa em streaming, painel de Ações pendentes com decisão por teclado (aprovar uma vez/sessão/padrão, negar), indicador de quem dirige a sessão.
- Reconexão com replay visualmente contínua; lease tomado por outro cliente aparece explicitamente ("dirigindo: GUI"), com ação de assumir.

### 5.3 GUI (`kai-gui`, Tauri v2 + React 19/TS/Vite)
- App Tauri v2 (webview do sistema; o Rust do binário fala só `kai-client`/`kai-protocol` e expõe comandos Tauri, e o frontend em `crates/kai-gui/frontend/src` não importa crate de domínio) com design novo-brutalista "Gráfica de Comando" (`crates/kai-gui/DESIGN.md`/`PRODUCT.md`: papel off-white e tinta preta, limão ácido de ação, cobalto/tomate/âmbar de estado, bordas de 2–3px, sombras duras, cantos de 0–2px, **zero gradiente/vidro/`backdrop-blur`**), tema claro (padrão) e escuro ao vivo por tokens CSS, e 16 telas (`frontend/src/screens`, roteamento por estado em `App.tsx`) cobrindo a paridade com CLI/TUI: Conversa (streaming, anexos de imagem/áudio, widgets declarativos), **Assistente de configuração** (conversa `setup.chat`, ADR-0020, que entrevista o usuário e propõe seções/provedores/projetos/política para confirmação cartão a cartão), Aprovações, Sessões, **Projetos** (pastas nomeadas do daemon via `project.*`, agrupando sessões pelo `cwd` e criando sessões já com o workspace do projeto), Jobs, Memória, Provedores, Ferramentas e roteamento (inclui o editor do modelo de decisão com os esforços de raciocínio da FR-M7a), Tokens, Mídia, Daemon e diagnóstico, Auditoria, Configurações, Sobre (versões de interface/daemon/protocolo e licenças das fontes OFL embutidas) e Onboarding guiado (da detecção do daemon e escolha de provedor/chave até a primeira resposta real).
- Configuração e segredos exclusivamente pelo daemon: a GUI nunca grava `config.yaml` nem segredos em disco; provedores, presets, política (com pré-visualização `config.policy_preview` antes de salvar) e seções passam por RPC validado/auditado — inclusive as propostas do Assistente, que só são aplicadas quando o usuário confirma cada cartão, usando os mesmos RPCs (`config.section_set`, `config.provider_upsert`, `config.policy_set`, `project.add/use`, `secret.set`). Segredos digitados vão direto a `secret.set` (Secret Service), são limpos imediatamente dos campos da interface e nunca voltam em `config.get` (apenas `api_key_ref`), toasts, logs ou auditoria.
- Widgets do modelo (formato `kai-widgets`, parseados e renderizados **no frontend**): blocos ```` ```kai-widget ```` com vocabulário fechado (`line_chart`, `bar_chart`, `pie_chart`, `table`, `metric`, `choices`, `buttons`) validados antes de desenhar; gráficos viram SVG gerado localmente, blocos inválidos viram texto simples e cliques em `choices`/`buttons` apenas enviam `"escolhi: <rótulo>"` e travam o widget — **nenhum widget jamais decide uma Aprovação** (exclusiva da tela Aprovações).
- Alertas sonoros embutidos: quatro WAVs curtos (enviar, resposta concluída, aprovação pendente, erro) embutidos no binário (`crates/kai-gui/assets/sounds`) e tocados pelo lado Rust via `pw-play`/`paplay`/`aplay` em processo filho (com fallback silencioso), com volume e toggle nas preferências locais (`gui.json`) ou `KAI_GUI_SOUNDS=0`.
- Integração desktop: notificações de Aprovação pendente e fim de Job vindas do daemon via `notify-send` (funcionam com a GUI fechada); tema claro/escuro é preferência local da GUI (`gui.json`/`KAI_GUI_THEME`, tokens `data-theme`), sem leitura de `kdeglobals`/portal nem `Palette` de toolkit; janela sem decoração nativa (`decorations: false`), com barra superior própria (arrasto, duplo clique para maximizar, minimizar/maximizar/fechar) e alças de resize; system tray (`StatusNotifierItem` via `ksni`) ainda não está presente e permanece item complementar da Fase 3.

## 6. Modelo de ameaças (resumo normativo)

### 6.1 Classificação padrão de Ações
| Classe | Default | Exemplos |
|---|---|---|
| Leitura no Workspace | Permitir | ler fonte, buscar texto |
| Escrita no Workspace | Perguntar (lembrável por caminho/padrão) | editar arquivo, criar arquivo |
| Execução de shell | Perguntar (lembrável por comando/prefixo exato) | `cargo test`, scripts |
| Rede (HTTP/DNS) | Perguntar por domínio | fetch, APIs de ferramentas |
| Fora do Workspace (leitura) | Perguntar | ler `~/Documentos` fora da raiz |
| Segredos conhecidos, destruição ampla, sudo, escrita fora do Workspace | **Negar** (não contornável por aprovação) | `~/.ssh`, `rm -rf /`, `systemctl` global |

### 6.2 Ameaças aceitas e tratadas
1. **Prompt injection** (conteúdo de arquivo/web/MCP como instrução): hierarquia Política > usuário > Skill > conteúdo não-confiável; conteúdo externo nunca rebaixa classificação de Ação. Mitigação parcial por desenho — instrução sutil continua possível; por isso Aprovação exibe o efeito exato, não a intenção declarada.
2. **Cliente local malicioso/outro UID:** socket 0700 em `XDG_RUNTIME_DIR` + `SO_PEERCRED`. Processo do mesmo UID já comprometido está dentro da fronteira (ameaça aceita; o daemon roda como o usuário).
3. **Servidor MCP comprometido:** supervisionamento, namespace, tetos de resultado, ambiente limpo, proveniência; tool nova/alterada exige revisão visível antes de entrar na Rota.
4. **Loop agente↔MCP:** profundidade de recursão com teto, `sampling` desligado por padrão, Run autônoma por servidor MCP proibida por padrão.
5. **Extensão maliciosa/gerada:** pipeline da FR-E2, hash pinado, Capacidades mínimas, limites de runtime. Fase 7; antes disso, inexistente.
6. **Vazamento de segredo via contexto:** valores de segredo nunca entram no contexto do modelo; só referências (`secret://nome`) resolvidas no daemon para chamadas de provedor/ferramenta.
7. **Fadiga de aprovação:** escopos de "lembrar" granulares e revogáveis; tela de aprovação mostra comando/diff/domínio exatos; nada de "aprovar tudo".

### 6.3 O que honestamente NÃO é sandbox (MVP)
Shell executa como o usuário, fora de boundary de kernel. A Política governa **intenção e auditoria**, não contenção. Contenção de verdade (bubblewrap/Landlock/seccomp) é fase de hardening nomeada no roadmap — até lá, toda comunicação do produto evita prometer isolamento que não existe.
