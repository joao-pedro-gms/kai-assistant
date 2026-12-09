# ADR-0013: Presets de provedor para planos de assinatura, com protocolo visível e tudo sobrescrevível

Status: accepted (implementado na v0.1)

Planos e gateways de assinatura não são protocolos novos: OpenCode Go (`https://opencode.ai/zen/go/v1`),
Ollama Cloud (`https://ollama.com/v1`) e MiniMax Token Plan (`https://api.minimax.io/v1`) falam
Chat Completions; Kimi for Coding (`https://api.moonshot.ai/anthropic`) e Claude Agent
(`https://api.anthropic.com`) falam Messages. Em vez de cinco adaptadores de marca (duplicando
auth, streaming e erros), criamos um registro de presets que mapeia `kind` → protocolo + base URL
padrão + variáveis de chave + estilo de auth, e reutiliza os adaptadores OpenAI/Anthropic já
testados. Preset é conveniência, não abstração opaca: `base_url`, `auth`
(`bearer`/`api_key`/`none`/`header:<Nome>`), `headers` e `models` estáticos continuam
configuráveis, porque esses planos mudam endpoints, regiões (MiniMax China) e line-ups.

Modelos declarados estaticamente (`id`, contexto, modalidades de entrada/saída, parâmetros)
existem por dois motivos: vários desses gateways não expõem catálogo utilizável, e o roteamento
por modalidade precisa das capacidades **antes** de qualquer chamada. Quando há catálogo
OpenAI-compatível, ele é consultado; em Anthropic-protocol, a lista estática manda e um
`models_url` opcional (`{base}/v1/models`) serve de fallback.

Considered Options: um crate/adaptador por plano (custo de manutenção sem ganho de protocolo);
forçar todos por OpenRouter (perde quota/assinatura e adiciona intermediário); exigir `kind:
openai` + base URL manual em todos os casos (funciona, mas esconde o "caminho feliz" e a chave
certa por plano); OAuth interativo por plano (fora de escopo: aqui é chave/estática).

Consequences: a lista de presets é código (não dados), então novos planos exigem release — a
alternativa seria um catálogo remoto, que quebra o princípio local-first; `auth` por header
genérico cobre gateways que fogem do Bearer/x-api-key; a chave pode vir de `secret://`, de
`api_key` literal ou das envs do plano, e `kai doctor` mostra quando ela não resolveu; erros de
plano (402/404/429) continuam mapeados nas mesmas classes, então fallback e circuit breaker
valem igual.
