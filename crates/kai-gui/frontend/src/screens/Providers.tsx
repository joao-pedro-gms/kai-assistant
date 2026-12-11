// Tela de provedores: lista (`config.get`), presets (`provider.presets`),
// edição (`config.provider_upsert`), remoção em dois passos
// (`config.provider_remove`), chaves no chaveiro (`secret.*`) e teste de
// conexão (`provider.test`). A lógica pura vive em `providersLogic.ts`.
//
// Segredo: o valor digitado no campo do cartão só passa por `consumeSecretValue`
// a caminho de `secret.set` — o estado é limpo antes da chamada e o valor
// nunca é logado nem volta do daemon. A tela só sabe "guardada/ausente".

import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import {
  Check,
  Info,
  Key,
  Pencil,
  Play,
  Plug,
  Plus,
  RefreshCw,
  Trash2,
  TriangleAlert,
} from 'lucide-react';
import { ModelSelect } from '../components/ModelSelect';
import { Badge, Button, Card, EmptyState, Field, Input, Panel, Select } from '../components/ui';
import * as bridge from '../lib/bridge';
import { useApp } from '../lib/store';
import {
  blankProviderForm,
  buildProviderParams,
  buildRoutingSetParams,
  canRemoveProvider,
  consumeSecretValue,
  defaultRoute,
  describeTestResult,
  errorMessage,
  formFromProvider,
  keyBadge,
  kindOptions,
  parseConfigPath,
  parsePresets,
  parseProviders,
  parseRouting,
  parseSecretStatus,
  parseWriteOutcome,
  presetToForm,
  secretNameOf,
  secretNamesForStatus,
  validateRouting,
  type PresetInfo,
  type ProviderForm,
  type ProviderInfo,
  type RoutingRaw,
} from './providersLogic';
import './providers.css';

interface EditorState {
  isNew: boolean;
  form: ProviderForm;
}

interface TestState {
  level: 'ok' | 'error' | 'running';
  text: string;
}

type BannerTone = 'error' | 'warn' | 'info' | 'ok';

function Banner({ text, tone = 'error' }: { text: string; tone?: BannerTone }) {
  if (!text) return null;
  const Icon = tone === 'ok' ? Check : tone === 'info' ? Info : TriangleAlert;
  const cls = tone === 'info' ? 'prov-banner' : `prov-banner prov-banner--${tone}`;
  return (
    <div className={cls} role={tone === 'error' ? 'alert' : 'status'}>
      <Icon size={16} aria-hidden="true" />
      <span>{text}</span>
    </div>
  );
}

export function Providers() {
  const { toast, prefs } = useApp();
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [presets, setPresets] = useState<PresetInfo[]>([]);
  const [secrets, setSecrets] = useState<Record<string, boolean> | null>(null);
  const [configPath, setConfigPath] = useState('');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [warnings, setWarnings] = useState('');
  const [restart, setRestart] = useState('');

  const [showPresets, setShowPresets] = useState(false);
  const [editor, setEditor] = useState<EditorState | null>(null);
  const [fError, setFError] = useState('');
  const [fField, setFField] = useState('');
  const [savingEditor, setSavingEditor] = useState(false);

  const [confirmRemoveFor, setConfirmRemoveFor] = useState<string | null>(null);
  const [busyByName, setBusyByName] = useState<Record<string, string>>({});
  const [testByName, setTestByName] = useState<Record<string, TestState>>({});

  const [keyOpenFor, setKeyOpenFor] = useState<string | null>(null);
  const [secretValues, setSecretValues] = useState<Record<string, string>>({});
  const [confirmDeleteFor, setConfirmDeleteFor] = useState<string | null>(null);

  const [routingRaw, setRoutingRaw] = useState<RoutingRaw>({});
  const [routingProvider, setRoutingProvider] = useState('');
  const [routingModel, setRoutingModel] = useState('');
  const [routingError, setRoutingError] = useState('');
  const [routingNotice, setRoutingNotice] = useState('');
  const [routingSaving, setRoutingSaving] = useState(false);
  const routingDirtyRef = useRef(false);

  const play = useCallback(
    (kind: string) => {
      if (prefs.sounds) bridge.playSound(kind, prefs.volume);
    },
    [prefs.sounds, prefs.volume],
  );

  const applyOutcome = useCallback((raw: unknown) => {
    const outcome = parseWriteOutcome(raw);
    setWarnings(
      outcome.warnings.length > 0 ? `Avisos do daemon: ${outcome.warnings.join(' · ')}` : '',
    );
    setRestart(
      outcome.restart_required.length > 0
        ? `Exige reiniciar o daemon para valer: ${outcome.restart_required.join(', ')}`
        : '',
    );
  }, []);

  const refreshSecrets = useCallback(
    async (list: readonly ProviderInfo[]) => {
      const names = secretNamesForStatus(list);
      if (names.length === 0) {
        setSecrets({});
        return;
      }
      try {
        const raw = await bridge.rpc('secret.status', { names });
        setSecrets(parseSecretStatus(raw));
      } catch (err) {
        setSecrets(null);
        setError(`Não foi possível consultar o chaveiro: ${errorMessage(err)}`);
        play('error');
      }
    },
    [play],
  );

  const refresh = useCallback(async () => {
    setLoading(true);
    setError('');
    const [configRes, presetsRes] = await Promise.allSettled([
      bridge.rpc('config.get', {}),
      bridge.rpc('provider.presets', {}),
    ]);
    let loadError = '';
    if (presetsRes.status === 'fulfilled') {
      setPresets(parsePresets(presetsRes.value));
    } else {
      loadError = `Não foi possível carregar os presets: ${errorMessage(presetsRes.reason)}`;
    }
    if (configRes.status === 'fulfilled') {
      const config = configRes.value;
      const list = parseProviders(config);
      setProviders(list);
      setConfigPath(parseConfigPath(config));
      setTestByName({});
      const routing = parseRouting(config);
      setRoutingRaw(routing);
      if (!routingDirtyRef.current) {
        const route = defaultRoute(routing);
        setRoutingProvider(route?.provider ?? '');
        setRoutingModel(route?.model ?? '');
      }
      await refreshSecrets(list);
    } else {
      loadError = loadError
        ? `${loadError} Não foi possível carregar os provedores: ${errorMessage(configRes.reason)}`
        : `Não foi possível carregar: ${errorMessage(configRes.reason)}`;
    }
    if (loadError) {
      setError(loadError);
      play('error');
    }
    setLoading(false);
  }, [play, refreshSecrets]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const setBusy = useCallback((name: string, busy: string) => {
    setBusyByName((current) => {
      const next = { ...current };
      if (busy) next[name] = busy;
      else delete next[name];
      return next;
    });
  }, []);

  // -------------------------------------------------------------- editor

  const updateForm = useCallback((patch: Partial<ProviderForm>) => {
    setEditor((current) =>
      current ? { ...current, form: { ...current.form, ...patch } } : current,
    );
  }, []);

  const openEditor = useCallback((state: EditorState) => {
    setEditor(state);
    setFError('');
    setFField('');
    setShowPresets(false);
  }, []);

  const saveEditor = async (event: FormEvent) => {
    event.preventDefault();
    if (!editor || savingEditor) return;
    const built = buildProviderParams(editor.form);
    if (!built.ok) {
      setFField(built.field);
      setFError(built.message);
      return;
    }
    setFError('');
    setFField('');
    setSavingEditor(true);
    try {
      const out = await bridge.rpc('config.provider_upsert', built.params);
      applyOutcome(out);
      toast('success', 'Provedor salvo.');
      setEditor(null);
      void refresh();
    } catch (err) {
      // O formulário fica aberto e intacto para corrigir e tentar de novo.
      setFField('');
      setFError(`O daemon recusou: ${errorMessage(err)}`);
      play('error');
    } finally {
      setSavingEditor(false);
    }
  };

  // -------------------------------------------------------------- ações

  const testProvider = async (provider: ProviderInfo) => {
    setTestByName((current) => ({
      ...current,
      [provider.name]: { level: 'running', text: 'Testando…' },
    }));
    try {
      const raw = await bridge.rpc('provider.test', { name: provider.name });
      const result = describeTestResult(raw);
      setTestByName((current) => ({
        ...current,
        [provider.name]: { level: result.ok ? 'ok' : 'error', text: result.text },
      }));
      if (!result.ok) play('error');
    } catch (err) {
      setTestByName((current) => ({
        ...current,
        [provider.name]: { level: 'error', text: `Erro: ${errorMessage(err)}` },
      }));
      play('error');
    }
  };

  const confirmRemove = async (provider: ProviderInfo) => {
    if (!canRemoveProvider(provider) || busyByName[provider.name] === 'removendo') return;
    setBusy(provider.name, 'removendo');
    setConfirmRemoveFor(null);
    try {
      const out = await bridge.rpc('config.provider_remove', { name: provider.name });
      applyOutcome(out);
      toast('success', `Provedor ${provider.name} removido.`);
      void refresh();
    } catch (err) {
      setError(
        `Não foi possível remover o provedor “${provider.name}”: ${errorMessage(err)}. Tente de novo.`,
      );
      play('error');
    } finally {
      setBusy(provider.name, '');
    }
  };

  // -------------------------------------------------------------- segredos

  const closeKeyField = useCallback((secretName: string) => {
    setSecretValues((current) => consumeSecretValue(current, secretName).values);
    setKeyOpenFor(null);
    setConfirmDeleteFor(null);
  }, []);

  const submitSecret = async (provider: ProviderInfo) => {
    const secretName = secretNameOf(provider);
    if (!secretName) return;
    // Limpa o estado ANTES da chamada: o valor só existe nesta variável local.
    const consumed = consumeSecretValue(secretValues, secretName);
    setSecretValues(consumed.values);
    const { value } = consumed;
    if (!value) {
      setError('Digite a chave antes de salvar.');
      return;
    }
    if (busyByName[provider.name] === 'chave') return;
    setBusy(provider.name, 'chave');
    try {
      const out = await bridge.rpc('secret.set', { name: secretName, value });
      applyOutcome(out);
      toast('success', `Chave ${secretName} salva no chaveiro.`);
      setKeyOpenFor(null);
      void refreshSecrets(providers);
    } catch (err) {
      setError(
        `Não foi possível salvar a chave de “${provider.name}”: ${errorMessage(err)}. Tente de novo.`,
      );
      play('error');
    } finally {
      setBusy(provider.name, '');
    }
  };

  const deleteSecret = async (provider: ProviderInfo) => {
    const secretName = secretNameOf(provider);
    if (!secretName || busyByName[provider.name] === 'chave') return;
    setBusy(provider.name, 'chave');
    setConfirmDeleteFor(null);
    try {
      const out = await bridge.rpc('secret.delete', { name: secretName });
      applyOutcome(out);
      toast('info', `Chave ${secretName} apagada do chaveiro.`);
      void refreshSecrets(providers);
    } catch (err) {
      setError(
        `Não foi possível apagar a chave de “${provider.name}”: ${errorMessage(err)}. Tente de novo.`,
      );
      play('error');
    } finally {
      setBusy(provider.name, '');
    }
  };

  // -------------------------------------------------------------- rota padrão

  const saveRouting = async (event: FormEvent) => {
    event.preventDefault();
    if (routingSaving) return;
    const validation = validateRouting(
      routingProvider,
      routingModel,
      providers.map((p) => p.name),
    );
    if (validation) {
      setRoutingError(validation);
      setRoutingNotice('');
      return;
    }
    setRoutingSaving(true);
    setRoutingError('');
    try {
      const out = await bridge.rpc(
        'config.section_set',
        buildRoutingSetParams(routingRaw, routingProvider, routingModel),
      );
      applyOutcome(out);
      setRoutingNotice('Rota padrão salva.');
      routingDirtyRef.current = false;
      void refresh();
    } catch (err) {
      setRoutingError(`O daemon recusou: ${errorMessage(err)}`);
      play('error');
    } finally {
      setRoutingSaving(false);
    }
  };

  const currentRoute = defaultRoute(routingRaw);
  const fieldError = (field: string) => (fField === field ? fError : undefined);
  // Provedor consultado pelo seletor de modelo do editor: o nome digitado
  // (ou o tipo, enquanto o nome não existe). Sem lista, o seletor cai para o
  // texto manual sozinho.
  const editorModelProvider = editor
    ? editor.form.name.trim() || editor.form.kind.trim()
    : '';

  return (
    <div className="page">
      <div className="prov-title-row">
        <div>
          <p
            className="screen-lead prov-sub"
            title={configPath ? `Gravado pelo daemon em ${configPath}` : undefined}
          >
            Provedores e a rota principal, gravados pelo daemon.
          </p>
        </div>
        <div className="prov-actions">
          <Button size="sm" variant="ghost" onClick={() => void refresh()} disabled={loading}>
            <RefreshCw size={15} aria-hidden="true" />
            Atualizar
          </Button>
          <Button
            size="sm"
            variant="primary"
            aria-expanded={showPresets}
            onClick={() => setShowPresets((open) => !open)}
          >
            <Plus size={15} aria-hidden="true" />
            Adicionar provedor
          </Button>
        </div>
      </div>

      {error ? (
        <div className="prov-banner prov-banner--error" role="alert">
          <TriangleAlert size={16} aria-hidden="true" />
          <span>{error}</span>
          <span className="spacer" />
          <Button size="sm" onClick={() => void refresh()} disabled={loading}>
            Tentar de novo
          </Button>
        </div>
      ) : null}
      <Banner text={warnings} tone="warn" />
      <Banner text={restart} tone="info" />

      {showPresets ? (
        <Panel
          title="Adicionar a partir de um preset"
          action={
            <Button
              size="sm"
              variant="ghost"
              onClick={() => openEditor({ isNew: true, form: blankProviderForm() })}
            >
              Em branco
            </Button>
          }
        >
          {presets.length === 0 ? (
            <p className="muted">Nenhum preset carregado. Use “Em branco”.</p>
          ) : (
            presets.map((preset) => (
              <div className="prov-preset-row" key={preset.id}>
                <div className="prov-preset-meta">
                  <strong>{preset.id}</strong>
                  <span className="mono muted">
                    {preset.protocol}
                    {preset.base_url ? ` · ${preset.base_url}` : ''}
                    {preset.auth ? ` · ${preset.auth}` : ''}
                    {preset.key_envs.length > 0 ? ` · ${preset.key_envs.join(', ')}` : ''}
                  </span>
                </div>
                {preset.secret_name ? (
                  preset.secret_configured ? (
                    <Badge tone="ok">chave guardada</Badge>
                  ) : (
                    <Badge tone="warn">chave ausente</Badge>
                  )
                ) : (
                  <Badge>sem chave</Badge>
                )}
                <Button
                  size="sm"
                  aria-label={`Usar preset ${preset.id}`}
                  onClick={() =>
                    openEditor({
                      isNew: true,
                      form: presetToForm(
                        preset,
                        providers.map((p) => p.name),
                      ),
                    })
                  }
                >
                  Usar preset
                </Button>
              </div>
            ))
          )}
        </Panel>
      ) : null}

      {editor ? (
        <Card>
          <form className="prov-form" onSubmit={saveEditor} noValidate>
            <h2 className="title">
              {editor.isNew ? 'Novo provedor' : `Editar ${editor.form.name}`}
            </h2>
            <Field
              label="Nome"
              htmlFor="prov-name"
              error={fieldError('name')}
              hint="Letras minúsculas, números, _ e -."
            >
              <Input
                id="prov-name"
                value={editor.form.name}
                disabled={!editor.isNew}
                placeholder="ex.: openai"
                autoComplete="off"
                onChange={(e) => updateForm({ name: e.target.value })}
              />
            </Field>
            <Field label="Tipo" htmlFor="prov-kind" error={fieldError('kind')}>
              <Select
                id="prov-kind"
                value={editor.form.kind}
                onChange={(e) => updateForm({ kind: e.target.value })}
              >
                {editor.form.kind === '' ? (
                  <option value="" disabled>
                    Selecione o tipo
                  </option>
                ) : null}
                {kindOptions(presets, editor.form.kind).map((kind) => (
                  <option key={kind} value={kind}>
                    {kind}
                  </option>
                ))}
              </Select>
            </Field>
            <Field
              label="Modelo"
              htmlFor="prov-model"
              error={fieldError('model')}
              hint="Vazio = definido pelo roteamento."
            >
              {editorModelProvider ? (
                <ModelSelect
                  id="prov-model"
                  provider={editorModelProvider}
                  value={editor.form.model}
                  placeholder="vazio = definido pelo roteamento"
                  onChange={(next) => updateForm({ model: next })}
                />
              ) : (
                <Input
                  id="prov-model"
                  value={editor.form.model}
                  placeholder="vazio = definido pelo roteamento"
                  autoComplete="off"
                  onChange={(e) => updateForm({ model: e.target.value })}
                />
              )}
            </Field>
            <Field
              label="URL base"
              htmlFor="prov-base-url"
              error={fieldError('base_url')}
              hint="http:// ou https:// (não exigida para o mock)."
            >
              <Input
                id="prov-base-url"
                value={editor.form.base_url}
                placeholder="vazio = padrão do tipo"
                autoComplete="off"
                onChange={(e) => updateForm({ base_url: e.target.value })}
              />
            </Field>
            <Field
              label="Referência da chave (api_key)"
              htmlFor="prov-api-key"
              error={fieldError('api_key')}
              hint="Só a referência — a chave em si vai depois, direto ao chaveiro."
            >
              <Input
                id="prov-api-key"
                value={editor.form.api_key}
                title="Nunca cole a chave aqui: use secret://nome. A chave em si é digitada depois, no cartão do provedor, e vai direto ao Secret Service."
                placeholder="secret://nome ou env://VAR (nunca a chave em si)"
                autoComplete="off"
                onChange={(e) => updateForm({ api_key: e.target.value })}
              />
            </Field>
            {fError && !fField ? <Banner text={fError} /> : null}
            <div className="prov-form-actions">
              <Button variant="ghost" onClick={() => setEditor(null)} disabled={savingEditor}>
                Cancelar
              </Button>
              <Button type="submit" variant="primary" disabled={savingEditor}>
                <Check size={16} aria-hidden="true" />
                {savingEditor ? 'Salvando…' : 'Salvar provedor'}
              </Button>
            </div>
          </form>
        </Card>
      ) : null}

      {loading && providers.length === 0 ? (
        <p className="muted" role="status">
          Carregando provedores…
        </p>
      ) : null}

      {!loading && providers.length === 0 && !error ? (
        <EmptyState
          icon={<Plug size={38} aria-hidden="true" />}
          title="Nenhum provedor carregado"
          description="Conecte ao daemon ou adicione um provedor a partir de um preset."
        >
          <Button size="sm" variant="primary" onClick={() => setShowPresets(true)}>
            <Plus size={15} aria-hidden="true" />
            Adicionar provedor
          </Button>
        </EmptyState>
      ) : null}

      <div className="prov-list stagger">
        {providers.map((provider) => {
          const badge = keyBadge(provider, secrets);
          const secretName = secretNameOf(provider);
          const busy = busyByName[provider.name] ?? '';
          const test = testByName[provider.name];
          const isOpen = keyOpenFor === provider.name;
          const secretValue = secretValues[secretName] ?? '';
          const keyConfigured = secretName ? secrets?.[secretName] === true : false;
          const removable = canRemoveProvider(provider);
          return (
            <Card key={provider.name} className="lift">
              <div className="prov-card-head">
                <span className="prov-name">{provider.name}</span>
                {provider.kind && provider.kind !== provider.name ? (
                  <Badge tone="info">{provider.kind}</Badge>
                ) : null}
                <span title={provider.api_key_ref || undefined}>
                  <Badge tone={badge.tone}>{badge.label}</Badge>
                </span>
                <span className="spacer" />
                <div className="prov-card-actions">
                  <Button
                    size="sm"
                    aria-label={`Testar ${provider.name}`}
                    disabled={test?.level === 'running'}
                    onClick={() => void testProvider(provider)}
                  >
                    <Play size={14} aria-hidden="true" />
                    Testar
                  </Button>
                  <Button
                    size="sm"
                    aria-label={`Editar ${provider.name}`}
                    disabled={busy === 'removendo'}
                    onClick={() =>
                      openEditor({ isNew: false, form: formFromProvider(provider) })
                    }
                  >
                    <Pencil size={14} aria-hidden="true" />
                    Editar
                  </Button>
                  {removable ? (
                    confirmRemoveFor !== provider.name ? (
                      <Button
                        size="sm"
                        variant="ghost"
                        aria-label={`Remover ${provider.name}`}
                        disabled={busy !== ''}
                        onClick={() => setConfirmRemoveFor(provider.name)}
                      >
                        <Trash2 size={14} aria-hidden="true" />
                        Remover
                      </Button>
                    ) : null
                  ) : (
                    <span className="muted" title="O provedor mock não pode ser removido">
                      mock não removível
                    </span>
                  )}
                </div>
              </div>

              <div className="kv-rows">
                <div className="kv-row">
                  <b>Modelo</b>
                  <span>{provider.model || 'padrão do roteamento'}</span>
                </div>
                <div className="kv-row">
                  <b>URL base</b>
                  {provider.base_url ? (
                    <code>{provider.base_url}</code>
                  ) : (
                    <span>padrão do tipo</span>
                  )}
                </div>
              </div>

              {busy === 'removendo' ? (
                <Banner text={`Removendo ${provider.name}…`} tone="info" />
              ) : null}
              {busy === 'chave' ? (
                <Banner
                  text={`Enviando a chave de ${provider.name} ao chaveiro…`}
                  tone="info"
                />
              ) : null}
              {test ? (
                <Banner
                  text={test.text}
                  tone={test.level === 'ok' ? 'ok' : test.level === 'running' ? 'info' : 'error'}
                />
              ) : null}

              {removable && confirmRemoveFor === provider.name ? (
                <div className="prov-confirm" role="alert">
                  <p>
                    Remover {provider.name} da configuração? A chave no chaveiro não é apagada.
                  </p>
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-label={`Cancelar remoção de ${provider.name}`}
                    onClick={() => setConfirmRemoveFor(null)}
                  >
                    Cancelar
                  </Button>
                  <Button
                    size="sm"
                    variant="danger"
                    aria-label={`Confirmar remoção de ${provider.name}`}
                    disabled={busy !== ''}
                    onClick={() => void confirmRemove(provider)}
                  >
                    Remover de vez
                  </Button>
                </div>
              ) : null}

              {secretName && !isOpen ? (
                <div>
                  <Button
                    size="sm"
                    aria-label={`${keyConfigured ? 'Trocar chave' : 'Definir chave'} de ${provider.name}`}
                    disabled={busy !== ''}
                    onClick={() => setKeyOpenFor(provider.name)}
                  >
                    <Key size={14} aria-hidden="true" />
                    {keyConfigured ? 'Trocar chave' : 'Definir chave'}
                  </Button>
                </div>
              ) : null}

              {secretName && isOpen ? (
                <div className="prov-secret">
                  <Field
                    label={`Nova chave de ${provider.name}`}
                    htmlFor={`secret-${provider.name}`}
                    hint="A chave vai direto ao Secret Service do sistema e nunca volta para esta tela."
                  >
                    <Input
                      id={`secret-${provider.name}`}
                      type="password"
                      value={secretValue}
                      placeholder="cole a chave (vai direto ao chaveiro)"
                      autoComplete="off"
                      disabled={busy === 'chave'}
                      onChange={(e) =>
                        setSecretValues((current) => ({
                          ...current,
                          [secretName]: e.target.value,
                        }))
                      }
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          void submitSecret(provider);
                        }
                      }}
                    />
                  </Field>
                  <div className="prov-form-actions">
                    <Button
                      size="sm"
                      variant="ghost"
                      aria-label={`Fechar campo da chave de ${provider.name}`}
                      onClick={() => closeKeyField(secretName)}
                    >
                      Fechar
                    </Button>
                    {keyConfigured && confirmDeleteFor !== provider.name ? (
                      <Button
                        size="sm"
                        variant="danger"
                        aria-label={`Apagar chave de ${provider.name}`}
                        disabled={busy !== ''}
                        onClick={() => setConfirmDeleteFor(provider.name)}
                      >
                        Apagar chave
                      </Button>
                    ) : null}
                    {secretValue ? (
                      <Button
                        size="sm"
                        variant="primary"
                        aria-label={`Salvar chave de ${provider.name}`}
                        disabled={busy !== ''}
                        onClick={() => void submitSecret(provider)}
                      >
                        <Check size={14} aria-hidden="true" />
                        Salvar chave
                      </Button>
                    ) : (
                      <span className="muted">Digite a chave para habilitar o salvamento.</span>
                    )}
                  </div>
                  {confirmDeleteFor === provider.name ? (
                    <div className="prov-confirm" role="alert">
                      <p>
                        Apagar a chave de {provider.name} do chaveiro? Não dá para desfazer.
                      </p>
                      <Button
                        size="sm"
                        variant="ghost"
                        aria-label={`Cancelar exclusão da chave de ${provider.name}`}
                        onClick={() => setConfirmDeleteFor(null)}
                      >
                        Cancelar
                      </Button>
                      <Button
                        size="sm"
                        variant="danger"
                        aria-label={`Confirmar exclusão da chave de ${provider.name}`}
                        disabled={busy !== ''}
                        onClick={() => void deleteSecret(provider)}
                      >
                        Apagar de vez
                      </Button>
                    </div>
                  ) : null}
                </div>
              ) : null}
            </Card>
          );
        })}
      </div>

      <Panel title="Rota padrão" meta="rota principal">
        <p className="mono">
          Atual:{' '}
          {currentRoute
            ? `${currentRoute.provider} · ${currentRoute.model || '(modelo do provedor)'}`
            : 'nenhuma rota padrão definida'}
        </p>
        <form className="prov-routing-form" onSubmit={saveRouting} noValidate>
          <Field label="Provedor padrão" htmlFor="prov-routing-provider">
            <Select
              id="prov-routing-provider"
              value={routingProvider}
              onChange={(e) => {
                routingDirtyRef.current = true;
                setRoutingProvider(e.target.value);
              }}
            >
              <option value="">Selecione…</option>
              {providers.map((p) => (
                <option key={p.name} value={p.name}>
                  {p.name}
                </option>
              ))}
            </Select>
          </Field>
          <Field label="Modelo padrão" htmlFor="prov-routing-model">
            <ModelSelect
              id="prov-routing-model"
              provider={routingProvider}
              value={routingModel}
              placeholder="ex.: gpt-x"
              disabled={!routingProvider}
              clearIfMissing
              onChange={(next) => {
                routingDirtyRef.current = true;
                setRoutingModel(next);
              }}
            />
          </Field>
          <Button
            type="submit"
            variant={routingProvider ? 'primary' : 'default'}
            disabled={routingSaving || !routingProvider}
          >
            {routingSaving ? 'Salvando…' : 'Salvar rota padrão'}
          </Button>
        </form>
        <Banner text={routingError} />
        <Banner text={routingNotice} tone="ok" />
        <p className="muted prov-secret-note">
          Gravado pelo daemon ao salvar; o resto da configuração fica intacto.
        </p>
      </Panel>
    </div>
  );
}
