# Product

<!-- impeccable:product-schema 1 -->

## Platform

desktop

## Stack

Delegated: Tauri v2 (Rust) + React 19 + TypeScript + Vite. Escolha do agente por
maturidade do ecossistema web, custo de manutenção e fidelidade do design system;
o backend Rust fala apenas `kai-client`/`kai-protocol`, mantendo a invariante de
clientes finos do repositório.

## Users

Desenvolvedores e usuários técnicos que rodam o kAI Assistant na própria máquina
(Linux first, depois macOS/Windows) e passam o dia alternando entre conversar com o
agente, aprovar ou negar ações governadas, inspecionar sessões/jobs, ajustar
provedores e diagnosticar o daemon. Trabalho típico: uma sessão longa de
coding/ops no workspace, com pausas para decidir aprovações e conferir custos.

## Product Purpose

O kAI Assistant é um agente de IA local-first: um daemon central dono do estado
(SQLite + arquivos do usuário) e clientes finos (CLI, TUI, GUI) que falam um
protocolo único por socket Unix. A GUI é o painel de comando completo: paridade
com todos os métodos do protocolo relevantes a um cliente gráfico, incluindo
conversa com streaming, aprovações, sessões, jobs, memória, mídia, provedores,
ferramentas, tokens, auditoria e diagnóstico do daemon.

## Positioning

O agente roda na máquina do usuário, com política fail-closed e auditoria de toda
ação; nenhum dado de configuração ou segredo passa pela GUI — ela apenas pede ao
daemon, que valida, grava e audita. O produto é operável inteiramente offline com
o provedor `mock`, sem chave de API.

## Operating Context

- Daemon local em `$XDG_RUNTIME_DIR/kai/daemon.sock`; overrides `KAI_CONFIG`,
  `KAI_CONFIG_DIR`, `KAI_DATA_DIR`.
- A GUI inicia o daemon quando ele não está no ar e reconecta sozinha.
- Aprovações chegam como eventos com prazo; negar por timeout é o padrão.
- Configuração e segredos são editados pela GUI **através do daemon**
  (`config.*`, `secret.*`); segredos vão ao Secret Service e nunca voltam.
- Widgets declarativos do modelo (`kai-widgets`) são renderizados na conversa e
  nunca aprovam uma Ação.
- Uso em janelas de 900–1600px, em sessões longas; teclado e leitura são de
  primeira classe.

## Capabilities and Constraints

- Paridade funcional com a GUI Slint anterior (ADR-0016), exceto `mcp-serve`,
  `demo`, `gui` e `tui`.
- Clientes dependem apenas de `kai-protocol`, `kai-client` e `kai-widgets`; nunca
  de `kai-store`/`kai-core`/adaptadores. Só o daemon abre o SQLite.
- Protocolo aditivo, `PROTOCOL_VERSION=1`, frames de até 16 MiB.
- Política `Allow|Ask|Deny`; timeout de aprovação = negar; perfil `job` converte
  Ask em Deny.
- Shell MVP não é sandbox (ADR-0009) — a UI não pode prometer isolamento.
- Fontes embutidas (OFL), sem rede em runtime; sem telemetria.
- Tema claro e escuro; movimento reduzido respeitado; contraste WCAG AA (4,5:1
  para texto normal, 3:1 para texto grande).

## Brand Commitments

Nome `kAI Assistant`; tom direto, técnico e em português do Brasil na interface.
A identidade visual novo-brutalista é decisão explícita do dono do produto:
bordas pretas grossas, sombras duras deslocadas, cores primárias saturadas, zero
gradiente/vidro/desfoque. O antigo visual de vidro (ADR-0016) é anti-referência.

## Evidence on Hand

- `AGENTS.md`, `GLOSSARY.md`, `SPEC.md`, `ARCHITECTURE.md` — verdade do produto.
- `docs/adr/0016-gui-slint-skia-liquid-glass.md` — paridade e inventário da GUI
  anterior; `crates/kai-gui/src/screens/*.rs` e `crates/kai-gui/ui/screens/*.slint`
  — comportamento e conteúdo reais a preservar.
- Provedor `mock` offline: conversa, aprovação e auditoria exercitáveis sem chave.
- Sem depoimentos, métricas de marketing ou dados de clientes; não inventar.

## Product Principles

1. O daemon é a única fonte de verdade operacional; a GUI pede, mostra e audita.
2. Toda ação perigosa é visível, classificada e decidível — nunca escondida.
3. Operação offline e local-first vem antes de conveniência de nuvem.
4. A interface é uma bancada de trabalho: densa, legível, previsível, sem enfeite
   que dispute atenção com o conteúdo.
5. Paridade honesta: nada de botão que promete o que o daemon não faz.

## Accessibility & Inclusion

WCAG 2.1 AA; navegação completa por teclado com foco visível; `prefers-reduced-motion`
e preferência interna de movimento reduzido; alvos de toque ≥ 44px; texto redimensionável;
não depender de cor isolada para estado (sempre cor + rótulo/ícone).
