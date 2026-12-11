// Assistente de configuração: lógica pura da tela Assistente
// (`setup.chat` do daemon). A GUI aplica, o modelo só propõe: cada
// proposta vira um pedido `config.*`/`project.*` montado aqui, e nada é
// aplicado sem confirmação do usuário na tela. Segredo nunca entra no
// chat: `looksLikeSecret` bloqueia o envio antes de montar `messages`.

export type AssistantRole = 'user' | 'assistant';

export interface AssistantChatMessage {
  role: AssistantRole;
  content: string;
}

export type AssistantQuestionKind = 'text' | 'choice';

export interface AssistantQuestion {
  id: string;
  prompt: string;
  kind: AssistantQuestionKind;
  options: string[];
  placeholder: string;
}

/** Provedor proposto (`provider` de `config.provider_upsert`). */
export interface AssistantProvider {
  name?: string;
  kind?: string;
  model?: string;
  base_url?: string;
  /** Só referência: `secret://nome` ou `env://VAR` — nunca a chave em si. */
  api_key?: string;
  models?: string[];
  [key: string]: unknown;
}

export interface SectionProposal {
  id: string;
  kind: 'section';
  section: string;
  value: unknown;
  summary: string;
}

export interface ProviderProposal {
  id: string;
  kind: 'provider';
  provider: AssistantProvider;
  summary: string;
}

export interface ProjectProposal {
  id: string;
  kind: 'project';
  project: { name: string; path: string; activate?: boolean };
  summary: string;
}

export interface PolicyProposal {
  id: string;
  kind: 'policy';
  rules: Record<string, unknown>[];
  summary: string;
}

export type AssistantProposal =
  | SectionProposal
  | ProviderProposal
  | ProjectProposal
  | PolicyProposal;

/** Resposta validada de `setup.chat` (shape mínimo conferido). */
export interface AssistantReply {
  reply: string;
  questions: AssistantQuestion[];
  proposals: AssistantProposal[];
  done: boolean;
  warnings: string[];
  model: string;
}

export const ASSISTANT_WELCOME =
  'Vou te fazer algumas perguntas para configurar provedor, limites, workspace, projetos e política. Você pode pedir direto: \'ajuste os limites\', \'crie um projeto\', \'configure um provedor\'.';

export const ASSISTANT_STARTER_CHIPS = [
  'Configurar provedor',
  'Ajustar limites',
  'Criar projeto',
  'Revisar workspace',
  'Revisar política',
] as const;

// --------------------------------------------------------------- segredos --

const SECRET_PATTERNS: readonly RegExp[] = [
  /sk-[A-Za-z0-9_-]{16,}/,
  /AIza[0-9A-Za-z_-]{20,}/,
  /ghp_[A-Za-z0-9]{20,}/,
  /xox[bp]-/,
  /-----BEGIN [A-Z ]*PRIVATE KEY-----/,
  /\b[0-9a-fA-F]{32,}\b/,
];

/**
 * O texto parece uma chave/token? Padrões de provedores conhecidos
 * (`sk-…`, `AIza…`, `ghp_…`, `xox[bp]-…`), chave privada PEM e qualquer
 * hex contínuo de 32+ caracteres. Falso-positivo aqui só custa um aviso:
 * o campo seguro da proposta continua aberto para colar a chave.
 */
export function looksLikeSecret(text: string): boolean {
  if (typeof text !== 'string' || text.trim() === '') return false;
  return SECRET_PATTERNS.some((pattern) => pattern.test(text));
}

/** `secret://nome` → `nome`; `env://VAR`, literal e vazio → `null`. */
export function secretNameFromRef(ref: string | null | undefined): string | null {
  if (typeof ref !== 'string') return null;
  const trimmed = ref.trim();
  if (!trimmed.startsWith('secret://')) return null;
  const name = trimmed.slice('secret://'.length).trim();
  return name ? name : null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isSecretRef(value: string): boolean {
  const trimmed = value.trim();
  return trimmed.startsWith('secret://') || trimmed.startsWith('env://');
}

/** Marcador exibido no lugar de uma chave literal vinda na proposta. */
export const LITERAL_API_KEY_MARKER = 'chave literal na proposta — omitida';

function isApiKeyField(key: string): boolean {
  return key === 'api_key' || key === 'api_key_ref';
}

/** Valor presente de `api_key`/`api_key_ref` que não é referência `secret://`/`env://`. */
function isLiteralApiKey(value: unknown): boolean {
  if (value === null || value === undefined) return false;
  if (typeof value === 'string') return value.trim() !== '' && !isSecretRef(value);
  return true;
}

/** Exibição de um campo de chave: referência fica visível; literal vira o marcador. */
function apiKeyDisplayValue(value: unknown): string {
  if (typeof value === 'string' && isSecretRef(value)) return value;
  if (!isLiteralApiKey(value)) return summaryValue(value);
  return LITERAL_API_KEY_MARKER;
}

/** Cópia recursiva com `api_key`/`api_key_ref` literais trocados pelo marcador. */
function sanitizeForDisplay(value: unknown): unknown {
  if (Array.isArray(value)) return value.map((item) => sanitizeForDisplay(item));
  if (isRecord(value)) {
    const proto: unknown = Object.getPrototypeOf(value);
    if (proto !== Object.prototype && proto !== null) return value;
    const out: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(value)) {
      out[key] =
        isApiKeyField(key) && isLiteralApiKey(entry)
          ? LITERAL_API_KEY_MARKER
          : sanitizeForDisplay(entry);
    }
    return out;
  }
  return value;
}

/**
 * Cópia da proposta segura para exibição (resumo e "JSON completo"): todo
 * `api_key`/`api_key_ref` literal — inclusive aninhado — vira
 * `LITERAL_API_KEY_MARKER`; referências `secret://`/`env://` ficam visíveis.
 * A proposta original não é mutada e o envio continua via `cleanProvider`.
 */
export function sanitizeProposalForDisplay(proposal: AssistantProposal): AssistantProposal {
  return sanitizeForDisplay(proposal) as AssistantProposal;
}

/**
 * Cópia limpa do provedor para `config.provider_upsert`: textos aparados,
 * vazios omitidos (o daemon preserva o que já existe no arquivo) e
 * `api_key` só como referência (`secret://`/`env://`) — uma chave literal
 * vinda na proposta é descartada, nunca reenviada nem mostrada.
 */
function cleanProvider(provider: AssistantProvider): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(provider)) {
    if (key === 'api_key') {
      if (typeof value === 'string' && isSecretRef(value)) out[key] = value.trim();
      continue;
    }
    if (typeof value === 'string') {
      const trimmed = value.trim();
      if (trimmed) out[key] = trimmed;
    } else if (Array.isArray(value)) {
      const allStrings = value.every((item) => typeof item === 'string');
      const kept = allStrings
        ? (value as string[]).map((item) => item.trim()).filter((item) => item !== '')
        : [...value];
      if (kept.length > 0) out[key] = kept;
    } else if (value !== null && value !== undefined) {
      out[key] = value;
    }
  }
  return out;
}

// -------------------------------------------------------------- perguntas --

/**
 * Texto do usuário que responde `question`: numa escolha, a própria opção
 * (forma canônica da lista quando o valor casa sem caixa); em texto livre,
 * o que foi digitado, aparado. Vazio continua vazio — quem chama decide
 * não enviar.
 */
export function questionAnswer(question: AssistantQuestion, value: string): string {
  const trimmed = (value ?? '').trim();
  if (!trimmed) return '';
  if (question.kind === 'choice') {
    const canonical = question.options.find(
      (option) => option.toLowerCase() === trimmed.toLowerCase(),
    );
    return canonical ?? trimmed;
  }
  return trimmed;
}

// --------------------------------------------------------------- propostas --

export interface ProposalRequest {
  method: string;
  params: Record<string, unknown>;
}

/**
 * Pedido(s) que aplicam a proposta, na ordem: `section` →
 * `config.section_set`, `provider` → `config.provider_upsert`,
 * `policy` → `config.policy_set`, `project` → `project.add` e, com
 * `activate`, também `project.use` em seguida (lista de dois pedidos).
 */
export function proposalRequest(proposal: AssistantProposal): ProposalRequest | ProposalRequest[] {
  switch (proposal.kind) {
    case 'section':
      return {
        method: 'config.section_set',
        params: { section: proposal.section, value: proposal.value },
      };
    case 'provider':
      return {
        method: 'config.provider_upsert',
        params: { provider: cleanProvider(proposal.provider) },
      };
    case 'policy':
      return {
        method: 'config.policy_set',
        params: { rules: proposal.rules },
      };
    case 'project': {
      const name = proposal.project.name.trim();
      const path = proposal.project.path.trim();
      const add: ProposalRequest = {
        method: 'project.add',
        params: name ? { name, path } : { path },
      };
      if (proposal.project.activate === true && name) {
        return [add, { method: 'project.use', params: { name } }];
      }
      return add;
    }
  }
}

/** Sempre uma lista, na ordem de aplicação (use quando não importa o caso). */
export function proposalRequests(proposal: AssistantProposal): ProposalRequest[] {
  const request = proposalRequest(proposal);
  return Array.isArray(request) ? request : [request];
}

/** Etiqueta curta do tipo, para o cabeçalho do cartão da proposta. */
export function proposalKindLabel(proposal: AssistantProposal): string {
  switch (proposal.kind) {
    case 'section':
      return `Seção · ${proposal.section}`;
    case 'provider':
      return 'Provedor';
    case 'project':
      return 'Projeto';
    case 'policy':
      return 'Política';
  }
}

export interface ProposalSummaryRow {
  key: string;
  value: string;
}

function summaryValue(value: unknown, fieldKey?: string): string {
  if (fieldKey !== undefined && isApiKeyField(fieldKey)) return apiKeyDisplayValue(value);
  if (value === null || value === undefined) return '—';
  if (typeof value === 'string') return value === '' ? '—' : value;
  if (typeof value === 'number') return value.toLocaleString('pt-BR');
  if (typeof value === 'boolean') return value ? 'sim' : 'não';
  if (Array.isArray(value)) return value.map((item) => summaryValue(item)).join(', ');
  return JSON.stringify(sanitizeForDisplay(value)) ?? String(value);
}

const SECTION_ROW_LABELS: Record<string, string> = {
  max_steps: 'passos',
  max_tokens_per_call: 'tokens/chamada',
  budget_tokens: 'orçamento',
  compact_at_tokens: 'compactar em',
  max_repeats: 'repetições',
  keep_after_compaction: 'manter após compactar',
  max_subagents: 'subagentes',
  subagent_max_steps: 'passos/subagente',
  workspace: 'workspace',
  approval_timeout_secs: 'timeout de aprovação',
  notify: 'notificações',
};

const PROVIDER_ROW_LABELS: Record<string, string> = {
  name: 'nome',
  kind: 'tipo',
  model: 'modelo',
  base_url: 'URL base',
  api_key: 'chave',
  models: 'modelos',
  title: 'título',
};

function ruleSummary(rule: Record<string, unknown>): string {
  const parts: string[] = [];
  for (const key of ['tool', 'contains', 'starts_with', 'path_prefix', 'domain', 'effect'] as const) {
    const value = rule[key];
    if (typeof value === 'string' && value.trim()) parts.push(value.trim());
  }
  const reason = rule.reason;
  if (typeof reason === 'string' && reason.trim()) parts.push(`motivo: ${reason.trim()}`);
  return parts.length > 0 ? parts.join(' · ') : 'regra sem critérios';
}

/**
 * Resumo legível da proposta (chave → valor, para a tela mostrar em mono):
 * a seção vira um par por campo do objeto (ou o valor escalar, ex.:
 * workspace), o provedor lista os campos presentes, o projeto nome/caminho
 * e a política uma linha por regra. `api_key` literal é mascarada com
 * `LITERAL_API_KEY_MARKER`; `secret://`/`env://` continuam visíveis.
 */
export function proposalSummary(proposal: AssistantProposal): ProposalSummaryRow[] {
  switch (proposal.kind) {
    case 'section': {
      if (isRecord(proposal.value)) {
        return Object.entries(proposal.value).map(([key, value]) => ({
          key: SECTION_ROW_LABELS[key] ?? key,
          value: summaryValue(value, key),
        }));
      }
      return [{ key: SECTION_ROW_LABELS[proposal.section] ?? proposal.section, value: summaryValue(proposal.value) }];
    }
    case 'provider': {
      const rows: ProposalSummaryRow[] = [];
      for (const key of ['name', 'kind', 'model', 'base_url', 'api_key', 'models'] as const) {
        const value = proposal.provider[key];
        if (value === undefined || value === null) continue;
        if (typeof value === 'string' && value.trim() === '') continue;
        if (Array.isArray(value) && value.length === 0) continue;
        rows.push({ key: PROVIDER_ROW_LABELS[key] ?? key, value: summaryValue(value, key) });
      }
      for (const [key, value] of Object.entries(proposal.provider)) {
        if (['name', 'kind', 'model', 'base_url', 'api_key', 'models'].includes(key)) continue;
        if (typeof value === 'string' && value.trim() === '') continue;
        rows.push({ key: PROVIDER_ROW_LABELS[key] ?? key, value: summaryValue(value, key) });
      }
      return rows;
    }
    case 'project': {
      const rows: ProposalSummaryRow[] = [
        { key: 'nome', value: proposal.project.name },
        { key: 'pasta', value: proposal.project.path },
      ];
      if (proposal.project.activate !== undefined) {
        rows.push({ key: 'ativar', value: proposal.project.activate ? 'sim' : 'não' });
      }
      return rows;
    }
    case 'policy': {
      if (proposal.rules.length === 0) return [{ key: 'regras', value: '0 — nenhuma regra' }];
      return proposal.rules.map((rule, index) => ({
        key: `regra ${index + 1}`,
        value: ruleSummary(rule),
      }));
    }
  }
}

/** Chave canônica para comparar objetos de config sem depender da ordem. */
function canonicalJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(',')}]`;
  if (isRecord(value)) {
    return `{${Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`)
      .join(',')}}`;
  }
  return JSON.stringify(value) ?? 'null';
}

/** Igualdade parcial: todo campo proposto existe e coincide no atual. */
function matchesCurrent(proposed: unknown, current: unknown): boolean {
  if (isRecord(proposed)) {
    if (!isRecord(current)) return false;
    return Object.keys(proposed).every((key) => matchesCurrent(proposed[key], current[key]));
  }
  return canonicalJson(proposed) === canonicalJson(current);
}

/**
 * Diz se a proposta já reflete a configuração atual (para não oferecer
 * "Aplicar" quando nada mudaria). Provedores ficam de fora: reaplicar pode
 * ser intencional para atualizar campos que a GUI não mostra.
 */
export function proposalIsNoop(proposal: AssistantProposal, rawConfig: unknown): boolean {
  const config = isRecord(rawConfig) ? rawConfig : {};
  switch (proposal.kind) {
    case 'section': {
      if (proposal.section === 'workspace') {
        const current = config.workspace_path ?? config.workspace ?? null;
        return canonicalJson(proposal.value) === canonicalJson(current);
      }
      return matchesCurrent(proposal.value, config[proposal.section]);
    }
    case 'project': {
      const projects = Array.isArray(config.projects) ? config.projects.filter(isRecord) : [];
      const match = projects.find(
        (project) =>
          project.path === proposal.project.path && project.name === proposal.project.name,
      );
      if (!match) return false;
      if (proposal.project.activate) {
        return config.active_project === match.name || match.active === true;
      }
      return true;
    }
    case 'policy': {
      const policy = isRecord(config.policy) ? config.policy : null;
      return canonicalJson(proposal.rules) === canonicalJson(policy?.rules);
    }
    case 'provider': {
      const providers = Array.isArray(config.providers) ? config.providers.filter(isRecord) : [];
      const match = providers.find((provider) => provider.name === proposal.provider.name);
      if (!match) return false;
      const proposed: Record<string, unknown> = { ...proposal.provider };
      // O config lê a referência como `api_key_ref`; a proposta usa `api_key`.
      if (typeof proposed.api_key === 'string') {
        proposed.api_key_ref = proposed.api_key;
        delete proposed.api_key;
      }
      return matchesCurrent(proposed, match);
    }
  }
}

// ----------------------------------------------------------------- parsing --
function parseQuestion(raw: unknown, index: number): AssistantQuestion | null {
  if (!isRecord(raw)) return null;
  const prompt = typeof raw.prompt === 'string' ? raw.prompt.trim() : '';
  if (!prompt) return null;
  const id = typeof raw.id === 'string' && raw.id.trim() ? raw.id.trim() : `q${index + 1}`;
  const kind: AssistantQuestionKind = raw.kind === 'choice' ? 'choice' : 'text';
  const options = Array.isArray(raw.options)
    ? raw.options
        .filter((option): option is string => typeof option === 'string')
        .map((option) => option.trim())
        .filter((option) => option !== '')
    : [];
  const placeholder = typeof raw.placeholder === 'string' ? raw.placeholder : '';
  return { id, prompt, kind, options, placeholder };
}

function parseProposal(raw: unknown, index: number): AssistantProposal | null {
  if (!isRecord(raw)) return null;
  const id =
    typeof raw.id === 'string' && raw.id.trim() ? raw.id.trim() : `p${index + 1}`;
  const summary = typeof raw.summary === 'string' ? raw.summary : '';
  switch (raw.kind) {
    case 'section': {
      const section = typeof raw.section === 'string' ? raw.section.trim() : '';
      if (!section || !('value' in raw)) return null;
      return { id, kind: 'section', section, value: raw.value, summary };
    }
    case 'provider': {
      if (!isRecord(raw.provider)) return null;
      const provider = cleanProvider(raw.provider as AssistantProvider);
      if (Object.keys(provider).length === 0) return null;
      return { id, kind: 'provider', provider: provider as AssistantProvider, summary };
    }
    case 'project': {
      if (!isRecord(raw.project)) return null;
      const name = typeof raw.project.name === 'string' ? raw.project.name.trim() : '';
      const path = typeof raw.project.path === 'string' ? raw.project.path.trim() : '';
      if (!name || !path) return null;
      return {
        id,
        kind: 'project',
        project: { name, path, activate: raw.project.activate === true },
        summary,
      };
    }
    case 'policy': {
      if (!Array.isArray(raw.rules)) return null;
      const rules = raw.rules.filter(isRecord);
      return { id, kind: 'policy', rules, summary };
    }
    default:
      return null;
  }
}

/**
 * Valida a resposta de `setup.chat`: exige objeto com `reply` em texto;
 * `questions`/`proposals` inválidas são descartadas uma a uma e
 * `warnings` ausente vale lista vazia. Forma fora disso é erro — a tela
 * mostra a bolha de erro com "Tentar de novo" em vez de montar cartões
 * com dados inventados.
 */
export function parseAssistantReply(raw: unknown): AssistantReply {
  if (!isRecord(raw)) {
    throw new Error('resposta do assistente inválida: esperado um objeto');
  }
  if (typeof raw.reply !== 'string') {
    throw new Error('resposta do assistente inválida: campo "reply" ausente');
  }
  const questions = Array.isArray(raw.questions)
    ? raw.questions
        .map((item, index) => parseQuestion(item, index))
        .filter((item): item is AssistantQuestion => item !== null)
    : [];
  const proposals = Array.isArray(raw.proposals)
    ? raw.proposals
        .map((item, index) => parseProposal(item, index))
        .filter((item): item is AssistantProposal => item !== null)
    : [];
  const warnings = Array.isArray(raw.warnings)
    ? raw.warnings
        .map((item) => (typeof item === 'string' ? item : summaryValue(item)))
        .filter((item) => item !== '' && item !== '—')
    : [];
  return {
    reply: raw.reply,
    questions,
    proposals,
    done: raw.done === true,
    warnings,
    model: typeof raw.model === 'string' ? raw.model : '',
  };
}

// ----------------------------------------------- configuração atual (painel) --

export interface CurrentProvider {
  name: string;
  kind: string;
  model: string;
}

export interface CurrentProject {
  name: string;
  path: string;
  active: boolean;
}

export interface CurrentLimits {
  max_steps: number | null;
  max_tokens_per_call: number | null;
  budget_tokens: number | null;
  compact_at_tokens: number | null;
  max_subagents: number | null;
  subagent_max_steps: number | null;
}

export interface CurrentConfigSummary {
  providers: CurrentProvider[];
  workspace: string;
  limits: CurrentLimits;
  projects: CurrentProject[];
  activeProject: string | null;
  policyRulesCount: number;
  hasPolicyRules: boolean;
}

function numberOrNull(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function stringOrEmpty(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

/**
 * Resumo do `config.get` para o painel "Configuração atual": tolera
 * campos ausentes (daemon antigo) sem inventar valores — o que não veio
 * aparece como vazio/`null` e a tela mostra "—".
 */
export function summarizeCurrentConfig(raw: unknown): CurrentConfigSummary {
  const config = isRecord(raw) ? raw : {};
  const providers = Array.isArray(config.providers)
    ? config.providers.filter(isRecord).map((provider) => ({
        name: stringOrEmpty(provider.name),
        kind: stringOrEmpty(provider.kind),
        model: stringOrEmpty(provider.model),
      }))
    : [];
  const limitsRecord = isRecord(config.limits) ? config.limits : {};
  const activeProject =
    typeof config.active_project === 'string' && config.active_project
      ? config.active_project
      : null;
  const projects = Array.isArray(config.projects)
    ? config.projects
        .filter(isRecord)
        .map((project) => {
          const name = stringOrEmpty(project.name);
          return {
            name,
            path: stringOrEmpty(project.path),
            active: project.active === true || (activeProject !== null && name === activeProject),
          };
        })
        .filter((project) => project.name !== '' || project.path !== '')
    : [];
  const policy = isRecord(config.policy) ? config.policy : null;
  const rules = policy && Array.isArray(policy.rules) ? policy.rules : null;
  return {
    providers,
    workspace:
      stringOrEmpty(config.workspace_path).trim() || stringOrEmpty(config.workspace).trim(),
    limits: {
      max_steps: numberOrNull(limitsRecord.max_steps),
      max_tokens_per_call: numberOrNull(limitsRecord.max_tokens_per_call),
      budget_tokens: numberOrNull(limitsRecord.budget_tokens),
      compact_at_tokens: numberOrNull(limitsRecord.compact_at_tokens),
      max_subagents: numberOrNull(limitsRecord.max_subagents),
      subagent_max_steps: numberOrNull(limitsRecord.subagent_max_steps),
    },
    projects,
    activeProject,
    policyRulesCount: rules ? rules.length : 0,
    hasPolicyRules: rules !== null,
  };
}

export type ChecklistId = 'provider' | 'workspace' | 'limits' | 'project' | 'policy';

export interface ConfigChecklistItem {
  id: ChecklistId;
  label: string;
  ok: boolean;
  detail: string;
}

/**
 * Checklist do painel: provedor presente, workspace efetivo, limites
 * fortes (os seis campos presentes e positivos — inclui os subagentes,
 * que definem o teto novo), ao menos um projeto e a lista de regras de
 * política lida (zero regras é válido: vale a política padrão).
 */
export function configChecklist(raw: unknown): ConfigChecklistItem[] {
  const summary = summarizeCurrentConfig(raw);
  const { limits } = summary;
  const strongLimits =
    limits.max_steps !== null &&
    limits.max_steps > 0 &&
    limits.max_tokens_per_call !== null &&
    limits.max_tokens_per_call > 0 &&
    limits.budget_tokens !== null &&
    limits.budget_tokens > 0 &&
    limits.compact_at_tokens !== null &&
    limits.compact_at_tokens > 0 &&
    limits.max_subagents !== null &&
    limits.max_subagents > 0 &&
    limits.subagent_max_steps !== null &&
    limits.subagent_max_steps > 0;
  const ruleWord = summary.policyRulesCount === 1 ? 'regra' : 'regras';
  return [
    {
      id: 'provider',
      label: 'Provedor configurado',
      ok: summary.providers.length > 0,
      detail:
        summary.providers.length > 0
          ? summary.providers.map((p) => p.name || '?').join(', ')
          : 'nenhum provedor',
    },
    {
      id: 'workspace',
      label: 'Workspace definido',
      ok: summary.workspace !== '',
      detail: summary.workspace || 'workspace não definido',
    },
    {
      id: 'limits',
      label: 'Limites fortes',
      ok: strongLimits,
      detail: strongLimits
        ? 'passos, tokens, orçamento e subagentes definidos'
        : 'faltam campos de limites',
    },
    {
      id: 'project',
      label: 'Projeto criado',
      ok: summary.projects.length > 0,
      detail:
        summary.projects.length > 0
          ? `${summary.projects.length} ${summary.projects.length === 1 ? 'projeto' : 'projetos'}`
          : 'nenhum projeto',
    },
    {
      id: 'policy',
      label: 'Política lida',
      ok: summary.hasPolicyRules,
      detail: summary.hasPolicyRules
        ? `${summary.policyRulesCount} ${ruleWord}`
        : 'política não lida',
    },
  ];
}
