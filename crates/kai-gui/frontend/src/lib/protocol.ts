// DTOs do protocolo do daemon (`crates/kai-protocol`), espelhados para o
// frontend. Só os campos que as telas de conversa/aprovações consomem.

import type { InboundEvent } from './bridge';

export interface SessionInfo {
  id: string;
  title: string;
  cwd: string;
  profile: string;
  controller: string;
  summary: string;
  created_at: string;
  updated_at: string;
  turn_count: number;
}

export interface TurnInfo {
  role: string;
  content: string;
  created_at: string;
}

export interface ApprovalInfo {
  id: string;
  action_id: string;
  session_id: string;
  tool: string;
  summary: string;
  state: string;
  created_at: string;
  decided_by: string;
  /** Campos extras que versões futuras do daemon possam trazer (risco). */
  [key: string]: unknown;
}

/** Objeto `run` do snapshot de `session.get` (campos podem vir ausentes). */
export interface RunSnapshot {
  run_id?: string;
  status?: string;
  request_id?: string;
  [key: string]: unknown;
}

/** Resposta de `session.get`: sessão, turnos, replay de eventos e run ativo. */
export interface SessionSnapshot {
  session: SessionInfo;
  turns: TurnInfo[];
  events: InboundEvent[];
  run: RunSnapshot;
  event_cursor?: number;
  pending_approvals?: ApprovalInfo[];
}
