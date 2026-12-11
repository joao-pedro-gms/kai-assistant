// Configurações: Interface (preferências locais, via store), Agente e
// execução (presets e limites fortes, salvos numa tacada só), Workspace,
// Política (editor de regras) e o Avançado em <details> (JSON de seções).
// A GUI nunca grava configuração por conta própria: monta o pedido, o
// daemon valida, grava, audita e devolve avisos e `restart_required`.

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  ChevronDown,
  ChevronUp,
  FolderKanban,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Sparkles,
  Trash2,
} from 'lucide-react';
import {
  Badge,
  Button,
  Field,
  Input,
  Panel,
  Select,
  Switch,
  Textarea,
  type BadgeTone,
} from '../components/ui';
import { playSound, rpc as bridgeRpc } from '../lib/bridge';
import type { RpcFn } from '../lib/sessions';
import {
  ADVANCED_SECTIONS,
  buildDaemonSectionValue,
  buildLimitsSectionValue,
  buildRule,
  EMPTY_RULE_DRAFT,
  formatPreviewResult,
  formatSavedNotice,
  LIMITS_PRESETS,
  limitsFieldsFromPreset,
  matchersText,
  matchingPreset,
  moveRule,
  parsePreviewArgs,
  parseSectionJson,
  policyRules,
  policySetParams,
  previewPolicy,
  removeRuleAt,
  rulesDirty,
  sectionNumberText,
  sectionObject,
  sectionSetParams,
  verdictInfo,
  workspaceSectionValue,
  type DaemonConfig,
  type LimitsFields,
  type LimitsPresetId,
  type PolicyPreviewResult,
  type PolicyRule,
  type RuleDraft,
} from '../lib/settings';
import { useApp } from '../lib/store';
import './settings.css';

const rpcFn: RpcFn = (method, params) => bridgeRpc(method, params);

const EFFECT_LABELS: Record<string, string> = {
  allow: 'Permitir',
  ask: 'Perguntar',
  deny: 'Negar',
};

const EFFECT_TONES: Record<string, BadgeTone> = {
  allow: 'acid',
  ask: 'warn',
  deny: 'bad',
};

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

interface Notice {
  level: 'success' | 'warning';
  message: string;
}

/** Junta warnings/`restart_required` de duas gravações (salvar agente). */
function combinedSaveResult(a: unknown, b: unknown): Record<string, unknown> {
  const list = (result: unknown, key: string): string[] => {
    if (!result || typeof result !== 'object') return [];
    const value = (result as Record<string, unknown>)[key];
    return Array.isArray(value)
      ? value.map((item) => (typeof item === 'string' ? item : JSON.stringify(item) ?? String(item)))
      : [];
  };
  return {
    warnings: [...list(a, 'warnings'), ...list(b, 'warnings')],
    restart_required: [...list(a, 'restart_required'), ...list(b, 'restart_required')],
  };
}

export function Settings() {
  const { connection, navigate, prefs, setPrefs } = useApp();

  // ---- configuração do daemon (config.get)
  const [config, setConfig] = useState<DaemonConfig | null>(null);
  const [loadingConfig, setLoadingConfig] = useState(false);
  const [configFailed, setConfigFailed] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState<Notice | null>(null);
  const [saving, setSaving] = useState(false);

  // ---- campos das seções simples
  const [workspaceCwd, setWorkspaceCwd] = useState('');
  const [approvalTimeout, setApprovalTimeout] = useState('');
  const [notify, setNotify] = useState(true);
  const [limits, setLimits] = useState<LimitsFields>({
    max_steps: '',
    max_tokens_per_call: '',
    budget_tokens: '',
    compact_at_tokens: '',
    max_subagents: '',
    subagent_max_steps: '',
  });

  // ---- regras da política (rascunho local até salvar)
  const [savedRules, setSavedRules] = useState<PolicyRule[]>([]);
  const [draftRules, setDraftRules] = useState<PolicyRule[]>([]);
  const [ruleDraft, setRuleDraft] = useState<RuleDraft>({ ...EMPTY_RULE_DRAFT });
  const [ruleError, setRuleError] = useState('');
  const [previewTool, setPreviewTool] = useState('shell.exec');
  const [previewArgs, setPreviewArgs] = useState('{"command": "ls"}');
  const [previewResult, setPreviewResult] = useState<PolicyPreviewResult | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);

  // ---- editor avançado de seção
  const [advancedSection, setAdvancedSection] = useState<string>('limits');
  const [sectionJson, setSectionJson] = useState('');
  const [sectionJsonDirty, setSectionJsonDirty] = useState(false);

  // Espelhos em ref para aplicar `config.get` sem fechar sobre estado velho
  // (o recarregamento preserva rascunhos não salvos, como na tela antiga).
  const configRef = useRef<DaemonConfig | null>(null);
  const savedRulesRef = useRef<PolicyRule[]>([]);
  const draftRulesRef = useRef<PolicyRule[]>([]);
  const sectionRef = useRef('limits');
  const sectionJsonRef = useRef('');
  const sectionDirtyRef = useRef(false);
  // Rascunhos sujos das seções simples: marcados no onChange, limpos ao salvar.
  const workspaceDirtyRef = useRef(false);
  const daemonDirtyRef = useRef(false);
  const limitsDirtyRef = useRef(false);
  const configRequest = useRef(0);

  const setDraft = useCallback((rules: PolicyRule[]) => {
    draftRulesRef.current = rules;
    setDraftRules(rules);
  }, []);

  const pickSection = useCallback((section: string, cfg?: DaemonConfig | null) => {
    sectionRef.current = section;
    setAdvancedSection(section);
    const json = JSON.stringify(sectionObject(cfg ?? configRef.current, section), null, 2);
    sectionJsonRef.current = json;
    setSectionJson(json);
    sectionDirtyRef.current = false;
    setSectionJsonDirty(false);
  }, []);

  const applyConfig = useCallback(
    (cfg: DaemonConfig) => {
      const keepRules = rulesDirty(draftRulesRef.current, savedRulesRef.current);
      const keepJson = sectionDirtyRef.current;
      const keepWorkspace = workspaceDirtyRef.current;
      const keepDaemon = daemonDirtyRef.current;
      const keepLimits = limitsDirtyRef.current;
      configRef.current = cfg;
      setConfig(cfg);
      if (!keepWorkspace) {
        setWorkspaceCwd(typeof cfg.workspace === 'string' ? cfg.workspace : '');
      }
      if (!keepDaemon) {
        const daemon = sectionObject(cfg, 'daemon');
        setApprovalTimeout(sectionNumberText(daemon, 'approval_timeout_secs'));
        setNotify(typeof daemon.notify === 'boolean' ? daemon.notify : true);
      }
      if (!keepLimits) {
        const limitsSection = sectionObject(cfg, 'limits');
        setLimits({
          max_steps: sectionNumberText(limitsSection, 'max_steps'),
          max_tokens_per_call: sectionNumberText(limitsSection, 'max_tokens_per_call'),
          budget_tokens: sectionNumberText(limitsSection, 'budget_tokens'),
          compact_at_tokens: sectionNumberText(limitsSection, 'compact_at_tokens'),
          // Limites fortes novos: daemon antigo sem as chaves vale o padrão dele.
          max_subagents: sectionNumberText(limitsSection, 'max_subagents') || '6',
          subagent_max_steps: sectionNumberText(limitsSection, 'subagent_max_steps') || '32',
        });
      }
      const saved = policyRules(cfg);
      savedRulesRef.current = saved;
      setSavedRules(saved);
      if (!keepRules) setDraft(saved);
      if (!keepJson) {
        pickSection(sectionRef.current, cfg);
      }
      const kept: string[] = [];
      if (keepWorkspace) kept.push('no workspace');
      if (keepDaemon) kept.push('no daemon');
      if (keepLimits) kept.push('nos limites');
      if (keepRules) kept.push('nas regras');
      if (keepJson) kept.push('no editor de seção');
      if (kept.length > 0) {
        const keptText =
          kept.length > 1 ? `${kept.slice(0, -1).join(', ')} e ${kept[kept.length - 1]}` : kept[0];
        setNotice({
          level: 'warning',
          message: `Configuração recarregada. Suas alterações não salvas ${keptText} foram mantidas; salve-as ou descarte-as para voltar ao arquivo.`,
        });
      }
    },
    [pickSection, setDraft],
  );

  const loadConfig = useCallback(async () => {
    const request = ++configRequest.current;
    setLoadingConfig(true);
    try {
      const cfg = await bridgeRpc<DaemonConfig>('config.get', {});
      if (request !== configRequest.current) return;
      setConfigFailed(false);
      setError('');
      applyConfig(cfg);
    } catch (caught) {
      if (request === configRequest.current) {
        setConfigFailed(true);
        setError(`Não foi possível ler a configuração: ${errorText(caught)}`);
      }
    } finally {
      if (request === configRequest.current) setLoadingConfig(false);
    }
  }, [applyConfig]);

  useEffect(() => {
    if (connection.connected) void loadConfig();
  }, [connection.connected, loadConfig]);

  const failLocal = useCallback((message: string) => {
    setNotice(null);
    setError(message);
  }, []);

  /** Grava pelo daemon, mostra o aviso da resposta e relê o arquivo. */
  const runSave = useCallback(
    async (
      section: string,
      method: string,
      params: unknown,
      errorLabel: string,
      afterSuccess?: () => void,
    ) => {
      setSaving(true);
      setError('');
      setNotice(null);
      try {
        const result = await bridgeRpc(method, params);
        setNotice(formatSavedNotice(section, result));
        afterSuccess?.();
        await loadConfig();
      } catch (caught) {
        setNotice(null);
        setError(`Não foi possível ${errorLabel}: ${errorText(caught)}`);
      } finally {
        setSaving(false);
      }
    },
    [loadConfig],
  );

  const saveWorkspace = useCallback(() => {
    void runSave(
      'workspace',
      'config.section_set',
      sectionSetParams('workspace', workspaceSectionValue(workspaceCwd)),
      'salvar a seção “workspace”',
      () => {
        workspaceDirtyRef.current = false;
      },
    );
  }, [runSave, workspaceCwd]);

  /** Salva limites + daemon numa tacada só (em sequência), com um aviso só. */
  const saveAgent = useCallback(async () => {
    let limitsValue: Record<string, unknown>;
    let daemonValue: Record<string, unknown>;
    try {
      limitsValue = buildLimitsSectionValue(sectionObject(config, 'limits'), limits);
      daemonValue = buildDaemonSectionValue(
        sectionObject(config, 'daemon'),
        approvalTimeout,
        notify,
      );
    } catch (caught) {
      failLocal(errorText(caught));
      return;
    }
    setSaving(true);
    setError('');
    setNotice(null);
    try {
      const limitsResult = await bridgeRpc(
        'config.section_set',
        sectionSetParams('limits', limitsValue),
      );
      const daemonResult = await bridgeRpc(
        'config.section_set',
        sectionSetParams('daemon', daemonValue),
      );
      setNotice(formatSavedNotice('', combinedSaveResult(limitsResult, daemonResult)));
      daemonDirtyRef.current = false;
      limitsDirtyRef.current = false;
      await loadConfig();
    } catch (caught) {
      setError(`Não foi possível salvar o agente: ${errorText(caught)}`);
      await loadConfig().catch(() => undefined);
    } finally {
      setSaving(false);
    }
  }, [approvalTimeout, config, failLocal, limits, loadConfig, notify]);

  const activePreset = matchingPreset(limits);

  const applyPreset = useCallback((id: LimitsPresetId) => {
    limitsDirtyRef.current = true;
    setLimits(limitsFieldsFromPreset(id));
  }, []);

  const saveAdvancedSection = useCallback(() => {
    let value: Record<string, unknown>;
    try {
      value = parseSectionJson(advancedSection, sectionJson);
    } catch (caught) {
      failLocal(errorText(caught));
      return;
    }
    void runSave(
      advancedSection,
      'config.section_set',
      sectionSetParams(advancedSection, value),
      `salvar a seção “${advancedSection}”`,
      () => {
        sectionDirtyRef.current = false;
        setSectionJsonDirty(false);
      },
    );
  }, [advancedSection, failLocal, runSave, sectionJson]);

  // ---- política: rascunho, prévia e gravação

  const draftDirty = rulesDirty(draftRules, savedRules);

  const addRule = useCallback(() => {
    const built = buildRule(ruleDraft);
    if (!built.ok) {
      setRuleError(built.error);
      return;
    }
    setDraft([...draftRulesRef.current, built.rule]);
    setRuleDraft({ ...EMPTY_RULE_DRAFT, effect: ruleDraft.effect });
    setRuleError('');
  }, [ruleDraft, setDraft]);

  const revertRules = useCallback(() => {
    setDraft(savedRulesRef.current.map((rule) => ({ ...rule })));
    setRuleError('');
  }, [setDraft]);

  const saveRules = useCallback(() => {
    const rules = draftRulesRef.current;
    void runSave(
      '',
      'config.policy_set',
      policySetParams(rules),
      'salvar as regras',
      () => {
        savedRulesRef.current = rules;
        setSavedRules(rules);
      },
    );
  }, [runSave]);

  const runPreview = useCallback(async () => {
    const tool = previewTool.trim();
    if (!tool) {
      failLocal('Informe a ferramenta a testar (ex.: shell.exec).');
      return;
    }
    let args: Record<string, unknown>;
    try {
      args = parsePreviewArgs(previewArgs);
    } catch (caught) {
      failLocal(errorText(caught));
      return;
    }
    setPreviewLoading(true);
    setPreviewResult(null);
    setError('');
    try {
      const result = await previewPolicy(rpcFn, tool, args, draftRulesRef.current);
      setPreviewResult(result);
    } catch (caught) {
      failLocal(`Não foi possível pré-visualizar: ${errorText(caught)}`);
    } finally {
      setPreviewLoading(false);
    }
  }, [failLocal, previewArgs, previewTool]);

  const daemonDisabled = !connection.connected || saving || loadingConfig;
  const configPath = typeof config?.path === 'string' ? config.path : '';
  const workspacePath = typeof config?.workspace_path === 'string' ? config.workspace_path : '';
  const verdict = previewResult ? verdictInfo(previewResult.verdict) : null;

  const redoOnboarding = useCallback(() => {
    setPrefs({ onboardingDone: false });
    navigate('onboarding');
  }, [navigate, setPrefs]);

  return (
    <div className="page">
      {error ? (
        <div className="banner banner--error" role="alert">
          <span>{error}</span>
          {configFailed ? (
            <Button size="sm" onClick={() => void loadConfig()}>
              Tentar novamente
            </Button>
          ) : null}
        </div>
      ) : null}
      {notice ? (
        <div
          className={`banner ${notice.level === 'warning' ? 'banner--warning' : 'banner--success'}`}
          role="status"
          aria-live="polite"
        >
          <span>{notice.message}</span>
        </div>
      ) : null}
      {!connection.connected ? (
        <p className="muted" style={{ margin: 0 }} role="status">
          Daemon desconectado: a configuração do daemon fica indisponível até reconectar. As
          preferências locais desta interface continuam editáveis.
        </p>
      ) : null}

      <div className="row-actions" style={{ marginTop: 0 }}>
        <Button variant="ghost" onClick={() => navigate('assistant')}>
          <Sparkles size={15} aria-hidden="true" /> Configurar com o assistente
        </Button>
      </div>

      <p className="screen-lead">
        Preferências locais salvam na hora; o resto é gravado pelo daemon ao salvar.
      </p>

      <div className="settings-grid">
        <div className="stack-col">
          <Panel title="Interface" meta="preferências locais">
            <Switch
              id="pref-theme"
              label="Tema escuro"
              checked={prefs.theme === 'dark'}
              onChange={(event) =>
                setPrefs({ theme: event.target.checked ? 'dark' : 'light' })
              }
            />
            <Switch
              id="pref-motion"
              label="Movimento reduzido"
              checked={prefs.reduceMotion}
              onChange={(event) => setPrefs({ reduceMotion: event.target.checked })}
            />
            <Switch
              id="pref-sounds"
              label="Sons da interface"
              checked={prefs.sounds}
              onChange={(event) => setPrefs({ sounds: event.target.checked })}
            />
            <Field
              label="Volume dos sons"
              htmlFor="pref-volume"
              hint={`Volume atual: ${Math.round(prefs.volume * 100)}%.`}
            >
              <Input
                id="pref-volume"
                type="range"
                min={0}
                max={100}
                step={5}
                disabled={!prefs.sounds}
                value={Math.round(prefs.volume * 100)}
                onChange={(event) => setPrefs({ volume: Number(event.target.value) / 100 })}
              />
            </Field>
            <div className="row-actions">
              <Button onClick={() => playSound('done', prefs.volume)}>
                <Play size={15} aria-hidden="true" /> Testar som
              </Button>
            </div>
            <Switch
              id="pref-sidebar"
              label="Recolher a navegação"
              checked={prefs.sidebarCollapsed}
              onChange={(event) => setPrefs({ sidebarCollapsed: event.target.checked })}
            />
            <div className="row-actions">
              <Button onClick={redoOnboarding}>
                <RotateCcw size={15} aria-hidden="true" /> Refazer o onboarding
              </Button>
            </div>
          </Panel>

          <Panel
            title="Workspace"
            meta="gravado pelo daemon"
            action={
              <Button
                size="sm"
                onClick={() => void loadConfig()}
                disabled={!connection.connected || loadingConfig}
              >
                <RefreshCw size={15} aria-hidden="true" /> Recarregar
              </Button>
            }
          >
            {loadingConfig && !config ? (
              <p role="status" style={{ margin: 0 }}>
                Carregando configuração…
              </p>
            ) : (
              <div className="kv-rows">
                <div className="kv-row">
                  <b>Arquivo</b>
                  <code>{configPath || '—'}</code>
                </div>
                <div className="kv-row">
                  <b>Em uso</b>
                  <code>{workspacePath || '—'}</code>
                </div>
              </div>
            )}
            <Field
              label="Pasta do workspace"
              htmlFor="cfg-workspace"
              hint="Vazio = diretório em que o daemon foi iniciado."
            >
              <Input
                id="cfg-workspace"
                className="mono"
                value={workspaceCwd}
                disabled={daemonDisabled}
                onChange={(event) => {
                  workspaceDirtyRef.current = true;
                  setWorkspaceCwd(event.target.value);
                }}
                placeholder="/caminho/do/projeto"
              />
            </Field>
            <div className="row-actions">
              <Button variant="ghost" onClick={() => navigate('projects')}>
                <FolderKanban size={15} aria-hidden="true" /> Gerenciar projetos
              </Button>
              <span className="spacer" />
              <Button variant="primary" onClick={saveWorkspace} disabled={daemonDisabled}>
                Salvar workspace
              </Button>
            </div>
          </Panel>
        </div>

        <div className="stack-col">
          <Panel title="Agente e execução" meta="gravado pelo daemon">
            <div className="field">
              <span className="label" id="agent-preset-label">
                Potência do agente
              </span>
              <div className="tabs" role="group" aria-labelledby="agent-preset-label">
                {LIMITS_PRESETS.map((preset) => (
                  <button
                    key={preset.id}
                    type="button"
                    className="tab"
                    aria-selected={activePreset === preset.id}
                    aria-pressed={activePreset === preset.id}
                    disabled={daemonDisabled}
                    onClick={() => applyPreset(preset.id)}
                  >
                    {preset.label}
                  </button>
                ))}
              </div>
              {activePreset === null ? (
                <span className="field-help">
                  Personalizado — os valores abaixo valem como estão.
                </span>
              ) : null}
            </div>
            <div className="form-grid-2">
              <Field
                label="Tempo limite de aprovação (segundos)"
                htmlFor="cfg-approval-timeout"
                hint="Quanto tempo uma aprovação fica esperando decisão."
              >
                <Input
                  id="cfg-approval-timeout"
                  type="text"
                  inputMode="numeric"
                  value={approvalTimeout}
                  disabled={daemonDisabled}
                  onChange={(event) => {
                    daemonDirtyRef.current = true;
                    setApprovalTimeout(event.target.value);
                  }}
                  placeholder="180"
                />
              </Field>
              <div style={{ alignSelf: 'end' }}>
                <Switch
                  id="cfg-notify"
                  label="Notificações da área de trabalho"
                  checked={notify}
                  disabled={daemonDisabled}
                  onChange={(event) => {
                    daemonDirtyRef.current = true;
                    setNotify(event.target.checked);
                  }}
                />
              </div>
            </div>
            <p className="muted" style={{ margin: 0 }}>
              O socket do daemon só muda editando o arquivo e reiniciando o daemon.
            </p>
            <div className="form-grid-2">
              <Field label="Máximo de passos" htmlFor="cfg-max-steps">
                <Input
                  id="cfg-max-steps"
                  type="text"
                  inputMode="numeric"
                  value={limits.max_steps}
                  disabled={daemonDisabled}
                  onChange={(event) => {
                    limitsDirtyRef.current = true;
                    setLimits({ ...limits, max_steps: event.target.value });
                  }}
                />
              </Field>
              <Field label="Tokens por chamada" htmlFor="cfg-max-tokens">
                <Input
                  id="cfg-max-tokens"
                  type="text"
                  inputMode="numeric"
                  value={limits.max_tokens_per_call}
                  disabled={daemonDisabled}
                  onChange={(event) => {
                    limitsDirtyRef.current = true;
                    setLimits({ ...limits, max_tokens_per_call: event.target.value });
                  }}
                />
              </Field>
              <Field label="Orçamento de tokens por execução" htmlFor="cfg-budget-tokens">
                <Input
                  id="cfg-budget-tokens"
                  type="text"
                  inputMode="numeric"
                  value={limits.budget_tokens}
                  disabled={daemonDisabled}
                  onChange={(event) => {
                    limitsDirtyRef.current = true;
                    setLimits({ ...limits, budget_tokens: event.target.value });
                  }}
                />
              </Field>
              <Field label="Compactar a partir de (tokens)" htmlFor="cfg-compact-at">
                <Input
                  id="cfg-compact-at"
                  type="text"
                  inputMode="numeric"
                  value={limits.compact_at_tokens}
                  disabled={daemonDisabled}
                  onChange={(event) => {
                    limitsDirtyRef.current = true;
                    setLimits({ ...limits, compact_at_tokens: event.target.value });
                  }}
                />
              </Field>
              <Field label="Máx. subagentes" htmlFor="cfg-max-subagents">
                <Input
                  id="cfg-max-subagents"
                  type="text"
                  inputMode="numeric"
                  value={limits.max_subagents}
                  disabled={daemonDisabled}
                  onChange={(event) => {
                    limitsDirtyRef.current = true;
                    setLimits({ ...limits, max_subagents: event.target.value });
                  }}
                />
              </Field>
              <Field label="Passos por subagente" htmlFor="cfg-subagent-steps">
                <Input
                  id="cfg-subagent-steps"
                  type="text"
                  inputMode="numeric"
                  value={limits.subagent_max_steps}
                  disabled={daemonDisabled}
                  onChange={(event) => {
                    limitsDirtyRef.current = true;
                    setLimits({ ...limits, subagent_max_steps: event.target.value });
                  }}
                />
              </Field>
            </div>
            <div className="row-actions row-actions--end">
              <Button variant="primary" onClick={() => void saveAgent()} disabled={daemonDisabled}>
                Salvar agente
              </Button>
            </div>
          </Panel>
        </div>
      </div>

      <Panel
        title="Regras da política"
        meta="ordem importa"
        action={
          draftDirty ? <Badge tone="warn">alterações não salvas</Badge> : undefined
        }
      >
        <p className="screen-lead">
          Valem na ordem em que estão. A pré-visualização usa também as não salvas.
        </p>
        <span aria-live="polite" className="muted">
          {draftDirty ? 'Há alterações não salvas nas regras.' : ''}
        </span>

        {draftRules.length === 0 ? (
          <p className="muted" style={{ margin: 0 }}>
            Nenhuma regra: vale só a política padrão. Problemas de leitura aparecem no banner
            acima.
          </p>
        ) : (
          <ol className="rules-list">
            {draftRules.map((rule, index) => (
              <li key={index} className="rule-row" aria-label={`Regra ${index + 1}`}>
                <span className="mono muted">{index + 1}.</span>
                <Badge tone={EFFECT_TONES[rule.effect] ?? 'warn'}>
                  {EFFECT_LABELS[rule.effect] ?? 'Perguntar'}
                </Badge>
                <span className="rule-main">
                  <span className="mono">{matchersText(rule)}</span>
                  {rule.reason ? <span className="muted">{rule.reason}</span> : null}
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`Subir regra ${index + 1}`}
                  title="Subir regra"
                  disabled={index === 0}
                  onClick={() => setDraft(moveRule(draftRulesRef.current, index, -1))}
                >
                  <ChevronUp size={15} aria-hidden="true" />
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`Descer regra ${index + 1}`}
                  title="Descer regra"
                  disabled={index === draftRules.length - 1}
                  onClick={() => setDraft(moveRule(draftRulesRef.current, index, 1))}
                >
                  <ChevronDown size={15} aria-hidden="true" />
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`Remover regra ${index + 1}`}
                  title="Remover regra"
                  onClick={() => setDraft(removeRuleAt(draftRulesRef.current, index))}
                >
                  <Trash2 size={15} aria-hidden="true" />
                </Button>
              </li>
            ))}
          </ol>
        )}

        <h3 className="label" style={{ margin: '4px 0 0' }}>
          Nova regra
        </h3>
        <div className="form-grid-2">
          <Field label="Ferramenta da regra" htmlFor="rule-tool">
            <Input
              id="rule-tool"
              className="mono"
              value={ruleDraft.tool}
              onChange={(e) => setRuleDraft({ ...ruleDraft, tool: e.target.value })}
              placeholder="ex.: shell.exec"
            />
          </Field>
          <Field label="Contém" htmlFor="rule-contains">
            <Input
              id="rule-contains"
              value={ruleDraft.contains}
              onChange={(e) => setRuleDraft({ ...ruleDraft, contains: e.target.value })}
              placeholder="trecho do comando/alvo"
            />
          </Field>
          <Field label="Começa com" htmlFor="rule-starts-with">
            <Input
              id="rule-starts-with"
              value={ruleDraft.starts_with}
              onChange={(e) => setRuleDraft({ ...ruleDraft, starts_with: e.target.value })}
            />
          </Field>
          <Field label="Prefixo de caminho" htmlFor="rule-path-prefix">
            <Input
              id="rule-path-prefix"
              className="mono"
              value={ruleDraft.path_prefix}
              onChange={(e) => setRuleDraft({ ...ruleDraft, path_prefix: e.target.value })}
              placeholder="/tmp"
            />
          </Field>
          <Field label="Domínio" htmlFor="rule-domain">
            <Input
              id="rule-domain"
              className="mono"
              value={ruleDraft.domain}
              onChange={(e) => setRuleDraft({ ...ruleDraft, domain: e.target.value })}
              placeholder="example.com"
            />
          </Field>
          <Field label="Efeito" htmlFor="rule-effect">
            <Select
              id="rule-effect"
              value={ruleDraft.effect}
              onChange={(e) => setRuleDraft({ ...ruleDraft, effect: e.target.value })}
            >
              <option value="ask">Perguntar</option>
              <option value="deny">Negar</option>
              <option value="allow">Permitir</option>
            </Select>
          </Field>
        </div>
        <Field
          label="Motivo"
          htmlFor="rule-reason"
          hint="Aparece no pedido de aprovação e na auditoria."
        >
          <Input
            id="rule-reason"
            value={ruleDraft.reason}
            onChange={(e) => setRuleDraft({ ...ruleDraft, reason: e.target.value })}
            placeholder="motivo da regra"
          />
        </Field>
        {ruleError ? (
          <p className="field-error" role="alert">
            {ruleError}
          </p>
        ) : null}
        <div className="row-actions row-actions--end">
          <Button onClick={addRule}>
            <Plus size={15} aria-hidden="true" /> Adicionar regra
          </Button>
        </div>

        <h3 className="label" style={{ margin: '4px 0 0' }}>
          Pré-visualizar o efeito
        </h3>
        <p className="muted" style={{ margin: 0 }}>
          Classifica uma ação de exemplo com as regras acima.
        </p>
        <div className="form-grid-2">
          <Field label="Ferramenta a testar" htmlFor="preview-tool">
            <Input
              id="preview-tool"
              className="mono"
              value={previewTool}
              onChange={(e) => setPreviewTool(e.target.value)}
              placeholder="shell.exec, fs.write, web.fetch…"
            />
          </Field>
          <Field label="Argumentos (JSON)" htmlFor="preview-args">
            <Textarea
              id="preview-args"
              className="mono"
              rows={3}
              value={previewArgs}
              onChange={(e) => setPreviewArgs(e.target.value)}
            />
          </Field>
        </div>
        <div aria-live="polite" aria-atomic="true">
          {previewLoading ? (
            <p role="status" style={{ margin: 0 }}>
              Pré-visualizando…
            </p>
          ) : previewResult && verdict ? (
            <div className="preview-box">
              <Badge tone={verdict.tone}>{verdict.badge}</Badge>
              <span>{formatPreviewResult(previewResult)}</span>
            </div>
          ) : null}
        </div>
        <div className="row-actions row-actions--end">
          <Button onClick={() => void runPreview()} disabled={daemonDisabled || previewLoading}>
            Pré-visualizar
          </Button>
          <Button variant="ghost" onClick={revertRules} disabled={!draftDirty}>
            Descartar alterações
          </Button>
          <Button variant="primary" onClick={saveRules} disabled={daemonDisabled}>
            Salvar regras
          </Button>
        </div>
      </Panel>

      <details className="settings-advanced">
        <summary className="settings-advanced-summary">
          Avançado — editor JSON de seções{' '}
          <span className="muted">(media, memory, token_opt, routing)</span>
        </summary>
        <Panel
          title="Editor avançado de seções"
          meta="JSON"
        action={
          sectionJsonDirty ? <Badge tone="warn">alterações não salvas</Badge> : undefined
        }
      >
        <p className="screen-lead" title="O daemon valida tudo e recusa campos desconhecidos.">
          Edita uma seção inteira em JSON. Algumas mudanças só valem depois de reiniciar o
          daemon — o aviso aparece ao salvar.
        </p>
        <Field label="Seção" htmlFor="advanced-section">
          <Select
            id="advanced-section"
            value={advancedSection}
            disabled={daemonDisabled}
            onChange={(event) => pickSection(event.target.value)}
          >
            {ADVANCED_SECTIONS.map((section) => (
              <option key={section} value={section}>
                {section}
              </option>
            ))}
          </Select>
        </Field>
        <Field
          label="Valor da seção (JSON)"
          htmlFor="advanced-json"
          hint={
            sectionJsonDirty
              ? 'Há alterações não salvas nesta seção.'
              : 'O valor salvado no daemon aparece aqui ao carregar.'
          }
        >
          <Textarea
            id="advanced-json"
            className="mono"
            rows={10}
            value={sectionJson}
            disabled={daemonDisabled}
            onChange={(event) => {
              sectionJsonRef.current = event.target.value;
              setSectionJson(event.target.value);
              sectionDirtyRef.current = true;
              setSectionJsonDirty(true);
            }}
          />
        </Field>
        <div className="row-actions row-actions--end">
          <Button variant="primary" onClick={saveAdvancedSection} disabled={daemonDisabled}>
            Salvar seção
          </Button>
        </div>
        </Panel>
      </details>
    </div>
  );
}
