// Lógica pura de Ferramentas e roteamento: classe de risco das ferramentas
// (espelhando as classes de `kai-policy::ProposedAction::from_tool`),
// descrições em pt-BR, cadeias provedor/modelo e o destino seguro da
// simulação (`routing.explain` com preflight). A tela (`Tools.tsx`) faz o I/O.

import { short } from './fmt';

export interface ToolSpecLike {
  name: string;
  description: string;
}

export type RiskLevel = 'low' | 'medium' | 'high';
export type RiskGroupId = 'leitura' | 'escrita' | 'shell' | 'http' | 'midia' | 'mcp' | 'outras';

export interface RiskInfo {
  label: string;
  level: RiskLevel;
  group: RiskGroupId;
}

export const RISK_GROUPS: { id: RiskGroupId; label: string }[] = [
  { id: 'leitura', label: 'Leitura' },
  { id: 'escrita', label: 'Escrita' },
  { id: 'shell', label: 'Shell' },
  { id: 'http', label: 'Rede (HTTP)' },
  { id: 'midia', label: 'Mídia' },
  { id: 'mcp', label: 'MCP externo' },
  { id: 'outras', label: 'Outras' },
];

/**
 * Classe de risco pelo nome. Espelha `kai_policy::ProposedAction::from_tool`
 * (a GUI antiga fazia o mesmo sem depender de kai-policy): leitura → low,
 * escrita/rede/mídia → medium, shell/MCP/desconhecida → high. Só informativo:
 * quem decide se a ação roda é a política.
 */
export function riskOf(name: string): RiskInfo {
  switch (name) {
    case 'fs.read':
    case 'fs.list':
    case 'fs.search':
    case 'fs.glob':
    case 'headroom.retrieve':
    case 'skills.load':
      return { label: 'leitura', level: 'low', group: 'leitura' };
    case 'fs.write':
    case 'fs.edit':
      return { label: 'escrita em arquivo', level: 'medium', group: 'escrita' };
    case 'memory.write':
      return { label: 'escrita na memória', level: 'medium', group: 'escrita' };
    case 'shell.exec':
      return { label: 'comando no shell', level: 'high', group: 'shell' };
    case 'agent.spawn':
      return { label: 'delegar tarefa (subagente)', level: 'high', group: 'shell' };
    case 'agent.parallel':
      return { label: 'delegar tarefas (subagentes em paralelo)', level: 'high', group: 'shell' };
    case 'http.get':
      return { label: 'rede', level: 'medium', group: 'http' };
    case 'media.image_generate':
    case 'media.tts':
      return { label: 'mídia paga (grava arquivo)', level: 'medium', group: 'midia' };
    default:
      break;
  }
  if (name.startsWith('shell.')) return { label: 'comando no shell', level: 'high', group: 'shell' };
  if (name.startsWith('http.')) return { label: 'rede', level: 'medium', group: 'http' };
  if (name.startsWith('media.')) return { label: 'rede (provedor de mídia)', level: 'medium', group: 'midia' };
  if (name.startsWith('mcp:')) return { label: 'MCP externo', level: 'high', group: 'mcp' };
  return { label: 'desconhecida', level: 'high', group: 'outras' };
}

/** Origem legível: `mcp:<servidor>:<ferramenta>` → servidor; demais são nativas. */
export function mcpServer(name: string): string | null {
  if (!name.startsWith('mcp:')) return null;
  const server = name.slice('mcp:'.length).split(':')[0];
  return server ? server : null;
}

/**
 * Descrições das ferramentas nativas para a tela. O texto do daemon vai ao
 * modelo e fica em inglês; ferramentas MCP e novas usam o que o daemon mandar.
 * (Portado de `description_pt` da GUI antiga.)
 */
const DESCRIPTION_PT: Record<string, string> = {
  'fs.read': 'Lê um arquivo de texto do workspace',
  'fs.list': 'Lista uma pasta do workspace',
  'fs.search': 'Procura um trecho nos arquivos de texto do workspace',
  'fs.write': 'Cria ou sobrescreve um arquivo de texto no workspace',
  'shell.exec': 'Roda um comando no shell, dentro do workspace',
  'http.get': 'Baixa uma URL e devolve o conteúdo como texto',
  'media.image_generate': 'Gera uma imagem e salva no workspace',
  'media.tts': 'Converte texto em fala e salva o áudio no workspace',
  'media.transcribe': 'Transcreve um arquivo de áudio do workspace',
  'media.describe_image': 'Descreve ou responde perguntas sobre uma imagem',
  'media.listen': 'Responde perguntas sobre um arquivo de áudio',
  'media.embed': 'Calcula embeddings de textos',
  'media.decide': 'Responde perguntas de decisão tipadas sobre um estado',
  'media.models': 'Lista os modelos de um provedor',
  'media.rerank': 'Reordena documentos pela relevância para uma consulta',
  'fs.edit': 'Substitui um trecho exato num arquivo do workspace',
  'fs.glob': 'Procura caminhos por padrão (curinga) no workspace',
  'skills.load': 'Carrega o corpo completo de uma skill pelo nome',
  'agent.spawn': 'Delega uma tarefa delimitada a um subagente (1 nível)',
  'agent.parallel': 'Delega tarefas independentes a subagentes em paralelo (1 nível)',
  'headroom.retrieve': 'Recupera o original de uma saída comprimida',
  'memory.write': 'Acrescenta uma nota à memória de longo prazo',
};

export function descriptionPt(name: string): string | null {
  return DESCRIPTION_PT[name] ?? null;
}

/** `tool.list` do daemon: array de `{name, description}` (o handler serializa `ToolSpec`). */
export function parseToolList(raw: unknown): ToolSpecLike[] {
  if (!Array.isArray(raw)) return [];
  const out: ToolSpecLike[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const record = item as Record<string, unknown>;
    const name = typeof record.name === 'string' ? record.name : '';
    if (!name) continue;
    const daemonText = typeof record.description === 'string' ? record.description : '';
    out.push({ name, description: descriptionPt(name) ?? daemonText });
  }
  return out;
}

// ------------------------------------------------------------ política efetiva

export interface PolicyRule {
  tool?: unknown;
  effect?: unknown;
  reason?: unknown;
  [key: string]: unknown;
}

/** `config.get` expõe a política como `{policy: {rules: [...]}}`. */
export function parsePolicyRules(config: unknown): PolicyRule[] {
  if (!config || typeof config !== 'object') return [];
  const policy = (config as Record<string, unknown>).policy;
  if (!policy || typeof policy !== 'object') return [];
  const rules = (policy as Record<string, unknown>).rules;
  if (!Array.isArray(rules)) return [];
  return rules.filter((rule): rule is PolicyRule => !!rule && typeof rule === 'object');
}

export interface EffectivePolicy {
  effect: string;
  reason: string;
}

/**
 * Política efetiva de uma ferramenta sem argumentos: a primeira regra do
 * usuário cujo alvo é a ferramenta (nome exato ou curinga `prefixo*`),
 * espelhando `rule_matches` de kai-policy. Regras que só filtram pelo alvo
 * (caminho, domínio, trecho) não têm resposta sem argumentos — a tela mostra
 * "—" e a política padrão decide caso a caso.
 */
export function effectivePolicy(name: string, rules: readonly PolicyRule[]): EffectivePolicy | null {
  for (const rule of rules) {
    const tool = typeof rule.tool === 'string' ? rule.tool : null;
    if (!tool) continue;
    const matches =
      tool === name || (tool.endsWith('*') && name.startsWith(tool.slice(0, -1)));
    if (!matches) continue;
    return {
      effect: typeof rule.effect === 'string' ? rule.effect.toLowerCase() : '',
      reason: typeof rule.reason === 'string' ? rule.reason : '',
    };
  }
  return null;
}

// ------------------------------------------------------------ cadeias de roteamento

export interface RouteTarget {
  provider: string;
  model: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/** `[{provider, model}]` → texto "provedor/modelo" por linha (modelo pode ter `/`). */
export function chainText(value: unknown): string {
  if (!Array.isArray(value)) return '';
  return value
    .map((target) => {
      if (!isRecord(target)) return '';
      const provider = typeof target.provider === 'string' ? target.provider : '';
      const model = typeof target.model === 'string' ? target.model : '';
      return `${provider}/${model}`;
    })
    .filter((line) => line !== '/')
    .join('\n');
}

export type ParseChainResult =
  | { ok: true; targets: RouteTarget[] }
  | { ok: false; error: string };

/** "provedor/modelo" por linha → `[{provider, model}]`. O modelo pode ter `/`. */
export function parseChain(text: string): ParseChainResult {
  const out: RouteTarget[] = [];
  const lines = text.split('\n');
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index].trim();
    if (!line) continue;
    const slash = line.indexOf('/');
    const provider = slash >= 0 ? line.slice(0, slash).trim() : '';
    const model = slash >= 0 ? line.slice(slash + 1).trim() : '';
    if (!provider || !model) {
      return { ok: false, error: `Linha inválida (${index + 1}) — use provedor/modelo.` };
    }
    out.push({ provider, model });
  }
  return { ok: true, targets: out };
}

export interface RoutingValue {
  default: RouteTarget[];
  local_only: RouteTarget[];
  rules: unknown;
  decision: unknown;
}

export type BuildRoutingResult =
  | { ok: true; value: RoutingValue }
  | { ok: false; error: string };

/**
 * Monta o valor de `config.section_set {section: "routing"}` preservando
 * `rules` e `decision` exatamente como vieram do `config.get` carregado.
 */
export function buildRoutingValue(
  loadedRouting: unknown,
  defaultText: string,
  localText: string,
): BuildRoutingResult {
  const parsedDefault = parseChain(defaultText);
  if (!parsedDefault.ok) return { ok: false, error: `Cadeia padrão: ${parsedDefault.error}` };
  const parsedLocal = parseChain(localText);
  if (!parsedLocal.ok) {
    return { ok: false, error: `Cadeia somente local: ${parsedLocal.error}` };
  }
  const loaded = isRecord(loadedRouting) ? loadedRouting : {};
  return {
    ok: true,
    value: {
      default: parsedDefault.targets,
      local_only: parsedLocal.targets,
      rules: 'rules' in loaded ? loaded.rules : [],
      decision: 'decision' in loaded ? loaded.decision : null,
    },
  };
}

/** Nota exibida sob as cadeias: o que a tela não edita é preservado. */
export function routingNote(routing: unknown): string {
  const value = isRecord(routing) ? routing : {};
  const rules = Array.isArray(value.rules) ? value.rules.length : 0;
  const decision = isRecord(value.decision) ? value.decision.enabled === true : false;
  return (
    `${rules} regra(s) por tipo de tarefa e o roteador por decisão ` +
    `(${decision ? 'ligado' : 'desligado'}); edite as cadeias e o modelo abaixo.`
  );
}

// ------------------------------------------------------------ simulação de rota

export interface SimulationParams {
  prompt: string;
  local_only: boolean;
  task_type?: string;
  [key: string]: unknown;
}

/** Parâmetros da simulação a partir dos campos da tela (sem `expected_classifier`). */
export function simulationParams(prompt: string, taskType: string, localOnly: boolean): SimulationParams {
  const params: SimulationParams = { prompt, local_only: localOnly };
  const task = taskType.trim();
  if (task) params.task_type = task;
  return params;
}

/** Impressão digital do rascunho, para detectar edição durante o preflight. */
export function simulationFingerprint(params: SimulationParams): string {
  return JSON.stringify({
    prompt: params.prompt,
    local_only: params.local_only,
    task_type: params.task_type ?? '',
  });
}

export interface ClassifierTarget {
  provider: string;
  model: string;
}

export const PREFLIGHT_UNSAFE_MESSAGE =
  'O daemon não confirmou o destino com segurança. Atualize o daemon; o prompt não foi enviado.';

export type PreflightDecision =
  | { kind: 'error'; message: string }
  | { kind: 'confirm'; classifier: ClassifierTarget }
  | { kind: 'send'; classifier: null };

/**
 * Decide o que fazer com a resposta do preflight de `routing.explain`
 * (espelha a GUI antiga): sem `preflight: true` ou sem a chave `classifier`,
 * o prompt nunca sai; com classificador, o usuário confirma vendo o destino;
 * em modo somente local, classificador presente é recusado (o daemon de
 * verdade roda a cadeia local sem classificador nesse modo).
 */
export function evaluatePreflight(raw: unknown, localOnly: boolean): PreflightDecision {
  if (!isRecord(raw) || raw.preflight !== true || !('classifier' in raw)) {
    return { kind: 'error', message: PREFLIGHT_UNSAFE_MESSAGE };
  }
  const classifier = raw.classifier;
  let destination: ClassifierTarget | null = null;
  if (isRecord(classifier)) {
    const provider = typeof classifier.provider === 'string' ? classifier.provider : '';
    const model = typeof classifier.model === 'string' ? classifier.model : '';
    if (provider && model) destination = { provider, model };
  }
  if (classifier != null && (destination === null || localOnly)) {
    return { kind: 'error', message: PREFLIGHT_UNSAFE_MESSAGE };
  }
  if (destination) return { kind: 'confirm', classifier: destination };
  return { kind: 'send', classifier: null };
}

export interface ExplainResult {
  route: string;
  source: string;
  /** Percentual arredondado; `null` quando o daemon não mandou confiança. */
  confidencePct: number | null;
  confidenceLabel: string;
  /** Cadeia completa ("provedor/modelo"); a primeira entrada é o modelo escolhido. */
  chain: string[];
  chosen: string;
  /** Esforço de raciocínio escolhido pelo modelo de decisão, se houver. */
  effort: string;
  /** Motivo: campo `reason` ou `detail.reason`/resumo curto do detalhe. */
  reason: string;
}

/** Resposta de `routing.explain` (fluxo completo) → campos exibidos. */
export function parseExplainResult(raw: unknown): ExplainResult {
  const value = isRecord(raw) ? raw : {};
  const route = typeof value.route === 'string' ? value.route : '';
  const source = typeof value.source === 'string' ? value.source : '';
  const confidence = typeof value.confidence === 'number' ? value.confidence : null;
  const confidencePct = confidence === null ? null : Math.round(confidence * 100);
  const chain: string[] = Array.isArray(value.chain)
    ? value.chain.map((target) => {
        if (!isRecord(target)) return '';
        const provider = typeof target.provider === 'string' ? target.provider : '';
        const model = typeof target.model === 'string' ? target.model : '';
        return `${provider}/${model}`;
      }).filter((line) => line !== '' && line !== '/')
    : [];

  let reason = '';
  const topReason = typeof value.reason === 'string' ? value.reason : '';
  if (topReason) {
    reason = topReason;
  } else {
    const detail = value.detail;
    if (detail != null && !(isRecord(detail) && Object.keys(detail).length === 0)) {
      const detailReason = isRecord(detail) && typeof detail.reason === 'string' ? detail.reason : '';
      reason = detailReason || short(JSON.stringify(detail), 600);
    }
  }

  return {
    route,
    source,
    confidencePct,
    confidenceLabel: confidencePct === null ? '—' : `${confidencePct}%`,
    chain,
    chosen: chain[0] ?? '',
    effort: typeof value.effort === 'string' ? value.effort : '',
    reason,
  };
}
