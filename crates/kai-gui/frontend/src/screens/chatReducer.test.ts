import { describe, expect, it } from 'vitest';
import type { InboundEvent } from '../lib/bridge';
import type { SessionSnapshot } from '../lib/protocol';
import {
  applyChatEvent,
  applySnapshot,
  beginSubmission,
  initialChatState,
  isUncertainError,
  routeDisplayLabel,
  routeLabel,
  type ChatUiState,
} from './chatReducer';

const SESSION = {
  id: 'sess_1',
  title: 'Conversa de teste',
  cwd: '/tmp',
  profile: 'interactive',
  controller: '',
  summary: '',
  created_at: '2026-12-10T09:00:00Z',
  updated_at: '2026-12-10T09:05:00Z',
  turn_count: 0,
};

function withSession(overrides: Partial<ChatUiState> = {}): ChatUiState {
  return { ...initialChatState(), session: SESSION, sessions: [SESSION], ...overrides };
}

function ev(seq: number, kind: string, payload: unknown, sessionId = 'sess_1'): InboundEvent {
  return { seq, session_id: sessionId, kind, payload, ts: '2026-12-10T09:06:00Z' };
}

describe('chatReducer: streaming', () => {
  it('mostra o esforço escolhido ao lado da rota', () => {
    expect(routeLabel({ route: 'coding', effort: 'high' })).toBe('rota: coding · esforço high');
    expect(routeLabel({ route: 'chat' })).toBe('rota: chat');
  });

  it('traduz rules para regras no rótulo de exibição, preservando o esforço', () => {
    expect(routeDisplayLabel('rota: rules · esforço medium')).toBe('rota: regras · esforço medium');
    expect(routeDisplayLabel('rota: coding')).toBe('rota: coding');
    expect(routeDisplayLabel('')).toBe('');
  });

  it('run.started/text.delta/run.finished constroem as mensagens', () => {
    let state = withSession();
    state = applyChatEvent(state, ev(1, 'run.started', { run_id: 'run_1', prompt: 'Olá' })).state;
    state = applyChatEvent(state, ev(2, 'text.delta', { run_id: 'run_1', text: 'Oi, ' })).state;
    state = applyChatEvent(state, ev(3, 'text.delta', { run_id: 'run_1', text: 'tudo bem?' })).state;

    expect(state.busy).toBe(true);
    expect(state.runId).toBe('run_1');
    expect(state.messages.map((m) => [m.role, m.text])).toEqual([
      ['user', 'Olá'],
      ['assistant', 'Oi, tudo bem?'],
    ]);
    expect(state.messages[1].streaming).toBe(true);

    const done = applyChatEvent(state, ev(4, 'run.finished', { run_id: 'run_1', text: 'Oi, tudo bem!' }));
    expect(done.state.busy).toBe(false);
    expect(done.state.runId).toBeNull();
    expect(done.state.messages[1]).toMatchObject({ text: 'Oi, tudo bem!', streaming: false });
    expect(done.effects).toEqual([{ type: 'sound', kind: 'done' }]);
  });

  it('ignora eventos de outra sessão e com seq duplicado/antigo', () => {
    let state = withSession();
    state = applyChatEvent(state, ev(5, 'text.delta', { text: 'de outra' }, 'sess_2')).state;
    expect(state.messages).toHaveLength(0);
    expect(state.cursor).toBe(0);

    state = applyChatEvent(state, ev(5, 'text.delta', { run_id: 'r', text: 'a' })).state;
    const again = applyChatEvent(state, ev(5, 'text.delta', { run_id: 'r', text: 'a' })).state;
    expect(again.messages).toHaveLength(1);
    expect(again.messages[0].text).toBe('a');
    expect(again.cursor).toBe(5);
  });

  it('evento terminal de run antigo não reabre a UI', () => {
    let state = withSession({ terminalRuns: ['run_old'] });
    state = applyChatEvent(state, ev(1, 'run.started', { run_id: 'run_old', prompt: 'oi' })).state;
    expect(state.busy).toBe(false);
    expect(state.messages).toHaveLength(0);

    state = applyChatEvent(state, ev(2, 'run.finished', { run_id: 'run_old', text: 'velho' })).state;
    expect(state.messages).toHaveLength(0);
  });

  it('tool.proposed/tool.result viram tickets com saída truncada', () => {
    let state = withSession();
    state = applyChatEvent(state, ev(1, 'tool.proposed', { tool: 'fs.list', summary: 'Listar crates' })).state;
    state = applyChatEvent(
      state,
      ev(2, 'tool.result', { tool: 'fs.list', output: 'x'.repeat(1500), is_error: true }),
    ).state;
    expect(state.messages[0]).toMatchObject({ role: 'action', tool: 'fs.list' });
    expect(state.messages[1].role).toBe('error');
    expect(state.messages[1].text.length).toBeLessThanOrEqual(1200);
    expect(state.messages[1].text.endsWith('…')).toBe(true);
  });

  it('approval.requested vira cartão e pede som; usage soma tokens', () => {
    let state = withSession();
    const approval = applyChatEvent(
      state,
      ev(1, 'approval.requested', { tool: 'shell.exec', summary: 'cargo test' }),
    );
    state = approval.state;
    expect(approval.effects).toEqual([{ type: 'sound', kind: 'approval' }]);
    expect(state.messages[0]).toMatchObject({
      role: 'approval',
      text: 'Aprovação necessária — shell.exec: cargo test',
    });

    state = applyChatEvent(state, ev(2, 'usage', { input: 10, output: 5 })).state;
    state = applyChatEvent(state, ev(3, 'usage', { input: 2, output: 1 })).state;
    expect([state.tokensIn, state.tokensOut]).toEqual([12, 6]);
  });

  it('bufferiza durante o carregamento, sem duplicar seq', () => {
    const loading = withSession({ loading: true, targetId: 'sess_1' });
    const once = applyChatEvent(loading, ev(9, 'text.delta', { text: 'a' })).state;
    const twice = applyChatEvent(once, ev(9, 'text.delta', { text: 'a' })).state;
    expect(twice.messages).toHaveLength(0);
    expect(twice.buffered).toHaveLength(1);
  });
});

describe('chatReducer: envio', () => {
  it('beginSubmission adiciona a otimista e bloqueia segundo envio', () => {
    const state = beginSubmission(withSession(), {
      id: 'req_1',
      prompt: '  pergunta  ',
      draft: 'pergunta',
      attachments: [],
      choiceMessageId: null,
    });
    expect(state).not.toBeNull();
    if (!state) return;
    expect(state.messages[0]).toMatchObject({ role: 'user', text: 'pergunta', optimistic: true });
    expect(state.pending?.id).toBe('req_1');
    expect(
      beginSubmission(state, { id: 'req_2', prompt: 'outra', draft: '', attachments: [], choiceMessageId: null }),
    ).toBeNull();
    expect(
      beginSubmission(withSession(), { id: 'r', prompt: '   ', draft: '', attachments: [], choiceMessageId: null }),
    ).toBeNull();
  });

  it('classifica entrega incerta pelo prefixo do transporte', () => {
    expect(isUncertainError('Entrega incerta: timeout')).toBe(true);
    expect(isUncertainError(new Error('Entrega incerta: x'))).toBe(true);
    expect(isUncertainError('parâmetro inválido (42)')).toBe(false);
  });
});

describe('chatReducer: snapshot', () => {
  const snapshot: SessionSnapshot = {
    session: SESSION,
    turns: [
      { role: 'user', content: 'Pergunta', created_at: '2026-12-10T09:00:00Z' },
      { role: 'assistant', content: 'Resposta', created_at: '2026-12-10T09:01:00Z' },
    ],
    events: [
      ev(10, 'usage', { input: 100, output: 40 }),
      ev(11, 'provider.started', { provider: 'mock', model: 'mock' }),
      ev(12, 'routing.decided', { route: 'local' }),
    ],
    run: { run_id: 'run_9', status: 'finished' },
    event_cursor: 12,
    pending_approvals: [
      {
        id: 'ap_1',
        action_id: 'act_1',
        session_id: 'sess_1',
        tool: 'shell.exec',
        summary: 'cargo test',
        state: 'pending',
        created_at: '2026-12-10T09:02:00Z',
        decided_by: '',
      },
    ],
  };

  it('monta mensagens dos turnos, projeta o replay e lista aprovações', () => {
    const result = applySnapshot(initialChatState(), snapshot);
    expect(result.state.messages.map((m) => m.role)).toEqual(['user', 'assistant', 'approval']);
    expect(result.state.messages[2].text).toBe('Aprovação necessária — shell.exec: cargo test');
    expect([result.state.tokensIn, result.state.tokensOut]).toEqual([100, 40]);
    expect(result.state.modelLabel).toBe('mock · mock');
    expect(result.state.routeLabel).toBe('rota: local');
    expect(result.state.cursor).toBe(12);
    expect(result.state.loading).toBe(false);
    expect(result.state.terminalRuns).toContain('run_9');
  });

  it('recarregar com o mesmo cursor não duplica tokens no replay', () => {
    const first = applySnapshot(initialChatState(), snapshot).state;
    const second = applySnapshot(first, snapshot).state;
    expect(second.tokensIn).toBe(100);
    expect(second.messages).toHaveLength(3);
  });

  it('replay de tool.proposed/tool.result mantém os tickets no snapshot', () => {
    const withTickets: SessionSnapshot = {
      ...snapshot,
      events: [
        ...snapshot.events,
        ev(13, 'tool.proposed', { tool: 'shell.exec', summary: 'executar: echo ok' }),
        ev(14, 'tool.result', { tool: 'shell.exec', output: 'ok', is_error: false }),
      ],
      event_cursor: 14,
      pending_approvals: [],
    };
    const result = applySnapshot(initialChatState(), withTickets).state;
    const tickets = result.messages.filter((m) => m.role === 'action' || m.role === 'result');
    expect(tickets.map((m) => m.role)).toEqual(['action', 'result']);
    expect(tickets[1].text).toBe('ok');
    expect(tickets[1].isError).toBe(false);
  });
});
