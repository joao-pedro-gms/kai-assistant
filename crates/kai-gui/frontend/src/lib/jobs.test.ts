import { describe, expect, it } from 'vitest';
import {
  buildJobParams,
  intervalToSecs,
  jobAttemptLabel,
  jobIntervalLabel,
  jobLastLabel,
  jobNextLabel,
  jobSessionLabel,
} from './jobs';

describe('intervalToSecs', () => {
  it('converte as quatro unidades', () => {
    expect(intervalToSecs('30', 's')).toEqual({ ok: true, secs: 30 });
    expect(intervalToSecs('10', 'min')).toEqual({ ok: true, secs: 600 });
    expect(intervalToSecs(' 2 ', 'h')).toEqual({ ok: true, secs: 7200 });
    expect(intervalToSecs('1', 'd')).toEqual({ ok: true, secs: 86400 });
  });

  it('respeita o mínimo de 5 segundos do daemon', () => {
    expect(intervalToSecs('5', 's')).toEqual({ ok: true, secs: 5 });
    expect(intervalToSecs('4', 's')).toEqual({
      ok: false,
      error: 'O intervalo mínimo é de 5 segundos.',
    });
    expect(intervalToSecs('0', 'min')).toMatchObject({ ok: false });
    expect(intervalToSecs('-1', 'h')).toMatchObject({ ok: false });
  });

  it('rejeita texto, fração e vazio', () => {
    expect(intervalToSecs('x', 'min')).toMatchObject({
      ok: false,
      error: 'Use um número inteiro. O intervalo mínimo é de 5 segundos.',
    });
    expect(intervalToSecs('1.5', 'h')).toMatchObject({ ok: false });
    expect(intervalToSecs('', 's')).toMatchObject({ ok: false });
    expect(intervalToSecs('  ', 'd')).toMatchObject({ ok: false });
  });

  it('rejeita overflow em vez de voltar um número impreciso', () => {
    expect(intervalToSecs('99999999999999999999', 'd')).toEqual({
      ok: false,
      error: 'O intervalo é grande demais. Use um valor menor.',
    });
    expect(intervalToSecs('9007199254740991', 'min')).toMatchObject({ ok: false });
  });

  it('unidade desconhecida cai para segundos', () => {
    expect(intervalToSecs('30', 'semanas')).toEqual({ ok: true, secs: 30 });
  });
});

describe('buildJobParams', () => {
  const base = { name: 'Resumo', prompt: 'Resuma o dia.', intervalText: '1', unitId: 'd' };

  it('monta name/interval_secs/prompt aparados e omite session_id', () => {
    expect(buildJobParams({ ...base, name: ' Resumo ', sessionId: '' })).toEqual({
      ok: true,
      params: { name: 'Resumo', interval_secs: 86400, prompt: 'Resuma o dia.' },
    });
  });

  it('inclui session_id só quando uma sessão foi escolhida', () => {
    const r = buildJobParams({ ...base, sessionId: 'sess_1' });
    expect(r).toEqual({
      ok: true,
      params: {
        name: 'Resumo',
        interval_secs: 86400,
        prompt: 'Resuma o dia.',
        session_id: 'sess_1',
      },
    });
  });

  it('exige nome e prompt', () => {
    expect(buildJobParams({ ...base, name: '  ', sessionId: '' })).toEqual({
      ok: false,
      error: 'Dê um nome ao job.',
    });
    expect(buildJobParams({ ...base, prompt: '', sessionId: '' })).toEqual({
      ok: false,
      error: 'Escreva o prompt que o job vai executar.',
    });
  });

  it('erro de intervalo volta no campo próprio', () => {
    expect(buildJobParams({ ...base, intervalText: '4', unitId: 's', sessionId: '' })).toEqual({
      ok: false,
      error: '',
      intervalError: 'O intervalo mínimo é de 5 segundos.',
    });
  });
});

describe('textos de estado do job', () => {
  const now = 1_700_000_000;

  it('formata o intervalo', () => {
    expect(jobIntervalLabel({ interval_secs: 86400 })).toBe('a cada 1 d 0 h');
    expect(jobIntervalLabel({ interval_secs: 90 })).toBe('a cada 1 min');
  });

  it('próxima execução: desativado, vencida e futura', () => {
    expect(jobNextLabel({ enabled: false, next_run_at: now + 60 }, now)).toBe('não executa mais');
    expect(jobNextLabel({ enabled: true, next_run_at: now - 1 }, now)).toBe(
      'Próxima tentativa: agendada para agora',
    );
    expect(jobNextLabel({ enabled: true, next_run_at: now + 3600 }, now)).toBe(
      'Próxima tentativa em 1 h 0 min',
    );
  });

  it('último início e última tentativa', () => {
    expect(jobLastLabel({ last_run: '' })).toBe('Nenhum início registrado');
    expect(jobLastLabel({})).toBe('Nenhum início registrado');
    expect(jobLastLabel({ last_run: '2026-12-09T08:00:00Z' })).toBe(
      'Último início informado: 09/12 08:00',
    );
    expect(
      jobAttemptLabel({ last_attempt_at: '2026-12-09T08:00:00Z', last_attempt_status: 'failed' }),
    ).toBe('Última tentativa: 09/12 08:00 · falha ao iniciar');
    expect(jobAttemptLabel({ last_attempt_status: 'started' })).toBe('Última tentativa: iniciada');
    // Status fora do trio conhecido não gera linha (corte da GUI antiga).
    expect(jobAttemptLabel({ last_attempt_status: 'ok' })).toBe('');
    expect(jobAttemptLabel({})).toBe('');
  });

  it('sessão vinculada por título, id ou ausência', () => {
    const sessions = [{ id: 's1', title: 'Rotina' }];
    expect(jobSessionLabel({ session_id: 's1' }, sessions)).toBe('sessão “Rotina”');
    expect(jobSessionLabel({ session_id: 's9' }, sessions)).toBe('sessão s9');
    expect(jobSessionLabel({ session_id: '' }, sessions)).toBe(
      'sem sessão vinculada (nova sessão automática)',
    );
  });
});
