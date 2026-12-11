# ADR-0017: Skills sob demanda, composição `/` e `@` no daemon, projetos por pasta e subagentes delimitados

Status: accepted

Referências de mercado (Claude Code, Codex, OpenCode, Aider) em
`docs/research/coding-agents-refs.md`; números em `docs/token-audit.md`.

O system prompt injetava o corpo completo de cada skill (teto de 4.000
chars; uma skill maior que o teto nem aparecia), a 17 tools iam inteiras
em toda chamada, não havia como o usuário anexar um arquivo à conversa sem
o modelo pedir `fs.read`, o workspace era um único caminho fixo da config
e qualquer delegação floodaria a conversa principal com o contexto
interno. As referências convergem: índice sempre, corpo sob demanda,
`@`/`/` resolvidos antes do envio, subagente com contexto próprio
devolvendo só o resumo.

Decisão:

- **Skills sob demanda:** o system prompt carrega só o **índice** (nome,
  tarefa, descrição truncada em 160 chars) mais a instrução de carregar
  via `skills.load` (tool daemon-side no padrão de `media.*`/
  `headroom.retrieve`: spec em kai-tools, execução em `run.rs`,
  classificação `ReadFs` em kai-policy). Nome desconhecido = erro listando
  os disponíveis. O corpo também entra por `@skill:<nome>` e
  `/skill <nome> <resto...>` (ver composição). Custo medido: skill no
  prompt de +2.526 chars para +403 chars por turno.
- **Composição no daemon (lugar central):** `kai-daemon/src/compose.rs`
  expande o prompt uma vez em `session.send`/`session.ask`, antes de a run
  nascer — CLI, TUI, GUI e MCP herdam igual. Gramática: `@caminho/arquivo`
  delimitado como **dado não-confiável** (teto 16 KiB/ref, cabeça+cauda com
  marcador), `@caminho/pasta` (listagem de 1 nível, 200 entradas),
  `@skill:<nome>`, `@project:<nome>`; `@` só em início/após espaço e com
  `/`, prefixo `skill:`/`project:` ou arquivo com extensão na raiz
  (`@README.md`, ver ADR-0019) — e-mail e `@` solto ficam literais;
  `\@` escapa). Inexistente/fora do workspace (`kai_tools::confine`)/
  não-UTF-8 = marcador de erro explícito, nunca silêncio. Teto total
  expandido de 64 KiB/turno com marcador de corte. Jobs agendados **não**
  passam pela composição (o scheduler chama `spawn_run` direto) —
  limitação conhecida, registrada no roadmap.
- **Comandos locais ficam no cliente interativo** (padrão atual da CLI:
  `/approve`, `/deny`...): o chat da CLI ganhou `/help`, `/skills`
  (`skills.list`) e `/projects` (`project.list`) sem chamar o modelo, e
  `/desconhecido` vira erro local listando os disponíveis em vez de lixo
  ao modelo. GUI/TUI ainda não têm esses comandos (roadmap); `/skill` é
  resolvido pelo daemon, então funciona em qualquer cliente.
- **Projetos por pasta:** `projects: [{name, path}]` + `active_project`
  na config existente (sem migração de DB), editáveis por RPC
  (`project.add/list/use/show/remove`, validação + gravação atômica +
  auditoria via `write_config`). O projeto ativo **é** o workspace:
  `Config::workspace_path()` o prioriza e tudo que deriva dele (system
  prompt, `policy_context`, confine das tools) troca junto. Nomes seguem
  `[a-z0-9._-]{1,64}`, únicos; pasta precisa existir. Limitação conhecida:
  o projeto ativo é **global do daemon**, não por sessão — sessões
  concorrentes compartilham o mesmo workspace ativo.
- **Subagentes delimitados (`agent.spawn`):** `{task, max_steps?}`
  (1..=12, default 6) roda uma sub-run **síncrona na mesma thread**, em
  sessão própria (perfil `job` — `Ask` vira `Deny`, ninguém aprova pelo
  modelo), com run/turns/auditoria persistidos e o spawn auditado no pai.
  Profundidade 1 **estrutural**: o filho nem recebe a spec de
  `agent.spawn` (e, se um provedor a propuser mesmo assim, a execução
  recusa em runtime). Volta ao pai só o texto final truncado em 4.000
  chars + metadados (sessão, run, passos). Classificação `Shell` (Ask no
  interativo, Deny no autônomo) — delegar é tão sensível quanto escrever.
  Nenhum lock do store é segurado durante a chamada ao modelo do filho, e
  o cancelamento do pai é compartilhado com o filho.
- **`fs.edit`/`fs.glob` (Fase 6):** edição exata com match único exigido
  (erro claro em 0 ou >1 matches, salvo `replace_all`), escrita via
  `confine_write` na classe `WriteFs`; glob com casador próprio (`*`, `?`,
  `**`), teto de 500 resultados, ignorando `target`/`.git` e afins, classe
  `ReadFs`. Sem dependência nova.

Considered Options: expandir `@` em cada cliente (3+ implementações para
manter em sincronia — o daemon é o único caminho comum); manter corpos de
skills no prompt com teto maior (era o desperdício medido, e skill grande
some quando estoura o teto); subagente em thread separada com poll do
store ou em segundo plano com relatório posterior (mais peças móveis: o
pai esperaria via polling ou reassemblaria contexto; a forma síncrona é
a mesma pilha de `run_turn`, sem lock segurado e com cancelamento
compartilhado — fan-out em segundo plano segue no roadmap); profundidade
só por flag (um provedor desobediente furaria — a spec ausente no filho é
estrutural); projetos como tabela própria no SQLite (a config YAML já é a
dona do workspace e tem gravação auditada pronta); comandos `/help` etc.
locais no daemon (resposta sem `run_id` travava o `busy` da GUI/TUI que
esperam eventos da run — por isso ficam na CLI interativa).

Consequences: o turno sem usar nada novo paga +1.159 chars de specs
(4 tools a mais são sempre enviadas) — mitigado parcialmente pelo corte
no texto de widgets, e endereçado depois por schemas lazy (roadmap P0);
`@arquivo` nomeia o caminho **relativo** apenas dentro do workspace — para
referenciar outra pasta, cadastre-a como projeto e use `@project:` ou
troque o projeto ativo; jobs agendados não expandem `@`/`/skill`;
projeto ativo global significa que duas sessões em projetos diferentes
não coexistem. **Limites de recurso para desenvolver:** builds paralelos
travaram esta máquina (load 54,86 com 16 GB); o comando seguro é um cargo
por vez, sequencial, com `timeout 600` (GUI: 900) e
`nice -n 15 env CARGO_BUILD_JOBS=1 cargo test -p <crate> -j1` — nunca o
workspace inteiro de uma vez (repetido no roadmap autoral).
