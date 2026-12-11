# ADR-0019: modelos por API, busca de arquivos, subagentes paralelos e workspace por projeto

Status: accepted

Estende o ADR-0017 (skills sob demanda, composição `/` e `@`, projetos e
subagente único) sem quebrar os invariantes do ADR-0002/AGENTS: clientes só
falam protocolo, `kai-core` não faz I/O, política fail-closed, protocolo
aditivo.

## Contexto

A GUI expunha campos de modelo como texto livre, o editor de rotas era um
par de textareas com sintaxe `provedor/modelo`, os limites padrão (16 passos,
4k por chamada, 200k de orçamento) eram fracos para trabalho agêntico, o
agente só delegava uma tarefa por vez e sessões de projetos diferentes
executavam no workspace global. O usuário pediu seletores alimentados pela
API, configuração de rotas direta, limites fortes, subagentes em paralelo,
`/skill` e `@arquivo` no chat e projetos que agrupem sessões numa pasta fixa.

## Decisão

1. **`provider.models` (RPC aditivo).** Lista modelos pelo trait
   `Provider::list_models`; se a API falhar/voltar vazia, cai para
   `ProviderCfg.models` e devolve `{models, source: "api"|"config"|"none",
   warning}`. Nunca serializa chave; erros são resumidos e mascarados. A GUI
   usa um `ModelSelect` com cache de 5 min, busca local e fallback manual.
2. **`files.search` (RPC aditivo).** Devolve caminhos relativos do workspace
   efetivo para autocomplete de `@`: profundidade 6, sem symlinks, sem
   ocultos/build, limite 200, `dirs` opcional. O daemon continua sendo o
   único que lê o workspace. A composição `@` passa a aceitar arquivo na raiz
   com extensão (`@README.md`), além da forma com `/`.
3. **Limites fortes por padrão.** `max_steps=64`, `max_tokens_per_call=8192`,
   `budget_tokens=4_000_000`, `compact_at_tokens=64_000`, `max_subagents=6`,
   `subagent_max_steps=32`. `settings.rs` valida faixas (1–256 passos,
   256–65.536 tokens/chamada, orçamento ≥10k, compactação ≥1k, 1–8
   subagentes, 1–64 passos/subagente). A GUI oferece presets
   Econômico/Equilibrado/Poderoso; o padrão corresponde a Poderoso.
4. **`agent.parallel` (tool daemon-side).** 2–8 tarefas por chamada, ondas de
   até `min(4, max_subagents)`, cada filho em sessão/run próprios, perfil
   Job, profundidade 1 (sem `agent.spawn`/`agent.parallel` no filho), cancel
   compartilhado, auditoria/eventos por filho e retorno truncado por tarefa
   (1.500 chars) e no total (~12 KiB). Classificação `Shell` (Ask; Job nega),
   igual ao `agent.spawn`. `agent.spawn` passa a usar o mesmo helper e o teto
   `subagent_max_steps`.
5. **Workspace por sessão/projeto.** `session.create` aceita `project` (nome)
   ou `cwd`, mas só aceita caminho igual ao workspace efetivo ou a um
   `ProjectCfg` cadastrado; nunca confia no caminho cru. A run monta um
   `Live` com `workspace = session.cwd` (quando válido) e o usa em
   ferramentas, system prompt e composição `@`; filhos herdam esse workspace.
   Sessões antigas/fora dos cadastrados caem no workspace global (fail-safe).
   A GUI agrupa por `cwd` (sem migração de schema) e cria sessões de projeto
   com `cwd` do projeto.
6. **Editor de rotas estruturado.** A tela Ferramentas mantém o formato de
   config `["provedor/modelo", ...]`, mas a edição é por linhas com selects de
   provedor/modelo, reordenação e remoção; `rules`/`decision` continuam
   preservados. Um único Salvar ácido.

## Consequências

- RPCs novos são aditivos (`methods::ALL`), com paridade CLI/TUI futura.
- `agent.parallel` aumenta o custo potencial; o teto de subagentes e o
  orçamento configurável são a válvula. Não há aninhamento.
- `media.*` direto ainda usa o workspace global e anexos usam o cwd da
  sessão; a assimetria fica registrada como limitação.
- Projeto é associação por `cwd`; renomear/mover a pasta de um projeto não
  reescreve sessões antigas.
- A listagem de modelos depende da API do provedor; sem rede/chave, o
  seletor cai no catálogo da config ou no texto manual.
