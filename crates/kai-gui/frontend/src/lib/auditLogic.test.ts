import { describe, expect, it } from 'vitest';
import {
  ALL_KINDS,
  auditRow,
  auditSummary,
  clampPage,
  distinctKinds,
  filterAudit,
  pageCount,
  pageSlice,
  parseAuditLimit,
  recordKind,
  type AuditRecord,
} from './auditLogic';

// Registros como o daemon grava (mais recente primeiro), alternando tipos.
function records(n: number): AuditRecord[] {
  const kinds = ['config.reload', 'approve', 'secret.set'];
  return Array.from({ length: n }, (_, i) => {
    const kind = kinds[i % 3];
    return {
      ts: `2026-12-09T10:${String(i % 60).padStart(2, '0')}:00Z`,
      actor: `client:${i}`,
      action_id: kind === 'approve' ? `act${i}` : '',
      decision: kind,
      detail:
        kind === 'secret.set' ? { name: `chave${i}` } : { path: `/c/${i}.yaml` },
    };
  });
}

describe('auditoria: limite (1..1000, padrão 200)', () => {
  it('aceita vazio como padrão e valores na faixa', () => {
    expect(parseAuditLimit('')).toEqual({ ok: true, limit: 200 });
    expect(parseAuditLimit('  ')).toEqual({ ok: true, limit: 200 });
    expect(parseAuditLimit('50')).toEqual({ ok: true, limit: 50 });
    expect(parseAuditLimit(' 1000 ')).toEqual({ ok: true, limit: 1000 });
    expect(parseAuditLimit('1')).toEqual({ ok: true, limit: 1 });
  });

  it('recusa zero, acima de 1000, decimal e texto', () => {
    for (const raw of ['0', '1001', '5000', 'abc', '12.5', '-3']) {
      const parsed = parseAuditLimit(raw);
      expect(parsed.ok, raw).toBe(false);
      if (!parsed.ok) expect(parsed.error).toContain('1 a 1000');
    }
  });
});

describe('auditoria: filtro por texto e por tipo', () => {
  it('filtra por texto em qualquer campo, sem diferenciar maiúsculas', () => {
    const all = records(6);
    expect(filterAudit(all, 'CLIENT:4', ALL_KINDS)).toHaveLength(1);
    expect(filterAudit(all, 'CLIENT:4', ALL_KINDS)[0].actor).toBe('client:4');
    // O detalhe também é vasculhado.
    expect(filterAudit(all, 'chave5', ALL_KINDS)).toHaveLength(1);
    expect(filterAudit(all, 'act1', ALL_KINDS)).toHaveLength(1);
    expect(filterAudit(all, 'nada disso', ALL_KINDS)).toHaveLength(0);
    expect(filterAudit(all, '  ', ALL_KINDS)).toHaveLength(6);
  });

  it('filtra só o tipo escolhido e combina com o texto', () => {
    const all = records(9);
    const only = filterAudit(all, '', 'secret.set');
    expect(only).toHaveLength(3);
    expect(only.every((r) => recordKind(r) === 'secret.set')).toBe(true);
    expect(filterAudit(all, 'chave2', 'secret.set')).toHaveLength(1);
    expect(filterAudit(all, 'chave2', 'approve')).toHaveLength(0);
    expect(filterAudit(all, '', ALL_KINDS)).toHaveLength(9);
  });

  it('aceita o alias kind quando decision não veio', () => {
    const list: AuditRecord[] = [
      { ts: '2026-12-09T10:00:00Z', actor: 'gui', kind: 'allow', detail: {} },
      { ts: '2026-12-09T10:00:00Z', actor: 'gui', decision: 'deny', detail: {} },
    ];
    expect(distinctKinds(list)).toEqual(['allow', 'deny']);
    expect(filterAudit(list, '', 'allow')).toHaveLength(1);
  });

  it('tipos distintos em ordem alfabética, sem vazios', () => {
    expect(distinctKinds(records(6))).toEqual(['approve', 'config.reload', 'secret.set']);
    expect(distinctKinds([])).toEqual([]);
    expect(distinctKinds([{ decision: '' }])).toEqual([]);
  });
});

describe('auditoria: paginação de 50', () => {
  it('conta páginas com mínimo 1 e fatia na fronteira', () => {
    expect(pageCount(0)).toBe(1);
    expect(pageCount(50)).toBe(1);
    expect(pageCount(51)).toBe(2);
    expect(pageCount(120)).toBe(3);
    const all = records(120);
    expect(pageSlice(all, 0)).toHaveLength(50);
    expect(pageSlice(all, 1)[0].actor).toBe('client:50');
    expect(pageSlice(all, 2)).toHaveLength(20);
  });

  it('prende a página na última válida', () => {
    expect(clampPage(9, 120)).toBe(2);
    expect(clampPage(-1, 120)).toBe(0);
    expect(clampPage(3, 0)).toBe(0);
    expect(pageSlice(records(120), 9)).toHaveLength(20);
  });
});

describe('auditoria: linhas e resumo', () => {
  it('monta horário, ator, tipo, ferramenta e resumo do registro', () => {
    const row = auditRow({
      ts: '2026-12-09T10:02:00Z',
      actor: 'client:2',
      action_id: '',
      decision: 'secret.set',
      detail: { name: 'chave2' },
    });
    expect(row.tsLabel).toBe('09/12 10:02');
    expect(row.actor).toBe('client:2');
    expect(row.kind).toBe('secret.set');
    expect(row.tool).toBe('');
    expect(row.summary).toContain('chave2');

    const withTool = auditRow({
      ts: '2026-12-10T09:41:12Z',
      actor: 'gui',
      action_id: 'act_demo_1',
      decision: 'allow',
      detail: { tool: 'fs.list', summary: 'Listar crates/kai-gui' },
    });
    expect(withTool.tool).toBe('fs.list');
    expect(withTool.summary).toBe('Listar crates/kai-gui');
    expect(withTool.actionId).toBe('act_demo_1');
  });

  it('resumo declara total, recorte e limite carregado', () => {
    expect(auditSummary(5, 5, 200)).toBe('5 registro(s) carregados (limite 200)');
    expect(auditSummary(6, 1, 200)).toBe('1 de 6 registro(s) carregados (limite 200)');
  });
});
