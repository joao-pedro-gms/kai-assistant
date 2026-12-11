// Modo demonstração: fixtures no formato real do daemon (mesmos campos de
// `kai-daemon`), para `npm run dev`, screenshots e testes sem daemon.
// Sem eventos falsos por enquanto: só respostas de `rpc` com pequeno atraso.

export const MOCK_SOCKET = '/run/user/1000/kai/daemon.sock';

const WORKSPACE = '/home/joaopedrogms/Documentos/kAI_Assistant';

const NOTAS = '/home/joaopedrogms/notas';

const delay = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

interface MockProject {
  name: string;
  path: string;
  active?: boolean;
}

// Estado mutável da demonstração: project.add/use/remove e session.create
// mexem aqui para a tela de Projetos e a Conversa se comportarem ao vivo.
let mockProjects: MockProject[] = [
  { name: 'kAI Assistant', path: WORKSPACE, active: true },
  { name: 'notas', path: NOTAS },
];
let mockActiveProject: string | null = 'kAI Assistant';
let mockWorkspaceSection: string = WORKSPACE;
let mockLimitsSection: Record<string, unknown> = {
  max_steps: 64,
  compact_at_tokens: 64000,
  max_tokens_per_call: 8192,
  budget_tokens: 4000000,
  max_subagents: 6,
  subagent_max_steps: 32,
  max_repeats: 3,
  keep_after_compaction: 4,
};
let mockPolicyRules: Record<string, unknown>[] = [
  { tool: 'shell.exec', contains: 'sudo', effect: 'ask', reason: 'Comando com sudo pede confirmação.' },
];
let mockProviders: Record<string, unknown>[] = [
  {
    name: 'mock',
    kind: 'mock',
    base_url: '',
    model: 'mock',
    api_key_ref: '',
    auth: 'none',
    header_names: [],
    models: ['mock'],
    include_usage: false,
    referer: '',
    title: 'Provedor mock (offline)',
    routing: null,
  },
];
const mockSecrets = new Set<string>();

type MockSession = {
  id: string;
  title: string;
  cwd: string;
  profile: string;
  controller: string;
  summary: string;
  created_at: string;
  updated_at: string;
  turn_count: number;
};

const seedSessions: MockSession[] = [
  {
    id: 'sess_demo_widgets',
    title: 'Revisão do parser de widgets',
    cwd: WORKSPACE,
    profile: 'interactive',
    controller: '',
    summary: 'Ajustar o parser do bloco kai-widget e os testes.',
    created_at: '2026-12-10T09:12:00Z',
    updated_at: '2026-12-10T09:41:00Z',
    turn_count: 4,
  },
  {
    id: 'sess_demo_notas',
    title: 'Plano de migração das notas',
    cwd: NOTAS,
    profile: 'interactive',
    controller: '',
    summary: 'Organizar as notas em pastas por projeto.',
    created_at: '2026-12-10T08:30:00Z',
    updated_at: '2026-12-10T09:05:00Z',
    turn_count: 3,
  },
  {
    id: 'sess_demo_ops',
    title: 'Rotina de operações do workspace',
    cwd: WORKSPACE,
    profile: 'interactive',
    controller: '',
    summary: '',
    created_at: '2026-12-09T15:03:00Z',
    updated_at: '2026-12-09T15:20:00Z',
    turn_count: 2,
  },
  {
    id: 'sess_demo_sem',
    title: 'Rascunho antigo',
    cwd: '/tmp/rascunhos',
    profile: 'interactive',
    controller: '',
    summary: '',
    created_at: '2026-12-01T08:00:00Z',
    updated_at: '2026-12-01T08:10:00Z',
    turn_count: 0,
  },
];

let mockSessions: MockSession[] = structuredClone(seedSessions);
let mockSessionSeq = 0;

const MOCK_FILES = [
  { path: 'src/App.tsx', name: 'App.tsx', dir: 'src' },
  { path: 'src/screens/Chat.tsx', name: 'Chat.tsx', dir: 'src/screens' },
  { path: 'src/screens/Settings.tsx', name: 'Settings.tsx', dir: 'src/screens' },
  { path: 'src/screens/Projects.tsx', name: 'Projects.tsx', dir: 'src/screens' },
  { path: 'src/lib/mock.ts', name: 'mock.ts', dir: 'src/lib' },
  { path: 'src/lib/completions.ts', name: 'completions.ts', dir: 'src/lib' },
  { path: 'docs/adr/0017-composicao.md', name: '0017-composicao.md', dir: 'docs/adr' },
  { path: 'crates/kai-daemon/src/compose.rs', name: 'compose.rs', dir: 'crates/kai-daemon/src' },
  { path: 'README.md', name: 'README.md', dir: '' },
];

const fixtures: Record<string, unknown> = {
  'daemon.status': {
    version: '0.1.0',
    protocol: 1,
    pid: 4242,
    socket: MOCK_SOCKET,
    workspace: WORKSPACE,
    uptime_secs: 3725,
    counts: { sessions: 4, runs: 12, actions: 7, pending_approvals: 0, jobs: 1 },
    providers: [{ name: 'mock', kind: 'mock' }],
    // Conveniência para a casca mostrar o provedor ativo sem varrer a lista.
    provider: 'mock',
    model: 'mock',
    mcp_servers: [],
    capabilities: { local_only: true, run_replay: true },
  },
  'config.get': {
    path: '/home/joaopedrogms/.config/kai/config.yaml',
    workspace: WORKSPACE,
    projects: structuredClone(mockProjects),
    active_project: mockActiveProject,
    workspace_path: WORKSPACE,
    providers: [
      {
        name: 'mock',
        kind: 'mock',
        base_url: '',
        model: 'mock',
        api_key_ref: '',
        auth: 'none',
        header_names: [],
        models: ['mock'],
        include_usage: false,
        referer: '',
        title: 'Provedor mock (offline)',
        routing: null,
      },
    ],
    policy: {
      rules: [
        { tool: 'shell.exec', contains: 'sudo', effect: 'ask', reason: 'Comando com sudo pede confirmação.' },
      ],
    },
    routing: {
      default: [{ provider: 'mock', model: 'mock' }],
      local_only: [],
      rules: [],
      decision: {
        enabled: true,
        provider: 'mock',
        model: 'dec-mock',
        min_confidence: 0.5,
        cache_secs: 300,
        instructions: 'Escolha a rota que melhor descreve a tarefa.',
        efforts: ['low', 'medium', 'high'],
        default_effort: 'medium',
        effort_instructions: 'Use high para código difícil e low para conversa curta.',
        fallback_route: 'chat',
        routes: [
          {
            name: 'coding',
            description: 'editar código, compilar, rodar testes e depurar',
            needs_tools: true,
            effort: 'high',
            chain: [{ provider: 'mock', model: 'mock' }],
          },
          {
            name: 'chat',
            description: 'conversa simples e perguntas gerais',
            effort: 'low',
            chain: [{ provider: 'mock', model: 'mock' }],
          },
        ],
      },
    },
    limits: {
      max_steps: 64,
      compact_at_tokens: 64000,
      max_tokens_per_call: 8192,
      budget_tokens: 4000000,
      max_subagents: 6,
      subagent_max_steps: 32,
      max_repeats: 3,
      keep_after_compaction: 4,
    },
    media: {},
    memory: {},
    token_opt: {},
    daemon: { approval_timeout_secs: 180, notify: true, socket: null },
    mcp: {},
    mcp_servers: [],
  },
  // Semente: `session.list` é respondido do estado mutável (mockSessions).
  'session.list': structuredClone(seedSessions),
  'skills.list': [
    {
      name: 'revisao-codigo',
      task_type: 'review',
      description: 'Revisa código novo com checklist de qualidade e segurança.',
    },
    {
      name: 'resumorapido',
      task_type: 'summarize',
      description: 'Resume textos e documentos longos em poucos tópicos.',
    },
  ],
  'session.rename': { ok: true },
  'config.section_set': { ok: true, reloaded: true, warnings: [], restart_required: [] },
  'config.policy_set': { ok: true, reloaded: true, warnings: [], restart_required: [] },
  'config.policy_preview': {
    verdict: 'ask',
    reason: 'Ação classificada como ask pela política padrão.',
    summary: 'shell.exec',
    class: 'shell',
    target: '',
  },
  'approval.list': [],
  'job.list': [
    {
      id: 'job_demo_resumo',
      name: 'Resumo diário do workspace',
      session_id: 'sess_demo_ops',
      interval_secs: 86400,
      prompt: 'Resuma as mudanças do dia no workspace.',
      profile: 'job',
      next_run_at: 1765500000,
      enabled: true,
      last_run: '2026-12-09T08:00:00Z',
      last_attempt_at: '2026-12-09T08:00:00Z',
      last_attempt_status: 'ok',
      last_attempt_error: '',
    },
  ],
  'audit.list': [
    {
      ts: '2026-12-10T09:41:12Z',
      actor: 'gui',
      action_id: 'act_demo_1',
      decision: 'allow',
      detail: { tool: 'fs.list', summary: 'Listar crates/kai-gui' },
    },
    {
      ts: '2026-12-10T09:40:03Z',
      actor: 'gui',
      action_id: 'act_demo_2',
      decision: 'ask',
      detail: { tool: 'shell.exec', summary: 'cargo test -p kai-widgets --locked' },
    },
  ],
  'daemon.doctor': {
    version: '0.1.0',
    pid: 4242,
    socket: MOCK_SOCKET,
    socket_exists: true,
    uptime_secs: 3725,
    workspace: WORKSPACE,
    workspace_exists: true,
    db: '/home/joaopedrogms/.local/share/kai/kai.db',
    counts: { sessions: 4, runs: 12, actions: 7, pending_approvals: 0, jobs: 1 },
    memory: {
      files: 3,
      chunks: 42,
      dirs: [],
      embedding_model: null,
      embeddings_indexed: 0,
      rerank_model: null,
    },
    skills: 2,
    policy_rules: 0,
    providers: [{ name: 'mock', kind: 'mock', configured_secret: true }],
    mcp_servers: [],
    warnings: [],
    token_opt: {},
    routing: {},
  },
  'daemon.reload': { warnings: [], restart_required: [] },
  'daemon.shutdown': { ok: true },
  'job.add': {
    id: 'job_demo_novo',
    name: 'job',
    session_id: '',
    interval_secs: 3600,
    prompt: '',
    profile: 'job',
    next_run_at: 1765503600,
    enabled: true,
    last_run: '',
  },
  'job.cancel': { ok: true },
  'media.models': {
    provider: 'mock',
    count: 2,
    models: [
      {
        id: 'mock',
        name: 'mock',
        context_length: 128000,
        input_modalities: ['text'],
        output_modalities: ['text'],
      },
      {
        id: 'mock-vision',
        name: 'mock vision',
        context_length: 128000,
        input_modalities: ['text', 'image'],
        output_modalities: ['text'],
      },
    ],
  },
  'media.image': {
    provider: 'mock',
    model: 'mock',
    images: [{ path: `${WORKSPACE}/generated.png` }],
  },
  'media.tts': {
    provider: 'mock',
    model: 'mock',
    voice: 'default',
    path: `${WORKSPACE}/speech.mp3`,
    bytes: 4096,
    format: 'mp3',
  },
  'media.transcribe': {
    text: 'Transcrição de demonstração: o áudio diz que o daemon respondeu no socket padrão.',
    provider: 'mock',
    model: 'mock',
    segments: [{ start: 0, end: 4, text: 'Transcrição de demonstração.' }],
  },
  'media.describe': {
    text: 'Imagem de demonstração: um farol ao entardecer, sem detalhes além do mock.',
    provider: 'mock',
    model: 'mock',
    path: `${WORKSPACE}/imagem.png`,
  },
  'media.listen': {
    text: 'Áudio de demonstração: nenhum conteúdo real foi ouvido no modo mock.',
    provider: 'mock',
    model: 'mock',
    path: `${WORKSPACE}/audio.mp3`,
  },
  'media.embed': {
    provider: 'mock',
    model: 'mock',
    count: 2,
    dim: 4,
    preview: [[0.1, 0.2, 0.3, 0.4]],
    vectors: [
      [0.1, 0.2, 0.3, 0.4],
      [0.5, 0.6, 0.7, 0.8],
    ],
  },
  'media.decide': {
    text: 'decisões via mock: {"urgente": false}',
    provider: 'mock',
    model: 'mock',
    result: { answers: [{ id: 'urgente', answer: false }] },
  },
  'media.rerank': {
    provider: 'mock',
    model: 'mock',
    results: [
      { index: 0, score: 0.91, document: 'Documento de demonstração mais relevante.' },
      { index: 1, score: 0.42, document: 'Documento de demonstração menos relevante.' },
    ],
  },
  'provider.presets': [
    {
      id: 'openrouter',
      protocol: 'openai',
      base_url: 'https://openrouter.ai/api/v1',
      key_envs: ['OPENROUTER_API_KEY'],
      auth: 'bearer',
      secret_name: 'openrouter',
      secret_configured: false,
    },
    {
      id: 'anthropic',
      protocol: 'anthropic',
      base_url: 'https://api.anthropic.com',
      key_envs: ['ANTHROPIC_API_KEY'],
      auth: 'header',
      secret_name: 'anthropic',
      secret_configured: false,
    },
    {
      id: 'openai',
      protocol: 'openai',
      base_url: 'https://api.openai.com/v1',
      key_envs: ['OPENAI_API_KEY'],
      auth: 'bearer',
      secret_name: 'openai',
      secret_configured: false,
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
  ],
  'secret.status': { openrouter: false, anthropic: false, openai: false, mock: false },
  'provider.test': { ok: true, detail: 'mock respondeu em 12 ms', models: ['mock'] },
  'config.provider_upsert': { ok: true, reloaded: true, warnings: [], restart_required: [] },
  'config.provider_remove': { ok: true, reloaded: true, warnings: [], restart_required: [] },
  'secret.set': { ok: true, configured: true },
  'secret.delete': { ok: true, configured: false },
  'provider.list': [{ name: 'mock', kind: 'mock' }],
  'tool.list': [
    {
      name: 'fs.list',
      description: 'Lista arquivos e diretórios do workspace.',
      schema: { path: 'string' },
    },
    {
      name: 'fs.read',
      description: 'Lê um arquivo de texto do workspace.',
      schema: { path: 'string' },
    },
    {
      name: 'shell.exec',
      description: 'Executa um comando no workspace (governado pela política).',
      schema: { cmd: 'string' },
    },
    {
      name: 'agent.spawn',
      description: 'Delega uma tarefa delimitada a um subagente (1 nível).',
      schema: { task: 'string' },
    },
    {
      name: 'agent.parallel',
      description: 'Delega tarefas independentes a subagentes em paralelo (1 nível).',
      schema: { tasks: 'array' },
    },
  ],
  'memory.search': [
    {
      path: '/home/joaopedrogms/notas/backup.md',
      heading: 'Rotina',
      snippet: 'rodar o [backup] às 3h e conferir o log',
      via: 'fts5',
    },
    {
      path: '/home/joaopedrogms/notas/projeto.md',
      heading: '',
      snippet: 'plano de [backup] antes da migração',
      score: 0.8123,
      via: 'embedding+fts',
    },
  ],
  'memory.index': { chunks: 42, files: 7 },
  'tokens.stats': {
    ponytail: 'desligado',
    rtk: { mode: 'off', found: false, binary: null, version: null, gain: null },
    headroom: {
      mode: 'off',
      min_tokens: 4000,
      external_available: false,
      venv_python: '/home/joaopedrogms/.local/share/kai/headroom/venv/bin/python',
    },
    savings: { total_saved_tokens: 12480, compressed_outputs: 3 },
  },
};

function setupChatMock(bag: Record<string, unknown>): Record<string, unknown> {
  const messages = Array.isArray(bag.messages) ? bag.messages : [];
  const userTexts = messages
    .filter(
      (item): item is Record<string, unknown> =>
        !!item && typeof item === 'object' && !Array.isArray(item),
    )
    .filter((item) => item.role === 'user' && typeof item.content === 'string')
    .map((item) => item.content as string);
  const last = (userTexts[userTexts.length - 1] ?? '').trim();
  const normalized = last
    .toLowerCase()
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '');
  const base = {
    done: false,
    warnings: [] as string[],
    model: 'mock/mock',
  };
  if (normalized === '' || normalized === 'configurar') {
    return {
      ...base,
      reply:
        'Vamos lá: eu leio sua configuração atual no painel ao lado e proponho os ajustes — nada é aplicado sem você confirmar. Por onde começamos?',
      questions: [
        {
          id: 'q-start',
          prompt: 'O que você quer configurar primeiro?',
          kind: 'choice',
          options: ['provedor', 'limites', 'projeto', 'workspace'],
          placeholder: '',
        },
      ],
      proposals: [],
    };
  }
  if (normalized.includes('provedor')) {
    return {
      ...base,
      reply:
        'Preparei um provedor de demonstração (mock, sem rede). Confira o cartão e clique em Aplicar; se ele pedisse chave, o campo seguro ficaria no cartão — nunca no chat.',
      questions: [],
      proposals: [
        {
          id: 'p1',
          kind: 'provider',
          provider: {
            name: 'mock',
            kind: 'mock',
            model: 'mock',
            base_url: '',
            models: ['mock'],
          },
          summary: 'Provedor mock offline (sem rede) para exercitar o fluxo.',
        },
      ],
    };
  }
  if (normalized.includes('limites')) {
    return {
      ...base,
      reply:
        'Propus os limites fortes padrão: 64 passos, 8192 tokens por chamada, orçamento de 4000000, compactação em 64000, 6 subagentes de 32 passos. Aplique se estiverem bons para você.',
      questions: [],
      proposals: [
        {
          id: 'p1',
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
          summary: 'Limites fortes padrão: 64 passos, 8192 tokens/chamada, orçamento 4000000, 6 subagentes.',
        },
      ],
    };
  }
  if (normalized.includes('projeto')) {
    return {
      ...base,
      reply: 'Propus criar o projeto "meu-projeto" em /tmp/meu-projeto e já ativá-lo.',
      questions: [],
      proposals: [
        {
          id: 'p1',
          kind: 'project',
          project: { name: 'meu-projeto', path: '/tmp/meu-projeto', activate: true },
          summary: 'Criar o projeto meu-projeto em /tmp/meu-projeto e ativá-lo.',
        },
      ],
    };
  }
  if (normalized.includes('politica')) {
    return {
      ...base,
      reply: 'Propus uma regra de política: shell.exec pede confirmação (ask).',
      questions: [],
      proposals: [
        {
          id: 'p1',
          kind: 'policy',
          rules: [
            {
              tool: 'shell.exec',
              effect: 'ask',
              reason: 'Comandos no shell pedem confirmação.',
            },
          ],
          summary: 'Política: shell.exec pede confirmação (ask).',
        },
      ],
    };
  }
  if (normalized.includes('workspace')) {
    return {
      ...base,
      reply: 'Qual deve ser a pasta do workspace? Responda no campo abaixo com o caminho absoluto.',
      questions: [
        {
          id: 'q-workspace',
          prompt: 'Qual é a pasta do workspace?',
          kind: 'text',
          options: [],
          placeholder: '/caminho/do/workspace',
        },
      ],
      proposals: [],
    };
  }
  return {
    ...base,
    reply:
      'Posso configurar provedor, limites, projeto, workspace ou política. O que você prefere ajustar?',
    questions: [
      {
        id: 'q-next',
        prompt: 'O que você quer ajustar?',
        kind: 'choice',
        options: ['provedor', 'limites', 'projeto', 'workspace', 'política'],
        placeholder: '',
      },
    ],
    proposals: [],
  };
}

const DEMO_TURNS = [
  {
    role: 'user',
    content: 'Rode os testes do parser de widgets e me mostre o que falhou.',
    created_at: '2026-12-10T09:40:00Z',
  },
  {
    role: 'assistant',
    content:
      'Os testes do parser passaram. Resumo da execução:\n\n```kai-widget\n{"type":"metric","label":"Testes aprovados","value":42,"delta":"+3","trend":"up"}\n```\n\nSe quiser, sigo para os testes de integração.',
    created_at: '2026-12-10T09:41:00Z',
  },
];

/** Resposta de demonstração para um método do protocolo. */
export async function mockRpc<T>(method: string, params?: unknown): Promise<T> {
  await delay(120);
  const bag = params && typeof params === 'object' ? (params as Record<string, unknown>) : {};
  if (method === 'config.get') {
    const base = structuredClone(fixtures['config.get']) as Record<string, unknown>;
    base.projects = structuredClone(mockProjects);
    base.active_project = mockActiveProject;
    base.workspace = mockWorkspaceSection;
    base.workspace_path = mockWorkspaceSection;
    base.limits = structuredClone(mockLimitsSection);
    base.policy = { rules: structuredClone(mockPolicyRules) };
    base.providers = structuredClone(mockProviders);
    return base as T;
  }
  if (method === 'setup.chat') {
    return setupChatMock(bag) as T;
  }
  if (method === 'config.section_set') {
    const section = typeof bag.section === 'string' ? bag.section : '';
    const value = bag.value;
    if (section === 'limits' && value && typeof value === 'object' && !Array.isArray(value)) {
      mockLimitsSection = {
        ...mockLimitsSection,
        ...(structuredClone(value) as Record<string, unknown>),
      };
    } else if (section === 'workspace') {
      mockWorkspaceSection =
        typeof value === 'string' && value.trim() ? value.trim() : WORKSPACE;
    }
    return { ok: true, reloaded: true, warnings: [], restart_required: [] } as T;
  }
  if (method === 'config.policy_set') {
    if (Array.isArray(bag.rules)) {
      mockPolicyRules = structuredClone(
        bag.rules.filter(
          (rule): rule is Record<string, unknown> =>
            !!rule && typeof rule === 'object' && !Array.isArray(rule),
        ),
      ) as Record<string, unknown>[];
    }
    return { ok: true, reloaded: true, warnings: [], restart_required: [] } as T;
  }
  if (method === 'config.provider_upsert') {
    const provider =
      bag.provider && typeof bag.provider === 'object' && !Array.isArray(bag.provider)
        ? (structuredClone(bag.provider) as Record<string, unknown>)
        : null;
    const name = typeof provider?.name === 'string' ? provider.name.trim() : '';
    if (provider && name) {
      const index = mockProviders.findIndex((item) => item.name === name);
      const entry: Record<string, unknown> =
        index >= 0
          ? { ...mockProviders[index], ...provider }
          : {
              base_url: '',
              model: '',
              api_key_ref: '',
              auth: 'none',
              header_names: [],
              models: [],
              include_usage: false,
              referer: '',
              title: '',
              routing: null,
              ...provider,
            };
      entry.name = name;
      if (typeof entry.api_key === 'string') {
        entry.api_key_ref = entry.api_key;
        delete entry.api_key;
      }
      if (index >= 0) mockProviders[index] = entry;
      else mockProviders.push(entry);
    }
    return { ok: true, reloaded: true, warnings: [], restart_required: [] } as T;
  }
  if (method === 'secret.status') {
    if (Array.isArray(bag.names)) {
      const out: Record<string, boolean> = {};
      for (const name of bag.names) {
        if (typeof name === 'string' && name) out[name] = mockSecrets.has(name);
      }
      return out as T;
    }
    return structuredClone(fixtures['secret.status']) as T;
  }
  if (method === 'secret.set') {
    const name = typeof bag.name === 'string' ? bag.name : '';
    if (name) mockSecrets.add(name);
    return { ok: true, configured: true } as T;
  }
  if (method === 'secret.delete') {
    const name = typeof bag.name === 'string' ? bag.name : '';
    if (name) mockSecrets.delete(name);
    return { ok: true, configured: false } as T;
  }
  if (method === 'session.list') {
    return structuredClone(mockSessions) as T;
  }
  if (method === 'provider.models') {
    const name = typeof bag.name === 'string' ? bag.name : 'mock';
    if (name !== 'mock') {
      return {
        provider: name,
        kind: name,
        models: [],
        source: 'none',
        warning: `modo demonstração: sem catálogo para ${name}`,
      } as T;
    }
    return {
      provider: 'mock',
      kind: 'mock',
      models: [
        {
          id: 'mock',
          name: 'mock',
          context_length: 128000,
          input_modalities: ['text'],
          output_modalities: ['text'],
          price_prompt: 0,
          price_completion: 0,
        },
        {
          id: 'mock-vision',
          name: 'mock vision',
          context_length: 128000,
          input_modalities: ['text', 'image'],
          output_modalities: ['text'],
          price_prompt: 0,
          price_completion: 0,
        },
      ],
      source: 'api',
      warning: null,
    } as T;
  }
  if (method === 'project.list') {
    return {
      projects: structuredClone(mockProjects),
      active_project: mockActiveProject,
      workspace: WORKSPACE,
    } as T;
  }
  if (method === 'project.add') {
    const path = typeof bag.path === 'string' ? bag.path.trim() : '';
    if (!path) throw new Error('caminho do projeto vazio');
    const derived =
      path
        .replace(/\/+$/, '')
        .split('/')
        .filter(Boolean)
        .pop() ?? path;
    const name =
      typeof bag.name === 'string' && bag.name.trim() ? bag.name.trim() : derived;
    const existing = mockProjects.find((p) => p.name === name);
    if (existing) existing.path = path;
    else mockProjects.push({ name, path });
    return { ok: true, project: { name, path } } as T;
  }
  if (method === 'project.use') {
    const name = typeof bag.name === 'string' ? bag.name : '';
    if (!mockProjects.some((p) => p.name === name)) {
      throw new Error(`projeto não encontrado: ${name || '(vazio)'}`);
    }
    mockActiveProject = name;
    mockProjects = mockProjects.map((p) => ({ ...p, active: p.name === name }));
    return { ok: true, active_project: name } as T;
  }
  if (method === 'project.remove') {
    const name = typeof bag.name === 'string' ? bag.name : '';
    mockProjects = mockProjects.filter((p) => p.name !== name);
    if (mockActiveProject === name) {
      mockActiveProject = mockProjects[0]?.name ?? null;
      mockProjects = mockProjects.map((p, i) => ({ ...p, active: i === 0 }));
    }
    return { ok: true } as T;
  }
  if (method === 'files.search') {
    const query = typeof bag.query === 'string' ? bag.query.toLowerCase() : '';
    const limit =
      typeof bag.limit === 'number' && Number.isFinite(bag.limit) && bag.limit > 0
        ? Math.floor(bag.limit)
        : 8;
    const matched = MOCK_FILES.filter(
      (file) => query === '' || file.path.toLowerCase().includes(query),
    );
    return {
      files: matched.slice(0, limit),
      truncated: matched.length > limit,
      root: WORKSPACE,
    } as T;
  }
  if (method === 'session.get') {
    const session =
      mockSessions.find((item) => item.id === bag.session_id) ??
      ({
        id: typeof bag.session_id === 'string' && bag.session_id ? bag.session_id : 'sess_demo_widgets',
        title: 'sessão de demonstração',
        cwd: typeof bag.cwd === 'string' && bag.cwd.trim() ? bag.cwd.trim() : WORKSPACE,
        profile: 'interactive',
        controller: '',
        summary: '',
        created_at: '2026-12-10T09:42:00Z',
        updated_at: '2026-12-10T09:42:00Z',
        turn_count: 0,
      } satisfies MockSession);
    return {
      session: structuredClone(session),
      turns: DEMO_TURNS,
      events: [],
      run: { run_id: '', status: 'finished' },
      event_cursor: 2,
      pending_approvals: [],
    } as T;
  }
  if (method === 'session.create') {
    mockSessionSeq += 1;
    const session: MockSession = {
      id: mockSessionSeq === 1 ? 'sess_demo_nova' : `sess_demo_nova_${mockSessionSeq}`,
      title: typeof bag.title === 'string' && bag.title ? bag.title : 'nova conversa',
      cwd: typeof bag.cwd === 'string' && bag.cwd ? bag.cwd : WORKSPACE,
      profile: 'interactive',
      controller: '',
      summary: '',
      created_at: '2026-12-10T09:42:00Z',
      updated_at: '2026-12-10T09:42:00Z',
      turn_count: 0,
    };
    mockSessions = [session, ...mockSessions];
    return structuredClone(session) as T;
  }
  if (method === 'session.send') return { run_id: 'run_demo' } as T;
  if (method === 'session.cancel') return { ok: true } as T;
  if (method === 'session.take_control') return { controller: 'gui-demo' } as T;
  if (method === 'approval.decide') return { ok: true, ...bag } as T;
  if (method in fixtures) {
    return structuredClone(fixtures[method]) as T;
  }
  throw new Error(`método sem fixture de demonstração: ${method}`);
}
