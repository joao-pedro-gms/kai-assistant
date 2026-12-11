import { describe, expect, it } from 'vitest';
import {
  buildProviderParams,
  buildRoutingSetParams,
  canRemoveProvider,
  consumeSecretValue,
  describeTestResult,
  editableApiKeyRef,
  keyBadge,
  kindOptions,
  parsePresets,
  parseProviders,
  presetToForm,
  secretNamesForStatus,
  validateBaseUrl,
  validateProviderName,
  validateRouting,
  type ProviderForm,
  type ProviderInfo,
} from './providersLogic';

function form(overrides: Partial<ProviderForm> = {}): ProviderForm {
  return {
    name: 'openai',
    kind: 'openai',
    base_url: 'https://api.openai.com/v1',
    model: 'gpt-x',
    api_key: 'secret://openai',
    ...overrides,
  };
}

function provider(overrides: Partial<ProviderInfo> = {}): ProviderInfo {
  return {
    name: 'openai',
    kind: 'openai',
    base_url: 'https://api.openai.com/v1',
    model: 'gpt-x',
    api_key_ref: 'secret://openai',
    ...overrides,
  };
}

describe('provedores: validação de nome e URL', () => {
  it('aceita nomes [a-z0-9_-] e recusa o resto', () => {
    expect(validateProviderName('openai')).toBe('');
    expect(validateProviderName('meu-provedor_1')).toBe('');
    expect(validateProviderName('')).toContain('nome');
    expect(validateProviderName('OpenAI')).toContain('[a-z0-9_-]');
    expect(validateProviderName('com espaço')).not.toBe('');
    expect(validateProviderName('a/b')).not.toBe('');
    expect(validateProviderName('ç')).not.toBe('');
    expect(validateProviderName('a'.repeat(65))).toContain('64');
  });

  it('exige http(s) na URL base, exceto para mock', () => {
    expect(validateBaseUrl('', 'openai')).toBe('');
    expect(validateBaseUrl('https://api.example.com/v1', 'openai')).toBe('');
    expect(validateBaseUrl('http://127.0.0.1:11434', 'ollama')).toBe('');
    expect(validateBaseUrl('ftp://x', 'openai')).toContain('http');
    expect(validateBaseUrl('api.example.com', 'openai')).toContain('http');
    expect(validateBaseUrl('qualquer-coisa', 'mock')).toBe('');
  });
});

describe('provedores: montagem do provider_upsert', () => {
  it('omite campos vazios e a referência literal', () => {
    const minimal = buildProviderParams(
      form({ base_url: '  ', model: '', api_key: '' }),
    );
    expect(minimal).toEqual({
      ok: true,
      params: { provider: { name: 'openai', kind: 'openai' } },
    });
    const literal = buildProviderParams(form({ api_key: 'literal' }));
    expect(literal.ok && literal.params.provider).toEqual({
      name: 'openai',
      kind: 'openai',
      base_url: 'https://api.openai.com/v1',
      model: 'gpt-x',
    });
  });

  it('inclui api_key apenas como referência secret:// ou env://', () => {
    const full = buildProviderParams(form());
    expect(full).toEqual({
      ok: true,
      params: {
        provider: {
          name: 'openai',
          kind: 'openai',
          base_url: 'https://api.openai.com/v1',
          model: 'gpt-x',
          api_key: 'secret://openai',
        },
      },
    });
    expect(buildProviderParams(form({ api_key: 'env://OPENAI_API_KEY' })).ok).toBe(true);
  });

  it('recusa chave em texto puro sem ecoar o valor', () => {
    const secret = 'sk-super-secreta';
    const result = buildProviderParams(form({ api_key: secret }));
    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.field).toBe('api_key');
      expect(result.message).toContain('secret://');
      expect(result.message).not.toContain(secret);
    }
  });

  it('recusa nome inválido e URL inválida antes de montar', () => {
    expect(buildProviderParams(form({ name: 'Nome Ruim' }))).toMatchObject({
      ok: false,
      field: 'name',
    });
    expect(buildProviderParams(form({ base_url: 'sem-esquema' }))).toMatchObject({
      ok: false,
      field: 'base_url',
    });
  });
});

describe('provedores: presets e formulário', () => {
  const presets = parsePresets([
    {
      id: 'openai',
      protocol: 'openai',
      base_url: 'https://api.openai.com/v1',
      key_envs: ['OPENAI_API_KEY'],
      auth: 'bearer',
      secret_name: 'openai',
      secret_configured: true,
    },
    {
      id: 'mock',
      protocol: 'mock',
      base_url: '',
      key_envs: [],
      auth: 'none',
      secret_name: '',
      secret_configured: false,
    },
  ]);

  it('lê presets com secret_configured', () => {
    expect(presets[0]).toMatchObject({ id: 'openai', secret_configured: true });
    expect(presets[1].secret_name).toBe('');
  });

  it('preset preenche o formulário e evita nome ocupado', () => {
    const formFromPreset = presetToForm(presets[0], ['openai']);
    expect(formFromPreset).toEqual({
      name: 'openai-2',
      kind: 'openai',
      base_url: 'https://api.openai.com/v1',
      model: '',
      api_key: 'secret://openai',
    });
  });

  it('o select de tipo reúne presets e o kind atual', () => {
    expect(kindOptions(presets, 'custom-kind')).toEqual(['openai', 'mock', 'custom-kind']);
    expect(kindOptions(presets, 'openai')).toEqual(['openai', 'mock']);
    expect(kindOptions([], '')).toEqual(['mock', 'openrouter']);
  });

  it('a referência literal não volta para o campo ao editar', () => {
    expect(editableApiKeyRef(provider({ api_key_ref: 'literal' }))).toBe('');
    expect(editableApiKeyRef(provider())).toBe('secret://openai');
    expect(editableApiKeyRef(provider({ api_key_ref: 'env://X_API_KEY' }))).toBe('env://X_API_KEY');
  });
});

describe('provedores: leitura e estado da chave', () => {
  it('parseProviders tolera nulls do config.get', () => {
    const list = parseProviders({
      providers: [
        { name: 'local', kind: 'ollama', base_url: null, model: null, api_key_ref: '' },
      ],
    });
    expect(list).toEqual([
      { name: 'local', kind: 'ollama', base_url: '', model: '', api_key_ref: '' },
    ]);
  });

  it('badge distingue guardada, ausente, env, literal e sem chave', () => {
    expect(keyBadge(provider(), { openai: true }).label).toBe('chave guardada');
    expect(keyBadge(provider(), { openai: true }).tone).toBe('ok');
    expect(keyBadge(provider(), { openai: false }).label).toBe('chave ausente');
    expect(keyBadge(provider(), null).label).toContain('consultando');
    expect(keyBadge(provider({ api_key_ref: 'env://OPENAI_API_KEY' }), {}).label).toContain('env://');
    expect(keyBadge(provider({ api_key_ref: 'literal' }), {}).label).toContain('literal');
    expect(keyBadge(provider({ api_key_ref: '' }), {}).label).toBe('sem chave');
  });

  it('consulta só segredos secret:// válidos, sem repetir', () => {
    const list = [
      provider(),
      provider({ name: 'copia' }),
      provider({ name: 'local', api_key_ref: 'env://X' }),
      provider({ name: 'ruim', api_key_ref: 'secret://Inválido' }),
    ];
    expect(secretNamesForStatus(list)).toEqual(['openai']);
  });

  it('o segredo nunca permanece no estado após o submit', () => {
    const secret = 'sk-nao-pode-ficar-no-estado';
    const values = { openai: secret, outro: 'fica' };
    const consumed = consumeSecretValue(values, 'openai');
    expect(consumed.value).toBe(secret);
    expect(consumed.values).toEqual({ outro: 'fica' });
    expect(JSON.stringify(consumed.values)).not.toContain(secret);
    // O mapa original também não é alterado pela função pura.
    expect(JSON.stringify(values)).toContain(secret);
  });
});

describe('provedores: remoção, teste e rota padrão', () => {
  it('o mock não pode ser removido', () => {
    expect(canRemoveProvider(provider({ name: 'mock', kind: 'mock' }))).toBe(false);
    expect(canRemoveProvider(provider({ name: 'openai' }))).toBe(true);
  });

  it('descreve o resultado do provider.test com latência e detalhe', () => {
    expect(describeTestResult({ ok: true, latency_ms: 42, detail: '3 modelo(s)' })).toMatchObject({
      ok: true,
      text: 'Funcionou em 42 ms · 3 modelo(s)',
    });
    expect(
      describeTestResult({ ok: false, latency_ms: 7, detail: 'conexão recusada' }).text,
    ).toBe('Falhou após 7 ms · conexão recusada');
    expect(describeTestResult({})).toMatchObject({ ok: false, latency_ms: 0 });
  });

  it('valida a rota e preserva o restante da seção routing', () => {
    expect(validateRouting('', 'gpt-x', ['openai'])).toContain('provedor');
    expect(validateRouting('desconhecido', 'gpt-x', ['openai'])).toContain('desconhecido');
    expect(validateRouting('openai', '', ['openai'])).toContain('modelo');
    expect(validateRouting('openai', 'gpt-x', ['openai'])).toBe('');

    const routing = {
      local_only: [{ provider: 'local', model: 'llama' }],
      rules: [],
      decision: null,
    };
    expect(buildRoutingSetParams(routing, 'openai', 'gpt-x')).toEqual({
      section: 'routing',
      value: {
        local_only: [{ provider: 'local', model: 'llama' }],
        rules: [],
        decision: null,
        default: [{ provider: 'openai', model: 'gpt-x' }],
      },
    });
  });
});
