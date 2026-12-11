// Regras puras do onboarding (porte de `needs_onboarding` e `default_route`
// do antigo `screens/onboarding.rs`), sem React nem ponte: o daemon valida
// tudo; aqui fica só a decisão que a tela já pode tomar antes de chamar.

/** Item de `provider.presets` (o daemon acrescenta `secret_configured`). */
export interface ProviderPreset {
  id: string;
  protocol?: string;
  base_url?: string;
  key_envs?: string[];
  auth?: string;
  secret_name?: string;
  secret_configured?: boolean;
}

/** Provedor dentro de `config.get` (só os campos que a regra consulta). */
export interface ConfigProviderLike {
  name?: string;
  kind?: string;
  [key: string]: unknown;
}

/** Rota padrão dentro de `config.get[].routing`. */
export interface RoutingTargetLike {
  provider?: string;
  model?: string;
  [key: string]: unknown;
}

/** Forma mínima de `config.get` consultada pelo onboarding. */
export interface ConfigLike {
  providers?: ConfigProviderLike[];
  routing?: {
    default?: RoutingTargetLike[];
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

export const FIRST_PROMPT =
  'Olá! Responda em uma frase curta, em português: você está funcionando?';
export const DEMO_TITLE = 'Demonstração do onboarding';

/** Timeout da mensagem de demonstração, como no onboarding antigo (90 s). */
export const DEMO_TIMEOUT_MS = 90_000;

/**
 * Abre sozinho na primeira conexão quando `config.get` é legível, não está
 * vazio e só tem o provedor `mock`. Lista vazia é resposta ilegível (o `all`
 * vazio abriria o assistente em qualquer `config.get` incompleto) — não abre.
 */
export function needsOnboarding(config: unknown): boolean {
  if (!config || typeof config !== 'object') return false;
  const providers = (config as ConfigLike).providers;
  if (!Array.isArray(providers) || providers.length === 0) return false;
  return providers.every((p) => p?.kind === 'mock');
}

/**
 * Rota padrão nova quando a atual está vazia ou só aponta para `mock`:
 * devolve a seção `routing` inteira (campos vizinhos preservados) com
 * `default` substituído; `null` quando não deve mexer (sem modelo, provedor
 * `mock`, config sem a lista de provedores ou rota já real).
 */
export function defaultRoute(
  config: unknown,
  provider: string,
  model: string,
): Record<string, unknown> | null {
  const modelId = model.trim();
  if (!modelId || provider === 'mock') return null;
  if (!config || typeof config !== 'object') return null;
  const cfg = config as ConfigLike;
  if (!Array.isArray(cfg.providers)) return null;

  const mockNames = new Set(
    cfg.providers
      .filter((p) => p?.kind === 'mock')
      .map((p) => p?.name)
      .filter((name): name is string => typeof name === 'string'),
  );
  const current = Array.isArray(cfg.routing?.default) ? cfg.routing.default : [];
  const onlyMock = current.every((target) => mockNames.has(target?.provider ?? ''));
  if (!onlyMock) return null;

  const routing: Record<string, unknown> =
    cfg.routing && typeof cfg.routing === 'object' && !Array.isArray(cfg.routing)
      ? { ...cfg.routing }
      : {};
  routing.default = [{ provider, model: modelId }];
  return routing;
}

/** O preset precisa de segredo? (o `mock` tem `secret_name` vazio). */
export function presetNeedsKey(preset: ProviderPreset | null | undefined): boolean {
  return Boolean(preset?.secret_name);
}

/**
 * Objeto `provider` de `config.provider_upsert` a partir do preset e do
 * modelo digitado: a chave nunca vai literal — só a referência
 * `secret://<nome>`; o modelo só entra informado e fora do `mock`.
 */
export function buildProviderUpsert(
  preset: ProviderPreset,
  model: string,
): Record<string, unknown> {
  const provider: Record<string, unknown> = { name: preset.id, kind: preset.id };
  const secretName = preset.secret_name ?? '';
  if (secretName) {
    provider.api_key = `secret://${secretName}`;
  }
  const modelId = model.trim();
  if (modelId && preset.id !== 'mock') {
    provider.model = modelId;
  }
  return provider;
}

export interface SecretSubmitResult {
  /** Estado seguinte do campo: sempre vazio depois do envio. */
  nextKeyValue: string;
  /** Parâmetros de `secret.set`, ou `null` quando não há o que enviar. */
  payload: { name: string; value: string } | null;
}

/**
 * Prepara o envio da chave: tira o valor digitado do estado (o campo é
 * limpo na hora, antes de qualquer `await`) e devolve só o payload de
 * `secret.set`. O valor não permanece no estado, no log nem em erro.
 */
export function prepareSecretSubmit(keyValue: string, secretName: string): SecretSubmitResult {
  if (!keyValue || !secretName) {
    return { nextKeyValue: '', payload: null };
  }
  return { nextKeyValue: '', payload: { name: secretName, value: keyValue } };
}
