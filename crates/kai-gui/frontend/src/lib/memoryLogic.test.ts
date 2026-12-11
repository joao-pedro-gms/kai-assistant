import { describe, expect, it } from 'vitest';
import { clampLimit, hitSummary, parseMemoryHits, viaLabel } from './memoryLogic';

describe('memória: limite da busca (clamp 1..50, padrão 10)', () => {
  it('mantém valores dentro da faixa e trunca decimais', () => {
    expect(clampLimit(10)).toBe(10);
    expect(clampLimit(1)).toBe(1);
    expect(clampLimit(50)).toBe(50);
    expect(clampLimit(3.9)).toBe(3);
    expect(clampLimit('25')).toBe(25);
  });

  it('prende nos extremos e volta ao padrão para lixo', () => {
    expect(clampLimit(0)).toBe(1);
    expect(clampLimit(-5)).toBe(1);
    expect(clampLimit(51)).toBe(50);
    expect(clampLimit(10_000)).toBe(50);
    expect(clampLimit('abc')).toBe(10);
    expect(clampLimit('')).toBe(10);
    expect(clampLimit(undefined)).toBe(10);
    expect(clampLimit(null)).toBe(10);
    expect(clampLimit(Number.NaN)).toBe(10);
  });
});

describe('memória: rótulo via/score', () => {
  it('usa os mesmos textos da GUI antiga', () => {
    expect(viaLabel({ via: 'fts5' })).toBe('texto');
    expect(viaLabel({})).toBe('texto');
    expect(viaLabel({ via: 'embedding+fts', score: 0.8123 })).toBe('semântica · 0,81');
    expect(viaLabel({ via: 'rerank' })).toBe('reordenada');
    expect(viaLabel({ via: 'bm25-experimental' })).toBe('bm25-experimental');
  });
});

describe('memória: parse de resultados', () => {
  it('monta origem caminho › seção, trecho e via do hit', () => {
    const hits = parseMemoryHits([
      {
        path: '/m/notas.md',
        heading: 'Backup',
        snippet: '  rodar o [backup] às 3h  ',
        via: 'fts5',
      },
      { path: '/m/projeto.md', heading: '', snippet: 'plano de [backup]', score: 0.8123, via: 'embedding+fts' },
    ]);
    expect(hits).toHaveLength(2);
    expect(hits[0]).toMatchObject({
      path: '/m/notas.md',
      origin: '/m/notas.md › Backup',
      snippet: 'rodar o [backup] às 3h',
      viaLabel: 'texto',
      score: null,
    });
    expect(hits[1].origin).toBe('/m/projeto.md');
    expect(hits[1].viaLabel).toBe('semântica · 0,81');
    expect(hits[1].score).toBeCloseTo(0.8123);
  });

  it('deduplica caminho+seção+trecho e descarta hits sem caminho', () => {
    const hit = { path: '/m/a.md', heading: 'H', snippet: 'trecho', via: 'fts5' };
    const hits = parseMemoryHits([
      hit,
      { ...hit },
      { path: '/m/a.md', heading: 'H', snippet: 'outro trecho', via: 'fts5' },
      { path: '', snippet: 'sem caminho' },
      'lixo',
      null,
    ]);
    expect(hits.map((h) => h.snippet)).toEqual(['trecho', 'outro trecho']);
    expect(parseMemoryHits(null)).toEqual([]);
    expect(parseMemoryHits({})).toEqual([]);
  });
});

describe('memória: resumo', () => {
  it('declina o substantivo', () => {
    expect(hitSummary(0)).toBe('Nenhum resultado.');
    expect(hitSummary(1)).toBe('1 resultado.');
    expect(hitSummary(2)).toBe('2 resultados.');
  });
});
