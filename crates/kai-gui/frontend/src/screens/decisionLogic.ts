// Modelo de decisão do roteamento: o daemon pergunta a um modelo
// `decisions` (OpenRouter Decisions, p.ex. Jev) qual rota e qual esforço de
// raciocínio usar. Este módulo é a forma editável do bloco `routing.decision`
// no `config.get`, com parse/serialização puros e validação antes de salvar.

import {
  buildRoutingValueFromChains,
  parseChain,
  serializeChain,
  type BuildRoutingFromChainsResult,
  type RouteEntry,
} from './routeChain';

export const REASONING_EFFORT_OPTIONS = [
  { value: 'none', label: 'Sem raciocínio' },
  { value: 'minimal', label: 'Mínimo' },
  { value: 'low', label: 'Baixo' },
  { value: 'medium', label: 'Médio' },
  { value: 'high', label: 'Alto' },
  { value: 'xhigh', label: 'Muito alto' },
  { value: 'max', label: 'Máximo' },
] as const;

export const DEFAULT_EFFORTS = ['low', 'medium', 'high'] as const;

const EFFORT_VALUES = new Set<string>(REASONING_EFFORT_OPTIONS.map((option) => option.value));

export function effortLabel(value: string): string {
  return REASONING_EFFORT_OPTIONS.find((option) => option.value === value)?.label ?? value;
}

export interface DecisionRouteDraft {
  name: string;
  description: string;
  /** Vazio = usa o default do roteador. */
  effort: string;
  /** Guardas estáticas preservadas do config (não editadas nesta tela). */
  guards: Record<string, unknown>;
  chain: RouteEntry[];
}

export interface DecisionDraft {
  enabled: boolean;
  provider: string;
  model: string;
  instructions: string;
  efforts: string[];
  defaultEffort: string;
  effortInstructions: string;
  minConfidence: string;
  cacheSecs: string;
  fallbackRoute: string;
  routes: DecisionRouteDraft[];
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function stringOr(value: unknown, fallback = ''): string {
  return typeof value === 'string' ? value : fallback;
}

function numberText(value: unknown, fallback: string): string {
  return typeof value === 'number' && Number.isFinite(value) ? String(value) : fallback;
}

function effortValues(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const out: string[] = [];
  for (const item of raw) {
    if (typeof item !== 'string') continue;
    const value = item.trim().toLowerCase();
    if (EFFORT_VALUES.has(value) && !out.includes(value)) out.push(value);
  }
  return out;
}

function parseRoute(raw: unknown): DecisionRouteDraft | null {
  if (!isRecord(raw)) return null;
  const name = stringOr(raw.name).trim();
  if (!name) return null;
  const parsed = parseChain(raw.chain);
  const guards: Record<string, unknown> = {};
  for (const key of [
    'task_type',
    'only_local',
    'needs_tools',
    'needs_vision',
    'needs_audio_input',
    'needs_image_output',
  ]) {
    if (key in raw && raw[key] !== null && raw[key] !== undefined) guards[key] = raw[key];
  }
  return {
    name,
    description: stringOr(raw.description),
    effort: stringOr(raw.effort).toLowerCase(),
    guards,
    chain: parsed.ok ? parsed.targets : [],
  };
}

/** `routing.decision` → rascunho editável; configs antigas viram "desligado". */
export function parseDecision(raw: unknown): DecisionDraft {
  const value = isRecord(raw) ? raw : {};
  const efforts = effortValues(value.efforts);
  const routes = Array.isArray(value.routes)
    ? value.routes.map(parseRoute).filter((route): route is DecisionRouteDraft => route !== null)
    : [];
  const fallback = stringOr(value.fallback_route).trim();
  // `efforts` ausente = config antiga (oferece o padrão); `efforts: []`
  // explícito desliga a pergunta de esforço e precisa continuar vazio.
  const effectiveEfforts = Array.isArray(value.efforts) ? efforts : [...DEFAULT_EFFORTS];
  const parsedDefault = stringOr(value.default_effort).toLowerCase();
  const defaultEffort = parsedDefault && effectiveEfforts.includes(parsedDefault)
    ? parsedDefault
    : effectiveEfforts.includes('medium')
      ? 'medium'
      : (effectiveEfforts[0] ?? '');
  return {
    enabled: value.enabled === true,
    provider: stringOr(value.provider),
    model: stringOr(value.model),
    instructions: stringOr(value.instructions),
    efforts: effectiveEfforts,
    defaultEffort,
    effortInstructions: stringOr(value.effort_instructions),
    minConfidence: numberText(value.min_confidence, '0'),
    cacheSecs: numberText(value.cache_secs, '300'),
    fallbackRoute: routes.some((route) => route.name === fallback) ? fallback : '',
    routes,
  };
}

export interface DecisionValue {
  enabled: boolean;
  provider: string;
  model: string;
  instructions: string;
  efforts: string[];
  default_effort: string | null;
  effort_instructions: string;
  min_confidence: number;
  cache_secs: number;
  fallback_route: string | null;
  routes: Record<string, unknown>[];
}

export type BuildDecisionResult =
  | { ok: true; value: DecisionValue }
  | { ok: false; error: string };

/**
 * Rascunho → objeto que o daemon aceita em `routing.decision`. Valida nomes,
 * esforços, cadeias e fallback; não inventa campos nem remove guardas.
 */
export function buildDecisionValue(draft: DecisionDraft): BuildDecisionResult {
  const provider = draft.provider.trim();
  const model = draft.model.trim();
  if (draft.enabled && !model) {
    return { ok: false, error: 'Modelo de decisão: escolha o modelo (o provedor pode ser automático).' };
  }

  const efforts: string[] = [];
  for (const raw of draft.efforts) {
    const value = raw.trim().toLowerCase();
    if (!EFFORT_VALUES.has(value)) {
      return { ok: false, error: `Esforço desconhecido: “${raw}”.` };
    }
    if (!efforts.includes(value)) efforts.push(value);
  }
  const defaultEffort = draft.defaultEffort.trim().toLowerCase();
  if (defaultEffort && !EFFORT_VALUES.has(defaultEffort)) {
    return { ok: false, error: `Esforço padrão desconhecido: “${draft.defaultEffort}”.` };
  }
  if (defaultEffort && efforts.length > 0 && !efforts.includes(defaultEffort)) {
    return { ok: false, error: 'O esforço padrão precisa estar entre os esforços oferecidos.' };
  }

  const confidence = Number(draft.minConfidence);
  if (!Number.isFinite(confidence) || confidence < 0 || confidence > 1) {
    return { ok: false, error: 'Confiança mínima deve estar entre 0 e 1.' };
  }
  const cache = Number(draft.cacheSecs);
  if (!Number.isInteger(cache) || cache < 0 || cache > 86_400) {
    return { ok: false, error: 'Cache deve ser um inteiro entre 0 e 86400 segundos.' };
  }

  if (draft.enabled && draft.routes.length === 0) {
    return { ok: false, error: 'Adicione ao menos uma rota para o modelo de decisão.' };
  }

  const names = new Set<string>();
  const routes: Record<string, unknown>[] = [];
  for (let index = 0; index < draft.routes.length; index += 1) {
    const route = draft.routes[index];
    const name = route.name.trim();
    if (!name) return { ok: false, error: `Rota ${index + 1}: informe o nome.` };
    if (names.has(name)) return { ok: false, error: `Nome de rota duplicado: “${name}”.` };
    names.add(name);
    const effort = route.effort.trim().toLowerCase();
    if (effort && !EFFORT_VALUES.has(effort)) {
      return { ok: false, error: `Rota “${name}”: esforço desconhecido “${route.effort}”.` };
    }
    const parsed = parseChain(serializeChain(route.chain));
    if (!parsed.ok) return { ok: false, error: `Rota “${name}”: ${parsed.error}` };
    const serialized: Record<string, unknown> = {
      name,
      description: route.description.trim(),
      chain: parsed.targets,
      ...route.guards,
    };
    if (effort) serialized.effort = effort;
    routes.push(serialized);
  }

  const fallback = draft.fallbackRoute.trim();
  if (fallback && !names.has(fallback)) {
    return { ok: false, error: 'A rota de fallback precisa existir entre as rotas.' };
  }

  return {
    ok: true,
    value: {
      enabled: draft.enabled,
      provider,
      model,
      instructions: draft.instructions.trim(),
      efforts,
      default_effort: defaultEffort || null,
      effort_instructions: draft.effortInstructions.trim(),
      min_confidence: confidence,
      cache_secs: cache,
      fallback_route: fallback || null,
      routes,
    },
  };
}

/** Igual ao builder das cadeias, mas troca o `decision` preservado pelo editado. */
export function buildRoutingValueWithDecision(
  loadedRouting: unknown,
  defaultEntries: readonly RouteEntry[],
  localEntries: readonly RouteEntry[],
  decision: unknown,
): BuildRoutingFromChainsResult {
  const base = buildRoutingValueFromChains(loadedRouting, defaultEntries, localEntries);
  if (!base.ok) return base;
  return {
    ok: true,
    value: { ...base.value, decision },
  };
}

export function decisionIsEmpty(draft: DecisionDraft): boolean {
  return (
    !draft.enabled &&
    draft.provider.trim() === '' &&
    draft.model.trim() === '' &&
    draft.routes.length === 0
  );
}
