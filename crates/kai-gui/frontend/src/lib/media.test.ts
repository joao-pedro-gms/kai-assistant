import { describe, expect, it } from 'vitest';
import {
  buildMediaParams,
  EMPTY_MEDIA_FORM,
  mediaDetail,
  mediaLines,
  MEDIA_OPS,
  parseMediaModels,
  parseRerankRows,
  summarizeMediaResult,
  type MediaForm,
} from './media';

const form = (patch: Partial<MediaForm>): MediaForm => ({ ...EMPTY_MEDIA_FORM, ...patch });

describe('buildMediaParams — campos comuns', () => {
  it('omite provedor/modelo vazios e apara os preenchidos', () => {
    expect(buildMediaParams('image', form({ imagePrompt: 'um farol' }))).toEqual({
      ok: true,
      params: { prompt: 'um farol' },
    });
    expect(
      buildMediaParams('image', form({ imagePrompt: 'um farol', provider: ' openai ', model: 'gpt-image' })),
    ).toEqual({
      ok: true,
      params: { provider: 'openai', model: 'gpt-image', prompt: 'um farol' },
    });
  });

  it('cobre as 9 operações', () => {
    expect(MEDIA_OPS.map((o) => o.id)).toEqual([
      'image', 'tts', 'transcribe', 'describe', 'listen', 'embed', 'decide', 'models', 'rerank',
    ]);
    expect(MEDIA_OPS.map((o) => o.method)).toEqual([
      'media.image', 'media.tts', 'media.transcribe', 'media.describe', 'media.listen',
      'media.embed', 'media.decide', 'media.models', 'media.rerank',
    ]);
  });
});

describe('buildMediaParams — por operação', () => {
  it('image: prompt obrigatório; n vira número 1..10; opcionais omitidos', () => {
    expect(buildMediaParams('image', form({}))).toEqual({
      ok: false,
      error: 'Escreva a descrição da imagem.',
    });
    expect(
      buildMediaParams('image', form({ imagePrompt: 'p', imageAspect: '16:9', imageN: '3', imageOut: 'x.png' })),
    ).toEqual({ ok: true, params: { prompt: 'p', aspect_ratio: '16:9', n: 3, out: 'x.png' } });
    for (const bad of ['0', '11', 'x', '1.5']) {
      expect(buildMediaParams('image', form({ imagePrompt: 'p', imageN: bad }))).toEqual({
        ok: false,
        error: 'Quantidade deve ser um número de 1 a 10.',
      });
    }
  });

  it('tts: texto obrigatório; voz/formato/out opcionais', () => {
    expect(buildMediaParams('tts', form({}))).toMatchObject({ ok: false });
    expect(buildMediaParams('tts', form({ ttsText: ' olá ' }))).toEqual({
      ok: true,
      params: { text: 'olá' },
    });
    expect(
      buildMediaParams('tts', form({ ttsText: 'olá', ttsVoice: 'ana', ttsFormat: 'mp3', ttsOut: 'f.mp3' })),
    ).toEqual({ ok: true, params: { text: 'olá', voice: 'ana', format: 'mp3', out: 'f.mp3' } });
  });

  it('transcribe/listen: áudio obrigatório; idioma e instrução opcionais', () => {
    expect(buildMediaParams('transcribe', form({}))).toEqual({
      ok: false,
      error: 'Escolha um arquivo de áudio.',
    });
    expect(buildMediaParams('listen', form({}))).toMatchObject({ ok: false });
    expect(
      buildMediaParams('transcribe', form({ audioPath: ' a.mp3 ', language: 'pt' })),
    ).toEqual({ ok: true, params: { path: 'a.mp3', language: 'pt' } });
    expect(buildMediaParams('transcribe', form({ audioPath: 'a.mp3' }))).toEqual({
      ok: true,
      params: { path: 'a.mp3' },
    });
    expect(
      buildMediaParams('listen', form({ audioPath: 'a.mp3', listenPrompt: 'resuma' })),
    ).toEqual({ ok: true, params: { path: 'a.mp3', prompt: 'resuma' } });
  });

  it('describe: imagem obrigatória; prompt opcional', () => {
    expect(buildMediaParams('describe', form({}))).toEqual({
      ok: false,
      error: 'Escolha um arquivo de imagem.',
    });
    expect(buildMediaParams('describe', form({ imagePath: 'i.png' }))).toEqual({
      ok: true,
      params: { path: 'i.png' },
    });
    expect(
      buildMediaParams('describe', form({ imagePath: 'i.png', describePrompt: 'detalhe' })),
    ).toEqual({ ok: true, params: { path: 'i.png', prompt: 'detalhe' } });
  });

  it('embed: textos por linha, ao menos um', () => {
    expect(buildMediaParams('embed', form({ embedTexts: ' \n\n' }))).toMatchObject({ ok: false });
    expect(buildMediaParams('embed', form({ embedTexts: 'um\n\n dois \n ' }))).toEqual({
      ok: true,
      params: { texts: ['um', 'dois'] },
    });
  });

  it('decide: perguntas em JSON obrigatório; estado JSON ou texto', () => {
    expect(buildMediaParams('decide', form({}))).toMatchObject({ ok: false });
    const bad = buildMediaParams('decide', form({ decideQuestions: '{quebrado' }));
    expect(bad.ok).toBe(false);
    if (!bad.ok) expect(bad.error).toContain('Perguntas não são JSON válido');

    expect(
      buildMediaParams('decide', form({
        decideQuestions: '[{"id":"urgente","type":"boolean","question":"?"}]',
        decideState: '{"pedido":"x"}',
      })),
    ).toEqual({
      ok: true,
      params: {
        questions: [{ id: 'urgente', type: 'boolean', question: '?' }],
        state: { pedido: 'x' },
      },
    });
    // Estado que não é JSON vai como texto; vazio é omitido.
    expect(
      buildMediaParams('decide', form({ decideQuestions: '[]', decideState: 'o usuário pediu…' })),
    ).toEqual({ ok: true, params: { questions: [], state: 'o usuário pediu…' } });
    expect(buildMediaParams('decide', form({ decideQuestions: '[]' }))).toEqual({
      ok: true,
      params: { questions: [] },
    });
  });

  it('models: só modalidade/busca opcionais, além de provedor/modelo', () => {
    expect(buildMediaParams('models', form({}))).toEqual({ ok: true, params: {} });
    expect(
      buildMediaParams('models', form({ provider: 'openai', modelsModality: 'image', modelsQuery: 'gpt' })),
    ).toEqual({ ok: true, params: { provider: 'openai', modality: 'image', query: 'gpt' } });
  });

  it('rerank: consulta e documentos obrigatórios; top_n número positivo', () => {
    expect(buildMediaParams('rerank', form({}))).toMatchObject({ ok: false });
    expect(buildMediaParams('rerank', form({ rerankQuery: 'q' }))).toMatchObject({ ok: false });
    expect(buildMediaParams('rerank', form({ rerankDocs: 'd1' }))).toMatchObject({ ok: false });
    expect(
      buildMediaParams('rerank', form({ rerankQuery: ' q ', rerankDocs: 'd1\nd2', rerankTop: '2' })),
    ).toEqual({ ok: true, params: { query: 'q', documents: ['d1', 'd2'], top_n: 2 } });
    for (const bad of ['0', '-1', 'x']) {
      expect(buildMediaParams('rerank', form({ rerankQuery: 'q', rerankDocs: 'd', rerankTop: bad }))).toMatchObject({ ok: false });
    }
  });

  it('mediaLines apara e descarta vazias', () => {
    expect(mediaLines(' a \n\nb\n ')).toEqual(['a', 'b']);
    expect(mediaLines('')).toEqual([]);
  });
});

describe('leitura do resultado', () => {
  it('image: arquivo é o primeiro caminho de images[]', () => {
    const r = summarizeMediaResult('image', {
      text: '',
      images: [{ path: '/ws/gerada.png' }, { path: '/ws/outra.png' }],
      provider: 'p',
    });
    expect(r.file).toBe('/ws/gerada.png');
    expect(r.text).toBe('');
    expect(r.detail).toContain('"provider": "p"');
  });

  it('tts: arquivo é o path da resposta; sem path, sem arquivo', () => {
    expect(summarizeMediaResult('tts', { path: '/ws/fala.mp3' }).file).toBe('/ws/fala.mp3');
    expect(summarizeMediaResult('tts', { text: 'x' }).file).toBe('');
    expect(summarizeMediaResult('image', { text: 'x', images: [] }).file).toBe('');
  });

  it('detalhes omitem texto, vetores, modelos, segmentos e ranking', () => {
    const detail = mediaDetail({
      text: 'visível',
      vectors: [[0.1, 0.2]],
      models: [{ id: 'm' }],
      segments: [1],
      results: [{ index: 0 }],
      provider: 'p',
      count: 1,
    });
    expect(detail).not.toContain('visível');
    expect(detail).not.toContain('vectors');
    expect(detail).not.toContain('models');
    expect(detail).toContain('"provider": "p"');
    expect(detail).toContain('"count": 1');
    expect(mediaDetail({ text: 'só texto' })).toBe('');
    expect(mediaDetail(null)).toBe('');
    expect(mediaDetail('não-objeto')).toBe('');
  });

  it('models vira linhas de tabela tolerantes', () => {
    const rows = parseMediaModels({
      models: [
        { id: 'gpt-x', name: 'GPT X', input_modalities: ['text', 'image'], output_modalities: ['text'], context_length: 128000, is_free: true },
        { name: 'só-nome' },
        'lixo',
        { id: '' },
      ],
    });
    expect(rows).toEqual([
      { id: 'gpt-x', name: 'GPT X', input: 'text, image', output: 'text', context: 128000, free: true },
      { id: 'só-nome', name: 'só-nome', input: '', output: '', context: null, free: false },
    ]);
    expect(parseMediaModels({})).toEqual([]);
    expect(parseMediaModels(null)).toEqual([]);
  });

  it('rerank vira linhas com índice, nota e documento', () => {
    const r = summarizeMediaResult('rerank', {
      text: '0.91 [0] doc',
      results: [{ index: 2, score: 0.5, document: 'doc' }],
    });
    expect(r.rerank).toEqual([{ index: 2, score: 0.5, document: 'doc' }]);
    expect(parseRerankRows({ results: 'não-lista' })).toEqual([]);
  });

  it('embed/decide mantêm texto e resumem o resto nos detalhes', () => {
    const emb = summarizeMediaResult('embed', {
      text: '2 embeddings via mock (dim=4)',
      provider: 'mock',
      count: 2,
      dim: 4,
      vectors: [[1, 2]],
    });
    expect(emb.text).toBe('2 embeddings via mock (dim=4)');
    expect(emb.detail).toContain('"dim": 4');
    expect(emb.detail).not.toContain('vectors');
    expect(emb.file).toBe('');
  });
});
