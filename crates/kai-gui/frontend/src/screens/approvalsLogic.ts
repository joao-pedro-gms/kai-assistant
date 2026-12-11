// Lógica pura das aprovações: combinações válidas de decisão, risco do
// carimbo e filtro de pendentes. A tela (`Approvals.tsx`) faz o I/O.

import type { ApprovalInfo } from '../lib/protocol';

export type Decision = 'approve' | 'deny';
export type DecisionScope = 'once' | 'session';
export type Risk = 'allow' | 'ask' | 'deny';

export interface DecideParams {
  approval_id: string;
  decision: Decision;
  scope: DecisionScope;
}

/** Só três combinações são válidas: aprovar uma vez/na sessão e negar uma vez. */
export function isValidDecisionCombination(decision: string, scope: string): boolean {
  return (
    (decision === 'approve' && (scope === 'once' || scope === 'session')) ||
    (decision === 'deny' && scope === 'once')
  );
}

/** Parâmetros de `approval.decide`, ou `null` se a combinação for inválida. */
export function decideParams(
  approvalId: string,
  decision: Decision,
  scope: DecisionScope,
): DecideParams | null {
  if (!approvalId || !isValidDecisionCombination(decision, scope)) return null;
  return { approval_id: approvalId, decision, scope };
}

function riskFromText(text: string): Risk | null {
  const normalized = text.toLowerCase();
  if (/\b(deny|denied|block|bloquea\w*|negar|negado)\b/.test(normalized)) return 'deny';
  if (/\b(allow|permit\w*|autoriz\w*)\b/.test(normalized)) return 'allow';
  if (/\b(ask|perguntar|confirm\w*)\b/.test(normalized)) return 'ask';
  return null;
}

/**
 * Risco exibido no carimbo. O `ApprovalInfo` atual não traz campo de risco:
 * lê campos futuros (`decision`/`risk`/`classification`, se vierem), depois
 * o texto do resumo e, na dúvida, classifica como `ask` — afinal, estar
 * pendente significa que a política mandou perguntar.
 */
export function riskOf(approval: ApprovalInfo): Risk {
  const candidates: string[] = [];
  for (const key of ['decision', 'risk', 'classification', 'level']) {
    const value = approval[key];
    if (typeof value === 'string') candidates.push(value);
  }
  candidates.push(approval.summary, approval.tool, approval.state);
  for (const candidate of candidates) {
    const risk = riskFromText(candidate);
    if (risk) return risk;
  }
  return 'ask';
}

/** Pendentes visíveis: `state === 'pending'` e ainda não confirmados (ACK). */
export function pendingApprovals(
  list: readonly ApprovalInfo[],
  ackedIds: ReadonlySet<string> = new Set(),
): ApprovalInfo[] {
  return list.filter((item) => item.state === 'pending' && !ackedIds.has(item.id));
}
