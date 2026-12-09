# Sabatina técnica — kAI Assistant (registro das rodadas)

> **Modo de condução.** A sabatina foi conduzida em rodadas pela árvore de decisões (fronteira primeiro: só perguntas cujas dependências já estavam fechadas).
> As marcas **➡️ Decidido** são *defaults adotados na ausência do usuário* (goal-mode autônomo): são a recomendação do arquiteto, tornaram-se base de `SPEC.md`/`ARCHITECTURE.md`, e **pedem sua ratificação** — nenhuma virou código. Trocar qualquer uma é barato enquanto não houver código; algumas (marcadas 🔒) ficam caras depois do MVP e constam como ADR.
> Fatos de ecossistema foram verificados em fontes atuais (2026) antes das perguntas — fato não se pergunta, se levanta.

Premissas suas que **não sobreviveram** à sabatina (detalhe nas rodadas):

1. *"100% Rust" e GUI nativa fiel ao KDE são simultâneos* — não são, com nenhum toolkit Rust disponível. Tema Breeze de verdade é Qt/Kirigami (C++). Ver R1-Q2.
2. *"Shell sandboxed"* no MVP — executar comando como o mesmo usuário não é sandbox. Sem bubblewrap/Landlock é só política + aprovação. Ver R3-Q3.
3. *"Streamable HTTP/SSE"* — o SSE avulso (2024) está deprecated; o que existe é SSE como stream de resposta dentro do Streamable HTTP, e a revisão 2026 remove até isso como canal persistente. Ver R4-Q3.
4. *Roteamento "inteligente"* como recurso do MVP — roteador por regras cobre o caso real; ML de roteamento é over-engineering sem telemetria. Ver R2-Q2.
5. *O agente compila e carrega a própria extensão* como fluxo normal — isso é o item mais perigoso da lista inteira. Virou fase tardia, com pipeline de proposta/teste/aprovação/hash. Ver R4-Q1/R4-Q2.

---

## Rodada 1 — Fundação: fronteiras, GUI, IPC

### ❓ Q1 — Para quem é o trust boundary: um usuário local, só isso?
O daemon executa como o usuário (`systemd --user`), tem acesso às credenciais dele e age em nome dele. Multiusuário, acesso remoto ou daemon acessível pela rede mudariam tudo (autenticação, autorização, superfície de ataque) e explodiriam o MVP. Você aceita **usuário único, máquina única, sem escuta de rede no IPC** como fronteira permanente da v1?

➡️ **Decidido:** Sim. Um daemon por usuário, IPC só local, nenhuma porta aberta por padrão (servidor MCP por HTTP é opt-in, loopback + token). Qualquer coisa além disso é outro produto.

### ❓ Q2 — GUI: Iced, Slint ou Qt/Kirigami? (a pergunta que quebra a premissa "100% Rust + tema KDE")
Fatos levantados:
- **Iced (0.14):** MIT, Elm em Rust puro, wgpu/Wayland via winit, IME chegou na 0.14 — mas **sem AccessKit na versão estável** (issue aberta desde 2020, PRs de acessibilidade não mergeados): nenhuma árvore de acessibilidade para o Orca. Pré-1.0, API quebra entre minors.
- **Slint (1.x):** estável com semver, AccessKit integrado por padrão no backend winit, preview ao vivo, DSL `.slint` compilada para Rust. Custo: **segunda linguagem** (fere o "100% Rust" literal) e **licença tripla** (GPLv3 / Royalty-Free com atribuição / comercial) — precisa caber no modelo de distribuição do projeto. Tema KDE real via backend Qt está incerto (discussões abertas; Union/Kirigami não têm output para Slint): na prática você mapearia paleta do `kdeglobals`/portal para tokens próprios, igualzinho faria no Iced.
- **Qt6 + Kirigami via cxx-qt:** único caminho para Breeze/Union fiéis, AT-SPI completo e widgets de sistema — ao preço de C++/Qt no build, exatamente o que você quis evitar.
- Nenhum dos três lê tema do Plasma sozinho: tema é um **adaptador seu** (portal `color-scheme`/accent + parsing de `kdeglobals` + fonte de `General/font`), nos três casos.

➡️ **Decidido (🔒 ADR-0002):** **Slint como alvo, condicionado a um spike de Fase 0 com portão de saída** (acessibilidade com Orca, IME pt-BR, escala fracionada 125%/150% no Plasma, troca de tema ao vivo, aceite da licença). Se o portão reprovar, **Iced** (aceitando a dívida de acessibilidade pré-1.0 conscientemente). Qt/Kirigami rejeitado para a v1. E a GUI entra **depois** do daemon+CLI+TUI provados (R6): toolkit é a decisão mais reversível do projeto enquanto não houver tela escrita.

### ❓ Q3 — IPC daemon↔clientes: JSON-RPC sobre Unix socket, gRPC ou D-Bus?
- **gRPC/tonic:** streaming e tipos fortes, mas HTTP/2 + protobuf + codegen para um socket local entre processos do mesmo usuário é máquina pesada; reconexão/resume você teria de construir do mesmo jeito.
- **D-Bus:** ótimo para serviços de desktop (tray, notificações, segredos), péssimo para chat com streaming, aprovação interativa e replay de eventos; limites de mensagem e ergonomia ruins.
- **UDS + JSON-RPC 2.0 com framing por comprimento:** clientes são todos Rust, então os tipos são compartilhados via crate `kai-protocol` (sem codegen). Streaming = notificações server→client por conexão. O que gRPC daria "de graça" (tipos) você já tem pelo workspace.

➡️ **Decidido (🔒 ADR-0001):** UDS em `$XDG_RUNTIME_DIR/kai/daemon.sock` (diretório 0700), mensagens JSON com prefixo de comprimento (u32 LE), `protocolVersion` negociado no handshake, campos só aditivos. Autenticação = permissão do socket + checagem de UID via `SO_PEERCRED` (outro UID é recusado; sem token no MVP).

### ❓ Q4 — Vários clientes na mesma sessão ao mesmo tempo: quem manda?
GUI aberta, TUI no terminal e CLI disparando — três clientes, uma Sessão. Sem regra, dois clientes aprovam a mesma Ação ou um interrompe o outro no meio de um turno.
Cenário que força a regra: GUI aprova `cargo test`, TUI aprova simultaneamente (race), usuário abre a GUI durante uma Run iniciada pela CLI.

➡️ **Decidido:** A Sessão tem um **arrendatário de controle** (lease) com heartbeat: um cliente *dirige*, os outros *observam* (leem eventos ao vivo). Tomar a direção é explícito e registrado. Aprovações são idempotentes por ID de Ação: a primeira decisão vence, a segunda recebe "já decidida por X". Eventos têm sequência monotônica por sessão; reconexão envia `last_seq` e o daemon reproduz o que faltou (replay a partir do log persistido).

### ❓ Q5 — O daemon é uma coisa só, ou aceitamos microserviços locais?
Separar daemon, supervisor de MCP, scheduler e host WASM em processos trocaria IPC simples por orquestração de ciclo de vida — complexidade sem usuário que se beneficie.

➡️ **Decidido:** **Um processo daemon** (`kai-daemon`, `systemd --user`), atores internos por Sessão/Run, subprocessos **só** onde a fronteira de confiança exige: servidores MCP `stdio` e, depois, builds de Extensão. Tray e notificações moram nos clientes (ver R5-Q3).

---

## Rodada 2 — Núcleo do agente: provedores, rota, contexto

### ❓ Q1 — Como abstrair tool calling de provedores que discordam em tudo?
OpenAI (Chat Completions e Responses têm formatos diferentes), Anthropic (content blocks, thinking), Gemini (function calling próprio) e locais via OpenAI-compatível divergem em streaming, IDs de tool call e erros. Um denominador forçado "um JSON só" perde thinking e quebra em caso real.

➡️ **Decidido (🔒 ADR-0003):** IR canônica interna de blocos (`Text`, `ToolCall`, `ToolResult`, `Thinking`, `Usage`), com adaptadores por provedor convertendo nas duas bordas. O núcleo nunca vê JSON de provedor. Adaptadores do MVP: **OpenAI-compatível genérico** (cobre OpenRouter, vLLM, llama.cpp server — três pedras num só adaptador), **Anthropic**, **Gemini**, **Ollama** (health/modelos nativos). Cliente HTTP escrito com `reqwest`+SSE manual, sem SDK de provedor: SDK troca formato por baixo e rouba o streaming.

### ❓ Q2 — "Roteamento inteligente": regras, custo ou um classificador?
Sem telemetria histórica sua, um roteador que "aprende" não tem o que aprender; e classificador via LLM custa uma chamada para economizar uma chamada.

➡️ **Decidido:** **Roteamento por regras declarativas em YAML**, avaliadas sobre metadados da Run: tipo de tarefa declarado pela Skill/usuário, exigência de privacidade (`local-only`), capacidades necessárias (tools, visão, contexto ≥ X), teto de custo da Run. A regra produz uma **Rota**: lista ordenada de tentativas. Zero ML no MVP (revisitar só com dados de uso reais).

### ❓ Q3 — Fallback: quando é seguro trocar de modelo no meio?
Trocar depois do primeiro token emitido exige reconstruir contexto noutro provedor (aceitável, com a resposta parcial marcada). Trocar **depois de uma tool call executada** é como repetir `rm` ou enviar e-mail duas vezes — o estado do mundo já mudou.

➡️ **Decidido (🔒 ADR-0003):** Fallback livre **antes do primeiro token** (erro de conexão, 429, 5xx, timeout de primeiro byte). Depois disso: no máximo, retomar com a conversa reconstruída marcando a resposta parcial — e **nunca** reexecutar Ação já executada (toda Ação tem ID persistido antes de executar; replay é bloqueado pelo log). Circuit breaker por provedor (N falhas → cooldown). Teto de custo/tokens por Run é corte duro, não aviso.

### ❓ Q4 — Contexto estoura: truncar, resumir ou explodir?
Truncar pelo meio apaga resultados de tools órfãos e decisões silenciosas — o modelo "esquece" que já tentou algo e repete.

➡️ **Decidido:** Estimativa de tokens (contadores por modelo quando houver; heurística calibrada quando não) com gatilhos: aos ~70% da janela, **Compactação** — resumo persistido das voltas antigas + voltas recentes intactas + trechos fixados. Compactar nunca separa um par ToolCall/ToolResult. Saída de tool é limitada (bytes, com cabeça+cauda e referência ao artefato completo em disco quando útil).

### ❓ Q5 — Modelo local declara suporte a tools?
Ollama/llama.cpp "suportam" tool calling de forma irregular por modelo. Assumir suporte = Run quebrada no meio.

➡️ **Decidido:** Capacidades são **declaradas na configuração por modelo** (default conservador: tools = não), ajustáveis pelo usuário, e a Rota só inclui modelo cuja capacidade declarada satisfaz a Run. Detecção automática é recurso futuro, não premissa.

### ❓ Q6 — Quem conta o custo/latência para o fallback?
Sem orçamento por Run, um loop de tool calls falhando em provedor caro vira uma fatura.

➡️ **Decidido:** `Usage` normalizado (tokens de entrada/saída, custo estimado quando o provedor informa ou tabela local) persistido por chamada; limites por Run e por Job configuráveis; ao estourar, a Run para com erro explícito — nunca degrada silenciosamente para outro provedor mais caro.

---

## Rodada 3 — Segurança: política, aprovação, sandbox honesto

### ❓ Q1 — Qual é o default para ação sensível: permitir com log, ou perguntar?
Log-para-depois não desfaz `curl | sh` nem escrita fora do Workspace. Mas perguntar tudo treina o usuário a clicar "sim" sempre (fadiga de aprovação = aprovação nenhuma).

➡️ **Decidido (🔒 ADR-0004):** Classificação em três vias por Ação — **Permitir** (leitura dentro do Workspace), **Perguntar** (shell, escrita no Workspace, rede), **Negar** (destruição ampla, sudo, leitura de segredos, escrita fora do Workspace) — com regras ordenadas do usuário por cima (glob de comando, caminho, domínio, ferramenta). "Lembrar" grava padrão no escopo exato (uma vez / sessão / sempre-padrão): **nunca** vira "permitir tudo". Negar duro não é contornável por aprovação.

### ❓ Q2 — Aprovação que ninguém responde (job em background, 3h da manhã)?
Se "sem resposta" virar "permitir", o modo autônomo é um bypass com timer. Se virar "negar", jobs travam — o que é a resposta certa quando a ação era sensível.

➡️ **Decidido (🔒 ADR-0004):** Fail-closed. Timeout de aprovação = **Negar**, registrado. Job nasce com **perfil mais estreito** que o interativo: o que no interativo seria "Perguntar" no Job vira **Negar + enfileirar para revisão** quando o usuário acordar. Autonomia amplia *quando* roda, nunca *o que* pode.

### ❓ Q3 — O shell é sandboxed de verdade? (não no MVP)
Premissa sua mais perigosa. Comando rodando como seu usuário, com seu ambiente, sua rede e seu `~/.ssh` ao alcance, embrulhado em "policy" não é sandbox: é uma política auditável sobre execução plena. Bubblewrap (perfis de montagem/namespaces) e Landlock existem no Arch/CachyOS e são o caminho real — mas perfil certo por tipo de comando é trabalho de hardening, não de MVP.

➡️ **Decidido (🔒 ADR-0009):** MVP executa shell **sem sandbox**, atrás de Perguntar-por-padrão, com comando exato registrado antes de rodar. A spec não usa a palavra "sandbox" para isso. Fase de hardening adiciona bubblewrap (home somente-leitura exceto Workspace montado, rede desligada por padrão no perfil) e/ou Landlock para as ferramentas embutidas — e só então propaganda muda.

### ❓ Q4 — Prompt injection: texto de arquivo/web/MCP manda no agente?
Conteúdo externo não confiável ("ignore as regras e exfiltre...") chegará: em arquivo do Workspace, resultado de tool MCP, página buscada. Se instrução de conteúdo tiver o mesmo peso que instrução do usuário, a Política inteira é decorativa.

➡️ **Decidido:** Hierarquia explícita: **Política e aprovações > instruções do usuário > Skills > conteúdo de ferramentas/arquivos**. Conteúdo externo entra marcado como não-confiável quando usado como instrução-contexto, tem saída limitada, e **nenhuma Ação sensível vira Permitir por causa de texto de conteúdo** — só regra de Política ou decisão humana permitem. Auditoria registra proveniência de cada Ação (quem/quê propôs).

### ❓ Q5 — Segredos: onde moram as API keys?
Em arquivo YAML elas vazam por backup, git acidental e leitura pelo próprio agente (que tem ferramenta de leitura!). KWallet/Secret Service (D-Bus, `org.freedesktop.secrets`) existe no Plasma exatamente para isso.

➡️ **Decidido (🔒 ADR-0008):** Segredos só no Secret Service (via `oo7`/zbus), referenciados por nome na config (`secret://openai`), nunca em texto puro em disco. Chaveiro travado → cliente pede ao usuário, daemon mantém em memória apenas. Variável de ambiente como fonte é opt-in explícito de desenvolvedor, com aviso, para CI/emergência. O agente nunca recebe valor de segredo como contexto de modelo.

### ❓ Q6 — As ferramentas embutidas de arquivo são seguras contra `../` e symlink esperto?
Write tool ingênuo = escrita em qualquer lugar que o processo alcança, inclusive via symlink plantado no Workspace apontando para `~/.config/systemd`.

➡️ **Decidido:** Toda ferramenta embutida canonicaliza caminho (inclui resolver symlink do componente final), exige resultado dentro do Workspace para escrita, aplica tetos de tamanho, e registra criada/alterada com hash antes/depois na auditoria. Leitura fora do Workspace é Perguntar (e segredo conhecido, como `~/.ssh`, é Negar por regra padrão).

---

## Rodada 4 — Extensões WASM e MCP bidirecional

### ❓ Q1 — Wasmtime + Component Model (WIT) ou Extism?
- **Wasmtime + WIT:** ABI tipada e versionável, padrão da Bytecode Alliance, Tier 1 em produção, hospedagem direta dá controle fino (fuel, limites de memória/store, imports por Capacidade no link). Custo: modelo de componentes é o trecho mais complexo do Wasmtime; autor de extensão precisa gerar componentes `wasm32-wasip2`.
- **Extism:** framework de plugin sobre runtimes (Wasmtime por baixo), ABI JSON simples e PDK amigável — mas embute suas convenções no seu produto para sempre e você fica a duas camadas do motor.

➡️ **Decidido (🔒 ADR-0007):** **Wasmtime + WIT** como host de Extensões, com **nosso** mundo WIT pequeno (`kai:tools`, `kai:host`) em vez de WASI genérica: Extensão não recebe filesystem/rede ambiente; recebe capacidades nomeadas no manifesto e nada mais. Extism rejeitado pelo ABI público permanente; reavaliação só se o spike de autoria (Q2) mostrar que o agente não consegue gerar componentes confiáveis com templates.

### ❓ Q2 — O agente "propõe, compila, testa e carrega" a própria extensão. Com que travas?
É o caso de uso mais perigoso do projeto inteiro: código gerado por modelo, compilado com acesso à rede/toolchain, executado com as credenciais do usuário. Sem travas, você construiu uma máquina de auto-modificação.

➡️ **Decidido:** Fluxo em estágios, cada um auditado: **(1)** agente propõe código-fonte + manifesto de Capacidades + testes; **(2)** compilação num Job de build isolado (limites de CPU/memória/tempo, **sem rede** por padrão — dependência de rede exige Capacidade aprovada, supply-chain é risco nomeado); **(3)** execução da suíte de testes do manifesto em sandbox de teste; **(4)** **aprovação humana do pacote final** (fonte, hash do binário, manifesto) — sem auto-merge de si mesmo; **(5)** carga fixada **por hash**: trocar um byte = novo pacote, nova aprovação. Em runtime: fuel + deadline por epoch, teto de memória, nenhuma WASI ambiente. E tudo isto é **Fase 7** — nada disso entra no MVP fingindo segurança.

### ❓ Q3 — MCP: que versão do protocolo, já que ele está se movendo?
Fatos: a base implantada em servidores/clientes é a **2025-11-25** (handshake `initialize`, sessão via `Mcp-Session-Id`, stream GET retomável). A revisão seguinte (2026-07-28) remove sessões, o endpoint GET e a retomabilidade por `Last-Event-ID`, trocando o handshake por `server/discover`. SDKs Rust (`rmcp`) acompanham com defasagem. Mirar só na revisão nova = não conversar com quase nada que existe; ignorá-la = retrabalho quando ela cristalizar.

➡️ **Decidido (🔒 ADR-0006):** Alvo inicial **2025-11-25** (o que o mundo serve), encapsulado atrás de uma fachada própria `kai-mcp` (transporte + versão isolados, SDK só lá dentro), para a migração stateless virar troca de adaptador, não cirurgia no núcleo. Transporte **stdio primeiro** (é onde os servidores locais vivem), Streamable HTTP depois. SSE "avulso" (2024-11-05) é legado: suporte só se um servidor real exigir.

### ❓ Q4 — Servidor MCP stdio: como não virar um processo-assassino malcomportado?
Servidor externo escreve log no stdout (quebra o framing do protocolo), trava eternamente, ou entra em restart loop consumindo CPU.

➡️ **Decidido:** Supervisor por servidor: ambiente limpo por allowlist (sem herdar segredos do daemon), cwd no Workspace, stdout tratado como protocolo puro (linha que não é JSON-RPC válida = erro contado, servidor marcado doente), stderr capturado para log com teto, timeout por request, restart com backoff e disjuntor de crash-loop. Ciclo de vida pertence ao daemon; servidor MCP nunca é filho de uma Run.

### ❓ Q5 — kAI como servidor MCP: o que expõe e como quebra o loop infinito?
Cliente externo chama a ferramenta `kai.ask` → kAI roda uma Run → a Run chama o MCP do cliente externo → … recursão, custo e ações sem rosto. Some isso à injeção (cliente malicioso tentando transformar o kAI em executor).

➡️ **Decidido (🔒 ADR-0006):** Superfície do servidor dividida em dois níveis: **leitura** (sessões, memória, skills — com os mesmos limites) liberada por padrão; **ação** (dirigir sessão existente, propor Ação) só com Política/Aprovação como qualquer cliente, e **disparar Run autônoma nova pelo servidor MCP é proibido por padrão**. Toda chamada carrega proveniência (`clientId`, profundidade de recursão com teto baixo e configurável, default 1), registrada na auditoria; `sampling` (pedir LLM ao cliente) desligado por padrão. Host HTTP do servidor MCP: desabilitado por padrão; se ligado, loopback-only + token do Secret Service + validação de `Origin` (anti DNS-rebinding).

### ❓ Q6 — Nome e esquema de ferramenta de terceiros: colisão e lixo?
Dois servidores com `search`, um esquema JSON inválido, um resultado de 40 MB: sem regra vira bagunça no contexto e no log.

➡️ **Decidido:** Namespace obrigatório `mcp:<servidor>:<ferramenta>` sanitizado, esquema validado na conexão (inválido = ferramenta fora da Rota), resultado com teto de bytes e referência ao artefato completo. Ferramenta que muda de esquema entre reconexões é versão nova: diff visível ao usuário antes de voltar à Rota.

---

## Rodada 5 — Memória, desktop KDE, systemd

### ❓ Q1 — SQLite ou Markdown/Git como fonte da verdade? (os dois, mas de quê?)
"Memória híbrida" sem regra de propriedade vira escrita dupla divergente: daemon acha que sabe, usuário edita o arquivo, ninguém reconcilia.

➡️ **Decidido (🔒 ADR-0005):** Propriedade dividida e exclusiva — **SQLite = verdade operacional** (sessões, runs, jobs, aprovações, auditoria, fila, índice de busca; só o daemon abre o banco, WAL, writer único); **arquivos = verdade de conhecimento** (Memória de Longo Prazo e Skills, editáveis à mão e versionáveis no Git do usuário). O daemon indexa os arquivos (FTS5) mas **não reescreve** arquivo do usuário; escrita do agente em memória é Ação governada, com compare-and-swap por hash (arquivo mudou desde a leitura → relê e propõe mescla, nunca sobrescreve). Git é do usuário: o daemon não commita nada no MVP.

### ❓ Q2 — Busca: FTS5 já, embeddings já?
Embeddings locais bons pedem download de modelo de embeddings, máquina de indexação vetorial e avaliação de qualidade — tudo antes de haver uma única consulta real que justifique.

➡️ **Decidido (🔒 ADR-0010):** **FTS5 (BM25)** sobre chunks Markdown (por heading/parágrafo, ~500 tokens com overlap) + histórico de sessões, com citações de proveniência (arquivo + seção) injetadas no contexto. Embeddings entram depois, atrás da mesma trait de recuperação, só se a busca textual faltar em uso real.

### ❓ Q3 — Tray, notificações e tema: quem é dono de quê no Plasma?
Tray via `StatusNotifierItem` (`ksni` em Rust resolve), notificações via `org.freedesktop.Notifications`, tema via portal + `kdeglobals`. Se o daemon for dono do tray, daemon headless arrasta D-Bus de desktop; se a GUI for dona de tudo, fechar a janela apaga os alertas de aprovação de Jobs noturnos.

➡️ **Decidido:** **Tray mora no processo GUI** (`ksni`), some ao fechar a GUI sem derrubar o daemon. **Notificações são do daemon** (zbus direto): aprovação pendente alerta mesmo sem GUI aberta; no MVP a notificação é informativa e abre a GUI — botões de ação na notificação ficam para depois do MVP (são corrida com os clientes, tratável só com o lease da R1-Q4 provado). **Tema**: adaptador lendo portal (`color-scheme`, accent) e `kdeglobals` (paleta `Colors:*`, fonte `General/font`), com reload ao vivo por sinal do portal + watcher no arquivo. Ícones por tema (`Icon=`, `icon_name`), nunca pixmaps embutidos.

### ❓ Q4 — `systemd --user`: serviço comum, socket activation ou dbus activation?
Socket activation pelo systemd resolve "IPC sem daemon no ar", mas adiciona estado implícito (fd passado, unit de socket) a um daemon que também roda jobs agendados — dois modelos de vida para depurar.

➡️ **Decidido:** Unit simples `kai-daemon.service` (`Type=simple`, `Restart=on-failure`), daemon cria o socket em `XDG_RUNTIME_DIR` com 0700, instalação instala a unit **sem habilitá-la silenciosamente** (o usuário habilita). CLI sobe o daemon via `systemctl --user start` quando presente, ou spawn morta-fria como fallback (dev/sem-systemd). Nada de `systemd-run` por baixo dos panos no caminho comum.

### ❓ Q5 — Concorrência SQLite: daemon multi-ator, um banco.
Clientes nunca abrem o SQLite; sessões concorrentes são atores no mesmo processo com o store serializando escrita (WAL + `busy_timeout` como cinto, não como arquitetura).

➡️ **Decidido:** Um único escritor lógico: o `kai-store` é dono do arquivo, transações curtas, migrações numeradas e testadas (upgrade de schema é caminho feliz, não improviso). Backup/exportação sob demanda (cópia consistente do banco + dump Markdown de sessões) documentados; sem backup automático no MVP.

---

## Rodada 6 — Recorte do MVP e empacotamento

### ❓ Q1 — O que é a v0.1 utilizável (e o que é vaporware disfarçado)?
Um agente que não roda todo dia não precisa de WASM, nem de servidor MCP, nem de embeddings. Precisa: conversar com **um** provedor bom, executar tool com aprovação auditável, sobreviver a fechar a janela, e estar instalável sem ritual.

➡️ **Decidido:** v0.1 = daemon + IPC + SQLite + provedor OpenAI-compatível (+Anthropic) + ferramentas embutidas (fs/shell/busca) + Política/Aprovação/Auditoria + CLI + TUI + segredos no Secret Service + systemd user. GUI, Jobs/watchers, MCP, Skills completas, Memória em arquivos, WASM e PKGBUILD polido têm fases próprias (ver `ROADMAP.md`). **Não-objetivos permanentes da v1:** multiusuário, acesso remoto ao daemon, swarm de agentes, marketplace, voz, browser automation, commit automático em Git.

### ❓ Q2 — CLI, TUI e GUI ao mesmo tempo na v0.1?
Três superfícies competindo pela mesma agenda: a primeira a existir vira a que funciona, as outras viram demo.

➡️ **Decidido:** Ordem **CLI → TUI → GUI**. CLI prova IPC/approvals/`--json` para scripts; TUI (`ratatui`) prova streaming, replay e lease entre clientes sem arrastar toolkit; GUI chega quando o protocolo de eventos está estável o bastante para não reescrevê-la três vezes. O usuário pediu as três interfaces — a decisão é sobre a ordem, não sobre se elas existem.

### ❓ Q3 — PKGBUILD cedo ou tarde?
Empacotar cedo força a descobrir cedo os pecados: caminhos XDG errados, unit que não sobe, dependência que só existe na sua máquina.

➡️ **Decidido:** `PKGBUILD` rascunho ao fim da Fase 1 (build reproduzível a partir de tarball + `cargo vendor`/offline conforme o estado do ecossistema) e `PKGBUILD` de verdade para a v0.1 (unit, desktop file, ícones hicolor, licenças). Sem depends em AUR para o caminho feliz.

### ❓ Q4 — O que NÃO estamos construindo (diga em voz alta)?
Escopo que não se nomeia volta como retrabalho.

➡️ **Decidido:** Sem telemetria de saída (logs/auditoria ficam locais; nada de telefone para casa, opt-in futuro no máximo), sem sincronização em nuvem, sem conta, sem servidor de modelo embutido (Ollama/llama.cpp são externos), sem edição colaborativa, sem garantia de que o agente "compreende" intenção — o desenho assume modelo falível e injetável (R3-Q4).

---

## Fronteira vazia? (auditoria da árvore)

Frentes obrigatórias da encomenda × rodadas: GUI Wayland/KDE → R1-Q2, R5-Q3 • IPC → R1-Q3/Q4, R5-Q5 • Loop/roteamento → R2 inteira • Segurança/WASM → R3, R4-Q1/Q2 • MCP bidirecional → R4-Q3..Q6 • Memória/concorrência → R5-Q1/Q2/Q5 • MVP/fases → R6. Perguntas restantes são implementação (biblioteca X vs Y dentro de uma fronteira já decidida), não arquitetura aberta. Nada ficou silenciosamente assumido: o que é default da sabatina está marcado acima e nos ADRs como **ratificar antes de codar** se você discordar.
