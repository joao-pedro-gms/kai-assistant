import { describe, expect, it } from 'vitest';
import {
  count,
  dayTime,
  duration,
  formatBytes,
  formatCost,
  formatTokens,
  hhmm,
  short,
} from './fmt';

describe('fmt', () => {
  it('extrai hora e dia de carimbos ISO', () => {
    expect(hhmm('2026-12-09T10:04:05Z')).toBe('10:04');
    expect(dayTime('2026-12-09T10:04:05Z')).toBe('09/12 10:04');
    expect(hhmm('sem-data')).toBe('sem-data');
    expect(dayTime('sem-data')).toBe('sem-data');
  });

  it('trunca por caracteres, não por bytes', () => {
    expect(short('ação longa', 5)).toBe('ação…');
    expect(short('curto', 10)).toBe('curto');
  });

  it('conta em mil e milhões com vírgula', () => {
    expect(count(999)).toBe('999');
    expect(count(1234)).toBe('1,2 mil');
    expect(count(1_500_000)).toBe('1,5 mi');
  });

  it('formata durações em português', () => {
    expect(duration(45)).toBe('45 s');
    expect(duration(3725)).toBe('1 h 2 min');
    expect(duration(90_000)).toBe('1 d 1 h');
  });

  it('formata tokens, custo e bytes em pt-BR', () => {
    expect(formatTokens(12480)).toBe('12.480 tok');
    expect(formatCost(0.42)).toContain('0,42');
    expect(formatBytes(512)).toBe('512 B');
    expect(formatBytes(1536)).toBe('1,5 KB');
  });
});
