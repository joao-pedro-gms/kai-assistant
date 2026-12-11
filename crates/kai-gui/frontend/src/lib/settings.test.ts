import { describe, expect, it, vi } from 'vitest';
import {
  buildDaemonSectionValue,
  buildLimitsSectionValue,
  buildRule,
  EMPTY_RULE_DRAFT,
  formatPreviewResult,
  formatSavedNotice,
  LIMITS_PRESETS,
  limitsFieldsFromPreset,
  matchersText,
  matchingPreset,
  mergeSection,
  moveRule,
  parseNonNegativeInt,
  parsePreviewArgs,
  parseSectionJson,
  policyPreviewParams,
  policySetParams,
  previewPolicy,
  removeRuleAt,
  rulesDirty,
  sectionSetParams,
  serializeRule,
  serializeRules,
  verdictInfo,
  workspaceSectionValue,
  type PolicyRule,
} from './settings';

describe('settings · regras da política', () => {
  it('valida e serializa o formulário aparando e omitindo vazios', () => {
    const built = buildRule({
      ...EMPTY_RULE_DRAFT,
      tool: ' shell.exec ',
      contains: ' sudo ',
      effect: 'ASK',
      reason: ' pede confirmação ',
    });
    expect(built).toEqual({
      ok: true,
      rule: { tool: 'shell.exec', contains: 'sudo', effect: 'ask', reason: 'pede confirmação' },
    });
    expect(serializeRule({ tool: ' fs.read ', effect: 'Allow' })).toEqual({
      tool: 'fs.read',
      effect: 'allow',
    });
  });

  it('recusa regra sem nenhum critério e efeito inválido', () => {
    const noMatcher = buildRule({ ...EMPTY_RULE_DRAFT, effect: 'allow' });
    expect(noMatcher.ok).toBe(false);
    if (!noMatcher.ok) expect(noMatcher.error).toContain('critério');

    const badEffect = buildRule({ ...EMPTY_RULE_DRAFT, tool: 'fs.list', effect: 'talvez' });
    expect(badEffect.ok).toBe(false);
    if (!badEffect.ok) expect(badEffect.error).toContain('Efeito inválido');
  });

  it('serializa a lista, compara o rascunho e monta o texto dos critérios', () => {
    const rules: PolicyRule[] = [
      { tool: 'shell.exec', contains: 'sudo', effect: 'ask', reason: 'confirmar' },
      { path_prefix: '/tmp', effect: 'allow' },
    ];
    expect(serializeRules(rules)).toEqual([
      { tool: 'shell.exec', contains: 'sudo', effect: 'ask', reason: 'confirmar' },
      { path_prefix: '/tmp', effect: 'allow' },
    ]);
    expect(policySetParams(rules)).toEqual({ rules: serializeRules(rules) });
    expect(rulesDirty(rules, rules)).toBe(false);
    expect(rulesDirty([...rules, { domain: 'example.com', effect: 'deny' }], rules)).toBe(true);
    expect(matchersText(rules[0])).toBe('shell.exec · contém “sudo”');
    expect(matchersText(rules[1])).toBe('caminho em “/tmp”');
    expect(matchersText({ effect: 'ask' })).toBe('qualquer ação');
  });

  it('move e remove respeitando os limites, sem mutar a lista', () => {
    const rules: PolicyRule[] = [
      { tool: 'a', effect: 'ask' },
      { tool: 'b', effect: 'deny' },
      { tool: 'c', effect: 'allow' },
    ];
    expect(moveRule(rules, 2, -1).map((r) => r.tool)).toEqual(['a', 'c', 'b']);
    expect(moveRule(rules, 0, 1).map((r) => r.tool)).toEqual(['b', 'a', 'c']);
    expect(moveRule(rules, 0, -1).map((r) => r.tool)).toEqual(['a', 'b', 'c']);
    expect(removeRuleAt(rules, 1).map((r) => r.tool)).toEqual(['a', 'c']);
    expect(rules.map((r) => r.tool)).toEqual(['a', 'b', 'c']);
  });
});

describe('settings · seções (merge e workspace)', () => {
  it('mescla preservando campos não editados', () => {
    expect(mergeSection({ a: 1, b: 2 }, { b: 3 })).toEqual({ a: 1, b: 3 });
    expect(mergeSection(undefined, { b: 3 })).toEqual({ b: 3 });
  });

  it('daemon: timeout + notificações, nunca o socket', () => {
    const value = buildDaemonSectionValue(
      { socket: '/tmp/kai.sock', notify: false, extra: 'fica' },
      '240',
      true,
    );
    expect(value).toEqual({ notify: true, extra: 'fica', approval_timeout_secs: 240 });
    expect(value).not.toHaveProperty('socket');
  });

  it('limits: os seis campos, preservando max_repeats', () => {
    const value = buildLimitsSectionValue(
      { max_repeats: 5, max_steps: 16 },
      {
        max_steps: '20',
        max_tokens_per_call: '8192',
        budget_tokens: '100_000',
        compact_at_tokens: '24.000',
        max_subagents: '3',
        subagent_max_steps: '18',
      },
    );
    expect(value).toEqual({
      max_repeats: 5,
      max_steps: 20,
      max_tokens_per_call: 8192,
      budget_tokens: 100000,
      compact_at_tokens: 24000,
      max_subagents: 3,
      subagent_max_steps: 18,
    });
  });

  it('limits: formulário antigo sem os campos novos não os inventa', () => {
    const legacy = {
      max_steps: '20',
      max_tokens_per_call: '8192',
      budget_tokens: '100000',
      compact_at_tokens: '24000',
    } as never;
    const value = buildLimitsSectionValue({ keep_after_compaction: 4 }, legacy);
    expect(value).not.toHaveProperty('max_subagents');
    expect(value).not.toHaveProperty('subagent_max_steps');
    expect(value.keep_after_compaction).toBe(4);
  });

  it('workspace usa a forma do handler antigo: texto ou null', () => {
    expect(workspaceSectionValue('/home/joao/projeto')).toBe('/home/joao/projeto');
    expect(workspaceSectionValue('  /tmp/x  ')).toBe('/tmp/x');
    expect(workspaceSectionValue('   ')).toBeNull();
    expect(workspaceSectionValue('')).toBeNull();
    expect(sectionSetParams('workspace', workspaceSectionValue('/tmp/x'))).toEqual({
      section: 'workspace',
      value: '/tmp/x',
    });
    expect(sectionSetParams('workspace', workspaceSectionValue(''))).toEqual({
      section: 'workspace',
      value: null,
    });
  });

  it('parseia inteiros com separadores e recusa texto', () => {
    expect(parseNonNegativeInt('Limite', ' 180 ')).toBe(180);
    expect(parseNonNegativeInt('Limite', '24_000')).toBe(24000);
    expect(parseNonNegativeInt('Limite', '1.000')).toBe(1000);
    expect(() => parseNonNegativeInt('Limite', 'abc')).toThrow('Limite');
    expect(() => parseNonNegativeInt('Limite', '-1')).toThrow('Limite');
    expect(() => parseNonNegativeInt('Limite', '')).toThrow('Limite');
  });
});

describe('settings · editor avançado e prévia', () => {
  it('exige JSON-objeto no editor de seção e nos argumentos', () => {
    expect(parseSectionJson('limits', '{"max_steps": 20}')).toEqual({ max_steps: 20 });
    expect(() => parseSectionJson('limits', '[1,2]')).toThrow('objeto');
    expect(() => parseSectionJson('limits', '{quebrado')).toThrow('JSON inválido');
    expect(parsePreviewArgs('')).toEqual({});
    expect(parsePreviewArgs('{"cmd":"ls"}')).toEqual({ cmd: 'ls' });
    expect(() => parsePreviewArgs('"texto"')).toThrow('objeto');
  });

  it('preview envia tool, args e o rascunho de regras', async () => {
    const rules: PolicyRule[] = [{ tool: 'shell.exec', contains: 'sudo', effect: 'deny' }];
    expect(policyPreviewParams(' shell.exec ', { command: 'ls' }, rules)).toEqual({
      tool: 'shell.exec',
      args: { command: 'ls' },
      rules: [{ tool: 'shell.exec', contains: 'sudo', effect: 'deny' }],
    });

    const rpc = vi.fn(async () => ({
      verdict: 'ask',
      reason: 'Comando fora do workspace',
      summary: 'shell.exec',
    }));
    const result = await previewPolicy(rpc, 'shell.exec', { command: 'ls' }, rules);
    expect(rpc).toHaveBeenCalledWith('config.policy_preview', {
      tool: 'shell.exec',
      args: { command: 'ls' },
      rules: [{ tool: 'shell.exec', contains: 'sudo', effect: 'deny' }],
    });
    expect(result.verdict).toBe('ask');
    expect(verdictInfo('allow')).toMatchObject({ label: 'Permitir', badge: 'Allow' });
    expect(verdictInfo('deny')).toMatchObject({ label: 'Negar', badge: 'Deny' });
    expect(verdictInfo('ask')).toMatchObject({ label: 'Perguntar', badge: 'Ask' });
    expect(formatPreviewResult(result)).toBe(
      'Efeito: Perguntar — Comando fora do workspace (shell.exec)',
    );
  });
});

describe('settings · presets de limites', () => {
  it('expõe Econômico, Equilibrado e Poderoso com os valores combinados', () => {
    expect(LIMITS_PRESETS.map((p) => [p.id, p.label])).toEqual([
      ['economico', 'Econômico'],
      ['equilibrado', 'Equilibrado'],
      ['poderoso', 'Poderoso'],
    ]);
    expect(LIMITS_PRESETS[0].values).toEqual({
      max_steps: 16,
      max_tokens_per_call: 4096,
      budget_tokens: 200000,
      compact_at_tokens: 24000,
      max_subagents: 2,
      subagent_max_steps: 12,
    });
    expect(LIMITS_PRESETS[1].values).toEqual({
      max_steps: 32,
      max_tokens_per_call: 8192,
      budget_tokens: 1000000,
      compact_at_tokens: 48000,
      max_subagents: 4,
      subagent_max_steps: 20,
    });
    expect(LIMITS_PRESETS[2].values).toEqual({
      max_steps: 64,
      max_tokens_per_call: 8192,
      budget_tokens: 4000000,
      compact_at_tokens: 64000,
      max_subagents: 6,
      subagent_max_steps: 32,
    });
  });

  it('converte o preset em texto de formulário por id ou objeto', () => {
    expect(limitsFieldsFromPreset('poderoso')).toEqual({
      max_steps: '64',
      max_tokens_per_call: '8192',
      budget_tokens: '4000000',
      compact_at_tokens: '64000',
      max_subagents: '6',
      subagent_max_steps: '32',
    });
    expect(limitsFieldsFromPreset(LIMITS_PRESETS[0])).toEqual(limitsFieldsFromPreset('economico'));
  });

  it('reconhece o preset pelos valores atuais; diferente vira Personalizado (null)', () => {
    expect(matchingPreset(limitsFieldsFromPreset('equilibrado'))).toBe('equilibrado');
    expect(
      matchingPreset({ ...limitsFieldsFromPreset('economico'), budget_tokens: '200.000' }),
    ).toBe('economico');
    expect(
      matchingPreset({ ...limitsFieldsFromPreset('economico'), max_steps: '17' }),
    ).toBeNull();
    expect(matchingPreset({ max_steps: '16' })).toBeNull();
    expect(matchingPreset({})).toBeNull();
  });
});

describe('settings · aviso de gravação', () => {
  it('mostra sucesso limpo e restart_required quando o daemon pede', () => {
    expect(formatSavedNotice('limits', { ok: true, warnings: [], restart_required: [] })).toEqual({
      level: 'success',
      message: 'Salvo e recarregado pelo daemon. Seção “limits”.',
    });
    const withRestart = formatSavedNotice('daemon', {
      warnings: ['algo'],
      restart_required: ['daemon.socket'],
    });
    expect(withRestart.level).toBe('warning');
    expect(withRestart.message).toContain('daemon.socket');
    expect(withRestart.message).toContain('Reinicie o daemon');
    expect(formatSavedNotice('', null).message).toBe('Salvo e recarregado pelo daemon.');
  });
});
