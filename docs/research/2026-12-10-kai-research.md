# Pesquisa de ferramentas — 2026-12-10

- **Foco:** cobertura geral
- **Resumo executivo:**
  A prioridade é encerrar o grupo de processos do shell: hoje o timeout e o cancelamento matam só o `sh`, e netos podem continuar escrevendo no Workspace.
  Em seguida vêm o teste do cliente MCP contra o SDK oficial `rmcp` (o leitor confunde requisição do servidor com resposta) e um ADR de migrações do SQLite, que ainda não versiona o schema.
  Os demais itens são ergonomia (TUI, CLI), spikes a medir e referências de design; nenhum deles pede reescrita.
  Fora das issues propostas, dois achados pedem conferência: possível pânico no `truncate` da saída do shell e `resolve_secret` aceitando valor literal como segredo.
- **Método:** busca em GitHub trending/API, This Week in Rust, Hacker News e awesome lists. A atividade foi verificada via API do GitHub, com corte em 2026-11-09; as datas abaixo vêm dessa etapa de coleta.

## Tabela-resumo

| Item | Tipo | Área (caminho) | Veredito |
|---|---|---|---|
| 1. rustix | crate | Ferramentas embutidas (`crates/kai-tools`) | Prioridade alta: incorporar |
| 2. rmcp | crate | MCP (`crates/kai-mcp`) | Incorporar como dev-dependency; corrigir o roteamento |
| 3. Especificação MCP 2026-07-28 | recurso | MCP (`crates/kai-mcp`) | Discutir ADR; não migrar ainda |
| 4. rusqlite_migration | crate | Persistência (`crates/kai-store`) | Discutir ADR; módulo próprio recomendado por enquanto |
| 5. pulldown-cmark | crate | Memória e Skills (`crates/kai-memory`) | Incorporar se superar o controle simples de fence |
| 6. Anthropic Sandbox Runtime | recurso | Ferramentas embutidas (`crates/kai-tools`) | Referência para o ADR de hardening |
| 7. ratatui-textarea | crate | TUI (`crates/kai-tui`) | Incorporar após mapear atalhos |
| 8. tui-markdown | crate | TUI (`crates/kai-tui`) | Spike antes de adotar |
| 9. ast-grep | crate | Ferramentas embutidas (`crates/kai-tools`) | Spike e medição |
| 10. gitoxide (gix) | crate | Ferramentas embutidas (`crates/kai-tools`) | Discutir ADR |
| 11. clap_complete | crate | CLI (`crates/kai-cli`) | Incorporar; baixa prioridade |
| 12. Agent Client Protocol | recurso | Protocolo IPC (`crates/kai-protocol`) | Discutir ADR; fora da v1 |
| 13. OpenAI Codex CLI | agente | Política e aprovação (`crates/kai-policy`) | Referência no ADR de hardening |
| 14. goose / oi-kit | agente | Loop do agente (`crates/kai-core`) | Monitorar por 3 meses |

---

### 1. rustix — crate

#### O que é
Bindings Rust seguros para syscalls Linux/POSIX (processos, sinais, sockets, fs) com erros tipados.

- URL: https://github.com/bytecodealliance/rustix
- Licença: Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT (crates.io 1.1.6)
- Atividade: `pushed_at=2026-11-30T22:50:23Z` (API GitHub; feed de commits confere). A versão 1.1.6 é de 2026-10-27, anterior à janela: a atividade se apoia no commit.

#### Por que é relevante
`run_shell` (`crates/kai-tools/src/lib.rs:420`) chama `child.kill()` no timeout e no cancelamento, o que mata só o `sh`. Netos podem seguir escrevendo no Workspace depois do Run encerrado, o que enfraquece o timeout prometido no ADR-0009.

#### Avaliação crítica
Premissa conferida no código: não há `process_group` no spawn.

- **Forte:** correção pequena e sem `unsafe` novo, com `Command::process_group(0)` da std e `kill_process_group` do rustix.
- **Fraco:** não alcança processo que chame `setsid`, e filhos em background de um comando que termina normalmente exigem decisão própria.
- O filho sai do grupo do daemon, então o encerramento do daemon precisa ser considerado.
- SO_PEERCRED é ganho marginal (o socket já é 0600 em diretório 0700) e fica como opcional.
- Não é sandbox.

**Achado lateral** na mesma função: `stdout`/`stderr.truncate(MAX_OUTPUT)` entra em pânico se o corte cair no meio de um caractere UTF-8. Vale issue própria, sem dependência nova.

#### Veredito
Prioridade alta: incorporar no `kai-tools` para matar o grupo de processos; SO_PEERCRED opcional.

#### Área do projeto
Ferramentas embutidas — `crates/kai-tools`

#### Issue proposta
````markdown
Título: Encerrar o grupo de processos do shell no timeout e no cancelamento

## Contexto
`run_shell` (crates/kai-tools/src/lib.rs) chama `child.kill()` no timeout/cancelamento, o que encerra o `sh` mas não os netos, que podem continuar escrevendo no Workspace após o fim do Run.

## Proposição
- Criar o filho com `Command::process_group(0)` (std, Unix).
- Adicionar `rustix` (feature `process`) em `[workspace.dependencies]` e matar o grupo com `kill_process_group`, mantendo `child.kill()` como fallback.
- Decidir e documentar o que fazer com filhos em background quando o comando termina normalmente.
- Opcional, em issue separada: conferir o UID do peer (SO_PEERCRED) no accept do daemon, como defesa em profundidade.
- Observação: o `truncate(MAX_OUTPUT)` da mesma função pode entrar em pânico fora de fronteira de caractere; corrigir à parte.

## Área afetada
crates/kai-tools (e crates/kai-daemon apenas para o item opcional).

## SPEC/ADR
SPEC FR-T3 e §6.3; ADR-0009. Isto corrige o timeout; não cria isolamento.

## Critérios de aceitação
- Teste: `sh -c 'sleep 30 & wait'` com timeout de 1 s retorna e o neto deixa de existir.
- Mesmo comportamento no cancelamento pelo usuário.
- Nenhum `unsafe` novo.
- Documentação não usa a palavra sandbox; limite do `setsid` registrado.
````

### 2. rmcp (SDK Rust oficial do MCP) — crate

#### O que é
SDK oficial do Model Context Protocol em Rust (tokio), cliente e servidor, stdio e streamable HTTP; implementa a spec 2026-07-28 mantendo compatibilidade com as anteriores.

- URL: https://github.com/modelcontextprotocol/rust-sdk
- Licença: Apache-2.0 para código novo, MIT para contribuições antigas (projeto em transição)
- Atividade: `pushed_at=2026-12-10T03:32:56Z` (API GitHub); release rmcp-v3.13.0 em 2026-12-09.

#### Por que é relevante
O cliente de `kai-mcp` é próprio e só é testado contra suposições do próprio código. O `rmcp` serve de servidor de referência independente.

#### Avaliação crítica
Conferido no código: o leitor roteia qualquer mensagem com `id` numérico para `pending`, sem olhar `method`. Uma requisição iniciada pelo servidor com id coincidente seria entregue como resposta (resultado Null), e as demais ficam sem resposta. O `initialize` só verifica se `protocolVersion` existe, não o valor.

- **Forte:** como dev-dependency não leva tokio ao binário.
- **Fraco:** acrescenta árvore de compilação nos testes e a API evolui rápido.
- O sentido correto do teste é o `rmcp` como servidor e o cliente do kAI sob teste.
- Trocar o cliente de produção fica fora; sampling e elicitation continuam recusados.
- O ADR-0006 já cita `rmcp` como candidato; a novidade é o uso como oráculo de conformidade da versão 3.x.

#### Veredito
Incorporar como dev-dependency do `kai-mcp`; tratar o roteamento de requisições do servidor como bug.

#### Área do projeto
MCP nos dois sentidos — `crates/kai-mcp`

#### Issue proposta
````markdown
Título: Testar o cliente MCP contra um servidor rmcp e responder requisições iniciadas pelo servidor

## Contexto
O cliente de `crates/kai-mcp` não tem teste contra implementação independente. O leitor trata toda mensagem com `id` numérico como resposta, mesmo quando é uma requisição do servidor (`method` presente).

## Proposição
- `rmcp` e `tokio` apenas em dev-dependencies (declarados em `[workspace.dependencies]`).
- Novo `crates/kai-mcp/tests/conformance.rs` com servidor rmcp como par do cliente do kAI, sem rede externa.
- Módulo ou ajuste mínimo para responder `-32601` a requisições do servidor não suportadas.

## Área afetada
crates/kai-mcp.

## SPEC/ADR
ADR-0006 (rmcp só dentro do kai-mcp; sampling desligado).

## Critérios de aceitação
- Casos: initialize, tools/list paginado, tools/call com isError, timeout.
- Requisição do servidor (roots/list, sampling, elicitation) recebe erro e nunca é confundida com resposta, mesmo com id coincidente.
- Tools continuam namespaceadas `mcp:<servidor>:<nome>`.
- Grafo de dependências de release sem rmcp nem tokio vindos desta mudança.
````

### 3. Especificação MCP (revisão 2026-07-28) — recurso

#### O que é
Especificação normativa do MCP, versionada por data, com schema e changelog.

- URL: https://github.com/modelcontextprotocol/modelcontextprotocol
- Licença: Apache-2.0 (código) e CC-BY-4.0 (documentação), transição de MIT declarada no LICENSE
- Atividade: `pushed_at=2026-12-08T21:25:33Z` (API GitHub); revisão 2026-07-28 publicada em 2026-07-28.

#### Por que é relevante
`kai-mcp` declara `MCP_VERSION` 2025-11-25. A revisão posterior já está publicada e o SDK oficial a implementa.

#### Avaliação crítica
O ADR-0006 já decidiu mirar 2025-11-25 e previu a migração como troca de adaptador. O que muda agora é que o motivo da espera (SDKs Rust defasados) caducou.

- **Forte:** custo é só estudo.
- **Fraco:** a revisão nova remove sessões de protocolo, e a base instalada de servidores pode seguir na anterior; migrar cedo traz pouco.
- A revisão do ADR não deve afrouxar sampling desligado, anti-loop nem leitura por padrão.

#### Veredito
Discutir ADR que revisite o ADR-0006; não migrar sem matriz de conformidade.

#### Área do projeto
MCP nos dois sentidos — `crates/kai-mcp`

#### Issue proposta
````markdown
Título: Revisitar o ADR-0006 à luz da revisão MCP 2026-07-28

## Contexto
kai-mcp mira 2025-11-25 (ADR-0006) porque a revisão seguinte era recente e os SDKs Rust estavam atrasados. O SDK oficial já implementa 2026-07-28.

## Proposição
Novo ADR com leitura do changelog, matriz do que o cliente e o servidor do kAI implementam ou recusam, estratégia de negociação de versão e decisão manter/migrar.

## Área afetada
docs/adr/ e crates/kai-mcp (somente estudo).

## SPEC/ADR
ADR-0006.

## Critérios de aceitação
- Matriz por método para cliente e servidor.
- Comportamento definido quando o servidor responde outra versão no initialize.
- Decisão manter/migrar com gatilho de reavaliação.
- Anti-loop, proveniência e sampling desligado preservados.
````

### 4. rusqlite_migration — crate

#### O que é
Migrações versionadas para rusqlite usando `PRAGMA user_version`.

- URL: https://github.com/cljoly/rusqlite_migration
- Licença: Apache-2.0 (crates.io 2.9.0)
- Atividade: `pushed_at=2026-12-09T04:11:39Z` (API GitHub); 2.9.0 publicada em 2026-11-23.

#### Por que é relevante
`Store::open` só aplica o DDL com `execute_batch` e não usa `user_version`: não há caminho seguro para evoluir colunas sem arriscar o histórico e a auditoria.

#### Avaliação crítica
Lacuna conferida no código.

- **Ressalva decisiva:** a 2.9.0 exige rusqlite ^0.43 e o workspace usa 0.32, portanto adotá-la implica atualizar rusqlite e o SQLite embutido.
- A linha 1.3.x usa rusqlite ^0.32.1, mas é antiga.
- A alternativa é um módulo próprio pequeno com `user_version`.
- Em qualquer caminho: baseline idempotente para bancos com versão 0, recusa de banco com versão futura e nada destrutivo na auditoria.

#### Veredito
Discutir ADR de migrações agora; escolher entre módulo próprio (recomendado por enquanto) e a crate junto com a atualização do rusqlite.

#### Área do projeto
Persistência SQLite e FTS5 — `crates/kai-store`

#### Issue proposta
````markdown
Título: Definir migrações versionadas do SQLite com PRAGMA user_version

## Contexto
`Store::open` aplica um DDL único com `execute_batch(SCHEMA)` e não versiona o schema.

## Proposição
- ADR comparando: (a) módulo próprio `migrations.rs` com `user_version`; (b) `rusqlite_migration` 2.x, que exige rusqlite ^0.43 (hoje 0.32); (c) linha 1.3.x, compatível com 0.32.
- Implementar o escolhido como módulo novo, com o schema atual como versão 1.

## Área afetada
crates/kai-store.

## SPEC/ADR
ADR-0005 (SQLite como verdade operacional).

## Critérios de aceitação
- Banco existente (`user_version=0`) migra preservando linhas.
- Banco de versão futura é recusado com mensagem clara.
- Migrações transacionais; nenhuma remove dados de auditoria.
- Teste de upgrade com banco temporário.
````

### 5. pulldown-cmark — crate

#### O que é
Parser CommonMark/GFM em Rust puro baseado em eventos.

- URL: https://github.com/pulldown-cmark/pulldown-cmark
- Licença: MIT (crates.io 0.13.6)
- Atividade: `pushed_at=2026-11-30T09:28:08Z` (API GitHub); v0.13.6 em 2026-10-30.

#### Por que é relevante
`chunk_markdown` trata toda linha iniciada por `#` como título, inclusive dentro de blocos de código, o que gera headings falsos no índice FTS5/BM25.

#### Avaliação crítica
Defeito conferido no código (shebang e comentários em fence viram seção).

- **Forte:** melhora a recuperação textual do ADR-0010 sem rede nem embeddings.
- **Fraco:** muda headings e hashes e acrescenta dependência; rastrear apenas o estado de fence resolveria o caso principal sem crate.
- O split por `max_chars` atual corta por caracteres, apesar do comentário falar em parágrafo.
- Uso restrito a chunking.

#### Veredito
Incorporar no `kai-memory` se a comparação com um controle simples de fence justificar a dependência.

#### Área do projeto
Memória e Skills — `crates/kai-memory`

#### Issue proposta
````markdown
Título: Gerar chunks de Markdown respeitando blocos de código e frontmatter

## Contexto
`chunk_markdown` decide título por `line.starts_with('#')`, então `#!/bin/sh` ou `# comentário` dentro de um bloco de código viram seções no índice.

## Proposição
Avaliar um módulo novo de chunking por eventos com `pulldown-cmark` (em `[workspace.dependencies]`), comparado a um controle simples de estado de fence.

## Área afetada
crates/kai-memory (reindexação no daemon).

## SPEC/ADR
ADR-0010; ADR-0005.

## Critérios de aceitação
- Fixtures com fence bash, shebang, YAML comentado, tabela e frontmatter geram só os headings reais.
- Schema de mem_chunks/mem_fts inalterado; reindexação substitui chunks antigos.
- Nenhuma escrita em arquivo do usuário.
- Decisão registrada sobre dependência versus controle de fence.
````

### 6. Anthropic Sandbox Runtime (srt) — recurso

#### O que é
Contenção de processos no nível do SO sem container: bubblewrap no Linux, com proxies para allowlist de domínios e restrições de filesystem e sockets Unix.

- URL: https://github.com/anthropics/sandbox-runtime
- Licença: Apache-2.0
- Atividade: `pushed_at=2026-12-02T07:33:25Z` (API GitHub); release v0.0.83 em 2026-11-13; último commit no feed da branch padrão em 2026-11-12.

#### Por que é relevante
O ADR-0009 já nomeia bubblewrap para a fase de hardening; o srt é referência concreta de semântica de configuração.

#### Avaliação crítica
- **Forte:** modelo allow-only e a lição de isolar filesystem e rede juntos.
- **Fraco:** é TypeScript/npm, em versão 0.0.x, e não serve como dependência; usá-lo como wrapper exigiria instalar um runtime externo, então fica só como referência.
- No Linux depende de namespaces de usuário e rede.
- Atenção ao socket do daemon: um processo contido não pode alcançá-lo.

#### Veredito
Usar como referência no ADR da fase de hardening; não adotar o pacote.

#### Área do projeto
Ferramentas embutidas — `crates/kai-tools`

#### Issue proposta
````markdown
Título: Especificar a contenção opcional do shell com bubblewrap na fase de hardening

## Contexto
O ADR-0009 deixa a contenção real para o hardening. O Sandbox Runtime da Anthropic documenta uma configuração de filesystem, rede e sockets sobre bubblewrap.

## Proposição
Novo ADR definindo backend opcional em módulo novo do kai-tools (e para servidores MCP stdio): montagens, rede, sockets e comportamento quando indisponível.

## Área afetada
crates/kai-tools, crates/kai-mcp, crates/kai-policy.

## SPEC/ADR
SPEC §6.3 e FR-T3; ADR-0009; ADR-0004.

## Critérios de aceitação
- Regra que exige contenção nunca degrada para execução direta; no perfil job, vira Negar.
- Socket do daemon e segredos inacessíveis ao processo contido.
- Diagnóstico de disponibilidade previsto no `kai doctor`.
- Nenhuma comunicação promete isolamento sem o backend ativo.
````

### 7. ratatui-textarea — crate

#### O que é
Widget de texto multilinha para ratatui com cursor, seleção e undo/redo, fork mantido do `tui-textarea`.

- URL: https://github.com/ratatui/ratatui-textarea
- Licença: MIT
- Atividade: `pushed_at=2026-11-28T21:16:59Z` (API GitHub); release 0.9.5 em 2026-11-28.

#### Por que é relevante
O composer da TUI é uma `String` com push/pop: sem cursor, sem nova linha e sem undo.

#### Avaliação crítica
Conferido no código. Compatível com ratatui 0.30 (ratatui-core 0.1).

- **Riscos:** Shift+Enter não é distinguível em muitos terminais sem protocolo estendido, então Alt+Enter deve ser o caminho garantido.
- Atalhos do widget podem colidir com Ctrl+A/N/R/M/C da TUI.
- Colagem multilinha exige bracketed paste, que não está habilitado.
- O composer atual não tem comandos com barra nem histórico por setas.

#### Veredito
Incorporar no `kai-tui` após mapear conflitos de atalhos.

#### Área do projeto
TUI ratatui — `crates/kai-tui`

#### Issue proposta
````markdown
Título: Adicionar composer multilinha à TUI

## Contexto
A entrada da TUI é de linha única, sem cursor nem undo, ruim para colar código ou prompts longos.

## Proposição
Módulo novo de composer com `ratatui-textarea` (em `[workspace.dependencies]`), habilitando bracketed paste.

## Área afetada
crates/kai-tui.

## Critérios de aceitação
- Enter envia; Alt+Enter quebra linha (Shift+Enter quando o terminal suportar).
- Atalhos existentes (Ctrl+A, N, R, M, C) preservados.
- Colagem multilinha não envia sozinha; caracteres de controle são removidos e há teto de tamanho.
- Altura máxima com rolagem interna, testada nos breakpoints existentes.
````

### 8. tui-markdown — crate

#### O que é
Converte Markdown em `Text` do ratatui.

- URL: https://github.com/joshka/tui-markdown
- Licença: MIT OR Apache-2.0 (crates.io 0.3.13); repositório declara Apache-2.0
- Atividade: `pushed_at=2026-12-10T13:18:56Z` (API GitHub); 0.3.13 publicada em 2026-11-01.

#### Por que é relevante
A TUI só interpreta negrito, itálico e código inline (`parse_inline`); blocos de código cercados e tabelas aparecem mal formatados.

#### Avaliação crítica
- **Forte:** melhora a leitura de respostas com código.
- **Fraco:** crate 0.3, e a feature padrão `highlight-code` traz syntect e ansi-to-tui, que deve ficar desligada.
- A cobertura de tabelas precisa ser confirmada no estudo.
- Há que preservar animação por linha, streaming com fence aberto e o texto de fallback dos widgets.
- Conteúdo do modelo é entrada não confiável.

#### Veredito
Avaliar em spike com default-features desligadas antes de adotar.

#### Área do projeto
TUI ratatui — `crates/kai-tui`

#### Issue proposta
````markdown
Título: Avaliar renderização de blocos Markdown na TUI

## Contexto
`parse_inline` cobre apenas ênfase e código inline; blocos cercados, tabelas e listas não são tratados como blocos.

## Proposição
Spike de um caminho novo de renderização de blocos com `tui-markdown` (sem a feature `highlight-code`), mantendo o parser atual como fallback.

## Área afetada
crates/kai-tui.

## Critérios de aceitação
- Relatório do que a crate cobre (fence, tabela, lista, citação).
- Fence aberto durante streaming não quebra o layout.
- Tabela larga não desloca o painel de aprovações.
- Texto só inline renderiza como hoje.
- Medida do custo em dependências e tamanho do binário.
````

### 9. ast-grep (ast-grep-core) — crate

#### O que é
Busca estrutural de código por AST sobre tree-sitter.

- URL: https://github.com/ast-grep/ast-grep
- Licença: MIT
- Atividade: `pushed_at=2026-12-10T01:43:21Z` (API GitHub); ast-grep-core 0.51.3 em 2026-11-16.

#### Por que é relevante
Hoje só há `fs.search` textual; busca estrutural pode reduzir ruído e tokens em perguntas sobre código.

#### Avaliação crítica
- **Forte:** ferramenta somente leitura, aditiva e sob política.
- **Fraco:** gramáticas tree-sitter trazem código C, aumentam build e binário; API 0.x; o modelo precisa acertar a sintaxe de padrões.
- O ganho de tokens é hipótese a medir.
- Rewrite fica fora.

#### Veredito
Fazer spike com Rust e uma segunda linguagem e medir antes de adotar.

#### Área do projeto
Ferramentas embutidas — `crates/kai-tools`

#### Issue proposta
````markdown
Título: Avaliar ferramenta somente leitura de busca estrutural de código

## Contexto
`fs.search` é textual e gera ruído em perguntas como "onde esta função é chamada".

## Proposição
Estudar `code.ast_search` com `ast-grep-core` em módulo novo, com poucas gramáticas.

## Área afetada
crates/kai-tools (regra de leitura em crates/kai-policy).

## SPEC/ADR
ADR-0004; ADR-0015 (economia de tokens).

## Critérios de aceitação
- Comparação de tokens e precisão contra fs.search em tarefas reais.
- Custo de build e binário medido.
- Caminhos passam por `confine()` e pelas mesmas negações de leitura.
- Saída limitada com truncamento explícito; sem rewrite.
````

### 10. gitoxide (gix) — crate

#### O que é
Implementação de Git em Rust puro, sem libgit2.

- URL: https://github.com/GitoxideLabs/gitoxide
- Licença: Apache-2.0 conforme API GitHub (gix 0.91.0)
- Atividade: `pushed_at=2026-12-10T10:26:54Z` (API GitHub); gix 0.91.0 em 2026-11-22.

#### Por que é relevante
Inspecionar status, diff e log hoje passa por `shell.exec`; ferramentas estruturadas somente leitura reduziriam o uso do shell.

#### Avaliação crítica
- **Forte:** menos execução de shell e saída compacta.
- **Fraco:** API 0.x, grande e com diff trabalhoso.
- Atenção a configurações do repositório que acionam programas externos (filtros, fsmonitor) e a diffs que exponham arquivos de segredo negados pela política.
- Sem commit, fetch ou push: commits automáticos são não-objetivo.

#### Veredito
Discutir ADR; adotar só se a redução de aprovações justificar o peso.

#### Área do projeto
Ferramentas embutidas — `crates/kai-tools`

#### Issue proposta
````markdown
Título: Avaliar inspeção somente leitura de Git em processo

## Contexto
Status, diff e log só são acessíveis via shell, com aprovação e saída em texto de terminal.

## Proposição
ADR sobre `git.status`, `git.diff` e `git.log` com `gix` em módulo novo, features mínimas.

## Área afetada
crates/kai-tools e crates/kai-policy.

## SPEC/ADR
ADR-0004; ADR-0009.

## Critérios de aceitação
- Nenhuma escrita, rede ou execução de programa externo configurado no repositório.
- Diff respeita negações de caminhos de segredo.
- Descoberta de repositório não sai do Workspace.
- Limites de saída e custo de build avaliados.
````

### 11. clap_complete — crate

#### O que é
Geração de scripts de completude de shell a partir do `Command` do clap.

- URL: https://github.com/clap-rs/clap
- Licença: MIT OR Apache-2.0
- Atividade: `pushed_at=2026-12-01T01:45:09Z` (API GitHub); clap_complete 4.6.12 em 2026-11-16.

#### Por que é relevante
`kai` tem muitos subcomandos e não oferece completude.

#### Avaliação crítica
Barato, maduro e na mesma major do clap já usado; conferido que não existe comando `completions`.

- Ganho apenas de ergonomia.
- Gerado a partir do próprio `Command`, não fica defasado.
- Completude dinâmica de IDs fica fora para não criar IPC em hook de shell.

#### Veredito
Incorporar no `kai-cli`; baixa prioridade, baixo risco.

#### Área do projeto
CLI kai — `crates/kai-cli`

#### Issue proposta
````markdown
Título: Adicionar o comando kai completions

## Contexto
A CLI não gera scripts de completude.

## Proposição
`clap_complete` em `[workspace.dependencies]` e subcomando `kai completions <shell>` escrevendo em stdout.

## Área afetada
crates/kai-cli (PKGBUILD pode instalar os arquivos).

## Critérios de aceitação
- Funciona com o daemon parado e não faz chamadas IPC.
- Suporta ao menos bash, zsh e fish.
- Teste confirma que os subcomandos do `Command` aparecem no script.
````

### 12. Agent Client Protocol (ACP) — recurso

#### O que é
Protocolo JSON-RPC sobre stdio entre editores e agentes: sessões, prompts, streaming e pedidos de permissão.

- URL: https://github.com/agentclientprotocol/agent-client-protocol
- Licença: Apache-2.0
- Atividade: `pushed_at=2026-12-10T12:46:00Z` (API GitHub); release schema-v1.37.0 em 2026-12-09.

#### Por que é relevante
Permitiria que editores usassem o kAI como mais um cliente fino do daemon.

#### Avaliação crítica
- **Forte:** padrão aberto, com crate Rust, e local por stdio.
- **Fraco:** protocolo em evolução rápida e mapeamento imperfeito com Sessão, Run, `seq` e aprovação.
- O adaptador não pode decidir permissões nem expor fs/terminal do editor como ferramentas; não substitui o `kai-protocol`.
- Não é necessidade da v1.

#### Veredito
Discutir ADR; sem implementação na v1.

#### Área do projeto
Protocolo IPC — `crates/kai-protocol`

#### Issue proposta
````markdown
Título: Avaliar um adaptador ACP para editores como cliente fino

## Contexto
Não há integração com editores; o ACP padroniza essa borda.

## Proposição
ADR sobre um crate novo `kai-acp` que traduza ACP para o protocolo do daemon.

## Área afetada
crates/kai-protocol e crates/kai-client (consumidos, sem mudança de formato).

## SPEC/ADR
ADR-0001; ADR-0004.

## Critérios de aceitação
- Mapeamento de sessão, streaming, cancelamento e replay.
- Aprovação decidida apenas pelo daemon, com timeout igual a negar.
- Adaptador sem dependência de kai-core ou kai-store.
- Decisão go/no-go registrada.
````

### 13. OpenAI Codex CLI — agente

#### O que é
Agente de código em Rust que separa política de aprovação de modo de sandbox, com bubblewrap e seccomp no Linux.

- URL: https://github.com/openai/codex
- Licença: Apache-2.0
- Atividade: `pushed_at=2026-12-10T13:20:43Z` (API GitHub); release rust-v0.175.0 em 2026-12-09.

#### Por que é relevante
Referência em Rust para separar classificação (`kai-policy`) de contenção na execução.

#### Avaliação crítica
- **Útil** como leitura de design (matriz aprovação × contenção, regras por prefixo de argv, helper Linux).
- **Ruim** como dependência: monólito com recursos fora dos invariantes do kAI.
- Qualquer modo de acesso total é incompatível.
- Complementa o ADR de bubblewrap (item 6); idealmente os dois estudos viram um só ADR.

#### Veredito
Usar como referência, no mesmo ADR de hardening.

#### Área do projeto
Política e aprovação — `crates/kai-policy`

#### Issue proposta
````markdown
Título: Documentar a matriz entre política de aprovação e contenção usando o Codex como referência

## Contexto
kai-policy classifica Ações, mas a futura contenção do ADR-0009 ainda não tem relação definida com os perfis.

## Proposição
ADR (ou seção no ADR de hardening) com a matriz perfil × contenção e avaliação de regras por prefixo de argv.

## Área afetada
crates/kai-policy.

## SPEC/ADR
ADR-0004; ADR-0009.

## Critérios de aceitação
- Matriz para perfis interativo e job.
- Negações duras seguem não contornáveis.
- Lista do que não se aplica (nuvem, acesso total).
- Regras por prefixo avaliadas quanto a contorno por `sh -c` e encadeamento.
````

### 14. goose / oi-kit — agente

#### O que é
Agente em Rust cujo runtime reutilizável (oi-kit, em alpha) é uma máquina de estados com operações e armazenamento fornecido pelo host.

- URL: https://github.com/aaif-goose/goose
- Licença: Apache-2.0
- Atividade: `pushed_at=2026-12-10T13:03:19Z` (API GitHub); release v1.62.0 em 2026-12-04.

#### Por que é relevante
Comparável ao par `run_turn`/`TurnHost`, em especial quanto à retomada de execuções.

#### Avaliação crítica
- Valor só de leitura. oi-kit é alpha (confirmado no README) e não deve virar dependência.
- O estudo não pode levar I/O ao `kai-core` nem transferir a política ao host de forma a enfraquecê-la.
- Benefício incerto enquanto não houver um problema concreto de retomada.

#### Veredito
Monitorar por 3 meses; abrir estudo se a retomada de Runs virar requisito.

#### Área do projeto
Loop do agente — `crates/kai-core`

#### Issue proposta
````markdown
Título: Comparar o contrato TurnHost com a máquina de estados do oi-kit

## Contexto
oi-kit modela o loop do agente como máquina de estados com armazenamento do host; kai-core usa run_turn e TurnHost.

## Proposição
Nota de estudo comparando pontos de persistência, aprovação e retomada. Sem código.

## Área afetada
crates/kai-core e crates/kai-daemon.

## SPEC/ADR
ADR-0004.

## Critérios de aceitação
- Mapeamento TurnHost ↔ operações.
- Lacunas de retomada após reinício identificadas ou descartadas.
- kai-core permanece sem I/O.
- Recomendação clara de agir ou não.
````

---

## Descartados desta execução

- **rmcp (segunda e terceira entradas):** duplicatas do mesmo projeto, vindas de buscas diferentes; fundidas no item 2.
- **zeroize:** aplicação fraca; o vazamento alegado não foi confirmado e o ganho real exigiria mudar assinaturas no daemon e nos provedores.
- **OpenUI (OpenUI Lang):** aplicação forçada; `kai-widgets` já tem vocabulário fechado, `prompt.rs` próprio e trata bloco incompleto como texto.
- **tachyonfx:** premissa falsa; `kai-tui` já anima sobre `kai-motion`, com movimento reduzido, e a crate substituiria o que existe.
- **ansi-to-tui:** aplicação forçada; a saída do shell vai para arquivo (normalmente sem cores) e a TUI mostra só os primeiros 600 caracteres.

**Achado à parte para o mantenedor** (surgiu na análise do `zeroize`): `resolve_secret` (`crates/kai-daemon/src/app.rs`) aceita valor literal como segredo; vale conferir contra o invariante `secret://` / `env://`.

## Critérios de pronto

**14 itens** (9 crates, 3 recursos, 2 agentes); todos open source com atividade desde 2026-11-09; todos mapeados a área concreta; todos com avaliação e issue proposta.

Colunas: **A** = open source com atividade desde 2026-11-09, com evidência; **B** = área concreta com caminho no repositório; **C** = avaliação crítica e issue proposta.

| Item | A | B | C |
|---|---|---|---|
| 1. rustix | [x] commit 2026-11-30 | [x] `crates/kai-tools` | [x] |
| 2. rmcp | [x] release 2026-12-09 | [x] `crates/kai-mcp` | [x] |
| 3. Especificação MCP | [x] push 2026-12-08 | [x] `crates/kai-mcp` | [x] |
| 4. rusqlite_migration | [x] release 2026-11-23 | [x] `crates/kai-store` | [x] |
| 5. pulldown-cmark | [x] push 2026-11-30 | [x] `crates/kai-memory` | [x] |
| 6. Sandbox Runtime | [x] release 2026-11-13 | [x] `crates/kai-tools` | [x] |
| 7. ratatui-textarea | [x] release 2026-11-28 | [x] `crates/kai-tui` | [x] |
| 8. tui-markdown | [x] push 2026-12-10 | [x] `crates/kai-tui` | [x] |
| 9. ast-grep | [x] release 2026-11-16 | [x] `crates/kai-tools` | [x] |
| 10. gitoxide | [x] release 2026-11-22 | [x] `crates/kai-tools` | [x] |
| 11. clap_complete | [x] release 2026-11-16 | [x] `crates/kai-cli` | [x] |
| 12. ACP | [x] release 2026-12-09 | [x] `crates/kai-protocol` | [x] |
| 13. Codex CLI | [x] release 2026-12-09 | [x] `crates/kai-policy` | [x] |
| 14. goose / oi-kit | [x] release 2026-12-04 | [x] `crates/kai-core` | [x] |

Restrições do run:

- [x] Nada instalado.
- [x] Nenhum código ou arquivo existente alterado; a única escrita é este relatório.
- [x] Nenhuma reescrita sugerida: as propostas são dependências, módulos, crates ou ADRs novos, além de correções pontuais de bug (itens 1 e 2).
