# Roadmap — kAI Assistant

Fases incrementais: cada fase termina **utilizável ou descartável com aprendizado**, nunca em "quase pronto". Nenhum código foi criado nesta etapa de design; este plano começa após a ratificação dos defaults da sabatina (`SABATINA.md`).

**Estado real da implementação (v0.1):** Fases 1, 2, 3 (GUI), 4, 5 e 6 implementadas e cobertas por testes (na Fase 6, a revisão de esquema de ferramenta MCP — nova/alterada pendente até aprovação explícita, hash persistido — foi implementada) (`cargo test --workspace`, integração com socket/SQLite reais e servidor MCP stdio real); Fase 0 teve os spikes de IPC e MCP concluídos e o toolkit da GUI consolidado em Slint 1.19 + Skia (ADR-0016, sucedendo egui/ADR-0014); Fase 8 tem o `PKGBUILD` validado por `makepkg` (build + `check()` + instalação) e o bubblewrap opt-in do shell (`shell.sandbox_bwrap`, default desligado); roteamento por modelo de decisão (rotas, guardas, confiança, cache e fallback), presets de planos (OpenCode Go, Ollama Cloud, MiniMax Token Plan, Kimi for Coding, Claude Agent com auth configurável e catálogo estático) e multimodalidade completa via OpenRouter (imagem, áudio, embeddings com busca híbrida, TTS, transcrição, decisions, rerank e filtragem de rota por modalidade) também foi implementada e testada offline; a otimização de tokens em três camadas (Ponytail, RTK, Headroom nativo/externo com CCR e ledger) foi implementada e medida; a Fase 3 (`kai-gui`) foi reescrita e implementada em **Slint 1.19 + Skia** (ADR-0016), com visual Liquid Glass claro/escuro ao vivo, 14 telas com paridade CLI/TUI, edição ao vivo de provedores/segredos/política pelo daemon, onboarding guiado, blocos interativos e gráficos SVG (`kai-widgets` sem poder de aprovação), 4 sons embutidos (ElevenLabs via `pw-play`/`paplay`/`aplay`), acessibilidade AccessKit e conformidade Slint Royalty-free 2.0 (`AboutSlint` na tela Sobre + selo "Made with Slint" no `README.md`), enquanto `kai-motion` segue restrito à `kai-tui`; a este núcleo somaram-se, implementados e testados: evidências na GUI (cartão de sessão compacto, dropdowns, `/skills`, modelo/esforço do compositor por turno e fatores do modelo no seletor de provedor), roteamento por categorias com editor em etapas na GUI (cadeias padrão/local, categorias próprias e modelo julgador com confiança/cache/fallback), rotas de mídia por caso de uso (`media.routes`, presets mesclados, CLI/GUI), limites dinâmicos com juiz de progresso e tetos absolutos como opt-in (`limits.dynamic_limits`, default fixo; evento `limits.extended`), descoberta de skills multi-raiz com precedência e `disable-model-invocation`, e o tray `StatusNotifierItem` via `ksni`; a Fase 7 (WASM) não foi iniciada. Notificações nativas seguem via `notify-send` do daemon (sem botões de ação); o shell continua sem sandbox por padrão — bubblewrap só com `shell.sandbox_bwrap: true` (opt-in).

**Definição de pronto de fase (geral):** testes automatizados do caminho feliz + do erro nomeado da fase; `kai doctor` enxerga o estado novo; nada de funcionalidade "escondida atrás de flag" sem issue.

## Fase 0 — Spikes com portão (timebox: 2 semanas)

Propósito: decidir com evidência as duas escolhas que a sabatina deixou condicionadas.

- **GUI spike (Slint vs Iced):** protótipo descartável de uma tela (conversa + painel de aprovação) nos dois toolkits, no Plasma/Wayland real. Critérios de aceite mensuráveis: tema trocado ao vivo (claro/escuro + accent) sem restart; leitura por Orca (árvore acessível presente e navegável); IME pt-BR funcionando no campo de entrada; escala 125%/150% sem corte; licença do Slint aceitável para o modelo de distribuição. Falha em acessibilidade ou licença reprova o candidato (fallback: o outro; falha dos dois reabre a decisão Qt — fora do escopo atual).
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

- `kai-gui` em **Slint 1.19 + Skia** (ADR-0016, sucedendo ADR-0014): Liquid Glass em tema claro/escuro ao vivo, 3 breakpoints (`<760px` gaveta, `760..1120px` trilho de ícones, `>=1120px` barra recolhível), 14 telas com paridade CLI/TUI (Conversa, Aprovações, Sessões, Jobs, Memória, Provedores, Ferramentas e roteamento, Tokens, Mídia, Daemon e diagnóstico, Auditoria, Configurações, Sobre e Onboarding).
- Edição ao vivo de provedores, segredos (Secret Service sem retorno de valor), política (com preview antes de salvar) e seções via RPC do daemon, onboarding guiado até a primeira resposta, widgets/gráficos declarativos (`kai-widgets`) que nunca aprovam ações, 4 sons embutidos (ElevenLabs), `Theme.reduce-motion` (`kai-motion` permanece apenas na TUI), AccessKit e conformidade Slint Royalty-free 2.0 (`AboutSlint` na tela Sobre + selo no `README.md`).
- Integração desktop: tray `StatusNotifierItem` via `ksni` implementado (ícones em `crates/kai-gui/assets/tray/`); pendente/complementar apenas a integração fina de tema/fonte do Plasma (`kdeglobals`/portal) além do `Palette.color-scheme` e as notificações do daemon para aprovações e Jobs (`notify-send`). Ícones hicolor + `.desktop` já empacotados.
- **Portão:** suíte automatizada (`i-slint-backend-testing` + testes de geometria/layout) + galeria visual em 2 temas × 3 larguras (`480`, `900`, `1280`) + checklist manual no Plasma — troca de tema ao vivo, Orca navegando, IME pt-BR, escala fracionada, GUI fechada com alerta de aprovação chegando por notificação.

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
