# Reestruturação da GUI em Slint — design

Data: 2026-12-09 · Status: aguardando aprovação · Sucede o ADR-0014 (GUI em egui)

## 1. Intenção e motivo

A `kai-gui` atual (egui, 1.764 linhas em um único `main.rs`) é mal estruturada e tem
defeitos de comportamento. Exemplo confirmado: o botão ☰ não faz nada em largura
≥ 1180px, porque `sidebar_width_now` devolve 300px fixos nessa faixa
(`crates/kai-gui/src/main.rs`, `set_sidebar`/`sidebar_width_now`). A causa é
estrutural: regras de layout espalhadas por `if` em três faixas de largura.

O usuário quer:
- reescrever a GUI **inteira em Slint**, abandonando o egui;
- aspecto **premium**, com referência declarada: apps da Apple com **Liquid Glass**;
- **paridade total** com a CLI e a TUI: tudo que se configura ou faz por elas deve
  ser possível pela GUI;
- **toda a configuração editável pela GUI** (provedores, segredos, política), com
  **onboarding** guiado;
- **telas novas**;
- **widgets e gráficos gerados pelo modelo no chat**, interativos mas **não editáveis**
  (cliques e escolhas sim; campos de texto não);
- **efeitos sonoros**, criados com ElevenLabs.

## 2. Objetivos, não objetivos, antiobjetivos

**Objetivos**
- G1. Nenhum botão sem efeito: cada controle tem comportamento definido e testado.
- G2. Paridade de funcionalidade com CLI + TUI (tabela na seção 6).
- G3. Visual de vidro consistente em tema claro e escuro.
- G4. Configuração completa e segura pela GUI, via daemon.
- G5. Onboarding que leva um usuário novo de "nada configurado" a "primeira resposta".
- G6. Widgets/gráficos interativos gerados pelo modelo, renderizados com segurança.
- G7. Sons curtos, discretos, embutidos no binário, desligáveis.

**Não objetivos**
- Manter o egui ou dois toolkits convivendo.
- Refração real de lente do Liquid Glass (não é propriedade pronta no Slint; ver 5.1).
- Expor na GUI `mcp-serve`, `demo` e os atalhos `gui`/`tui`.
- Alterar o protocolo de forma incompatível para a CLI/TUI existentes.

**Antiobjetivos** (seria fracasso mesmo funcionando)
- Um botão desenhado pelo modelo que aprove uma Ação (ver 5.4).
- A GUI escrevendo arquivos de configuração ou segredos por conta própria.
- Segredos aparecendo em log, auditoria, screenshots de teste ou na própria tela após salvos.
- Animação/som que não respeite "reduzir movimento"/"silenciar".

## 3. Restrições

- Clientes dependem **só** de `kai-protocol` e `kai-client` (ARCHITECTURE.md): a GUI não
  importa `kai-store`, `kai-core` nem adaptadores.
- O daemon é dono de todo estado; fechar a GUI nunca cancela uma Run.
- Política falha fechada (ADR-0004); segredos via Secret Service (ADR-0008).
- Slint **1.19.1** é o release atual indexado; fixar versão exata no workspace.
- `backdrop-blur` e sombra interna **só existem no renderer Skia**; os outros renderers
  desenham sem blur. Skia passa a ser obrigatório para o visual.
- Blur é caro: refiltra os pixels sob o retângulo a cada redesenho. Limitar a quantidade
  e a área de superfícies com blur ao mesmo tempo.
- Portões do ROADMAP/NFR-7 continuam valendo: Orca navegando, IME pt-BR, escala 125%/150%
  sem corte, tema ao vivo. Nada disso foi verificado em Slint ainda.
- Texto da interface em português, com acentuação correta.
- **Licença do Slint não confirmada** (GPL/royalty-free/comercial); precisa ser verificada
  no site oficial antes de qualquer release.

## 4. Abordagens consideradas

**A. Estratégia de migração**
1. **De uma vez (escolhida).** Reescrever tudo e só substituir a GUI atual no fim.
2. Por fases em branch, substituindo cedo. Recomendada por mim; não escolhida.
3. Dois toolkits convivendo. Descartada.

O usuário escolheu A1. Risco aceito: semanas sem GUI utilizável e um erro de base
aparecendo tarde. **Minha decisão para mitigar** (a revisar): trabalhar em branch
`gui-slint`, manter o `kai-gui` egui intacto no `master` até o corte, e usar marcos
internos (base → paridade → configuração → widgets → sons) com checagem visual em cada um.

**B. Configuração**
1. A GUI edita YAML direto. Descartada (quebra a regra de que o daemon é dono do estado,
   não valida, não audita).
2. **Métodos novos no daemon (escolhida).** Leitura e gravação de provedores e política,
   segredos via Secret Service, com validação e auditoria. A CLI e a TUI podem usar os mesmos
   métodos.

## 5. Design

### 5.1 Visual premium (Liquid Glass aproximado)
- Superfícies de vidro: `Rectangle` com `background` translúcido, `backdrop-blur`, borda
  fina clara com alfa, gradiente suave e sombra interna (Skia).
- Fundo da janela com gradiente/formas coloridas por trás do vidro, para o blur ter o que
  mostrar.
- Tipografia, espaçamento e raios por **tokens** em um `global` Slint (cores, raios,
  espaçamentos, durações). Tema claro/escuro por esse global, com troca ao vivo.
- Animações declarativas (`animate`, `states`, `transitions`); `reduzir movimento` é uma
  propriedade global que zera durações e para laços decorativos.
- Responsividade por um único mecanismo de breakpoints (não `if` por faixa), com a
  navegação como componente que se adapta (barra lateral, ícones, drawer).
- Honestidade: o resultado é vidro fosco translúcido, não distorção de lente.

### 5.2 Estrutura do código
- `crates/kai-gui/ui/*.slint`: tokens, componentes (vidro, botão, cartão, lista, gráfico),
  uma tela por arquivo, janela principal.
- `crates/kai-gui/src/`: módulos separados por responsabilidade: conexão/protocolo
  (reaproveita `kai-client`), estado da aplicação, uma controladora por tela, áudio,
  renderização de widgets. Nada de arquivo único.
- Estado único e explícito; cada controle chama um callback com efeito testável.
- `kai-motion` segue servindo a TUI; a GUI não depende mais dele.

### 5.3 Telas
Conversa · Aprovações · Sessões · Jobs · Memória · Provedores · Ferramentas e roteamento ·
Tokens · Mídia · Daemon e diagnóstico · Auditoria · Configurações · Onboarding.
(Auditoria depende de existir fonte no protocolo; `run.get` é o candidato, a confirmar.)

### 5.4 Widgets e gráficos gerados pelo modelo
- O modelo emite um bloco declarativo (JSON) com vocabulário **fechado**: gráfico de linha,
  barra e pizza; tabela; cartão de métrica; lista de opções; botões.
- A GUI valida o bloco contra o esquema e desenha. Bloco inválido vira texto simples.
  Nenhum código do modelo é executado.
- Gráficos: especificação → SVG gerado pela GUI → `Image`. (A API de imagem por SVG/buffer
  foi vista na documentação Python/C++; a página Rust ainda precisa ser lida.)
- Clique vira uma mensagem do usuário ("escolhi: Plano B"), registrada como ação humana.
- **Regra dura:** widget do modelo nunca decide uma Aprovação. Aprovações existem só no painel
  próprio, mostrando o comando/diff/domínio exatos.
- Widget respondido fica travado. Sem campo de texto nem formulário editável.

### 5.5 Configuração e segredos (daemon)
- Métodos novos (nomes a definir): ler/gravar provedores (incluindo presets), ler/gravar
  regras de Política, definir/remover segredo no Secret Service, validar uma configuração
  (teste de conexão), e recarregar.
- Cada gravação é validada no daemon, auditada (sem valor de segredo) e confirmada ao cliente.
- Segredo digitado na GUI vai direto ao daemon, nunca é relido: a tela mostra só
  "configurado". Editar uma regra de política exibe o efeito antes de salvar.

### 5.6 Onboarding
- Assistente na primeira execução (e reabrível): daemon rodando → escolher provedor ou
  preset → informar chave → testar → primeira conversa. Termina quando há uma resposta real.
- Dicas contextuais nas telas novas. Pode ser pulado e retomado.

### 5.7 Sons
- Eventos: enviar, resposta concluída, aprovação pendente, erro.
- Arquivos curtos **embutidos** no binário, tocados localmente; funciona sem rede.
- Biblioteca de áudio é dependência nova (a escolher). Controle nas Configurações; respeita
  silenciar.
- Origem: o conector ElevenLabs desta sessão expõe voz, imagem e vídeo, mas não vi uma
  ferramenta de efeitos sonoros. A origem dos arquivos é uma questão em aberto.

## 6. Paridade com CLI + TUI

Métodos do protocolo hoje (35). A GUI atual usa 9. A nova cobre todos:

| Área | Métodos |
|---|---|
| Sessões | create, list, get, send, cancel, rename, take_control, ask |
| Aprovações | list, decide |
| Eventos / Runs | events.subscribe, run.get |
| Jobs | list, add, cancel |
| Memória | index, search |
| Provedores e ferramentas | provider.list, tool.list, routing.explain |
| Tokens | stats, retrieve, headroom_install, ponytail_install |
| Mídia | models, image, tts, transcribe, embed, describe, listen, decide, rerank |
| Daemon | status, doctor, shutdown |

Fora: `mcp-serve`, `demo`, `gui`, `tui`. Anexos de imagem e áudio no turno entram na Conversa.

## 7. Testes e aceite
- Cada controle com teste de comportamento (callback → chamada ao daemon → estado).
- Testes de contrato para os métodos novos do daemon (como `e2e*.rs`), incluindo falha fechada.
- Verificação visual por screenshot (plugin Slint) em larguras estreita, padrão e ampla, nos
  dois temas.
- Portão manual no Plasma/Wayland: tema ao vivo, Orca, IME pt-BR, escala fracionada.

## 8. Fica para o construtor
- Confirmar a licença do Slint e o modelo de distribuição.
- Nomes e esquemas exatos dos métodos novos; esquema do bloco de widgets.
- Biblioteca de áudio, formato dos sons e origem dos arquivos.
- Impacto do Skia no `PKGBUILD`, no CI e no tamanho do binário.
- Fonte de dados da tela de Auditoria.
- Orçamento de blur (quantas superfícies) para manter fluidez.

## 9. Riscos
- A1: sem entrega utilizável por muito tempo; erro de base descoberto tarde.
- Skia: build mais pesado e custo de renderização do blur.
- Acessibilidade (Orca/IME) não verificada em Slint.
- Segurança de configuração: erro aqui expõe segredos ou enfraquece a política.
