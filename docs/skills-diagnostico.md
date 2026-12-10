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

kAI não tem raiz de skills de projeto. `~/.agents/skills`,
`~/.config/opencode/skills`, `~/.claude/skills` e `<workspace>/.claude/skills`
não são lidos em lugar nenhum. O daemon também não conhece
`disable-model-invocation` (só `disabled`).

Correção mínima recomendada (pequena, mas é decisão de design):
`Config::skills_dirs() -> Vec<PathBuf>` com precedência projeto > usuário >
global, por exemplo `[skills_dir configurado, workspace/.claude/skills,
~/.claude/skills, ~/.agents/skills, ~/.config/opencode/skills]`, e
`reindex_memory` iterando todas (dedup por nome). Alternativa sem mudar
config: apontar `memory.skills_dir` para `~/.agents/skills` (mas o
`tokens ponytail-install` passa a escrever lá) ou criar links simbólicos em
`~/.config/kai/skills`.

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

## Checklist de correção

- [x] `kai-memory`: aceitar `<nome>/SKILL.md` + teste (`47cb660`).
- [ ] Rebuildar/reinstalar `kai-daemon` para o binário em uso pegar o fix.
- [ ] Decidir as raízes de skills (item 2) e implementar `skills_dirs()`.
- [ ] GUI: tratar `/skills` localmente com `skills.list` (outro filho).
- [ ] Corrigir `routing.default` para o provedor real antes de testar.
