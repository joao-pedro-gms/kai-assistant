export const meta = {
  name: 'kai-research-diaria',
  description: 'Pesquisa ferramentas e recursos úteis para o kAI Assistant (agentes de código open source e crates Rust) e registra um relatório em docs/research',
  phases: ['Preparar', 'Pesquisar', 'Avaliar', 'Relatar'],
  args: {
    foco: { type: 'text', description: 'Foco opcional desta execução (ex.: "TUI", "MCP", "política e segurança"). Vazio = cobertura geral', required: false },
    maxItens: { type: 'integer', description: 'Máximo de itens no relatório final', default: 8, required: false },
  },
};

const MODELO_BARATO = 'opencode/deepseek-v4.1-flash-free';
const MODELO_FORTE = 'claude-agent/sonnet';
const foco = (args.foco || '').trim();
const maxItens = args.maxItens || 8;

const datas = await step('datas', () => {
  const agora = new Date();
  const corte = new Date(agora.getTime() - 31 * 24 * 60 * 60 * 1000);
  return { hoje: agora.toISOString().slice(0, 10), corte: corte.toISOString().slice(0, 10) };
});

log('Execução de ' + datas.hoje + ' — itens devem ter atividade verificável desde ' + datas.corte);

const CRITERIO = `Critérios de pronto desta execução (aplicar item a item):
1. Open source com atividade nos últimos 1 mês: último commit/release desde ${datas.corte}, com evidência (API do GitHub https://api.github.com/repos/OWNER/REPO mostra "pushed_at", ou página de releases).
2. Cada item mapeado a uma área CONCRETA do projeto (crate/módulo real, com caminho no repo).
3. Cada item com avaliação crítica de aplicabilidade ao kAI + issue proposta (título e corpo prontos para abrir).
Restrições de todo o run: NÃO instalar nada; NÃO alterar código nem arquivo existente (a única escrita permitida no run inteiro é o arquivo do relatório em docs/research/); NÃO sugerir reescrita do que já existe — toda sugestão é aditiva (dependência nova, crate novo, módulo novo, novo ADR).`;

const SCHEMA_CONTEXTO = {
  type: 'object',
  properties: {
    resumoProduto: { type: 'string' },
    areas: { type: 'array', items: { type: 'object', properties: { nome: { type: 'string' }, caminho: { type: 'string' }, descricao: { type: 'string' } }, required: ['nome', 'caminho', 'descricao'] } },
    naoObjetivos: { type: 'array', items: { type: 'string' } },
    relatoriosAnteriores: { type: 'array', items: { type: 'object', properties: { arquivo: { type: 'string' }, itens: { type: 'array', items: { type: 'string' } } }, required: ['arquivo', 'itens'] } },
  },
  required: ['resumoProduto', 'areas', 'naoObjetivos', 'relatoriosAnteriores'],
};

phase('Preparar');
log('Mapeando áreas do projeto, invariantes e relatórios anteriores em docs/research');

const contexto = await agent(`Você prepara o terreno da pesquisa diária de ferramentas do projeto kAI Assistant (workspace Rust, 16 crates em crates/, repositório atual).

Leia no repositório:
- AGENTS.md (invariantes de arquitetura e convenções)
- SPEC.md (visão, atores e não-objetivos da v1)
- GLOSSARY.md (vocabulário do domínio)
- docs/adr/*.md — os títulos de todos e, por inteiro, 0004 (política fail-closed), 0010 (FTS5) e 0016 (GUI Slint)
- crates/*/Cargo.toml — dependências atuais de cada crate

Produza (JSON):
1. resumoProduto: 3-4 frases em português sobre o que o kAI é.
2. areas: até 14 áreas CONCRETAS, cada uma com nome curto, caminho real no repo (ex.: "crates/kai-policy") e uma frase sobre o que cobre.
3. naoObjetivos: não-objetivos da v1 e invariantes que limitam sugestões (ex.: kai-core sem I/O; clientes só falam protocolo; política fail-closed; Slint pinado =1.19.1; SQLite como verdade operacional; shell não é sandbox), cada um como string.
4. relatoriosAnteriores: com glob, liste docs/research/*.md (se existirem) e para cada um extraia "arquivo" e "itens" (lista dos itens/títulos citados), para evitar repetições entre execuções.`, {
  id: 'contexto',
  phase: 'Preparar',
  model: MODELO_BARATO,
  schema: SCHEMA_CONTEXTO,
});

if (!contexto) {
  return { erro: 'O agente de contexto falhou. Nada foi pesquisado nem escrito.' };
}

const areasJson = JSON.stringify(contexto.areas, null, 1);
const naoObjetivos = contexto.naoObjetivos.map(n => '- ' + n).join('\n');
const anterioresJson = JSON.stringify(contexto.relatoriosAnteriores, null, 1);

const SCHEMA_CANDIDATOS = {
  type: 'object',
  properties: {
    itens: { type: 'array', items: { type: 'object', properties: {
      nome: { type: 'string' },
      url: { type: 'string' },
      tipo: { type: 'string', enum: ['agente', 'crate', 'recurso'] },
      licenca: { type: 'string' },
      atividade: { type: 'string' },
      descricao: { type: 'string' },
      relevancia: { type: 'string' },
      areaSugerida: { type: 'string' },
    }, required: ['nome', 'url', 'tipo', 'licenca', 'atividade', 'descricao', 'relevancia', 'areaSugerida'] } },
  },
  required: ['itens'],
};

const buscas = [
  { id: 'pesq-agentes', escopo: 'Agentes de código open source ("coding agents") e tendências ("trendings") da categoria: projetos novos ou em alta, releases marcantes, mudanças de direção relevantes. Fontes: GitHub trending e busca (pushed recente), Hacker News, blogs de ferramentas, awesome lists de agentes LLM.' },
  { id: 'pesq-crates-nucleo', escopo: 'Crates Rust úteis para o núcleo do kAI: daemon/IPC local, provedores LLM e roteamento, política/segurança/aprovação, orçamento de tokens e contexto, persistência (SQLite, rusqlite, FTS5, serde), execução de shell e timeouts, MCP (client e server).' },
  { id: 'pesq-crates-interfaces', escopo: 'Crates e recursos Rust úteis para as interfaces do kAI: TUI (ratatui/crossterm), GUI (ecossistema Slint/Skia — sem bumpar versão), widgets e componentes, animação/motion, CLI (clap), acessibilidade.' },
  { id: 'pesq-recursos', escopo: 'Recursos incorporáveis fora dos casos óbvios: servidores/ferramentas MCP úteis, especificações e protocolos, utilitários de avaliação e teste de agentes, bibliotecas de suporte (ex.: análise de repo, diffs, formatação), publicações de valor duradouro ("This Week in Rust", relatórios de estado da prática) cujo conteúdo possa virar decisão técnica ou ADR.' },
];

log('4 buscas em paralelo: agentes de código (trendings), crates de núcleo, crates de interface, recursos incorporáveis');

const brutos = await parallel(buscas.map(b => () => agent(`Você pesquisa candidatos para a pesquisa diária de ferramentas do kAI Assistant.

ESCOPO DESTA BUSCA: ${b.escopo}
${foco ? 'FOCO PEDIDO PELO USUÁRIO NESTA EXECUÇÃO: ' + foco + ' — priorize candidatos dentro dele, mas não ignore achados excepcionais fora do foco.' : 'Sem foco especial nesta execução.'}

CONTEXTO DO PRODUTO: ${contexto.resumoProduto}

ÁREAS CONCRETAS DO PROJETO (mapee cada candidato a UMA delas, ou a um caminho real do repo):
${areasJson}

INVARIANTES/NÃO-OBJETIVOS — não traga nada que conflite com eles:
${naoObjetivos}

COMO PESQUISAR: use as ferramentas de web (websearch/webfetch) e, para verificar atividade, a API do GitHub via webfetch ou curl: https://api.github.com/repos/OWNER/REPO (campo "pushed_at") e https://api.github.com/repos/OWNER/REPO/releases/latest. Se uma ferramenta de web não estiver disponível, use curl no shell.

PARA CADA CANDIDATO:
- Confirme open source e a licença (página do repo ou API); registre em "licenca".
- Confirme atividade recente com evidência datada em "atividade" (ex.: "pushed_at=2026-12-05 (API GitHub)"); só aceite atividade desde ${datas.corte}.
- "descricao": o que é (1-2 frases). "relevancia": por que interessa ao kAI. "areaSugerida": uma área da lista acima ou caminho real (ex.: "crates/kai-mcp").
- Máximo 5 candidatos: qualidade acima de quantidade; descarte nichos sem aplicação plausível ao kAI.

${CRITERIO}

Leitura apenas: neste passo nada é instalado, escrito ou alterado no projeto.`, { id: b.id, phase: 'Pesquisar', model: MODELO_BARATO, schema: SCHEMA_CANDIDATOS })));

const achados = brutos.flatMap(r => (r && r.itens) ? r.itens : []);
log(achados.length + ' candidato(s) bruto(s) coletado(s)');

const SCHEMA_AVALIADOS = {
  type: 'object',
  properties: {
    itens: { type: 'array', items: { type: 'object', properties: {
      tipo: { type: 'string', enum: ['agente', 'crate', 'recurso'] },
      nome: { type: 'string' },
      url: { type: 'string' },
      licenca: { type: 'string' },
      atividade: { type: 'string' },
      descricao: { type: 'string' },
      relevancia: { type: 'string' },
      avaliacao: { type: 'string' },
      veredito: { type: 'string' },
      area: { type: 'string' },
      caminhoArea: { type: 'string' },
      issueTitulo: { type: 'string' },
      issueCorpo: { type: 'string' },
    }, required: ['tipo', 'nome', 'url', 'licenca', 'atividade', 'descricao', 'relevancia', 'avaliacao', 'veredito', 'area', 'caminhoArea', 'issueTitulo', 'issueCorpo'] } },
    descartados: { type: 'array', items: { type: 'object', properties: { nome: { type: 'string' }, motivo: { type: 'string' } }, required: ['nome', 'motivo'] } },
  },
  required: ['itens', 'descartados'],
};

let avaliados;
if (achados.length === 0) {
  log('Nenhum candidato bruto qualificado — o relatório registrará o resultado vazio com o que foi verificado');
  avaliados = { itens: [], descartados: [] };
} else {
  phase('Avaliar');
  log('Avaliação crítica e deduplicação dos candidatos (modelo forte)');

  avaliados = await agent(`Você avalia criticamente os candidatos da pesquisa diária de ferramentas do kAI Assistant e escolhe o conjunto final do relatório.

CONTEXTO DO PRODUTO: ${contexto.resumoProduto}

ÁREAS CONCRETAS DO PROJETO:
${areasJson}

INVARIANTES/NÃO-OBJETIVOS (sugestão conflitante é descartada):
${naoObjetivos}

RELATÓRIOS ANTERIORES EM docs/research (itens já tratados — repita APENAS se houver novidade material, e a avaliação deve dizer qual):
${anterioresJson}

FOCO DESTA EXECUÇÃO: ${foco || 'nenhum — cobertura geral'}

CANDIDATOS BRUTOS (JSON):
${JSON.stringify(achados, null, 1)}

Sua tarefa:
1. Deduplicar: o mesmo projeto vindo de duas buscas vira um item só.
2. Verificar cada critério de pronto e DESCARTAR com motivo honesto em "descartados": sem evidência de atividade desde ${datas.corte}; não open source; já reportado antes sem novidade; conflito com invariante ou não-objetivo; aplicação forçada; ou exigiria instalar algo/reescrita de código existente.
3. Para cada item mantido (máximo ${maxItens}):
   - "avaliacao": crítica real — pontos fortes, pontos fracos, riscos (manutenção, licença, maturidade, conflito de arquitetura) e o que ficaria de fora.
   - "veredito": recomendação curta e concreta (ex.: "incorporar como dependência no kai-mcp", "monitorar por 3 meses", "discutir ADR").
   - "area" e "caminhoArea": UMA área concreta da lista (nome + caminho real do repo).
   - "issueTitulo": título de issue em português, imperativo e específico.
   - "issueCorpo": corpo de issue pronto para abrir — Contexto (1-2 frases); Proposição (o que incorporar/avaliar e onde); Área afetada (crate/caminho); Ligação com SPEC/ADR pertinentes quando houver; Critérios de aceitação em lista. A issue propõe estudo/incorporação: nunca instalar nem rodar nada.
   - "descricao" (o que é) e "relevancia" (por que importa ao kAI); "licenca" e "atividade" mantêm a evidência datada recebida.
   - Mantenha "tipo": agente, crate ou recurso.

${CRITERIO}`, { id: 'avaliacao', phase: 'Avaliar', model: MODELO_FORTE, schema: SCHEMA_AVALIADOS });

  if (!avaliados) {
    return { erro: 'A avaliação crítica falhou; o relatório não foi gerado.', candidatosBrutos: achados.length };
  }
}

const SCHEMA_RELATORIO = {
  type: 'object',
  properties: {
    arquivo: { type: 'string' },
    itens: { type: 'integer' },
    resumo: { type: 'string' },
  },
  required: ['arquivo', 'itens', 'resumo'],
};

phase('Relatar');
log('Gerando o relatório em docs/research (única escrita do run)');

const relatorio = await agent(`Você escreve o relatório da pesquisa diária de ferramentas do kAI Assistant.

Conteúdo final consolidado (JSON):
ITENS: ${JSON.stringify(avaliados.itens, null, 1)}
DESCARTADOS: ${JSON.stringify(avaliados.descartados, null, 1)}

Escreva o arquivo docs/research/${datas.hoje}-kai-research.md (se esse arquivo já existir de outra execução de hoje, use sufixo -2, -3...). Crie o diretório docs/research/ se necessário (a ferramenta de escrita cria as pastas). Este é o ÚNICO arquivo que você pode escrever; leitura de qualquer arquivo do projeto é permitida. Nada além disso é instalado, alterado ou executado.

Formato do arquivo, todo em português:
# Pesquisa de ferramentas — ${datas.hoje}
- **Foco:** ${foco || 'cobertura geral'}
- **Resumo executivo:** 3-5 linhas próprias (partindo do campo "resumo" dos dados).
- **Método:** 1-2 frases (fontes: GitHub trending/API, This Week in Rust, HN, awesome lists; verificação de atividade via API do GitHub com corte em ${datas.corte}).
- **Tabela-resumo** com colunas | Item | Tipo | Área (caminho) | Veredito |.
- Uma seção por item (### N. Nome — TIPO), com subseções: "O que é" (descricao + url + licenca), "Por que é relevante" (relevancia), "Avaliação crítica" (avaliacao), "Veredito" (veredito), "Área do projeto" (area — caminhoArea), "Issue proposta" (bloco de código com título e corpo da issue, pronto para colar numa nova issue).
- Seção **Descartados desta execução:** lista com nome + motivo em 1 linha.
- Seção **Critérios de pronto:** checklist [x] item a item, com a contagem (ex.: "N itens; todos open source com atividade desde ${datas.corte}; todos mapeados a área concreta; todos com avaliação e issue proposta").
- Se a lista de itens for VAZIA: escreva a seção explicando o resultado vazio desta execução (o que foi buscado, o que não passou nos critérios) mantendo o checklist honesto.

Responda (JSON): "arquivo" (caminho do arquivo escrito), "itens" (quantidade no relatório), "resumo" (2-3 frases do achado principal da execução).

${CRITERIO}`, { id: 'relatorio', phase: 'Relatar', model: MODELO_FORTE, schema: SCHEMA_RELATORIO });

if (!relatorio) {
  return { erro: 'Falha ao escrever o relatório em docs/research.', itensAvaliados: avaliados.itens.length };
}

log('Relatório em ' + relatorio.arquivo + ': ' + relatorio.itens + ' item(ns)');

return {
  arquivo: relatorio.arquivo,
  itens: relatorio.itens,
  descartados: (avaliados.descartados || []).length,
  resumo: relatorio.resumo,
};
