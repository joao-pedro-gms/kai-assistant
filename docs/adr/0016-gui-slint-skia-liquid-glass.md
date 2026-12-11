# ADR-0016: GUI reescrita em Slint 1.19 + Skia, com vidro translúcido, paridade total e configuração pelo daemon

Status: superseded pelo ADR-0018 (GUI em Tauri v2 + novo-brutalismo) — histórico; sucedeu o ADR-0014 (egui) na época.

A GUI em egui (ADR-0014) cobria conversa e aprovações, mas não tinha paridade com CLI/TUI,
não editava configuração e não alcançava o visual pretendido (superfícies translúcidas com
desfoque, tokens, temas trocáveis ao vivo). A spec
`docs/superpowers/specs/2026-12-09-gui-slint-redesign-design.md` pediu: paridade com todos os
métodos do protocolo (exceto mcp-serve, demo, gui e tui), toda a configuração editável pela
GUI **através do daemon**, onboarding guiado, widgets/gráficos gerados pelo modelo que nunca
aprovam uma Ação, sons curtos desligáveis e teste de comportamento para cada controle.

Decisão:
- **Toolkit:** Slint `=1.19.1`, renderer **Skia** (único que faz `backdrop-blur` e sombra
  interna), backend winit (Wayland/X11), acessibilidade (AccessKit) ligada. Estilo base
  `fluent`, sobreposto por tokens próprios (`ui/theme.slint`: raios, espaçamento, tipografia,
  cores de vidro claro/escuro, durações zeradas com "reduzir movimento").
- **Licença do Slint:** opção *Royalty-free 2.0*: a tela **Sobre** mostra o `AboutSlint` e o
  README traz o selo "Made with Slint". Fontes Inter e JetBrains Mono embutidas (SIL OFL 1.1,
  licenças instaladas junto).
- **Arquitetura do cliente:** UI declarativa em `ui/` (um global `XState` por tela + componentes
  de vidro); em Rust, um controlador `Ctx` e uma controladora por tela em `src/screens/`. Um
  controle chama um callback → a controladora envia uma chamada etiquetada `"tela:ação"` ao
  `Backend` → a resposta ou um evento volta por `Ctx::handle` na thread da interface. O
  `ThreadBackend` faz cada chamada em sua thread (mídia/teste de provedor não travam as demais),
  com reconexão e batimento; ações locais (`local.*`: iniciar daemon, seletor de arquivos,
  abrir caminho) nunca tocam configuração.
- **Configuração:** a GUI nunca grava config nem segredos. O daemon ganhou `config.get`,
  `config.provider_upsert/remove`, `config.policy_set/preview`, `config.section_set`,
  `provider.presets/test`, `secret.set/delete/status`, `daemon.reload` e `audit.list`; cada
  gravação valida o `Config` inteiro, grava de forma atômica (0600 + `.bak`), audita sem
  valores e recarrega ao vivo (ou devolve `restart_required`). Segredos vão ao Secret Service
  só por STDIN (ADR-0008) e nunca voltam.
- **Widgets do modelo:** crate pura `kai-widgets` com vocabulário fechado em blocos
  ```` ```kai-widget ```` (linha, barra, pizza, tabela, métrica, escolhas, botões). Bloco
  inválido vira texto; gráficos viram SVG gerado pela GUI → `Image`. Clique vira mensagem do
  usuário ("escolhi: …") e o widget trava; nenhum widget decide Aprovação (só o painel de
  Aprovações). O daemon ensina o vocabulário só no perfil interativo; TUI/CLI mostram a versão
  em texto (`to_plain`/`PlainStream`).
- **Sons:** quatro WAVs curtos (enviar, resposta concluída, aprovação pendente, erro), gerados
  com ElevenLabs e embutidos; tocados por `pw-play`/`paplay`/`aplay` em processo filho (sem
  dependência nativa de áudio); desligáveis e com volume.
- **Testes:** backend de testes do Slint (`i-slint-backend-testing`) aciona controles pelo
  rótulo acessível contra um `FakeBackend`; cada controle tem teste clique → chamada → estado.
  `with_debug_info(true)` no build para que os elementos sejam encontráveis.

Considered Options: manter egui (sem desfoque real, paridade exigiria reescrever de qualquer
forma); Slint com renderer FemtoVG (sem `backdrop-blur`); Tauri/webview (quebra "Rust nativo");
rodio/cpal para áudio (traria cabeçalhos ALSA para CI/PKGBUILD); GUI gravando o YAML direto
(viola "daemon é dono do estado" e a auditoria).

Consequences: o build baixa binários pré-compilados do Skia (rede no build; binário maior);
`ratatui` subiu para 0.30 por conflito de `unicode-width` com o compilador do Slint; gravar
config pela GUI reescreve o YAML via serde e perde comentários (o original fica em `.bak`);
`kai-motion` fica restrito à TUI; sem `pw-play`/`paplay`/`aplay` a GUI fica muda sem erro.

## Emenda (2026-12-09): vidro contido

Uma crítica de design das telas renderizadas mostrou que o vidro em toda superfície, sobre um
fundo de formas coloridas, derrubava o contraste (abaixo de WCAG 1.4.3) e disputava atenção com
o conteúdo, em especial com as Aprovações.

Decisão:
- Translúcido e desfocado só na **navegação, no compositor e nas camadas sobrepostas**; cartões
  e página são planos e opacos. O fundo animado saiu.
- Paleta grafite neutra com **um único destaque**; texto e cores de estado atingem 4,5:1 nos
  dois temas (coberto por `tests/design.rs`).
- Opção escolhida num grupo usa o botão `selected`, distinto da ação principal.
- Sem botão "Negar sempre": o daemon só lembra regras de permissão, então o botão prometia o que
  não fazia. Negação permanente se faz por regra em Configurações.

Isto substitui o item G3 e a seção 5.1 da spec no que diz respeito a fundo e cartões.
