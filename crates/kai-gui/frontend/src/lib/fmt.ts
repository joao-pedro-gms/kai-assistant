// Formatação de textos curtos para a interface (pt-BR).
// Porte dos formatadores que viviam em `src/fmt.rs` da GUI antiga.

/** "2026-12-09T10:04:05Z" → "10:04"; entrada inesperada volta como veio. */
export function hhmm(ts: string): string {
  const t = ts.split('T')[1];
  const hm = t?.slice(0, 5);
  return hm && /^[\x00-\x7F]{5}$/.test(hm) ? hm : ts;
}

/** "2026-12-09T10:04:05Z" → "09/12 10:04". */
export function dayTime(ts: string): string {
  const [d, t] = ts.split('T');
  const hm = t?.slice(0, 5);
  if (d && d.length === 10 && /^[\x00-\x7F]+$/.test(d) && hm && /^[\x00-\x7F]{5}$/.test(hm)) {
    return `${d.slice(8, 10)}/${d.slice(5, 7)} ${hm}`;
  }
  return ts;
}

/** Primeiros `n` caracteres (não bytes), com reticências. */
export function short(s: string, n: number): string {
  const chars = [...s];
  if (chars.length <= n) return s;
  return `${chars.slice(0, Math.max(0, n - 1)).join('')}…`;
}

/** 1234 → "1,2 mil"; 999 → "999". */
export function count(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${(n / 1000).toFixed(1).replace('.', ',')} mil`;
  return `${(n / 1_000_000).toFixed(1).replace('.', ',')} mi`;
}

/** Segundos → "2 h 5 min", "45 s". */
export function duration(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  if (s < 86_400) return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
  return `${Math.floor(s / 86_400)} d ${Math.floor((s % 86_400) / 3600)} h`;
}

/** 12480 → "12.480 tok". */
export function formatTokens(n: number): string {
  const grouped = new Intl.NumberFormat('pt-BR', { maximumFractionDigits: 0 }).format(n);
  return `${grouped} tok`;
}

/** 0.42 → "R$ 0,42". */
export function formatCost(value: number): string {
  return new Intl.NumberFormat('pt-BR', { style: 'currency', currency: 'BRL' }).format(value);
}

/** 1536 → "1,5 KB". */
export function formatBytes(n: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'] as const;
  let value = Math.max(0, n);
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  if (unit === 0) return `${Math.round(value)} B`;
  return `${value.toFixed(1).replace('.', ',')} ${units[unit]}`;
}
