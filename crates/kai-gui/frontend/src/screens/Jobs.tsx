// Jobs: tarefas agendadas do daemon — listar (`job.list`), criar
// (`job.add`) e desativar (`job.cancel`, que desativa), mais as sessões
// para escolher no formulário (`session.list`). O protocolo não tem
// reativar, executar agora nem remover, então a tela não oferece.
// Porte de `src/screens/jobs.rs` + `ui/screens/jobs.slint` da GUI antiga.

import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from 'react';
import { Ban, Clock, MessageSquare, RefreshCw } from 'lucide-react';
import {
  Badge,
  Button,
  EmptyState,
  Field,
  Input,
  Panel,
  Select,
  Textarea,
  useLoadOnConnect,
} from '../components/ui';
import { rpc } from '../lib/bridge';
import { short } from '../lib/fmt';
import {
  buildJobParams,
  DEFAULT_INTERVAL_UNIT,
  INTERVAL_UNITS,
  jobAttemptLabel,
  jobIntervalLabel,
  jobLastLabel,
  jobNextLabel,
  jobSessionLabel,
  nowSecs,
  type JobInfo,
  type SessionInfo,
} from '../lib/jobs';
import { useApp } from '../lib/store';
import { saveSelectedSessionId } from '../lib/sessions';

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function Notice({ level, children }: { level: 'error' | 'success'; children: ReactNode }) {
  const border = level === 'error' ? 'var(--tomato)' : 'var(--success)';
  return (
    <div
      role={level === 'error' ? 'alert' : 'status'}
      style={{
        border: `2px solid ${border}`,
        padding: '10px 12px',
        fontSize: 13,
        overflowWrap: 'anywhere',
      }}
    >
      {children}
    </div>
  );
}

export function Jobs() {
  const { connection, openChatSession, toast } = useApp();
  const [jobs, setJobs] = useState<JobInfo[]>([]);
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [listError, setListError] = useState('');
  const [sessionsError, setSessionsError] = useState('');
  const [loadedAt, setLoadedAt] = useState(() => nowSecs());

  // Formulário de criação.
  const [name, setName] = useState('');
  const [prompt, setPrompt] = useState('');
  const [intervalText, setIntervalText] = useState('1');
  const [unitId, setUnitId] = useState<string>(DEFAULT_INTERVAL_UNIT);
  const [sessionId, setSessionId] = useState('');
  const [creating, setCreating] = useState(false);
  const [formError, setFormError] = useState('');
  const [intervalError, setIntervalError] = useState('');
  const [createNotice, setCreateNotice] = useState('');
  const [cancellingId, setCancellingId] = useState<string | null>(null);

  const loadJobs = useCallback(async () => {
    try {
      const list = await rpc<JobInfo[]>('job.list', {});
      setJobs(Array.isArray(list) ? list : []);
      setLoadedAt(nowSecs());
      setListError('');
    } catch (e) {
      setListError(`Não foi possível listar os jobs: ${errText(e)}`);
    }
  }, []);

  const loadSessions = useCallback(async () => {
    try {
      const list = await rpc<SessionInfo[]>('session.list', {});
      setSessions(Array.isArray(list) ? list : []);
      setSessionsError('');
    } catch (e) {
      // Sem sessões, o formulário segue com a opção "nenhuma".
      setSessionsError(`Não foi possível listar as sessões: ${errText(e)}`);
    }
  }, []);

  const refresh = useCallback(async () => {
    setLoading(true);
    setListError('');
    await Promise.all([loadJobs(), loadSessions()]);
    setLoading(false);
  }, [loadJobs, loadSessions]);

  useLoadOnConnect(refresh);

  // Mantém a sessão escolhida só enquanto ela existir na lista.
  useEffect(() => {
    if (sessionId && sessions.length > 0 && !sessions.some((s) => s.id === sessionId)) {
      setSessionId('');
    }
  }, [sessionId, sessions]);

  const onCreate = async (event: FormEvent) => {
    event.preventDefault();
    if (creating) return;
    setFormError('');
    setIntervalError('');
    setCreateNotice('');
    const built = buildJobParams({ name, prompt, intervalText, unitId, sessionId });
    if (!built.ok) {
      if (built.intervalError) {
        setIntervalError(built.intervalError);
        document.getElementById('job-interval')?.focus();
      } else {
        setFormError(built.error);
      }
      return;
    }
    // Como na GUI antiga: só limpa o que não foi mexido depois do envio.
    const submittedName = name;
    const submittedPrompt = prompt;
    setCreating(true);
    try {
      const created = await rpc<{ name?: string }>('job.add', built.params);
      setCreating(false);
      setName((current) => (current === submittedName ? '' : current));
      setPrompt((current) => (current === submittedPrompt ? '' : current));
      const createdName = created?.name || built.params.name;
      setCreateNotice(`Job “${createdName}” criado.`);
      toast('success', `Job “${createdName}” criado.`);
      void refresh();
    } catch (e) {
      // O formulário fica como estava: o erro não apaga o que foi digitado.
      setCreating(false);
      setFormError(`Não foi possível criar o job: ${errText(e)}`);
    }
  };

  const onDisable = async (job: JobInfo) => {
    if (cancellingId) return;
    setListError('');
    setCancellingId(job.id);
    try {
      const res = await rpc<{ ok?: boolean }>('job.cancel', { job_id: job.id });
      if (res?.ok === false) {
        setListError('O daemon não encontrou esse job.');
      } else {
        toast('info', 'Job desativado.');
      }
    } catch (e) {
      setListError(`Não foi possível desativar o job: ${errText(e)}`);
    } finally {
      setCancellingId(null);
      void loadJobs();
    }
  };

  const focusName = () => {
    const el = document.getElementById('job-name');
    el?.scrollIntoView({ block: 'center' });
    el?.focus();
  };

  return (
    <div className="page">
      <Panel title="Novo job" meta="agendamento">
        <p className="screen-lead">O kAI roda o prompt no intervalo, sem você precisar abrir nada.</p>
        {!connection.connected ? (
          <Notice level="error">
            Daemon desconectado — não dá para criar jobs agora. {connection.note ?? ''}
          </Notice>
        ) : null}
        <form onSubmit={onCreate} style={{ display: 'grid', gap: 12 }}>
          <Field label="Nome do job" htmlFor="job-name">
            <Input
              id="job-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="ex.: resumo diário"
              disabled={creating}
            />
          </Field>
          <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
            <div style={{ flex: '1 1 160px' }}>
              <Field
                label="Intervalo"
                htmlFor="job-interval"
                error={intervalError || undefined}
                hint={intervalError ? undefined : 'Mínimo: 5 segundos.'}
              >
                <Input
                  id="job-interval"
                  inputMode="numeric"
                  value={intervalText}
                  onChange={(e) => {
                    setIntervalText(e.target.value);
                    setIntervalError('');
                  }}
                  placeholder="1"
                  disabled={creating}
                />
              </Field>
            </div>
            <div style={{ flex: '1 1 160px' }}>
              <Field label="Unidade" htmlFor="job-unit">
                <Select
                  id="job-unit"
                  value={unitId}
                  onChange={(e) => setUnitId(e.target.value)}
                  disabled={creating}
                >
                  {INTERVAL_UNITS.map((u) => (
                    <option key={u.id} value={u.id}>
                      {u.label.toLowerCase()}
                    </option>
                  ))}
                </Select>
              </Field>
            </div>
          </div>
          <Field label="Prompt do job" htmlFor="job-prompt">
            <Textarea
              id="job-prompt"
              rows={3}
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder="O que o kAI deve fazer a cada execução"
              disabled={creating}
            />
          </Field>
          <Field
            label="Sessão"
            htmlFor="job-session"
            hint={
              sessionsError
                ? sessionsError
                : 'Sem sessão, o daemon abre uma nova a cada execução.'
            }
          >
            <Select
              id="job-session"
              value={sessionId}
              onChange={(e) => setSessionId(e.target.value)}
              disabled={creating}
            >
              <option value="">nenhuma — nova sessão automática</option>
              {sessions.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.title || s.id}
                </option>
              ))}
            </Select>
          </Field>
          <p className="mono muted" style={{ margin: 0, fontSize: 12 }}>
            Perfil: job (definido pelo daemon).
          </p>
          {creating ? (
            <p className="mono muted" style={{ margin: 0 }} role="status">
              Criando job…
            </p>
          ) : null}
          {formError ? <Notice level="error">{formError}</Notice> : null}
          {createNotice ? <Notice level="success">{createNotice}</Notice> : null}
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <Button type="submit" variant="primary" disabled={creating || !connection.connected}>
              {creating ? 'Criando…' : 'Criar job'}
            </Button>
          </div>
        </form>
      </Panel>

      <Panel
        title="Jobs agendados"
        meta={loading ? 'buscando…' : `${jobs.length} job(s)`}
        action={
          <Button size="sm" variant="ghost" onClick={() => void refresh()} disabled={loading}>
            <RefreshCw size={15} aria-hidden="true" /> Atualizar
          </Button>
        }
      >
        {listError ? <Notice level="error">{listError}</Notice> : null}
        {loading && jobs.length === 0 ? (
          <p className="mono muted" style={{ margin: 0 }} role="status">
            Buscando jobs…
          </p>
        ) : jobs.length === 0 && !listError ? (
          <EmptyState
            icon={<Clock size={38} aria-hidden="true" />}
            title="Nenhum job agendado"
            description="Crie um job no formulário para o kAI trabalhar em intervalos."
          >
            <Button size="sm" onClick={focusName}>
              Criar job
            </Button>
          </EmptyState>
        ) : (
          <div className="stagger" style={{ display: 'grid', gap: 12 }}>
            {loading ? (
              <p className="mono muted" style={{ margin: 0 }} role="status">
                Atualizando…
              </p>
            ) : null}
            {jobs.map((job) => {
              const attempt = jobAttemptLabel(job);
              return (
                <article className="card" key={job.id} aria-label={`Job ${job.name}`}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                    <span
                      aria-hidden="true"
                      style={{
                        width: 10,
                        height: 10,
                        flex: 'none',
                        border: '1.5px solid var(--line)',
                        background: job.enabled ? 'var(--success)' : 'var(--muted)',
                      }}
                    />
                    <strong style={{ flex: 1, minWidth: 0 }}>{job.name}</strong>
                    {job.enabled ? <Badge tone="ok">ativo</Badge> : <Badge>desativado</Badge>}
                  </div>
                  <p className="mono muted" style={{ margin: '8px 0 0', fontSize: 12 }}>
                    {jobIntervalLabel(job)} · {jobNextLabel(job, loadedAt)}
                  </p>
                  <p className="mono muted" style={{ margin: '2px 0 0', fontSize: 12 }}>
                    {jobSessionLabel(job, sessions)}
                  </p>
                  <p className="mono muted" style={{ margin: '2px 0 0', fontSize: 12 }}>
                    {jobLastLabel(job)}
                  </p>
                  {attempt ? (
                    <p className="mono muted" style={{ margin: '2px 0 0', fontSize: 12 }}>
                      {attempt}
                    </p>
                  ) : null}
                  {job.last_attempt_error ? (
                    <p
                      style={{ margin: '2px 0 0', fontSize: 12, color: 'var(--tomato-ink)', overflowWrap: 'anywhere' }}
                      role="alert"
                    >
                      {job.last_attempt_error}
                    </p>
                  ) : null}
                  <div
                    style={{
                      marginTop: 10,
                      border: '2px solid var(--line)',
                      background: 'var(--paper)',
                      padding: '8px 10px',
                    }}
                  >
                    <p className="mono" style={{ margin: 0, fontSize: 12.5 }} title={job.prompt}>
                      {short(job.prompt, 150)}
                    </p>
                  </div>
                  <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end', marginTop: 10 }}>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={!job.session_id}
                      title={
                        job.session_id
                          ? `Abrir sessão do job ${job.name}`
                          : 'Job sem sessão vinculada'
                      }
                      onClick={() => {
                        if (!job.session_id) return;
                        saveSelectedSessionId(job.session_id);
                        openChatSession(job.session_id);
                      }}
                    >
                      <MessageSquare size={15} aria-hidden="true" /> Abrir sessão
                    </Button>
                    {job.enabled ? (
                      <Button
                        size="sm"
                        variant="danger"
                        disabled={cancellingId === job.id}
                        title={`Desativar job ${job.name}`}
                        onClick={() => void onDisable(job)}
                      >
                        <Ban size={15} aria-hidden="true" />
                        {cancellingId === job.id ? 'Desativando…' : 'Desativar'}
                      </Button>
                    ) : null}
                  </div>
                </article>
              );
            })}
          </div>
        )}
      </Panel>
    </div>
  );
}
