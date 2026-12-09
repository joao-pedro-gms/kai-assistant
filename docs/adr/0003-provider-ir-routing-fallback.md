# ADR-0003: IR canônica de provedor, rota por regras e fallback por classe de falha

Status: accepted (default da sabatina, ratificar antes de codar)

O núcleo do agente fala uma IR própria de blocos (texto, tool call, tool result, thinking, usage) e adaptadores por provedor traduzem nas bordas; a Rota é uma lista ordenada de tentativas produzida por regras declarativas sobre metadados da Run (tipo de tarefa, `local-only`, capacidades, janela, teto de custo) — sem roteador por ML no MVP. Fallback é livre apenas antes do primeiro token; depois dele, só retomada com conversa reconstruída; e Ação já executada nunca é reexecutada (IDs persistidos antes de executar). Circuit breaker por provedor e orçamento duro por Run completam o desenho.

Considered Options: um adaptador por SDK oficial de provedor (formatos mudam por baixo, streaming roubado); denominador comum "JSON único" forçado (perde thinking e quebra em provedores reais); roteamento/classificação por LLM (custa uma chamada para economizar uma, sem dados para calibrar).

Consequences: quatro adaptadores no MVP (OpenAI-compatível genérico cobrindo OpenRouter/vLLM/llama.cpp, Anthropic, Gemini, Ollama); capacidades são declaradas por modelo na config (default conservador para tools em modelo local); a semântica de falha precisa ser testável provedor a provedor.
