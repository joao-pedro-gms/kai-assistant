import { renderToString } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import {
  buildProviderUpsert,
  defaultRoute,
  needsOnboarding,
  prepareSecretSubmit,
  PresetGrid,
} from './Onboarding';

describe('needsOnboarding', () => {
  it('é true quando todos os provedores são mock', () => {
    expect(needsOnboarding({ providers: [{ name: 'mock', kind: 'mock' }] })).toBe(true);
    expect(
      needsOnboarding({
        providers: [
          { name: 'mock', kind: 'mock' },
          { name: 'reserva', kind: 'mock' },
        ],
      }),
    ).toBe(true);
  });

  it('é false para lista vazia (resposta ilegível não conta como "só mock")', () => {
    expect(needsOnboarding({ providers: [] })).toBe(false);
  });

  it('é false quando há provedor real ou a resposta não é legível', () => {
    expect(needsOnboarding({ providers: [{ name: 'o', kind: 'openai' }] })).toBe(false);
    expect(
      needsOnboarding({
        providers: [
          { name: 'mock', kind: 'mock' },
          { name: 'o', kind: 'openai' },
        ],
      }),
    ).toBe(false);
    expect(needsOnboarding({ ok: true })).toBe(false);
    expect(needsOnboarding(null)).toBe(false);
    expect(needsOnboarding(undefined)).toBe(false);
  });
});

describe('defaultRoute', () => {
  const mockOnly = {
    providers: [{ name: 'mock', kind: 'mock' }],
    routing: { default: [{ provider: 'mock', model: 'mock' }], timeout: 30 },
  };

  it('cria a rota nova quando a atual só aponta para mock (vizinhos preservados)', () => {
    expect(defaultRoute(mockOnly, 'openai', 'gpt-4o-mini')).toEqual({
      timeout: 30,
      default: [{ provider: 'openai', model: 'gpt-4o-mini' }],
    });
  });

  it('cria a rota nova quando a atual está vazia ou ausente', () => {
    expect(
      defaultRoute({ providers: [{ name: 'mock', kind: 'mock' }], routing: {} }, 'openai', 'm'),
    ).toEqual({ default: [{ provider: 'openai', model: 'm' }] });
    expect(defaultRoute({ providers: [{ name: 'mock', kind: 'mock' }] }, 'openai', 'm')).toEqual({
      default: [{ provider: 'openai', model: 'm' }],
    });
  });

  it('é null quando a rota atual já é real', () => {
    const realRoute = {
      providers: [
        { name: 'mock', kind: 'mock' },
        { name: 'openai', kind: 'openai' },
      ],
      routing: { default: [{ provider: 'openai', model: 'gpt-4o' }] },
    };
    expect(defaultRoute(realRoute, 'anthropic', 'claude')).toBeNull();
  });

  it('é null sem modelo, para o mock ou sem a lista de provedores', () => {
    expect(defaultRoute(mockOnly, 'openai', '')).toBeNull();
    expect(defaultRoute(mockOnly, 'openai', '   ')).toBeNull();
    expect(defaultRoute(mockOnly, 'mock', 'mock')).toBeNull();
    expect(defaultRoute({ routing: {} }, 'openai', 'm')).toBeNull();
    expect(defaultRoute(null, 'openai', 'm')).toBeNull();
  });
});

describe('prepareSecretSubmit (fluxo de secret.set)', () => {
  it('tira o valor do estado no envio e monta só o payload de secret.set', () => {
    const result = prepareSecretSubmit('sk-segredo', 'openai');
    expect(result.nextKeyValue).toBe('');
    expect(result.payload).toEqual({ name: 'openai', value: 'sk-segredo' });
  });

  it('não envia nada sem valor ou sem nome de segredo', () => {
    expect(prepareSecretSubmit('', 'openai')).toEqual({ nextKeyValue: '', payload: null });
    expect(prepareSecretSubmit('sk-segredo', '')).toEqual({ nextKeyValue: '', payload: null });
  });
});

describe('buildProviderUpsert', () => {
  it('usa secret://<nome> e o modelo informado fora do mock', () => {
    expect(
      buildProviderUpsert({ id: 'openai', secret_name: 'openai' }, 'gpt-4o-mini'),
    ).toEqual({
      name: 'openai',
      kind: 'openai',
      api_key: 'secret://openai',
      model: 'gpt-4o-mini',
    });
  });

  it('omite api_key/model onde não cabem (mock e modelo vazio)', () => {
    expect(buildProviderUpsert({ id: 'mock', secret_name: '' }, 'mock')).toEqual({
      name: 'mock',
      kind: 'mock',
    });
    expect(buildProviderUpsert({ id: 'openai', secret_name: 'openai' }, '  ')).toEqual({
      name: 'openai',
      kind: 'openai',
      api_key: 'secret://openai',
    });
  });
});

describe('PresetGrid (passo 1)', () => {
  it('lista os presets com selo de chave guardada e texto para o mock', () => {
    const html = renderToString(
      <PresetGrid
        presets={[
          {
            id: 'openai',
            protocol: 'openai',
            base_url: 'https://api.openai.com/v1',
            secret_name: 'openai',
            secret_configured: true,
          },
          { id: 'mock', protocol: 'mock', base_url: '', secret_name: '', secret_configured: false },
        ]}
        chosenId="openai"
        onPick={() => undefined}
      />,
    );
    expect(html).toContain('openai');
    expect(html).toContain('https://api.openai.com/v1');
    expect(html).toContain('chave guardada');
    expect(html).toContain('mock');
    expect(html).toContain('sem rede (testes e demonstração)');
    expect(html).toContain('aria-pressed="true"');
  });
});
