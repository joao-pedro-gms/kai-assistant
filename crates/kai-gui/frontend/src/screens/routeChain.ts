// Cadeias de roteamento como lista estruturada: pares provedor+modelo,
// parse/serialização puros e montagem do valor de `config.section_set`.
// Aceita os formatos que o daemon já devolveu e o texto antigo por linha:
//   - objetos `{provider, model}` (formato atual de `config.get`);
//   - textos `"provedor/modelo"` (o modelo pode conter `/` — corte no 1º).
// `serializeChain` produz a forma textual canônica `["provedor/modelo", …]`
// (round-trip com `parseChain`); na gravação, o valor volta aos objetos
// `{provider, model}` que o `RoutingCfg` do daemon exige (`check_strict`).

export interface RouteEntry {
  provider: string;
  model: string;
}

export type ParseChainResult =
  | { ok: true; targets: RouteEntry[] }
  | { ok: false; error: string };

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/** "provedor/modelo" → par (corte no primeiro `/`; o resto é o modelo). */
function parsePair(text: string): RouteEntry | null {
  const slash = text.indexOf('/');
  if (slash < 0) return null;
  const provider = text.slice(0, slash).trim();
  const model = text.slice(slash + 1).trim();
  return provider && model ? { provider, model } : null;
}

function entryError(index: number): string {
  return `Entrada inválida (${index + 1}) — use provedor/modelo.`;
}

/**
 * Valor atual da cadeia → pares provedor+modelo, na ordem. Aceita array de
 * objetos ou de textos, texto por linha e vazio/`null`. Qualquer entrada sem
 * provedor ou sem modelo é erro (nada é descartado em silêncio).
 */
export function parseChain(value: unknown): ParseChainResult {
  if (value == null) return { ok: true, targets: [] };

  if (typeof value === 'string') {
    const out: RouteEntry[] = [];
    const lines = value.split('\n');
    for (let index = 0; index < lines.length; index += 1) {
      const line = lines[index].trim();
      if (!line) continue;
      const pair = parsePair(line);
      if (!pair) {
        return { ok: false, error: `Linha inválida (${index + 1}) — use provedor/modelo.` };
      }
      out.push(pair);
    }
    return { ok: true, targets: out };
  }

  if (!Array.isArray(value)) return { ok: false, error: 'Cadeia inválida — use provedor/modelo.' };

  const out: RouteEntry[] = [];
  for (let index = 0; index < value.length; index += 1) {
    const item = value[index];
    if (typeof item === 'string') {
      const line = item.trim();
      if (!line) continue;
      const pair = parsePair(line);
      if (!pair) return { ok: false, error: entryError(index) };
      out.push(pair);
      continue;
    }
    if (isRecord(item)) {
      const provider = typeof item.provider === 'string' ? item.provider.trim() : '';
      const model = typeof item.model === 'string' ? item.model.trim() : '';
      if (!provider || !model) return { ok: false, error: entryError(index) };
      out.push({ provider, model });
      continue;
    }
    return { ok: false, error: entryError(index) };
  }
  return { ok: true, targets: out };
}

/**
 * Pares → `["provedor/modelo", …]`, aparados e na ordem. Linhas totalmente
 * vazias (rota recém-adicionada e não preenchida) são omitidas; linha pela
 * metade é erro de `validateChain`, não desta função.
 */
export function serializeChain(entries: readonly RouteEntry[]): string[] {
  const out: string[] = [];
  for (const entry of entries) {
    const provider = entry.provider.trim();
    const model = entry.model.trim();
    if (!provider && !model) continue;
    out.push(`${provider}/${model}`);
  }
  return out;
}

/**
 * Erro de validação da cadeia editada (vazio = válida). Linha vazia não
 * conta; linha com só provedor ou só modelo não pode ser salva pela metade.
 */
export function validateChain(entries: readonly RouteEntry[], label: string): string {
  for (let index = 0; index < entries.length; index += 1) {
    const provider = entries[index].provider.trim();
    const model = entries[index].model.trim();
    if (!provider && !model) continue;
    if (!provider || !model) {
      return `${label}: rota ${index + 1} incompleta — escolha o provedor e o modelo.`;
    }
  }
  return '';
}

export interface RoutingValueFromChains {
  default: RouteEntry[];
  local_only: RouteEntry[];
  rules: unknown;
  decision: unknown;
}

export type BuildRoutingFromChainsResult =
  | { ok: true; value: RoutingValueFromChains }
  | { ok: false; error: string };

/**
 * Monta o valor de `config.section_set {section: "routing"}` a partir das
 * cadeias estruturadas, preservando `rules`/`decision` como vieram do
 * `config.get` carregado. A serialização textual (`serializeChain`) é
 * reaproveitada e convertida de volta aos pares do daemon.
 */
export function buildRoutingValueFromChains(
  loadedRouting: unknown,
  defaultEntries: readonly RouteEntry[],
  localEntries: readonly RouteEntry[],
): BuildRoutingFromChainsResult {
  const defaultError = validateChain(defaultEntries, 'Cadeia padrão');
  if (defaultError) return { ok: false, error: defaultError };
  const localError = validateChain(localEntries, 'Cadeia somente local');
  if (localError) return { ok: false, error: localError };

  const fromText = (serialized: string[]): RouteEntry[] => {
    const parsed = parseChain(serialized);
    return parsed.ok ? parsed.targets : [];
  };

  const loaded = isRecord(loadedRouting) ? loadedRouting : {};
  return {
    ok: true,
    value: {
      default: fromText(serializeChain(defaultEntries)),
      local_only: fromText(serializeChain(localEntries)),
      rules: 'rules' in loaded ? loaded.rules : [],
      decision: 'decision' in loaded ? loaded.decision : null,
    },
  };
}
