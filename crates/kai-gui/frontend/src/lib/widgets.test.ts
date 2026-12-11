import { describe, expect, it } from 'vitest';
import {
  extractWidgetBlock,
  parseWidget,
  splitSegments,
  validateWidget,
  widgetOptions,
  widgetReply,
  type Segment,
} from './widgets';

const fence = (body: unknown) => `\`\`\`kai-widget\n${JSON.stringify(body)}\n\`\`\``;

function kinds(segments: Segment[]): string[] {
  return segments.map((s) => (s.kind === 'text' ? 'text' : s.widget.type));
}

describe('widgets', () => {
  it('extrai o corpo cru do bloco kai-widget', () => {
    const text = 'antes\n```kai-widget\n{"kind":"chart"}\n```\ndepois';
    expect(extractWidgetBlock(text)).toBe('{"kind":"chart"}');
  });

  it('sem bloco devolve null e um único segmento de texto', () => {
    expect(extractWidgetBlock('texto comum')).toBeNull();
    expect(parseWidget('texto comum')).toBeNull();
    expect(splitSegments('texto comum')).toEqual([{ kind: 'text', text: 'texto comum' }]);
  });

  it('aceita um bloco válido de cada tipo do vocabulário', () => {
    const cases: [unknown, string][] = [
      [{ type: 'line_chart', labels: ['jan', 'fev'], series: [{ name: 's', values: [1, 2] }] }, 'line_chart'],
      [{ type: 'bar_chart', labels: ['a'], series: [{ name: 's', values: [3] }] }, 'bar_chart'],
      [{ type: 'pie_chart', slices: [{ label: 'a', value: 1 }, { label: 'b', value: 2 }] }, 'pie_chart'],
      [{ type: 'table', columns: ['x', 'y'], rows: [['a', 1], ['b', 2]] }, 'table'],
      [{ type: 'metric', label: 'Receita', value: 1234.5, delta: '+3%', trend: 'up' }, 'metric'],
      [{ type: 'choices', options: ['Sim', 'Não'] }, 'choices'],
      [{ type: 'buttons', buttons: [{ label: 'Ok' }] }, 'buttons'],
    ];
    for (const [body, type] of cases) {
      const segments = splitSegments(`antes\n${fence(body)}\ndepois`);
      expect(kinds(segments)).toEqual(['text', type, 'text']);
      expect(parseWidget(fence(body))?.type).toBe(type);
    }
  });

  it('bloco inválido vira texto, nunca erro', () => {
    const invalid = [
      fence({ type: 'metric', label: 'x', value: 1, campo_extra: 1 }), // deny_unknown_fields
      fence({ type: 'choices', options: ['só uma'] }), // mínimo de 2 opções
      fence({ type: 'pie_chart', slices: [{ label: 'a', value: 0 }] }), // soma zero
      fence({ type: 'line_chart', labels: ['a'], series: [{ name: 's', values: [1, 2] }] }), // tamanhos
      fence({ type: 'desconhecido' }),
      '```kai-widget\n{json quebrado\n```',
      '```kai-widget\n{"type":"metric","label":"x","value":1}', // não fechado
    ];
    for (const text of invalid) {
      const segments = splitSegments(text);
      expect(segments.every((s) => s.kind === 'text'), text).toBe(true);
      expect(parseWidget(text)).toBeNull();
    }
  });

  it('respeita o limite de 8 widgets; o excedente vira texto', () => {
    const one = fence({ type: 'metric', label: 'x', value: 1 });
    const segments = splitSegments(Array.from({ length: 10 }, () => one).join('\n'));
    expect(segments.filter((s) => s.kind === 'widget')).toHaveLength(8);
  });

  it('respeita os limites de pontos, fatias, colunas e opções', () => {
    const labels = Array.from({ length: 201 }, (_, i) => String(i));
    expect(
      validateWidget({ type: 'line_chart', labels, series: [{ name: 's', values: labels.map(() => 1) }] }),
    ).toBeNull();
    expect(
      validateWidget({
        type: 'pie_chart',
        slices: Array.from({ length: 13 }, () => ({ label: 'a', value: 1 })),
      }),
    ).toBeNull();
    expect(
      validateWidget({
        type: 'table',
        columns: Array.from({ length: 13 }, () => 'c'),
        rows: [],
      }),
    ).toBeNull();
    expect(
      validateWidget({ type: 'choices', options: Array.from({ length: 9 }, (_, i) => `o${i}`) }),
    ).toBeNull();
    expect(
      validateWidget({ type: 'buttons', buttons: Array.from({ length: 7 }, () => ({ label: 'b' })) }),
    ).toBeNull();
    // Controle em texto também invalida (paridade com `ok_text`).
    expect(validateWidget({ type: 'metric', label: 'a\x01b', value: 1 })).toBeNull();
    // Número não finito (1e999 vira Infinity no JSON.parse) invalida.
    expect(validateWidget(JSON.parse('{"type":"metric","label":"x","value":1e999}'))).toBeNull();
  });

  it('choices e buttons geram a resposta "escolhi: <rótulo>"', () => {
    const choices = parseWidget(fence({ type: 'choices', prompt: 'Qual?', options: ['Alpha', 'Beta'] }));
    expect(choices).not.toBeNull();
    if (!choices) return;
    expect(widgetOptions(choices)).toEqual(['Alpha', 'Beta']);
    expect(widgetReply(choices, 1)).toBe('escolhi: Beta');
    expect(widgetReply(choices, 9)).toBeNull();

    const buttons = parseWidget(fence({ type: 'buttons', buttons: [{ label: 'Continuar' }] }));
    expect(buttons).not.toBeNull();
    if (!buttons) return;
    expect(widgetReply(buttons, 0)).toBe('escolhi: Continuar');
  });
});
