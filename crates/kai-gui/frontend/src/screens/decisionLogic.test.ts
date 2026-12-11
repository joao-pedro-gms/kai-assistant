import { describe, expect, it } from 'vitest';
import {
  DEFAULT_EFFORTS,
  buildDecisionValue,
  buildRoutingValueWithDecision,
  effortLabel,
  parseDecision,
} from './decisionLogic';

const loadedRouting = {
  default: [{ provider: 'openai', model: 'gpt-4o-mini' }],
  local_only: [],
  rules: [{ task_type: 'coding', chain: [] }],
  decision: null,
};

describe('decisionLogic · parse', () => {
  it('lê config antiga sem efforts sem inventar rota', () => {
    const draft = parseDecision({
      enabled: true,
      provider: 'openrouter',
      model: 'typesafe/jev-1.13',
      min_confidence: 0.55,
      cache_secs: 120,
      routes: [
        {
          name: 'coding',
          description: 'código',
          needs_tools: true,
          effort: 'HIGH',
          chain: [{ provider: 'mock', model: 'mock' }],
        },
      ],
    });
    expect(draft.efforts).toEqual([...DEFAULT_EFFORTS]);
    expect(draft.defaultEffort).toBe('medium');
    expect(draft.routes[0].effort).toBe('high');
    expect(draft.routes[0].chain).toEqual([{ provider: 'mock', model: 'mock' }]);
    expect(draft.routes[0].guards).toEqual({ needs_tools: true });
  });

  it('ignora esforços desconhecidos e normaliza fallback', () => {
    const draft = parseDecision({
      efforts: ['low', 'turbo', 'high'],
      default_effort: 'low',
      fallback_route: 'chat',
      routes: [{ name: 'chat', chain: [] }],
    });
    expect(draft.efforts).toEqual(['low', 'high']);
    expect(draft.defaultEffort).toBe('low');
    expect(draft.fallbackRoute).toBe('chat');
  });

  it('mantém efforts: [] explícito como esforço desligado', () => {
    const draft = parseDecision({ enabled: true, model: 'm', efforts: [], routes: [] });
    expect(draft.efforts).toEqual([]);
    expect(draft.defaultEffort).toBe('');
  });
});

describe('decisionLogic · build', () => {
  const base = parseDecision({
    enabled: true,
    provider: 'openrouter',
    model: 'typesafe/jev-1.13',
    efforts: ['low', 'high'],
    default_effort: 'low',
    fallback_route: 'chat',
    routes: [
      {
        name: 'coding',
        description: 'código',
        effort: 'high',
        chain: [{ provider: 'mock', model: 'mock' }],
      },
      { name: 'chat', description: 'conversa', chain: [] },
    ],
  });

  it('serializa a rota, o esforço e o fallback no formato do daemon', () => {
    const built = buildDecisionValue(base);
    expect(built.ok).toBe(true);
    if (!built.ok) return;
    expect(built.value).toMatchObject({
      enabled: true,
      provider: 'openrouter',
      model: 'typesafe/jev-1.13',
      efforts: ['low', 'high'],
      default_effort: 'low',
      fallback_route: 'chat',
      min_confidence: 0,
      cache_secs: 300,
    });
    expect(built.value.routes[0]).toMatchObject({
      name: 'coding',
      effort: 'high',
      chain: [{ provider: 'mock', model: 'mock' }],
    });
  });

  it('recusa modelo ausente, rota sem nome, duplicata e default fora da lista', () => {
    expect(buildDecisionValue({ ...base, model: '' }).ok).toBe(false);
    // Provedor vazio = automático (o daemon escolhe quem implementa decisions).
    expect(buildDecisionValue({ ...base, provider: '' }).ok).toBe(true);
    expect(
      buildDecisionValue({ ...base, routes: [{ ...base.routes[0], name: '' }] }).ok,
    ).toBe(false);
    expect(
      buildDecisionValue({
        ...base,
        routes: [base.routes[0], { ...base.routes[0] }],
      }).ok,
    ).toBe(false);
    expect(buildDecisionValue({ ...base, defaultEffort: 'high' }).ok).toBe(true);
    expect(buildDecisionValue({ ...base, efforts: ['low'], defaultEffort: 'high' }).ok).toBe(false);
    expect(buildDecisionValue({ ...base, minConfidence: '1.5' }).ok).toBe(false);
    expect(buildDecisionValue({ ...base, cacheSecs: '-1' }).ok).toBe(false);
  });

  it('preserva as cadeias e regras ao trocar só o decision', () => {
    const built = buildDecisionValue(base);
    expect(built.ok).toBe(true);
    if (!built.ok) return;
    const value = buildRoutingValueWithDecision(
      loadedRouting,
      [{ provider: 'openai', model: 'gpt-4o-mini' }],
      [],
      built.value,
    );
    expect(value.ok).toBe(true);
    if (!value.ok) return;
    expect(value.value.rules).toEqual(loadedRouting.rules);
    expect(value.value.default).toEqual([{ provider: 'openai', model: 'gpt-4o-mini' }]);
    expect(value.value.decision).toBe(built.value);
  });

  it('traduz o esforço para o rótulo', () => {
    expect(effortLabel('high')).toBe('Alto');
    expect(effortLabel('xhigh')).toBe('Muito alto');
    expect(effortLabel('desconhecido')).toBe('desconhecido');
  });
});
