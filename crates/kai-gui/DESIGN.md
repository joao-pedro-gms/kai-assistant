---
name: kAI Assistant GUI
description: Painel de comando local-first com identidade novo-brutalista de gráfica de protesto.
colors:
  paper: "#F2EFE6"
  surface: "#FFFDF7"
  ink: "#111111"
  ink-soft: "#3B3A34"
  ink-muted: "#6D6A5E"
  acid: "#C8F000"
  cobalt: "#2F4BFF"
  tomato: "#FF4D2E"
  tomato-ink: "#B42318"
  amber: "#FFC53D"
  success: "#0B6B3A"
  border: "#111111"
typography:
  display:
    fontFamily: "Archivo Black, Archivo, sans-serif"
    fontSize: "2rem"
    fontWeight: 400
    lineHeight: 1.05
    letterSpacing: "-0.01em"
  headline:
    fontFamily: "Archivo, sans-serif"
    fontSize: "1.375rem"
    fontWeight: 700
    lineHeight: 1.2
  title:
    fontFamily: "Archivo, sans-serif"
    fontSize: "1rem"
    fontWeight: 700
    lineHeight: 1.3
  body:
    fontFamily: "Archivo, sans-serif"
    fontSize: "0.9375rem"
    fontWeight: 400
    lineHeight: 1.5
  label:
    fontFamily: "Archivo, sans-serif"
    fontSize: "0.6875rem"
    fontWeight: 700
    lineHeight: 1.2
    letterSpacing: "0.08em"
  mono:
    fontFamily: "JetBrains Mono, monospace"
    fontSize: "0.8125rem"
    fontWeight: 400
    lineHeight: 1.5
rounded:
  sm: "0px"
  md: "2px"
  lg: "4px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "12px"
  lg: "16px"
  xl: "24px"
  2xl: "32px"
  3xl: "48px"
components:
  button-primary:
    backgroundColor: "{colors.acid}"
    textColor: "{colors.ink}"
    rounded: "{rounded.sm}"
    padding: "10px 16px"
    height: "40px"
  button-default:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.ink}"
    rounded: "{rounded.sm}"
    padding: "10px 16px"
    height: "40px"
  button-danger:
    backgroundColor: "{colors.tomato}"
    textColor: "{colors.ink}"
    rounded: "{rounded.sm}"
    padding: "10px 16px"
    height: "40px"
  input:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.ink}"
    rounded: "{rounded.sm}"
    padding: "10px 12px"
    height: "40px"
  card:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.ink}"
    rounded: "{rounded.md}"
    padding: "16px"
  nav-item-active:
    backgroundColor: "{colors.acid}"
    textColor: "{colors.ink}"
    rounded: "{rounded.sm}"
    padding: "8px 12px"
    height: "40px"
---

<!-- SEED: sistema estabelecido com o dono do produto antes da implementação; rerodar /impeccable document quando a nova GUI tiver código para capturar os tokens reais. -->

# Design System: kAI Assistant GUI

## Overview

**Creative North Star: "A Gráfica de Comando"**

O kAI Assistant é operado como uma gráfica de trabalho: formulários,
ordens de serviço, carimbos, tickets e etiquetas. A GUI é o balcão onde o
operador despacha o agente — cada Ação é um ticket, cada aprovação é um
carimbo, cada estado do daemon é uma etiqueta colada na parede. O material é
papel off-white e tinta preta; a cor é tinta de impressão saturada, aplicada
em blocos chapados, nunca em gradiente. O resultado deve parecer impresso,
não renderizado: bordas grossas, sombras sólidas deslocadas e tipografia
pesada carregam a hierarquia.

O visual antigo (vidro translúcido, desfoque, fundo animado — ADR-0016) é
anti-referência explícita. Nada de vidro, gradiente, `backdrop-filter`, sombra
suave ou canto arredondado genérico. A densidade é de ferramenta: tabelas,
listas e formulários legíveis em sessões longas, com um único gesto visual
forte por tela.

**Key Characteristics:**

- Papel off-white e tinta preta; cor só como tinta de sinalização.
- Bordas de 2px (controles) a 3px (contêineres e camadas), sempre visíveis.
- Sombras duras `Npx Npx 0` na cor da tinta; pressionar move o controle para dentro da sombra.
- Cantos retos (0–2px); nenhum pill, nenhum raio decorativo.
- Tipografia Archivo Black (títulos) + Archivo (texto) + JetBrains Mono (dados).
- Zero gradiente, zero desfoque, zero vidro; superfícies sempre opacas.
- Ação primária e seleção usam limão ácido; vermelho tomate é perigo/negação; azul cobalto é informação/links; âmbar é pendência/atenção.

## Colors

Paleta de tintas de impressão sobre papel: neutros quentes para o material,
três cores de sinal saturadas para função, e nada mais.

### Primary

- **Limão Ácido** (#C8F000): preenchimento da ação primária, item de navegação
  selecionado, foco de decisão positiva. Texto sempre em tinta preta. Nunca usar
  como decoração de fundo de página.
- **Tinta** (#111111): texto, bordas e sombras. É a cor estrutural; toda borda
  visível é tinta.

### Secondary

- **Cobalto** (#2F4BFF): links, dados informativos, seleção secundária e séries
  de gráfico. Em texto sobre papel, usar para links com sublinhado.
- **Tomate** (#FF4D2E): preenchimento de erro, negar, cancelar e Destrutivo, com
  texto preto. Para **texto** de erro sobre papel, usar Tinta Tomate (#B42318),
  que atinge 5,7:1; o tomate vivo é só preenchimento e borda.
- **Âmbar** (#FFC53D): pendência, aviso, "aguardando aprovação"; sempre
  acompanhado de rótulo textual.
- **Verde Sucesso** (#0B6B3A): confirmação e estado saudável em texto (5,7:1
  sobre papel); o preenchimento de sucesso usa o mesmo verde com texto branco.

### Neutral

- **Papel** (#F2EFE6): fundo da aplicação.
- **Superfície** (#FFFDF7): cartões, barras, campos e modais.
- **Tinta Suave** (#3B3A34): texto secundário sobre papel.
- **Tinta Muted** (#6D6A5E): legendas, metadados e placeholder; mínimo 4,5:1.

### Named Rules

**The Ink Border Rule.** Todo contêiner visível tem borda de tinta de 2px ou 3px.
Cartão sem borda não existe; separação por sombra suave é proibida.

**The Acid Is Action Rule.** Limão ácido é reservado para a ação primária e para
o item selecionado. Se duas coisas na mesma tela são ácidas, uma delas está errada.

**The One Accent Per Screen Rule.** Cada tela escolhe um papel de cor dominante
(ação, perigo ou informação); as outras cores aparecem só em etiquetas pequenas.

## Typography

**Display Font:** Archivo Black (fallback Archivo, sans-serif).
**Body Font:** Archivo (fallback sans-serif).
**Mono Font:** JetBrains Mono (fallback monospace).

Archivo Black é um grotesco de cartaz: largo, pesado, com presença de impresso.
Archivo mantém a mesma família em texto e interface, com pesos 400/500/600/700.
JetBrains Mono é usado só para dados, caminhos, IDs, custos e código — nunca como
fantasia "técnica" em prosa.

### Hierarchy

- **Display** (Archivo Black, 400, 2rem/1.05, tracking -0.01em): título da tela e
  do onboarding; no máximo uma vez por tela.
- **Headline** (Archivo, 700, 1.375rem/1.2): seções e cabeçalho de painel.
- **Title** (Archivo, 700, 1rem/1.3): título de cartão, item de lista e diálogo.
- **Body** (Archivo, 400, 0.9375rem/1.5, medida 65–75ch): texto corrente, chat,
  descrições e formulários.
- **Label** (Archivo, 700, 0.6875rem/1.2, tracking 0.08em, UPPERCASE): rótulos de
  campo, cabeçalho de tabela, metadados e etiquetas.
- **Mono** (JetBrains Mono, 400, 0.8125rem/1.5): IDs, custos, tokens, caminhos,
  horários e blocos de código.

## Layout

Grade de trabalho com trilho de navegação fixo (248px aberto, 64px recolhido),
barra superior de 56px e área de conteúdo fluida com padding de 24px. A janela
mínima é 900×640; abaixo de 1024px o trilho recolhe para ícones, abaixo de 768px
vira gaveta sobreposta. O conteúdo usa uma coluna principal de até 960px para
chat e formulários longos; painéis de dados podem ocupar a largura toda.

Ritmo de espaço em múltiplos de 4px: 8px dentro de grupos, 16px entre grupos,
24px entre seções, 32–48px acima de títulos de página. Mais espaço acima de um
título do que abaixo dele. Tabelas usam linhas de 44px; listas densas, 40px.

## Elevation & Depth

Profundidade é gráfica, não óptica: sombras são blocos sólidos deslocados na cor
da tinta, sem desfoque. Não existe elevação ambiente; existe empilhamento de
papel. A camada mais alta é sempre um cartão opaco com borda mais grossa e sombra
maior.

**Shadow Vocabulary**

- `shadow-control` — `2px 2px 0 #111`: botões, inputs e itens de navegação.
- `shadow-card` — `4px 4px 0 #111`: cartões, painéis e tickets.
- `shadow-overlay` — `8px 8px 0 #111`: modais, gavetas e popovers.
- `shadow-pressed` — `0 0 0 #111`: estado ativo, com `translate(2px, 2px)`.

**The Hard Shadow Rule.** Sombra só existe se for deslocada e sólida. Qualquer
`blur > 0` em sombra é um erro de sistema.

**The Press Rule.** Todo controle clicável responde ao clique movendo-se 2px na
direção da sombra e reduzindo-a a zero; a transição dura 120ms com
`--ease-snap`. O hover levanta 1px e aumenta a sombra para 3px — o controle
"descola" do papel antes de afundar.

## Movimento

Movimento é **mecânico e impresso**, não flutuante: papel entrando na mesa,
carimbo batendo, ticket saindo da impressora. Nada de parallax, mola genérica,
loop decorativo ou desfoque. A regra é: cada animação explica uma mudança de
estado; se não explica, não anima.

**Tokens**

- `--dur-1: 120ms` — hover, foco, press, seleção.
- `--dur-2: 180ms` — nav ativo, tabs, linhas, tickets.
- `--dur-3: 240ms` — entrada de tela, passos do onboarding, stagger de listas.
- `--dur-4: 340ms` — só o carimbo de aprovação.
- `--ease-snap: cubic-bezier(.2,.9,.25,1)` — feedback de controle.
- `--ease-out: cubic-bezier(.16,1,.3,1)` — entrada de conteúdo.
- `--ease-stamp: cubic-bezier(.2,1.25,.4,1)` — exclusivo do carimbo (único
  overshoot permitido).

**Coreografia**

- **Troca de tela:** a folha entra 8px de baixo para cima com fade, 220ms
  (`--ease-out`); o título da topbar entra 4px, 160ms. Nunca animar largura,
  altura ou margem.
- **Carimbo de aprovação:** entra de scale(1.55) rotate(-9°) e assenta em
  rotate(-2°), com a sombra batendo de 0 a 6px e voltando a 4px, 340ms
  (`--ease-stamp`). É o momento mais forte da interface.
- **Toasts:** entram da direita com 1° de rotação e assentam, 280ms.
- **Listas:** stagger de 24ms por item, teto de 240ms; só em listas que montam
  de uma vez. Mensagens novas do chat entram 160ms; o cursor de streaming pisca.
- **Onboarding:** cada passo desliza 10px + fade, 240ms; a trilha preenche com
  transição; o check final dá um pop curto.

**Movimento reduzido.** `prefers-reduced-motion` ou a preferência local
"Movimento reduzido" zera os tokens de duração, remove animações espaciais
(`screen-in`, `stamp-in`, `toast-in`, `rise-in`, `msg-in`) e mantém transições
de cor/borda em 80ms. O estado nunca depende do movimento para ser legível.


## Shapes

Cantos retos: `0px` em controles e etiquetas, `2px` em cartões e `4px` no máximo
em selos e carimbos. Bordas de tinta de 2px em controles, 3px em contêineres e
camadas. Nada de pill, círculo decorativo, `border-radius` grande ou recorte
orgânico. Ícones são SVG de traço consistente (Lucide, 1,75px), nunca emoji.

## Components

**Buttons.** Retangulares, rótulo UPPERCASE em Archivo 700 0.75rem com tracking
0.06em, altura 40px, borda 2px, sombra 2px. Primário: preenchimento ácido, texto
tinta. Padrão: superfície, texto tinta. Perigo: preenchimento tomate. Ghost: sem
sombra, borda 2px transparente que aparece no hover. Hover: fundo desloca para
uma versão 6% mais escura; Focus-visible: anel de 3px cobalto com offset de 2px;
Active: `translate(2px,2px)` e sombra zero; Disabled: opacidade 45% sem sombra.

**Inputs e formulários.** Superfície, borda 2px, altura 40px, padding 10×12px,
texto Archivo 15px. Label sempre visível acima do campo em Label UPPERCASE; nunca
placeholder como label. Ajuda em Tinta Muted 12,5px. Erro: borda tomate 2px +
mensagem tomate com ícone. Focus: anel cobalto 3px. Select e textarea seguem o
mesmo desenho; checkbox e toggle são quadrados, com marca preta.

**Cards e painéis.** Superfície opaca, borda 3px, sombra 4px, padding 16px,
cabeçalho com título e ação à direita separado por uma régua de 2px. Nunca aninhar
cartões; agrupar com réguas e cabeçalhos.

**Navigation.** Trilho de papel com itens retangulares; item ativo em ácido com
borda e sombra 2px; ícone 20px + rótulo; atalhos visíveis no tooltip. Cabeçalho
de grupo em Label Muted. O estado do daemon é uma etiqueta fixa com ponto de cor
+ texto (nunca só a cor).

**Approval Stamp (assinatura).** A decisão de aprovação é um carimbo: dois botões
grandes, `APROVAR` (ácido) e `NEGAR` (tomate), com o risco classificado em
etiqueta (Allow/Ask/Deny) e o comando em bloco mono. A decisão aplicada deixa um
selo girado -2° com borda 3px e texto "APROVADO"/"NEGADO" + horário. Widgets do
modelo nunca exibem carimbo.

**Action Ticket (assinatura).** Tool calls aparecem como tickets: cabeçalho mono
com nome da ferramenta e estado (`PROPOSTA`, `EXECUTANDO`, `OK`, `ERRO`), corpo
com argumentos em mono truncado, borda tracejada enquanto pendente e sólida
quando concluído.

**Chat.** Mensagens do usuário em superfície com borda 3px e sombra 4px, alinhadas
à direita, com o avatar em ácido; respostas do agente em texto sem caixa (o ticket
de ação é o objeto com borda); streaming com cursor de bloco piscando (respeitando
movimento reduzido); composer com borda 3px, botão de enviar quadrado e anexos
como etiquetas removíveis.

**Janela sem decoração nativa.** A topbar é a barra de título: à esquerda o
botão de trilho, a marca `kAI` em etiqueta ácida e o título da tela; à direita
os badges de estado, o tema e os três controles quadrados (minimizar,
maximizar/restaurar, fechar). A região central arrasta a janela e o duplo
clique maximiza; as bordas têm alças invisíveis de 4–10px para redimensionar.
No tema escuro os controles seguem os mesmos tokens; fechar ganha tomate só no
hover. Fora do Tauri (modo demonstração no navegador) os controles somem,
porque a decoração é do navegador.

**Assistente de configuração.** Conversa de entrevista com o papel de chat, mas
sem tickets: a resposta do agente vem em texto e as perguntas viram botões de
opção ou um convite ao compositor. Propostas são cartões com etiqueta do tipo,
resumo em 1–2 linhas, linhas `rótulo → valor` em mono para números/paths e
`<details>` para o JSON. Cada cartão tem **uma** ação primária (Aplicar) e o
Descartar como ghost; "já configurado" substitui Aplicar quando nada mudaria.
O campo de chave é um bloco separado, com borda de tinta e botão de chaveiro:
nunca vai para o histórico. A coluna lateral "Configuração atual" usa o mesmo
painel e checklist das outras telas, com links para Configurações/Projetos/
Provedores. No mobile, vira uma coluna e o painel desce para depois da conversa.

**Tables e listas.** Cabeçalho Label UPPERCASE sobre régua de 2px; linhas
separadas por régua de 1px; números em mono com `font-variant-numeric: tabular-nums`;
linha selecionada em ácido; ações à direita em ícones com rótulo acessível.

**Toasts e estados vazios.** Toast é um cartão pequeno com borda 3px e sombra 4px,
fixo no canto inferior direito, com ícone + texto e botão fechar; erro e aviso
persistem até dismiss. Estado vazio é um cartão tracejado 2px com ícone de traço
grande, título e uma única ação primária.

**Dark theme — turno da noite.** Fundo `#121210`, superfície `#22221E`, tinta
`#F2EFE6`, tinta suave `#C9C4B4`, muted `#B3AE9E`; bordas e sombras na cor da
tinta clara. Ácido `#D4FF3F`, cobalto `#7C8CFF`, tomate `#FF6B57`, âmbar
`#FFD166`. O contraste mínimo de 4,5:1 é verificado em ambos os temas.

## Do's and Don'ts

### Do:

- **Do** usar borda de tinta de 2–3px em todo controle e contêiner.
- **Do** usar sombra sólida deslocada (`2px/4px/8px 0` na cor da tinta) e remover a
  sombra no estado pressionado.
- **Do** reservar o ácido para a ação primária e o item selecionado.
- **Do** manter rótulos UPPERCASE em botões, etiquetas e cabeçalhos de tabela.
- **Do** acompanhar toda cor de estado com texto ou ícone (nunca cor sozinha).
- **Do** usar JetBrains Mono para IDs, custos, caminhos, tokens e código.
- **Do** verificar contraste 4,5:1 e foco visível em ambos os temas.

### Don't:

- **Don't** usar gradiente, `backdrop-filter`, vidro, desfoque ou sombra com blur.
- **Don't** usar `border-radius` acima de 4px, pill ou círculo decorativo.
- **Don't** aninhar cartões ou usar cartão sem borda.
- **Don't** usar emoji como ícone; usar Lucide em traço 1,75px.
- **Don't** usar ácido em dois elementos concorrentes na mesma tela.
- **Don't** substituir a densidade de ferramenta por hero/marketing ou números
  gigantes sem conteúdo.
- **Don't** animar com bounce/elástico; movimento é curto, seco e funcional.
