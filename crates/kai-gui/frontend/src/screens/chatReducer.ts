// Redução pura de eventos do chat: mensagens, streaming, tickets, tokens e
// envio pendente. Porte da lógica de `chat.rs` da GUI Slint antiga, sem
// React e sem I/O — a tela aplica o resultado e toca os efeitos sonoros.
//
// Invariantes (paridade com a GUI antiga):
// - evento de outra sessão ou com `seq <= cursor` é ignorado;
// - durante o carregamento do snapshot, eventos são bufferizados (até 256,
//   sem duplicar `seq`) e reprocessados depois;
// - evento terminal de run antigo (replay/duplicata) não reabre a UI;
// - o envio só é confirmado por `session.send`/`run.started`/snapshot com o
//   mesmo `request_id`; erro incerto ("Entrega incerta: ") não limpa o
//   rascunho nem finge sucesso.

import type { InboundEvent } from '../lib/bridge';
import { short } from '../lib/fmt';
import type { ApprovalInfo, SessionInfo, SessionSnapshot } from '../lib/protocol';

export type ChatRole = 'user' | 'assistant' | 'action' | 'result' | 'error' | 'notice' | 'approval';

export interface ChatMessage {
  id: string;
  role: ChatRole;
  text: string;
  /** Carimbo ISO do turno/evento (`created_at`/`ts`); a tela formata. */
  ts: string;
  streaming?: boolean;
  tool?: string;
  summary?: string;
  isError?: boolean;
  /** Mensagem otimista aguardando confirmação do daemon. */
  optimistic?: boolean;
  /** Otimista rejeitada definitivamente: fica visível, marcada como erro. */
  failed?: boolean;
}

export interface Attachment {
  path: string;
  kind: string;
}

export interface PendingSubmission {
  id: string;
  prompt: string;
  draft: string;
  attachments: Attachment[];
  /** Mensagem do assistente cujo widget disparou o envio (se houver). */
  choiceMessageId: string | null;
  uncertain: boolean;
}

export interface ChatUiState {
  sessions: SessionInfo[];
  session: SessionInfo | null;
  messages: ChatMessage[];
  busy: boolean;
  runId: string | null;
  tokensIn: number;
  tokensOut: number;
  attachments: Attachment[];
  draft: string;
  cursor: number;
  loading: boolean;
  creating: boolean;
  targetId: string | null;
  pending: PendingSubmission | null;
  runStatus: string;
  cancelling: boolean;
  modelLabel: string;
  routeLabel: string;
  error: string;
  buffered: InboundEvent[];
  terminalRuns: string[];
  answeredIds: string[];
}

export type ChatEffect = { type: 'sound'; kind: 'approval' | 'done' | 'error' };

export interface ReducerResult {
  state: ChatUiState;
  effects: ChatEffect[];
  confirmed: boolean;
}

export const UNCERTAIN_PREFIX = 'Entrega incerta: ';

export const PENDING_CREATING = 'Criando a conversa antes de enviar…';
export const PENDING_SENDING = 'Enviando…';
export const PENDING_UNCERTAIN =
  'Entrega incerta: a conexão caiu antes da confirmação. Verifique a conversa antes de reenviar.';

export function initialChatState(): ChatUiState {
  return {
    sessions: [],
    session: null,
    messages: [],
    busy: false,
    runId: null,
    tokensIn: 0,
    tokensOut: 0,
    attachments: [],
    draft: '',
    cursor: 0,
    loading: false,
    creating: false,
    targetId: null,
    pending: null,
    runStatus: '',
    cancelling: false,
    modelLabel: '',
    routeLabel: '',
    error: '',
    buffered: [],
    terminalRuns: [],
    answeredIds: [],
  };
}

/** Envio em voo (criando, enviando ou aguardando confirmação) bloqueia novo envio. */
export function isBlocked(state: ChatUiState): boolean {
  return state.loading || state.creating || state.pending !== null;
}

/** Erros de entrega incerta do transporte Tauri (`bridge.rs`). */
export function isUncertainError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error);
  return message.startsWith(UNCERTAIN_PREFIX);
}

/** Tipo do anexo pela extensão, ou `null` se não for imagem/áudio aceito. */
export function attachmentKind(path: string): 'image' | 'audio' | null {
  const idx = path.lastIndexOf('.');
  const ext = (idx === -1 ? '' : path.slice(idx + 1)).toLowerCase();
  if (['png', 'jpg', 'jpeg', 'webp', 'gif'].includes(ext)) return 'image';
  if (['mp3', 'wav', 'ogg', 'flac', 'm4a', 'webm'].includes(ext)) return 'audio';
  return null;
}

export function providerLabel(payload: Record<string, unknown>): string {
  return `${payloadString(payload, 'provider')} · ${payloadString(payload, 'model')}`;
}

export function routeLabel(payload: Record<string, unknown>): string {
  const effort = payloadString(payload, 'effort');
  return `rota: ${payloadString(payload, 'route')}${effort ? ` · esforço ${effort}` : ''}`;
}

export function routeDisplayLabel(label: string): string {
  if (!label.startsWith('rota: ')) return '';
  const rest = label.slice('rota: '.length);
  const [first = '', ...remaining] = rest.split(' · ');
  const name = first.trim().toLowerCase();
  if (name === '') return '';
  const display = name === 'rules' ? 'regras' : name;
  return `rota: ${display}${remaining.length > 0 ? ` · ${remaining.join(' · ')}` : ''}`;
}

export function statusLabel(status: string): string {
  switch (status) {
    case 'running':
      return 'Executando…';
    case 'cancelling':
      return 'Cancelando…';
    case 'cancelled':
      return 'Cancelado';
    default:
      return '';
  }
}

function payloadOf(event: InboundEvent): Record<string, unknown> {
  const payload = event.payload;
  return typeof payload === 'object' && payload !== null && !Array.isArray(payload)
    ? (payload as Record<string, unknown>)
    : {};
}

function payloadString(payload: Record<string, unknown>, key: string): string {
  const value = payload[key];
  return typeof value === 'string' ? value : '';
}

function payloadNumber(payload: Record<string, unknown>, key: string): number {
  const value = payload[key];
  return typeof value === 'number' && Number.isFinite(value) ? Math.max(0, Math.floor(value)) : 0;
}

function appendDelta(messages: ChatMessage[], text: string, ts: string, seq: number): ChatMessage[] {
  const last = messages[messages.length - 1];
  if (last?.role === 'assistant' && last.streaming) {
    const next = [...messages];
    next[next.length - 1] = { ...last, text: last.text + text };
    return next;
  }
  return [...messages, { id: `stream-${seq}`, role: 'assistant', text, ts, streaming: true }];
}

function stopStreaming(messages: ChatMessage[]): ChatMessage[] {
  const last = messages[messages.length - 1];
  if (!last?.streaming) return messages;
  const next = [...messages];
  next[next.length - 1] = { ...last, streaming: false };
  return next;
}

/** Confirma o envio pendente: limpa `pending` e trava o widget, se houver. */
export function confirmPending(state: ChatUiState): ReducerResult {
  const pending = state.pending;
  if (!pending) return { state, effects: [], confirmed: false };
  const optimisticId = `opt-${pending.id}`;
  const messages = state.messages.map((msg) =>
    msg.id === optimisticId ? { ...msg, optimistic: false } : msg,
  );
  const answeredIds =
    pending.choiceMessageId && !state.answeredIds.includes(pending.choiceMessageId)
      ? [...state.answeredIds, pending.choiceMessageId]
      : state.answeredIds;
  return {
    state: { ...state, pending: null, messages, answeredIds },
    effects: [],
    confirmed: true,
  };
}

/** Rejeição definitiva: o pendente sai, a mensagem otimista fica marcada. */
export function rejectPending(state: ChatUiState): ChatUiState {
  const pending = state.pending;
  if (!pending) return state;
  const optimisticId = `opt-${pending.id}`;
  return {
    ...state,
    pending: null,
    creating: false,
    messages: state.messages.map((msg) =>
      msg.id === optimisticId ? { ...msg, optimistic: false, failed: true } : msg,
    ),
  };
}

/** Entrega incerta: mantém o pendente (e o rascunho) até o usuário revisar. */
export function markUncertain(state: ChatUiState): ChatUiState {
  if (!state.pending || state.pending.uncertain) return state;
  return { ...state, pending: { ...state.pending, uncertain: true } };
}

export interface BeginSubmissionInput {
  id: string;
  prompt: string;
  draft: string;
  attachments: Attachment[];
  choiceMessageId: string | null;
}

/**
 * Registra um envio: pendente + mensagem otimista do usuário. Devolve `null`
 * quando o envio deve ser ignorado (vazio, ocupado ou bloqueado).
 */
export function beginSubmission(state: ChatUiState, input: BeginSubmissionInput): ChatUiState | null {
  const prompt = input.prompt.trim();
  if (prompt === '' || state.busy || isBlocked(state)) return null;
  const optimistic: ChatMessage = {
    id: `opt-${input.id}`,
    role: 'user',
    text: prompt,
    ts: new Date().toISOString(),
    optimistic: true,
  };
  return {
    ...state,
    error: '',
    pending: {
      id: input.id,
      prompt,
      draft: input.draft,
      attachments: input.attachments,
      choiceMessageId: input.choiceMessageId,
      uncertain: false,
    },
    messages: [...state.messages, optimistic],
  };
}

function submissionMatches(state: ChatUiState, payload: Record<string, unknown>): boolean {
  return state.pending !== null && payloadString(payload, 'request_id') === state.pending.id;
}

const noEffects: ChatEffect[] = [];

/** Aplica um evento do daemon à conversa atual (filtrando sessão e `seq`). */
export function applyChatEvent(state: ChatUiState, event: InboundEvent): ReducerResult {
  // Durante o snapshot, só bufferiza (até 256, sem `seq` duplicado).
  if (state.loading && state.targetId !== null) {
    if (state.buffered.length >= 256 || state.buffered.some((b) => b.seq === event.seq)) {
      return { state, effects: noEffects, confirmed: false };
    }
    return {
      state: { ...state, buffered: [...state.buffered, event] },
      effects: noEffects,
      confirmed: false,
    };
  }

  if (!state.session || event.session_id !== state.session.id || event.seq <= state.cursor) {
    return { state, effects: noEffects, confirmed: false };
  }

  let next: ChatUiState = { ...state, cursor: event.seq };
  const payload = payloadOf(event);
  const s = (key: string) => payloadString(payload, key);
  const activeRun = state.runId;
  const runPayloadId = s('run_id');
  const seenTerminal = runPayloadId !== '' && state.terminalRuns.includes(runPayloadId);
  const matched = submissionMatches(state, payload);
  const effects: ChatEffect[] = [];
  let confirmed = false;

  const push = (msg: ChatMessage) => {
    next = { ...next, messages: [...next.messages, msg] };
  };
  const maybeConfirm = () => {
    const result = confirmPending(next);
    next = result.state;
    confirmed = confirmed || result.confirmed;
  };

  switch (event.kind) {
    case 'run.started': {
      if (seenTerminal) break; // replay de run encerrada: não reabre
      next = { ...next, busy: true, runId: runPayloadId || null, runStatus: '', cancelling: false };
      const prompt = s('prompt');
      const lastIsUser = next.messages[next.messages.length - 1]?.role === 'user';
      if (prompt !== '' && !lastIsUser && !matched) {
        push({ id: `user-${event.seq}`, role: 'user', text: prompt, ts: event.ts });
      }
      if (matched) maybeConfirm();
      break;
    }
    case 'text.delta': {
      if (activeRun !== null && activeRun !== runPayloadId) break;
      next = {
        ...next,
        busy: true,
        messages: appendDelta(next.messages, s('text'), event.ts, event.seq),
      };
      break;
    }
    case 'tool.proposed': {
      const tool = s('tool');
      const summary = s('summary');
      push({
        id: `action-${event.seq}`,
        role: 'action',
        text: `${tool} — ${summary}`,
        ts: event.ts,
        tool,
        summary,
      });
      break;
    }
    case 'tool.result': {
      const isError = payload.is_error === true;
      push({
        id: `result-${event.seq}`,
        role: isError ? 'error' : 'result',
        text: short(s('output'), 1200),
        ts: event.ts,
        tool: s('tool') || undefined,
        isError,
      });
      break;
    }
    case 'approval.requested': {
      const tool = s('tool');
      const summary = s('summary');
      push({
        id: `approval-${event.seq}`,
        role: 'approval',
        text: `Aprovação necessária — ${tool}: ${summary}`,
        ts: event.ts,
        tool,
        summary,
      });
      effects.push({ type: 'sound', kind: 'approval' });
      break;
    }
    case 'notice': {
      push({
        id: `notice-${event.seq}`,
        role: s('level') === 'error' ? 'error' : 'notice',
        text: s('message'),
        ts: event.ts,
      });
      break;
    }
    case 'provider.fallback': {
      push({
        id: `notice-${event.seq}`,
        role: 'notice',
        text: `Trocando de ${s('from')} para ${s('to')}: ${s('error')}`,
        ts: event.ts,
      });
      break;
    }
    case 'provider.started': {
      next = { ...next, modelLabel: providerLabel(payload) };
      break;
    }
    case 'routing.decided': {
      next = { ...next, routeLabel: routeLabel(payload) };
      break;
    }
    case 'usage': {
      next = {
        ...next,
        tokensIn: next.tokensIn + payloadNumber(payload, 'input'),
        tokensOut: next.tokensOut + payloadNumber(payload, 'output'),
      };
      break;
    }
    case 'run.cancelling': {
      if (next.runId === runPayloadId && runPayloadId !== '') {
        next = { ...next, cancelling: true, runStatus: 'Cancelando…' };
      }
      push({ id: `notice-${event.seq}`, role: 'notice', text: 'Cancelando a execução…', ts: event.ts });
      break;
    }
    case 'run.cancelled': {
      const applies = next.runId === runPayloadId || matched;
      if (applies) {
        next = {
          ...next,
          busy: false,
          cancelling: false,
          runId: null,
          runStatus: 'Cancelado',
          error: '',
          terminalRuns: runPayloadId ? [...next.terminalRuns, runPayloadId] : next.terminalRuns,
          messages: stopStreaming(next.messages),
        };
        if (matched) maybeConfirm();
      }
      break;
    }
    case 'run.finished': {
      if (next.runId !== null && next.runId !== runPayloadId) break;
      if (next.runId === null && seenTerminal) break;
      const cancelled = s('status') === 'cancelled';
      const text = s('text');
      let messages = next.messages;
      const last = messages[messages.length - 1];
      if (last?.role === 'assistant' && last.streaming) {
        const replacement = { ...last, streaming: false, text: text !== '' ? text : last.text };
        messages = [...messages.slice(0, -1), replacement];
      } else if (text !== '' && !cancelled) {
        messages = [...messages, { id: `assistant-${event.seq}`, role: 'assistant', text, ts: event.ts }];
      }
      next = {
        ...next,
        busy: false,
        cancelling: false,
        runId: null,
        runStatus: cancelled ? 'Cancelado' : '',
        terminalRuns: runPayloadId ? [...next.terminalRuns, runPayloadId] : next.terminalRuns,
        messages,
      };
      if (matched) maybeConfirm();
      if (!cancelled) effects.push({ type: 'sound', kind: 'done' });
      break;
    }
    case 'run.error': {
      if (next.runId !== null && next.runId !== runPayloadId) break;
      next = {
        ...next,
        busy: false,
        cancelling: false,
        runId: null,
        runStatus: '',
        terminalRuns: runPayloadId ? [...next.terminalRuns, runPayloadId] : next.terminalRuns,
        messages: stopStreaming(next.messages),
      };
      push({ id: `error-${event.seq}`, role: 'error', text: `Erro: ${s('error')}`, ts: event.ts });
      if (matched) maybeConfirm();
      effects.push({ type: 'sound', kind: 'error' });
      break;
    }
    case 'control.taken': {
      if (next.session) {
        next = { ...next, session: { ...next.session, controller: s('controller') } };
      }
      break;
    }
    default:
      break;
  }

  return { state: next, effects, confirmed };
}

/**
 * Aplica o snapshot de `session.get`: reconstrói as mensagens dos turnos,
 * projeta o replay de eventos em ordem de `seq` e acrescenta as aprovações
 * pendentes. Se o run ativo é o mesmo de antes e havia streaming, a
 * mensagem parcial é preservada ao fim dos turnos.
 */
export function applySnapshot(state: ChatUiState, snapshot: SessionSnapshot): ReducerResult {
  const session = snapshot.session;
  const isNewSession = state.session?.id !== session.id;
  const run = snapshot.run ?? {};
  const status = typeof run.status === 'string' ? run.status : '';
  const active = status === 'running' || status === 'cancelling';
  const runId = typeof run.run_id === 'string' && run.run_id !== '' ? run.run_id : null;

  const sessions = [...state.sessions];
  const listedIndex = sessions.findIndex((item) => item.id === session.id);
  if (listedIndex >= 0) sessions[listedIndex] = session;
  else sessions.unshift(session);

  let messages: ChatMessage[] = (snapshot.turns ?? []).map((turn, index) => ({
    id: `turn-${index}-${turn.created_at}`,
    role: turn.role === 'user' ? 'user' : 'assistant',
    text: turn.content,
    ts: turn.created_at,
  }));

  let busy = state.busy;
  let cancelling = state.cancelling;
  let currentRunId = state.runId;
  let runStatus = state.runStatus;
  let terminalRuns = isNewSession ? [] : [...state.terminalRuns];
  if (typeof snapshot.event_cursor === 'number') {
    busy = active;
    cancelling = status === 'cancelling';
    currentRunId = active ? runId : null;
    runStatus = statusLabel(status);
    if (runId !== null && !active && !terminalRuns.includes(runId)) terminalRuns.push(runId);
  }

  // Streaming parcial do mesmo run, preservado sobre os turnos reconstruídos.
  if (active && state.runId !== null && state.runId === runId) {
    const partial = [...state.messages].reverse().find((msg) => msg.streaming);
    if (partial) messages = [...messages, { ...partial }];
  }

  for (const approval of snapshot.pending_approvals ?? []) {
    messages.push(approvalMessage(approval));
  }

  let tokensIn = isNewSession ? 0 : state.tokensIn;
  let tokensOut = isNewSession ? 0 : state.tokensOut;
  let modelLbl = isNewSession ? '' : state.modelLabel;
  let routeLbl = isNewSession ? '' : state.routeLabel;
  let cursor = isNewSession ? 0 : state.cursor;
  let replayConfirmed = false;

  const events = [...(snapshot.events ?? [])].sort((a, b) => a.seq - b.seq);
  for (const event of events) {
    if (event.session_id !== session.id || event.seq <= cursor) continue;
    cursor = event.seq;
    const payload = payloadOf(event);
    const runEventId = payloadString(payload, 'run_id');
    switch (event.kind) {
      case 'usage':
        tokensIn += payloadNumber(payload, 'input');
        tokensOut += payloadNumber(payload, 'output');
        break;
      case 'provider.started':
        modelLbl = providerLabel(payload);
        break;
      case 'routing.decided':
        routeLbl = routeLabel(payload);
        break;
      case 'text.delta':
        if (active && (runEventId === '' || runEventId === runId)) {
          messages = appendDelta(messages, payloadString(payload, 'text'), event.ts, event.seq);
        }
        break;
      case 'tool.proposed': {
        const tool = payloadString(payload, 'tool');
        const summary = payloadString(payload, 'summary');
        messages = [
          ...messages,
          {
            id: `action-${event.seq}`,
            role: 'action',
            text: `${tool} — ${summary}`,
            ts: event.ts,
            tool,
            summary,
          },
        ];
        break;
      }
      case 'tool.result': {
        const isError = payload.is_error === true;
        messages = [
          ...messages,
          {
            id: `result-${event.seq}`,
            role: isError ? 'error' : 'result',
            text: short(payloadString(payload, 'output'), 1200),
            ts: event.ts,
            tool: payloadString(payload, 'tool') || undefined,
            isError,
          },
        ];
        break;
      }
      case 'approval.requested': {
        messages = [
          ...messages,
          approvalMessage({
            id: payloadString(payload, 'approval_id'),
            action_id: payloadString(payload, 'action_id'),
            session_id: event.session_id,
            tool: payloadString(payload, 'tool'),
            summary: payloadString(payload, 'summary'),
            state: 'pending',
            created_at: event.ts,
            decided_by: '',
          }),
        ];
        break;
      }
      case 'notice': {
        messages = [
          ...messages,
          {
            id: `notice-${event.seq}`,
            role: payloadString(payload, 'level') === 'error' ? 'error' : 'notice',
            text: payloadString(payload, 'message'),
            ts: event.ts,
          },
        ];
        break;
      }
      case 'run.cancelling':
        cancelling = true;
        runStatus = 'Cancelando…';
        break;
      case 'run.finished':
      case 'run.cancelled':
      case 'run.error': {
        busy = false;
        cancelling = false;
        currentRunId = null;
        if (runEventId !== '' && !terminalRuns.includes(runEventId)) terminalRuns.push(runEventId);
        messages = stopStreaming(messages);
        if (event.kind === 'run.cancelled') runStatus = 'Cancelado';
        else if (event.kind === 'run.error') {
          runStatus = '';
          messages = [
            ...messages,
            {
              id: `error-${event.seq}`,
              role: 'error',
              text: `Erro: ${payloadString(payload, 'error')}`,
              ts: event.ts,
            },
          ];
        } else runStatus = '';
        break;
      }
      default:
        break;
    }
    if (
      event.kind === 'run.started' &&
      state.pending !== null &&
      payloadString(payload, 'request_id') === state.pending.id
    ) {
      replayConfirmed = true;
    }
  }

  if (typeof snapshot.event_cursor === 'number') {
    cursor = Math.max(cursor, snapshot.event_cursor);
  }

  let next: ChatUiState = {
    ...state,
    sessions,
    session,
    messages,
    busy,
    cancelling,
    runId: currentRunId,
    runStatus,
    terminalRuns,
    tokensIn,
    tokensOut,
    modelLabel: modelLbl,
    routeLabel: routeLbl,
    cursor,
    loading: false,
    creating: false,
    targetId: null,
    error: '',
    answeredIds: isNewSession ? [] : state.answeredIds,
  };

  const runMatches =
    state.pending !== null && typeof run.request_id === 'string' && run.request_id === state.pending.id;
  if (runMatches || replayConfirmed) {
    const result = confirmPending(next);
    next = result.state;
    return { state: next, effects: noEffects, confirmed: true };
  }
  return { state: next, effects: noEffects, confirmed: false };
}

function approvalMessage(approval: ApprovalInfo): ChatMessage {
  const tool = typeof approval.tool === 'string' ? approval.tool : '';
  const summary = typeof approval.summary === 'string' ? approval.summary : '';
  return {
    id: `approval-snap-${approval.id}`,
    role: 'approval',
    text: `Aprovação necessária — ${tool}: ${summary}`,
    ts: typeof approval.created_at === 'string' ? approval.created_at : '',
    tool,
    summary,
  };
}
