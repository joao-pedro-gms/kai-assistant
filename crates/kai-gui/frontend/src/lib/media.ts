// Mídia: as 9 operações `media.*` do daemon — montagem dos parâmetros a
// partir do formulário (provedor/modelo comuns + campos por operação) e
// leitura do resultado de cada uma. Porte fiel de `params()`/`show()` de
// `src/screens/media.rs` da GUI antiga (Slint): campos vazios são omitidos,
// obrigatórios são validados localmente antes de qualquer chamada.

export type MediaOpId =
  | 'image'
  | 'tts'
  | 'transcribe'
  | 'describe'
  | 'listen'
  | 'embed'
  | 'decide'
  | 'models'
  | 'rerank';

export interface MediaOpDef {
  id: MediaOpId;
  label: string;
  method: string;
  hint: string;
}

/** Ordem das operações na tela — a mesma da GUI antiga. */
export const MEDIA_OPS: readonly MediaOpDef[] = [
  { id: 'image', label: 'Gerar imagem', method: 'media.image', hint: 'Gera imagens com o provedor de imagem e salva no workspace.' },
  { id: 'tts', label: 'Texto em fala', method: 'media.tts', hint: 'Converte texto em fala e salva o áudio no workspace.' },
  { id: 'transcribe', label: 'Transcrever', method: 'media.transcribe', hint: 'Transcreve um arquivo de áudio.' },
  { id: 'describe', label: 'Descrever imagem', method: 'media.describe', hint: 'Descreve uma imagem com um modelo de visão.' },
  { id: 'listen', label: 'Ouvir áudio', method: 'media.listen', hint: 'Pede a um modelo de áudio que ouça e responda sobre o arquivo.' },
  { id: 'embed', label: 'Embeddings', method: 'media.embed', hint: 'Calcula embeddings de um ou mais textos.' },
  { id: 'decide', label: 'Decisões', method: 'media.decide', hint: 'Responde perguntas tipadas sobre um estado (decisões).' },
  { id: 'models', label: 'Modelos', method: 'media.models', hint: 'Lista os modelos de um provedor.' },
  { id: 'rerank', label: 'Reordenar', method: 'media.rerank', hint: 'Reordena documentos pela relevância para uma consulta.' },
];

export function mediaOpDef(id: MediaOpId): MediaOpDef {
  return MEDIA_OPS.find((op) => op.id === id) ?? MEDIA_OPS[0];
}

/** Todos os campos do formulário; trocar de operação não perde nada. */
export interface MediaForm {
  provider: string;
  model: string;
  imagePrompt: string;
  imageAspect: string;
  imageN: string;
  imageOut: string;
  ttsText: string;
  ttsVoice: string;
  ttsFormat: string;
  ttsOut: string;
  audioPath: string;
  imagePath: string;
  language: string;
  describePrompt: string;
  listenPrompt: string;
  embedTexts: string;
  decideState: string;
  decideQuestions: string;
  modelsModality: string;
  modelsQuery: string;
  rerankQuery: string;
  rerankDocs: string;
  rerankTop: string;
}

export const EMPTY_MEDIA_FORM: MediaForm = {
  provider: '',
  model: '',
  imagePrompt: '',
  imageAspect: '',
  imageN: '',
  imageOut: '',
  ttsText: '',
  ttsVoice: '',
  ttsFormat: '',
  ttsOut: '',
  audioPath: '',
  imagePath: '',
  language: '',
  describePrompt: '',
  listenPrompt: '',
  embedTexts: '',
  decideState: '',
  decideQuestions: '',
  modelsModality: '',
  modelsQuery: '',
  rerankQuery: '',
  rerankDocs: '',
  rerankTop: '',
};

/** Linhas não vazias de um campo multilinha, já aparadas. */
export function mediaLines(text: string): string[] {
  return text
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

export type MediaParamsResult =
  | { ok: true; params: Record<string, unknown> }
  | { ok: false; error: string };

/** Insere `key` só se o valor (aparado) não estiver vazio. */
function opt(params: Record<string, unknown>, key: string, value: string): void {
  const v = value.trim();
  if (v) {
    params[key] = v;
  }
}

function fail(error: string): MediaParamsResult {
  return { ok: false, error };
}

/**
 * Monta os parâmetros da operação a partir do formulário; `error` é a
 * validação local (nenhuma chamada é feita). Provedor/modelo são comuns a
 * todas as operações e só entram quando preenchidos.
 */
export function buildMediaParams(op: MediaOpId, form: MediaForm): MediaParamsResult {
  const params: Record<string, unknown> = {};
  opt(params, 'provider', form.provider);
  opt(params, 'model', form.model);

  switch (op) {
    case 'image': {
      const prompt = form.imagePrompt.trim();
      if (!prompt) return fail('Escreva a descrição da imagem.');
      params.prompt = prompt;
      opt(params, 'aspect_ratio', form.imageAspect);
      const nText = form.imageN.trim();
      if (nText) {
        if (!/^\d+$/.test(nText)) return fail('Quantidade deve ser um número de 1 a 10.');
        const n = Number(nText);
        if (n < 1 || n > 10) return fail('Quantidade deve ser um número de 1 a 10.');
        params.n = n;
      }
      opt(params, 'out', form.imageOut);
      break;
    }
    case 'tts': {
      const text = form.ttsText.trim();
      if (!text) return fail('Escreva o texto para falar.');
      params.text = text;
      opt(params, 'voice', form.ttsVoice);
      opt(params, 'format', form.ttsFormat);
      opt(params, 'out', form.ttsOut);
      break;
    }
    case 'transcribe':
    case 'listen': {
      const path = form.audioPath.trim();
      if (!path) return fail('Escolha um arquivo de áudio.');
      params.path = path;
      if (op === 'transcribe') {
        opt(params, 'language', form.language);
      } else {
        opt(params, 'prompt', form.listenPrompt);
      }
      break;
    }
    case 'describe': {
      const path = form.imagePath.trim();
      if (!path) return fail('Escolha um arquivo de imagem.');
      params.path = path;
      opt(params, 'prompt', form.describePrompt);
      break;
    }
    case 'embed': {
      const texts = mediaLines(form.embedTexts);
      if (texts.length === 0) return fail('Escreva ao menos um texto.');
      params.texts = texts;
      break;
    }
    case 'decide': {
      const qText = form.decideQuestions.trim();
      if (!qText) return fail('Informe as perguntas em JSON.');
      let questions: unknown;
      try {
        questions = JSON.parse(qText);
      } catch (e) {
        return fail(`Perguntas não são JSON válido: ${e instanceof Error ? e.message : String(e)}`);
      }
      params.questions = questions;
      // Como a GUI antiga (e a CLI): estado em JSON se for JSON, senão texto.
      const stateText = form.decideState.trim();
      if (stateText) {
        try {
          params.state = JSON.parse(stateText);
        } catch {
          params.state = stateText;
        }
      }
      break;
    }
    case 'models': {
      opt(params, 'modality', form.modelsModality);
      opt(params, 'query', form.modelsQuery);
      break;
    }
    case 'rerank': {
      const query = form.rerankQuery.trim();
      const docs = mediaLines(form.rerankDocs);
      if (!query || docs.length === 0) {
        return fail('Informe a consulta e ao menos um documento.');
      }
      params.query = query;
      params.documents = docs;
      const topText = form.rerankTop.trim();
      if (topText) {
        if (!/^\d+$/.test(topText)) return fail('Quantos manter deve ser um número positivo.');
        const topN = Number(topText);
        if (topN < 1) return fail('Quantos manter deve ser um número positivo.');
        params.top_n = topN;
      }
      break;
    }
  }
  return { ok: true, params };
}

/* ------------------------------------------------------------ resultado */

export interface MediaModelRow {
  id: string;
  name: string;
  input: string;
  output: string;
  context: number | null;
  free: boolean;
}

export interface RerankRow {
  index: number;
  score: number;
  document: string;
}

/** Resultado de uma operação: ocupado, erro, texto, arquivo e tabelas. */
export interface MediaOpResult {
  busy: boolean;
  error: string;
  text: string;
  detail: string;
  file: string;
  models: MediaModelRow[];
  rerank: RerankRow[];
}

export function emptyMediaResult(): MediaOpResult {
  return { busy: false, error: '', text: '', detail: '', file: '', models: [], rerank: [] };
}

/** Um resultado por operação, para trocar de aba sem perder o anterior. */
export function emptyMediaResults(): Record<MediaOpId, MediaOpResult> {
  const out = {} as Record<MediaOpId, MediaOpResult>;
  for (const op of MEDIA_OPS) {
    out[op.id] = emptyMediaResult();
  }
  return out;
}

function asRecord(v: unknown): Record<string, unknown> | null {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : null;
}

function str(v: unknown): string {
  return typeof v === 'string' ? v : '';
}

function strList(v: unknown): string {
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string').join(', ') : '';
}

/** Linhas da resposta de `media.models` (`{models: [...]}`). */
export function parseMediaModels(v: unknown): MediaModelRow[] {
  const list = asRecord(v)?.models;
  if (!Array.isArray(list)) return [];
  const rows: MediaModelRow[] = [];
  for (const item of list) {
    const rec = asRecord(item);
    if (!rec) continue;
    const id = str(rec.id) || str(rec.name);
    if (!id) continue;
    const context = typeof rec.context_length === 'number' ? rec.context_length : null;
    rows.push({
      id,
      name: str(rec.name),
      input: strList(rec.input_modalities),
      output: strList(rec.output_modalities),
      context,
      free: rec.free === true || rec.is_free === true,
    });
  }
  return rows;
}

/** Linhas da resposta de `media.rerank` (`{results: [...]}`). */
export function parseRerankRows(v: unknown): RerankRow[] {
  const list = asRecord(v)?.results;
  if (!Array.isArray(list)) return [];
  const rows: RerankRow[] = [];
  for (const item of list) {
    const rec = asRecord(item);
    if (!rec) continue;
    rows.push({
      index: typeof rec.index === 'number' ? rec.index : rows.length,
      score: typeof rec.score === 'number' ? rec.score : 0,
      document: str(rec.document),
    });
  }
  return rows;
}

/**
 * JSON resumido para "Detalhes": sem o texto (já mostrado), sem vetores e
 * sem as listas grandes que ganharam tabela própria (modelos, ranking).
 */
export function mediaDetail(v: unknown): string {
  const rec = asRecord(v);
  if (!rec) return '';
  const copy: Record<string, unknown> = { ...rec };
  for (const k of ['text', 'vectors', 'models', 'segments', 'results']) {
    delete copy[k];
  }
  if (Object.keys(copy).length === 0) return '';
  return JSON.stringify(copy, null, 2);
}

/**
 * Lê a resposta de uma operação: texto principal, arquivo gerado (imagem
 * ou áudio, para o botão de abrir) e as tabelas de modelos/ranking.
 * A imagem gerada não é pré-visualizada aqui: o webview não carrega
 * caminho local do disco — o botão "abrir" usa o aplicativo do sistema.
 */
export function summarizeMediaResult(op: MediaOpId, v: unknown): MediaOpResult {
  const rec = asRecord(v);
  const result = emptyMediaResult();
  if (!rec) return result;
  result.text = str(rec.text);
  result.detail = mediaDetail(rec);
  if (op === 'image') {
    const images = Array.isArray(rec.images) ? rec.images : [];
    const first = images.length > 0 ? asRecord(images[0]) : null;
    result.file = str(first?.path);
  } else if (op === 'tts') {
    result.file = str(rec.path);
  } else if (op === 'models') {
    result.models = parseMediaModels(rec);
  } else if (op === 'rerank') {
    result.rerank = parseRerankRows(rec);
  }
  return result;
}
