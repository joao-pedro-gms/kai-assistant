# Roadmap — kAI Assistant

Fases incrementais: cada fase termina **utilizável ou descartável com aprendizado**, nunca em "quase pronto". Nenhum código foi criado nesta etapa de design; este plano começa após a ratificação dos defaults da sabatina (`SABATINA.md`).

**Estado real da implementação (v0.3.0):** Fases 1, 2, 3 (GUI), 4, 5 e 6 implementadas e cobertas por testes (na Fase 6, a revisão de esquema alterado de ferramenta MCP ainda não) (`cargo test --workspace`, integração com socket/SQLite reais e servidor MCP stdio real); Fase 0 teve os spikes de IPC e MCP concluídos e o toolkit da GUI consolidado em Tauri v2 + React 19/TS (ADR-0018, sucedendo Slint/ADR-0016 e egui/ADR-0014); Fase 8 tem o `PKGBUILD` validado por `makepkg` (build + `check()` + instalação), mas o hardening de shell não; roteamento por modelo de decisão (rotas, guardas, confiança, cache e fallback; desde a v0.3.0 também escolhe o esforço de raciocínio — `routing.decision.efforts`/`default_effort`/`effort_instructions` e `routes[].effort` virando `reasoning.effort` no chat, editável na tela Ferramentas), presets de planos (OpenCode Go, Ollama Cloud, MiniMax Token Plan, Kimi for Coding, Claude Agent com auth configurável e catálogo estático) e multimodalidade completa via OpenRouter (imagem, áudio, embeddings com busca híbrida, TTS, transcrição, decisions, rerank e filtragem de rota por modalidade) também foi implementada e testada offline; a otimização de tokens em três camadas (Ponytail, RTK, Headroom nativo/externo com CCR e ledger) foi implementada e medida; a Fase 3 (`kai-gui`) foi reescrita e implementada em **Tauri v2 + React 19/TS/Vite** (ADR-0018), com design novo-brutalista ("Gráfica de Comando": sem gradiente/vidro/`backdrop-blur`, tema claro — padrão — e escuro ao vivo), 16 telas com paridade CLI/TUI (incluindo Assistente de configuração via `setup.chat`/ADR-0020 e Projetos por pasta via `project.*`), edição ao vivo de provedores/segredos/política pelo daemon, onboarding guiado, blocos interativos e gráficos SVG do formato `kai-widgets` parseados/renderizados no frontend (sem poder de aprovação), 4 sons embutidos (ElevenLabs via `pw-play`/`paplay`/`aplay` no lado Rust), acessibilidade por HTML semântico/ARIA, movimento em CSS com `prefers-reduced-motion`, fontes Archivo/Archivo Black/JetBrains Mono (OFL) self-hosted em `frontend/dist` versionado e embutido, enquanto `kai-motion` segue restrito à `kai-tui`; a Fase 7 (WASM) não começou. Tray (`StatusNotifierItem`) ainda não está presente e notificações nativas usam `notify-send` (sem botões de ação).

**Definição de pronto de fase (geral):** testes automatizados do caminho feliz + do erro nomeado da fase; `kai doctor` enxerga o estado novo; nada de funcionalidade "escondida atrás de flag" sem issue.

## Fase 0 — Spikes com portão (timebox: 2 semanas)

Propósito: decidir com evidência as duas escolhas que a sabatina deixou condicionadas.

- **GUI spike (Slint vs Iced):** protótipo descartável de uma tela (conversa + painel de aprovação) nos dois toolkits, no Plasma/Wayland real. Critérios de aceite mensuráveis: tema trocado ao vivo (claro/escuro + accent) sem restart; leitura por Orca (árvore acessível presente e navegável); IME pt-BR funcionando no campo de entrada; escala 125%/150% sem corte; licença do Slint aceitável para o modelo de distribuição. Falha em acessibilidade ou licença reprova o candidato (fallback: o outro; falha dos dois reabre a decisão Qt — fora do escopo atual). *(Spike histórico da Fase 0; o toolkit atual da GUI é Tauri v2 + React 19/TS, ADR-0018.)*
- **MCP spike:** `rmcp` (ou alternativa) conversando com um servidor stdio real e um Streamable HTTP real, confirmando a fachada `kai-mcp` e o custo de acompanhar a revisão 2025-11-25.
- **IPC spike:** esqueleto UDS+JSON-RPC com dois clientes, replay por `seq` e lease — valida ADR-0001 antes de virar contrato.

Saída: ADR-0002 confirmado ou trocado; protótipos jogados fora sem culpa (não viram base de código).

## Fase 1 — Daemon mínimo utilizável (núcleo da v0.1)

- Workspace Cargo com crates-limite da `ARCHITECTURE.md` §2 (protocol, core, store, providers, tools, policy, daemon, cli).
- `kai-store`: SQLite WAL, migrações, sessões/turnos/runs/ações/aprovações/auditoria, evento com `seq`.
- IPC completo do §3 (handshake de versão, lease, replay, idempotência de aprovação).
- Provedores: OpenAI-compatível genérico (cobre local vLLM/llama.cpp/OpenRouter) + Anthropic. Streaming, `Usage`, fallback pré-token, circuit breaker simples, orçamento por Run.
- Tools embutidas: ler/buscar/editar arquivo (confinadas ao Workspace) + shell governado. Política com defaults da SPEC §6.1 operando, aprovações via CLI.
- `kai` CLI: sessões interativas básicas, aprovar/listar, cancelar, `doctor`; daemon reprodutível via `systemctl --user start` (unit instalada, não habilitada sozinha).
- Segredos via Secret Service (`oo7`); config YAML com referências `secret://`; erro claro quando chaveiro travado.
- **Portão da fase:** script de aceitação de ponta a ponta sem GUI — pergunta via CLI, modelo propõe shell, humano aprova, resultado auditado, daemon reiniciado no meio e Sessão retomada.

## Fase 2 — TUI + núcleo do agente completo

- `kai-tui` (ratatui): streaming, painel de aprovações, takeover de lease, reconexão com replay.
- Rota por regras completa (privacidade `local-only`, capacidades, teto de custo), Gemini e Ollama nos adaptadores, Compactação automática + manual.
- Provedor fake para testes do loop (repetição detectada, orçamento estourado, falha pós-token sem reexecução).
- **Portão:** suíte de testes de contrato IPC entre CLI/TUI; troca de cliente no meio de uma Run sem perda nem duplicação.

## Fase 3 — GUI nativa + integração desktop

- `kai-gui` em **Tauri v2 + React 19/TS/Vite** (ADR-0018, sucedendo ADR-0016/Slint e ADR-0014/egui): design novo-brutalista "Gráfica de Comando" (`crates/kai-gui/DESIGN.md`) em tema claro (padrão)/escuro ao vivo, sem gradiente/vidro/`backdrop-blur`; janela sem decoração nativa com barra própria; breakpoints de largura no CSS da casca (`>1024px` trilho de 248px recolhível, `<=1024px` trilho de ícones de 68px, `<=768px` gaveta); 16 telas com paridade CLI/TUI (Conversa, Assistente de configuração, Aprovações, Sessões, Projetos, Jobs, Memória, Provedores, Ferramentas e roteamento, Tokens, Mídia, Daemon e diagnóstico, Auditoria, Configurações, Sobre e Onboarding). O Rust do app fala só `kai-client`/`kai-protocol` e expõe comandos Tauri; o frontend (`crates/kai-gui/frontend/src`) não importa crate de domínio e o `frontend/dist` é versionado/embutido.
- Edição ao vivo de provedores, segredos (Secret Service sem retorno de valor), política (com preview antes de salvar) e seções via RPC do daemon, onboarding guiado até a primeira resposta, Assistente de configuração (`setup.chat`, ADR-0020) que propõe ajustes e só aplica após confirmação cartão a cartão pelos mesmos RPCs, Projetos por pasta (`project.*`) fixando o workspace das sessões, widgets/gráficos declarativos do formato `kai-widgets` parseados e renderizados no frontend que nunca aprovam ações, 4 sons embutidos (ElevenLabs, tocados pelo Rust), movimento em CSS com `prefers-reduced-motion` + preferência local (`kai-motion` permanece apenas na TUI), acessibilidade por HTML semântico/ARIA e fontes Archivo/Archivo Black/JetBrains Mono (OFL) self-hosted. A tela Ferramentas edita também os esforços do roteamento por decisão da FR-M7a (`efforts`/`default_effort`/`effort_instructions`, `routes[].effort` → `reasoning.effort`).
- Integração desktop pendente/complementar: tray via `ksni` (`StatusNotifierItem`) ainda não presente; tema claro/escuro é preferência local da GUI (`gui.json`, sem leitura de `kdeglobals`/portal); notificações do daemon para aprovações e Jobs (`notify-send`). Ícones hicolor + `.desktop` já empacotados.
- **Portão:** suíte automatizada sem abrir janela — `cargo test -p kai-gui` (testes Rust do bridge/prefs/sons) + `npm test`/`npm run build` do frontend (vitest/tsc; `dist` versionado conferido) — + verificação visual nos breakpoints do CSS em 2 temas (larguras `480`, `900`, `1280`) + checklist manual no Plasma — troca de tema ao vivo, teclado/foco visível/ARIA, IME pt-BR, GUI fechada com alerta de aprovação chegando por notificação.

## Fase 4 — Autonomia agendada (Jobs)

- Scheduler do daemon: timers, watchers de arquivo, fila persistida com retoma segura pós-restart, perfis de Política por Job (fail-closed), revisão matinal do que foi negado.
- Notificações de início/fim/falha; `kai job ls/run/cancel`.
- **Portão:** Job que tenta Ação `Perguntar` é negado+registrado, nunca bloqueado-para-sempre nem executado.

## Fase 5 — Memória em arquivos, Skills e busca

- `kai-memory`: diretórios XDG de Memória/Skills, watcher+hash, chunking Markdown, FTS5/BM25 com citações, escrita do agente com CAS e proposta de mescla.
- Skills: carregamento validado, injeção com restrições, tipo de tarefa alimentando a Rota; exemplos versionados no repositório.
- **Portão:** usuário edita Memória à mão com a GUI fechada; próxima Run a encontra citada na resposta; escrita concorrente do agente não sobrescreve edição manual.

## Fase 6 — MCP bidirecional

- Cliente MCP atrás da fachada: stdio supervisionado primeiro, Streamable HTTP depois; namespace, tetos, proveniência, revisão de esquema novo.
- Servidor MCP próprio: leitura primeiro; ações governadas; HTTP opt-in loopback+token+`Origin`; profundidade de recursão e `sampling` conforme SPEC FR-X2.
- **Portão:** servidor externo malcomportado (stdout poluído, travado, crash-loop) é isolado sem derrubar o daemon; cliente externo não dispara Run autônoma.

## Fase 7 — Extensões WASM (autoria pelo agente)

- Host Wasmtime + mundo WIT próprio, manifesto de Capacidades, limites de runtime (fuel/epoch/memória).
- Pipeline FR-E2 completo (build isolado sem rede, testes, aprovação humana do pacote, hash pinado) e ferramentas de CLI para listar/revogar Extensões.
- **Portão:** cenário vermelho em teste — Extensão gerada pedindo capacidade não aprovada é bloqueada na linkagem; pacote adulterado (hash ≠ aprovado) não carrega.

## Fase 8 — Hardening de contenção e v0.1 empacotada

- Shell e tools sob bubblewrap (home RO exceto Workspace, rede por perfil) e/ou Landlock onde couber; só então a palavra "sandbox" entra na comunicação do produto.
- Auditoria exportável, backup/restore documentados e testados, `cargo audit`/revisão de dependências no CI local.
- **PKGBUILD de verdade:** fontes (tarball/git pinado), `cargo` offline/vendor conforme política do Arch, depende de `sqlite`/runtime mínimo; instala binários, unit `systemd --user`, `.desktop`, ícones, licenças; split `-git` opcional depois. Zero dependência AUR no caminho feliz.
- **Portão da v0.1 pública:** instalação limpa em CachyOS/KDE de referência → `kai doctor` verde → conversa com aprovação em daemon recém-subido, tudo sem tocar no repositório-fonte.

## Depois da v0.1 (nomeado, não planejado ainda)

Embeddings locais atrás da trait de recuperação (só com evidência de uso), migração MCP para a revisão stateless quando o ecossistema migrar, botões de ação em notificações, assinatura de Extensões, atalhos globais via portal quando estável.

## Fora do plano (decidido na sabatina)

Multiusuário; rede no daemon; swarm; marketplace; voz; automação de browser; commit automático em Git; telemetria de saída.
