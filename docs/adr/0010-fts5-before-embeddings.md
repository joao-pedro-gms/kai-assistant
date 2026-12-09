# ADR-0010: Busca textual FTS5/BM25 antes de qualquer embedding

Status: accepted (default da sabatina, ratificar antes de codar)

A recuperação de Memória e histórico usa FTS5 (BM25) do SQLite sobre chunks Markdown (~500 tokens, overlap, por heading/parágrafo), com citações de proveniência injetadas dentro de um teto de contexto. Embeddings locais ficam para depois: exigem download de modelo, máquina de indexação vetorial e avaliação de qualidade — tudo antes de existir evidência de que a busca textual falha no uso real.

Considered Options: embeddings desde o início (custo fixo alto, benefício hipotético, mais uma dependência de modelo); grep cru sobre arquivos a cada Run (sem ranking, sem citações estáveis, lento fora de brinde); serviço externo de embeddings (quebra o local-first e vaza texto para fora).

Consequences: a trait de recuperação já nasce como a fronteira — trocar/entregar FTS5 por híbrido textual+vetorial depois não toca o loop do agente; qualidade da busca textual depende de chunking e metadados decentes, que entram no escopo da Fase 5.
