# ADR-0012: Roteamento por modelo de decisão com guardas, confiança e fallback para regras

Status: accepted (implementado na v0.1)

O roteamento determinístico por regras cobre custo/privacidade/capacidades, mas não a
escolha semântica "que tipo de trabalho é este turno". Adicionamos um roteador opcional
que pergunta a um modelo `decisions` (OpenRouter Alpha Decisions, ex.: Jev) qual rota
nomeada melhor descreve a tarefa, e opcionalmente qual esforço de raciocínio usar, usando
as descrições das rotas como critérios de uma pergunta `choice` e o estado do turno
(texto truncado + flags de modalidade) como contexto. O esforço escolhido é aplicado como
`reasoning.effort` no chat (OpenRouter) e cada rota pode fixar um `effort` de fallback.
Rotas declaram guardas estáticas (modalidade, `local_only`, `task_type`,
`needs_tools`); guardas filtram candidatos antes de gastar uma chamada, e uma única rota
elegível dispensa o modelo. Confiança mínima, cache por prompt+flags (decisões custam
dinheiro) e fallback obrigatório para as regras em qualquer falha tornam o modelo um
aconselhador, nunca um ponto único de falha. A decisão é exposta como evento
`routing.decided` e pelo método `routing.explain`.

Considered Options: um classificador LLM via chat (custa tokens de chat, devolve texto
livre sem confiança); roteamento só por regras (não entende intenção); deixar o modelo
escolher entre *todos* os modelos do catálogo (imprevisível, caro e difícil de auditar);
aprender o roteador com telemetria (sem dados ainda).

Consequences: o custo de decisão é real e por isso há cache e guardas; a decisão precisa
de provedor com `decisions` (nem todo provedor tem), então configs sem ele continuam
funcionando pelas regras; rotas com guardas mal declaradas podem excluir todas as opções —
e isso falha fechado, com motivo visível em `kai route`/`routing.decided`; o prompt do
turno (truncado a 4000 caracteres) é enviado ao provedor de decisão, o que entra no
modelo de privacidade e é coberto por `local_only`/`data_collection`.
