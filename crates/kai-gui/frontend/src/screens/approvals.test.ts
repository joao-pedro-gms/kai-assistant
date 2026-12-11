import { describe, expect, it } from 'vitest';
import type { ApprovalInfo } from '../lib/protocol';
import {
  decideParams,
  isValidDecisionCombination,
  pendingApprovals,
  riskOf,
} from './approvalsLogic';

function approval(overrides: Partial<ApprovalInfo> = {}): ApprovalInfo {
  return {
    id: 'ap_1',
    action_id: 'act_1',
    session_id: 'sess_1234567890abcdef',
    tool: 'shell.exec',
    summary: 'cargo test --locked',
    state: 'pending',
    created_at: '2026-12-10T09:00:00Z',
    decided_by: '',
    ...overrides,
  };
}

describe('aprovações: combinações de decisão', () => {
  it('envia os params corretos de approval.decide', () => {
    expect(decideParams('ap_1', 'approve', 'once')).toEqual({
      approval_id: 'ap_1',
      decision: 'approve',
      scope: 'once',
    });
    expect(decideParams('ap_1', 'approve', 'session')).toEqual({
      approval_id: 'ap_1',
      decision: 'approve',
      scope: 'session',
    });
    expect(decideParams('ap_1', 'deny', 'once')).toEqual({
      approval_id: 'ap_1',
      decision: 'deny',
      scope: 'once',
    });
  });

  it('recusa combinações inválidas (negar em sessão, id vazio)', () => {
    expect(isValidDecisionCombination('deny', 'session')).toBe(false);
    expect(isValidDecisionCombination('approve', 'forever')).toBe(false);
    expect(decideParams('ap_1', 'deny', 'session')).toBeNull();
    expect(decideParams('', 'approve', 'once')).toBeNull();
  });
});

describe('aprovações: lista de pendentes', () => {
  it('filtra só pending e remove confirmados no ACK', () => {
    const list = [
      approval({ id: 'ap_1' }),
      approval({ id: 'ap_2', state: 'approved' }),
      approval({ id: 'ap_3', state: 'pending' }),
      approval({ id: 'ap_4', state: 'denied' }),
    ];
    expect(pendingApprovals(list).map((a) => a.id)).toEqual(['ap_1', 'ap_3']);
    // ACK de ap_1: mesmo que o daemon ainda o liste, ele sai da tela.
    expect(pendingApprovals(list, new Set(['ap_1'])).map((a) => a.id)).toEqual(['ap_3']);
  });
});

describe('aprovações: risco do carimbo', () => {
  it('só usa campos estruturados e cai para ASK no texto livre', () => {
    expect(riskOf(approval({ summary: 'cargo test' }))).toBe('ask');
    // Texto livre não é veredito: "bloquear" ou "allow" no resumo não muda o carimbo.
    expect(riskOf(approval({ summary: 'Ação para bloquear a rede' }))).toBe('ask');
    expect(riskOf(approval({ summary: 'allow access to files' }))).toBe('ask');
    expect(riskOf(approval({ risk: 'allow' }))).toBe('allow');
    expect(riskOf(approval({ decision: 'deny' }))).toBe('deny');
  });
});
