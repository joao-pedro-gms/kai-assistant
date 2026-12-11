// Sessões: tipos do protocolo e operações puras da tela de Sessões
// (filtro local, ordenação, formatação e parâmetros de `session.*`).
// Porte do comportamento de `src/screens/sessions.rs` da GUI antiga:
// filtro por título/pasta/id sobre a lista já carregada, detalhes via
// `session.get` sem `after_event`, renomear e criar pelo daemon.

/** Linha de `session.list` / sessão de `session.get` (SessionInfo). */
export interface SessionInfo {
  id: string;
  title: string;
  cwd: string;
  profile: string;
  controller: string;
  summary: string;
  created_at: string;
  updated_at: string;
  turn_count: number;
}

export interface TurnInfo {
  role: string;
  content: string;
  created_at: string;
}

export interface PendingApprovalInfo {
  tool: string;
  summary: string;
  created_at: string;
  state?: string;
}

export interface RecentActionInfo {
  tool: string;
  summary: string;
  decision?: string;
  status?: string;
  run_id?: string;
  created_at: string;
}

/** Resposta de `session.get { session_id }` (sem `after_event`). */
export interface SessionDetail {
  session: SessionInfo;
  turns: TurnInfo[];
  pending_approvals: PendingApprovalInfo[];
  recent_actions: RecentActionInfo[];
}

/** Chamada RPC injetável: mesma assinatura de `bridge.rpc`. */
export type RpcFn = (method: string, params: unknown) => Promise<unknown>;

/** Chave do estado compartilhado com a tela de conversa (fase 2). */
export const SELECTED_SESSION_KEY = 'kai-gui:open-session';

let memorySelectedSessionId: string | null = null;

/** Guarda a sessão a abrir na Conversa (sessionStorage, com reserva em memória). */
export function saveSelectedSessionId(id: string): void {
  memorySelectedSessionId = id;
  try {
    sessionStorage.setItem(SELECTED_SESSION_KEY, id);
  } catch {
    // Sem sessionStorage (testes em node): vale a reserva em memória.
  }
}

/** Sessão escolhida para abrir na Conversa, ou `null` se nenhuma. */
export function readSelectedSessionId(): string | null {
  try {
    return sessionStorage.getItem(SELECTED_SESSION_KEY) ?? memorySelectedSessionId;
  } catch {
    return memorySelectedSessionId;
  }
}

function fold(text: string): string {
  return text
    .normalize('NFD')
    .replace(/\p{M}/gu, '')
    .toLowerCase();
}

/** Filtro local por título, pasta (cwd) ou id, sem acentos nem maiúsculas. */
export function filterSessions(sessions: readonly SessionInfo[], query: string): SessionInfo[] {
  const q = fold(query.trim());
  if (!q) return [...sessions];
  return sessions.filter(
    (s) =>
      fold(s.title).includes(q) || fold(s.cwd).includes(q) || fold(s.id).includes(q),
  );
}

function timeKey(ts: string): number {
  const parsed = Date.parse(ts);
  return Number.isNaN(parsed) ? 0 : parsed;
}

/** Mais recentes primeiro (`updated_at` desc); empate mantém a ordem recebida. */
export function sortSessionsByUpdatedDesc(sessions: readonly SessionInfo[]): SessionInfo[] {
  return [...sessions]
    .map((session, index) => ({ session, index }))
    .sort((a, b) => {
      const byTime = timeKey(b.session.updated_at) - timeKey(a.session.updated_at);
      if (byTime !== 0) return byTime;
      const byText = b.session.updated_at.localeCompare(a.session.updated_at);
      return byText !== 0 ? byText : a.index - b.index;
    })
    .map(({ session }) => session);
}

/** Lista filtrada e ordenada para exibição. */
export function visibleSessions(
  sessions: readonly SessionInfo[],
  query: string,
): SessionInfo[] {
  return sortSessionsByUpdatedDesc(filterSessions(sessions, query));
}

/**
 * "2026-12-10T09:41:00Z" → "10/12/2026 09:41" (pt-BR, sem deslocar o fuso).
 * Entrada inesperada volta como veio, como em `fmt.day_time`.
 */
export function formatDateTimePtBr(ts: string): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/.exec(ts);
  if (match) {
    const [, year, month, day, hour, minute] = match;
    return `${day}/${month}/${year} ${hour}:${minute}`;
  }
  const parsed = Date.parse(ts);
  if (!Number.isNaN(parsed)) {
    return new Intl.DateTimeFormat('pt-BR', {
      day: '2-digit',
      month: '2-digit',
      year: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    }).format(new Date(parsed));
  }
  return ts;
}

/** Id curto para a linha: até 12 caracteres, com reticências se maior. */
export function shortSessionId(id: string): string {
  return id.length > 12 ? `${id.slice(0, 12)}…` : id;
}

/** "1 turno" / "4 turnos" (0 turnos no plural, como na tela antiga). */
export function turnCountLabel(n: number): string {
  return n === 1 ? '1 turno' : `${n} turnos`;
}

/** Quem fala num turno da prévia: você, kAI ou o papel como veio. */
export function turnWho(role: string): string {
  if (role === 'user') return 'Você';
  if (role === 'assistant') return 'kAI';
  return role;
}

/** Parâmetros de `session.rename { session_id, title }`. */
export function renameSessionParams(sessionId: string, title: string): {
  session_id: string;
  title: string;
} {
  return { session_id: sessionId, title: title.trim() };
}

/** Renomeia pelo daemon; título vazio é recusado antes da chamada. */
export async function renameSession(
  rpc: RpcFn,
  sessionId: string,
  title: string,
): Promise<void> {
  const trimmed = title.trim();
  if (!sessionId) throw new Error('sessão não selecionada');
  if (!trimmed) throw new Error('Digite o novo título antes de renomear.');
  await rpc('session.rename', renameSessionParams(sessionId, trimmed));
}

/** Parâmetros de `session.create { title: "nova conversa" }`. */
export function createSessionParams(): { title: string } {
  return { title: 'nova conversa' };
}

/** Cria a sessão padrão pelo daemon e devolve a resposta (com o id novo). */
export async function createSession(rpc: RpcFn): Promise<unknown> {
  return rpc('session.create', createSessionParams());
}

/** Parâmetros de `session.get { session_id }` — sem `after_event`. */
export function sessionGetParams(sessionId: string): { session_id: string } {
  return { session_id: sessionId };
}

/** Carrega o detalhe de uma sessão (resumo, perfil, cwd e turnos). */
export async function getSession(rpc: RpcFn, sessionId: string): Promise<SessionDetail> {
  const value = (await rpc('session.get', sessionGetParams(sessionId))) as Partial<SessionDetail> &
    Record<string, unknown>;
  return {
    session: value.session as SessionInfo,
    turns: Array.isArray(value.turns) ? (value.turns as TurnInfo[]) : [],
    pending_approvals: Array.isArray(value.pending_approvals)
      ? (value.pending_approvals as PendingApprovalInfo[])
      : [],
    recent_actions: Array.isArray(value.recent_actions)
      ? (value.recent_actions as RecentActionInfo[])
      : [],
  };
}

/** Id de uma resposta de criação, nos formatos `{ id }` ou `SessionInfo`. */
export function createdSessionId(result: unknown): string | null {
  if (result && typeof result === 'object') {
    const id = (result as { id?: unknown }).id;
    if (typeof id === 'string' && id) return id;
  }
  return null;
}
