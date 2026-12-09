# ADR-0002: GUI em Slint como alvo, condicionado a portão de Fase 0 (fallback Iced)

Status: superseded in part by ADR-0014 (toolkit escolhido: egui; critérios do portão — acessibilidade, escala, tema — foram endereçados ali)

Nenhum toolkit Rust entrega tema Breeze fiel de verdade — isso é Qt/Kirigami (C++), rejeitado para a v1 por quebrar o "100% Rust" e dobrar a toolchain. Entre os candidatos Rust, Slint (1.x estável, AccessKit por padrão no winit, preview ao vivo) é o alvo, mas sua DSL `.slint` fere o "100% Rust" literal e sua licença tripla (GPLv3/Royalty-Free/comercial) precisa caber na distribuição. Iced (MIT, Rust puro) é o fallback, aceitando a ausência de AccessKit na versão estável e o estado pré-1.0. A escolha final sai de um spike de Fase 0 no Plasma real com critérios objetivos: acessibilidade por Orca, IME pt-BR, escala fracionada 125%/150%, tema ao vivo e aceite de licença.

Considered Options: Iced como alvo direto; egui (immediate mode, pobre para telas de aprovação complexas); Tauri/webview (quebra a premissa nativa, WebKitGTK/Wayland); Qt6+Kirigami via cxx-qt (tema perfeito, custo de dois ecossistemas).

Consequences: a GUI é a última superfície a ser construída (depois de CLI+TUI provarem o protocolo); tema Plasma é um adaptador nosso (portal + `kdeglobals`) qualquer que seja o toolkit; se o portão reprovar os dois candidatos, a decisão é reaberta com evidência, não com opinião.
