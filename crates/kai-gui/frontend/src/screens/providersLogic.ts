// Lógica pura dos provedores: parse das respostas de `config.get`/
// `provider.presets`/`secret.status`, validação do formulário e montagem dos
// parâmetros de `config.provider_upsert`/`config.section_set` (routing).
// A tela (`Providers.tsx`) faz o I/O; o segredo em si nunca passa por aqui —
// só a referência `secret://nome` e o estado "definida/não definida".

export interface ProviderInfo {
  name: string;
  kind: string;
  base_url: string;
  model: string;
  api_key_ref: string;
}

export interface ProviderForm {
  name: string;
  kind: string;
  base_url: string;
  model: string;
  /** Referência da chave (`secret://nome` ou `env://VAR`), nunca o valor. */
  api_key: string;
}

export interface PresetInfo {
  id: string;
  protocol: string;
  base_url: string;
  key_envs: string[];
  auth: string;
  secret_name: string;
  secret_configured: boolean;
}

export interface RouteTarget {
  provider: string;
  model: string;
}

export type RoutingRaw = Record<string, unknown>;

export interface WriteOutcome {
  warnings: string[];
  restart_required: string[];
}

export type ProviderBuildResult =
  | { ok: true; params: { provider: Record<string, string> } }
  | { ok: false; field: string; message: string };

export type KeyBadgeTone = 'default' | 'ok' | 'warn' | 'info';

export interface KeyBadge {
  label: string;
  tone: KeyBadgeTone;
}

function asObject(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function str(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function strList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [];
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

// ------------------------------------------------------------------- parsing

/** `config.get.providers` → linhas da lista (null vira texto vazio). */
export function parseProviders(config: unknown): ProviderInfo[] {
  const list = asObject(config).providers;
  if (!Array.isArray(list)) return [];
  return list.map((item) => {
    const p = asObject(item);
    return {
      name: str(p.name),
      kind: str(p.kind),
      base_url: str(p.base_url),
      model: str(p.model),
      api_key_ref: str(p.api_key_ref),
    };
  });
}

/** `provider.presets` (lista) → presets utilizáveis no formulário. */
export function parsePresets(raw: unknown): PresetInfo[] {
  if (!Array.isArray(raw)) return [];
  return raw.map((item) => {
    const p = asObject(item);
    return {
      id: str(p.id),
      protocol: str(p.protocol),
      base_url: str(p.base_url),
      key_envs: strList(p.key_envs),
      auth: str(p.auth),
      secret_name: str(p.secret_name),
      secret_configured: p.secret_configured === true,
    };
  });
}

export function parseConfigPath(config: unknown): string {
  return str(asObject(config).path);
}

/** Seção `routing` como veio do daemon (para preservar os demais campos). */
export function parseRouting(config: unknown): RoutingRaw {
  return asObject(asObject(config).routing);
}

/** Primeiro destino de `routing.default`, ou `null` se não houver. */
export function defaultRoute(routing: RoutingRaw): RouteTarget | null {
  const list = routing.default;
  if (!Array.isArray(list) || list.length === 0) return null;
  const first = asObject(list[0]);
  const provider = str(first.provider).trim();
  if (!provider) return null;
  return { provider, model: str(first.model).trim() };
}

/** `secret.status` responde um mapa nome → existe?. */
export function parseSecretStatus(raw: unknown): Record<string, boolean> {
  const out: Record<string, boolean> = {};
  for (const [name, value] of Object.entries(asObject(raw))) {
    if (typeof value === 'boolean') out[name] = value;
  }
  return out;
}

/** Avisos/`restart_required` de uma gravação do daemon. */
export function parseWriteOutcome(raw: unknown): WriteOutcome {
  const o = asObject(raw);
  return {
    warnings: strList(o.warnings),
    restart_required: strList(o.restart_required),
  };
}

/** Resultado de `provider.test`: ok, latência e detalhe legível. */
export function describeTestResult(raw: unknown): {
  ok: boolean;
  latency_ms: number;
  detail: string;
  text: string;
} {
  const o = asObject(raw);
  const ok = o.ok === true;
  const latency =
    typeof o.latency_ms === 'number' && Number.isFinite(o.latency_ms)
      ? Math.max(0, Math.floor(o.latency_ms))
      : 0;
  const detail = str(o.detail);
  const text = `${ok ? 'Funcionou' : 'Falhou'} ${ok ? 'em' : 'após'} ${latency} ms${detail ? ` · ${detail}` : ''}`;
  return { ok, latency_ms: latency, detail, text };
}

// ------------------------------------------------------------------ segredos

/** `[a-z0-9._-]{1,64}` — mesmo contrato do daemon para nomes de segredo. */
export function validSecretName(name: string): boolean {
  return /^[a-z0-9._-]{1,64}$/.test(name);
}

function validEnvVar(name: string): boolean {
  return name.length >= 1 && name.length <= 128 && /^[A-Za-z_][A-Za-z0-9_]*$/.test(name);
}

/** Nome do segredo quando a referência é `secret://nome`; senão vazio. */
export function secretNameFromRef(ref: string): string {
  return ref.startsWith('secret://') ? ref.slice('secret://'.length) : '';
}

export function secretNameOf(provider: ProviderInfo): string {
  return secretNameFromRef(provider.api_key_ref);
}

/** Nomes a consultar em `secret.status` (dedup, só válidos, máx. 64). */
export function secretNamesForStatus(providers: readonly ProviderInfo[]): string[] {
  const names = providers.map(secretNameOf).filter(validSecretName);
  return [...new Set(names)].sort().slice(0, 64);
}

/**
 * Etiqueta do estado da chave. Para `secret://` é "chave guardada" quando o
 * Secret Service confirma e "chave ausente" quando ele diz que não existe;
 * `secrets === null` significa "ainda não consultado".
 */
export function keyBadge(
  provider: ProviderInfo,
  secrets: Record<string, boolean> | null,
): KeyBadge {
  const ref = provider.api_key_ref;
  const secretName = secretNameFromRef(ref);
  if (secretName) {
    if (secrets === null) return { label: 'chave: consultando…', tone: 'default' };
    if (secrets[secretName] === true) return { label: 'chave guardada', tone: 'ok' };
    if (secrets[secretName] === false) return { label: 'chave ausente', tone: 'warn' };
    return { label: 'estado da chave desconhecido', tone: 'warn' };
  }
  if (ref.startsWith('env://')) return { label: `chave via ${ref}`, tone: 'info' };
  if (ref === 'literal') return { label: 'chave literal no arquivo', tone: 'warn' };
  return { label: 'sem chave', tone: 'default' };
}

/** Texto longo do estado da chave (linha "Chave" do cartão). */
export function keyStateText(
  provider: ProviderInfo,
  secrets: Record<string, boolean> | null,
): string {
  const ref = provider.api_key_ref;
  const secretName = secretNameFromRef(ref);
  if (secretName) {
    if (secrets === null) return 'consultando o chaveiro…';
    if (secrets[secretName] === true) return 'definida no chaveiro';
    if (secrets[secretName] === false) return 'não definida no chaveiro';
    return 'estado desconhecido';
  }
  if (ref.startsWith('env://')) return `lida da variável ${ref.slice('env://'.length)}`;
  if (ref === 'literal') return 'chave literal no arquivo — mova para o chaveiro';
  return 'sem chave';
}

/**
 * Valor a PREENCHER no campo de referência ao editar: só referências
 * (`secret://`/`env://`) voltam; `literal` e vazio ficam em branco (o daemon
 * preserva o que já está no arquivo quando o campo é omitido).
 */
export function editableApiKeyRef(provider: ProviderInfo): string {
  const ref = provider.api_key_ref.trim();
  return ref.startsWith('secret://') || ref.startsWith('env://') ? ref : '';
}

/**
 * Consome o valor digitado para envio: devolve o mapa de campos SEM o segredo
 * e o valor capturado. A tela aplica o mapa ao estado antes de chamar o
 * `secret.set`, então o valor não permanece no estado após o submit.
 */
export function consumeSecretValue(
  values: Record<string, string>,
  secretName: string,
): { values: Record<string, string>; value: string } {
  const next = { ...values };
  const value = next[secretName] ?? '';
  delete next[secretName];
  return { values: next, value };
}

// --------------------------------------------------------------- validação

/** Nome do provedor: `[a-z0-9_-]`, de 1 a 64 caracteres. */
export function validateProviderName(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) return 'Informe o nome do provedor.';
  if (trimmed.length > 64) return 'Nome do provedor muito longo (máx. 64 caracteres).';
  if (!/^[a-z0-9_-]+$/.test(trimmed)) {
    return 'Nome inválido: use apenas letras minúsculas, números, "_" e "-" ([a-z0-9_-]).';
  }
  return '';
}

/** URL base: http(s) obrigatória quando o provedor não é mock. */
export function validateBaseUrl(url: string, kind: string): string {
  const trimmed = url.trim();
  if (!trimmed) return '';
  if (kind.trim().toLowerCase() === 'mock') return '';
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === 'http:' || parsed.protocol === 'https:') return '';
  } catch {
    // Cai para a mensagem abaixo.
  }
  return 'A URL base deve começar com http:// ou https://.';
}

/**
 * Referência da chave: vazia, `secret://nome`, `env://VAR` ou o sentinela
 * `literal` (omitido ao salvar). Qualquer outra coisa — inclusive uma chave
 * colada no campo errado — é recusada SEM ecoar o que foi digitado.
 */
export function validateApiKeyRef(ref: string): string {
  const trimmed = ref.trim();
  if (!trimmed || trimmed === 'literal') return '';
  if (trimmed.startsWith('secret://')) {
    return validSecretName(trimmed.slice('secret://'.length))
      ? ''
      : 'Referência da chave inválida: use secret://nome com nome [a-z0-9._-].';
  }
  if (trimmed.startsWith('env://')) {
    return validEnvVar(trimmed.slice('env://'.length))
      ? ''
      : 'Referência da chave inválida: use env://VAR.';
  }
  return 'Referência da chave inválida: use secret://nome ou env://VAR. A chave em si vai no campo de chave do cartão, depois de salvar.';
}

/**
 * Monta `{provider:{...}}` para `config.provider_upsert`: campos vazios são
 * OMITIDOS (a mescla do daemon preserva o que já existe) e a referência
 * `literal` nunca é reenviada.
 */
export function buildProviderParams(form: ProviderForm): ProviderBuildResult {
  const nameError = validateProviderName(form.name);
  if (nameError) return { ok: false, field: 'name', message: nameError };
  const kind = form.kind.trim().toLowerCase();
  if (!kind) return { ok: false, field: 'kind', message: 'Informe o tipo do provedor.' };
  const urlError = validateBaseUrl(form.base_url, kind);
  if (urlError) return { ok: false, field: 'base_url', message: urlError };
  const keyError = validateApiKeyRef(form.api_key);
  if (keyError) return { ok: false, field: 'api_key', message: keyError };

  const provider: Record<string, string> = { name: form.name.trim(), kind };
  const baseUrl = form.base_url.trim();
  if (baseUrl) provider.base_url = baseUrl;
  const model = form.model.trim();
  if (model) provider.model = model;
  const apiKey = form.api_key.trim();
  if (apiKey && apiKey !== 'literal') provider.api_key = apiKey;
  return { ok: true, params: { provider } };
}

// ---------------------------------------------------------------- formulário

export function blankProviderForm(): ProviderForm {
  return { name: '', kind: '', base_url: '', model: '', api_key: '' };
}

export function formFromProvider(provider: ProviderInfo): ProviderForm {
  return {
    name: provider.name,
    kind: provider.kind,
    base_url: provider.base_url,
    model: provider.model,
    api_key: editableApiKeyRef(provider),
  };
}

/** Opções do select de tipo: ids dos presets mais o kind atual, sem repetir. */
export function kindOptions(presets: readonly PresetInfo[], currentKind: string): string[] {
  const options = presets.map((p) => p.id).filter(Boolean);
  const current = currentKind.trim();
  if (current && !options.includes(current)) options.push(current);
  return options.length > 0 ? options : ['mock', 'openrouter'];
}

/** Nome sugerido para um provedor novo a partir do preset (sufixo se ocupado). */
export function suggestedPresetName(presetId: string, existingNames: readonly string[]): string {
  if (!existingNames.includes(presetId)) return presetId;
  let n = 2;
  while (existingNames.includes(`${presetId}-${n}`)) n += 1;
  return `${presetId}-${n}`;
}

export function presetToForm(
  preset: PresetInfo,
  existingNames: readonly string[],
): ProviderForm {
  return {
    name: suggestedPresetName(preset.id, existingNames),
    kind: preset.id,
    base_url: preset.base_url,
    model: '',
    api_key: preset.secret_name ? `secret://${preset.secret_name}` : '',
  };
}

/** O provedor embutido `mock` nunca pode ser removido pela tela. */
export function isMockProvider(provider: ProviderInfo): boolean {
  return provider.name === 'mock';
}

export function canRemoveProvider(provider: ProviderInfo): boolean {
  return !isMockProvider(provider);
}

// -------------------------------------------------------------------- rotas

/** Validação da rota padrão: provedor obrigatório (e conhecido), modelo idem. */
export function validateRouting(
  provider: string,
  model: string,
  knownProviders: readonly string[] = [],
): string {
  if (!provider.trim()) return 'Escolha o provedor padrão.';
  if (knownProviders.length > 0 && !knownProviders.includes(provider.trim())) {
    return 'Provedor padrão desconhecido: escolha um provedor da lista.';
  }
  if (!model.trim()) return 'Informe o modelo padrão.';
  return '';
}

/**
 * Parâmetros de `config.section_set` para a rota padrão, preservando o resto
 * da seção `routing` como veio do daemon.
 */
export function buildRoutingSetParams(
  routing: RoutingRaw,
  provider: string,
  model: string,
): { section: string; value: RoutingRaw } {
  return {
    section: 'routing',
    value: {
      ...routing,
      default: [{ provider: provider.trim(), model: model.trim() }],
    },
  };
}
