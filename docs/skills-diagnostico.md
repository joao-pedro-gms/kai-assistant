# Diagnóstico: skills não funcionam no chat do kAI

Data: 2026-12-09. Código analisado: `origin/master` (`1241fa7`, ADR-0017).
Binário em uso: `~/.local/bin/kai-daemon` (contém `skills.load`/`@skill:`).

## Sintoma e evidência

`kai doctor` → `skills: 0` com `memory.skills_dir = ~/.config/kai/skills`
(vazio) e skills de agente instaladas em `~/.agents/skills` e no projeto
(`.claude/skills/check`, `.claude/skills/release-notes`).

Prova ao vivo, no daemon em execução (watcher de 10 s):

| Estado do `~/.config/kai/skills` | `kai doctor` |
|---|---|
| `probe-subdir/SKILL.md` | `skills: 0` |
| `probe-flat.md` | `skills: 1` |
| limpo | `skills: 0` |

## Causas, em ordem

### 1. kAI só olha um diretório e ignora o layout `<nome>/SKILL.md`

- `Config::skills_dir` (`crates/kai-daemon/src/config.rs`) lê **um** caminho,
  `memory.skills_dir`, com default `~/.config/kai/skills`
  (`crates/kai-client/src/lib.rs`, `paths::skills_dir`).
- `App::reindex_memory` (`crates/kai-daemon/src/app.rs`) chama
  `kai_memory::load_skills` **uma vez** para esse diretório.
- `kai_memory::load_skills` (`crates/kai-memory/src/lib.rs`) iterava só
  `read_dir` de primeiro nível e só aceitava extensão `.md`. Qualquer
  `<nome>/SKILL.md` (padrão Claude Code/Codex/OpenCode/skills.sh) era
  descartado em silêncio.

Consequência: skills de agente nunca entram no índice; `@skill:slint`,
`/skill slint` e `skills.load` respondem
`skill desconhecida. Disponíveis: (nenhuma skill cadastrada)`.

Correção mínima (já aplicada neste branch, commit `47cb660`, teste alvo em
`cargo test -p kai-memory`): `load_skills` aceita `.md` plano **e**
`<nome>/SKILL.md` (lê só o `SKILL.md`; `references/`, `scripts/` ficam de
fora). Não cobre ainda os múltiplos diretórios — ver item 2.

### 2. Não há descoberta de skills do projeto nem dos diretórios de agentes

kAI não tinha raiz de skills de projeto. `~/.agents/skills`,
`~/.config/opencode/skills`, `~/.claude/skills` e `<workspace>/.claude/skills`
não eram lidos em lugar nenhum. O daemon também não conhecia
`disable-model-invocation` (só `disabled`).

**Corrigido (ver "Pós-fix" abaixo):** `Config::skills_dirs()` com precedência
projeto > usuário > global e `reindex_memory` iterando todas as raízes.

### 3. A GUI não tem `/skills` (só a CLI tem)

- GUI: `crates/kai-gui/src/screens/chat.rs` (`send`/`submit`) manda qualquer
  texto, inclusive começando com `/`, como `session.send`. Não existe chamada
  a `methods::SKILLS_LIST` em `crates/kai-gui/src` nem interceptação local.
  Logo `/skills` no chat da GUI vai ao modelo como texto comum.
- CLI: `crates/kai-cli/src/main.rs` trata `/skills` chamando `skills.list`.
- `@skill:<nome>` e `/skill <nome>` **funcionam em qualquer cliente** porque
  são expandidos no daemon (`compose::expand`) antes da run — desde que a
  skill esteja no índice.
### 4. Rota configurada para `mock`

`~/.config/kai/config.yaml` tem `routing.default: [{provider: mock, model:
mock}]`; `kai route` confirma `route: rules → mock`. O provedor mock não faz
tool calling real, então `skills.load` nunca é exercitado. Não é bug de
skills, mas impede validar o fluxo com modelo real.

## Onde o índice é injetado (caminho de envio)

1. `server::handle`, `methods::SESSION_SEND | ASK`
   (`crates/kai-daemon/src/server.rs`): expande `@`/`/skill` via
   `compose::expand` e chama `run::spawn_run`.
2. `run::spawn_run` → `TurnInput { system: app.system_prompt(profile), tools:
   app.tools(), ... }` (`crates/kai-daemon/src/run.rs`;
   `TurnInput` em `crates/kai-core/src/lib.rs` — kai-core não conhece skills;
   o índice é texto do system prompt).
3. `App::system_prompt` (`crates/kai-daemon/src/app.rs`): escreve
   `## Skills disponíveis (índice)` com nome/tarefa/descrição (160 chars) e a
   instrução de carregar com `skills.load`.
4. `skills.load`: spec em `crates/kai-tools/src/lib.rs`, classe `ReadFs` em
   `crates/kai-policy/src/lib.rs`, execução em
   `run::exec_skills_load` (corpo completo, sem teto de 4k do prompt).
5. Atualização: `App::maybe_reindex` no watcher (`kai-daemon/src/main.rs`,
   `memory.watch_secs` default 10) compara assinatura do diretório — não
   precisa reiniciar o daemon para uma skill nova aparecer; `kai reload` não
   reindexa na hora, o watcher cobre em até 10 s.

## Pós-fix: descoberta multi-raiz

`Config::skills_dirs()` (`crates/kai-daemon/src/config.rs`) resolve, nesta
ordem, as raízes varridas por `App::reindex_memory` via
`kai_memory::load_skills_from`:

1. `<workspace>/.claude/skills` (projeto; o workspace segue o projeto ativo)
2. `<workspace>/.agents/skills` (projeto)
3. `memory.skills_dir` configurado (ou `~/.config/kai/skills` quando ausente)
4. `~/.agents/skills`
5. `~/.config/opencode/skills`
6. `~/.claude/skills`

Regras:

- **Colisão de nome:** a primeira raiz vence (comparação sem diferenciar
  maiúsculas); a ordem é determinística e o resultado final é ordenado por
  nome.
- **Dedup de raiz:** por caminho canônico; um projeto que seja `$HOME` não
  varre `~/.claude/skills` duas vezes. Raízes inexistentes são mantidas no
  vetor (o loader ignora) para o watcher detectar a criação depois — a
  assinatura inclui todas as raízes.
- **`disable-model-invocation: true`** (front matter Claude): o campo vira
  `Skill::disable_model_invocation`; a skill **não** entra no índice do
  system prompt, mas permanece em `app.skills`, então `/skill <nome>`,
  `@skill:<nome>` e `skills.load` continuam funcionando, e `skills.list`
  (CLI `/skills`) a mostra. Não há descarte silencioso.
- `memory.skills_dir` continua sendo a raiz de escrita de `kai tokens
  ponytail-install`; as demais são somente leitura para descoberta.

## Checklist de correção

- [x] `kai-memory`: aceitar `<nome>/SKILL.md` + teste (`47cb660`).
- [x] `kai-memory`: `load_skills_from` multi-raiz, precedência e
  `disable-model-invocation` + testes.
- [x] `Config::skills_dirs()` com dedup canônico + testes de ordem/precedência.
- [x] `App::reindex_memory`/`memory_signature` usando todas as raízes.
- [x] `examples/config.yaml` documenta as raízes.
- [ ] Rebuildar/reinstalar `kai-daemon` para o binário em uso pegar o fix.
- [ ] GUI: tratar `/skills` localmente com `skills.list` (outro filho).
- [ ] Corrigir `routing.default` para o provedor real antes de testar.
