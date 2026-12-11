// Assistente de configuração: conversa com `setup.chat` que faz
// perguntas e propõe ajustes; a GUI aplica depois de o usuário confirmar
// cada cartão (nada de auto-apply). A chave de um provedor proposto só
// entra no campo seguro do cartão (`secret.set`) — o compositor bloqueia
// texto que parece chave/token antes de montar `messages`.

import { useEffect, useRef, useState, type FormEvent, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import { KeyRound, RefreshCw, Send, TriangleAlert } from 'lucide-react';
import { Badge, Button, Input, Panel } from '../components/ui';
import * as bridge from '../lib/bridge';
import {
  ASSISTANT_STARTER_CHIPS,
  ASSISTANT_WELCOME,
  configChecklist,
  looksLikeSecret,
  parseAssistantReply,
  proposalIsNoop,
  proposalKindLabel,
  proposalRequests,
  proposalSummary,
  questionAnswer,
  sanitizeProposalForDisplay,
  secretNameFromRef,
  summarizeCurrentConfig,
  type AssistantChatMessage,
  type AssistantProposal,
  type AssistantQuestion,
  type AssistantReply,
} from '../lib/assistant';
import { useApp } from '../lib/store';
import './assistant.css';

type TurnRole = 'user' | 'assistant' | 'error';

interface AssistantTurn {
  id: string;
  role: TurnRole;
  content: string;
  reply?: AssistantReply;
  retryText?: string;
}

interface ProposalUiState {
  status: 'idle' | 'applying' | 'applied' | 'discarded';
  error: string;
  secretError: string;
  savingSecret: boolean;
}

const IDLE_PROPOSAL: ProposalUiState = {
  status: 'idle',
  error: '',
  secretError: '',
  savingSecret: false,
};

function errText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function formatNumber(value: number | null): string {
  return value === null ? '—' : value.toLocaleString('pt-BR');
}

/**
 * "JSON completo" da proposta: serializa a cópia sanitizada, nunca a
 * proposta crua — uma `api_key` literal vinda na proposta aparece só como
 * marcador, enquanto `secret://`/`env://` continuam visíveis.
 */
export function ProposalJsonDetails({ proposal }: { proposal: AssistantProposal }) {
  return (
    <details className="assistant-proposal-json">
      <summary>JSON completo</summary>
      <pre>{JSON.stringify(sanitizeProposalForDisplay(proposal), null, 2)}</pre>
    </details>
  );
}

export function Assistant() {
  const { connection, navigate, toast } = useApp();
  const connected = connection.connected;

  const [turns, setTurns] = useState<AssistantTurn[]>([
    { id: 'welcome', role: 'assistant', content: ASSISTANT_WELCOME },
  ]);
  const [draft, setDraft] = useState('');
  const [thinking, setThinking] = useState(false);
  const [secretBlocked, setSecretBlocked] = useState(false);
  const [proposalUi, setProposalUi] = useState<Record<string, ProposalUiState>>({});
  const [secretValues, setSecretValues] = useState<Record<string, string>>({});
  const [secretStatus, setSecretStatus] = useState<Record<string, boolean | null>>({});

  const [config, setConfig] = useState<unknown>(null);
  const [loadingConfig, setLoadingConfig] = useState(false);
  const [configError, setConfigError] = useState('');

  const historyRef = useRef<AssistantChatMessage[]>([]);
  const thinkingRef = useRef(false);
  const turnSeqRef = useRef(0);
  const configRequestRef = useRef(0);
  const composerRef = useRef<HTMLTextAreaElement | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);

  const nextTurnId = (): string => {
    turnSeqRef.current += 1;
    return `t${turnSeqRef.current}`;
  };

  const setBusy = (value: boolean) => {
    thinkingRef.current = value;
    setThinking(value);
  };

  // Segue o fim da conversa enquanto ela cresce.
  useEffect(() => {
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [turns, thinking]);

  const loadConfig = async () => {
    if (!connected) return;
    const request = ++configRequestRef.current;
    setLoadingConfig(true);
    try {
      const cfg = await bridge.rpc<unknown>('config.get', {});
      if (request !== configRequestRef.current) return;
      setConfig(cfg);
      setConfigError('');
    } catch (caught) {
      if (request !== configRequestRef.current) return;
      setConfigError(`Não foi possível ler a configuração: ${errText(caught)}`);
    } finally {
      if (request === configRequestRef.current) setLoadingConfig(false);
    }
  };

  useEffect(() => {
    if (connected) void loadConfig();
    // Só a reconexão dispara a leitura; as demais vêm de Aplicar/Atualizar.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connected]);

  const refreshSecretStatus = async (names: string[]) => {
    const unique = [...new Set(names.filter((name) => name.trim() !== ''))];
    if (unique.length === 0) return;
    setSecretStatus((current) => {
      const next = { ...current };
      for (const name of unique) {
        if (!(name in next)) next[name] = null;
      }
      return next;
    });
    try {
      const raw = await bridge.rpc<unknown>('secret.status', { names: unique });
      const record =
        raw && typeof raw === 'object' && !Array.isArray(raw)
          ? (raw as Record<string, unknown>)
          : {};
      setSecretStatus((current) => {
        const next = { ...current };
        for (const name of unique) {
          if (typeof record[name] === 'boolean') next[name] = record[name] as boolean;
        }
        return next;
      });
    } catch {
      // Os nomes ficam com `null`: a tela mostra "estado desconhecido".
    }
  };

  const focusComposer = () => {
    composerRef.current?.focus();
  };

  // Retorna `true` só quando o turno foi aceito e iniciado; vazio, thinking,
  // desconectado ou texto bloqueado devolvem `false` sem enviar nada. Os
  // handlers do compositor limpam o rascunho apenas no `true` — nos demais
  // casos o texto fica na tela para o usuário continuar digitando.
  const sendText = (rawText: string, opts?: { retry?: boolean }): boolean => {
    const text = rawText.trim();
    if (!text || thinkingRef.current || !connected) return false;
    // Portão de segredo: não envia, não entra no histórico — o rascunho fica
    // na tela para o usuário corrigir e usar o campo seguro da proposta.
    if (looksLikeSecret(text)) {
      setSecretBlocked(true);
      focusComposer();
      return false;
    }
    setSecretBlocked(false);
    if (!opts?.retry) {
      setTurns((current) => [...current, { id: nextTurnId(), role: 'user', content: text }]);
    }
    setBusy(true);
    // O daemon aceita no máximo 20 mensagens por chamada: a conversa pode
    // continuar longa na tela, mas o histórico enviado é a janela recente.
    const history: AssistantChatMessage[] = [
      ...historyRef.current,
      { role: 'user' as const, content: text },
    ].slice(-20);
    void (async () => {
      try {
        const raw = await bridge.rpc<unknown>('setup.chat', {
          messages: history,
          locale: 'pt-BR',
        });
        const parsed = parseAssistantReply(raw);
        historyRef.current = [...history, { role: 'assistant', content: parsed.reply }];
        setTurns((current) => [
          ...current,
          { id: nextTurnId(), role: 'assistant', content: parsed.reply, reply: parsed },
        ]);
        const secretNames = parsed.proposals
          .filter((proposal) => proposal.kind === 'provider')
          .map((proposal) =>
            secretNameFromRef((proposal as Extract<AssistantProposal, { kind: 'provider' }>).provider.api_key),
          )
          .filter((name): name is string => name !== null);
        if (secretNames.length > 0) void refreshSecretStatus(secretNames);
      } catch (caught) {
        setTurns((current) => [
          ...current,
          {
            id: nextTurnId(),
            role: 'error',
            content: `Não foi possível falar com o assistente: ${errText(caught)}`,
            retryText: text,
          },
        ]);
      } finally {
        setBusy(false);
      }
    })();
    return true;
  };

  const submitComposer = (event: FormEvent) => {
    event.preventDefault();
    if (sendText(draft)) setDraft('');
  };

  const onComposerKeyDown = (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      if (sendText(draft)) setDraft('');
    }
  };

  const patchProposal = (key: string, patch: Partial<ProposalUiState>) => {
    setProposalUi((current) => ({
      ...current,
      [key]: { ...(current[key] ?? IDLE_PROPOSAL), ...patch },
    }));
  };

  const applyProposal = async (key: string, proposal: AssistantProposal) => {
    const state = proposalUi[key] ?? IDLE_PROPOSAL;
    if (state.status === 'applied' || state.status === 'discarded' || state.status === 'applying') {
      return;
    }
    if (!connected) return;
    patchProposal(key, { status: 'applying', error: '' });
    try {
      for (const request of proposalRequests(proposal)) {
        await bridge.rpc(request.method, request.params);
      }
      patchProposal(key, { status: 'applied', error: '' });
      if (proposal.kind === 'project' && proposal.project.activate) {
        toast('success', `Projeto “${proposal.project.name}” criado e ativado.`);
      } else if (proposal.kind === 'provider') {
        toast('success', 'Provedor aplicado.');
      } else if (proposal.kind === 'section') {
        toast('success', `Seção “${proposal.section}” aplicada.`);
      } else {
        toast('success', 'Política aplicada.');
      }
      await loadConfig();
    } catch (caught) {
      patchProposal(key, {
        status: 'idle',
        error: `O daemon recusou a aplicação: ${errText(caught)}`,
      });
    }
  };

  const discardProposal = (key: string) => {
    const state = proposalUi[key] ?? IDLE_PROPOSAL;
    if (state.status === 'applied' || state.status === 'applying') return;
    patchProposal(key, { status: 'discarded', error: '' });
  };

  const saveSecret = async (key: string, secretName: string) => {
    // O valor sai do estado já, antes do envio: ele só existe nesta variável
    // local até o `secret.set` voltar — nunca em `messages`, log ou erro.
    const value = secretValues[key] ?? '';
    setSecretValues((current) => {
      const next = { ...current };
      delete next[key];
      return next;
    });
    if (!value) {
      patchProposal(key, { secretError: 'Digite a chave antes de salvar.' });
      return;
    }
    if (!connected) {
      patchProposal(key, { secretError: 'Daemon desconectado: a chave não foi salva.' });
      return;
    }
    patchProposal(key, { savingSecret: true, secretError: '' });
    try {
      await bridge.rpc('secret.set', { name: secretName, value });
      patchProposal(key, { savingSecret: false, secretError: '' });
      toast('success', `Chave ${secretName} salva no chaveiro.`);
      void refreshSecretStatus([secretName]);
    } catch (caught) {
      patchProposal(key, {
        savingSecret: false,
        secretError: `Não foi possível salvar a chave no chaveiro: ${errText(caught)}`,
      });
    }
  };

  // ------------------------------------------------------------- render --

  const lastAssistantIndex = (() => {
    for (let index = turns.length - 1; index >= 0; index -= 1) {
      if (turns[index].role === 'assistant') return index;
    }
    return -1;
  })();

  const renderQuestion = (question: AssistantQuestion) => {
    const disabled = !connected || thinking;
    return (
      <div
        key={question.id}
        role="group"
        aria-label={question.prompt}
        className="assistant-question"
      >
        <p className="assistant-question-prompt">{question.prompt}</p>
        {question.kind === 'choice' ? (
          <div className="assistant-options">
            {question.options.map((option) => (
              <Button
                key={option}
                size="sm"
                disabled={disabled}
                onClick={() => void sendText(questionAnswer(question, option))}
              >
                {option}
              </Button>
            ))}
          </div>
        ) : (
          <>
            {question.placeholder ? (
              <p className="assistant-question-hint">
                Responda no campo abaixo — dica: <span className="mono">{question.placeholder}</span>
              </p>
            ) : (
              <p className="assistant-question-hint">Responda no campo abaixo.</p>
            )}
            <div>
              <Button size="sm" variant="ghost" disabled={disabled} onClick={focusComposer}>
                Responder
              </Button>
            </div>
          </>
        )}
      </div>
    );
  };

  const secretStatusBadge = (secretName: string) => {
    if (!(secretName in secretStatus)) return <Badge>consultando…</Badge>;
    const status = secretStatus[secretName];
    if (status === true) return <Badge tone="ok">chave guardada</Badge>;
    if (status === false) return <Badge tone="warn">chave ausente</Badge>;
    return <Badge tone="warn">estado desconhecido</Badge>;
  };

  const renderProposal = (turnId: string, proposal: AssistantProposal) => {
    const key = `${turnId}:${proposal.id}`;
    const uid = `${turnId}-${proposal.id}`;
    const state = proposalUi[key] ?? IDLE_PROPOSAL;
    const applied = state.status === 'applied';
    const discarded = state.status === 'discarded';
    const applying = state.status === 'applying';
    const secretName =
      proposal.kind === 'provider' ? secretNameFromRef(proposal.provider.api_key) : null;
    const rows = proposalSummary(proposal);
    const noop = !applied && !discarded && proposalIsNoop(proposal, config);
    return (
      <article
        key={key}
        className={[
          'assistant-proposal',
          applied ? 'assistant-proposal--applied' : '',
          discarded ? 'assistant-proposal--discarded' : '',
        ]
          .filter(Boolean)
          .join(' ')}
        aria-label={`Proposta: ${proposalKindLabel(proposal)}`}
      >
        <div className="assistant-proposal-head">
          <Badge>{proposalKindLabel(proposal)}</Badge>
          {noop ? <Badge tone="ok">já configurado</Badge> : null}
          {applied ? <Badge tone="ok">Aplicado</Badge> : null}
          {discarded ? <Badge>Descartado</Badge> : null}
        </div>
        <div className="assistant-proposal-body">
          {proposal.summary ? <p className="assistant-proposal-summary">{proposal.summary}</p> : null}
          {rows.length > 0 ? (
            <dl className="assistant-proposal-rows">
              {rows.map((row) => (
                <div className="assistant-proposal-row" key={row.key}>
                  <dt>{row.key} →</dt>
                  <dd>{row.value}</dd>
                </div>
              ))}
            </dl>
          ) : null}

          {proposal.kind === 'provider' && secretName ? (
            <div className="assistant-secret">
              <div className="assistant-secret-head">
                <KeyRound size={15} aria-hidden="true" />
                <span className="label">Chave do provedor</span>
                {secretStatusBadge(secretName)}
              </div>
              <p className="assistant-secret-hint">
                Referência <span className="mono">secret://{secretName}</span>: cole a chave só
                aqui — ela vai ao chaveiro do sistema e nunca entra na conversa.
              </p>
              <div className="assistant-secret-row">
                <label className="label" htmlFor={`assistant-secret-${uid}`} style={{ alignSelf: 'center' }}>
                  Chave de API
                </label>
                <Input
                  id={`assistant-secret-${uid}`}
                  type="password"
                  value={secretValues[key] ?? ''}
                  disabled={state.savingSecret || !connected}
                  onChange={(event) => {
                    setSecretValues((current) => ({ ...current, [key]: event.target.value }));
                    if (state.secretError) patchProposal(key, { secretError: '' });
                  }}
                  placeholder="cole a chave aqui"
                  autoComplete="off"
                  spellCheck={false}
                />
                <Button
                  size="sm"
                  disabled={state.savingSecret || !connected}
                  onClick={() => void saveSecret(key, secretName)}
                >
                  {state.savingSecret ? 'Salvando…' : 'Salvar chave no chaveiro'}
                </Button>
              </div>
            </div>
          ) : null}

          <ProposalJsonDetails proposal={proposal} />

          {state.error ? (
            <p className="field-error assistant-proposal-error" role="alert">
              <TriangleAlert size={14} aria-hidden="true" />
              {state.error}
            </p>
          ) : null}
          {state.secretError ? (
            <p className="field-error assistant-proposal-error" role="alert">
              <TriangleAlert size={14} aria-hidden="true" />
              {state.secretError}
            </p>
          ) : null}

          <div className="assistant-proposal-actions">
            {applied ? (
              <span className="muted" role="status">
                Aplicado — a configuração atual ao lado já foi recarregada.
              </span>
            ) : discarded ? (
              <span className="muted">Proposta descartada.</span>
            ) : noop ? (
              <>
                <span className="muted" role="status">
                  Já está assim — nada a aplicar.
                </span>
                <Button variant="ghost" size="sm" disabled={applying} onClick={() => discardProposal(key)}>
                  Descartar
                </Button>
              </>
            ) : (
              <>
                <Button
                  variant="primary"
                  size="sm"
                  disabled={applying || !connected}
                  onClick={() => void applyProposal(key, proposal)}
                >
                  {applying ? 'Aplicando…' : 'Aplicar'}
                </Button>
                <Button variant="ghost" size="sm" disabled={applying} onClick={() => discardProposal(key)}>
                  Descartar
                </Button>
              </>
            )}
          </div>
        </div>
      </article>
    );
  };

  const renderTurn = (turn: AssistantTurn, index: number) => {
    if (turn.role === 'user') {
      return (
        <div className="msg msg--user" key={turn.id}>
          <div className="avatar avatar--user" aria-hidden="true">
            VC
          </div>
          <div className="msg-body">
            <div className="bubble bubble--user">
              <p className="assistant-plain">{turn.content}</p>
            </div>
            <div className="msg-meta">Você</div>
          </div>
        </div>
      );
    }
    if (turn.role === 'error') {
      return (
        <div className="msg" key={turn.id}>
          <div className="avatar" aria-hidden="true">
            !
          </div>
          <div className="msg-body">
            <div className="assistant-error-bubble" role="alert">
              <span className="label">Erro</span>
              <p className="assistant-plain" style={{ margin: 0 }}>
                {turn.content}
              </p>
              {turn.retryText ? (
                <div>
                  <Button
                    size="sm"
                    disabled={!connected || thinking}
                    onClick={() => void sendText(turn.retryText ?? '', { retry: true })}
                  >
                    Tentar de novo
                  </Button>
                </div>
              ) : null}
            </div>
            <div className="msg-meta">Erro</div>
          </div>
        </div>
      );
    }
    const reply = turn.reply;
    const isLastAssistant = index === lastAssistantIndex;
    return (
      <div className="msg" key={turn.id}>
        <div className="avatar" aria-hidden="true">
          IA
        </div>
        <div className="msg-body">
          <div className="bubble bubble--plain">
            <p className="assistant-plain">{turn.content}</p>
          </div>
          {isLastAssistant && reply?.model ? (
            <div className="assistant-model">
              via {reply.model}
              {reply.done ? ' · concluído' : ''}
            </div>
          ) : null}
          {reply && reply.warnings.length > 0 ? (
            <div className="assistant-warnings" role="status">
              <TriangleAlert size={15} aria-hidden="true" />
              <span>{reply.warnings.join(' · ')}</span>
            </div>
          ) : null}
          {reply && reply.questions.length > 0 ? (
            <div className="assistant-questions">{reply.questions.slice(0, 3).map(renderQuestion)}</div>
          ) : null}
          {reply && reply.proposals.length > 0 ? (
            <div className="assistant-proposals">
              {reply.proposals.map((proposal) => renderProposal(turn.id, proposal))}
            </div>
          ) : null}
          <div className="msg-meta">kAI</div>
        </div>
      </div>
    );
  };

  const summary = summarizeCurrentConfig(config);
  const checklist = configChecklist(config);

  return (
    <div className="page">
      <div className="assistant-head">
        <h2 className="headline">Assistente de configuração</h2>
        <p className="screen-lead">
          Converse; eu leio sua config e proponho os ajustes. Nada é aplicado sem você confirmar.
        </p>
      </div>

      {!connected ? (
        <div className="banner banner--warning" role="status">
          <TriangleAlert size={16} aria-hidden="true" />
          <span>
            Daemon desconectado{connection.note ? ` — ${connection.note}` : ''}: o assistente e as
            aplicações ficam desabilitados até reconectar.
          </span>
        </div>
      ) : null}

      <div className="assistant-layout">
        <section className="assistant-chat" aria-label="Conversa com o assistente de configuração">
          <div
            className="assistant-scroll"
            ref={scrollRef}
            aria-live="polite"
            aria-label="Conversa de configuração"
          >
            <div className="assistant-list">
              {turns.map(renderTurn)}
              {thinking ? (
                <p className="assistant-thinking" role="status">
                  Pensando…
                </p>
              ) : null}
            </div>
          </div>

          <div className="assistant-chips" role="group" aria-label="Ações rápidas">
            {ASSISTANT_STARTER_CHIPS.map((chip) => (
              <Button
                key={chip}
                size="sm"
                className="assistant-chip"
                disabled={!connected || thinking}
                onClick={() => void sendText(chip)}
              >
                {chip}
              </Button>
            ))}
          </div>

          <form className="assistant-composer" onSubmit={submitComposer}>
            {secretBlocked ? (
              <div className="assistant-blocked" role="alert">
                <TriangleAlert size={15} aria-hidden="true" />
                <span>Não envie chaves/tokens no chat. Use o campo seguro da proposta.</span>
              </div>
            ) : null}
            <div className="assistant-composer-row">
              <textarea
                className="textarea"
                ref={composerRef}
                aria-label="Mensagem para o assistente de configuração"
                rows={2}
                value={draft}
                disabled={!connected}
                onChange={(event) => {
                  setDraft(event.target.value);
                  if (secretBlocked) setSecretBlocked(false);
                }}
                onKeyDown={onComposerKeyDown}
                placeholder="Ex.: ajuste os limites, crie um projeto, configure um provedor…"
              />
              <Button type="submit" variant="primary" disabled={!connected || thinking || draft.trim() === ''}>
                <Send size={15} aria-hidden="true" /> Enviar
              </Button>
            </div>
            <p className="assistant-composer-hint">
              Enter envia · Shift+Enter quebra a linha. Nunca cole chaves aqui — use o campo seguro
              da proposta.
            </p>
          </form>
        </section>

        <aside className="assistant-side" aria-label="Configuração atual">
          <Panel
            title="Configuração atual"
            action={
              <Button
                size="sm"
                variant="ghost"
                onClick={() => void loadConfig()}
                disabled={!connected || loadingConfig}
              >
                <RefreshCw size={15} aria-hidden="true" /> Atualizar
              </Button>
            }
          >
            {!connected ? (
              <p className="assistant-empty-note" role="status">
                Daemon desconectado: a configuração atual não pode ser lida até reconectar.
              </p>
            ) : null}
            {configError ? (
              <p className="field-error" role="alert">
                <TriangleAlert size={14} aria-hidden="true" />
                {configError}
              </p>
            ) : null}
            {loadingConfig && config === null ? (
              <p role="status" style={{ margin: 0 }}>
                Carregando configuração…
              </p>
            ) : config !== null ? (
              <>
                <div className="assistant-panel-section">
                  <h3 className="label">Provedores</h3>
                  {summary.providers.length === 0 ? (
                    <p className="assistant-empty-note">Nenhum provedor configurado.</p>
                  ) : (
                    <ul className="assistant-value-list">
                      {summary.providers.map((provider, index) => (
                        <li key={`${provider.name}-${index}`}>
                          <strong>{provider.name || '?'}</strong>{' '}
                          <span className="mono muted">
                            {provider.kind || '?'}
                            {provider.model ? ` · ${provider.model}` : ''}
                          </span>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>

                <div className="assistant-panel-section">
                  <h3 className="label">Workspace efetivo</h3>
                  <p className="mono" style={{ margin: 0, overflowWrap: 'anywhere' }}>
                    {summary.workspace || '—'}
                  </p>
                </div>

                <div className="assistant-panel-section">
                  <h3 className="label">Limites</h3>
                  <div className="kv-rows">
                    <div className="kv-row">
                      <b>Passos</b>
                      <span className="mono">{formatNumber(summary.limits.max_steps)}</span>
                    </div>
                    <div className="kv-row">
                      <b>Tokens/chamada</b>
                      <span className="mono">{formatNumber(summary.limits.max_tokens_per_call)}</span>
                    </div>
                    <div className="kv-row">
                      <b>Orçamento de tokens</b>
                      <span className="mono">{formatNumber(summary.limits.budget_tokens)}</span>
                    </div>
                    <div className="kv-row">
                      <b>Subagentes</b>
                      <span className="mono">
                        {summary.limits.max_subagents === null && summary.limits.subagent_max_steps === null
                          ? '—'
                          : `${formatNumber(summary.limits.max_subagents)} × ${formatNumber(summary.limits.subagent_max_steps)} passos`}
                      </span>
                    </div>
                  </div>
                </div>

                <div className="assistant-panel-section">
                  <h3 className="label">Projetos</h3>
                  {summary.projects.length === 0 ? (
                    <p className="assistant-empty-note">Nenhum projeto criado.</p>
                  ) : (
                    <ul className="assistant-value-list">
                      {summary.projects.map((project) => (
                        <li key={project.name}>
                          <strong>{project.name}</strong>{' '}
                          <span className="mono muted">{project.path}</span>{' '}
                          {project.active ? <Badge tone="ok">ativo</Badge> : null}
                        </li>
                      ))}
                    </ul>
                  )}
                </div>

                <div className="assistant-panel-section">
                  <h3 className="label">Política</h3>
                  <p className="mono" style={{ margin: 0 }}>
                    {summary.policyRulesCount} {summary.policyRulesCount === 1 ? 'regra' : 'regras'}
                  </p>
                </div>
              </>
            ) : null}

            <div className="assistant-panel-section">
              <h3 className="label">Checklist</h3>
              <ul className="assistant-checklist">
                {checklist.map((item) => (
                  <li key={item.id} className="assistant-checklist-item">
                    <span className="assistant-checklist-head">
                      {item.ok ? <Badge tone="ok">OK</Badge> : <Badge tone="warn">Pendente</Badge>}
                      <strong style={{ fontSize: 13 }}>{item.label}</strong>
                    </span>
                    <p className="assistant-checklist-detail">{item.detail}</p>
                  </li>
                ))}
              </ul>
              <div className="assistant-panel-links">
                <Button size="sm" variant="ghost" onClick={() => navigate('settings')}>
                  Abrir Configurações
                </Button>
                <Button size="sm" variant="ghost" onClick={() => navigate('projects')}>
                  Abrir Projetos
                </Button>
                <Button size="sm" variant="ghost" onClick={() => navigate('providers')}>
                  Abrir Provedores
                </Button>
              </div>
            </div>
          </Panel>
        </aside>
      </div>
    </div>
  );
}
