// Projetos: pastas nomeadas do daemon (`project.list/add/use/remove`)
// com as sessões agrupadas pelo `cwd` (`session.list`). Ativar define a
// pasta de trabalho padrão; "Nova sessão" cria a conversa já com o cwd
// do projeto e abre no Chat, no mesmo padrão de Sessões
// (`saveSelectedSessionId` + `navigate('chat')`).

import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { Check, FolderKanban, Layers, Plus, RefreshCw, Trash2 } from 'lucide-react';
import { Badge, Button, EmptyState, Field, Input, Panel } from '../components/ui';
import { rpc as bridgeRpc } from '../lib/bridge';
import {
  createProjectSessionParams,
  groupSessionsByProject,
  parseProjectList,
  projectAddParams,
  projectRemoveParams,
  projectUseParams,
  type ProjectInfo,
} from '../lib/projects';
import {
  createdSessionId,
  formatDateTimePtBr,
  saveSelectedSessionId,
  turnCountLabel,
  type SessionInfo,
} from '../lib/sessions';
import { useApp } from '../lib/store';
import './projects.css';

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function sessionCountLabel(count: number): string {
  return count === 1 ? '1 sessão' : `${count} sessões`;
}

export function Projects() {
  const { connection, navigate, toast } = useApp();
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  const [activeProject, setActiveProject] = useState<string | null>(null);
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');

  const [formOpen, setFormOpen] = useState(false);
  const [formName, setFormName] = useState('');
  const [formPath, setFormPath] = useState('');
  const [formError, setFormError] = useState('');
  const [adding, setAdding] = useState(false);

  const [busyName, setBusyName] = useState<string | null>(null);
  const [creatingFor, setCreatingFor] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);

  const listRequest = useRef(0);

  const grouped = useMemo(
    () => groupSessionsByProject(projects, sessions, activeProject),
    [projects, sessions, activeProject],
  );

  const refresh = useCallback(async () => {
    const request = ++listRequest.current;
    setLoading(true);
    const [projectsResult, sessionsResult] = await Promise.allSettled([
      bridgeRpc<unknown>('project.list', {}),
      bridgeRpc<SessionInfo[]>('session.list', {}),
    ]);
    if (request !== listRequest.current) return;
    const problems: string[] = [];
    if (projectsResult.status === 'fulfilled') {
      const parsed = parseProjectList(projectsResult.value);
      setProjects(parsed.projects);
      setActiveProject(parsed.active_project);
    } else {
      problems.push(`Não foi possível listar os projetos: ${errorText(projectsResult.reason)}`);
    }
    if (sessionsResult.status === 'fulfilled') {
      setSessions(Array.isArray(sessionsResult.value) ? sessionsResult.value : []);
    } else {
      problems.push(`Não foi possível listar as sessões: ${errorText(sessionsResult.reason)}`);
    }
    setError(problems.join(' '));
    setLoading(false);
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh, connection.connected]);

  const openInChat = useCallback(
    (id: string) => {
      saveSelectedSessionId(id);
      try {
        window.dispatchEvent(new CustomEvent('kai:open-session', { detail: { session_id: id } }));
      } catch {
        // Plataforma sem CustomEvent: o sessionStorage acima já basta.
      }
      navigate('chat');
    },
    [navigate],
  );

  const handleAdd = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      const path = formPath.trim();
      if (!path) {
        setFormError('Informe a pasta absoluta do projeto.');
        document.getElementById('project-path')?.focus();
        return;
      }
      setAdding(true);
      setFormError('');
      try {
        await bridgeRpc('project.add', projectAddParams(formName, path));
        toast('success', 'Projeto criado.');
        setFormName('');
        setFormPath('');
        setFormOpen(false);
        void refresh();
      } catch (caught) {
        setFormError(`Não foi possível criar o projeto: ${errorText(caught)}`);
      } finally {
        setAdding(false);
      }
    },
    [formName, formPath, refresh, toast],
  );

  const handleUse = useCallback(
    async (project: ProjectInfo) => {
      setBusyName(project.name);
      setError('');
      try {
        await bridgeRpc('project.use', projectUseParams(project.name));
        toast('success', `Projeto “${project.name}” ativado.`);
        void refresh();
      } catch (caught) {
        setError(`Não foi possível ativar o projeto: ${errorText(caught)}`);
      } finally {
        setBusyName(null);
      }
    },
    [refresh, toast],
  );

  const handleCreateSession = useCallback(
    async (project: ProjectInfo) => {
      setCreatingFor(project.name);
      setError('');
      try {
        const created = await bridgeRpc<SessionInfo>(
          'session.create',
          createProjectSessionParams(project),
        );
        const id = createdSessionId(created);
        if (!id) throw new Error('resposta inválida do daemon');
        openInChat(id);
      } catch (caught) {
        setError(`Não foi possível criar a sessão: ${errorText(caught)}`);
      } finally {
        setCreatingFor(null);
      }
    },
    [openInChat],
  );

  const handleRemove = useCallback(
    async (project: ProjectInfo) => {
      setBusyName(project.name);
      setError('');
      try {
        await bridgeRpc('project.remove', projectRemoveParams(project.name));
        toast('success', `Projeto “${project.name}” removido.`);
        setConfirmRemove(null);
        void refresh();
      } catch (caught) {
        setError(`Não foi possível remover o projeto: ${errorText(caught)}`);
      } finally {
        setBusyName(null);
      }
    },
    [refresh, toast],
  );

  const actionsDisabled = !connection.connected || loading;

  return (
    <div className="page">
      {error ? (
        <div className="banner banner--error" role="alert">
          <span>{error}</span>
          <Button size="sm" onClick={() => void refresh()}>
            Tentar novamente
          </Button>
        </div>
      ) : null}

      <Panel
        title="Projetos"
        action={
          <>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => navigate('sessions')}
              disabled={loading}
            >
              <Layers size={15} aria-hidden="true" /> Abrir em Sessões
            </Button>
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
              aria-expanded={formOpen}
              onClick={() => setFormOpen((open) => !open)}
            >
              <Plus size={15} aria-hidden="true" /> Novo projeto
            </Button>
          </>
        }
      >
        <p className="screen-lead">Pastas com nome: sessões agrupadas pela pasta em que nasceram.</p>

        {!connection.connected ? (
          <p className="muted" style={{ margin: 0 }} role="status">
            Daemon desconectado: as ações de projeto ficam indisponíveis até reconectar.
          </p>
        ) : null}

        {formOpen ? (
          <form className="project-form" onSubmit={(event) => void handleAdd(event)}>
            <div className="form-grid-2">
              <Field label="Nome (opcional)" htmlFor="project-name" hint="Vazio = nome da pasta.">
                <Input
                  id="project-name"
                  value={formName}
                  disabled={adding}
                  onChange={(event) => setFormName(event.target.value)}
                  placeholder="ex.: kAI Assistant"
                />
              </Field>
              <Field label="Pasta" htmlFor="project-path" error={formError || undefined}>
                <Input
                  id="project-path"
                  className="mono"
                  value={formPath}
                  disabled={adding}
                  onChange={(event) => {
                    setFormPath(event.target.value);
                    if (formError) setFormError('');
                  }}
                  placeholder="/caminho/absoluto/do/projeto"
                />
              </Field>
            </div>
            {formError ? (
              <p className="field-error" role="alert" style={{ margin: 0 }}>
                {formError}
              </p>
            ) : null}
            <div className="row-actions" style={{ marginTop: 0 }}>
              <Button type="submit" variant="primary" disabled={adding || actionsDisabled}>
                <Plus size={15} aria-hidden="true" /> {adding ? 'Criando…' : 'Criar projeto'}
              </Button>
              <Button
                variant="ghost"
                disabled={adding}
                onClick={() => {
                  setFormOpen(false);
                  setFormError('');
                }}
              >
                Cancelar
              </Button>
            </div>
          </form>
        ) : null}

        {loading && projects.length === 0 && sessions.length === 0 ? (
          <p role="status" style={{ margin: 0 }}>
            Carregando projetos…
          </p>
        ) : grouped.groups.length === 0 ? (
          <EmptyState
            icon={<FolderKanban size={38} aria-hidden="true" />}
            title="Nenhum projeto ainda"
            description="Crie um projeto para agrupar as sessões pela pasta em que nasceram."
          >
            <Button variant="primary" onClick={() => setFormOpen(true)}>
              <Plus size={15} aria-hidden="true" /> Novo projeto
            </Button>
          </EmptyState>
        ) : (
          <div className="projects-list stagger">
            {grouped.groups.map((group) => {
              const project = group.project;
              const confirming = confirmRemove === project.name;
              return (
                <article className="card lift" key={project.name} aria-label={`Projeto ${project.name}`}>
                  <div className="project-card-head">
                    <strong>{project.name}</strong>
                    {group.active ? <Badge tone="acid">Ativo</Badge> : null}
                    <span className="spacer" />
                    <span className="mono muted project-count">{sessionCountLabel(group.count)}</span>
                  </div>
                  <p className="mono muted project-path">{project.path}</p>

                  {group.sessions.length > 0 ? (
                    <ul className="project-session-list">
                      {group.sessions.map((session) => (
                        <li key={session.id} className="project-session-row">
                          <span className="project-session-title">{session.title || 'Sem título'}</span>
                          <span className="mono muted">
                            {turnCountLabel(session.turn_count)} · {formatDateTimePtBr(session.updated_at)}
                          </span>
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => openInChat(session.id)}
                            disabled={actionsDisabled}
                          >
                            Abrir no chat
                          </Button>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p className="muted" style={{ margin: '8px 0 0' }}>
                      Nenhuma sessão com esta pasta ainda.
                    </p>
                  )}

                  {confirming ? (
                    <div className="project-remove-confirm" role="alert">
                      <span>
                        Remover o projeto “{project.name}”? As sessões continuam existindo.
                      </span>
                      <span className="spacer" />
                      <Button
                        size="sm"
                        onClick={() => setConfirmRemove(null)}
                        disabled={busyName === project.name}
                      >
                        Cancelar
                      </Button>
                      <Button
                        size="sm"
                        variant="danger"
                        onClick={() => void handleRemove(project)}
                        disabled={busyName === project.name || actionsDisabled}
                      >
                        <Trash2 size={14} aria-hidden="true" />{' '}
                        {busyName === project.name ? 'Removendo…' : 'Confirmar remoção'}
                      </Button>
                    </div>
                  ) : (
                    <div className="row-actions">
                      <Button
                        size="sm"
                        onClick={() => void handleCreateSession(project)}
                        disabled={actionsDisabled || creatingFor === project.name}
                      >
                        <Plus size={15} aria-hidden="true" />{' '}
                        {creatingFor === project.name ? 'Criando…' : 'Nova sessão'}
                      </Button>
                      {!group.active ? (
                        <Button
                          size="sm"
                          onClick={() => void handleUse(project)}
                          disabled={actionsDisabled || group.active || busyName === project.name}
                        >
                          <Check size={15} aria-hidden="true" />{' '}
                          {busyName === project.name ? 'Ativando…' : 'Ativar'}
                        </Button>
                      ) : null}
                      <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => setConfirmRemove(project.name)}
                        disabled={actionsDisabled || busyName === project.name}
                      >
                        <Trash2 size={15} aria-hidden="true" /> Remover
                      </Button>
                    </div>
                  )}
                </article>
              );
            })}
          </div>
        )}
      </Panel>

      <Panel title="Sem projeto" meta={sessionCountLabel(grouped.ungrouped.length)}>
        {grouped.ungrouped.length === 0 ? (
          <p className="muted" style={{ margin: 0 }}>
            {loading ? 'Carregando sessões…' : 'Todas as sessões estão em algum projeto.'}
          </p>
        ) : (
          <ul className="project-session-list" style={{ marginTop: 0 }}>
            {grouped.ungrouped.map((session) => (
              <li key={session.id} className="project-session-row">
                <span className="project-session-title">{session.title || 'Sem título'}</span>
                <span className="mono muted">
                  {turnCountLabel(session.turn_count)} · {formatDateTimePtBr(session.updated_at)}
                </span>
                <span className="mono muted project-path" title={session.cwd} style={{ margin: 0 }}>
                  {session.cwd}
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => openInChat(session.id)}
                  disabled={actionsDisabled}
                >
                  Abrir no chat
                </Button>
              </li>
            ))}
          </ul>
        )}
      </Panel>
    </div>
  );
}
