# Roadmap autoral de funcionalidades (pós-ADR-0017)

Propostas priorizadas a partir do que foi implementado e medido em
2026-12-09. Não duplica o que o README já marca como fases futuras:
**Fase 7 = extensões WASM** e **Fase 8 = sandbox de shell** seguem lá.

## P0 — próximo

- **Tool schemas lazy/deferred.** Porquê: hoje 21 specs custam 5.449 chars
  fixos/turno (medido em `docs/token-audit.md`); `media.*` raramente é
  usada. Esforço: médio (anunciar nomes+descrição curta, spec completa só
  quando o modelo pede). Risco: modelo "esquece" a ferramenta sem a spec.
- **Governor de 1 build por vez.** Porquê: esta máquina travou com builds
  paralelos (load 15min 54,86); fan-out de subagentes sem governor repete
  o acidente. Esforço: pequeno/médio. Risco: serializar demais vira gargalo.
- **Harness de avaliação de prompts.** Porquê: `token_audit` mede tamanho,
  mas nada mede se o corte manteve qualidade; regressão de prompt hoje é
  invisível. Esforço: médio (conjunto fixo de tarefas mock + julgamento).
  Risco: métrica virar alvo e perder o sentido.

## P1 — depois

- **`@symbol` via mapa de assinaturas.** Porquê: `@pasta` lista nomes; o
  modelo ganha mais com as assinaturas dos símbolos (estilo repo map do
  Aider, orçamento ~1k tokens) ao apontar um módulo. Esforço: médio.
  Risco: parser por linguagem virar dívida.
- **`@git:diff` e `@url`.** Porquê: os dois anexos mais pedidos depois de
  arquivo — diff do working tree e uma página de docs, com os mesmos
  tetos/marcadores de `@arquivo`. Esforço: pequeno. Risco: URL virar
  superfície de rede nova (passar pela classe Http existente).
- **Comandos locais na GUI/TUI** (`/help`, `/skills`, `/projects`, erro de
  `/` desconhecido). Porquê: hoje só o chat da CLI os tem; GUI/TUI mandam
  `/help` ao modelo. Esforço: pequeno/médio (resposta local sem `run_id`
  precisa de tratamento de `busy` nos três clientes). Risco: divergir do
  comportamento da CLI.
- **Expansão `@`/`/skill` em jobs agendados.** Porquê: o scheduler chama
  `spawn_run` direto e ignora a composição (limitação do ADR-0017).
  Esforço: pequeno (mesmo `compose::expand` no disparo). Risco: job com
  `@` pensado como literal muda de comportamento.
- **Templates de projeto `.kai/`** (skills/comandos/aliases por pasta,
  descobertos do workspace ativo até a raiz). Porquê: projeto hoje é só um
  caminho nomeado; o padrão das referências carrega contexto por pasta.
  Esforço: médio. Risco: precedência global×projeto confusa.
- **Tuning de cache de prompt por provedor.** Porquê: as referências
  vencem por prefixo estável (Claude Code); o kAI tem vários backends
  OpenAI-compatíveis com políticas diferentes de cache. Esforço: médio
  (medir cada um; o system prompt já é append-only no fim). Risco: otimizar
  para o provedor errado.

## P2 — quando fizer sentido

- **Fork de sessão na GUI** (ramificar a conversa atual sem perder o fio).
  Porquê: § hoje só dá para começar sessão nova e perder o contexto.
  Esforço: médio. Risco: semântica de controller/lease na bifurcação.
- **Fan-out de subagentes em segundo plano** com governor (§ P0). Porquê:
  `agent.spawn` hoje é síncrono e profundidade 1; paralelismo real pede
  fila, relatório posterior e orçamento próprio por filho. Esforço: grande.
  Risco: custo de tokens multiplicar sem o pai perceber.
- **Skills com confiança/assinatura** (frontmatter `trusted:`, origem
  verificada antes de o corpo entrar no contexto). Porquê: skill é
  instrução persistente — quem a instala controla o agente. Esforço: médio.
  Risco: cerimônia demais para skill caseira de um usuário só.
- **Aliás `@alias/caminho`** (raízes nomeadas além de projeto). Porquê:
  `@project:` já cobre a raiz inteira do projeto; alias seria atalho para
  subpastas frequentes. Esforço: pequeno. Risco: gramática crescer sem uso real.

## Limites de recurso para desenvolver (não repetir o travamento)

Esta máquina (16 GB RAM, swap sempre ocupada) travou com builds/cargos em
paralelo (load de 15min já chegou a 54,86). Regra permanente de
desenvolvimento:

```bash
uptime; free -m   # antes de qualquer cargo: load 1min > 8 ou RAM livre < 3 GB → não builde
timeout 600 nice -n 15 env CARGO_BUILD_JOBS=1 cargo test -p <crate> -j1   # um por vez, nunca o workspace
```

GUI (Slint/Skia): `timeout 900`, sempre o teste direcionado
(`--test design`, `--test tools`, ...), nunca `cargo build` da GUI à toa.
Sem `cargo clean` (o cache é o que torna o próximo build barato).
