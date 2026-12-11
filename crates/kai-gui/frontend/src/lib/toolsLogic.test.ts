import { describe, expect, it } from 'vitest';
import {
  buildRoutingValue,
  chainText,
  descriptionPt,
  effectivePolicy,
  evaluatePreflight,
  parseChain,
  parseExplainResult,
  parsePolicyRules,
  parseToolList,
  riskOf,
  routingNote,
  simulationFingerprint,
  simulationParams,
} from './toolsLogic';

const LOADED_ROUTING = {
  default: [
    { provider: 'openai', model: 'gpt-x' },
    { provider: 'openrouter', model: 'anthropic/claude-y' },
  ],
  local_only: [{ provider: 'local', model: 'llama' }],
  rules: [
    {
      task_type: 'code',
      needs_tools: null,
      chain: [{ provider: 'openai', model: 'gpt-code' }],
    },
  ],
  decision: null,
};

describe('ferramentas: cadeias provedor/modelo', () => {
  it('faz parse de uma entrada por linha, com modelo contendo "/"', () => {
    expect(parseChain('openai/gpt-x\nopenrouter/anthropic/claude-y')).toEqual({
      ok: true,
      targets: [
        { provider: 'openai', model: 'gpt-x' },
        { provider: 'openrouter', model: 'anthropic/claude-y' },
      ],
    });
  });

  it('ignora linhas vazias e espaços, mantendo a numeração física no erro', () => {
    expect(parseChain('\n  openai/gpt-x  \n\n')).toEqual({
      ok: true,
      targets: [{ provider: 'openai', model: 'gpt-x' }],
    });
    expect(parseChain('openai/gpt-x\n\nsó-um-nome')).toEqual({
      ok: false,
      error: 'Linha inválida (3) — use provedor/modelo.',
    });
  });

  it('recusa provedor ou modelo vazios', () => {
    expect(parseChain('/gpt-x').ok).toBe(false);
    expect(parseChain('openai/').ok).toBe(false);
    expect(parseChain('  /  ').ok).toBe(false);
  });

  it('serializa de volta sem perder o modelo com barra', () => {
    expect(chainText(LOADED_ROUTING.default)).toBe(
      'openai/gpt-x\nopenrouter/anthropic/claude-y',
    );
    expect(chainText(LOADED_ROUTING.local_only)).toBe('local/llama');
    expect(chainText(null)).toBe('');
    expect(chainText({})).toBe('');
  });
});

describe('ferramentas: salvar preservando rules/decision', () => {
  it('monta a seção inteira com rules e decision do config carregado', () => {
    const built = buildRoutingValue(
      LOADED_ROUTING,
      'openrouter/anthropic/claude-y\n\n openai/gpt-x ',
      '',
    );
    expect(built.ok).toBe(true);
    if (!built.ok) return;
    expect(built.value.default).toEqual([
      { provider: 'openrouter', model: 'anthropic/claude-y' },
      { provider: 'openai', model: 'gpt-x' },
    ]);
    expect(built.value.local_only).toEqual([]);
    expect(built.value.rules).toEqual(LOADED_ROUTING.rules);
    expect(built.value.decision).toBeNull();
  });

  it('decision quando nada foi carregado cai para null; rules para []', () => {
    const built = buildRoutingValue(null, 'a/b', '');
    expect(built.ok).toBe(true);
    if (!built.ok) return;
    expect(built.value.rules).toEqual([]);
    expect(built.value.decision).toBeNull();
  });

  it('prefixa o erro com o nome da cadeia', () => {
    expect(buildRoutingValue(LOADED_ROUTING, 'só-um-nome', '')).toEqual({
      ok: false,
      error: 'Cadeia padrão: Linha inválida (1) — use provedor/modelo.',
    });
    expect(buildRoutingValue(LOADED_ROUTING, 'a/b', 'x')).toEqual({
      ok: false,
      error: 'Cadeia somente local: Linha inválida (1) — use provedor/modelo.',
    });
  });

  it('nota de roteamento conta regras e o estado do roteador por decisão', () => {
    expect(routingNote(LOADED_ROUTING)).toContain('1 regra(s)');
    expect(routingNote(LOADED_ROUTING)).toContain('desligado');
    expect(routingNote({ rules: [], decision: { enabled: true } })).toContain('ligado');
    expect(routingNote(null)).toContain('0 regra(s)');
  });
});

describe('ferramentas: risco, origem e descrição', () => {
  it('classifica nativas nas classes da política', () => {
    expect(riskOf('fs.read')).toEqual({ label: 'leitura', level: 'low', group: 'leitura' });
    expect(riskOf('fs.glob').group).toBe('leitura');
    expect(riskOf('fs.write').group).toBe('escrita');
    expect(riskOf('fs.edit').group).toBe('escrita');
    expect(riskOf('memory.write').label).toBe('escrita na memória');
    expect(riskOf('shell.exec').level).toBe('high');
    expect(riskOf('shell.exec').label).toContain('shell');
    expect(riskOf('http.get').group).toBe('http');
    expect(riskOf('media.tts').group).toBe('midia');
    expect(riskOf('media.embed').group).toBe('midia');
  });

  it('MCP externo é alto e desconhecida cai para outras/alto', () => {
    expect(riskOf('mcp:git:status')).toEqual({
      label: 'MCP externo',
      level: 'high',
      group: 'mcp',
    });
    expect(riskOf('coisa.nova')).toEqual({
      label: 'desconhecida',
      level: 'high',
      group: 'outras',
    });
  });

  it('descrição em pt-BR para nativas; daemon manda nas demais', () => {
    expect(descriptionPt('fs.read')).toBe('Lê um arquivo de texto do workspace');
    expect(descriptionPt('mcp:git:status')).toBeNull();
    const list = parseToolList([
      { name: 'fs.read', description: 'Read a file' },
      { name: 'mcp:git:status', description: 'Status do git' },
      { name: '', description: 'sem nome' },
      'lixo',
      null,
    ]);
    expect(list).toEqual([
      { name: 'fs.read', description: 'Lê um arquivo de texto do workspace' },
      { name: 'mcp:git:status', description: 'Status do git' },
    ]);
    expect(parseToolList(null)).toEqual([]);
    expect(parseToolList({})).toEqual([]);
  });
});

describe('ferramentas: política efetiva por ferramenta', () => {
  const config = {
    policy: {
      rules: [
        { tool: 'shell.exec', effect: 'ask', reason: 'sempre pergunte' },
        { path_prefix: '/etc', effect: 'deny' },
        { tool: 'media.*', effect: 'allow' },
        { tool: 'http.get', effect: 'deny', reason: 'bloqueado' },
      ],
    },
  };

  it('usa a primeira regra que nomeia a ferramenta (exata ou curinga)', () => {
    const rules = parsePolicyRules(config);
    expect(effectivePolicy('shell.exec', rules)).toEqual({
      effect: 'ask',
      reason: 'sempre pergunte',
    });
    expect(effectivePolicy('media.tts', rules)?.effect).toBe('allow');
    expect(effectivePolicy('fs.read', rules)).toBeNull();
  });

  it('ignora regras só de alvo e config sem policy', () => {
    expect(parsePolicyRules({})).toEqual([]);
    expect(parsePolicyRules(null)).toEqual([]);
    expect(effectivePolicy('fs.read', [{ path_prefix: '/x', effect: 'deny' }])).toBeNull();
  });
});

describe('ferramentas: simulação (preflight) nunca deixa o prompt escapar', () => {
  it('sem classificador confirmado, manda direto com classifier null', () => {
    expect(evaluatePreflight({ preflight: true, classifier: null }, false)).toEqual({
      kind: 'send',
      classifier: null,
    });
  });

  it('com classificador (não local), exige confirmação mostrando o destino', () => {
    expect(
      evaluatePreflight(
        { preflight: true, classifier: { provider: 'mock', model: 'classifier' } },
        false,
      ),
    ).toEqual({ kind: 'confirm', classifier: { provider: 'mock', model: 'classifier' } });
  });

  it('em modo somente local, qualquer classificador é recusado', () => {
    const decision = evaluatePreflight(
      { preflight: true, classifier: { provider: 'mock', model: 'classifier' } },
      true,
    );
    expect(decision.kind).toBe('error');
  });

  it('daemon antigo/sem chave classifier ou destino vazio não recebe o prompt', () => {
    for (const raw of [
      { source: 'rules' },
      { preflight: true },
      { preflight: false, classifier: null },
      { preflight: true, classifier: { provider: '', model: 'x' } },
      { preflight: true, classifier: { provider: 'p' } },
      null,
      'x',
    ]) {
      expect(evaluatePreflight(raw, false).kind).toBe('error');
    }
  });

  it('parâmetros da simulação omitem task_type vazio e a impressão detecta edição', () => {
    expect(simulationParams('oi', '  ', false)).toEqual({ prompt: 'oi', local_only: false });
    expect(simulationParams('oi', ' code ', true)).toEqual({
      prompt: 'oi',
      local_only: true,
      task_type: 'code',
    });
    const before = simulationFingerprint(simulationParams('oi', '', false));
    const after = simulationFingerprint(simulationParams('mudou', '', false));
    expect(before).not.toBe(after);
  });
});

describe('ferramentas: resultado da explicação', () => {
  it('expõe rota, fonte, confiança, cadeia, modelo escolhido e motivo', () => {
    const result = parseExplainResult({
      route: 'rules',
      source: 'rules',
      confidence: 0.754,
      effort: 'high',
      chain: [
        { provider: 'local', model: 'llama' },
        { provider: 'openai', model: 'gpt-x' },
      ],
      reason: 'regra padrão',
      detail: {},
    });
    expect(result.route).toBe('rules');
    expect(result.source).toBe('rules');
    expect(result.confidenceLabel).toBe('75%');
    expect(result.chosen).toBe('local/llama');
    expect(result.chain).toEqual(['local/llama', 'openai/gpt-x']);
    expect(result.effort).toBe('high');
    expect(result.reason).toBe('regra padrão');
  });

  it('motivo cai para detail.reason ou o JSON curto do detalhe', () => {
    expect(parseExplainResult({ detail: { reason: 'por guardas' } }).reason).toBe(
      'por guardas',
    );
    expect(parseExplainResult({ detail: { why: 'x'.repeat(700) } }).reason.length).toBeLessThanOrEqual(
      600,
    );
    expect(parseExplainResult({}).reason).toBe('');
    expect(parseExplainResult(null).chosen).toBe('');
    expect(parseExplainResult({ chain: [] }).confidenceLabel).toBe('—');
  });
});
