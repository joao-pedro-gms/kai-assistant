// Sessões: lista com busca local (session.list), detalhes (session.get),
// renomear inline (session.rename), criar (session.create) e abrir na
// Conversa. O daemon não tem exclusão de sessão: nenhum botão inventa isso.

import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { Layers, Plus, RefreshCw } from 'lucide-react';
import { Badge, Button, Card, EmptyState, Field, Input, Panel } from '../components/ui';
import { rpc as bridgeRpc } from '../lib/bridge';
import { short } from '../lib/fmt';
import {
  createSession,
  createdSessionId,
  formatDateTimePtBr,
  getSession,
  renameSession,
  saveSelectedSessionId,
  shortSessionId,
  turnCountLabel,
  turnWho,
  visibleSessions,
  type RpcFn,
  type SessionDetail,
  type SessionInfo,
} from '../lib/sessions';
import { useApp } from '../lib/store';

const rpcFn: RpcFn = (method, params) => bridgeRpc(method, params);

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function Banner({ text, onRetry }: { text: string; onRetry?: () => void }) {
  return (
    <div className="banner banner--error" role="alert">
      <span>{text}</span>
      {onRetry ? (
        <Button size="sm" onClick={onRetry}>
          Tentar novamente
        </Button>
      ) : null}
    </div>
  );
}

export function Sessions() {
  const { connection, navigate, toast } = useApp();
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [query, setQuery] = useState('');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<SessionDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState('');
  const [editingId, setEditingId] = useState<string | null>(null);
  const [renameText, setRenameText] = useState('');
  const [renameError, setRenameError] = useState('');
  const [creating, setCreating] = useState(false);
  const listRequest = useRef(0);
  const detailRequest = useRef(0);

  const visible = useMemo(() => visibleSessions(sessions, query), [sessions, query]);
  const selectedRow = sessions.find((s) => s.id === selectedId) ?? null;
  const actionsDisabled = !connection.connected || loading;

  const refresh = useCallback(async () => {
    const request = ++listRequest.current;
    setLoading(true);
    setError('');
    try {
      const list = await bridgeRpc<SessionInfo[]>('session.list', {});
      if (request !== listRequest.current) return;
      setSessions(Array.isArray(list) ? list : []);
    } catch (caught) {
      if (request === listRequest.current) {
        setError(`Não foi possível listar as sessões: ${errorText(caught)}`);
      }
    } finally {
      if (request === listRequest.current) setLoading(false);
    }
  }, []);

  const loadDetail = useCallback(async (id: string) => {
    const request = ++detailRequest.current;
    setDetailLoading(true);
    setDetailError('');
    try {
      const loaded = await getSession(rpcFn, id);
      if (request !== detailRequest.current) return;
      setDetail(loaded);
    } catch (caught) {
      if (request === detailRequest.current) {
        setDetailError(`Não foi possível carregar os detalhes: ${errorText(caught)}`);
      }
    } finally {
      if (request === detailRequest.current) setDetailLoading(false);
    }
  }, []);

  // Ao entrar (e ao conectar), relê a lista do daemon.
  useEffect(() => {
    void refresh();
  }, [refresh, connection.connected]);

  const selectSession = useCallback(
    (id: string) => {
      setSelectedId(id);
      setDetail(null);
      setDetailError('');
      void loadDetail(id);
    },
    [loadDetail],
  );

  const closeDetails = useCallback(() => {
    detailRequest.current += 1;
    setSelectedId(null);
    setDetail(null);
    setDetailLoading(false);
    setDetailError('');
  }, []);

  const openInChat = useCallback(
    (id: string) => {
      // A Conversa (fase 2) lê a sessão escolhida deste estado compartilhado.
      saveSelectedSessionId(id);
      try {
        window.dispatchEvent(
          new CustomEvent('kai:open-session', { detail: { session_id: id } }),
        );
      } catch {
        // Plataforma sem CustomEvent: o sessionStorage acima já basta.
      }
      navigate('chat');
    },
    [navigate],
  );

  const handleCreate = useCallback(async () => {
    setCreating(true);
    setError('');
    try {
      const created = await createSession(rpcFn);
      toast('success', 'Sessão criada.');
      await refresh();
      const id = createdSessionId(created);
      if (id) selectSession(id);
    } catch (caught) {
      setError(`Não foi possível criar a sessão: ${errorText(caught)}`);
    } finally {
      setCreating(false);
    }
  }, [refresh, selectSession, toast]);

  const startRename = useCallback((session: SessionInfo) => {
    setEditingId(session.id);
    setRenameText(session.title);
    setRenameError('');
  }, []);

  const submitRename = useCallback(
    async (event: FormEvent, session: SessionInfo) => {
      event.preventDefault();
      const title = renameText.trim();
      if (!title) {
        setRenameError('Digite o novo título antes de renomear.');
        return;
      }
      try {
        await renameSession(rpcFn, session.id, title);
        setSessions((current) =>
          current.map((s) => (s.id === session.id ? { ...s, title } : s)),
        );
        setEditingId(null);
        setRenameError('');
        toast('success', 'Sessão renomeada.');
        if (selectedId === session.id) void loadDetail(session.id);
      } catch (caught) {
        setRenameError(`Não foi possível renomear a sessão: ${errorText(caught)}`);
      }
    },
    [loadDetail, renameText, selectedId, toast],
  );

  const previewTurns = detail ? detail.turns.slice(-5) : [];
  const detailSession = detail?.session ?? null;
  const detailTitle = detailSession?.title || selectedRow?.title || '';

  const countText = loading
    ? 'Carregando…'
    : query.trim()
      ? `${visible.length} de ${sessions.length} sessões`
      : `${sessions.length} ${sessions.length === 1 ? 'sessão' : 'sessões'}`;

  return (
    <div className="page">
      {error ? <Banner text={error} onRetry={() => void refresh()} /> : null}
      <div className={selectedId ? 'sessions-layout' : undefined}>
        <Panel
          title="Sessões"
          action={
            <>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => void refresh()}
                disabled={!connection.connected || loading}
              >
                <RefreshCw size={15} aria-hidden="true" /> Atualizar
              </Button>
              <Button
                size="sm"
                variant="primary"
                onClick={() => void handleCreate()}
                disabled={actionsDisabled || creating}
              >
                <Plus size={15} aria-hidden="true" /> Nova sessão
              </Button>
            </>
          }
        >
          <p className="screen-lead">Abra, renomeie ou crie sessões.</p>
          <Field label="Buscar sessões" htmlFor="sessions-search" hint="Título, pasta ou id.">
            <Input
              id="sessions-search"
              type="search"
              autoFocus
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Filtrar sessões…"
            />
          </Field>
          <p className="mono muted" style={{ margin: 0 }} aria-live="polite">
            {countText}
          </p>
          {!connection.connected ? (
            <p className="muted" style={{ margin: 0 }} role="status">
              Daemon desconectado: as ações de sessão ficam indisponíveis até reconectar.
            </p>
          ) : null}

          {loading && sessions.length === 0 ? (
            <p role="status" style={{ margin: 0 }}>
              Carregando sessões…
            </p>
          ) : sessions.length === 0 && !error ? (
            <EmptyState
              icon={<Layers size={38} aria-hidden="true" />}
              title="Nenhuma sessão ainda"
              description="Crie uma sessão para começar uma conversa com o agente neste workspace."
            >
              <Button
                onClick={() => void handleCreate()}
                disabled={actionsDisabled || creating}
              >
                <Plus size={16} aria-hidden="true" /> Nova sessão
              </Button>
            </EmptyState>
          ) : visible.length === 0 ? (
            <EmptyState
              icon={<Layers size={38} aria-hidden="true" />}
              title="Nenhuma sessão encontrada"
              description="Nenhuma sessão bate com o termo de busca. Tente outro texto ou limpe o filtro."
            >
              <Button onClick={() => setQuery('')}>Limpar busca</Button>
            </EmptyState>
          ) : (
            <div className="session-list stagger">
              {visible.map((session) => {
                const editing = editingId === session.id;
                const selected = session.id === selectedId;
                return (
                  <Card key={session.id} className={`lift${selected ? ' session-card--selected' : ''}`}>
                    <div className="session-row-head">
                      <strong>{session.title || 'Sem título'}</strong>
                      {session.profile && session.profile !== 'interactive' ? (
                        <Badge tone="info">{session.profile}</Badge>
                      ) : null}
                      <span className="mono muted" title={session.id}>
                        {shortSessionId(session.id)}
                      </span>
                    </div>
                    <p className="mono muted session-cwd">{session.cwd}</p>
                    <p className="muted" style={{ margin: 0 }}>
                      {turnCountLabel(session.turn_count)}
                      {session.updated_at
                        ? ` · atualizado em ${formatDateTimePtBr(session.updated_at)}`
                        : ''}
                      {` · controle: ${session.controller || 'ninguém'}`}
                    </p>

                    {editing ? (
                      <form
                        className="inline-rename"
                        onSubmit={(event) => void submitRename(event, session)}
                      >
                        <Field
                          label="Novo título"
                          htmlFor={`rename-${session.id}`}
                          error={renameError || undefined}
                        >
                          <Input
                            id={`rename-${session.id}`}
                            value={renameText}
                            autoFocus
                            onChange={(event) => setRenameText(event.target.value)}
                            onKeyDown={(event) => {
                              if (event.key === 'Escape') {
                                setEditingId(null);
                                setRenameError('');
                              }
                            }}
                            placeholder={session.title}
                          />
                        </Field>
                        <div className="row-actions">
                          <Button type="submit" size="sm" disabled={actionsDisabled}>
                            Salvar
                          </Button>
                          <Button
                            size="sm"
                            onClick={() => {
                              setEditingId(null);
                              setRenameError('');
                            }}
                          >
                            Cancelar
                          </Button>
                        </div>
                      </form>
                    ) : (
                      <div className="row-actions">
                        <Button
                          size="sm"
                          onClick={() => selectSession(session.id)}
                          disabled={actionsDisabled}
                          aria-pressed={selected}
                        >
                          Detalhes
                        </Button>
                        <Button
                          size="sm"
                          onClick={() => openInChat(session.id)}
                          disabled={actionsDisabled}
                        >
                          Abrir no chat
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          onClick={() => startRename(session)}
                          disabled={actionsDisabled}
                        >
                          Renomear
                        </Button>
                      </div>
                    )}
                  </Card>
                );
              })}
            </div>
          )}
        </Panel>

        {selectedId ? (
          <Panel
            title="Detalhes da sessão"
            meta={shortSessionId(selectedId)}
            action={
              <Button size="sm" variant="ghost" onClick={closeDetails}>
                Fechar
              </Button>
            }
          >
            {detailLoading ? (
              <p role="status" style={{ margin: 0 }}>
                Carregando detalhes…
              </p>
            ) : detailError ? (
              <Banner text={detailError} onRetry={() => void loadDetail(selectedId)} />
            ) : detailSession || selectedRow ? (
              <>
                <p className="title" style={{ margin: 0 }}>
                  {detailTitle || 'Sem título'}
                </p>
                <div className="kv-rows">
                  <div className="kv-row">
                    <b>ID</b>
                    <code>{selectedId}</code>
                  </div>
                  <div className="kv-row">
                    <b>Resumo</b>
                    <span>{detailSession?.summary || selectedRow?.summary || 'Sem resumo'}</span>
                  </div>
                  <div className="kv-row">
                    <b>Perfil</b>
                    <span className="mono">{detailSession?.profile || selectedRow?.profile || '—'}</span>
                  </div>
                  <div className="kv-row">
                    <b>Controle</b>
                    <span>{detailSession?.controller || selectedRow?.controller || 'ninguém'}</span>
                  </div>
                  <div className="kv-row">
                    <b>Pasta</b>
                    <code>{detailSession?.cwd || selectedRow?.cwd || '—'}</code>
                  </div>
                  <div className="kv-row">
                    <b>Criada</b>
                    <span className="mono">
                      {formatDateTimePtBr(detailSession?.created_at || selectedRow?.created_at || '')}
                    </span>
                  </div>
                  <div className="kv-row">
                    <b>Atualizada</b>
                    <span className="mono">
                      {formatDateTimePtBr(detailSession?.updated_at || selectedRow?.updated_at || '')}
                    </span>
                  </div>
                </div>
                <div className="row-actions">
                  <Button
                    size="sm"
                    onClick={() => openInChat(selectedId)}
                    disabled={!connection.connected}
                  >
                    Abrir no chat
                  </Button>
                  <Button
                    size="sm"
                    onClick={() => void loadDetail(selectedId)}
                    disabled={!connection.connected || detailLoading}
                  >
                    <RefreshCw size={15} aria-hidden="true" /> Atualizar
                  </Button>
                </div>

                <div>
                  <h3 className="label" style={{ margin: '0 0 8px' }}>
                    Turnos recentes ({previewTurns.length}
                    {detail && detail.turns.length > previewTurns.length
                      ? ` de ${detail.turns.length}`
                      : ''}
                    )
                  </h3>
                  {previewTurns.length === 0 ? (
                    <p className="muted" style={{ margin: 0 }}>
                      Esta sessão ainda não tem mensagens.
                    </p>
                  ) : (
                    <div className="turn-list">
                      {previewTurns.map((turn, index) => (
                        <div key={`${turn.created_at}-${index}`} className="turn-item">
                          <span className="label soft">
                            {turnWho(turn.role)} · {formatDateTimePtBr(turn.created_at)}
                          </span>
                          <p style={{ margin: '2px 0 0' }}>{short(turn.content, 600)}</p>
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                {detail && detail.pending_approvals.length > 0 ? (
                  <div>
                    <h3 className="label" style={{ margin: '0 0 8px' }}>
                      Aprovações pendentes ({detail.pending_approvals.length})
                    </h3>
                    <div className="turn-list">
                      {detail.pending_approvals.map((approval, index) => (
                        <div key={`${approval.tool}-${index}`} className="session-inline-row">
                          <Badge tone="warn">{approval.tool}</Badge>
                          <span>{approval.summary}</span>
                          <span className="mono muted">
                            {formatDateTimePtBr(approval.created_at)}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                ) : null}

                {detail && detail.recent_actions.length > 0 ? (
                  <div>
                    <h3 className="label" style={{ margin: '0 0 8px' }}>
                      Ações recentes ({detail.recent_actions.length})
                    </h3>
                    <div className="turn-list">
                      {detail.recent_actions.map((action, index) => (
                        <div key={`${action.tool}-${index}`} className="turn-item">
                          <span className="session-inline-row">
                            <Badge
                              tone={
                                action.decision === 'deny' || action.decision === 'denied'
                                  ? 'bad'
                                  : 'ok'
                              }
                            >
                              {action.tool}
                            </Badge>
                            <span>{action.summary}</span>
                          </span>
                          <span className="mono muted">
                            {[action.decision, action.status, action.created_at
                              ? formatDateTimePtBr(action.created_at)
                              : '']
                              .filter(Boolean)
                              .join(' · ')}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                ) : null}
              </>
            ) : (
              <p className="muted" style={{ margin: 0 }}>
                Selecione uma sessão para ver o histórico.
              </p>
            )}
          </Panel>
        ) : null}
      </div>
    </div>
  );
}
