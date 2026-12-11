// Lógica pura de tokens: parse de `tokens.stats` (contadores, séries por
// tipo e eventos recentes), montagem da seção `token_opt` para
// `config.section_set` e notas de instalação/recuperação. A tela
// (`Tokens.tsx`) faz o I/O. Números ausentes ou inválidos viram 0.

import { count, dayTime, short } from '../lib/fmt';

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function asObject(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function str(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

/** Número da estatística: ausente/inválido/negativo vira 0. */
export function statNum(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.max(0, Math.floor(value))
    : 0;
}

function strList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [];
}

// ------------------------------------------------------------------- opções

export const PONYTAIL_OPTIONS = ['off', 'lite', 'full', 'ultra'] as const;
export const RTK_OPTIONS = ['auto', 'off', 'require'] as const;
export const HEADROOM_OPTIONS = ['off', 'native', 'external'] as const;

// --------------------------------------------------------------- token_opt

export interface TokenOptForm {
  ponytail: string;
  rtk: string;
  rtk_binary: string;
  headroom: string;
  headroom_python: string;
  headroom_model: string;
  /** Texto do campo; serializa como número (ou é omitido se vazio). */
  headroom_min_tokens: string;
}

/** Padrões iguais aos de `TokenOptCfg::default()` no daemon. */
export function parseTokenOpt(section: unknown): TokenOptForm {
  const s = asObject(section);
  const opt = (key: string, fallback: string): string => {
    const value = s[key];
    return typeof value === 'string' && value !== '' ? value : fallback;
  };
  const min = s.headroom_min_tokens;
  return {
    ponytail: opt('ponytail', 'full'),
    rtk: opt('rtk', 'auto'),
    rtk_binary: str(s.rtk_binary),
    headroom: opt('headroom', 'native'),
    headroom_python: str(s.headroom_python),
    headroom_model: str(s.headroom_model),
    headroom_min_tokens:
      typeof min === 'number' && Number.isFinite(min) ? String(Math.max(0, Math.floor(min))) : '',
  };
}

export type TokenOptBuildResult =
  | { ok: true; params: { section: string; value: Record<string, unknown> } }
  | { ok: false; message: string };

/**
 * Monta `{section:"token_opt", value:{...}}`: campo vazio é omitido (vale o
 * padrão do daemon) e o mínimo precisa ser um inteiro não negativo.
 */
export function buildTokenOptParams(form: TokenOptForm): TokenOptBuildResult {
  const value: Record<string, unknown> = {};
  const put = (key: string, raw: string) => {
    const trimmed = raw.trim();
    if (trimmed) value[key] = trimmed;
  };
  put('ponytail', form.ponytail);
  put('rtk', form.rtk);
  put('rtk_binary', form.rtk_binary);
  put('headroom', form.headroom);
  put('headroom_python', form.headroom_python);
  put('headroom_model', form.headroom_model);
  const min = form.headroom_min_tokens.trim();
  if (min) {
    if (!/^\d+$/.test(min)) {
      return { ok: false, message: 'Mínimo de tokens do headroom deve ser um número inteiro.' };
    }
    value.headroom_min_tokens = Number(min);
  }
  return { ok: true, params: { section: 'token_opt', value } };
}

/** Aviso composto do salvamento de `token_opt` (inclui reinício exigido). */
export function optSaveNotice(raw: unknown): string {
  const o = asObject(raw);
  const notes = ['Configuração salva.'];
  const restart = strList(o.restart_required);
  if (restart.length > 0) {
    notes.push(`Exige reiniciar o daemon para valer: ${restart.join(', ')}.`);
  }
  const warnings = strList(o.warnings);
  if (warnings.length > 0) notes.push(`Avisos: ${warnings.join(' · ')}`);
  return notes.join(' ');
}

// -------------------------------------------------------------------- stats

export interface RtkGainSummary {
  total_saved: number;
  total_commands: number;
  avg_savings_pct: number;
}

export interface TokensStats {
  ponytail: string;
  rtk: {
    mode: string;
    found: boolean;
    binary: string;
    version: string;
    gain: RtkGainSummary | null;
  };
  headroom: {
    mode: string;
    min_tokens: number;
    external_available: boolean;
    venv_python: string;
  };
  savings: {
    total_before: number;
    total_after: number;
    total_saved: number;
    events: number;
    ccr_stored: number;
    by_kind: { kind: string; saved: number; events: number }[];
    recent: { ts: string; when: string; kind: string; detail: string; before: number; after: number; change: string }[];
  };
}

/** `tokens.stats` completo; qualquer número ausente vira 0 e listas, vazias. */
export function parseTokensStats(raw: unknown): TokensStats {
  const v = asObject(raw);
  const rtk = asObject(v.rtk);
  const gainSummary = asObject(asObject(rtk.gain).summary);
  const hasGain = Object.keys(gainSummary).length > 0;
  const headroom = asObject(v.headroom);
  const savings = asObject(v.savings);
  const byKindRaw = asObject(savings.by_kind);
  const by_kind = Object.entries(byKindRaw)
    .map(([kind, entry]) => {
      const e = asObject(entry);
      return { kind, saved: statNum(e.saved), events: statNum(e.events) };
    })
    .sort((a, b) => b.saved - a.saved || a.kind.localeCompare(b.kind));
  const recentRaw = Array.isArray(savings.recent) ? savings.recent : [];
  const recent = recentRaw.map((item) => {
    const r = asObject(item);
    const before = statNum(r.before);
    const after = statNum(r.after);
    const ts = str(r.ts);
    return {
      ts,
      when: dayTime(ts),
      kind: str(r.kind),
      detail: short(str(r.detail), 80),
      before,
      after,
      change: `${count(before)} → ${count(after)}`,
    };
  });
  return {
    ponytail: str(v.ponytail) || '—',
    rtk: {
      mode: str(rtk.mode),
      found: rtk.found === true,
      binary: str(rtk.binary),
      version: str(rtk.version),
      gain: hasGain
        ? {
            total_saved: statNum(gainSummary.total_saved),
            total_commands: statNum(gainSummary.total_commands),
            avg_savings_pct:
              typeof gainSummary.avg_savings_pct === 'number' &&
              Number.isFinite(gainSummary.avg_savings_pct)
                ? gainSummary.avg_savings_pct
                : 0,
        }
        : null,
    },
    headroom: {
      mode: str(headroom.mode),
      min_tokens: statNum(headroom.min_tokens),
      external_available: headroom.external_available === true,
      venv_python: str(headroom.venv_python),
    },
    savings: {
      total_before: statNum(savings.total_before),
      total_after: statNum(savings.total_after),
      total_saved: statNum(savings.total_saved),
      events: statNum(savings.events),
      ccr_stored: statNum(savings.ccr_stored),
      by_kind,
      recent,
    },
  };
}

/** "auto · rtk 0.9" quando achado; "auto · binário não encontrado" senão. */
export function rtkLabel(stats: TokensStats): string {
  const { mode, found, binary, version } = stats.rtk;
  if (!found) return `${mode} · binário não encontrado`;
  return `${mode} · ${version || binary || 'encontrado'}`;
}

/** "5,0 mil tokens em 12 comandos (61,3%)", ou vazio sem ganho medido. */
export function rtkGainLabel(stats: TokensStats): string {
  const gain = stats.rtk.gain;
  if (!gain) return '';
  const pct = `${gain.avg_savings_pct.toFixed(1).replace('.', ',')}%`;
  return `${count(gain.total_saved)} tokens em ${gain.total_commands} comandos (${pct})`;
}

/** "native · mínimo 800 tokens" (+ disponibilidade do externo, se for o caso). */
export function headroomLabel(stats: TokensStats): string {
  const hr = stats.headroom;
  let label = `${hr.mode} · mínimo ${count(hr.min_tokens)} tokens`;
  if (hr.mode === 'external') {
    label += hr.external_available ? ' · externo disponível' : ' · externo indisponível (instale abaixo)';
  }
  return label;
}

// ------------------------------------------------------- retrieve/instalar

export interface RetrievedOriginal {
  id: string;
  tool: string;
  ts: string;
  original: string;
}

/** Resposta de `tokens.retrieve`. */
export function parseRetrieved(raw: unknown): RetrievedOriginal {
  const o = asObject(raw);
  return { id: str(o.id), tool: str(o.tool), ts: str(o.ts), original: str(o.original) };
}

/** Nota de sucesso de `tokens.headroom_install`. */
export function headroomInstallNote(raw: unknown): string {
  return `Headroom instalado em ${str(asObject(raw).python)}. Use o modo external para ativá-lo.`;
}

/** Nota de sucesso de `tokens.ponytail_install`. */
export function ponytailInstallNote(raw: unknown): string {
  const o = asObject(raw);
  return `Skill ponytail gravada em ${str(o.path)} (${statNum(o.skills)} skills carregadas).`;
}
