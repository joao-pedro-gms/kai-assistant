// Jobs agendados: conversão do intervalo digitado, parâmetros de `job.add`
// e textos de estado de cada job. Porte de `src/screens/jobs.rs` da GUI
// antiga (Slint), com a unidade "dias" a mais — o antigo tinha s/min/h.
// O daemon grava todo job com o perfil "job" e ignora outro perfil, então a
// tela não oferece escolha de perfil (idem à GUI antiga).

import { dayTime, duration } from './fmt';

/** Linha de `job.list` (espelha `JobInfo` em kai-protocol). */
export interface JobInfo {
  id: string;
  name: string;
  session_id: string;
  interval_secs: number;
  prompt: string;
  profile: string;
  next_run_at: number;
  enabled: boolean;
  last_run?: string;
  last_attempt_at?: string;
  last_attempt_status?: string;
  last_attempt_error?: string;
}

/** Linha de `session.list` (o suficiente para o seletor de sessão). */
export interface SessionInfo {
  id: string;
  title: string;
}

export const INTERVAL_UNITS = [
  { id: 's', label: 'Segundos', mult: 1 },
  { id: 'min', label: 'Minutos', mult: 60 },
  { id: 'h', label: 'Horas', mult: 3600 },
  { id: 'd', label: 'Dias', mult: 86400 },
] as const;

export type IntervalUnitId = (typeof INTERVAL_UNITS)[number]['id'];

/** Padrão da GUI antiga: "1" hora. */
export const DEFAULT_INTERVAL_UNIT: IntervalUnitId = 'h';

/** Mínimo que o daemon aceita, em segundos. */
export const MIN_INTERVAL_SECS = 5;

export type IntervalResult =
  | { ok: true; secs: number }
  | { ok: false; error: string };

const NOT_A_NUMBER = 'Use um número inteiro. O intervalo mínimo é de 5 segundos.';
const TOO_BIG = 'O intervalo é grande demais. Use um valor menor.';
const TOO_SMALL = 'O intervalo mínimo é de 5 segundos.';

/**
 * Converte o intervalo digitado em segundos (mínimo do daemon: 5 s).
 * Aceita sinal explícito como o `parse::<i64>` antigo; rejeita frações,
 * texto e valores que estouram a faixa de inteiros seguros do JS
 * (o equivalente ao `checked_mul` do Rust).
 */
export function intervalToSecs(text: string, unitId: string): IntervalResult {
  const trimmed = text.trim();
  if (!/^[+-]?\d+$/.test(trimmed)) {
    return { ok: false, error: NOT_A_NUMBER };
  }
  const unit = INTERVAL_UNITS.find((u) => u.id === unitId) ?? INTERVAL_UNITS[0];
  const secs = BigInt(trimmed) * BigInt(unit.mult);
  if (secs > BigInt(Number.MAX_SAFE_INTEGER)) {
    return { ok: false, error: TOO_BIG };
  }
  if (secs < BigInt(MIN_INTERVAL_SECS)) {
    return { ok: false, error: TOO_SMALL };
  }
  return { ok: true, secs: Number(secs) };
}

export interface JobFormValues {
  name: string;
  prompt: string;
  intervalText: string;
  unitId: string;
  /** '' = nenhuma sessão (nova sessão automática a cada execução). */
  sessionId: string;
}

export interface JobAddParams {
  name: string;
  interval_secs: number;
  prompt: string;
  session_id?: string;
}

export type JobParamsResult =
  | { ok: true; params: JobAddParams }
  | { ok: false; error: string; intervalError?: string };

/**
 * Monta os parâmetros de `job.add` a partir do formulário.
 * Nome e prompt são obrigatórios (aparados); `session_id` só entra quando
 * uma sessão existente foi escolhida. Erro de intervalo vai separado, para
 * aparecer no próprio campo, como na GUI antiga.
 */
export function buildJobParams(form: JobFormValues): JobParamsResult {
  const name = form.name.trim();
  if (!name) {
    return { ok: false, error: 'Dê um nome ao job.' };
  }
  const prompt = form.prompt.trim();
  if (!prompt) {
    return { ok: false, error: 'Escreva o prompt que o job vai executar.' };
  }
  const interval = intervalToSecs(form.intervalText, form.unitId);
  if (!interval.ok) {
    return { ok: false, error: '', intervalError: interval.error };
  }
  const params: JobAddParams = { name, interval_secs: interval.secs, prompt };
  const sessionId = form.sessionId.trim();
  if (sessionId) {
    params.session_id = sessionId;
  }
  return { ok: true, params };
}

/** Segundos atuais, para comparar com `next_run_at` (epoch do daemon). */
export function nowSecs(): number {
  return Math.floor(Date.now() / 1000);
}

/** "a cada 1 h 0 min" — o intervalo do job formatado. */
export function jobIntervalLabel(job: Pick<JobInfo, 'interval_secs'>): string {
  return `a cada ${duration(Math.max(0, Math.floor(job.interval_secs)))}`;
}

/** Próxima execução de um job habilitado ("em X", "agendada para agora"…). */
export function jobNextLabel(
  job: Pick<JobInfo, 'enabled' | 'next_run_at'>,
  now: number,
): string {
  if (!job.enabled) {
    return 'não executa mais';
  }
  if (job.next_run_at <= now) {
    return 'Próxima tentativa: agendada para agora';
  }
  return `Próxima tentativa em ${duration(job.next_run_at - now)}`;
}

/** Último início informado pelo daemon, ou a ausência dele. */
export function jobLastLabel(job: Pick<JobInfo, 'last_run'>): string {
  const last = job.last_run ?? '';
  if (!last) {
    return 'Nenhum início registrado';
  }
  return `Último início informado: ${dayTime(last)}`;
}

/**
 * Última tentativa de iniciar o job. Status desconhecido (inclusive os de
 * daemons novos, como "ok") não gera linha — mesmo corte da GUI antiga.
 */
export function jobAttemptLabel(
  job: Pick<JobInfo, 'last_attempt_at' | 'last_attempt_status'>,
): string {
  const status = job.last_attempt_status ?? '';
  const label =
    status === 'attempting'
      ? 'tentando iniciar'
      : status === 'started'
        ? 'iniciada'
        : status === 'failed'
          ? 'falha ao iniciar'
          : '';
  if (!label) {
    return '';
  }
  const at = job.last_attempt_at ?? '';
  return at
    ? `Última tentativa: ${dayTime(at)} · ${label}`
    : `Última tentativa: ${label}`;
}

/** Sessão vinculada: título quando conhecido, senão o id; '' se não houver. */
export function jobSessionLabel(
  job: Pick<JobInfo, 'session_id'>,
  sessions: readonly SessionInfo[],
): string {
  const id = job.session_id ?? '';
  if (!id) {
    return 'sem sessão vinculada (nova sessão automática)';
  }
  const found = sessions.find((s) => s.id === id);
  return found ? `sessão “${found.title || found.id}”` : `sessão ${id}`;
}
