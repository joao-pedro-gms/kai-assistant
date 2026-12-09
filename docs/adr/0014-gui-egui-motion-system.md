# ADR-0014: GUI em egui com sistema de motion compartilhado (kai-motion); TUI animada com o mesmo vocabulário

Status: superseded por ADR-0016 (GUI reescrita em Slint) — sucedia ADR-0002 na escolha do toolkit; `kai-motion` continua valendo para a TUI

A GUI precisava de (a) animações diversas por ocasião, (b) responsividade real em várias
resoluções/escalas e (c) pintura customizada (pulsos, shimmer, caret, burst). Pesquisamos as
superfícies de animação disponíveis no ecossistema Rust em 2026:

- **Slint**: `animate` declarativo por propriedade (duration, delay, easing incl. `spring(bounce)`,
  iteration-count, direction), `states`/`transitions` e receita oficial de breakpoint responsivo
  (sidebar que colapsa por `reference-width < break-point`). Excelente para transições de
  propriedades, mas pintura arbitrária (burst de partículas, shimmer) não é o forte do modelo,
  e a licença tripla (GPL/Royalty-Free/comercial) continuava como fricção.
- **egui/eframe**: immediate-mode com `animate_value_with_time`/`animate_bool*` (interpolação
  retomada do ponto atual), easing em `emath` (PR #4630: `quadratic_out` e curva responsiva),
  AccessKit sempre ligado nas versões recentes, e `painter` livre para desenhos por ocasião.
  O crate `egui_animation` (30 curvas via `simple_easing`, `Collapse`, `animate_continuous`)
  foi **rejeitado** por acoplar à versão exata do egui; preferimos curvas próprias testáveis.
- **Ratatui**: o ecossistema oferece `throbber-widgets-tui`/`ratatui-spinner` e widgets
  `Gauge`/`LineGauge`/`Canvas`/`Sparkline`. Para manter **um** vocabulário de motion entre
  GUI e TUI (e reduced-motion de verdade), implementamos o relógio no nosso `kai-motion`
  em vez de depender de throbbers com semântica própria.
- **Referências de design adotadas**: tokens de duração/easing do Material Design 3
  (short 50–200ms, medium 250–400ms, long 450–600ms; emphasized/standard) e os padrões
  fade-through/shared-axis/fade do sistema de transições; curvas no espírito de easings.net
  e do easing `spring` do Slint.

Decisão: GUI em **egui 0.29 (eframe, glow, Wayland/X11, AccessKit)** com motion próprio
compartilhado com a TUI no crate `kai-motion` (`Motion` por ocasião + `Easing` + `MotionPrefs`).
Ocasiões: entrada de mensagem (fade+slide com stagger), approval (pulso de atenção),
loading (spinner + shimmer/skeleton), sucesso (burst), erro (shake), expandir/recolher
painéis (shared-axis) e troca de sessão (fade-through). Responsividade por breakpoints de
largura: <680px compacto (drawer), 680–1180px sidebar recolhível, ≥1180px com inspector;
o portão de acessibilidade do ADR-0002 é atendido via AccessKit do egui, e escala de tela
segue o fator de escala do compositor/fonte do sistema.

Considered Options: Slint (ótimo `animate`, mas pintura custom e licença pesam contra o caso
de uso); Iced (Elm puro, sem animação declarativa equivalente e sem AccessKit estável);
Tauri/webview (quebra "Rust nativo" e as animações virariam CSS de webview); depender de
`egui_animation`/throbbers (acoplamento de versão e duas semânticas de motion).

Consequences: GUI e TUI compartilham `kai-motion`, então uma nova ocasião se define uma vez;
o custo é manter o relógio próprio (testado) em vez de herdar timing de framework; egui é
immediate-mode — a GUI pede repaint enquanto anima e fica ociosa fora disso; tema claro/escuro
é manual (toggle persistido), sem leitura do portal do KDE nesta fase.
