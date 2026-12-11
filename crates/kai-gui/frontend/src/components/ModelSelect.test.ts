import { describe, expect, it } from 'vitest';
import {
  CUSTOM_MODEL_VALUE,
  filterModels,
  formatContextLength,
  hasUsableModels,
  isCacheFresh,
  modelCacheKey,
  modelOptionLabel,
  parseProviderModels,
  resolveSelectValue,
  type ProviderModelInfo,
} from './modelSelectLogic';

function model(overrides: Partial<ProviderModelInfo> = {}): ProviderModelInfo {
  return {
    id: 'gpt-x',
    name: 'GPT X',
    context_length: 128000,
    input_modalities: ['text'],
    output_modalities: ['text'],
    price_prompt: 0.001,
    price_completion: null,
    ...overrides,
  };
}

describe('ModelSelect: funções puras', () => {
  it('rótulo da opção traz id, contexto e nome (nome omitido se igual ao id)', () => {
    expect(modelOptionLabel(model())).toBe('gpt-x · 128k — GPT X');
    expect(modelOptionLabel(model({ name: 'gpt-x' }))).toBe('gpt-x · 128k');
    expect(modelOptionLabel(model({ context_length: null }))).toBe('gpt-x — GPT X');
    expect(modelOptionLabel(model({ context_length: 1_000_000, name: 'gpt-x' }))).toBe('gpt-x · 1M');
    expect(modelOptionLabel(model({ context_length: 1_500_000, name: 'gpt-x' }))).toBe('gpt-x · 1.5M');
  });

  it('contexto formata em k/M e some quando desconhecido', () => {
    expect(formatContextLength(32000)).toBe('32k');
    expect(formatContextLength(200000)).toBe('200k');
    expect(formatContextLength(2_000_000)).toBe('2M');
    expect(formatContextLength(null)).toBe('');
    expect(formatContextLength(0)).toBe('');
  });

  it('chave do cache separa provedor e modalidade (com trim)', () => {
    expect(modelCacheKey('openai')).toBe('openai|');
    expect(modelCacheKey(' openai ', ' text ')).toBe('openai|text');
    expect(modelCacheKey('openai', 'image')).not.toBe(modelCacheKey('openai'));
    expect(isCacheFresh(1000, 999)).toBe(true);
    expect(isCacheFresh(1000, 1000)).toBe(false);
  });

  it('seleção: id da lista, sentinela para valor manual e vazio sem valor', () => {
    const list = [model(), model({ id: 'outro', name: 'outro' })];
    expect(resolveSelectValue(list, 'gpt-x')).toBe('gpt-x');
    expect(resolveSelectValue(list, 'modelo-digitado')).toBe(CUSTOM_MODEL_VALUE);
    expect(resolveSelectValue(list, '')).toBe('');
    expect(resolveSelectValue([], 'qualquer')).toBe(CUSTOM_MODEL_VALUE);
  });

  it('busca local filtra por id e nome sem distinguir caixa', () => {
    const list = [model(), model({ id: 'llama3.2', name: 'Llama' })];
    expect(filterModels(list, 'GPT').map((m) => m.id)).toEqual(['gpt-x']);
    expect(filterModels(list, 'llama').map((m) => m.id)).toEqual(['llama3.2']);
    expect(filterModels(list, '  ')).toHaveLength(2);
    expect(filterModels(list, 'nada')).toEqual([]);
  });

  it('parse da resposta: descarta item sem id e normaliza campos', () => {
    const parsed = parseProviderModels({
      provider: 'openai',
      kind: 'openai',
      source: 'api',
      warning: '',
      models: [
        { id: 'gpt-x', name: 'GPT X', context_length: 128000, input_modalities: ['text', 3], price_prompt: 0.5 },
        { name: 'sem id' },
        'lixo',
      ],
    });
    expect(parsed).not.toBeNull();
    expect(parsed?.models).toEqual([
      {
        id: 'gpt-x',
        name: 'GPT X',
        context_length: 128000,
        input_modalities: ['text'],
        output_modalities: [],
        price_prompt: 0.5,
        price_completion: null,
      },
    ]);
    expect(hasUsableModels(parsed)).toBe(true);
  });

  it('parse: source none e lista vazia não são utilizáveis (fallback manual)', () => {
    const none = parseProviderModels({ provider: 'x', kind: 'x', source: 'none', warning: 'sem chave', models: [] });
    expect(none?.source).toBe('none');
    expect(none?.warning).toBe('sem chave');
    expect(hasUsableModels(none)).toBe(false);
    expect(hasUsableModels(parseProviderModels({ models: [] }))).toBe(false);
    expect(parseProviderModels(null)).toBeNull();
    expect(parseProviderModels({})).toBeNull();
    // Sem `source` declarada, lista presente vale como vinda da API.
    expect(parseProviderModels({ models: [{ id: 'm', name: 'm' }] })?.source).toBe('api');
  });
});
