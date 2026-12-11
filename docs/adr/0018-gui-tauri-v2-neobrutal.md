# ADR-0018: GUI reescrita em Tauri v2 + webview, com design novo-brutalista

Status: accepted — substitui o ADR-0016 (Slint/Skia) como toolkit da GUI; o
ADR-0014 (egui) já estava supersedido. `kai-motion` continua restrito à TUI.

## Contexto

O ADR-0016 entregou uma GUI Slint com paridade funcional e visual de vidro
(backdrop-blur, cartões translúcidos). O dono do produto decidiu substituir esse
visual por **novo-brutalismo** e trocar o toolkit para **Tauri v2**: a GUI passa a
ser uma aplicação web embarcada (webview do sistema) com backend Rust, o que
permite iterar no design com CSS/React sem tocar no renderer, mantém os clientes
finos falando só `kai-protocol`/`kai-client`/`kai-widgets`, e deixa o design
system em arquivo versionado (`crates/kai-gui/DESIGN.md`).

Tauri já havia sido descartado no ADR-0002/0014/0016 por "quebrar a premissa
nativa" (WebKitGTK no Linux, animações em CSS). A decisão nova pesa o custo de
runtime (webview do sistema, binário maior, dependência de WebKitGTK 4.1) contra
a velocidade de iteração visual e a paridade de design system. O dono do produto
autorizou explicitamente a troca.

## Decisão

- **Toolkit:** Tauri v2 (Linux: WebKitGTK 4.1 + libsoup 3), janela nativa,
  `decorations: true`. O crate `kai-gui` é reescrito no lugar; o binário continua
  `kai-gui` para não quebrar `kai gui` (o CLI procura esse nome ao lado de `kai`).
- **Frontend:** React 19 + TypeScript + Vite, sem framework de UI de terceiros;
  CSS próprio com tokens do `DESIGN.md`. Ícones Lucide. Fontes Archivo/Archivo
  Black/JetBrains Mono embutidas (OFL), sem rede em runtime.
- **Arquitetura do cliente:** o frontend só chama comandos Tauri do próprio app.
  `rpc(method, params)` embrulha `kai_client::Client::call` em `spawn_blocking`;
  um conector em thread própria mantém a conexão, reconecta e emite
  `kai://connection`; eventos do daemon chegam por `kai://event`. `local.*`
  (iniciar daemon, abrir caminho, tocar som) e preferências da GUI ficam no lado
  Rust, fora do protocolo. Nenhuma tela importa `kai-store`/`kai-core`.
- **Segurança:** CSP estrita, sem `withGlobalTauri`, sem URLs remotas, comandos
  expostos só na capability `default`. O socket continua sendo a fronteira de
  confiança do daemon (diretório 0700). Segredos nunca entram no frontend; a GUI
  envia `secret.set` e recebe apenas status. Renderização de Markdown é sanitizada
  no cliente (DOMPurify) antes de injetar HTML.
- **Paridade:** todas as 14 telas da GUI anterior (chat, aprovações, sessões,
  jobs, memória, mídia, provedores, ferramentas/roteamento, tokens, daemon,
  auditoria, configurações, sobre, onboarding) com os mesmos métodos RPC e o
  mesmo contrato de eventos. `mcp-serve`, `demo`, `gui` e `tui` continuam fora.
- **Widgets do modelo:** o bloco ` ```kai-widget ` é parseado no frontend
  (`kai-widgets` foi desenhado para isso); SVG é gerado localmente. Widget nunca
  aprova Ação; clique vira mensagem do usuário.
- **Design:** novo-brutalismo declarado em `crates/kai-gui/DESIGN.md` (tinta
  preta, papel off-white, limão ácido de ação, cobalto/tomate/âmbar de estado,
  bordas 2–3px, sombras duras, cantos 0–2px, zero gradiente/desfoque). Tema claro
  padrão + escuro; `prefers-reduced-motion` e preferência interna respeitadas.
- **Build:** `frontend/dist` é gerado por `npm run build` e embutido no binário
  pelo Tauri. Para o pipeline cargo-only continuar funcionando, o `dist` é
  versionado e regenerado a cada mudança de frontend; o CI ganha um passo
  `npm ci && npm run build` e falha se o `dist` commitado divergir. O restante do
  pipeline (`fmt`, `clippy`, `test`, `build --release --bins`) não muda.
- **Testes:** testes Rust do bridge (mapeamento de erro, reconexão, comandos
  `local.*`) e testes de frontend (Vitest) para store/parsers (widgets, markdown,
  formatação). O teste visual usa o modo `mock` do frontend (fixtures reais) e
  captura de tela no navegador; o antigo `--gallery` do Slint é removido.
- **Documentação:** `AGENTS.md` passa a citar Tauri no lugar do pin Slint e a
  ordem do CI ganha o passo de frontend. O ADR-0016 permanece no histórico com
  status "superseded".

## Considered Options

- **Manter Slint e reestilizar** (novo-brutalismo em Slint): o visual anterior é
  exatamente o oposto do novo-brutalismo; o custo de reescrever a UI em Slint é
  comparável ao de portar para web, mas mantém um toolkit com pouca contratação
  de conhecimento e iteração mais lenta.
- **egui/iced:** já descartados nos ADR-0014/0002; sem paridade de layout e
  acessibilidade pior.
- **Aplicação web servida pelo daemon:** perde integração de desktop (iniciar
  daemon, diálogos de arquivo, abrir caminho) e amplia a superfície de rede.
- **Flutter/Qt:** dois ecossistemas e uma segunda linguagem; fora do escopo.
- **Ficar no Slint com o tema atual:** viola a decisão de produto (novo-brutalismo).

## Consequências

- Dependência de WebKitGTK 4.1 no Linux (≥ 2.40), já presente na máquina alvo;
  empacotamento passa a precisar das libs de runtime correspondentes.
- Binário maior e consumo de memória do webview; inicialização um pouco mais
  lenta que o Slint/Skia (medir e registrar).
- Ganho de iteração: CSS/DOM, ferramentas de design e testes visuais com o mesmo
  motor do WebKit; o design system fica auditável por arquivo.
- O pipeline de CI passa a exigir Node 22/npm no job de build; `cargo build`
  sozinho continua funcionando porque `frontend/dist` é versionado.
- `cargo test -p kai-gui` deixa de usar `i-slint-backend-testing`; os testes de
  comportamento migram para o bridge Rust + Vitest. Acessibilidade passa a ser
  responsabilidade do HTML semântico/ARIA do frontend.
- WebKitGTK e o protocolo continuam locais: a GUI não abre portas de rede; a
  única superfície é o socket Unix do daemon.
