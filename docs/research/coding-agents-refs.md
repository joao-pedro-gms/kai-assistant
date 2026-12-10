# Referências de agentes de código — pesquisa (2026-12-09)

Levantamento sequencial de documentação oficial de Claude Code, Codex CLI,
OpenCode e Aider. Cada item em "Fato com fonte" tem URL e foi acessado em
2026-12-09. A seção final separa inferências para o kAI (não são fatos).

## Fatos com fonte

### Skills: formato SKILL.md e carregamento sob demanda

- Claude Code: a skill é um `SKILL.md` com frontmatter YAML (`name`,
  `description`, ...) seguido das instruções em Markdown; "o corpo de uma
  skill só carrega quando ela é usada", e em sessão normal só as descrições
  (truncadas em 1.536 caracteres na listagem) ocupam contexto — o conteúdo
  completo entra quando a skill é invocada (pelo modelo via ferramenta Skill
  ou pelo usuário com `/nome-da-skill`).
  <https://code.claude.com/docs/en/skills> (acesso 2026-12-09)
- Claude Code (Agent Skills): divulgação progressiva em níveis — metadados
  (nome+descrição) sempre carregados no system prompt; instruções do corpo
  só entram quando a skill é acionada; arquivos de apoio só quando
  referenciados.
  <https://platform.claude.com/docs/en/agents-and-tools/agent-skills/overview>
  (acesso 2026-12-09)
- OpenCode: a cada passo o modelo só vê ID, nome e descrição das skills
  permitidas (sem o corpo Markdown); o corpo entra ao chamar a ferramenta
  `skill` com o ID exato, ou ao mencionar `@skill-id` no prompt. Skills sem
  `description` não são anunciadas.
  <https://opencode.ai/docs/skills/> (acesso 2026-12-09)
- Codex: divulgação progressiva idêntica — começa com metadados
  (nome+descrição, com orçamento inicial de ~2% da janela ou 8.000
  caracteres), carrega o `SKILL.md` inteiro só quando escolhida, e lê
  referências/scripts só quando necessário.
  <https://learn.chatgpt.com/docs/build-skills> (acesso 2026-12-09)

### Subagentes / delegação

- Claude Code: subagente roda em janela de contexto própria e isolada, com
  system prompt próprio, tools específicas e regras de permissão próprias;
  não vê o histórico da conversa principal e devolve só o resumo. A decisão
  de delegar usa a `description` do subagente; descrições longas custam
  contexto (alerta ao passar de 15.000 tokens somados).
  <https://code.claude.com/docs/en/sub-agents> (acesso 2026-12-09)
- OpenCode: agentes têm `mode` primary/subagent/all; subagentes rodam em
  sessões-filho com contexto novo, sempre em segundo plano, e o resultado
  volta ao pai quando o filho termina. O agente `general` integrado não
  pode lançar subagentes. O pai pode negar pelo recurso (`subagent`
  permission) quais agentes pode lançar; o filho usa as próprias
  permissões.
  <https://opencode.ai/docs/agents/> (acesso 2026-12-09)
- Codex: subagentes são definidos em TOML (`name`, `description`,
  `developer_instructions`), herdam permissões/provider/MCP do pai (um
  arquivo de agente não pode sobrepor isso) e consomem mais tokens que uma
  run única comparável.
  <https://www.codex-docs.com/en/docs/agent-configuration/subagents>
  (acesso 2026-12-09)

### Slash commands e referências `@`

- OpenCode: comandos `/` são templates Markdown/JSON (`$ARGUMENTS`, `$1`,
  `$2`...); `subagent: true` roda o comando numa sessão-filho em segundo
  plano. Referência `@caminho` no TUI faz busca fuzzy no diretório atual e
  injeta o conteúdo do arquivo no prompt automaticamente; em templates de
  comando armazenados, `@path` não expande (fica texto comum).
  <https://opencode.ai/docs/commands/> e
  <https://opencode.ai/docs/tui/> (acesso 2026-12-09)
- Codex: invocação explícita de skill com `@` (ChatGPT) ou `/skills`/`$`
  (Codex CLI/IDE); a invocação implícita depende da `description`.
  <https://learn.chatgpt.com/docs/build-skills> (acesso 2026-12-09)
- Aider: comandos de chat começam com `/` (`/add`, `/read`, `/ls`, `/map`...);
  menções a arquivos no texto podem ser adicionadas ao contexto, e um
  diretório em `/add` adiciona recursivamente os arquivos dele.
  <https://aider.chat/docs/usage/commands.html> (acesso 2026-12-09)

### Projetos / workspaces por pasta

- Claude Code: skills de projeto vivem em `.claude/skills/` do repositório
  (carregadas do diretório inicial até a raiz do repo); diretórios extras
  entram com `--add-dir` só para aquela sessão.
  <https://code.claude.com/docs/en/skills> (acesso 2026-12-09)
- OpenCode: diretórios de projeto (`.opencode/`) são descobertos do diretório
  atual até a raiz do sistema de arquivos, em todos os níveis.
  <https://opencode.ai/docs/skills/> (acesso 2026-12-09)
- Codex: `AGENTS.md` global em `~/.codex/` e de repositório na raiz/aninhado
  (o mais próximo do cwd vence); skills `REPO` são escaneadas de `.agents/skills`
  do cwd até a raiz do repo.
  <https://learn.chatgpt.com/docs/customization/overview> (acesso 2026-12-09)
- Aider: trabalha com um repositório git por vez; para vários repos, usa
  `/read` para trazer arquivos de outro repo como somente-leitura ou gera o
  mapa de cada repo e o compartilha como arquivo.
  <https://aider.chat/docs/faq.html> (acesso 2026-12-09)

### Eficiência de prompt: cache, lazy tools, compactação

- Claude Code: cache de prompt por prefixo exato — conteúdo que muda pouco
  (system prompt, definições de tools) vai primeiro para preservar o cache;
  carregar uma skill anexa como mensagem de conversa, sem invalidar o
  prefixo. Troca de modelo, de effort, conectar/remover MCP e compactar
  invalidam parte do cache.
  <https://code.claude.com/docs/en/prompt-caching> (acesso 2026-12-09)
- Claude Code: definições de ferramentas MCP são deferred por padrão — só
  nomes e instruções do servidor entram no contexto até a ferramenta ser
  usada. Mover instruções detalhadas de CLAUDE.md para skills sob demanda
  reduz o contexto base.
  <https://code.claude.com/docs/en/costs> (acesso 2026-12-09)
- Claude Code: compactação substitui o histórico por resumo em orçamento
  próprio, preserva system prompt e reinjeta CLAUDE.md e corpos de skills
  invocadas (até 5.000 tokens/skill, 25.000 no total, mais antigas caem
  primeiro). Delegar leituras grandes a um subagente mantém os arquivos na
  janela dele; só o resumo volta.
  <https://code.claude.com/docs/en/context-window> (acesso 2026-12-09)
- Aider: repo map compacto (assinaturas dos símbolos mais importantes) com
  orçamento de tokens padrão de 1k (`--map-tokens`), expandido quando nenhum
  arquivo está no chat; a recomendação é adicionar poucos arquivos relevantes
  em vez de o repo inteiro.
  <https://aider.chat/docs/repomap.html> e
  <https://aider.chat/docs/usage/tips.html> (acesso 2026-12-09)

## Inferência para o kAI (não é fato de fonte)

- O padrão comum das três ferramentas maduras é idêntico ao desenho das
  Fases 2/3/5 deste trabalho: índice (nome+descrição) sempre presente,
  corpo sob demanda via ferramenta, `/` e `@` resolvidos antes do envio,
  subagente com contexto isolado e retorno resumido. O kAI não precisa de
  formato novo: o frontmatter atual de kai-memory já é compatível o
  bastante (nome/descrição/tarefa/corpo).
- Nenhuma das referencias define profundidade máxima estrutural de
  subagentes como regra documentada principal; OpenCode limita por
  permissão (`general` não lança subagentes) e o kAI faz o equivalente
  estrutural removendo `agent.spawn` das specs do filho (profundidade 1).
- Projetos por pasta: as referências amarram projeto ao diretório onde a
  sessão/repo está (cwd até a raiz), não a um registro global nomeado. O
  desenho do kAI (projetos nomeados na config, um ativo define o workspace)
  é mais simples e auditável para um daemon único; a limitação "um projeto
  ativo global, não por sessão" deve ficar explícita no ADR-0017.
- Cache de prompt por provedor não é tratado aqui: como o kAI fala com
  vários provedores OpenAI-compatíveis, qualquer tuning de cache é
  posterior (roadmap), e a redução estrutural (índice de skills, specs sob
  demanda) vale independentemente de cache.
- Repo map estilo Aider (assinaturas ranqueadas por grafo) é trabalho
  futuro; `@pasta` com listagem limitada de 1 nível é o passo proporcional
  ao tamanho atual do kAI.
