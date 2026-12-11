// Tela de conversa: sessões, streaming por eventos, tickets de ação,
// aprovações inline, widgets do modelo, anexos, cancelar e tomar controle.
//
// Porte da antiga `chat.rs`/`chat.slint` da GUI Slint: a redução pura de
// eventos vive em `chatReducer.ts` (testável sem DOM); aqui ficam o I/O
// (`rpc`, eventos, som, diálogo de arquivo) e a renderização.
//
// Chave de `sessionStorage` para abrir uma sessão vinda de outra tela
// (ex.: Sessões): quem precisa abrir a conversa grava o id do destino em
// `OPEN_SESSION_STORAGE_KEY` e navega para `chat`; esta tela lê e remove
// a chave ao listar as sessões e abre o destino.

import { memo, useCallback, useEffect, useMemo, useRef, useState, type MouseEvent, type ReactNode } from 'react';
import { marked } from 'marked';
import DOMPurify from 'dompurify';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  ChevronDown,
  File,
  Folder,
  Hand,
  Image as ImageIcon,
  MessageSquare,
  Mic,
  Paperclip,
  Plus,
  Send,
  ShieldCheck,
  Square,
  Terminal,
  TriangleAlert,
  X,
} from 'lucide-react';
import { Badge, Button, EmptyState, IconButton, Select } from '../components/ui';
import * as bridge from '../lib/bridge';
import {
  applyCompletion,
  detectCompletion,
  filterFiles,
  filterSkills,
  isDirectoryFile,
  parseFilesSearch,
  parseSkillsList,
  type CompletionKind,
  type FileItem,
  type SkillItem,
} from '../lib/completions';
import { count, dayTime, hhmm, short } from '../lib/fmt';
import { compactPrompt } from '../lib/promptDisplay';
import type { SessionInfo, SessionSnapshot } from '../lib/protocol';
import { useApp } from '../lib/store';
import {
  cellText,
  fallbackText,
  formatWidgetNumber,
  splitSegments,
  widgetReply,
  type Widget,
} from '../lib/widgets';
import {
  PENDING_CREATING,
  PENDING_SENDING,
  PENDING_UNCERTAIN,
  applyChatEvent,
  applySnapshot,
  attachmentKind,
  beginSubmission,
  confirmPending,
  initialChatState,
  isBlocked,
  isUncertainError,
  markUncertain,
  rejectPending,
  type Attachment,
  type ChatEffect,
  type ChatMessage,
  type ChatUiState,
  type PendingSubmission,
  type ReducerResult,
} from './chatReducer';
import './chat.css';

/** Chave documentada: outra tela grava o id da sessão a abrir na conversa. */
export const OPEN_SESSION_STORAGE_KEY = 'kai-gui:open-session';

const NEW_SESSION_KEY = '__nova__';

interface Composition {
  draft: string;
  attachments: Attachment[];
}

// ------------------------------------------------------ compositor (@ e /) --
// O popup só sugere e insere texto (`/skill nome`, `@caminho`); a expansão
// da gramática é do daemon (ADR-0017) — o texto final segue em session.send.

type PopupItem = { kind: 'skill'; skill: SkillItem } | { kind: 'file'; file: FileItem };

interface CompletionPopup {
  kind: CompletionKind;
  query: string;
  items: PopupItem[];
  activeIndex: number;
  loading: boolean;
  error: string | null;
}

/** Rascunhos/anexos por sessão, só em memória (sobrevivem à troca de tela). */
const compositions = new Map<string, Composition>();

function compositionKey(state: ChatUiState): string {
  return state.session?.id ?? NEW_SESSION_KEY;
}

function saveComposition(state: ChatUiState): void {
  compositions.set(compositionKey(state), {
    draft: state.draft,
    attachments: [...state.attachments],
  });
}

function upsertFront(list: SessionInfo[], session: SessionInfo): SessionInfo[] {
  const index = list.findIndex((item) => item.id === session.id);
  if (index >= 0) {
    const next = [...list];
    next[index] = session;
    return next;
  }
  return [session, ...list];
}

function errorText(action: string, error: unknown): string {
  const what =
    action === 'sent'
      ? 'enviar a mensagem'
      : action === 'created'
        ? 'criar a sessão'
        : action === 'loaded'
          ? 'abrir a sessão'
          : action === 'sessions' || action === 'sessions_only'
            ? 'listar as sessões'
            : action === 'cancelled'
              ? 'cancelar'
              : action === 'control'
                ? 'assumir o controle'
                : 'concluir a ação';
  return `Não foi possível ${what}: ${error instanceof Error ? error.message : String(error)}`;
}

function errorMessageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function basename(path: string): string {
  const parts = path.split('/').filter((part) => part !== '');
  return parts[parts.length - 1] ?? path;
}

function whoLabel(role: ChatMessage['role']): string {
  switch (role) {
    case 'user':
      return 'Você';
    case 'assistant':
      return 'kAI';
    case 'action':
      return 'Ação proposta';
    case 'result':
      return 'Resultado';
    case 'error':
      return 'Erro';
    case 'approval':
      return 'Aprovação';
    default:
      return 'Aviso';
  }
}

// ---------------------------------------------------------------- markdown --

function onMarkdownClick(event: MouseEvent<HTMLDivElement>): void {
  const anchor = (event.target as HTMLElement).closest('a');
  if (!anchor) return;
  const href = anchor.getAttribute('href') ?? '';
  if (!/^https?:\/\//i.test(href)) return; // só http/https abre fora
  event.preventDefault();
  if (bridge.isTauri()) {
    void openUrl(href).catch(() => undefined);
  } else {
    window.open(href, '_blank', 'noopener,noreferrer');
  }
}

/** Texto do agente em markdown sanitizado (marked + DOMPurify). */
function MarkdownText({ text }: { text: string }) {
  const html = useMemo(() => {
    const raw = marked.parse(text, { async: false });
    return DOMPurify.sanitize(String(raw));
  }, [text]);
  return <div className="md" onClick={onMarkdownClick} dangerouslySetInnerHTML={{ __html: html }} />;
}

function PlainText({ text }: { text: string }) {
  return <p className="plain-text">{text}</p>;
}

// ----------------------------------------------------------------- widgets --

const CHART_PALETTE = [
  'var(--cobalt)',
  'var(--tomato)',
  'var(--amber)',
  'var(--success)',
  'var(--ink)',
  'var(--tomato-ink)',
  'var(--muted)',
  'var(--acid)',
];

function Legend({ items }: { items: { color: string; label: string; extra?: string }[] }) {
  return (
    <ul className="widget-legend">
      {items.map((item, index) => (
        <li key={`${item.label}-${index}`}>
          <span className="widget-legend-swatch" style={{ background: item.color }} aria-hidden="true" />
          <span className="mono">{item.label}</span>
          {item.extra ? <span className="mono muted">{item.extra}</span> : null}
        </li>
      ))}
    </ul>
  );
}

function LineChartSvg({ widget }: { widget: Extract<Widget, { type: 'line_chart' }> }) {
  const W = 640;
  const H = 300;
  const padL = 56;
  const padR = 16;
  const padT = 12;
  const padB = 32;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const values = widget.series.flatMap((s) => s.values);
  let min = Math.min(...values);
  let max = Math.max(...values);
  if (min === max) {
    min -= 1;
    max += 1;
  }
  const range = max - min;
  const x = (i: number) => padL + (widget.labels.length === 1 ? plotW / 2 : (i / (widget.labels.length - 1)) * plotW);
  const y = (v: number) => padT + (1 - (v - min) / range) * plotH;
  const ticks = [0, 1, 2, 3].map((i) => min + (range * i) / 3);
  const labelIndexes = [...new Set([0, Math.floor(widget.labels.length / 2), widget.labels.length - 1])];

  return (
    <svg className="chart-svg" viewBox={`0 0 ${W} ${H}`} role="img" aria-label={fallbackText(widget)}>
      {ticks.map((tick, i) => (
        <g key={i}>
          <line x1={padL} x2={W - padR} y1={y(tick)} y2={y(tick)} stroke="var(--line)" strokeOpacity="0.14" />
          <text x={padL - 8} y={y(tick) + 4} textAnchor="end" className="chart-tick">
            {formatWidgetNumber(tick)}
          </text>
        </g>
      ))}
      <line x1={padL} x2={padL} y1={padT} y2={padT + plotH} stroke="var(--line)" strokeOpacity="0.4" />
      <line x1={padL} x2={W - padR} y1={padT + plotH} y2={padT + plotH} stroke="var(--line)" strokeOpacity="0.4" />
      {widget.series.map((series, si) => {
        const color = CHART_PALETTE[si % CHART_PALETTE.length];
        const points = series.values.map((v, i) => `${x(i)},${y(v)}`).join(' ');
        return (
          <g key={si}>
            <polyline points={points} fill="none" stroke={color} strokeWidth="2.5" strokeLinejoin="round" strokeLinecap="round" />
            {series.values.map((v, i) => (
              <circle key={i} cx={x(i)} cy={y(v)} r="3" fill={color} stroke="var(--surface)" strokeWidth="1" />
            ))}
          </g>
        );
      })}
      {labelIndexes.map((i) => (
        <text key={i} x={x(i)} y={H - 10} textAnchor="middle" className="chart-tick">
          {widget.labels[i]}
        </text>
      ))}
    </svg>
  );
}

function BarChartSvg({ widget }: { widget: Extract<Widget, { type: 'bar_chart' }> }) {
  const W = 640;
  const H = 300;
  const padL = 56;
  const padR = 16;
  const padT = 12;
  const padB = 32;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const values = widget.series.flatMap((s) => s.values);
  let min = Math.min(0, ...values);
  let max = Math.max(0, ...values);
  if (min === max) {
    min = -1;
    max = 1;
  }
  const range = max - min;
  const y = (v: number) => padT + (1 - (v - min) / range) * plotH;
  const ticks = [0, 1, 2, 3].map((i) => min + (range * i) / 3);
  const n = widget.labels.length;
  const groupW = plotW / n;
  const barW = Math.max(3, Math.min(30, (groupW * 0.72) / widget.series.length));
  const labelIndexes = [...new Set([0, Math.floor(n / 2), n - 1])];

  return (
    <svg className="chart-svg" viewBox={`0 0 ${W} ${H}`} role="img" aria-label={fallbackText(widget)}>
      {ticks.map((tick, i) => (
        <g key={i}>
          <line x1={padL} x2={W - padR} y1={y(tick)} y2={y(tick)} stroke="var(--line)" strokeOpacity="0.14" />
          <text x={padL - 8} y={y(tick) + 4} textAnchor="end" className="chart-tick">
            {formatWidgetNumber(tick)}
          </text>
        </g>
      ))}
      <line x1={padL} x2={W - padR} y1={y(0)} y2={y(0)} stroke="var(--line)" strokeOpacity="0.5" />
      {widget.labels.map((_, li) =>
        widget.series.map((series, si) => {
          const color = CHART_PALETTE[si % CHART_PALETTE.length];
          const groupX = padL + li * groupW + (groupW - barW * widget.series.length) / 2;
          const bx = groupX + si * barW;
          const v = series.values[li];
          const top = Math.min(y(v), y(0));
          const height = Math.max(1, Math.abs(y(v) - y(0)));
          return (
            <rect
              key={`${li}-${si}`}
              x={bx}
              y={top}
              width={barW}
              height={height}
              fill={color}
              stroke="var(--line)"
              strokeWidth="1"
            />
          );
        }),
      )}
      {labelIndexes.map((i) => (
        <text key={i} x={padL + i * groupW + groupW / 2} y={H - 10} textAnchor="middle" className="chart-tick">
          {widget.labels[i]}
        </text>
      ))}
    </svg>
  );
}

function PieChartSvg({ widget }: { widget: Extract<Widget, { type: 'pie_chart' }> }) {
  const total = widget.slices.reduce((acc, slice) => acc + slice.value, 0);
  const C = 2 * Math.PI * 80;
  let accrued = 0;
  const arcs = widget.slices.map((slice, index) => {
    const len = total > 0 ? (slice.value / total) * C : 0;
    const arc = { slice, len, offset: accrued, color: CHART_PALETTE[index % CHART_PALETTE.length] };
    accrued += len;
    return arc;
  });
  return (
    <div className="widget-pie">
      <svg className="chart-svg widget-pie-svg" viewBox="0 0 220 220" role="img" aria-label={fallbackText(widget)}>
        <g transform="rotate(-90 110 110)">
          {arcs.map((arc, i) => (
            <circle
              key={i}
              cx="110"
              cy="110"
              r="80"
              fill="none"
              stroke={arc.color}
              strokeWidth="34"
              strokeDasharray={`${Math.max(0, arc.len - 1.5)} ${C}`}
              strokeDashoffset={-arc.offset}
            />
          ))}
        </g>
      </svg>
      <Legend
        items={widget.slices.map((slice, i) => ({
          color: arcs[i].color,
          label: slice.label,
          extra: `${formatWidgetNumber(slice.value)} · ${formatWidgetNumber(total > 0 ? (slice.value / total) * 100 : 0)}%`,
        }))}
      />
    </div>
  );
}

interface WidgetViewProps {
  widget: Widget;
  locked: boolean;
  lockNote: string;
  onChoose: (widget: Widget, index: number) => void;
}

function WidgetView({ widget, locked, lockNote, onChoose }: WidgetViewProps) {
  return (
    <div className="widget">
      {widget.title ? <p className="widget-title">{widget.title}</p> : null}
      {widget.type === 'line_chart' ? <LineChartSvg widget={widget} /> : null}
      {widget.type === 'bar_chart' ? <BarChartSvg widget={widget} /> : null}
      {widget.type === 'pie_chart' ? <PieChartSvg widget={widget} /> : null}
      {(widget.type === 'line_chart' || widget.type === 'bar_chart') && (
        <Legend
          items={widget.series.map((series, i) => ({
            color: CHART_PALETTE[i % CHART_PALETTE.length],
            label: series.name,
          }))}
        />
      )}
      {widget.type === 'table' ? (
        <div className="widget-table">
          <table className="data">
            <thead>
              <tr>
                {widget.columns.map((column, i) => (
                  <th key={i} scope="col">
                    {column}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {widget.rows.map((row, ri) => (
                <tr key={ri}>
                  {row.map((cell, ci) => (
                    <td key={ci}>{cellText(cell)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      {widget.type === 'metric' ? (
        <div className="widget-metric">
          <span className="label muted">{widget.label}</span>
          <span className="widget-metric-value">{cellText(widget.value)}</span>
          {widget.delta ? (
            <Badge tone={widget.trend === 'up' ? 'ok' : widget.trend === 'down' ? 'bad' : 'default'}>
              {widget.trend === 'up' ? '▲ ' : widget.trend === 'down' ? '▼ ' : ''}
              {widget.delta}
            </Badge>
          ) : null}
        </div>
      ) : null}
      {widget.type === 'choices' || widget.type === 'buttons' ? (
        <div className="widget-actions">
          {widget.type === 'choices' && widget.prompt ? <p className="plain-text">{widget.prompt}</p> : null}
          <div className="widget-action-buttons">
            {(widget.type === 'choices'
              ? widget.options.map((label) => ({ label }))
              : widget.buttons
            ).map((option, index) => (
              <Button
                key={index}
                size="sm"
                variant={widget.type === 'buttons' && widget.buttons.length === 1 ? 'primary' : 'default'}
                disabled={locked}
                title={locked ? lockNote : `Responder: ${option.label}`}
                onClick={() => onChoose(widget, index)}
              >
                {option.label}
              </Button>
            ))}
          </div>
          {locked && lockNote ? <p className="muted widget-lock-note">{lockNote}</p> : null}
        </div>
      ) : null}
    </div>
  );
}

// ----------------------------------------------------------------- mensagens --

interface MessageRowProps {
  msg: ChatMessage;
  busy: boolean;
  answeredIds: string[];
  hasLaterUser: boolean;
  onChoose: (messageId: string, widget: Widget, index: number) => void;
  onOpenApprovals: () => void;
}

const MessageRow = memo(function MessageRow({
  msg,
  busy,
  answeredIds,
  hasLaterUser,
  onChoose,
  onOpenApprovals,
}: MessageRowProps) {
  const segments = useMemo(
    () => (msg.role === 'assistant' && !msg.streaming ? splitSegments(msg.text) : null),
    [msg.role, msg.streaming, msg.text],
  );

  const locked = answeredIds.includes(msg.id) || busy || hasLaterUser;
  const lockNote = answeredIds.includes(msg.id)
    ? 'Escolha registrada.'
    : busy
      ? 'Aguarde a execução atual antes de responder.'
      : hasLaterUser
        ? 'Opção de um turno anterior.'
        : '';

  let body: ReactNode;
  if (msg.role === 'action') {
    body = (
      <div className="ticket">
        <div className="ticket-head">
          <Terminal size={14} aria-hidden="true" />
          <span className="mono">{msg.tool || 'ação'}</span>
          <span className="spacer" />
          <span className="ticket-state">proposta</span>
        </div>
        <div className="ticket-body">{msg.summary || msg.text}</div>
      </div>
    );
  } else if (msg.role === 'result' || (msg.role === 'error' && msg.tool)) {
    body = (
      <div className="ticket ticket--done">
        <div className="ticket-head">
          <Terminal size={14} aria-hidden="true" />
          <span className="mono">{msg.tool || 'resultado'}</span>
          <span className="spacer" />
          <span className={`ticket-state ${msg.isError ? 'ticket-state--err' : 'ticket-state--ok'}`}>
            {msg.isError ? 'erro' : 'ok'}
          </span>
        </div>
        <div className="ticket-body">{msg.text}</div>
      </div>
    );
  } else if (msg.role === 'approval') {
    body = (
      <div className="approval-inline">
        <div className="approval-inline-head">
          <ShieldCheck size={15} aria-hidden="true" />
          <span className="label">Aprovação necessária</span>
        </div>
        <div className="approval-inline-body">
          <PlainText text={msg.text} />
          <Button size="sm" onClick={onOpenApprovals}>
            <ShieldCheck size={15} aria-hidden="true" />
            Ir para Aprovações
          </Button>
        </div>
      </div>
    );
  } else if (msg.role === 'error') {
    body = (
      <div className="chat-error-msg" role="alert">
        <span className="label">Erro</span>
        <PlainText text={msg.text} />
      </div>
    );
  } else if (msg.role === 'notice') {
    body = (
      <div className="chat-notice">
        <span className="label muted">Aviso</span>
        <PlainText text={msg.text} />
      </div>
    );
  } else if (msg.role === 'user') {
    body = (
      <div className={`bubble bubble--user${msg.failed ? ' bubble--failed' : ''}`}>
        <PlainText text={compactPrompt(msg.text)} />
      </div>
    );
  } else if (segments) {
    body = (
      <div className="bubble bubble--plain">
        {segments.map((segment, i) =>
          segment.kind === 'text' ? (
            <MarkdownText key={i} text={segment.text} />
          ) : (
            <WidgetView
              key={i}
              widget={segment.widget}
              locked={locked}
              lockNote={lockNote}
              onChoose={(widget, index) => onChoose(msg.id, widget, index)}
            />
          ),
        )}
      </div>
    );
  } else {
    body = (
      <div className="bubble bubble--plain">
        <MarkdownText text={msg.text} />
        {msg.streaming ? <span className="stream-cursor" aria-hidden="true" /> : null}
      </div>
    );
  }

  const metaExtra =
    msg.role === 'user' && msg.failed
      ? ' · não enviado'
      : msg.role === 'user' && msg.optimistic
        ? ' · enviando…'
        : '';

  return (
    <div className={`msg${msg.role === 'user' ? ' msg--user' : ''}`}>
      <div className={`avatar${msg.role === 'user' ? ' avatar--user' : ''}`} aria-hidden="true">
        {msg.role === 'user' ? 'VC' : msg.role === 'assistant' ? 'IA' : '!'}
      </div>
      <div className="msg-body">
        {body}
        <div className="msg-meta">
          {whoLabel(msg.role)}
          {msg.ts ? ` · ${hhmm(msg.ts)}` : ''}
          {metaExtra}
        </div>
      </div>
    </div>
  );
});

// --------------------------------------------------------------------- tela --

export function Chat() {
  const { connection, prefs, toast, navigate } = useApp();
  const [state, setState] = useState<ChatUiState>(initialChatState);
  const stateRef = useRef(state);
  const prefsRef = useRef(prefs);
  const connectionRef = useRef(connection);
  const loadGenRef = useRef(0);
  const listGenRef = useRef(0);
  const requestCounterRef = useRef(0);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const followRef = useRef(true);
  const [following, setFollowing] = useState(true);
  // Controle assumido por este cliente nesta sessão (só para o rótulo do
  // cabeçalho: "você" vs. "outro cliente", sem expor o id da conexão).
  const [ownControl, setOwnControl] = useState<{ sessionId: string; controller: string } | null>(null);
  // Popup de completar `/` e `@`: skills são buscadas uma vez e guardadas;
  // arquivos passam por debounce e respostas velhas são ignoradas.
  const [popup, setPopup] = useState<CompletionPopup | null>(null);
  const popupRef = useRef<CompletionPopup | null>(null);
  const dismissedCompletionRef = useRef<string | null>(null);
  const skillsCacheRef = useRef<SkillItem[] | null>(null);
  const skillsInflightRef = useRef(false);
  const filesTimerRef = useRef<number | undefined>(undefined);
  const filesRequestRef = useRef(0);
  const refreshCompletionsRef = useRef<((text: string, caret: number) => void) | null>(null);

  popupRef.current = popup;
  prefsRef.current = prefs;
  connectionRef.current = connection;

  const update = useCallback((fn: (s: ChatUiState) => ChatUiState): ChatUiState => {
    const next = fn(stateRef.current);
    stateRef.current = next;
    setState(next);
    return next;
  }, []);

  const play = useCallback((kind: string) => {
    const current = prefsRef.current;
    if (current.sounds) bridge.playSound(kind, current.volume);
  }, []);

  const finishConfirmedComposer = useCallback(
    (pending: PendingSubmission) => {
      if (pending.choiceMessageId) return; // clique em widget não mexe no rascunho
      update((s) => ({
        ...s,
        draft: s.draft === pending.draft ? '' : s.draft,
        attachments: s.attachments.filter(
          (a) => !pending.attachments.some((p) => p.path === a.path && p.kind === a.kind),
        ),
      }));
    },
    [update],
  );

  const handleResult = useCallback(
    (result: ReducerResult, pendingBefore: PendingSubmission | null) => {
      stateRef.current = result.state;
      setState(result.state);
      for (const effect of result.effects as ChatEffect[]) {
        if (effect.type === 'sound') play(effect.kind);
      }
      if (result.confirmed && pendingBefore) finishConfirmedComposer(pendingBefore);
    },
    [finishConfirmedComposer, play],
  );

  const drainBuffered = useCallback(() => {
    const buffered = [...stateRef.current.buffered].sort((a, b) => a.seq - b.seq);
    if (buffered.length === 0) return;
    update((s) => ({ ...s, buffered: [] }));
    for (const event of buffered) {
      const before = stateRef.current;
      const result = applyChatEvent(before, event);
      if (result.state !== before) handleResult(result, before.pending);
    }
  }, [handleResult, update]);

  const finishLoadFailure = useCallback(
    (message: string) => {
      update((s) => ({ ...s, loading: false, targetId: null, error: message }));
      drainBuffered();
    },
    [drainBuffered, update],
  );

  const loadSession = useCallback(
    (id: string) => {
      const generation = ++loadGenRef.current;
      const current = stateRef.current;
      const afterEvent = current.session?.id === id ? current.cursor : 0;
      update((s) => ({
        ...s,
        loading: true,
        targetId: id,
        buffered: s.targetId === id ? s.buffered : [],
      }));
      bridge
        .rpc<SessionSnapshot>('session.get', { session_id: id, after_event: afterEvent })
        .then((snapshot) => {
          if (loadGenRef.current !== generation) return;
          if (!snapshot || snapshot.session?.id !== id) {
            finishLoadFailure('Não foi possível abrir a sessão: o daemon retornou outra sessão');
            return;
          }
          const before = stateRef.current;
          const result = applySnapshot(before, snapshot);
          handleResult(result, before.pending);
          drainBuffered();
        })
        .catch((error: unknown) => {
          if (loadGenRef.current !== generation) return;
          finishLoadFailure(errorText('loaded', error));
        });
    },
    [drainBuffered, finishLoadFailure, handleResult, update],
  );

  const listSessions = useCallback(
    (action: 'sessions' | 'sessions_only') => {
      const generation = ++listGenRef.current;
      bridge
        .rpc<SessionInfo[]>('session.list', {})
        .then((list) => {
          if (listGenRef.current !== generation) return;
          const sessions = Array.isArray(list) ? list : [];
          update((s) => ({ ...s, sessions }));
          const current = stateRef.current;
          if (action !== 'sessions' || current.session || current.targetId || isBlocked(current)) return;
          let stored: string | null = null;
          try {
            stored = sessionStorage.getItem(OPEN_SESSION_STORAGE_KEY);
            if (stored) sessionStorage.removeItem(OPEN_SESSION_STORAGE_KEY);
          } catch {
            stored = null;
          }
          const target =
            stored && sessions.some((item) => item.id === stored) ? stored : sessions[0]?.id;
          if (target) loadSession(target);
        })
        .catch((error: unknown) => {
          if (listGenRef.current !== generation) return;
          update((s) => ({ ...s, error: errorText('sessions', error) }));
          play('error');
        });
    },
    [loadSession, play, update],
  );

  // Conexão: ao (re)conectar, recarrega o snapshot atual e a lista de sessões.
  const connected = connection.connected;
  useEffect(() => {
    if (connected) {
      const current = stateRef.current;
      const id = current.targetId ?? current.session?.id;
      if (id) loadSession(id);
      listSessions('sessions');
    } else {
      update((s) => ({
        ...s,
        loading: false,
        pending:
          s.pending && !s.creating ? { ...s.pending, uncertain: true } : s.pending,
      }));
    }
  }, [connected, listSessions, loadSession, update]);

  // Eventos do daemon (roteados por `kind` no reducer, com filtro de sessão/seq).
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void bridge
      .listenEvents((event) => {
        const before = stateRef.current;
        const result = applyChatEvent(before, event);
        if (result.state !== before) handleResult(result, before.pending);
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [handleResult]);

  const nextRequestId = useCallback((): string => {
    requestCounterRef.current += 1;
    return `gui-${Date.now()}-${requestCounterRef.current}`;
  }, []);

  const markUncertainFlow = useCallback(() => {
    const sessionId = stateRef.current.session?.id;
    update((s) => markUncertain(s));
    if (sessionId && connectionRef.current.connected) loadSession(sessionId);
  }, [loadSession, update]);

  const rejectFlow = useCallback(
    (action: string, error: unknown) => {
      update((s) => ({ ...rejectPending(s), error: errorText(action, error) }));
      play('error');
    },
    [play, update],
  );

  const submitPending = useCallback(
    (sessionId: string) => {
      const pending = stateRef.current.pending;
      if (!pending) return;
      play('send');
      const params: Record<string, unknown> = {
        session_id: sessionId,
        prompt: pending.prompt,
        request_id: pending.id,
      };
      if (pending.attachments.length > 0) {
        params.attachments = pending.attachments.map((a) => ({ kind: a.kind, path: a.path }));
      }
      bridge
        .rpc<{ run_id?: unknown }>('session.send', params)
        .then((result) => {
          if (stateRef.current.pending?.id !== pending.id) return;
          const runId = result && typeof result.run_id === 'string' ? result.run_id : null;
          if (runId) {
            if (!stateRef.current.terminalRuns.includes(runId)) {
              update((s) =>
                s.pending?.id === pending.id ? { ...s, runId, busy: true, runStatus: '' } : s,
              );
            }
            handleResult(confirmPending(stateRef.current), pending);
          } else {
            markUncertainFlow();
          }
        })
        .catch((error: unknown) => {
          if (stateRef.current.pending?.id !== pending.id) return;
          if (isUncertainError(error)) markUncertainFlow();
          else rejectFlow('sent', error);
        });
    },
    [handleResult, markUncertainFlow, play, rejectFlow, update],
  );

  const createSessionFlow = useCallback(
    (title: string) => {
      bridge
        .rpc<SessionInfo>('session.create', { title: short(title, 48) })
        .then((session) => {
          if (!session || typeof session.id !== 'string') {
            rejectFlow('created', 'resposta inválida do daemon');
            return;
          }
          update((s) => ({
            ...s,
            creating: false,
            session,
            sessions: upsertFront(s.sessions, session),
            messages: s.messages.filter((m) => m.id.startsWith('opt-')),
            tokensIn: 0,
            tokensOut: 0,
            cursor: 0,
            busy: false,
            cancelling: false,
            runId: null,
            runStatus: '',
            modelLabel: '',
            routeLabel: '',
            terminalRuns: [],
            answeredIds: [],
            targetId: null,
            loading: false,
          }));
          submitPending(session.id);
        })
        .catch((error: unknown) => {
          if (isUncertainError(error)) {
            update((s) => ({ ...markUncertain(s), creating: false }));
          } else {
            rejectFlow('created', error);
          }
        });
    },
    [rejectFlow, submitPending, update],
  );

  const prepareAndSend = useCallback(
    (text: string, choiceMessageId: string | null) => {
      const current = stateRef.current;
      if (!connectionRef.current.connected) return;
      const next = beginSubmission(current, {
        id: nextRequestId(),
        prompt: text,
        draft: current.draft,
        attachments: choiceMessageId ? [] : [...current.attachments],
        choiceMessageId,
      });
      if (!next) return;
      stateRef.current = next;
      setState(next);
      textareaRef.current?.focus();
      if (current.session) {
        submitPending(current.session.id);
      } else {
        update((s) => ({ ...s, creating: true }));
        createSessionFlow(text.trim());
      }
    },
    [createSessionFlow, nextRequestId, submitPending, update],
  );

  const choose = useCallback(
    (messageId: string, widget: Widget, index: number) => {
      const reply = widgetReply(widget, index);
      if (!reply) return;
      prepareAndSend(reply, messageId);
    },
    [prepareAndSend],
  );

  const newConversation = useCallback(() => {
    const current = stateRef.current;
    if (current.creating || current.loading || current.pending || !connectionRef.current.connected) return;
    saveComposition(current);
    update((s) => ({ ...s, creating: true, error: '' }));
    bridge
      .rpc<SessionInfo>('session.create', { title: 'nova conversa' })
      .then((session) => {
        if (!session || typeof session.id !== 'string') {
          update((s) => ({ ...s, creating: false, error: 'Não foi possível criar a sessão: resposta inválida do daemon' }));
          return;
        }
        const restored = compositions.get(session.id);
        update((s) => ({
          ...s,
          creating: false,
          session,
          sessions: upsertFront(s.sessions, session),
          messages: [],
          tokensIn: 0,
          tokensOut: 0,
          cursor: 0,
          busy: false,
          cancelling: false,
          runId: null,
          runStatus: '',
          modelLabel: '',
          routeLabel: '',
          terminalRuns: [],
          answeredIds: [],
          targetId: null,
          loading: false,
          buffered: [],
          draft: restored?.draft ?? '',
          attachments: restored?.attachments ?? [],
        }));
      })
      .catch((error: unknown) => {
        update((s) => ({ ...s, creating: false, error: errorText('created', error) }));
        play('error');
      });
  }, [play, update]);

  const pickSession = useCallback(
    (id: string) => {
      const current = stateRef.current;
      if (!id || current.creating || current.pending) return;
      if (id === current.session?.id) {
        loadSession(id);
        return;
      }
      saveComposition(current);
      const restored = compositions.get(id);
      update((s) => ({
        ...s,
        draft: restored?.draft ?? '',
        attachments: restored?.attachments ?? [],
      }));
      loadSession(id);
    },
    [loadSession, update],
  );

  const cancelRun = useCallback(() => {
    const current = stateRef.current;
    const sessionId = current.session?.id;
    const runId = current.runId;
    if (current.loading || current.creating || current.cancelling || !sessionId || !runId) return;
    if (!connectionRef.current.connected) return;
    update((s) => ({ ...s, cancelling: true, runStatus: 'Cancelando…' }));
    bridge
      .rpc('session.cancel', { session_id: sessionId, run_id: runId })
      .then(() => undefined)
      .catch((error: unknown) => {
        const message = errorMessageOf(error);
        if (message.includes('não está ativa') || isUncertainError(error)) {
          update((s) => ({ ...s, runStatus: 'Verificando o desfecho da execução…' }));
          loadSession(sessionId);
        } else {
          update((s) => ({ ...s, cancelling: false, runStatus: '', error: errorText('cancelled', error) }));
        }
      });
  }, [loadSession, update]);

  const takeControl = useCallback(() => {
    const current = stateRef.current;
    const sessionId = current.session?.id;
    if (!sessionId || isBlocked(current) || !connectionRef.current.connected) return;
    bridge
      .rpc<{ controller?: unknown }>('session.take_control', { session_id: sessionId })
      .then((result) => {
        const controller =
          result && typeof result.controller === 'string' ? result.controller : '';
        update((s) =>
          s.session ? { ...s, session: { ...s.session, controller } } : s,
        );
        if (controller) setOwnControl({ sessionId, controller });
        toast('success', 'Você assumiu o controle desta sessão.');
      })
      .catch((error: unknown) => {
        update((s) => ({ ...s, error: errorText('control', error) }));
        play('error');
      });
  }, [play, toast, update]);

  const attach = useCallback(() => {
    const current = stateRef.current;
    if (isBlocked(current) || current.attachments.length >= 4 || !connectionRef.current.connected) return;
    const startDir = connectionRef.current.workspace ?? '';
    bridge
      .pickFile(startDir, ['image', 'audio'])
      .then((result) => {
        const path =
          typeof result === 'object' && result !== null && 'path' in result
            ? (result as { path?: unknown }).path
            : undefined;
        if (typeof path !== 'string' || path === '') return;
        const kind = attachmentKind(path);
        if (!kind) {
          toast('error', 'Anexe uma imagem (png, jpg, jpeg, webp, gif) ou áudio (mp3, wav, ogg, flac, m4a, webm).');
          return;
        }
        update((s) =>
          s.attachments.length >= 4 || s.attachments.some((a) => a.path === path)
            ? s
            : { ...s, attachments: [...s.attachments, { path, kind }] },
        );
      })
      .catch((error: unknown) => {
        const message = errorMessageOf(error);
        if (message !== 'cancelado') {
          toast('error', `Não foi possível escolher o arquivo: ${message}`);
        }
      });
  }, [toast, update]);

  const removeAttachment = useCallback(
    (index: number) => {
      if (isBlocked(stateRef.current)) return;
      update((s) => ({ ...s, attachments: s.attachments.filter((_, i) => i !== index) }));
    },
    [update],
  );

  const reviewUncertain = useCallback(() => {
    const current = stateRef.current;
    if (current.loading || !current.pending?.uncertain) return;
    update((s) => ({ ...s, pending: null }));
    if (current.session) loadSession(current.session.id);
  }, [loadSession, update]);

  const retryError = useCallback(() => {
    const current = stateRef.current;
    if (current.session) loadSession(current.session.id);
    else listSessions('sessions');
  }, [listSessions, loadSession]);

  const openApprovals = useCallback(() => navigate('approvals'), [navigate]);

  const clearFilesTimer = () => {
    if (filesTimerRef.current !== undefined) {
      window.clearTimeout(filesTimerRef.current);
      filesTimerRef.current = undefined;
    }
  };

  const refreshCompletions = (text: string, caret: number) => {
    if (!connectionRef.current.connected) {
      clearFilesTimer();
      setPopup(null);
      return;
    }
    const det = detectCompletion(text, caret);
    if (!det) {
      clearFilesTimer();
      setPopup(null);
      return;
    }
    const signature = `${det.start}:${det.kind}:${det.query}`;
    if (dismissedCompletionRef.current === signature) {
      clearFilesTimer();
      setPopup(null);
      return;
    }
    if (det.kind === 'skill') {
      clearFilesTimer();
      const cached = skillsCacheRef.current;
      if (cached) {
        setPopup({
          kind: 'skill',
          query: det.query,
          activeIndex: 0,
          loading: false,
          error: null,
          items: filterSkills(cached, det.query)
            .slice(0, 8)
            .map((skill): PopupItem => ({ kind: 'skill', skill })),
        });
        return;
      }
      setPopup((prev) =>
        prev?.kind === 'skill'
          ? { ...prev, query: det.query, loading: true, error: null }
          : { kind: 'skill', query: det.query, items: [], activeIndex: 0, loading: true, error: null },
      );
      if (!skillsInflightRef.current) {
        skillsInflightRef.current = true;
        bridge
          .rpc<unknown>('skills.list', {})
          .then((raw) => {
            skillsInflightRef.current = false;
            skillsCacheRef.current = parseSkillsList(raw);
            const ta = textareaRef.current;
            if (ta) refreshCompletionsRef.current?.(ta.value, ta.selectionStart ?? ta.value.length);
          })
          .catch((caught: unknown) => {
            skillsInflightRef.current = false;
            setPopup((prev) =>
              prev?.kind === 'skill'
                ? { ...prev, loading: false, error: errorMessageOf(caught), items: [] }
                : prev,
            );
          });
      }
      return;
    }

    setPopup((prev) => ({
      kind: 'file',
      query: det.query,
      loading: true,
      error: null,
      items: prev?.kind === 'file' ? prev.items : [],
      activeIndex: prev?.kind === 'file' && prev.query === det.query ? prev.activeIndex : 0,
    }));
    clearFilesTimer();
    const query = det.query;
    const request = ++filesRequestRef.current;
    filesTimerRef.current = window.setTimeout(() => {
      filesTimerRef.current = undefined;
      bridge
        .rpc<unknown>('files.search', { query, limit: 8 })
        .then((raw) => {
          if (filesRequestRef.current !== request) return;
          const files = parseFilesSearch(raw);
          const ranked = filterFiles(files, query);
          const finalFiles = (ranked.length > 0 ? ranked : files).slice(0, 8);
          setPopup((prev) =>
            prev?.kind === 'file' && prev.query === query
              ? {
                  ...prev,
                  loading: false,
                  error: null,
                  activeIndex: 0,
                  items: finalFiles.map((file): PopupItem => ({ kind: 'file', file })),
                }
              : prev,
          );
        })
        .catch((caught: unknown) => {
          if (filesRequestRef.current !== request) return;
          setPopup((prev) =>
            prev?.kind === 'file' && prev.query === query
              ? { ...prev, loading: false, error: errorMessageOf(caught) }
              : prev,
          );
        });
    }, 150);
  };
  refreshCompletionsRef.current = refreshCompletions;

  const dismissCompletions = () => {
    const ta = textareaRef.current;
    if (ta) {
      const det = detectCompletion(ta.value, ta.selectionStart ?? ta.value.length);
      if (det) dismissedCompletionRef.current = `${det.start}:${det.kind}:${det.query}`;
    }
    clearFilesTimer();
    setPopup(null);
  };

  const moveCompletion = (delta: number) => {
    setPopup((prev) =>
      prev && prev.items.length > 0
        ? { ...prev, activeIndex: (prev.activeIndex + delta + prev.items.length) % prev.items.length }
        : prev,
    );
  };

  const selectCompletion = (index: number) => {
    const current = popupRef.current;
    const item = current?.items[index];
    if (!item) return;
    const ta = textareaRef.current;
    const text = stateRef.current.draft;
    const caret = ta?.selectionStart ?? text.length;
    const applied = applyCompletion(text, caret, item.kind === 'skill' ? item.skill : item.file);
    if (applied.text === text) return;
    clearFilesTimer();
    filesRequestRef.current += 1;
    dismissedCompletionRef.current = null;
    setPopup(null);
    update((s) => ({ ...s, draft: applied.text }));
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(applied.caret, applied.caret);
      }
    });
  };

  useEffect(
    () => () => {
      if (filesTimerRef.current !== undefined) window.clearTimeout(filesTimerRef.current);
    },
    [],
  );

  // Rolagem: segue o streaming só enquanto o leitor está no fim.
  useEffect(() => {
    const el = scrollRef.current;
    if (el && followRef.current) el.scrollTop = el.scrollHeight;
  }, [state.messages]);

  // Composer cresce com o texto até 160px.
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, 160)}px`;
  }, [state.draft]);

  const blocked = isBlocked(state);
  const pendingNote = state.pending
    ? state.pending.uncertain
      ? PENDING_UNCERTAIN
      : state.creating
        ? PENDING_CREATING
        : PENDING_SENDING
    : '';
  const sessionTitle =
    state.session?.title ||
    (state.targetId || state.loading ? 'Abrindo conversa…' : 'Nova conversa');
  const usageLabel =
    state.tokensIn + state.tokensOut > 0
      ? `↑${count(state.tokensIn)} ↓${count(state.tokensOut)}`
      : '';
  const controller = state.session?.controller ?? '';
  const controlLabel =
    controller === ''
      ? ''
      : controller === 'gui-demo' ||
          (ownControl !== null &&
            ownControl.sessionId === state.session?.id &&
            ownControl.controller === controller)
        ? 'controle: você'
        : 'controle: outro cliente';
  // Só o nome do provedor (sem repetir o modelo); "mock" já aparece na topbar.
  const providerName = (state.modelLabel.split('·')[0] ?? '').trim() || connection.provider || '';
  const showProvider = providerName !== '' && providerName !== 'mock';
  const routeRaw = (state.routeLabel.split(':')[1] ?? '').trim();
  const routeDisplay = routeRaw
    ? `rota: ${routeRaw.toLowerCase() === 'rules' ? 'regras' : routeRaw.toLowerCase()}`
    : '';
  const canSend = state.draft.trim() !== '' && !blocked && connected;
  const noMessages = state.messages.length === 0;

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    const near = el.scrollHeight - el.scrollTop - el.clientHeight < 64;
    followRef.current = near;
    setFollowing(near);
  };

  const goToLast = () => {
    followRef.current = true;
    setFollowing(true);
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
    textareaRef.current?.focus();
  };

  return (
    <div className="chat-screen">
      <div className="chat-col">
        <header className="chat-head">
          <div className="chat-head-row">
            <label className="label" htmlFor="chat-session">
              Trocar sessão
            </label>
            {state.sessions.length > 0 ? (
              <Select
                id="chat-session"
                className="chat-session-select"
                value={state.targetId ?? state.session?.id ?? ''}
                disabled={state.creating || state.pending !== null}
                onChange={(event) => pickSession(event.target.value)}
              >
                {!state.session && !state.targetId ? <option value="">Nova conversa</option> : null}
                {state.sessions.map((session) => (
                  <option key={session.id} value={session.id}>
                    {session.title || short(session.id, 12)} · {dayTime(session.updated_at)}
                  </option>
                ))}
              </Select>
            ) : (
              <span className="muted chat-no-sessions">Nenhuma sessão salva</span>
            )}
            <span className="spacer" />
            {showProvider ? (
              <span className="mono chat-tokens chat-hide-sm">provedor: {providerName}</span>
            ) : null}
            {routeDisplay ? (
              <span className="mono chat-tokens chat-hide-sm">{routeDisplay}</span>
            ) : null}
            {state.runStatus ? <Badge tone={state.busy ? 'warn' : 'default'}>{state.runStatus}</Badge> : null}
            {usageLabel ? (
              <span className="mono chat-tokens chat-hide-sm" title="tokens de entrada/saída">
                {usageLabel}
              </span>
            ) : null}
            {controller !== '' ? (
              <Button size="sm" onClick={takeControl} disabled={blocked || !connected}>
                <Hand size={15} aria-hidden="true" />
                Assumir controle
              </Button>
            ) : null}
            <Button
              size="sm"
              variant={noMessages && !state.loading && !state.session ? 'ghost' : 'default'}
              onClick={newConversation}
              disabled={state.creating || state.loading || state.pending !== null || !connected}
            >
              <Plus size={15} aria-hidden="true" />
              Nova conversa
            </Button>
            {state.busy ? (
              <Button
                size="sm"
                variant="danger"
                onClick={cancelRun}
                disabled={state.cancelling || !state.runId || !connected}
              >
                <Square size={14} aria-hidden="true" />
                Cancelar
              </Button>
            ) : null}
          </div>
          <div className="chat-head-sub">
            <span className="title chat-session-title">{sessionTitle}</span>
            {controlLabel ? <span className="mono muted">{controlLabel}</span> : null}
            {!connected ? <Badge tone="warn">desconectado</Badge> : null}
          </div>
        </header>

        {state.error ? (
          <div className="chat-banner chat-banner--error" role="alert">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>{state.error}</span>
            <span className="spacer" />
            <Button size="sm" onClick={retryError}>
              Recarregar conversa
            </Button>
          </div>
        ) : null}

        {!connected ? (
          <div className="chat-banner chat-banner--warn" role="status">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>
              Daemon desconectado{connection.note ? ` — ${connection.note}` : ''}. As ações ficam
              desabilitadas até reconectar.
            </span>
          </div>
        ) : null}

        {state.pending?.uncertain ? (
          <div className="chat-banner chat-banner--warn" role="alert">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>{PENDING_UNCERTAIN}</span>
            <span className="spacer" />
            <Button size="sm" onClick={reviewUncertain} disabled={state.loading}>
              Revisar envio
            </Button>
          </div>
        ) : null}

        <div className="chat-scroll-wrap">
          <div
            ref={scrollRef}
            className="chat-scroll"
            onScroll={onScroll}
            aria-live="polite"
            aria-label="Conversa"
          >
            <div className="chat-list">
              {noMessages && state.loading ? (
                <p className="muted chat-loading">Abrindo conversa…</p>
              ) : null}
              {noMessages && !state.loading && !state.session ? (
                <EmptyState
                  icon={<MessageSquare size={38} aria-hidden="true" />}
                  title="Comece uma conversa"
                  description="Peça uma tarefa ao agente."
                >
                  <Button variant="primary" onClick={newConversation} disabled={!connected || state.creating}>
                    <Plus size={15} aria-hidden="true" />
                    Nova conversa
                  </Button>
                </EmptyState>
              ) : null}
              {noMessages && !state.loading && state.session ? (
                <EmptyState
                  title="Nada por aqui ainda"
                  description="Peça uma tarefa ao agente."
                >
                  <Button onClick={() => textareaRef.current?.focus()}>
                    Escrever mensagem
                  </Button>
                </EmptyState>
              ) : null}
              {state.messages.map((msg, index) => (
                <MessageRow
                  key={msg.id}
                  msg={msg}
                  busy={state.busy}
                  answeredIds={state.answeredIds}
                  hasLaterUser={state.messages.slice(index + 1).some((m) => m.role === 'user')}
                  onChoose={choose}
                  onOpenApprovals={openApprovals}
                />
              ))}
            </div>
          </div>
          {!following && !noMessages ? (
            <Button className="chat-to-last" size="sm" onClick={goToLast}>
              <ChevronDown size={15} aria-hidden="true" />
              Ir à última mensagem
            </Button>
          ) : null}
        </div>

        {pendingNote && !state.pending?.uncertain ? (
          <p className="chat-pending-note" role="status">
            {pendingNote}
          </p>
        ) : null}

        <form
          className={`composer chat-composer${state.pending ? ' is-sending' : ''}`}
          onSubmit={(event) => {
            event.preventDefault();
            prepareAndSend(state.draft, null);
          }}
        >
          <div className="chat-composer-inner">
            {state.attachments.length > 0 ? (
              <ul className="chat-attach-row" aria-label="Anexos">
                {state.attachments.map((attachment, index) => (
                  <li key={`${attachment.path}-${index}`} className="chat-attach-chip">
                    {attachment.kind === 'audio' ? (
                      <Mic size={14} aria-hidden="true" />
                    ) : (
                      <ImageIcon size={14} aria-hidden="true" />
                    )}
                    <span className="mono">{basename(attachment.path)}</span>
                    <IconButton
                      label={`Remover anexo ${basename(attachment.path)}`}
                      size="sm"
                      variant="ghost"
                      disabled={blocked}
                      onClick={() => removeAttachment(index)}
                    >
                      <X size={14} aria-hidden="true" />
                    </IconButton>
                  </li>
                ))}
              </ul>
            ) : null}
            {connected && popup ? (
              <div
                className="chat-completions"
                role="listbox"
                id="chat-completions"
                aria-label={popup.kind === 'skill' ? 'Skills' : 'Arquivos'}
              >
                {popup.items.length > 0 ? (
                  popup.items.map((item, index) => {
                    const selected = index === popup.activeIndex;
                    if (item.kind === 'skill') {
                      return (
                        <div
                          key={item.skill.name}
                          id={`chat-completion-opt-${index}`}
                          role="option"
                          aria-selected={selected}
                          className={`chat-completion-opt${selected ? ' is-active' : ''}`}
                          onMouseEnter={() =>
                            setPopup((prev) => (prev ? { ...prev, activeIndex: index } : prev))
                          }
                          onMouseDown={(event) => {
                            event.preventDefault();
                            selectCompletion(index);
                          }}
                        >
                          <span className="mono chat-completion-skill">/skill {item.skill.name}</span>
                          {item.skill.description ? (
                            <span className="chat-completion-desc">
                              {short(item.skill.description, 56)}
                            </span>
                          ) : null}
                        </div>
                      );
                    }
                    const dir = isDirectoryFile(item.file);
                    return (
                      <div
                        key={item.file.path}
                        id={`chat-completion-opt-${index}`}
                        role="option"
                        aria-selected={selected}
                        className={`chat-completion-opt${selected ? ' is-active' : ''}`}
                        onMouseEnter={() =>
                          setPopup((prev) => (prev ? { ...prev, activeIndex: index } : prev))
                        }
                        onMouseDown={(event) => {
                          event.preventDefault();
                          selectCompletion(index);
                        }}
                      >
                        {dir ? (
                          <Folder size={14} aria-hidden="true" />
                        ) : (
                          <File size={14} aria-hidden="true" />
                        )}
                        <span className="mono chat-completion-path">@{item.file.path}</span>
                      </div>
                    );
                  })
                ) : popup.loading ? (
                  <p className="chat-completions-status" role="status">
                    Buscando…
                  </p>
                ) : popup.error ? (
                  <p className="chat-completions-status chat-completions-status--error" role="status">
                    Não foi possível buscar: {popup.error}
                  </p>
                ) : (
                  <p className="chat-completions-status">
                    Nenhum resultado{popup.query ? ` para “${popup.query}”` : ''}
                  </p>
                )}
              </div>
            ) : null}
            <div className="chat-composer-row">
              <IconButton
                label="Anexar imagem ou áudio"
                onClick={attach}
                disabled={blocked || state.attachments.length >= 4 || !connected}
              >
                <Paperclip size={18} aria-hidden="true" />
              </IconButton>
              <label className="sr-only" htmlFor="chat-composer">
                Mensagem para o agente
              </label>
              <textarea
                id="chat-composer"
                ref={textareaRef}
                rows={1}
                value={state.draft}
                disabled={blocked || !connected}
                title="Enter envia · Shift+Enter quebra linha"
                role="combobox"
                aria-haspopup="listbox"
                aria-autocomplete="list"
                aria-expanded={connected && popup !== null}
                aria-controls="chat-completions"
                aria-activedescendant={
                  connected && popup && popup.items.length > 0
                    ? `chat-completion-opt-${popup.activeIndex}`
                    : undefined
                }
                placeholder={
                  state.busy
                    ? 'Aguardando a resposta…'
                    : 'Mensagem para o kAI'
                }
                onChange={(event) => {
                  update((s) => ({ ...s, draft: event.target.value }));
                  refreshCompletions(
                    event.target.value,
                    event.target.selectionStart ?? event.target.value.length,
                  );
                }}
                onSelect={(event) =>
                  refreshCompletions(
                    event.currentTarget.value,
                    event.currentTarget.selectionStart ?? event.currentTarget.value.length,
                  )
                }
                onBlur={() => setPopup(null)}
                onKeyDown={(event) => {
                  const composing = event.nativeEvent.isComposing;
                  const current = popupRef.current;
                  if (!composing && current && connected) {
                    if (event.key === 'Escape') {
                      event.preventDefault();
                      dismissCompletions();
                      return;
                    }
                    if (current.items.length > 0) {
                      if (event.key === 'ArrowDown') {
                        event.preventDefault();
                        moveCompletion(1);
                        return;
                      }
                      if (event.key === 'ArrowUp') {
                        event.preventDefault();
                        moveCompletion(-1);
                        return;
                      }
                      if (event.key === 'Enter' && !event.shiftKey) {
                        event.preventDefault();
                        selectCompletion(current.activeIndex);
                        return;
                      }
                      if (event.key === 'Tab' && !event.shiftKey) {
                        event.preventDefault();
                        selectCompletion(current.activeIndex);
                        return;
                      }
                    }
                  }
                  if (event.key === 'Enter' && !event.shiftKey && !composing) {
                    event.preventDefault();
                    prepareAndSend(state.draft, null);
                  }
                }}
              />
              {state.busy ? (
                <Button
                  variant="danger"
                  size="icon"
                  onClick={cancelRun}
                  disabled={state.cancelling || !state.runId || !connected}
                  aria-label="Cancelar execução"
                  title="Cancelar execução"
                >
                  <Square size={17} aria-hidden="true" />
                </Button>
              ) : (
                <Button
                  variant="primary"
                  size="icon"
                  type="submit"
                  disabled={!canSend}
                  aria-label="Enviar mensagem"
                  title="Enviar mensagem (Enter)"
                >
                  <Send size={18} aria-hidden="true" />
                </Button>
              )}
            </div>
            <p className="chat-composer-hint">use / para skills e @ para arquivos</p>
          </div>
        </form>
      </div>
    </div>
  );
}
