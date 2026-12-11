import { describe, expect, it, vi } from 'vitest';
import {
  createSession,
  createSessionParams,
  filterSessions,
  formatDateTimePtBr,
  getSession,
  readSelectedSessionId,
  renameSession,
  renameSessionParams,
  saveSelectedSessionId,
  sessionGetParams,
  shortSessionId,
  sortSessionsByUpdatedDesc,
  turnCountLabel,
  visibleSessions,
  type SessionInfo,
} from './sessions';

function session(patch: Partial<SessionInfo>): SessionInfo {
  return {
    id: 'sess_1',
    title: 'Sessão um',
    cwd: '/home/joao/projeto',
    profile: 'interactive',
    controller: '',
    summary: '',
    created_at: '2026-12-09T15:03:00Z',
    updated_at: '2026-12-09T15:20:00Z',
    turn_count: 2,
    ...patch,
  };
}

const FIXTURE: SessionInfo[] = [
  session({
    id: 'sess_widgets',
    title: 'Revisão do parser de widgets',
    cwd: '/home/joao/kAI_Assistant',
    updated_at: '2026-12-10T09:41:00Z',
    turn_count: 4,
  }),
  session({
    id: 'sess_ops',
    title: 'Rotina de operações',
    cwd: '/home/joao/outro-projeto',
    updated_at: '2026-12-09T15:20:00Z',
    turn_count: 1,
  }),
  session({
    id: 'sess_antiga',
    title: 'Rascunho antigo',
    cwd: '/tmp/rascunhos',
    updated_at: '2026-12-01T08:00:00Z',
    turn_count: 0,
  }),
];

describe('sessions · filtro local', () => {
  it('filtra por título, cwd e id, sem maiúsculas nem acentos', () => {
    expect(filterSessions(FIXTURE, 'WIDGETS').map((s) => s.id)).toEqual(['sess_widgets']);
    expect(filterSessions(FIXTURE, 'outro-projeto').map((s) => s.id)).toEqual(['sess_ops']);
    expect(filterSessions(FIXTURE, 'SESS_ANTIGA').map((s) => s.id)).toEqual(['sess_antiga']);
    expect(filterSessions(FIXTURE, 'operacoes').map((s) => s.id)).toEqual(['sess_ops']);
    expect(filterSessions(FIXTURE, '  ').map((s) => s.id)).toEqual(FIXTURE.map((s) => s.id));
    expect(filterSessions(FIXTURE, 'nada-com-isso')).toEqual([]);
  });
});

describe('sessions · ordenação e formatação', () => {
  it('ordena por updated_at desc sem mutar a entrada', () => {
    const shuffled = [FIXTURE[2], FIXTURE[0], FIXTURE[1]];
    expect(sortSessionsByUpdatedDesc(shuffled).map((s) => s.id)).toEqual([
      'sess_widgets',
      'sess_ops',
      'sess_antiga',
    ]);
    expect(shuffled.map((s) => s.id)).toEqual(['sess_antiga', 'sess_widgets', 'sess_ops']);
    expect(visibleSessions(shuffled, '').map((s) => s.id)).toEqual([
      'sess_widgets',
      'sess_ops',
      'sess_antiga',
    ]);
  });

  it('formata datas em pt-BR (dd/mm/aaaa hh:mm)', () => {
    expect(formatDateTimePtBr('2026-12-10T09:41:00Z')).toBe('10/12/2026 09:41');
    expect(formatDateTimePtBr('2026-01-05T08:03:59Z')).toBe('05/01/2026 08:03');
    expect(formatDateTimePtBr('sem-data')).toBe('sem-data');
    expect(formatDateTimePtBr('')).toBe('');
  });

  it('encurta o id e rotula os turnos', () => {
    expect(shortSessionId('sess_demo_widgets')).toBe('sess_demo_wi…');
    expect(shortSessionId('curto')).toBe('curto');
    expect(turnCountLabel(1)).toBe('1 turno');
    expect(turnCountLabel(0)).toBe('0 turnos');
    expect(turnCountLabel(4)).toBe('4 turnos');
  });
});

describe('sessions · parâmetros de rename/create/get', () => {
  it('rename envia { session_id, title } aparado', async () => {
    const rpc = vi.fn(async () => ({ ok: true }));
    expect(renameSessionParams('sess_1', '  Novo título  ')).toEqual({
      session_id: 'sess_1',
      title: 'Novo título',
    });
    await renameSession(rpc, 'sess_1', '  Novo título  ');
    expect(rpc).toHaveBeenCalledWith('session.rename', {
      session_id: 'sess_1',
      title: 'Novo título',
    });
  });

  it('rename recusa título vazio sem chamar o daemon', async () => {
    const rpc = vi.fn(async () => ({ ok: true }));
    await expect(renameSession(rpc, 'sess_1', '   ')).rejects.toThrow('novo título');
    expect(rpc).not.toHaveBeenCalled();
  });

  it('create usa o título padrão "nova conversa"', async () => {
    const rpc = vi.fn(async () => ({ id: 'sess_nova' }));
    expect(createSessionParams()).toEqual({ title: 'nova conversa' });
    await createSession(rpc);
    expect(rpc).toHaveBeenCalledWith('session.create', { title: 'nova conversa' });
  });

  it('get pede só { session_id }, sem after_event', async () => {
    const rpc = vi.fn(async () => ({
      session: FIXTURE[0],
      turns: [{ role: 'user', content: 'oi', created_at: '2026-12-10T09:12:00Z' }],
      pending_approvals: [],
      recent_actions: [],
    }));
    expect(sessionGetParams('sess_widgets')).toEqual({ session_id: 'sess_widgets' });
    const detail = await getSession(rpc, 'sess_widgets');
    expect(rpc).toHaveBeenCalledWith('session.get', { session_id: 'sess_widgets' });
    expect(detail.session.id).toBe('sess_widgets');
    expect(detail.turns).toHaveLength(1);
  });
});

describe('sessions · abrir no chat', () => {
  it('guarda a sessão selecionada para a tela de conversa ler', () => {
    saveSelectedSessionId('sess_widgets');
    expect(readSelectedSessionId()).toBe('sess_widgets');
  });
});
