import { describe, expect, it } from 'vitest';
import {
  buildRoutingValueFromChains,
  parseChain,
  serializeChain,
  validateChain,
  type RouteEntry,
} from './routeChain';

const LOADED = {
  default: [{ provider: 'openai', model: 'gpt-x' }],
  local_only: [{ provider: 'ollama', model: 'llama3.2' }],
  rules: [{ task_type: 'code', needs_tools: null, chain: [] }],
  decision: { enabled: true },
};

describe('cadeias: parse (objetos, textos e texto por linha)', () => {
  it('modelo com "/" é preservado (corte só no primeiro /)', () => {
    expect(parseChain(['openrouter/meta/llama'])).toEqual({
      ok: true,
      targets: [{ provider: 'openrouter', model: 'meta/llama' }],
    });
    expect(parseChain('openrouter/meta/llama')).toEqual({
      ok: true,
      targets: [{ provider: 'openrouter', model: 'meta/llama' }],
    });
  });

  it('objetos do config.get mantêm a ordem e o modelo com barra', () => {
    expect(
      parseChain([
        { provider: 'openai', model: 'gpt-x' },
        { provider: 'openrouter', model: 'anthropic/claude-y' },
      ]),
    ).toEqual({
      ok: true,
      targets: [
        { provider: 'openai', model: 'gpt-x' },
        { provider: 'openrouter', model: 'anthropic/claude-y' },
      ],
    });
  });

  it('texto por linha (formato antigo) ignora linhas vazias', () => {
    expect(parseChain('\n openai/gpt-x \n\nollama/llama3.2\n')).toEqual({
      ok: true,
      targets: [
        { provider: 'openai', model: 'gpt-x' },
        { provider: 'ollama', model: 'llama3.2' },
      ],
    });
  });

  it('linha inválida é erro, sem descartar em silêncio', () => {
    expect(parseChain(['só-um-nome'])).toEqual({
      ok: false,
      error: 'Entrada inválida (1) — use provedor/modelo.',
    });
    expect(parseChain(['openai/gpt-x', 'openai/'])).toEqual({
      ok: false,
      error: 'Entrada inválida (2) — use provedor/modelo.',
    });
    expect(parseChain(['/gpt-x']).ok).toBe(false);
    expect(parseChain([{ provider: 'openai', model: '' }]).ok).toBe(false);
    expect(parseChain([{ provider: 'openai' }]).ok).toBe(false);
    expect(parseChain('openai/gpt-x\n\nsó-um-nome')).toEqual({
      ok: false,
      error: 'Linha inválida (3) — use provedor/modelo.',
    });
  });

  it('vazio, null e ausente viram cadeia vazia', () => {
    expect(parseChain([])).toEqual({ ok: true, targets: [] });
    expect(parseChain(null)).toEqual({ ok: true, targets: [] });
    expect(parseChain(undefined)).toEqual({ ok: true, targets: [] });
    expect(parseChain('')).toEqual({ ok: true, targets: [] });
    expect(parseChain(['', '  '])).toEqual({ ok: true, targets: [] });
  });
});

describe('cadeias: serialização', () => {
  const entries: RouteEntry[] = [
    { provider: 'openrouter', model: 'meta/llama' },
    { provider: ' ollama ', model: ' llama3.2 ' },
  ];

  it('vira ["provedor/modelo", …] aparado e na ordem', () => {
    expect(serializeChain(entries)).toEqual(['openrouter/meta/llama', 'ollama/llama3.2']);
    expect(serializeChain([])).toEqual([]);
  });

  it('linha totalmente vazia é omitida; round-trip preserva tudo', () => {
    expect(serializeChain([{ provider: '', model: '' }, ...entries])).toEqual([
      'openrouter/meta/llama',
      'ollama/llama3.2',
    ]);
    const parsed = parseChain(serializeChain(entries));
    expect(parsed.ok && parsed.targets).toEqual([
      { provider: 'openrouter', model: 'meta/llama' },
      { provider: 'ollama', model: 'llama3.2' },
    ]);
  });

  it('validação recusa rota pela metade com rótulo e posição', () => {
    expect(validateChain([], 'Cadeia padrão')).toBe('');
    expect(validateChain(entries, 'Cadeia padrão')).toBe('');
    expect(validateChain([{ provider: '', model: '' }], 'Cadeia padrão')).toBe('');
    expect(validateChain([{ provider: 'openai', model: '' }], 'Cadeia padrão')).toBe(
      'Cadeia padrão: rota 1 incompleta — escolha o provedor e o modelo.',
    );
    expect(
      validateChain(
        [
          { provider: 'openai', model: 'gpt-x' },
          { provider: '', model: 'llama' },
        ],
        'Cadeia somente local',
      ),
    ).toBe('Cadeia somente local: rota 2 incompleta — escolha o provedor e o modelo.');
  });
});

describe('cadeias: valor gravado preserva o resto da seção routing', () => {
  it('monta default/local_only com rules e decision intactos', () => {
    const built = buildRoutingValueFromChains(
      LOADED,
      [
        { provider: 'openrouter', model: 'meta/llama' },
        { provider: 'openai', model: 'gpt-x' },
      ],
      [],
    );
    expect(built.ok).toBe(true);
    if (!built.ok) return;
    expect(built.value.default).toEqual([
      { provider: 'openrouter', model: 'meta/llama' },
      { provider: 'openai', model: 'gpt-x' },
    ]);
    expect(built.value.local_only).toEqual([]);
    expect(built.value.rules).toEqual(LOADED.rules);
    expect(built.value.decision).toEqual(LOADED.decision);
  });

  it('sem config carregado, rules vira [] e decision null', () => {
    const built = buildRoutingValueFromChains(null, [], [{ provider: '', model: '' }]);
    expect(built.ok && built.value.rules).toEqual([]);
    expect(built.ok && built.value.decision).toBeNull();
  });

  it('rota incompleta barra o salvamento antes do daemon', () => {
    expect(
      buildRoutingValueFromChains(LOADED, [{ provider: 'openai', model: '' }], []),
    ).toEqual({
      ok: false,
      error: 'Cadeia padrão: rota 1 incompleta — escolha o provedor e o modelo.',
    });
  });
});
