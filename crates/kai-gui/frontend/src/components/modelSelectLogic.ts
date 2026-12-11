// Lógica pura do seletor de modelos (`provider.models`): parse da resposta,
// rótulo das opções, chave do cache em memória e seleção do valor — sem React
// nem ponte, para testar sem renderizar (o projeto não usa Testing Library).

export interface ProviderModelInfo {
  id: string;
  name: string;
  context_length: number | null;
  input_modalities: string[];
  output_modalities: string[];
  price_prompt: number | null;
  price_completion: number | null;
}

export type ProviderModelsSource = 'api' | 'config' | 'none';

/** Resposta de `provider.models` (contrato do daemon). */
export interface ProviderModelsResult {
  provider: string;
  kind: string;
  models: ProviderModelInfo[];
  source: ProviderModelsSource;
  /** Aviso curto do daemon (ex.: lista indisponível); vazio quando não há. */
  warning: string;
}

/** TTL do cache em memória do seletor: 5 minutos por provedor|modalidade. */
export const MODEL_CACHE_TTL_MS = 5 * 60 * 1000;

/** Valor sentinela da opção "Outro modelo…" do `<select>`. */
export const CUSTOM_MODEL_VALUE = '__custom__';

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function strList(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === 'string' && item !== '')
    : [];
}

/** Número finito positivo (aceita também texto numérico); senão `null`. */
function positiveNumber(value: unknown): number | null {
  const num =
    typeof value === 'number'
      ? value
      : typeof value === 'string' && value.trim()
        ? Number(value)
        : NaN;
  return Number.isFinite(num) && num > 0 ? Math.floor(num) : null;
}

function nullablePrice(value: unknown): number | null {
  const num =
    typeof value === 'number'
      ? value
      : typeof value === 'string' && value.trim()
        ? Number(value)
        : NaN;
  return Number.isFinite(num) && num >= 0 ? num : null;
}

/**
 * Resposta crua de `provider.models` → resultado tipado, ou `null` quando a
 * forma não é a esperada. Itens sem `id` são descartados; `source` ausente
 * vale `api` quando há modelos e `none` quando não há.
 */
export function parseProviderModels(raw: unknown): ProviderModelsResult | null {
  if (!isRecord(raw) || !Array.isArray(raw.models)) return null;
  const models: ProviderModelInfo[] = [];
  for (const item of raw.models) {
    if (!isRecord(item)) continue;
    const id = typeof item.id === 'string' ? item.id.trim() : '';
    if (!id) continue;
    const name = typeof item.name === 'string' && item.name.trim() ? item.name.trim() : id;
    models.push({
      id,
      name,
      context_length: positiveNumber(item.context_length),
      input_modalities: strList(item.input_modalities),
      output_modalities: strList(item.output_modalities),
      price_prompt: nullablePrice(item.price_prompt),
      price_completion: nullablePrice(item.price_completion),
    });
  }
  const declared = typeof raw.source === 'string' ? raw.source.trim().toLowerCase() : '';
  const source: ProviderModelsSource =
    declared === 'api' || declared === 'config' || declared === 'none'
      ? declared
      : models.length > 0
        ? 'api'
        : 'none';
  return {
    provider: typeof raw.provider === 'string' ? raw.provider : '',
    kind: typeof raw.kind === 'string' ? raw.kind : '',
    models,
    source,
    warning: typeof raw.warning === 'string' ? raw.warning.trim() : '',
  };
}

/** Há lista utilizável? `source: "none"` e lista vazia caem para o manual. */
export function hasUsableModels(result: ProviderModelsResult | null): boolean {
  return !!result && result.source !== 'none' && result.models.length > 0;
}

/** Chave do cache em memória: uma entrada por provedor|modalidade. */
export function modelCacheKey(provider: string, modality?: string): string {
  return `${provider.trim()}|${(modality ?? '').trim()}`;
}

/** A entrada do cache ainda vale no instante `now`? */
export function isCacheFresh(expiresAt: number, now: number): boolean {
  return expiresAt > now;
}

/** Contexto legível: 128000 → "128k", 1000000 → "1M", 1500000 → "1.5M". */
export function formatContextLength(contextLength: number | null | undefined): string {
  if (contextLength == null || !Number.isFinite(contextLength) || contextLength <= 0) return '';
  if (contextLength >= 1_000_000) {
    const millions = contextLength / 1_000_000;
    const text = Number.isInteger(millions) ? String(millions) : millions.toFixed(1);
    return `${text}M`;
  }
  if (contextLength >= 1_000) return `${Math.round(contextLength / 1_000)}k`;
  return `${Math.floor(contextLength)}`;
}

/** Rótulo da opção: `id · contexto — nome` (nome omitido quando igual ao id). */
export function modelOptionLabel(model: Pick<ProviderModelInfo, 'id' | 'name' | 'context_length'>): string {
  const context = formatContextLength(model.context_length);
  const base = context ? `${model.id} · ${context}` : model.id;
  return model.name && model.name !== model.id ? `${base} — ${model.name}` : base;
}

/** Filtra a lista pela busca digitada (id e nome, sem distinguir caixa). */
export function filterModels(
  models: readonly ProviderModelInfo[],
  query: string,
): ProviderModelInfo[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...models];
  return models.filter(
    (model) =>
      model.id.toLowerCase().includes(needle) || model.name.toLowerCase().includes(needle),
  );
}

/**
 * Valor exibido no `<select>`: o id quando vem da lista; o sentinela
 * `__custom__` quando o valor atual é manual (não veio da API); vazio quando
 * nada foi escolhido.
 */
export function resolveSelectValue(
  models: readonly ProviderModelInfo[],
  value: string,
): string {
  const current = value.trim();
  if (!current) return '';
  return models.some((model) => model.id === current) ? current : CUSTOM_MODEL_VALUE;
}
