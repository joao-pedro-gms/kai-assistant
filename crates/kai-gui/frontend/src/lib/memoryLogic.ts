// Lógica pura da memória: limite da busca, rótulo via/score (porte de
// `via_label` da GUI antiga) e parse/deduplicação dos hits de
// `memory.search`. A tela (`Memory.tsx`) faz o I/O.

export const MEMORY_LIMIT_MIN = 1;
export const MEMORY_LIMIT_MAX = 50;
export const MEMORY_LIMIT_DEFAULT = 10;

/** Limite de resultados: inteiro entre 1 e 50; entrada inválida volta ao padrão. */
export function clampLimit(value: unknown): number {
  const parsed =
    typeof value === 'number'
      ? value
      : typeof value === 'string' && value.trim() !== ''
        ? Number(value)
        : Number.NaN;
  if (!Number.isFinite(parsed)) return MEMORY_LIMIT_DEFAULT;
  return Math.min(MEMORY_LIMIT_MAX, Math.max(MEMORY_LIMIT_MIN, Math.trunc(parsed)));
}

export interface MemoryHit {
  path: string;
  heading: string;
  /** `caminho › seção` quando há seção; caminho sozinho caso contrário. */
  origin: string;
  snippet: string;
  via: string;
  viaLabel: string;
  score: number | null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/** "embedding+fts" com nota 0,8123 → "semântica · 0,81" (porte de `via_label`). */
export function viaLabel(hit: { via?: unknown; score?: unknown }): string {
  const via = typeof hit.via === 'string' ? hit.via : '';
  let base: string;
  switch (via) {
    case 'fts5':
    case '':
      base = 'texto';
      break;
    case 'embedding+fts':
      base = 'semântica';
      break;
    case 'rerank':
      base = 'reordenada';
      break;
    default:
      base = via;
      break;
  }
  return typeof hit.score === 'number'
    ? `${base} · ${hit.score.toFixed(2).replace('.', ',')}`
    : base;
}

/**
 * Hits de `memory.search` (`[{path, heading?, snippet, score?, via}]`),
 * deduplicados por caminho+seção+trecho — a primeira ocorrência (a melhor
 * ranqueada) vence.
 */
export function parseMemoryHits(raw: unknown): MemoryHit[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: MemoryHit[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const path = typeof item.path === 'string' ? item.path : '';
    if (!path) continue;
    const heading = typeof item.heading === 'string' ? item.heading : '';
    const snippet = typeof item.snippet === 'string' ? item.snippet.trim() : '';
    const key = `${path} ${heading} ${snippet}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const via = typeof item.via === 'string' ? item.via : '';
    const score = typeof item.score === 'number' ? item.score : null;
    out.push({
      path,
      heading,
      origin: heading ? `${path} › ${heading}` : path,
      snippet,
      via,
      viaLabel: viaLabel({ via, score: score ?? undefined }),
      score,
    });
  }
  return out;
}

export function hitSummary(count: number): string {
  if (count === 0) return 'Nenhum resultado.';
  if (count === 1) return '1 resultado.';
  return `${count} resultados.`;
}
