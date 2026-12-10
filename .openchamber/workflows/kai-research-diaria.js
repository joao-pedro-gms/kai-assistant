export const meta = {
  name: 'kai-research-diaria',
  description: 'Pesquisa libs open source compatíveis, metodologias novas, agentes e recursos para o kAI Assistant, analisa no código onde cada achado se encaixa e quais os ganhos, e registra um relatório em docs/research',
  phases: ['Preparar', 'Pesquisar', 'Triar', 'Analisar', 'Relatar'],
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
  const corteMetodo = new Date(agora.getTime() - 183 * 24 * 60 * 60 * 1000);
  return { hoje: agora.toISOString().slice(0, 10), corte: corte.toISOString().slice(0, 10), corteMetodo: corteMetodo.toISOString().slice(0, 10) };
});

log('Execução de ' + datas.hoje + ' — itens devem ter atividade verificável desde ' + datas.corte);

const CRITERIO = `Critérios de pronto desta execução (aplicar item a item):
1. Atualidade com evidência datada. Libs, crates, agentes e recursos: open source com último commit/release desde ${datas.corte} (API do GitHub https://api.github.com/repos/OWNER/REPO mostra "pushed_at", ou página de releases). Metodologias (técnica, padrão ou prática): publicada ou revisada de forma relevante desde ${datas.corteMetodo}, com fonte primária (artigo, documentação, especificação, post de quem a criou).
2. Compatibilidade verificada (obrigatória para libs): licença compatível com o MIT do projeto (MIT, Apache-2.0, BSD, ISC, Zlib; copyleft forte descarta); utilizável a partir de Rust no Linux; não exige bumpar Slint (=1.19.1); custo declarado de dependências transitivas, build C/C++ e runtime async (o código próprio é síncrono: threads e ureq).
3. Cada item mapeado a um ponto CONCRETO do projeto (crate/módulo real, com caminho no repo).
4. Cada item mantido tem análise de encaixe no código, ganhos esperados com a origem de cada número, avaliação crítica e issue proposta (título e corpo prontos para abrir). Ganho não medido é chamado de estimativa.
Restrições de todo o run: NÃO instalar nada; NÃO rodar cargo build/test/add nem outro comando pesado; NÃO alterar código nem arquivo existente (a única escrita permitida no run inteiro é o arquivo do relatório em docs/research/); NÃO sugerir reescrita do que já existe — toda sugestão é aditiva (dependência nova, crate novo, módulo novo, prática nova, novo ADR).`;

const SCHEMA_CONTEXTO = {
  type: 'object',
  properties: {
    resumoProduto: { type: 'string' },
    areas: { type: 'array', items: { type: 'object', properties: { nome: { type: 'string' }, caminho: { type: 'string' }, descricao: { type: 'string' } }, required: ['nome', 'caminho', 'descricao'] } },
    naoObjetivos: { type: 'array', items: { type: 'string' } },
    dependencias: { type: 'array', items: { type: 'string' } },
    relatoriosAnteriores: { type: 'array', items: { type: 'object', properties: { arquivo: { type: 'string' }, itens: { type: 'array', items: { type: 'string' } } }, required: ['arquivo', 'itens'] } },
  },
  required: ['resumoProduto', 'areas', 'naoObjetivos', 'dependencias', 'relatoriosAnteriores'],
};

const SCHEMA_DIAGNOSTICO = {
  type: 'object',
  properties: {
    lacunas: { type: 'array', items: { type: 'object', properties: {
      titulo: { type: 'string' },
      caminho: { type: 'string' },
      evidencia: { type: 'string' },
      oQuePesquisar: { type: 'string' },
    }, required: ['titulo', 'caminho', 'evidencia', 'oQuePesquisar'] } },
  },
  required: ['lacunas'],
};

phase('Preparar');
log('Mapeando o projeto e diagnosticando lacunas que guiam a pesquisa');

const [contexto, diagnostico] = await parallel([
  () => agent(`Você prepara o terreno da pesquisa diária do projeto kAI Assistant (workspace Rust, 16 crates em crates/, repositório atual).

Leia no repositório:
- AGENTS.md (invariantes de arquitetura e convenções)
- SPEC.md (visão, atores e não-objetivos da v1)
- GLOSSARY.md (vocabulário do domínio)
- docs/adr/*.md — os títulos de todos e, por inteiro, 0004 (política fail-closed), 0010 (FTS5) e 0016 (GUI Slint)
- Cargo.toml da raiz ([workspace.dependencies]) e crates/*/Cargo.toml — dependências atuais

Produza (JSON):
1. resumoProduto: 3-4 frases em português sobre o que o kAI é.
2. areas: até 14 áreas CONCRETAS, cada uma com nome curto, caminho real no repo (ex.: "crates/kai-policy") e uma frase sobre o que cobre.
3. naoObjetivos: não-objetivos da v1 e invariantes que limitam sugestões (ex.: kai-core sem I/O; clientes só falam protocolo; política fail-closed; Slint pinado =1.19.1; SQLite como verdade operacional; shell não é sandbox), cada um como string.
4. dependencias: dependências externas diretas já usadas, como "nome versão", para não sugerir o que já existe.
5. relatoriosAnteriores: com glob, liste docs/research/*.md (se existirem) e para cada um extraia "arquivo" e "itens" (lista dos itens/títulos citados), para evitar repetições entre execuções.`, {
    id: 'contexto',
    phase: 'Preparar',
    model: MODELO_BARATO,
    schema: SCHEMA_CONTEXTO,
  }),
  () => agent(`Você diagnostica o projeto kAI Assistant (workspace Rust, repositório atual) para dizer ONDE uma biblioteca open source ou uma metodologia nova traria ganho real. A pesquisa na web virá depois, guiada pelo seu diagnóstico.

Leia AGENTS.md, ARCHITECTURE.md, ROADMAP.md, docs/roadmap-agente-autoral.md, docs/token-audit.md e o código dos crates mais centrais. Se existir graphify-out/, use "graphify query" antes de varrer arquivos. Não rode build nem testes.
${foco ? 'FOCO PEDIDO PELO USUÁRIO: ' + foco + ' — concentre o diagnóstico nele.' : ''}

Procure: código feito à mão que uma lib madura cobriria; fragilidades de correção ou segurança; custo de tokens e contexto; desempenho; qualidade e avaliação do agente; testes; itens de roadmap ainda abertos; práticas de engenharia ausentes.

Responda (JSON) com até 10 lacunas, as de maior impacto primeiro: "titulo", "caminho" (crate/arquivo real), "evidencia" (arquivo:linha ou trecho de documento que você de fato leu) e "oQuePesquisar" (que tipo de lib ou metodologia resolveria). Só afirme o que verificou.`, {
    id: 'diagnostico',
    phase: 'Preparar',
    model: MODELO_FORTE,
    schema: SCHEMA_DIAGNOSTICO,
  }),
]);

if (!contexto) {
  return { erro: 'O agente de contexto falhou. Nada foi pesquisado nem escrito.' };
}

const areasJson = JSON.stringify(contexto.areas, null, 1);
const naoObjetivos = contexto.naoObjetivos.map(n => '- ' + n).join('\n');
const anterioresJson = JSON.stringify(contexto.relatoriosAnteriores, null, 1);
const dependencias = contexto.dependencias.join(', ');
const lacunasJson = JSON.stringify(diagnostico ? diagnostico.lacunas : [], null, 1);
if (!diagnostico) log('Diagnóstico falhou — a pesquisa segue guiada só pelas áreas do projeto');

const SCHEMA_CANDIDATOS = {
  type: 'object',
  properties: {
    itens: { type: 'array', items: { type: 'object', properties: {
      nome: { type: 'string' },
      url: { type: 'string' },
      tipo: { type: 'string', enum: ['agente', 'lib', 'metodologia', 'recurso'] },
      licenca: { type: 'string' },
      atividade: { type: 'string' },
      compatibilidade: { type: 'string' },
      descricao: { type: 'string' },
      relevancia: { type: 'string' },
      areaSugerida: { type: 'string' },
    }, required: ['nome', 'url', 'tipo', 'licenca', 'atividade', 'compatibilidade', 'descricao', 'relevancia', 'areaSugerida'] } },
  },
  required: ['itens'],
};

const buscas = [
  { id: 'pesq-agentes', escopo: 'Agentes de código open source ("coding agents") e tendências ("trendings") da categoria: projetos novos ou em alta, releases marcantes, mudanças de direção relevantes. Fontes: GitHub trending e busca (pushed recente), Hacker News, blogs de ferramentas, awesome lists de agentes LLM.' },
  { id: 'pesq-crates-nucleo', escopo: 'Crates Rust úteis para o núcleo do kAI: daemon/IPC local, provedores LLM e roteamento, política/segurança/aprovação, orçamento de tokens e contexto, persistência (SQLite, rusqlite, FTS5, serde), execução de shell e timeouts, MCP (client e server).' },
  { id: 'pesq-crates-interfaces', escopo: 'Crates e recursos Rust úteis para as interfaces do kAI: TUI (ratatui/crossterm), GUI (ecossistema Slint/Skia — sem bumpar versão), widgets e componentes, animação/motion, CLI (clap), acessibilidade.' },
  { id: 'pesq-libs', escopo: 'Bibliotecas open source COMPATÍVEIS com o projeto, não só as óbvias: qualquer lib utilizável a partir de Rust (crate puro ou binding de lib C) que resolva uma das LACUNAS abaixo ou substitua trabalho manual futuro. Fontes: crates.io, lib.rs, GitHub, This Week in Rust.' },
  { id: 'pesq-metodologias', escopo: 'METODOLOGIAS novas (tipo "metodologia"): técnicas e práticas para agentes de IA e para este código — loop do agente, engenharia de contexto e economia de tokens, recuperação e memória, uso de ferramentas, subagentes, aprovação e segurança contra prompt injection, avaliação de agentes, testes (propriedade, fuzz, snapshot, mutação), arquitetura e entrega em Rust. Fontes: artigos (arXiv), blogs de engenharia de quem constrói agentes, especificações, Hacker News. Prefira técnica com resultado medido e diga qual foi o número e em que condições.' },
  { id: 'pesq-recursos', escopo: 'Recursos incorporáveis fora dos casos óbvios: servidores/ferramentas MCP úteis, especificações e protocolos, utilitários de avaliação e teste de agentes, bibliotecas de suporte (ex.: análise de repo, diffs, formatação), publicações de valor duradouro ("This Week in Rust", relatórios de estado da prática) cujo conteúdo possa virar decisão técnica ou ADR.' },
];

log(buscas.length + ' buscas em paralelo: agentes de código, libs compatíveis, metodologias, crates de núcleo e de interface, recursos incorporáveis');

const brutos = await parallel(buscas.map(b => () => agent(`Você pesquisa candidatos para a pesquisa diária de ferramentas do kAI Assistant.

ESCOPO DESTA BUSCA: ${b.escopo}
${foco ? 'FOCO PEDIDO PELO USUÁRIO NESTA EXECUÇÃO: ' + foco + ' — priorize candidatos dentro dele, mas não ignore achados excepcionais fora do foco.' : 'Sem foco especial nesta execução.'}

CONTEXTO DO PRODUTO: ${contexto.resumoProduto}

ÁREAS CONCRETAS DO PROJETO (mapee cada candidato a UMA delas, ou a um caminho real do repo):
${areasJson}

INVARIANTES/NÃO-OBJETIVOS — não traga nada que conflite com eles:
${naoObjetivos}

DEPENDÊNCIAS JÁ USADAS (não sugira o que já existe): ${dependencias}

LACUNAS DIAGNOSTICADAS NO PROJETO (priorize candidatos que resolvam alguma):
${lacunasJson}

COMO PESQUISAR: use as ferramentas de web (websearch/webfetch) e, para verificar atividade, a API do GitHub via webfetch ou curl: https://api.github.com/repos/OWNER/REPO (campo "pushed_at") e https://api.github.com/repos/OWNER/REPO/releases/latest. Se uma ferramenta de web não estiver disponível, use curl no shell.

PARA CADA CANDIDATO:
- Confirme a licença (página do repo ou API); registre em "licenca" (metodologia sem código: "não se aplica").
- "atividade": evidência datada (ex.: "pushed_at=AAAA-MM-DD (API GitHub)" ou data de publicação), dentro da janela do critério 1.
- "compatibilidade": para libs, licença, dependências e features relevantes (https://crates.io/api/v1/crates/NOME e a página do crate), build nativo, async, MSRV; para metodologias, o que ela pressupõe e se cabe nas invariantes.
- Em requisições externas use um nome genérico de cliente e não envie dados do usuário nem trechos do código do projeto.
- "descricao": o que é (1-2 frases). "relevancia": por que interessa ao kAI. "areaSugerida": uma área da lista acima ou caminho real (ex.: "crates/kai-mcp").
- Máximo 6 candidatos: qualidade acima de quantidade; descarte nichos sem aplicação plausível ao kAI.

${CRITERIO}

Leitura apenas: neste passo nada é instalado, escrito ou alterado no projeto.`, { id: b.id, phase: 'Pesquisar', model: MODELO_BARATO, schema: SCHEMA_CANDIDATOS })));

const achados = brutos.flatMap(r => (r && r.itens) ? r.itens : []);
log(achados.length + ' candidato(s) bruto(s) coletado(s)');

const SCHEMA_TRIAGEM = {
  type: 'object',
  properties: {
    itens: { type: 'array', items: SCHEMA_CANDIDATOS.properties.itens.items },
    descartados: { type: 'array', items: { type: 'object', properties: { nome: { type: 'string' }, motivo: { type: 'string' } }, required: ['nome', 'motivo'] } },
  },
  required: ['itens', 'descartados'],
};

let triagem = { itens: [], descartados: [] };
if (achados.length === 0) {
  log('Nenhum candidato bruto qualificado — o relatório registrará o resultado vazio com o que foi verificado');
} else {
  phase('Triar');
  log('Deduplicando e escolhendo os candidatos que valem análise no código');

  triagem = await agent(`Você faz a triagem dos candidatos da pesquisa diária do kAI Assistant: escolhe os que merecem análise aprofundada no código.

CONTEXTO DO PRODUTO: ${contexto.resumoProduto}

ÁREAS CONCRETAS DO PROJETO:
${areasJson}

LACUNAS DIAGNOSTICADAS:
${lacunasJson}

INVARIANTES/NÃO-OBJETIVOS (sugestão conflitante é descartada):
${naoObjetivos}

DEPENDÊNCIAS JÁ USADAS: ${dependencias}

RELATÓRIOS ANTERIORES EM docs/research (itens já tratados — repita APENAS se houver novidade material, e "relevancia" deve dizer qual):
${anterioresJson}

FOCO DESTA EXECUÇÃO: ${foco || 'nenhum — cobertura geral'}

CANDIDATOS BRUTOS (JSON):
${JSON.stringify(achados, null, 1)}

Sua tarefa:
1. Deduplicar: o mesmo projeto ou técnica vindo de duas buscas vira um item só.
2. Descartar com motivo honesto: fora da janela de atualidade; incompatível; já reportado sem novidade; conflito com invariante ou não-objetivo; aplicação forçada; exigiria reescrita.
3. Manter no máximo ${maxItens} itens, ordenados pelo ganho provável. Havendo qualidade, o conjunto deve trazer tanto libs quanto metodologias — não preencha cota com item fraco.

${CRITERIO}`, { id: 'triagem', phase: 'Triar', model: MODELO_FORTE, schema: SCHEMA_TRIAGEM });

  if (!triagem) {
    return { erro: 'A triagem falhou; o relatório não foi gerado.', candidatosBrutos: achados.length };
  }
}

const NIVEL = ['alto', 'medio', 'baixo'];
const SCHEMA_ANALISE = {
  type: 'object',
  properties: {
    recomendar: { type: 'boolean' },
    motivoRejeicao: { type: 'string' },
    area: { type: 'string' },
    caminhoArea: { type: 'string' },
    encaixe: { type: 'string' },
    compatibilidade: { type: 'string' },
    ganhos: { type: 'array', items: { type: 'object', properties: {
      ganho: { type: 'string' },
      magnitude: { type: 'string', enum: NIVEL },
      origem: { type: 'string', enum: ['verificado-no-codigo', 'fonte-externa', 'estimativa'] },
      comoMedir: { type: 'string' },
    }, required: ['ganho', 'magnitude', 'origem', 'comoMedir'] } },
    ganhoGeral: { type: 'string', enum: NIVEL },
    esforco: { type: 'string', enum: NIVEL },
    avaliacao: { type: 'string' },
    veredito: { type: 'string' },
    issueTitulo: { type: 'string' },
    issueCorpo: { type: 'string' },
  },
  required: ['recomendar', 'motivoRejeicao', 'area', 'caminhoArea', 'encaixe', 'compatibilidade', 'ganhos', 'ganhoGeral', 'esforco', 'avaliacao', 'veredito', 'issueTitulo', 'issueCorpo'],
};

const mantidos = triagem.itens.slice(0, maxItens);
const descartados = (triagem.descartados || []).slice();
let analises = [];
if (mantidos.length > 0) {
  phase('Analisar');
  log('Analisando no código o encaixe e os ganhos de ' + mantidos.length + ' item(ns)');

  analises = await parallel(mantidos.map((item, i) => () => agent(`Você analisa UM achado da pesquisa do kAI Assistant contra o código real do repositório atual: onde se encaixaria e o que se ganharia. Seja cético; "não vale a pena" é uma resposta válida.

ACHADO (JSON):
${JSON.stringify(item, null, 1)}

LACUNAS DIAGNOSTICADAS (confira no código antes de repetir):
${lacunasJson}

INVARIANTES/NÃO-OBJETIVOS:
${naoObjetivos}

COMO ANALISAR: leia AGENTS.md, os ADRs pertinentes em docs/adr/ e o código dos módulos afetados (se existir graphify-out/, comece por "graphify query"). Confira a documentação do achado na fonte (webfetch), sem enviar trechos do código para fora. Não rode build, testes nem cargo add.

Responda (JSON):
- "recomendar": false se, olhando o código, não há ganho que pague o custo, já está resolvido ou é incompatível; explique em "motivoRejeicao" (senão, string vazia).
- "area" e "caminhoArea": área e caminho real.
- "encaixe": onde entra (arquivo:linha que você leu), o que passa a fazer, como é hoje e quais invariantes toca.
- "compatibilidade": veredito verificado (licença, dependências transitivas, build, async, MSRV, ou pré-requisitos da metodologia).
- "ganhos": cada ganho possível, com magnitude, "origem" honesta (verificado-no-codigo, fonte-externa ou estimativa; número de terceiro vem com as condições em que foi medido) e "comoMedir" no kAI (teste, métrica ou experimento barato).
- "ganhoGeral" e "esforco": alto, medio ou baixo.
- "avaliacao": pontos fortes, pontos fracos, riscos e o que fica de fora.
- "veredito": recomendação curta e concreta (ex.: "incorporar no kai-mcp", "spike e medição", "discutir ADR", "monitorar").
- "issueTitulo": em português, imperativo e específico. "issueCorpo": Contexto; Proposição e onde; Área afetada; ligação com SPEC/ADR; Ganho esperado e como medir; Critérios de aceitação em lista.

${CRITERIO}`, { id: 'analise-' + (i + 1), label: item.nome, phase: 'Analisar', model: MODELO_FORTE, schema: SCHEMA_ANALISE })));
}

const itens = [];
const naoAnalisados = [];
mantidos.forEach((item, i) => {
  const a = analises[i];
  if (!a) naoAnalisados.push(item.nome);
  else if (!a.recomendar) descartados.push({ nome: item.nome, motivo: a.motivoRejeicao });
  else itens.push(Object.assign({}, item, a));
});
const saldo = x => NIVEL.indexOf(x.esforco) - NIVEL.indexOf(x.ganhoGeral);
itens.sort((a, b) => saldo(b) - saldo(a));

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

const relatorio = await agent(`Você escreve o relatório da pesquisa diária do kAI Assistant.

Conteúdo consolidado (JSON). Os ITENS já vêm ordenados por ganho frente ao esforço:
ITENS: ${JSON.stringify(itens, null, 1)}
DESCARTADOS: ${JSON.stringify(descartados, null, 1)}
NÃO ANALISADOS (o agente de análise falhou): ${JSON.stringify(naoAnalisados)}
LACUNAS DIAGNOSTICADAS NO PROJETO: ${lacunasJson}

Escreva o arquivo docs/research/${datas.hoje}-kai-research.md (se esse arquivo já existir, use sufixo -2, -3...; nunca sobrescreva). Este é o ÚNICO arquivo que você pode escrever.

Formato do arquivo, todo em português:
# Pesquisa de ferramentas e metodologias — ${datas.hoje}
- **Foco:** ${foco || 'cobertura geral'}
- **Resumo executivo:** 3-5 linhas: o que fazer primeiro e por quê.
- **Método:** 1-2 frases (diagnóstico do código, busca na web, triagem, análise item a item; corte ${datas.corte} para libs e ${datas.corteMetodo} para metodologias; ganhos não foram medidos por execução).
- **Tabela-resumo** | Item | Tipo | Área (caminho) | Ganho | Esforço | Veredito |, na ordem recebida.
- **Onde o projeto pode ganhar:** | Lacuna | Caminho | Itens que a atendem | (use "nenhum nesta execução" quando for o caso).
- Uma seção por item (### N. Nome — TIPO), com subseções: "O que é" (descricao, url, licenca, atividade), "Compatibilidade", "Onde se encaixa" (encaixe, area, caminhoArea), "Ganhos possíveis" (tabela | Ganho | Magnitude | Origem | Como medir |), "Avaliação crítica", "Veredito", "Issue proposta" (bloco de código com título e corpo, pronto para colar).
- Seção **Descartados desta execução:** nome + motivo em 1 linha. Liste também os não analisados, se houver.
- Seção **Critérios de pronto:** checklist item a item, com contagem; marque [x] só o que de fato foi cumprido.
- Se a lista de itens for VAZIA, explique o que foi buscado e por que nada passou.

Responda (JSON): "arquivo" (caminho escrito), "itens" (quantidade no relatório), "resumo" (2-3 frases do achado principal).

${CRITERIO}`, { id: 'relatorio', phase: 'Relatar', model: MODELO_FORTE, schema: SCHEMA_RELATORIO });

if (!relatorio) {
  return { erro: 'Falha ao escrever o relatório em docs/research.', itensAnalisados: itens.length };
}

log('Relatório em ' + relatorio.arquivo + ': ' + relatorio.itens + ' item(ns)');

return {
  arquivo: relatorio.arquivo,
  itens: relatorio.itens,
  descartados: descartados.length,
  naoAnalisados: naoAnalisados.length,
  resumo: relatorio.resumo,
};
