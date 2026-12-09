# ADR-0015: Otimização de tokens em três camadas — Ponytail (prompt), RTK (shell), Headroom (resultados)

Status: accepted (implementado na v0.1)

O custo de um agente mora em três lugares distintos, e cada camada abaixo ataca um deles,
sem substituir as outras:

1. **Saída do modelo (Ponytail)** — nos tokens mais caros (output). Adotamos as regras de
   `DietrichGebert/ponytail` (MIT) como prompt de sistema por níveis (`lite/full/ultra`):
   escada da menor mudança completa, teste obrigatório em lógica não-trivial, término
   declarando omissões/risco. Texto adaptado e atribuído em `kai-tokens/src/ponytail.rs`;
   a skill completa é instalável em `skills_dir`.
2. **Saída de comandos (RTK)** — o binário `rtk` (rtk-ai/rtk) já filtra 100+ comandos com
   economia medida por `rtk gain`. Em vez de reimplementar filtros, reescrevemos comandos
   simples do shell para `rtk …` no executor (como os hooks do próprio RTK), só quando o
   binário existe e declara suporte ao subcomando; compostos (pipes/redirects/$()) nunca são
   tocados. Sem binário, modo `auto` degrada para execução crua silenciosa.
3. **Resultados e contexto (Headroom)** — comprimimos tool results antes de voltarem ao
   modelo, com preservação de erro (JSON: erros/fronteiras/outliers estatísticos;
   logs: erros intactos, rotina deduplicada; diffs: mudanças + 1 linha de contexto).
   Dois backends atrás da mesma interface: o `headroom-ai` Python real (venv gerenciado
   em `~/.local/share/kai/headroom`, instalado por `kai tokens headroom-install`, driven por
   JSON via subprocesso com `HEADROOM_OFFLINE=1` e fallback nativo em qualquer falha) e um
   SmartCrusher nativo em Rust, sempre disponível. Compressão é reversível via CCR local
   (`headroom.retrieve`), e toda economia entra num ledger auditável (`kai tokens`).

Considered Options: depender do Python do Headroom sempre (a máquina do usuário pode não tê-lo;
o daemon é Rust e não deve exigir runtime extra para funcionar); usar o proxy do Headroom para
todo o tráfego (só cobre provedores OpenAI/Anthropic e muda a topologia de rede do daemon);
reescrever os filtros do RTK em Rust (duplicaria 100+ filtros testados a montante); confiar
só na compressão de contexto existente (compactação ataca histórico, não o live-zone de
resultados novos); telemetria de economia para fora (quebra o local-first).

Consequences: três interruptores independentes em `token_opt` (qualquer camada pode desligar);
o `headroom.retrieve` vira mais uma ferramenta governável pela política; o ledger mede apenas
RTK/Headroom (Ponytail economiza na geração — não mensurável localmente sem contrafactual,
honestidade herdada do próprio Headroom); instaladores (`headroom-install`) executam processos
externos longos na conexão do daemon e por isso são comandos explícitos, nunca automáticos.
