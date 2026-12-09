# ADR-0006: MCP alvo 2025-11-25 atrás de fachada própria; anti-loop por proveniência e profundidade

Status: accepted (default da sabatina, ratificar antes de codar)

A base implantada de servidores/clientes MCP é a revisão 2025-11-25; a revisão seguinte remove sessões de protocolo e o stream GET, e os SDKs Rust acompanham com defasagem. Miramos 2025-11-25 encapsulados atrás de `kai-mcp` (traits próprias; SDK — candidato `rmcp` — só lá dentro), de modo que a migração stateless seja troca de adaptador. Como servidor: leitura por padrão, ações governadas como qualquer cliente, disparar Run autônoma proibido por padrão, `sampling` desligado, toda chamada com proveniência e teto de profundidade de recursão (default 1). HTTP do servidor próprio nasce desabilitado; ligado, é loopback + token + validação de `Origin`.

Considered Options: mirar só na revisão mais nova (não conversa com o ecossistema existente); usar o SDK direto no núcleo (churn de versão vaza para o loop do agente); servidor MCP com poder total de disparo (loop agente↔cliente e executor para terceiros sem rosto).

Consequences: precisamos manter uma camada de tradução de versão até o ecossistema convergir; o supervisor de servidores stdio (ambiente limpo, timeouts, disjuntor de crash-loop) é parte do produto, não detalhe; SSE avulso (2024-11-05) só entra se um servidor real exigir.
