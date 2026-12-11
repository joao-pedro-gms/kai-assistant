// Tela de ferramentas e roteamento: inventário de `tool.list` agrupado por
// classe de risco (a política efetiva vem das regras de `config.get`),
// simulação de rota com preflight seguro (`routing.explain` — o prompt só
// sai depois que o daemon confirma o destino, com a confirmação do
// classificador quando há um) e edição das cadeias `routing`
// (`config.section_set`, preservando `rules`/`decision` como vieram).

import { useEffect, useRef, useState } from 'react';
import { Check, RefreshCw, RotateCcw, TriangleAlert, Wrench } from 'lucide-react';
import {
  Badge,
  Button,
  Checkbox,
  EmptyState,
  Field,
  Input,
  Panel,
  Table,
  TableBody,
  TableCell,
  TableHeaderCell,
  TableHead,
  TableRow,
  Textarea,
  type BadgeTone,
} from '../components/ui';
import * as bridge from '../lib/bridge';
import { useApp } from '../lib/store';
import { parseProviders } from './providersLogic';
import { RouteChainEditor } from './RouteChainEditor';
import { DecisionRoutingEditor } from './DecisionRoutingEditor';
import {
  buildDecisionValue,
  buildRoutingValueWithDecision,
  parseDecision,
  type DecisionDraft,
} from './decisionLogic';
import { parseChain, type RouteEntry } from './routeChain';
import {
  effectivePolicy,
  evaluatePreflight,
  mcpServer,
  parseExplainResult,
  parsePolicyRules,
  parseToolList,
  riskOf,
  routingNote,
  RISK_GROUPS,
  simulationFingerprint,
  simulationParams,
  type ClassifierTarget,
  type ExplainResult,
  type PolicyRule,
  type SimulationParams,
  type ToolSpecLike,
} from '../lib/toolsLogic';
import './tools.css';

function errText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function riskTone(level: string): BadgeTone {
  return level === 'high' ? 'bad' : level === 'medium' ? 'warn' : 'ok';
}

function policyTone(effect: string): BadgeTone {
  return effect === 'allow' ? 'ok' : effect === 'deny' ? 'bad' : effect === 'ask' ? 'warn' : 'default';
}

function policyLabel(effect: string): string {
  // A política grava allow/ask/deny (e aceita permitir/negar).
  if (effect === 'allow' || effect === 'permitir') return 'Allow';
  if (effect === 'deny' || effect === 'negar') return 'Deny';
  if (effect === 'ask') return 'Ask';
  return effect || 'Ask';
}

interface RoutingSaveReply {
  warnings?: unknown;
  restart_required?: unknown;
}

function stringList(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === 'string')
    : [];
}

/** Valor cru da cadeia no `config.get` → pares do editor (inválido vira vazio). */
function entriesOf(value: unknown): RouteEntry[] {
  const parsed = parseChain(value);
  return parsed.ok ? parsed.targets : [];
}

export function Tools() {
  const { prefs, toast } = useApp();
  const [tools, setTools] = useState<ToolSpecLike[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState('');
  const [policyRules, setPolicyRules] = useState<PolicyRule[]>([]);

  const [loadedRouting, setLoadedRouting] = useState<unknown>(null);
  const [defaultEntries, setDefaultEntries] = useState<RouteEntry[]>([]);
  const [localEntries, setLocalEntries] = useState<RouteEntry[]>([]);
  const [decisionDraft, setDecisionDraft] = useState<DecisionDraft>(() => parseDecision(null));
  const [providerNames, setProviderNames] = useState<string[]>([]);
  const [routingError, setRoutingError] = useState('');
  const [routingNotice, setRoutingNotice] = useState('');
  const [savingRouting, setSavingRouting] = useState(false);
  const routingDirtyRef = useRef(false);

  const [prompt, setPrompt] = useState('');
  const [taskType, setTaskType] = useState('');
  const [localOnly, setLocalOnly] = useState(false);
  const [explaining, setExplaining] = useState(false);
  const [classifier, setClassifier] = useState<ClassifierTarget | null>(null);
  const [explainError, setExplainError] = useState('');
  const [result, setResult] = useState<ExplainResult | null>(null);
  const [resultMode, setResultMode] = useState('');

  const draftRef = useRef({ prompt, taskType, localOnly });
  draftRef.current = { prompt, taskType, localOnly };
  const busyRef = useRef(false);
  const simRef = useRef<{ params: SimulationParams; classifier: ClassifierTarget | null } | null>(null);

  const play = (kind: string) => {
    if (prefs.sounds) bridge.playSound(kind, prefs.volume);
  };

  const applyConfig = (config: unknown) => {
    const routing =
      config && typeof config === 'object'
        ? ((config as Record<string, unknown>).routing ?? null)
        : null;
    setLoadedRouting(routing);
    setPolicyRules(parsePolicyRules(config));
    const value =
      routing && typeof routing === 'object' ? (routing as Record<string, unknown>) : {};
    const defaultList = entriesOf(value.default);
    const localList = entriesOf(value.local_only);
    const decision = parseDecision(value.decision);
    if (routingDirtyRef.current) {
      // Atualizar nunca apaga rascunho não salvo: preserva as cadeias e o
      // modelo de decisão editados (mas `loadedRouting` acima e os nomes de
      // provedores abaixo já refletem o arquivo novo).
      setRoutingNotice(
        'Configuração recarregada. Suas alterações não salvas no roteamento foram mantidas; salve ou descarte para voltar ao arquivo.',
      );
    } else {
      setDefaultEntries(defaultList);
      setLocalEntries(localList);
      setDecisionDraft(decision);
    }
    // Nomes para o `<Select>` de cada rota: os do `config.get` já carregado,
    // mais os que só aparecem nas cadeias (provedor removido depois).
    const fromConfig = parseProviders(config)
      .map((provider) => provider.name)
      .filter(Boolean);
    const fromDecision = [
      decision.provider,
      ...decision.routes.flatMap((route) => route.chain.map((entry) => entry.provider)),
    ].filter(Boolean);
    const fromChains = [...defaultList, ...localList].map((entry) => entry.provider);
    setProviderNames([...new Set([...fromConfig, ...fromChains, ...fromDecision])]);
  };

  const loadAll = async () => {
    setLoading(true);
    setLoadError('');
    const [toolsResult, configResult] = await Promise.allSettled([
      bridge.rpc<unknown>('tool.list', {}),
      bridge.rpc<unknown>('config.get', {}),
    ]);
    let failed = false;
    let firstError = '';
    if (toolsResult.status === 'fulfilled') {
      setTools(parseToolList(toolsResult.value));
    } else {
      failed = true;
      firstError = errText(toolsResult.reason);
    }
    if (configResult.status === 'fulfilled') {
      applyConfig(configResult.value);
    } else if (!failed) {
      failed = true;
      firstError = errText(configResult.reason);
    }
    setLoading(false);
    if (failed) {
      setLoadError(`Não foi possível carregar: ${firstError}`);
      play('error');
    }
  };

  useEffect(() => {
    void loadAll();
    // Só na montagem: a tela recarrega pelo botão Atualizar.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleDefaultEntriesChange = (next: RouteEntry[]) => {
    routingDirtyRef.current = true;
    setDefaultEntries(next);
  };

  const handleLocalEntriesChange = (next: RouteEntry[]) => {
    routingDirtyRef.current = true;
    setLocalEntries(next);
  };

  const handleDecisionDraftChange = (next: DecisionDraft) => {
    routingDirtyRef.current = true;
    setDecisionDraft(next);
  };

  const revertRouting = () => {
    const value =
      loadedRouting && typeof loadedRouting === 'object'
        ? (loadedRouting as Record<string, unknown>)
        : {};
    routingDirtyRef.current = false;
    setDefaultEntries(entriesOf(value.default));
    setLocalEntries(entriesOf(value.local_only));
    setDecisionDraft(parseDecision(value.decision));
    setRoutingError('');
    setRoutingNotice('');
  };

  const saveRouting = async () => {
    if (savingRouting) return;
    const builtDecision = buildDecisionValue(decisionDraft);
    if (!builtDecision.ok) {
      setRoutingError(builtDecision.error);
      return;
    }
    const built = buildRoutingValueWithDecision(
      loadedRouting,
      defaultEntries,
      localEntries,
      builtDecision.value,
    );
    if (!built.ok) {
      setRoutingError(built.error);
      return;
    }
    setRoutingError('');
    setRoutingNotice('');
    setClassifier(null);
    setSavingRouting(true);
    try {
      const reply = (await bridge.rpc<RoutingSaveReply>('config.section_set', {
        section: 'routing',
        value: built.value,
      })) ?? {};
      const notes = ['Roteamento salvo.'];
      const warnings = stringList(reply.warnings);
      if (warnings.length > 0) notes.push(`Avisos: ${warnings.join(' · ')}`);
      const restart = stringList(reply.restart_required);
      if (restart.length > 0) {
        notes.push(`Exige reiniciar o daemon para valer: ${restart.join(', ')}`);
      }
      setRoutingNotice(notes.join(' '));
      routingDirtyRef.current = false;
      toast('success', 'Roteamento salvo.');
      try {
        applyConfig(await bridge.rpc<unknown>('config.get', {}));
      } catch {
        // O aviso de salvo continua valendo; Atualizar recarrega o resto.
      }
    } catch (error) {
      setRoutingError(`O daemon recusou: ${errText(error)}`);
      play('error');
    } finally {
      setSavingRouting(false);
    }
  };

  const invalidatePreview = () => {
    // Editou qualquer entrada: o destino confirmado deixa de valer.
    setClassifier(null);
  };

  const failExplain = (message: string) => {
    simRef.current = null;
    setExplainError(message);
    setExplaining(false);
    busyRef.current = false;
    play('error');
  };

  const sendPrompt = async (expectedClassifier: ClassifierTarget | null) => {
    const sim = simRef.current;
    if (!sim) {
      setExplaining(false);
      busyRef.current = false;
      return;
    }
    const draft = draftRef.current;
    const current = simulationParams(draft.prompt, draft.taskType, draft.localOnly);
    setClassifier(null);
    if (simulationFingerprint(current) !== simulationFingerprint(sim.params)) {
      failExplain('A entrada mudou. Verifique o destino novamente.');
      return;
    }
    const params: SimulationParams = { ...sim.params, expected_classifier: expectedClassifier };
    setResultMode(
      params.local_only ? 'Simulação somente local' : 'Simulação com configuração padrão',
    );
    setExplaining(true);
    try {
      const reply = await bridge.rpc<unknown>('routing.explain', params);
      setResult(parseExplainResult(reply));
      setExplainError('');
    } catch (error) {
      setResult(null);
      failExplain(`Não foi possível explicar: ${errText(error)}`);
      return;
    }
    simRef.current = null;
    setExplaining(false);
    busyRef.current = false;
  };

  const explain = async () => {
    if (busyRef.current || classifier) return;
    const draft = draftRef.current;
    const params = simulationParams(draft.prompt, draft.taskType, draft.localOnly);
    simRef.current = { params, classifier: null };
    setResult(null);
    setExplainError('');
    setClassifier(null);
    setExplaining(true);
    busyRef.current = true;

    if (params.local_only) {
      let status: unknown;
      try {
        status = await bridge.rpc<unknown>('daemon.status', {});
      } catch (error) {
        failExplain(
          `Não foi possível confirmar o suporte a somente local (${errText(error)}). ` +
            'O prompt não foi enviado; atualize o daemon.',
        );
        return;
      }
      const capabilities =
        status && typeof status === 'object'
          ? (status as Record<string, unknown>).capabilities
          : null;
      const localSupported =
        !!capabilities &&
        typeof capabilities === 'object' &&
        (capabilities as Record<string, unknown>).local_only === true;
      if (!localSupported) {
        failExplain(
          'O daemon não confirmou suporte a somente local. Atualize o daemon; o prompt não foi enviado.',
        );
        return;
      }
    }

    const preflightParams: Record<string, unknown> = {
      local_only: params.local_only,
      preflight: true,
    };
    if (params.task_type) preflightParams.task_type = params.task_type;
    let preflightReply: unknown;
    try {
      preflightReply = await bridge.rpc<unknown>('routing.explain', preflightParams);
    } catch (error) {
      failExplain(`Não foi possível explicar: ${errText(error)}`);
      return;
    }

    const decision = evaluatePreflight(preflightReply, params.local_only === true);
    if (decision.kind === 'error') {
      failExplain(decision.message);
      return;
    }
    if (decision.kind === 'confirm') {
      const currentParams = simulationParams(
        draftRef.current.prompt,
        draftRef.current.taskType,
        draftRef.current.localOnly,
      );
      if (simulationFingerprint(currentParams) !== simulationFingerprint(params)) {
        failExplain('A entrada mudou. Verifique o destino novamente.');
        return;
      }
      if (simRef.current) simRef.current.classifier = decision.classifier;
      setClassifier(decision.classifier);
      setExplaining(false);
      busyRef.current = false;
      return;
    }
    await sendPrompt(null);
  };

  const confirmExplain = () => {
    if (busyRef.current || !classifier) return;
    busyRef.current = true;
    void sendPrompt(classifier);
  };

  const groups = RISK_GROUPS.map((group) => ({
    ...group,
    items: tools.filter((tool) => riskOf(tool.name).group === group.id),
  })).filter((group) => group.items.length > 0);

  return (
    <div className="page tools-page">
      <div className="tools-grid">
        <Panel
          title={`Ferramentas (${tools.length})`}
          meta={`${tools.length} ferramenta(s)`}
          action={
            <Button size="sm" onClick={() => void loadAll()} disabled={loading}>
              <RefreshCw size={15} aria-hidden="true" />
              Atualizar
            </Button>
          }
        >
          <p className="screen-lead tools-caption">
            O que cada ferramenta faz — e o que a política permite.
          </p>
          <details className="screen-details">
            <summary>Como a política classifica</summary>
            <p>
              A classe é o tipo de ação; quem decide se ela roda é a política (Configurações e
              Aprovações). A coluna Política mostra a regra do usuário que nomeia a ferramenta,
              quando existe — sem regra, vale a política padrão conforme os argumentos.
            </p>
          </details>
          {loading && tools.length === 0 ? <p className="muted">Buscando ferramentas…</p> : null}
          {loadError ? (
            <div className="tools-banner tools-banner--error" role="alert">
              <TriangleAlert size={16} aria-hidden="true" />
              <span>{loadError}</span>
            </div>
          ) : null}
          {!loading && tools.length === 0 && !loadError ? (
            <EmptyState
              icon={<Wrench size={38} aria-hidden="true" />}
              title="Nenhuma ferramenta"
              description="Conecte ao daemon para ver as ferramentas."
            >
              <Button size="sm" onClick={() => void loadAll()}>
                Atualizar
              </Button>
            </EmptyState>
          ) : null}

          {groups.map((group) => (
            <section key={group.id} aria-label={`Ferramentas de ${group.label.toLowerCase()}`}>
              <h3 className="label tools-group-title">
                {group.label} ({group.items.length})
              </h3>
              <Table caption={undefined}>
                <TableHead>
                  <TableRow>
                    <TableHeaderCell>Ferramenta</TableHeaderCell>
                    <TableHeaderCell>Origem</TableHeaderCell>
                    <TableHeaderCell>Risco</TableHeaderCell>
                    <TableHeaderCell>Política</TableHeaderCell>
                  </TableRow>
                </TableHead>
                <TableBody className="stagger">
                  {group.items.map((tool) => {
                    const risk = riskOf(tool.name);
                    const server = mcpServer(tool.name);
                    const policy = effectivePolicy(tool.name, policyRules);
                    return (
                      <TableRow key={tool.name}>
                        <TableCell>
                          <span className="mono tools-name">{tool.name}</span>
                          <br />
                          <span className="muted tools-desc">{tool.description}</span>
                        </TableCell>
                        <TableCell>
                          {server ? (
                            <Badge tone="info" className="tools-origin" >
                              MCP · {server}
                            </Badge>
                          ) : (
                            <Badge className="tools-origin">Nativa</Badge>
                          )}
                        </TableCell>
                        <TableCell>
                          <Badge tone={riskTone(risk.level)}>{risk.label}</Badge>
                        </TableCell>
                        <TableCell>
                          {policy ? (
                            <span title={policy.reason || undefined}>
                              <Badge tone={policyTone(policy.effect)}>
                                {policyLabel(policy.effect)}
                              </Badge>
                            </span>
                          ) : (
                            <span className="muted">—</span>
                          )}
                        </TableCell>
                      </TableRow>
                    );
                  })}
                </TableBody>
              </Table>
            </section>
          ))}
        </Panel>

        <div className="tools-side">
          <Panel title="Simular rota" meta="simulação">
            <Field htmlFor="tools-prompt" label="Prompt para simular">
              <Textarea
                id="tools-prompt"
                rows={3}
                placeholder="ex.: resuma este PDF"
                value={prompt}
                onChange={(event) => {
                  setPrompt(event.target.value);
                  invalidatePreview();
                }}
              />
            </Field>
            <Field htmlFor="tools-task-type" label="Tipo de tarefa" hint="Opcional (ex.: code).">
              <Input
                id="tools-task-type"
                placeholder="opcional (ex.: code)"
                value={taskType}
                onChange={(event) => {
                  setTaskType(event.target.value);
                  invalidatePreview();
                }}
              />
            </Field>
            <Checkbox
              id="tools-local-only"
              label="Somente local"
              checked={localOnly}
              onChange={(event) => {
                setLocalOnly(event.target.checked);
                invalidatePreview();
              }}
            />
            <p className="screen-lead tools-caption">
              Só verifica o destino — não envia a conversa nem executa nada.
            </p>
            <details className="screen-details">
              <summary>Como funciona</summary>
              <p>
                Com “Somente local” marcado, a simulação verifica se o daemon oferece essa
                garantia antes de enviar o prompt. Se houver um classificador, você verá o
                provedor e poderá decidir se deseja consultá-lo.
              </p>
            </details>

            {classifier ? (
              <div className="tools-classifier" role="status">
                <p className="tools-classifier-text">
                  Ao confirmar, o classificador{' '}
                  <span className="mono">
                    {classifier.provider}/{classifier.model}
                  </span>{' '}
                  receberá um trecho do prompt. Se a consulta falhar, o daemon usa a rota por
                  regras.
                </p>
                <Button onClick={confirmExplain} title={`Enviar trecho do prompt para ${classifier.provider}/${classifier.model}`}>
                  Consultar classificador
                </Button>
              </div>
            ) : null}

            <div className="tools-actions">
              <Button
                onClick={() => void explain()}
                disabled={explaining || classifier !== null}
              >
                {explaining ? 'Explicando…' : 'Explicar rota'}
              </Button>
            </div>
            {explaining ? (
              <p className="muted" role="status">
                Calculando rota…
              </p>
            ) : null}
            {explainError ? (
              <div className="tools-banner tools-banner--error" role="alert">
                <TriangleAlert size={16} aria-hidden="true" />
                <span>{explainError}</span>
              </div>
            ) : null}

            {result ? (
              <div className="kv-rows tools-result">
                {resultMode ? (
                  <p className="muted tools-caption">{resultMode}</p>
                ) : null}
                <div className="kv-row">
                  <b>Modelo</b>
                  <span className="mono">
                    {result.chosen ? result.chosen : 'Nenhuma rota viável'}
                  </span>
                </div>
                <div className="kv-row">
                  <b>Rota</b>
                  <span className="mono">{result.route || '—'}</span>
                </div>
                <div className="kv-row">
                  <b>Fonte</b>
                  <span>{result.source || '—'}</span>
                </div>
                <div className="kv-row">
                  <b>Confiança</b>
                  <span className="mono">{result.confidenceLabel}</span>
                </div>
                <div className="kv-row">
                  <b>Esforço</b>
                  <span className="mono">{result.effort || '—'}</span>
                </div>
                <div className="kv-row">
                  <b>Cadeia</b>
                  <span className="mono tools-chain">
                    {result.chain.length > 0 ? result.chain.join(' → ') : 'Nenhuma rota viável'}
                  </span>
                </div>
                {result.reason ? (
                  <div className="kv-row">
                    <b>Motivo</b>
                    <span>{result.reason}</span>
                  </div>
                ) : null}
                {result.chain.length > 1 ? (
                  <p className="muted tools-caption">
                    A primeira entrada é o modelo escolhido; as demais são o fallback, em ordem.
                  </p>
                ) : null}
              </div>
            ) : null}
          </Panel>

          <Panel title="Cadeias de roteamento" meta="gravado pelo daemon" className="tools-chains">
            <p className="muted tools-caption">Em ordem de preferência: a padrão e a somente local.</p>
            <RouteChainEditor
              idPrefix="tools-default-chain"
              title="Cadeia padrão"
              entries={defaultEntries}
              providers={providerNames}
              disabled={savingRouting}
              onChange={handleDefaultEntriesChange}
            />
            <RouteChainEditor
              idPrefix="tools-local-chain"
              title="Cadeia somente local"
              entries={localEntries}
              providers={providerNames}
              disabled={savingRouting}
              onChange={handleLocalEntriesChange}
            />
            <DecisionRoutingEditor
              draft={decisionDraft}
              onChange={handleDecisionDraftChange}
              providers={providerNames}
              disabled={savingRouting}
            />
            <p className="muted tools-caption">
              {routingNote({
                ...(loadedRouting && typeof loadedRouting === 'object'
                  ? (loadedRouting as Record<string, unknown>)
                  : {}),
                decision: { enabled: decisionDraft.enabled },
              })}
            </p>
            {routingError ? (
              <div className="tools-banner tools-banner--error" role="alert">
                <TriangleAlert size={16} aria-hidden="true" />
                <span>{routingError}</span>
              </div>
            ) : null}
            {routingNotice ? (
              <div className="tools-banner" role="status">
                <Check size={16} aria-hidden="true" />
                <span>{routingNotice}</span>
              </div>
            ) : null}
            <div className="tools-actions">
              <Button variant="ghost" onClick={revertRouting} disabled={savingRouting}>
                <RotateCcw size={15} aria-hidden="true" />
                Desfazer
              </Button>
              <Button variant="primary" onClick={() => void saveRouting()} disabled={savingRouting}>
                <Check size={16} aria-hidden="true" />
                {savingRouting ? 'Salvando…' : 'Salvar roteamento'}
              </Button>
            </div>
          </Panel>
        </div>
      </div>
    </div>
  );
}
