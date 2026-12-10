# Auditoria de tokens do prompt (Fase 2, ADR-0017)

Método: `cargo test -p kai-daemon --test token_audit -j1 -- --nocapture`
imprime os tamanhos (chars e tokens aproximados = chars/4) do prompt base
(sem skills), do prompt com **1 skill de fixture** (corpo de 2.159 chars,
descrição de 300 chars — `tests/token_audit.rs`) e do JSON total dos
ToolSpecs. Antes = código em `5eebe93`; depois = ADR-0017 + Fase 6.

| Medida | Antes | Depois | Delta |
|---|---:|---:|---:|
| ToolSpecs (JSON) | 17 tools, 4.290 chars (~1.073 tok) | 21 tools, 5.449 chars (~1.363 tok) | **+1.159 chars** (4 specs novas: `skills.load`, `agent.spawn`, `fs.edit`, `fs.glob`) |
| Prompt base Job (sem skill) | 2.024 chars (~506 tok) | 2.024 chars (~506 tok) | 0 |
| Prompt base Interactive (sem skill) | 4.186 chars (~1.047 tok) | 3.920 chars (~980 tok) | −266 (corte no texto de widgets) |
| Prompt Job + 1 skill | 4.550 chars (~1.138 tok) | 2.427 chars (~607 tok) | −2.123 (−47%) |
| Prompt Interactive + 1 skill | 6.712 chars (~1.678 tok) | 4.323 chars (~1.081 tok) | −2.389 (−36%) |
| Custo da skill no prompt | +2.526 chars | +403 chars (índice) | **−84%** |
| Prompt Interactive + specs (com skill) | 11.002 chars | 9.772 chars | −11% |

## Leitura honesta dos números

- O ganho vem de **não repetir o corpo da skill a cada turno**: antes, cada
  turno pagava o corpo inteiro (e uma skill cujo bloco passasse do teto
  antigo de 4.000 chars simplesmente **não aparecia** no prompt). Depois,
  paga-se o índice (nome, tarefa, descrição truncada em 160 chars) e o
  corpo só entra no turno em que é carregado (`skills.load`, `@skill:`,
  `/skill`).
- O custo é **fixo e pequeno**: +1.159 chars de specs novas por turno,
  mesmo para quem nunca usa skill/subagente/edição. Sem nenhuma skill, o
  turno interativo fica ~10% maior (4.186+4.290 → 3.920+5.449). É o preço
  medido da Fase 2 — e o motivo de "tool schemas lazy/deferred" ser P0 no
  roadmap.
- Escala: com N skills, o antes pagava até o teto de 4.000 chars de corpos
  (truncando a lista silenciosamente); o depois paga ~403 chars/skill de
  índice, sem teto de lista — 10 skills custam aproximadamente o que 1
  skill custava antes.
- Base, nota de verbosidade e o prompt Ponytail já eram enxutos (1 frase,
  ~150 e ~900 chars) e **não foram cortados**: os invariantes testados
  (só agir via ferramentas, nunca fingir execução, negado → explicar+
  alternativa, nunca pedir segredo em texto, idioma do usuário, caminhos
  reais, sem sudo/root, linhas dinâmicas de workspace/perfil) seguem
  cobertos por `interactive_system_prompt_teaches_widgets_but_jobs_do_not`.
