// Tela de aprovações: o único lugar da GUI que decide uma Ação. Cada
// pendente é um carimbo (cabeçalho âmbar com risco, comando em mono e dois
// botões grandes). Widgets do modelo nunca decidem nada aqui.

import { useCallback, useEffect, useRef, useState } from 'react';
import { Check, RefreshCw, ShieldCheck, Terminal, TriangleAlert, X } from 'lucide-react';
import { Badge, Button, EmptyState, useLoadOnConnect } from '../components/ui';
import * as bridge from '../lib/bridge';
import { dayTime, short } from '../lib/fmt';
import type { ApprovalInfo } from '../lib/protocol';
import { useApp } from '../lib/store';
import {
  decideParams,
  pendingApprovals,
  riskOf,
  type Decision,
  type DecisionScope,
  type Risk,
} from './approvalsLogic';
import './approvals.css';

interface Stamp {
  id: string;
  label: 'APROVADO' | 'NEGADO';
}

function riskLabel(risk: Risk): string {
  return risk === 'allow' ? 'Allow' : risk === 'deny' ? 'Deny' : 'Ask';
}

function riskClass(risk: Risk): string {
  return risk === 'allow' ? 'risk--allow' : risk === 'deny' ? 'risk--deny' : 'risk--ask';
}

export function Approvals() {
  const { connection, navigate, prefs } = useApp();
  const connected = connection.connected;
  const [items, setItems] = useState<ApprovalInfo[]>([]);
  const [sendingIds, setSendingIds] = useState<ReadonlySet<string>>(new Set());
  const [loading, setLoading] = useState(false);
  const [listError, setListError] = useState('');
  const [error, setError] = useState('');
  const [stamps, setStamps] = useState<Stamp[]>([]);
  const connectedRef = useRef(connected);
  connectedRef.current = connected;
  const ackedRef = useRef<Set<string>>(new Set());
  const sendingRef = useRef<Set<string>>(new Set());
  const loadingRef = useRef(false);
  const queuedRef = useRef(false);
  const stampTimersRef = useRef<Map<string, number>>(new Map());

  const play = useCallback(
    (kind: string) => {
      if (prefs.sounds) bridge.playSound(kind, prefs.volume);
    },
    [prefs.sounds, prefs.volume],
  );

  const refresh = useCallback(() => {
    if (loadingRef.current) {
      queuedRef.current = true;
      return;
    }
    loadingRef.current = true;
    setLoading(true);
    setListError('');
    bridge
      .rpc<ApprovalInfo[]>('approval.list', {})
      .then((list) => {
        const pending = pendingApprovals(Array.isArray(list) ? list : [], ackedRef.current);
        setItems((current) => {
          // Um envio em andamento não some da tela antes do ACK da decisão.
          const extras = current.filter(
            (item) =>
              sendingRef.current.has(item.id) && !pending.some((p) => p.id === item.id),
          );
          return [...pending, ...extras];
        });
      })
      .catch((error: unknown) => {
        if (!connectedRef.current) return; // o aviso de desconexão já explica
        const message = error instanceof Error ? error.message : String(error);
        setListError(`Não foi possível buscar aprovações: ${message}. Tente atualizar.`);
        play('error');
      })
      .finally(() => {
        loadingRef.current = false;
        setLoading(false);
        if (queuedRef.current) {
          queuedRef.current = false;
          refresh();
        }
      });
  }, [play]);

  // Ao entrar na tela, ao reconectar e a cada evento relevante, relê a lista.
  useLoadOnConnect(refresh);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void bridge
      .listenEvents((event) => {
        if (
          event.kind === 'approval.requested' ||
          event.kind === 'tool.decision' ||
          event.kind === 'run.finished' ||
          event.kind === 'run.error'
        ) {
          refresh();
        }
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
  }, [refresh]);

  useEffect(() => {
    const timers = stampTimersRef.current;
    return () => {
      for (const timer of timers.values()) window.clearTimeout(timer);
      timers.clear();
    };
  }, []);

  const showStamp = useCallback((stamp: Stamp) => {
    setStamps((current) => [...current.filter((item) => item.id !== stamp.id), stamp]);
    // Carimbo repetido para o mesmo id: o timer anterior é cancelado em vez
    // de empilhar — só o mais recente decide quando o carimbo sai.
    const previous = stampTimersRef.current.get(stamp.id);
    if (previous !== undefined) window.clearTimeout(previous);
    const timer = window.setTimeout(() => {
      // Ao disparar, o timer sai do mapa: disparados não se acumulam.
      stampTimersRef.current.delete(stamp.id);
      setStamps((current) => current.filter((item) => item.id !== stamp.id));
    }, 4000);
    stampTimersRef.current.set(stamp.id, timer);
  }, []);

  const decide = useCallback(
    (approval: ApprovalInfo, decision: Decision, scope: DecisionScope) => {
      const params = decideParams(approval.id, decision, scope);
      if (!params || sendingRef.current.has(approval.id) || !connection.connected) return;
      sendingRef.current.add(approval.id);
      setSendingIds(new Set(sendingRef.current));
      setError('');
      bridge
        .rpc('approval.decide', params)
        .then(() => {
          ackedRef.current.add(approval.id);
          sendingRef.current.delete(approval.id);
          setSendingIds(new Set(sendingRef.current));
          setItems((current) => current.filter((item) => item.id !== approval.id));
          setError('');
          showStamp({ id: approval.id, label: decision === 'approve' ? 'APROVADO' : 'NEGADO' });
        })
        .catch((error: unknown) => {
          sendingRef.current.delete(approval.id);
          setSendingIds(new Set(sendingRef.current));
          const message = error instanceof Error ? error.message : String(error);
          setError(
            `Decisão ${approval.id} não confirmada: ${message}. A lista será atualizada para verificar se o pedido continua pendente.`,
          );
          play('error');
        })
        .finally(() => {
          // O daemon pode ainda listar o pedido por um instante: relê a lista.
          refresh();
        });
    },
    [connection.connected, play, refresh, showStamp],
  );

  const risk = (approval: ApprovalInfo) => riskOf(approval);

  return (
    <div className="approvals-screen">
      <div className="approvals-col">
        <header className="approvals-head">
          <div>
            <h2 className="headline">Aprovações pendentes</h2>
            <p className="screen-lead approvals-sub">Decida o que o agente pode executar.</p>
            <details className="screen-details">
              <summary>Como funciona</summary>
              <p>
                São as ações que a política mandou perguntar. Nada aqui é decidido pelo modelo:
                aprovar uma vez vale só para esta execução; aprovar nesta sessão vale para esta
                ação e as iguais até a sessão terminar.
              </p>
            </details>
          </div>
          <span className="spacer" />
          {items.length > 0 ? <Badge tone="warn">{items.length} pendente(s)</Badge> : null}
          <Button size="sm" onClick={refresh} disabled={loading || !connected}>
            <RefreshCw size={15} aria-hidden="true" />
            Atualizar
          </Button>
        </header>

        {!connected ? (
          <div className="approvals-banner approvals-banner--warn" role="status">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>
              Daemon desconectado{connection.note ? ` — ${connection.note}` : ''}. As decisões ficam
              desabilitadas até reconectar.
            </span>
          </div>
        ) : null}

        {listError ? (
          <div className="approvals-banner approvals-banner--error" role="alert">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>{listError}</span>
            <span className="spacer" />
            <Button size="sm" onClick={refresh} disabled={loading}>
              Atualizar
            </Button>
          </div>
        ) : null}

        {error ? (
          <div className="approvals-banner approvals-banner--error" role="alert">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>{error}</span>
            <span className="spacer" />
            <Button size="sm" onClick={refresh} disabled={loading || !connected}>
              Atualizar
            </Button>
          </div>
        ) : null}

        {loading && items.length === 0 ? <p className="muted">Buscando aprovações…</p> : null}

        {stamps.length > 0 ? (
          <div className="approvals-stamps" aria-label="Decisões aplicadas">
            {stamps.map((stamp) => (
              <span
                key={stamp.id}
                className={`stamp ${stamp.label === 'APROVADO' ? 'stamp--ok' : 'stamp--no'}`}
                data-impeccable-ignore="bounce-easing"
              >
                {stamp.label}
              </span>
            ))}
          </div>
        ) : null}

        <div className="approvals-scroll stagger">
          {items.length === 0 && !loading && !listError ? (
            <EmptyState
              icon={<ShieldCheck size={38} aria-hidden="true" />}
              title="Nenhuma aprovação pendente"
              description="Quando uma ação sensível precisar da sua confirmação, ela aparece aqui como um carimbo para aprovar ou negar."
            >
              <Button variant="primary" onClick={() => navigate('chat')}>
                Ir para a conversa
              </Button>
              <Button variant="ghost" onClick={refresh} disabled={loading || !connected}>
                <RefreshCw size={15} aria-hidden="true" /> Atualizar
              </Button>
            </EmptyState>
          ) : null}

          {items.map((approval) => {
            const sending = sendingIds.has(approval.id);
            const disabled = sending || !connected;
            const currentRisk = risk(approval);
            return (
              <article
                key={approval.id}
                className={`approval-card${sending ? ' approval-card--deciding' : ''}`}
                aria-label={`Aprovação: ${approval.tool}, sessão ${short(approval.session_id, 18)}, pedido ${approval.id}`}
              >
                <div className="approval-card-head">
                  <ShieldCheck size={16} aria-hidden="true" />
                  <span className="label">Ação aguardando decisão</span>
                  <span className="spacer" />
                  <span className={`risk ${riskClass(currentRisk)}`}>{riskLabel(currentRisk)}</span>
                </div>
                <div className="approval-card-body">
                  <div className="approval-tool-row">
                    <Terminal size={15} aria-hidden="true" />
                    <span className="mono approval-tool">{approval.tool}</span>
                    <Badge tone="warn">pendente</Badge>
                  </div>
                  <div className="approval-cmd" role="group" aria-label="Resumo da ação">
                    <code>{approval.summary}</code>
                  </div>
                  <p className="mono muted approval-meta">
                    Sessão {short(approval.session_id, 18)} · {dayTime(approval.created_at)} · Pedido{' '}
                    {approval.id}
                  </p>
                  {sending ? (
                    <p className="mono muted" role="status">
                      Enviando decisão…
                    </p>
                  ) : null}
                  <div className="approval-actions-main">
                    <Button
                      variant="primary"
                      disabled={disabled}
                      aria-label={`Aprovar uma vez o pedido ${approval.id}`}
                      title="Permitir só esta execução"
                      onClick={() => decide(approval, 'approve', 'once')}
                    >
                      <Check size={17} aria-hidden="true" />
                      {sending ? 'Enviando…' : 'Aprovar'}
                    </Button>
                    <Button
                      variant="danger"
                      disabled={disabled}
                      aria-label={`Negar o pedido ${approval.id}`}
                      title="Negar esta ação"
                      onClick={() => decide(approval, 'deny', 'once')}
                    >
                      <X size={17} aria-hidden="true" />
                      {sending ? 'Enviando…' : 'Negar'}
                    </Button>
                  </div>
                  <Button
                    className="approval-action-session"
                    disabled={disabled}
                    aria-label={`Aprovar nesta sessão o pedido ${approval.id}`}
                    title="Permitir esta ação e as iguais até o fim da sessão"
                    onClick={() => decide(approval, 'approve', 'session')}
                  >
                    Aprovar nesta sessão
                  </Button>
                </div>
              </article>
            );
          })}
        </div>
      </div>
    </div>
  );
}
