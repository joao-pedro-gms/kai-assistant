import { describe, expect, it } from 'vitest';
import {
  buildTokenOptParams,
  headroomInstallNote,
  headroomLabel,
  parseRetrieved,
  parseTokenOpt,
  parseTokensStats,
  ponytailInstallNote,
  rtkGainLabel,
  rtkLabel,
  type TokenOptForm,
} from './tokensLogic';

function optForm(overrides: Partial<TokenOptForm> = {}): TokenOptForm {
  return {
    ponytail: 'full',
    rtk: 'auto',
    rtk_binary: '',
    headroom: 'native',
    headroom_python: '',
    headroom_model: '',
    headroom_min_tokens: '',
    ...overrides,
  };
}

const FULL_STATS = {
  ponytail: 'full',
  rtk: {
    mode: 'auto',
    found: true,
    binary: '/usr/bin/rtk',
    version: 'rtk 0.9',
    gain: { summary: { total_saved: 5000, total_commands: 12, avg_savings_pct: 61.25 } },
  },
  headroom: {
    mode: 'native',
    min_tokens: 800,
    external_available: false,
    venv_python: '/d/headroom/bin/python',
  },
  savings: {
    total_before: 12000,
    total_after: 4000,
    total_saved: 8000,
    events: 7,
    by_kind: {
      rtk: { saved: 2000, events: 3 },
      headroom: { saved: 6000, events: 4 },
    },
    recent: [
      {
        ts: '2026-12-09T10:04:05Z',
        kind: 'headroom',
        detail: 'fs.read',
        before: 3000,
        after: 900,
      },
    ],
    ccr_stored: 3,
  },
};

describe('tokens: seção token_opt', () => {
  it('os toggles serializam a seção correta, omitindo vazios', () => {
    expect(
      buildTokenOptParams(
        optForm({
          ponytail: 'lite',
          rtk: 'require',
          headroom: 'external',
          headroom_python: '/opt/py/bin/python',
          headroom_min_tokens: '2000',
        }),
      ),
    ).toEqual({
      ok: true,
      params: {
        section: 'token_opt',
        value: {
          ponytail: 'lite',
          rtk: 'require',
          headroom: 'external',
          headroom_python: '/opt/py/bin/python',
          headroom_min_tokens: 2000,
        },
      },
    });
  });

  it('recusa mínimo não inteiro sem montar os parâmetros', () => {
    for (const bad of ['muito', '3.5', '-1', '1e3']) {
      const result = buildTokenOptParams(optForm({ headroom_min_tokens: bad }));
      expect(result.ok).toBe(false);
      if (!result.ok) expect(result.message).toContain('número inteiro');
    }
  });

  it('carrega os padrões do daemon e o mínimo numérico', () => {
    expect(parseTokenOpt({})).toEqual({
      ponytail: 'full',
      rtk: 'auto',
      rtk_binary: '',
      headroom: 'native',
      headroom_python: '',
      headroom_model: '',
      headroom_min_tokens: '',
    });
    expect(
      parseTokenOpt({
        ponytail: 'lite',
        rtk: null,
        rtk_binary: null,
        headroom: 'external',
        headroom_min_tokens: 800,
      }),
    ).toMatchObject({
      ponytail: 'lite',
      rtk: 'auto',
      headroom: 'external',
      headroom_min_tokens: '800',
    });
  });
});

describe('tokens: parse de stats', () => {
  it('números ausentes viram zero e listas vazias', () => {
    const stats = parseTokensStats({});
    expect(stats.ponytail).toBe('—');
    expect(stats.savings).toMatchObject({
      total_before: 0,
      total_after: 0,
      total_saved: 0,
      events: 0,
      ccr_stored: 0,
    });
    expect(stats.savings.by_kind).toEqual([]);
    expect(stats.savings.recent).toEqual([]);
    expect(stats.headroom.min_tokens).toBe(0);
    expect(stats.rtk.gain).toBeNull();
  });

  it('números inválidos ou negativos viram zero', () => {
    const stats = parseTokensStats({
      ponytail: 42,
      rtk: { mode: 'auto', found: 'sim', gain: { summary: { total_saved: -5 } } },
      headroom: { mode: 'native', min_tokens: '800' },
      savings: { total_before: -1, total_after: null, total_saved: 'x', events: undefined },
    });
    expect(stats.ponytail).toBe('—');
    expect(stats.rtk.found).toBe(false);
    expect(stats.rtk.gain?.total_saved).toBe(0);
    expect(stats.headroom.min_tokens).toBe(0);
    expect(stats.savings.total_before).toBe(0);
    expect(stats.savings.total_saved).toBe(0);
  });

  it('lê totais, séries ordenadas e eventos recentes', () => {
    const stats = parseTokensStats(FULL_STATS);
    expect(stats.savings.total_saved).toBe(8000);
    expect(stats.savings.total_before).toBe(12000);
    expect(stats.savings.ccr_stored).toBe(3);
    expect(stats.savings.by_kind.map((k) => k.kind)).toEqual(['headroom', 'rtk']);
    expect(stats.savings.recent[0]).toMatchObject({
      when: '09/12 10:04',
      kind: 'headroom',
      change: '3,0 mil → 900',
    });
    expect(rtkLabel(stats)).toContain('rtk 0.9');
    expect(rtkGainLabel(stats)).toContain('12 comandos');
    expect(rtkGainLabel(stats)).toContain('%');
    expect(headroomLabel(stats)).toContain('native');
    expect(headroomLabel(stats)).toContain('800 tokens');
  });

  it('marca o headroom externo indisponível quando o modo é external', () => {
    const stats = parseTokensStats({
      ...FULL_STATS,
      headroom: { mode: 'external', min_tokens: 4000, external_available: false },
    });
    expect(headroomLabel(stats)).toContain('externo indisponível');
  });
});

describe('tokens: retrieve e instalações', () => {
  it('lê o original recuperado', () => {
    expect(
      parseRetrieved({
        id: 'hr_abc',
        tool: 'fs.read',
        ts: '2026-12-09T10:00:00Z',
        original: 'conteúdo original completo',
      }),
    ).toMatchObject({ id: 'hr_abc', tool: 'fs.read', original: 'conteúdo original completo' });
  });

  it('monta as notas de instalação', () => {
    expect(headroomInstallNote({ python: '/d/headroom/bin/python' })).toContain(
      '/d/headroom/bin/python',
    );
    expect(ponytailInstallNote({ path: '/d/skills/ponytail.md', skills: 4 })).toContain('4 skills');
    expect(ponytailInstallNote({ path: '/x/ponytail.md' })).toContain('0 skills');
  });
});
