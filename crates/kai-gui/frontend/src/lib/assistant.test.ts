import { describe, expect, it } from 'vitest';
import {
  ASSISTANT_STARTER_CHIPS,
  ASSISTANT_WELCOME,
  LITERAL_API_KEY_MARKER,
  configChecklist,
  looksLikeSecret,
  parseAssistantReply,
  proposalIsNoop,
  proposalRequest,
  proposalRequests,
  proposalSummary,
  questionAnswer,
  sanitizeProposalForDisplay,
  secretNameFromRef,
  summarizeCurrentConfig,
  type AssistantProposal,
} from './assistant';
import { mockRpc } from './mock';

describe('assistant · looksLikeSecret bloqueia o chat', () => {
  it('reconhece os padrões de chave/token conhecidos', () => {
    expect(looksLikeSecret('minha chave é sk-1234567890abcdef1234')).toBe(true);
    expect(looksLikeSecret('AIzaSyD1234567890abcdefghijklmnop')).toBe(true);
    expect(looksLikeSecret('ghp_1234567890abcdefghRFCDEFGH')).toBe(true);
    expect(looksLikeSecret('token xoxb-1234567890-abcdef')).toBe(true);
    expect(looksLikeSecret('-----BEGIN OPENSSH PRIVATE KEY-----')).toBe(true);
    expect(looksLikeSecret('-----BEGIN PRIVATE KEY-----\nabc')).toBe(true);
    expect(looksLikeSecret('hash abcdef0123456789abcdef0123456789 fim')).toBe(true);
  });

  it('não bloqueia conversa normal nem hex curto', () => {
    expect(looksLikeSecret('ajuste os limites para 64 passos')).toBe(false);
    expect(looksLikeSecret('crie um projeto em /tmp/notas')).toBe(false);
    expect(looksLikeSecret('código abcdef0123456789 curto')).toBe(false);
    expect(looksLikeSecret('sk-curta')).toBe(false);
    expect(looksLikeSecret('')).toBe(false);
  });
});

describe('assistant · secretNameFromRef', () => {
  it('extrai o nome de secret:// e ignora o resto', () => {
    expect(secretNameFromRef('secret://openai')).toBe('openai');
    expect(secretNameFromRef('secret://minha-chave_1')).toBe('minha-chave_1');
    expect(secretNameFromRef('env://OPENAI_API_KEY')).toBeNull();
    expect(secretNameFromRef('literal')).toBeNull();
    expect(secretNameFromRef('')).toBeNull();
    expect(secretNameFromRef('secret://')).toBeNull();
    expect(secretNameFromRef(null)).toBeNull();
    expect(secretNameFromRef(undefined)).toBeNull();
  });
});

describe('assistant · proposalRequest aplica pelo RPC certo', () => {
  it('section vira config.section_set', () => {
    const proposal: AssistantProposal = {
      id: 'p1',
      kind: 'section',
      section: 'limits',
      value: { max_steps: 64 },
      summary: 'limites',
    };
    expect(proposalRequest(proposal)).toEqual({
      method: 'config.section_set',
      params: { section: 'limits', value: { max_steps: 64 } },
    });
  });

  it('provider vira config.provider_upsert aparando vazios e sem chave literal', () => {
    const proposal: AssistantProposal = {
      id: 'p2',
      kind: 'provider',
      provider: {
        name: ' openai ',
        kind: 'openai',
        model: 'gpt-4o-mini',
        base_url: ' https://api.openai.com/v1 ',
        api_key: 'secret://openai',
        models: ['gpt-4o-mini', ''],
      },
      summary: 'provedor',
    };
    expect(proposalRequest(proposal)).toEqual({
      method: 'config.provider_upsert',
      params: {
        provider: {
          name: 'openai',
          kind: 'openai',
          model: 'gpt-4o-mini',
          base_url: 'https://api.openai.com/v1',
          api_key: 'secret://openai',
          models: ['gpt-4o-mini'],
        },
      },
    });

    const literal: AssistantProposal = {
      id: 'p3',
      kind: 'provider',
      provider: { name: 'x', kind: 'openai', api_key: 'sk-1234567890abcdef1234' },
      summary: 'provedor',
    };
    const request = proposalRequest(literal);
    expect(request).toEqual({
      method: 'config.provider_upsert',
      params: { provider: { name: 'x', kind: 'openai' } },
    });
  });

  it('policy vira config.policy_set com as regras', () => {
    const rules = [{ tool: 'shell.exec', effect: 'ask', reason: 'confirmar' }];
    const proposal: AssistantProposal = { id: 'p4', kind: 'policy', rules, summary: 'política' };
    expect(proposalRequest(proposal)).toEqual({
      method: 'config.policy_set',
      params: { rules },
    });
  });

  it('project sem activate é um pedido só; com activate encadeia project.use', () => {
    const plain: AssistantProposal = {
      id: 'p5',
      kind: 'project',
      project: { name: 'notas', path: '/tmp/notas', activate: false },
      summary: 'projeto',
    };
    expect(proposalRequest(plain)).toEqual({
      method: 'project.add',
      params: { name: 'notas', path: '/tmp/notas' },
    });
    expect(proposalRequests(plain)).toHaveLength(1);

    const active: AssistantProposal = {
      id: 'p6',
      kind: 'project',
      project: { name: 'meu-projeto', path: '/tmp/meu-projeto', activate: true },
      summary: 'projeto ativo',
    };
    expect(proposalRequest(active)).toEqual([
      { method: 'project.add', params: { name: 'meu-projeto', path: '/tmp/meu-projeto' } },
      { method: 'project.use', params: { name: 'meu-projeto' } },
    ]);
    expect(proposalRequests(active).map((r) => r.method)).toEqual(['project.add', 'project.use']);
  });
});

describe('assistant · questionAnswer e proposalSummary', () => {
  it('choice devolve a opção; texto devolve o digitado aparado', () => {
    expect(
      questionAnswer(
        { id: 'q1', prompt: 'Qual?', kind: 'choice', options: ['provedor', 'limites'], placeholder: '' },
        ' limites ',
      ),
    ).toBe('limites');
    expect(
      questionAnswer(
        { id: 'q2', prompt: 'Qual pasta?', kind: 'text', options: [], placeholder: '/tmp/x' },
        '  /tmp/notas ',
      ),
    ).toBe('/tmp/notas');
    expect(
      questionAnswer(
        { id: 'q2', prompt: 'Qual pasta?', kind: 'text', options: [], placeholder: '' },
        '   ',
      ),
    ).toBe('');
  });

  it('resume cada kind em chave → valor legível', () => {
    expect(
      proposalSummary({
        id: 'p1',
        kind: 'section',
        section: 'limits',
        value: { max_steps: 64, budget_tokens: 4000000 },
        summary: '',
      }),
    ).toEqual([
      { key: 'passos', value: '64' },
      { key: 'orçamento', value: '4.000.000' },
    ]);
    expect(
      proposalSummary({
        id: 'p2',
        kind: 'section',
        section: 'workspace',
        value: '/tmp/notas',
        summary: '',
      }),
    ).toEqual([{ key: 'workspace', value: '/tmp/notas' }]);
    expect(
      proposalSummary({
        id: 'p3',
        kind: 'provider',
        provider: { name: 'mock', kind: 'mock', model: 'mock' },
        summary: '',
      }),
    ).toEqual([
      { key: 'nome', value: 'mock' },
      { key: 'tipo', value: 'mock' },
      { key: 'modelo', value: 'mock' },
    ]);
    expect(
      proposalSummary({
        id: 'p4',
        kind: 'project',
        project: { name: 'meu-projeto', path: '/tmp/meu-projeto', activate: true },
        summary: '',
      }),
    ).toEqual([
      { key: 'nome', value: 'meu-projeto' },
      { key: 'pasta', value: '/tmp/meu-projeto' },
      { key: 'ativar', value: 'sim' },
    ]);
    const policy = proposalSummary({
      id: 'p5',
      kind: 'policy',
      rules: [{ tool: 'shell.exec', effect: 'ask', reason: 'confirmar sempre' }],
      summary: '',
    });
    expect(policy).toHaveLength(1);
    expect(policy[0].key).toBe('regra 1');
    expect(policy[0].value).toContain('shell.exec');
    expect(policy[0].value).toContain('ask');
  });
});

describe('assistant · api_key literal não vaza na exibição', () => {
  const literalKey = 'sk-1234567890abcdef1234';

  const providerWith = (apiKey: string): AssistantProposal => ({
    id: 'p1',
    kind: 'provider',
    provider: { name: 'x', kind: 'openai', model: 'gpt-4o-mini', api_key: apiKey },
    summary: '',
  });

  it('marcador é o texto combinado para chave literal omitida', () => {
    expect(LITERAL_API_KEY_MARKER).toBe('chave literal na proposta — omitida');
  });

  it('resumo mascara a chave literal e não contém o valor', () => {
    const rows = proposalSummary(providerWith(literalKey));
    expect(rows).toContainEqual({ key: 'chave', value: LITERAL_API_KEY_MARKER });
    expect(JSON.stringify(rows)).not.toContain(literalKey);
  });

  it('resumo preserva secret:// e env:// visíveis como hoje', () => {
    expect(proposalSummary(providerWith('secret://openai'))).toContainEqual({
      key: 'chave',
      value: 'secret://openai',
    });
    expect(proposalSummary(providerWith('env://OPENAI_API_KEY'))).toContainEqual({
      key: 'chave',
      value: 'env://OPENAI_API_KEY',
    });
  });

  it('JSON sanitizado troca o literal pelo marcador, sem conter a chave, e não muta a proposta', () => {
    const proposal = providerWith(literalKey);
    const json = JSON.stringify(sanitizeProposalForDisplay(proposal), null, 2);
    expect(json).not.toContain(literalKey);
    expect(json).toContain(LITERAL_API_KEY_MARKER);
    expect(json).toContain('"name": "x"');
    if (proposal.kind === 'provider') {
      expect(proposal.provider.api_key).toBe(literalKey);
    }
  });

  it('JSON sanitizado preserva secret:// e env://', () => {
    expect(sanitizeProposalForDisplay(providerWith('secret://openai'))).toMatchObject({
      provider: { api_key: 'secret://openai' },
    });
    expect(sanitizeProposalForDisplay(providerWith('env://OPENAI_API_KEY'))).toMatchObject({
      provider: { api_key: 'env://OPENAI_API_KEY' },
    });
  });

  it('mascara também api_key_ref e api_key aninhada em campo extra/objeto', () => {
    const byRef: AssistantProposal = {
      id: 'p2',
      kind: 'provider',
      provider: { name: 'x', kind: 'openai', api_key_ref: literalKey },
      summary: '',
    };
    expect(JSON.stringify(proposalSummary(byRef))).not.toContain(literalKey);
    expect(JSON.stringify(sanitizeProposalForDisplay(byRef))).not.toContain(literalKey);
    expect(JSON.stringify(sanitizeProposalForDisplay(byRef))).toContain(LITERAL_API_KEY_MARKER);

    const nested: AssistantProposal = {
      id: 'p3',
      kind: 'provider',
      provider: { name: 'x', kind: 'openai', auth: { api_key: literalKey } },
      summary: '',
    };
    expect(JSON.stringify(proposalSummary(nested))).not.toContain(literalKey);
    expect(JSON.stringify(proposalSummary(nested))).toContain(LITERAL_API_KEY_MARKER);
    expect(JSON.stringify(sanitizeProposalForDisplay(nested))).not.toContain(literalKey);
    expect(JSON.stringify(sanitizeProposalForDisplay(nested))).toContain(LITERAL_API_KEY_MARKER);
  });
});

describe('assistant · proposta já aplicada', () => {
  const config = {
    workspace_path: '/tmp/ws',
    limits: { max_steps: 64, budget_tokens: 4_000_000 },
    projects: [{ name: 'notas', path: '/tmp/notas' }],
    active_project: 'notas',
    policy: { rules: [{ tool: 'shell.exec', effect: 'ask' }] },
  };

  it('marca section igual como noop e diferente como aplicável', () => {
    const same: AssistantProposal = {
      id: 'p1',
      kind: 'section',
      section: 'limits',
      value: { budget_tokens: 4_000_000, max_steps: 64 },
      summary: '',
    };
    expect(proposalIsNoop(same, config)).toBe(true);
    expect(proposalIsNoop({ ...same, value: { max_steps: 32 } }, config)).toBe(false);
    const ws: AssistantProposal = {
      id: 'p2',
      kind: 'section',
      section: 'workspace',
      value: '/tmp/ws',
      summary: '',
    };
    expect(proposalIsNoop(ws, config)).toBe(true);
    expect(proposalIsNoop({ ...ws, value: '/tmp/outro' }, config)).toBe(false);
  });

  it('projeto só é noop se já existe com o mesmo nome/pasta (e ativo quando activate)', () => {
    const project: AssistantProposal = {
      id: 'p3',
      kind: 'project',
      project: { name: 'notas', path: '/tmp/notas' },
      summary: '',
    };
    expect(proposalIsNoop(project, config)).toBe(true);
    const activate: AssistantProposal = {
      ...project,
      project: { ...project.project, activate: true },
    };
    expect(proposalIsNoop(activate, config)).toBe(true);
    expect(
      proposalIsNoop(
        { ...activate, project: { name: 'notas', path: '/tmp/notas', activate: true } },
        { ...config, active_project: null },
      ),
    ).toBe(false);
    expect(
      proposalIsNoop(
        { ...project, project: { name: 'novo', path: '/tmp/notas' } },
        config,
      ),
    ).toBe(false);
  });

  it('política igual é noop; provedor nunca é noop', () => {
    const policy: AssistantProposal = {
      id: 'p4',
      kind: 'policy',
      rules: [{ tool: 'shell.exec', effect: 'ask' }],
      summary: '',
    };
    expect(proposalIsNoop(policy, config)).toBe(true);
    expect(
      proposalIsNoop({ ...policy, rules: [{ tool: 'shell.exec', effect: 'deny' }] }, config),
    ).toBe(false);
    const provider: AssistantProposal = {
      id: 'p5',
      kind: 'provider',
      provider: { name: 'mock', kind: 'mock', model: 'mock' },
      summary: '',
    };
    expect(proposalIsNoop(provider, config)).toBe(false);
    expect(
      proposalIsNoop(
        {
          id: 'p6',
          kind: 'provider',
          provider: { name: 'mock', kind: 'mock', model: 'mock', models: ['mock'] },
          summary: '',
        },
        { ...config, providers: [{ name: 'mock', kind: 'mock', model: 'mock', models: ['mock'] }] },
      ),
    ).toBe(true);
  });
});

describe('assistant · parseAssistantReply', () => {
  it('aceita a resposta completa do contrato', () => {
    const reply = parseAssistantReply({
      reply: 'Propus os limites.',
      questions: [
        { id: 'q1', prompt: 'E o workspace?', kind: 'text', placeholder: '/tmp/x' },
        { id: 'q2', prompt: 'Seguimos?', kind: 'choice', options: ['sim', 'não'] },
      ],
      proposals: [
        {
          id: 'p1',
          kind: 'section',
          section: 'limits',
          value: { max_steps: 64 },
          summary: 'Limites fortes',
        },
        {
          id: 'p2',
          kind: 'provider',
          provider: { name: 'mock', kind: 'mock', model: 'mock', api_key: 'secret://mock' },
          summary: 'Provedor mock',
        },
      ],
      done: false,
      warnings: ['cuidado com o orçamento'],
      model: 'mock/mock',
    });
    expect(reply.reply).toBe('Propus os limites.');
    expect(reply.questions).toHaveLength(2);
    expect(reply.questions[1].options).toEqual(['sim', 'não']);
    expect(reply.proposals).toHaveLength(2);
    expect(reply.warnings).toEqual(['cuidado com o orçamento']);
    expect(reply.model).toBe('mock/mock');
    expect(reply.done).toBe(false);
  });

  it('tolera warnings ausente e descarta itens inválidos um a um', () => {
    const reply = parseAssistantReply({
      reply: 'Oi',
      questions: [{ prompt: 'sem id?', kind: 'choice', options: ['a', 1, ''] }, null, { kind: 'text' }],
      proposals: [
        { kind: 'section', section: 'limits' },
        { kind: 'desconhecido', foo: 1 },
        {
          id: 'p9',
          kind: 'project',
          project: { name: 'x', path: '/tmp/x', activate: true },
          summary: 'projeto',
        },
      ],
    });
    expect(reply.warnings).toEqual([]);
    expect(reply.done).toBe(false);
    expect(reply.model).toBe('');
    expect(reply.questions).toEqual([
      { id: 'q1', prompt: 'sem id?', kind: 'choice', options: ['a'], placeholder: '' },
    ]);
    expect(reply.proposals).toEqual([
      {
        id: 'p9',
        kind: 'project',
        project: { name: 'x', path: '/tmp/x', activate: true },
        summary: 'projeto',
      },
    ]);
  });

  it('rejeita shape mínimo inválido', () => {
    expect(() => parseAssistantReply(null)).toThrow('inválida');
    expect(() => parseAssistantReply('texto')).toThrow('inválida');
    expect(() => parseAssistantReply({})).toThrow('inválida');
    expect(() => parseAssistantReply({ reply: 42 })).toThrow('inválida');
  });
});

describe('assistant · configuração atual e checklist', () => {
  const config = {
    workspace_path: '/tmp/ws',
    providers: [{ name: 'mock', kind: 'mock', model: 'mock' }],
    limits: {
      max_steps: 64,
      max_tokens_per_call: 8192,
      budget_tokens: 4000000,
      compact_at_tokens: 64000,
      max_subagents: 6,
      subagent_max_steps: 32,
    },
    projects: [{ name: 'notas', path: '/tmp/notas' }],
    active_project: 'notas',
    policy: { rules: [{ tool: 'shell.exec', effect: 'ask' }] },
  };

  it('resume provedores, workspace, limites, projetos e política', () => {
    const summary = summarizeCurrentConfig(config);
    expect(summary.workspace).toBe('/tmp/ws');
    expect(summary.providers).toEqual([{ name: 'mock', kind: 'mock', model: 'mock' }]);
    expect(summary.limits.max_subagents).toBe(6);
    expect(summary.limits.subagent_max_steps).toBe(32);
    expect(summary.projects[0]).toEqual({ name: 'notas', path: '/tmp/notas', active: true });
    expect(summary.policyRulesCount).toBe(1);
  });

  it('checklist marca tudo quando a config está completa e pendente quando falta', () => {
    expect(configChecklist(config).every((item) => item.ok)).toBe(true);
    const empty = configChecklist({});
    expect(empty.map((item) => item.id)).toEqual([
      'provider',
      'workspace',
      'limits',
      'project',
      'policy',
    ]);
    expect(empty.every((item) => !item.ok)).toBe(true);
    const weak = configChecklist({
      ...config,
      limits: { max_steps: 8 },
    });
    expect(weak.find((item) => item.id === 'limits')?.ok).toBe(false);
  });
});

describe('assistant · textos iniciais', () => {
  it('boas-vindas locais e chips têm os textos da tela', () => {
    expect(ASSISTANT_WELCOME).toContain('ajuste os limites');
    expect(ASSISTANT_WELCOME).toContain('crie um projeto');
    expect([...ASSISTANT_STARTER_CHIPS]).toEqual([
      'Configurar provedor',
      'Ajustar limites',
      'Criar projeto',
      'Revisar workspace',
      'Revisar política',
    ]);
  });
});

interface SetupReply {
  reply: string;
  questions: { id: string; prompt: string; kind: string; options: string[]; placeholder?: string }[];
  proposals: Record<string, unknown>[];
  done: boolean;
  warnings: string[];
  model: string;
}

async function setupChat(content: string): Promise<SetupReply> {
  return mockRpc<SetupReply>('setup.chat', {
    messages: content ? [{ role: 'user', content }] : [],
  });
}

describe('mock · setup.chat determinístico', () => {
  it('mensagem vazia e "configurar" trazem boas-vindas com escolha', async () => {
    for (const content of ['', 'configurar']) {
      const reply = await setupChat(content);
      expect(reply.model).toBe('mock/mock');
      expect(reply.done).toBe(false);
      expect(reply.proposals).toEqual([]);
      expect(reply.questions).toHaveLength(1);
      expect(reply.questions[0].kind).toBe('choice');
      expect(reply.questions[0].options).toEqual(['provedor', 'limites', 'projeto', 'workspace']);
    }
  });

  it('"provedor" propõe o provedor mock', async () => {
    const reply = await setupChat('Configurar provedor');
    expect(reply.proposals).toHaveLength(1);
    expect(reply.proposals[0]).toMatchObject({
      kind: 'provider',
      provider: { name: 'mock', kind: 'mock', model: 'mock' },
    });
  });

  it('"limites" propõe a seção com os defaults fortes', async () => {
    const reply = await setupChat('Ajustar limites');
    expect(reply.proposals[0]).toMatchObject({
      kind: 'section',
      section: 'limits',
      value: {
        max_steps: 64,
        max_tokens_per_call: 8192,
        budget_tokens: 4000000,
        compact_at_tokens: 64000,
        max_subagents: 6,
        subagent_max_steps: 32,
      },
    });
  });

  it('"projeto" propõe meu-projeto com activate', async () => {
    const reply = await setupChat('Criar projeto');
    expect(reply.proposals[0]).toMatchObject({
      kind: 'project',
      project: { name: 'meu-projeto', path: '/tmp/meu-projeto', activate: true },
    });
  });

  it('"política" propõe regra shell.exec/ask', async () => {
    const reply = await setupChat('Revisar política');
    expect(reply.proposals[0]).toMatchObject({ kind: 'policy' });
    const rules = reply.proposals[0].rules as { tool: string; effect: string }[];
    expect(rules[0].tool).toBe('shell.exec');
    expect(rules[0].effect).toBe('ask');
  });

  it('"workspace" pergunta em texto livre', async () => {
    const reply = await setupChat('Revisar workspace');
    expect(reply.proposals).toEqual([]);
    expect(reply.questions[0].kind).toBe('text');
    expect(reply.questions[0].placeholder).toContain('/caminho');
  });

  it('outro assunto devolve reply com pergunta de escolha', async () => {
    const reply = await setupChat('qual é a capital da França?');
    expect(reply.reply.length).toBeGreaterThan(0);
    expect(reply.questions[0].kind).toBe('choice');
    expect(reply.questions[0].options).toContain('provedor');
  });
});

describe('mock · aplicar proposta reflete na configuração atual', () => {
  async function applyFirstProposal(content: string): Promise<void> {
    const parsed = parseAssistantReply(await setupChat(content));
    expect(parsed.proposals.length).toBeGreaterThan(0);
    for (const request of proposalRequests(parsed.proposals[0])) {
      await mockRpc(request.method, request.params);
    }
  }

  it('limites: aplicar a proposta volta os valores fortes no config.get', async () => {
    await mockRpc('config.section_set', {
      section: 'limits',
      value: { max_steps: 8, max_subagents: 1 },
    });
    const weakened = await mockRpc<{ limits: Record<string, unknown> }>('config.get', {});
    expect(weakened.limits.max_steps).toBe(8);

    await applyFirstProposal('Ajustar limites');
    const restored = await mockRpc<{ limits: Record<string, unknown> }>('config.get', {});
    expect(restored.limits.max_steps).toBe(64);
    expect(restored.limits.max_subagents).toBe(6);
    expect(restored.limits.budget_tokens).toBe(4000000);
  });

  it('provedor: aplicar mantém o mock no config.get', async () => {
    await applyFirstProposal('Configurar provedor');
    const config = await mockRpc<{ providers: { name: string; kind: string }[] }>(
      'config.get',
      {},
    );
    expect(config.providers.some((p) => p.name === 'mock' && p.kind === 'mock')).toBe(true);
  });

  it('projeto: aplicar cria, ativa e a limpeza volta ao estado anterior', async () => {
    await applyFirstProposal('Criar projeto');
    const list = await mockRpc<{
      projects: { name: string; path: string }[];
      active_project: string | null;
    }>('project.list', {});
    expect(list.active_project).toBe('meu-projeto');
    expect(list.projects.some((p) => p.name === 'meu-projeto' && p.path === '/tmp/meu-projeto')).toBe(
      true,
    );

    await mockRpc('project.use', { name: 'kAI Assistant' });
    await mockRpc('project.remove', { name: 'meu-projeto' });
  });

  it('segredo: secret.set marca secret.status e a limpeza desmarca', async () => {
    await mockRpc('secret.set', { name: 'assistant-test', value: 'valor-de-teste' });
    const status = await mockRpc<Record<string, boolean>>('secret.status', {
      names: ['assistant-test', 'nunca-guardado'],
    });
    expect(status['assistant-test']).toBe(true);
    expect(status['nunca-guardado']).toBe(false);

    await mockRpc('secret.delete', { name: 'assistant-test' });
    const after = await mockRpc<Record<string, boolean>>('secret.status', {
      names: ['assistant-test'],
    });
    expect(after['assistant-test']).toBe(false);
  });
});
