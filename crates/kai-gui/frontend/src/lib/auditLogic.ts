// Lógica pura da auditoria: limite de `audit.list`, filtro local por texto
// (qualquer campo serializado) e por tipo (`decision`), paginação de 50 e as
// linhas exibidas. A tela (`Audit.tsx`) faz o I/O; o daemon só aceita
// `limit` — o resto acontece aqui sobre o que veio (mais recente primeiro).

import { dayTime, short } from './fmt';

export const AUDIT_PAGE_SIZE = 50;
export const AUDIT_LIMIT_DEFAULT = 200;
export const AUDIT_LIMIT_MIN = 1;
export const AUDIT_LIMIT_MAX = 1000;
export const ALL_KINDS = 'Todos os tipos';

export type AuditRecord = Record<string, unknown>;

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/** Texto de um valor JSON para exibição (string sem aspas) — porte de `fmt::text`. */
export function valueText(value: unknown): string {
  if (value === null || value === undefined) return '';
  if (typeof value === 'string') return value;
  return JSON.stringify(value) ?? '';
}

/** Detalhe compacto em uma linha: texto vai como está; objeto vira JSON. */
export function compactDetail(detail: unknown): string {
  if (detail === null || detail === undefined) return '';
  if (typeof detail === 'string') return detail;
  return JSON.stringify(detail) ?? '';
}

export type ParseAuditLimitResult =
  | { ok: true; limit: number }
  | { ok: false; error: string };

/** Campo "Limite (1–1000)": vazio vale o padrão; fora da faixa recusa sem chamar. */
export function parseAuditLimit(raw: string): ParseAuditLimitResult {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: true, limit: AUDIT_LIMIT_DEFAULT };
  const parsed = Number(trimmed);
  if (!Number.isInteger(parsed) || parsed < AUDIT_LIMIT_MIN || parsed > AUDIT_LIMIT_MAX) {
    return { ok: false, error: 'O limite deve ser um número de 1 a 1000.' };
  }
  return { ok: true, limit: parsed };
}

/** Tipo do registro: o daemon grava `decision` (aceitamos o alias `kind`). */
export function recordKind(record: AuditRecord): string {
  const decision = record.decision;
  if (typeof decision === 'string' && decision) return decision;
  const kind = record.kind;
  return typeof kind === 'string' ? kind : '';
}

/** Tipos distintos dos registros, em ordem alfabética (sem o "Todos"). */
export function distinctKinds(records: readonly AuditRecord[]): string[] {
  const kinds = new Set<string>();
  for (const record of records) {
    const kind = recordKind(record);
    if (kind) kinds.add(kind);
  }
  return [...kinds].sort();
}

/** Texto pesquisável: o registro serializado inteiro, em minúsculas. */
export function recordHaystack(record: AuditRecord): string {
  return JSON.stringify(record).toLowerCase();
}

/** Filtro local: tipo exato (quando não é "todos") e texto em qualquer campo. */
export function filterAudit(
  records: readonly AuditRecord[],
  query: string,
  kind: string,
): AuditRecord[] {
  const needle = query.trim().toLowerCase();
  const wanted = kind === ALL_KINDS || kind === '' ? null : kind;
  return records.filter(
    (record) =>
      (wanted === null || recordKind(record) === wanted) &&
      (!needle || recordHaystack(record).includes(needle)),
  );
}

export function pageCount(total: number): number {
  return Math.max(1, Math.ceil(total / AUDIT_PAGE_SIZE));
}

export function clampPage(page: number, total: number): number {
  return Math.min(Math.max(0, page), pageCount(total) - 1);
}

export function pageSlice<T>(items: readonly T[], page: number): T[] {
  const safe = clampPage(page, items.length);
  return items.slice(safe * AUDIT_PAGE_SIZE, safe * AUDIT_PAGE_SIZE + AUDIT_PAGE_SIZE);
}

export interface AuditRowView {
  tsLabel: string;
  actor: string;
  kind: string;
  actionId: string;
  /** Ferramenta quando o detalhe a nomeia (`detail.tool`). */
  tool: string;
  summary: string;
}

/** Linha da lista: horário, ator, tipo, ação/ferramenta e resumo curto. */
export function auditRow(record: AuditRecord): AuditRowView {
  const detail = record.detail;
  const detailRecord = isRecord(detail) ? detail : null;
  const tool = detailRecord && typeof detailRecord.tool === 'string' ? detailRecord.tool : '';
  const detailSummary =
    detailRecord && typeof detailRecord.summary === 'string' ? detailRecord.summary : '';
  return {
    tsLabel: dayTime(typeof record.ts === 'string' ? record.ts : ''),
    actor: valueText(record.actor),
    kind: recordKind(record),
    actionId: valueText(record.action_id),
    tool,
    summary: short(detailSummary || compactDetail(detail), 160),
  };
}

export function auditSummary(total: number, shown: number, limit: number): string {
  return shown === total
    ? `${total} registro(s) carregados (limite ${limit})`
    : `${shown} de ${total} registro(s) carregados (limite ${limit})`;
}
