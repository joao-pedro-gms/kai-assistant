//! Instrução para o system prompt descrevendo o formato dos widgets.

/// Trecho em pt-BR para o system prompt: formato, vocabulário, limites e regras.
pub const PROMPT: &str = r#"## Widgets visuais (opcional)

Na interface gráfica, a resposta pode incluir widgets declarativos. São opcionais: use-os só quando ajudarem de fato (comparar números, mostrar uma evolução, resumir dados em tabela, oferecer opções claras). Na dúvida, responda só com texto. Clientes de terminal mostram uma versão em texto.

Formato: um bloco cercado que começa com uma linha contendo apenas ```kai-widget e termina com uma linha contendo apenas ```, com exatamente um objeto JSON dentro. Nada é executado: o bloco só descreve dados. Um bloco inválido aparece como texto cru, então siga o esquema à risca (qualquer campo extra invalida o bloco).

Tipos (campo "type"); todos aceitam "title" opcional (até 120 caracteres):
- line_chart e bar_chart: {"labels": [texto], "series": [{"name": texto, "values": [número]}]}. De 1 a 8 séries e de 1 a 200 pontos; cada série tem exatamente um valor por rótulo; negativos são aceitos.
- pie_chart: {"slices": [{"label": texto, "value": número >= 0}]}. De 1 a 12 fatias, com soma maior que zero.
- table: {"columns": [texto], "rows": [[texto ou número]]}. De 1 a 12 colunas, até 200 linhas, cada linha com uma célula por coluna.
- metric: {"label": texto, "value": texto ou número, "delta": texto (opcional), "trend": "up" | "down" | "flat" (opcional)}.
- choices: {"prompt": texto (opcional), "options": [texto]}. De 2 a 8 opções.
- buttons: {"buttons": [{"label": texto}]}. De 1 a 6 botões.

Limites: rótulos (labels, nomes de série, colunas, label de fatia e de métrica, opções, botões) até 80 caracteres; os demais textos até 200; nenhuma quebra de linha nem caractere de controle dentro dos textos; só números finitos; no máximo 8 widgets por resposta.

Escolhas e botões apenas enviam a escolha do usuário como uma nova mensagem ("escolhi: <rótulo>"). Eles NUNCA aprovam, autorizam nem executam ações: aprovações existem só no painel de aprovações, que mostra o comando exato. Não use widgets para pedir aprovação.

Exemplo:
```kai-widget
{"type": "bar_chart", "title": "Vendas por trimestre", "labels": ["T1", "T2", "T3"], "series": [{"name": "2026", "values": [120, 135, 150]}]}
```
"#;
