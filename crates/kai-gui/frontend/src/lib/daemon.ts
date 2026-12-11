// Daemon e diagnóstico: montagem das fichas KV de `daemon.status`, das
// checagens de `daemon.doctor` e do portão de confirmação em dois passos
// (recarregar e, principalmente, desligar). Porte de `src/screens/daemon.rs`
// da GUI antiga (Slint), onde o desligamento só disparava depois do
// primeiro passo — aqui esse contrato vira uma função testável.

import { duration } from './fmt';

/** Texto de um valor JSON para exibição (string sem aspas), como o `fmt::text` antigo. */
export function textOf(v: unknown): string {
  if (v === null || v === undefined) return '';
  if (typeof v === 'string') return v;
  if (typeof v === 'object') return JSON.stringify(v);
  return String(v);
}

function asRecord(v: unknown): Record<string, unknown> | null {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : null;
}

/** Lista de strings de um campo (`warnings`, `restart_required`…). */
export function stringList(v: unknown, key: string): string[] {
  const rec = asRecord(v);
  const list = rec?.[key];
  if (!Array.isArray(list)) return [];
  return list.map((item) => textOf(item)).filter((s) => s.length > 0);
}

export interface KvRow {
  key: string;
  value: string;
}

/** "mock (mock)\nopenrouter (openai) — chave configurada" — como na GUI antiga. */
function providersText(v: unknown, withKey: boolean): string {
  if (!Array.isArray(v)) return 'nenhum';
  const lines = v.map((item) => {
    const p = asRecord(item);
    const name = textOf(p?.name) || '?';
    const kind = textOf(p?.kind) || '?';
    let line = `${name} (${kind})`;
    if (withKey) {
      if (p?.configured_secret === true) line += ' — chave configurada';
      else if (p?.configured_secret === false) line += ' — sem chave';
    }
    return line;
  });
  return lines.length > 0 ? lines.join('\n') : 'nenhum';
}

function joinNames(v: unknown): string {
  if (!Array.isArray(v)) return 'nenhum';
  const names = v.map((item) => textOf(item)).filter((s) => s.length > 0);
  return names.length > 0 ? names.join(', ') : 'nenhum';
}

function countLabel(k: string): string {
  switch (k) {
    case 'sessions': return 'Sessões';
    case 'runs': return 'Execuções';
    case 'actions': return 'Ações';
    case 'pending_approvals': return 'Aprovações pendentes';
    case 'jobs': return 'Jobs ativos';
    default: return `Contagem: ${k}`;
  }
}

const STATUS_CONSUMED = new Set([
  'version', 'protocol', 'pid', 'uptime_secs', 'workspace', 'socket',
  'provider', 'model', 'providers', 'mcp_servers', 'counts',
]);

/**
 * Ficha técnica de `daemon.status`: os campos conhecidos nas etiquetas da
 * GUI antiga, mais provedor/modelo quando o daemon os informa, contadores
 * com nome legível e qualquer campo escalar extra que venha na resposta
 * (mostrar o que vier, como KV mono). Campo vazio não ganha linha.
 */
export function statusRows(v: unknown): KvRow[] {
  const rec = asRecord(v);
  if (!rec) return [];
  const rows: KvRow[] = [];
  const push = (key: string, value: string | null): void => {
    if (value !== null && value !== '') rows.push({ key, value });
  };
  const scalar = (key: string): string | null => {
    const raw = rec[key];
    if (raw === null || raw === undefined || raw === '') return null;
    if (typeof raw === 'object') return null;
    return textOf(raw);
  };

  push('Versão', scalar('version'));
  push('Protocolo', scalar('protocol'));
  push('PID', scalar('pid'));
  const uptime = typeof rec.uptime_secs === 'number' ? rec.uptime_secs : null;
  push('Ativo há', uptime !== null ? duration(uptime) : null);
  push('Workspace', scalar('workspace'));
  push('Socket', scalar('socket'));
  push('Provedor', scalar('provider'));
  push('Modelo', scalar('model'));
  if ('providers' in rec) push('Provedores', providersText(rec.providers, false));
  if ('mcp_servers' in rec) push('Servidores MCP', joinNames(rec.mcp_servers));
  const counts = asRecord(rec.counts);
  if (counts) {
    for (const [k, n] of Object.entries(counts)) {
      rows.push({ key: countLabel(k), value: textOf(n) });
    }
  }
  for (const [k, raw] of Object.entries(rec)) {
    if (STATUS_CONSUMED.has(k)) continue;
    if (typeof raw === 'string' || typeof raw === 'number' || typeof raw === 'boolean') {
      push(k, textOf(raw));
    }
  }
  return rows;
}

/* ------------------------------------------------------------- doctor */

export type CheckStatus = 'ok' | 'warn' | 'error' | 'info';

export interface DoctorCheck {
  label: string;
  status: CheckStatus;
  value: string;
}

export const CHECK_STATUS_LABEL: Record<CheckStatus, string> = {
  ok: 'OK',
  warn: 'AVISO',
  error: 'ERRO',
  info: 'INFO',
};

function existsCheck(
  label: string,
  path: unknown,
  exists: unknown,
): DoctorCheck | null {
  if (path === undefined) return null;
  const p = textOf(path);
  if (exists === true) return { label, status: 'ok', value: p };
  if (exists === false) return { label, status: 'error', value: `${p} (não existe)` };
  return { label, status: 'info', value: p };
}

/**
 * Relatório de `daemon.doctor` como lista de checagens. O daemon não
 * devolve um veredito pronto por item: o estado de cada linha vem dos
 * campos reais (`socket_exists`, `configured_secret`, avisos), sem
 * afirmar o que a resposta não diz (ex.: o banco é só informado).
 */
export function doctorChecks(v: unknown): DoctorCheck[] {
  const rec = asRecord(v);
  if (!rec) return [];
  const out: DoctorCheck[] = [];

  const socket = existsCheck('Socket', rec.socket, rec.socket_exists);
  if (socket) out.push(socket);
  const workspace = existsCheck('Workspace', rec.workspace, rec.workspace_exists);
  if (workspace) out.push(workspace);

  if (typeof rec.db === 'string' && rec.db) {
    out.push({ label: 'Banco de dados', status: 'info', value: rec.db });
  }

  const memory = asRecord(rec.memory);
  if (memory) {
    const files = textOf(memory.files ?? 0);
    const chunks = textOf(memory.chunks ?? 0);
    out.push({
      label: 'Memória',
      status: 'info',
      value: `${files} arquivo(s), ${chunks} trecho(s)`,
    });
    const emb = typeof memory.embedding_model === 'string' ? memory.embedding_model : '';
    out.push(
      emb
        ? { label: 'Modelo de embeddings', status: 'ok', value: emb }
        : { label: 'Modelo de embeddings', status: 'warn', value: 'não configurado' },
    );
  }

  if (Array.isArray(rec.providers)) {
    for (const item of rec.providers) {
      const p = asRecord(item);
      if (!p) continue;
      const name = textOf(p.name) || '?';
      const kind = textOf(p.kind) || '?';
      if (p.configured_secret === true) {
        out.push({ label: `Provedor ${name}`, status: 'ok', value: `${kind} — chave configurada` });
      } else if (p.configured_secret === false) {
        out.push({ label: `Provedor ${name}`, status: 'warn', value: `${kind} — sem chave` });
      } else {
        out.push({ label: `Provedor ${name}`, status: 'info', value: kind });
      }
    }
  }

  if (rec.skills !== undefined) {
    const n = textOf(rec.skills);
    out.push({ label: 'Skills', status: 'info', value: `${n} carregada(s)` });
  }
  if (rec.policy_rules !== undefined) {
    const n = textOf(rec.policy_rules);
    out.push({ label: 'Regras de política', status: 'info', value: n });
  }
  if ('mcp_servers' in rec) {
    out.push({ label: 'Servidores MCP', status: 'info', value: joinNames(rec.mcp_servers) });
  }

  for (const w of stringList(rec, 'warnings')) {
    out.push({ label: 'Aviso do daemon', status: 'warn', value: w });
  }
  return out;
}

/* ---------------------------------------------- portão de confirmação */

/**
 * Confirmação em dois passos: o primeiro clique arma (`confirming`), o
 * segundo confirma e só então a ação dispara. Tocar em confirmar sem
 * armar antes (ou depois de cancelar) nunca dispara nada — é o contrato
 * que protege o `daemon.shutdown` na GUI antiga e vale para o reload.
 */
export type ConfirmGate = 'idle' | 'confirming';

export const IDLE_GATE: ConfirmGate = 'idle';

export function armConfirm(): ConfirmGate {
  return 'confirming';
}

export function cancelConfirm(): ConfirmGate {
  return 'idle';
}

export function confirmGate(gate: ConfirmGate): { fire: boolean; gate: ConfirmGate } {
  return gate === 'confirming' ? { fire: true, gate: 'idle' } : { fire: false, gate };
}
