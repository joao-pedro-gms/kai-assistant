// Configurações: tipos e operações puras da tela (regras da política,
// mesclagem de seções e parâmetros de `config.*`).
// Porte de `src/screens/settings.rs` da GUI antiga: a GUI nunca grava o
// arquivo — monta o pedido, o daemon valida/grava/audita e devolve avisos
// e `restart_required`, que mostramos ao usuário.

import type { RpcFn } from './sessions';

/** Seções que o editor avançado aceita (workspace tem formulário próprio). */
export const ADVANCED_SECTIONS = [
  'limits',
  'media',
  'memory',
  'token_opt',
  'daemon',
  'routing',
] as const;

export type AdvancedSection = (typeof ADVANCED_SECTIONS)[number];

export type PolicyEffect = 'allow' | 'ask' | 'deny';

/** Regra da política como o daemon a guarda (`config.policy.rules[]`). */
export interface PolicyRule {
  tool?: string;
  contains?: string;
  starts_with?: string;
  path_prefix?: string;
  domain?: string;
  effect: string;
  reason?: string;
}

/** Campos do formulário "nova regra" (todos texto, efeito incluso). */
export interface RuleDraft {
  tool: string;
  contains: string;
  starts_with: string;
  path_prefix: string;
  domain: string;
  effect: string;
  reason: string;
}

export const EMPTY_RULE_DRAFT: RuleDraft = {
  tool: '',
  contains: '',
  starts_with: '',
  path_prefix: '',
  domain: '',
  effect: 'ask',
  reason: '',
};

/** Critérios de uma regra, na ordem de exibição (rótulo vazio = só o valor). */
export const MATCHER_FIELDS = [
  ['tool', ''],
  ['contains', 'contém'],
  ['starts_with', 'começa com'],
  ['path_prefix', 'caminho em'],
  ['domain', 'domínio'],
] as const;

type MatcherKey = (typeof MATCHER_FIELDS)[number][0];

/** Resposta de `config.get` (subconjunto usado pela tela). */
export interface DaemonConfig {
  path?: string | null;
  workspace?: string;
  workspace_path?: string;
  policy?: { rules?: unknown[] };
  daemon?: Record<string, unknown>;
  limits?: Record<string, unknown>;
  [section: string]: unknown;
}

/** Objeto de uma seção da configuração (ou `{}` se ausente/não-objeto). */
export function sectionObject(
  config: DaemonConfig | null,
  section: string,
): Record<string, unknown> {
  const value = config?.[section];
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

/** Número de uma seção como texto do campo, ou "" se ausente/não finito. */
export function sectionNumberText(section: Record<string, unknown>, key: string): string {
  const value = section[key];
  return typeof value === 'number' && Number.isFinite(value) ? String(value) : '';
}

/** Regras salvas vindas de `config.get`, como objetos planos. */
export function policyRules(config: DaemonConfig | null): PolicyRule[] {
  const rules = config?.policy?.rules;
  if (!Array.isArray(rules)) return [];
  return rules.filter(
    (rule): rule is PolicyRule => !!rule && typeof rule === 'object' && !Array.isArray(rule),
  );
}

function trimmed(value: string | undefined): string {
  return (value ?? '').trim();
}

/** Serializa uma regra: apara textos, omite vazios e normaliza o efeito. */
export function serializeRule(rule: PolicyRule): Record<string, string> {
  const out: Record<string, string> = {};
  for (const key of ['tool', 'contains', 'starts_with', 'path_prefix', 'domain'] as const) {
    const value = trimmed(rule[key]);
    if (value) out[key] = value;
  }
  out.effect = trimmed(rule.effect).toLowerCase();
  const reason = trimmed(rule.reason);
  if (reason) out.reason = reason;
  return out;
}

/** Serializa o rascunho inteiro para `config.policy_set { rules }`. */
export function serializeRules(rules: readonly PolicyRule[]): Record<string, string>[] {
  return rules.map(serializeRule);
}

export type RuleValidation =
  | { ok: true; rule: PolicyRule }
  | { ok: false; error: string };

/**
 * Valida o formulário de nova regra e o converte em regra serializada:
 * efeito válido e ao menos um critério (ferramenta ou um dos matchers) —
 * "permitir" sem critério liberaria tudo, e a tela exige critério sempre.
 */
export function buildRule(draft: RuleDraft): RuleValidation {
  const effect = trimmed(draft.effect).toLowerCase();
  if (effect !== 'allow' && effect !== 'ask' && effect !== 'deny') {
    return { ok: false, error: 'Efeito inválido: use permitir, perguntar ou negar.' };
  }
  const matcherValues = {
    tool: trimmed(draft.tool),
    contains: trimmed(draft.contains),
    starts_with: trimmed(draft.starts_with),
    path_prefix: trimmed(draft.path_prefix),
    domain: trimmed(draft.domain),
  };
  const hasMatcher = Object.values(matcherValues).some(Boolean);
  if (!hasMatcher) {
    return {
      ok: false,
      error:
        'Uma regra precisa de ao menos um critério (ferramenta, contém, começa com, caminho ou domínio).',
    };
  }
  const rule: PolicyRule = { effect };
  if (matcherValues.tool) rule.tool = matcherValues.tool;
  if (matcherValues.contains) rule.contains = matcherValues.contains;
  if (matcherValues.starts_with) rule.starts_with = matcherValues.starts_with;
  if (matcherValues.path_prefix) rule.path_prefix = matcherValues.path_prefix;
  if (matcherValues.domain) rule.domain = matcherValues.domain;
  const reason = trimmed(draft.reason);
  if (reason) rule.reason = reason;
  return { ok: true, rule };
}

/** Texto dos critérios de uma regra, como na tela antiga. */
export function matchersText(rule: PolicyRule): string {
  const parts: string[] = [];
  for (const [key, label] of MATCHER_FIELDS) {
    const value = trimmed(rule[key as MatcherKey]);
    if (!value) continue;
    parts.push(label ? `${label} “${value}”` : value);
  }
  return parts.length > 0 ? parts.join(' · ') : 'qualquer ação';
}

/** Move a regra `index` de `delta` (-1 sobe, +1 desce); limites não movem. */
export function moveRule(
  rules: readonly PolicyRule[],
  index: number,
  delta: -1 | 1,
): PolicyRule[] {
  const target = index + delta;
  if (index < 0 || index >= rules.length || target < 0 || target >= rules.length) {
    return [...rules];
  }
  const next = [...rules];
  const [moved] = next.splice(index, 1);
  next.splice(target, 0, moved);
  return next;
}

/** Remove a regra `index` (índice fora do alcance devolve cópia igual). */
export function removeRuleAt(rules: readonly PolicyRule[], index: number): PolicyRule[] {
  if (index < 0 || index >= rules.length) return [...rules];
  return rules.filter((_, i) => i !== index);
}

/** Rascunho diverge do salvo? (base do selo "alterações não salvas"). */
export function rulesDirty(
  draft: readonly PolicyRule[],
  saved: readonly PolicyRule[],
): boolean {
  return JSON.stringify(serializeRules(draft)) !== JSON.stringify(serializeRules(saved));
}

/**
 * Inteiro não negativo de um campo, com mensagem legível. Aceita ponto,
 * sublinhado e espaços como separadores ("24_000", "1.000"), como a tela
 * antiga aceitava antes de chamar o daemon.
 */
export function parseNonNegativeInt(label: string, text: string): number {
  const cleaned = text.trim().replace(/[._\s]/g, '');
  if (!/^\d+$/.test(cleaned)) {
    throw new Error(`${label}: informe um número inteiro (recebido “${text.trim()}”)`);
  }
  const value = Number(cleaned);
  if (!Number.isSafeInteger(value)) {
    throw new Error(`${label}: informe um número inteiro (recebido “${text.trim()}”)`);
  }
  return value;
}

/** Mescla campos sobre a seção atual, preservando o que a tela não edita. */
export function mergeSection(
  current: Record<string, unknown> | undefined,
  patch: Record<string, unknown>,
): Record<string, unknown> {
  return { ...(current ?? {}), ...patch };
}

/** Seção `daemon` pronta para gravar: sem `socket`, com timeout e aviso. */
export function buildDaemonSectionValue(
  current: Record<string, unknown> | undefined,
  approvalTimeoutText: string,
  notify: boolean,
): Record<string, unknown> {
  const merged = mergeSection(current, {
    approval_timeout_secs: parseNonNegativeInt(
      'Tempo limite de aprovação',
      approvalTimeoutText,
    ),
    notify,
  });
  // O socket nunca muda por aqui (o daemon preservaria o do arquivo).
  delete merged.socket;
  return merged;
}

export interface LimitsFields {
  max_steps: string;
  max_tokens_per_call: string;
  budget_tokens: string;
  compact_at_tokens: string;
  max_subagents: string;
  subagent_max_steps: string;
}

/** Seção `limits` pronta para gravar, preservando os demais campos. */
export function buildLimitsSectionValue(
  current: Record<string, unknown> | undefined,
  fields: LimitsFields,
): Record<string, unknown> {
  const patch: Record<string, unknown> = {
    max_steps: parseNonNegativeInt('Máximo de passos', fields.max_steps),
    max_tokens_per_call: parseNonNegativeInt(
      'Tokens por chamada',
      fields.max_tokens_per_call,
    ),
    budget_tokens: parseNonNegativeInt('Orçamento de tokens', fields.budget_tokens),
    compact_at_tokens: parseNonNegativeInt(
      'Compactar a partir de',
      fields.compact_at_tokens,
    ),
  };
  // Campos novos dos limites fortes: só entram quando o formulário os
  // conhece (objetos antigos sem as chaves não ganham nem perdem nada).
  if (fields.max_subagents !== undefined) {
    patch.max_subagents = parseNonNegativeInt('Máx. subagentes', fields.max_subagents);
  }
  if (fields.subagent_max_steps !== undefined) {
    patch.subagent_max_steps = parseNonNegativeInt(
      'Passos por subagente',
      fields.subagent_max_steps,
    );
  }
  return mergeSection(current, patch);
}

export type LimitsPresetId = 'economico' | 'equilibrado' | 'poderoso';

export interface LimitsPresetValues {
  max_steps: number;
  max_tokens_per_call: number;
  budget_tokens: number;
  compact_at_tokens: number;
  max_subagents: number;
  subagent_max_steps: number;
}

export interface LimitsPreset {
  id: LimitsPresetId;
  label: string;
  values: LimitsPresetValues;
}

/** Presets de potência do agente (botões segmentados em Configurações). */
export const LIMITS_PRESETS: readonly LimitsPreset[] = [
  {
    id: 'economico',
    label: 'Econômico',
    values: {
      max_steps: 16,
      max_tokens_per_call: 4096,
      budget_tokens: 200_000,
      compact_at_tokens: 24_000,
      max_subagents: 2,
      subagent_max_steps: 12,
    },
  },
  {
    id: 'equilibrado',
    label: 'Equilibrado',
    values: {
      max_steps: 32,
      max_tokens_per_call: 8192,
      budget_tokens: 1_000_000,
      compact_at_tokens: 48_000,
      max_subagents: 4,
      subagent_max_steps: 20,
    },
  },
  {
    id: 'poderoso',
    label: 'Poderoso',
    values: {
      max_steps: 64,
      max_tokens_per_call: 8192,
      budget_tokens: 4_000_000,
      compact_at_tokens: 64_000,
      max_subagents: 6,
      subagent_max_steps: 32,
    },
  },
];

const LIMITS_KEYS = [
  'max_steps',
  'max_tokens_per_call',
  'budget_tokens',
  'compact_at_tokens',
  'max_subagents',
  'subagent_max_steps',
] as const;

/** Valores de um preset como texto de formulário, prontos para os campos. */
export function limitsFieldsFromPreset(
  preset: LimitsPreset | LimitsPresetId,
): LimitsFields {
  const found =
    typeof preset === 'string'
      ? LIMITS_PRESETS.find((candidate) => candidate.id === preset)
      : preset;
  if (!found) throw new Error(`Preset de limites desconhecido: ${String(preset)}`);
  const fields = {} as LimitsFields;
  for (const key of LIMITS_KEYS) fields[key] = String(found.values[key]);
  return fields;
}

/**
 * Preset que os campos atuais representam, ou `null` ("Personalizado"):
 * comparação numérica dos seis limites, tolerando separadores e vazios.
 */
export function matchingPreset(fields: Partial<LimitsFields>): LimitsPresetId | null {
  const parsed = {} as Record<(typeof LIMITS_KEYS)[number], number>;
  for (const key of LIMITS_KEYS) {
    const text = fields[key];
    if (text === undefined || text.trim() === '') return null;
    try {
      parsed[key] = parseNonNegativeInt(key, text);
    } catch {
      return null;
    }
  }
  for (const preset of LIMITS_PRESETS) {
    if (LIMITS_KEYS.every((key) => parsed[key] === preset.values[key])) return preset.id;
  }
  return null;
}

/**
 * Valor de `config.section_set { section: "workspace", value }`: o daemon
 * aceita um caminho (texto) ou `null` — a mesma forma que a tela antiga
 * enviava (`json!(texto)` / `Value::Null`), não um objeto `{ cwd }`.
 */
export function workspaceSectionValue(cwd: string): string | null {
  const text = cwd.trim();
  return text ? text : null;
}

/** Parâmetros de `config.section_set { section, value }`. */
export function sectionSetParams(
  section: string,
  value: unknown,
): { section: string; value: unknown } {
  return { section, value };
}

/** Parâmetros de `config.policy_set { rules }` (rascunho serializado). */
export function policySetParams(rules: readonly PolicyRule[]): { rules: Record<string, string>[] } {
  return { rules: serializeRules(rules) };
}

/** Argumentos do exemplo de prévia: vazio vira `{}`, senão JSON-objeto. */
export function parsePreviewArgs(text: string): Record<string, unknown> {
  const raw = text.trim();
  if (!raw) return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    throw new Error(`Argumentos: JSON inválido (${error instanceof Error ? error.message : String(error)}).`);
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error('Argumentos: o JSON precisa ser um objeto.');
  }
  return parsed as Record<string, unknown>;
}

/**
 * Parâmetros de `config.policy_preview { tool, args, rules }`: além de
 * ferramenta e argumentos, leva o rascunho — a prévia classifica com as
 * regras ainda não salvas, como na tela antiga. O daemon aceita `rules`
 * opcional; sem ele, valeria só a política do arquivo.
 */
export function policyPreviewParams(
  tool: string,
  args: Record<string, unknown>,
  rules: readonly PolicyRule[],
): { tool: string; args: Record<string, unknown>; rules: Record<string, string>[] } {
  return { tool: tool.trim(), args, rules: serializeRules(rules) };
}

/** Pré-visualiza um exemplo chamando o daemon. */
export async function previewPolicy(
  rpc: RpcFn,
  tool: string,
  args: Record<string, unknown>,
  rules: readonly PolicyRule[],
): Promise<PolicyPreviewResult> {
  const result = (await rpc(
    'config.policy_preview',
    policyPreviewParams(tool, args, rules),
  )) as Partial<PolicyPreviewResult> & Record<string, unknown>;
  return {
    verdict: typeof result.verdict === 'string' ? result.verdict : '',
    reason: typeof result.reason === 'string' ? result.reason : '',
    summary: typeof result.summary === 'string' ? result.summary : '',
  };
}

export interface PolicyPreviewResult {
  verdict: string;
  reason: string;
  summary: string;
}

/** Rótulo e tom do veredito: Permitir/Ask... `allow` verde, `deny` erro. */
export function verdictInfo(verdict: string): {
  label: string;
  badge: string;
  tone: 'acid' | 'warn' | 'bad';
} {
  switch (verdict) {
    case 'allow':
      return { label: 'Permitir', badge: 'Allow', tone: 'acid' };
    case 'deny':
      return { label: 'Negar', badge: 'Deny', tone: 'bad' };
    default:
      return { label: 'Perguntar', badge: 'Ask', tone: 'warn' };
  }
}

/** Linha de resultado da prévia: "Efeito: Perguntar — motivo (resumo)". */
export function formatPreviewResult(result: PolicyPreviewResult): string {
  let text = `Efeito: ${verdictInfo(result.verdict).label}`;
  if (result.reason) text += ` — ${result.reason}`;
  if (result.summary) text += ` (${result.summary})`;
  return text;
}

/** JSON do editor avançado: precisa parsear e ser um objeto. */
export function parseSectionJson(
  section: string,
  text: string,
): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (error) {
    throw new Error(
      `${section}: JSON inválido (${error instanceof Error ? error.message : String(error)})`,
    );
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error(`${section}: o JSON precisa ser um objeto`);
  }
  return parsed as Record<string, unknown>;
}

function textList(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.map((item) =>
    typeof item === 'string' ? item : JSON.stringify(item) ?? String(item),
  );
}

export interface SavedNotice {
  level: 'success' | 'warning';
  message: string;
}

/**
 * Aviso de uma gravação bem-sucedida (`warnings`/`restart_required` do
 * daemon), com o mesmo texto da tela antiga.
 */
export function formatSavedNotice(
  section: string,
  result: unknown,
): SavedNotice {
  const record =
    result && typeof result === 'object' ? (result as Record<string, unknown>) : {};
  const warnings = textList(record.warnings);
  const restart = textList(record.restart_required);
  let message = section
    ? `Salvo e recarregado pelo daemon. Seção “${section}”.`
    : 'Salvo e recarregado pelo daemon.';
  if (warnings.length > 0) message += ` Avisos: ${warnings.join('; ')}.`;
  if (restart.length > 0) {
    message += ` Reinicie o daemon para aplicar: ${restart.join(', ')}.`;
  }
  return {
    level: warnings.length === 0 && restart.length === 0 ? 'success' : 'warning',
    message,
  };
}
