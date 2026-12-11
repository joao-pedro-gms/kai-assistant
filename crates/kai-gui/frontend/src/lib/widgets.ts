// Parser dos widgets declarativos que o modelo escreve na resposta
// (bloco cercado ```kai-widget com um único objeto JSON).
//
// Porte fiel da crate `kai-widgets` (crates/kai-widgets/src/lib.rs):
// vocabulário fechado (`line_chart`, `bar_chart`, `pie_chart`, `table`,
// `metric`, `choices`, `buttons`), campos desconhecidos recusados
// (`deny_unknown_fields`), limites de tamanho validados e, no máximo,
// 8 widgets por mensagem. Bloco inválido, não fechado ou excedente vira
// texto simples — nunca erro.
//
// Regra dura (ADR-0018): widget interativo só produz mensagem do usuário
// (`escolhi: <rótulo>`); widget nunca aprova uma Ação.

/** Valor de célula de tabela ou de métrica: número ou texto. */
export type WidgetCell = number | string;

export interface ChartSeries {
  name: string;
  values: number[];
}

export interface PieSlice {
  label: string;
  value: number;
}

export type Widget =
  | { type: 'line_chart'; title?: string; labels: string[]; series: ChartSeries[] }
  | { type: 'bar_chart'; title?: string; labels: string[]; series: ChartSeries[] }
  | { type: 'pie_chart'; title?: string; slices: PieSlice[] }
  | { type: 'table'; title?: string; columns: string[]; rows: WidgetCell[][] }
  | { type: 'metric'; title?: string; label: string; value: WidgetCell; delta?: string; trend?: 'up' | 'down' | 'flat' }
  | { type: 'choices'; title?: string; prompt?: string; options: string[] }
  | { type: 'buttons'; title?: string; buttons: { label: string }[] };

/** Nome legado do stub da fase 1; hoje é sinônimo de `Widget`. */
export type KaiWidget = Widget;

export interface TextSegment {
  kind: 'text';
  text: string;
}

export interface WidgetSegment {
  kind: 'widget';
  widget: Widget;
}

/** Pedaço de uma mensagem do assistente: texto livre ou widget validado. */
export type Segment = TextSegment | WidgetSegment;

export const MAX_WIDGETS = 8;

const MAX_TITLE = 120;
const MAX_LABEL = 80;
const MAX_TEXT = 200;
const MAX_SERIES = 8;
const MAX_POINTS = 200;
const MAX_SLICES = 12;
const MAX_COLUMNS = 12;
const MAX_ROWS = 200;
const MIN_OPTIONS = 2;
const MAX_OPTIONS = 8;
const MAX_BUTTONS = 6;

/** Linha que abre/fecha um bloco de widget (comparação após `trim`). */
const FENCE_OPEN = '```kai-widget';
const FENCE_CLOSE = '```';

/** Extrai o corpo do primeiro bloco ```kai-widget do texto, se houver. */
export function extractWidgetBlock(text: string): string | null {
  const match = /```kai-widget[^\n]*\n([\s\S]*?)(?:\n```|$)/.exec(text);
  return match ? match[1].trim() : null;
}

/**
 * Primeiro widget válido do texto (via `splitSegments`), ou `null`.
 * Mantém a assinatura do stub da fase 1, agora com interpretação real.
 */
export function parseWidget(text: string): Widget | null {
  for (const segment of splitSegments(text)) {
    if (segment.kind === 'widget') return segment.widget;
  }
  return null;
}

/**
 * Separa o texto do assistente em segmentos de texto e widgets, na ordem.
 * Blocos inválidos, não fechados ou além de `MAX_WIDGETS` permanecem como
 * texto cru; textos adjacentes são fundidos e texto em branco é omitido.
 */
export function splitSegments(text: string): Segment[] {
  const lines = text.split(/(?<=\n)/).filter((line) => line !== '');
  const segments: Segment[] = [];
  let pending = '';
  let widgets = 0;

  const flushText = (beforeWidget: boolean) => {
    let out = pending;
    pending = '';
    if (beforeWidget) {
      if (out.endsWith('\r\n')) out = out.slice(0, -2);
      else if (out.endsWith('\n')) out = out.slice(0, -1);
    }
    if (out.trim() !== '') segments.push({ kind: 'text', text: out });
  };

  let i = 0;
  while (i < lines.length) {
    if (lines[i].trim() === FENCE_OPEN) {
      let end = -1;
      for (let j = i + 1; j < lines.length; j += 1) {
        if (lines[j].trim() === FENCE_CLOSE) {
          end = j;
          break;
        }
      }
      if (end === -1) {
        // Bloco não fechado: o resto inteiro é texto.
        pending += lines.slice(i).join('');
        break;
      }
      const parsed = widgets < MAX_WIDGETS ? parseWidgetBody(lines.slice(i + 1, end).join('')) : null;
      if (parsed) {
        flushText(true);
        segments.push({ kind: 'widget', widget: parsed });
        widgets += 1;
      } else {
        pending += lines.slice(i, end + 1).join('');
      }
      i = end + 1;
      continue;
    }
    pending += lines[i];
    i += 1;
  }
  flushText(false);
  return segments;
}

function parseWidgetBody(body: string): Widget | null {
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return null;
  }
  return validateWidget(value);
}

// ------------------------------------------------------------- validação --

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** Texto permitido: até `max` caracteres e sem caractere de controle. */
function okText(s: string, max: number): boolean {
  if ([...s].length > max) return false;
  for (const ch of s) {
    const code = ch.codePointAt(0) ?? 0;
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) return false;
  }
  return true;
}

/** Rótulo clicável: texto válido e não vazio. */
function okClickable(s: string): boolean {
  return okText(s, MAX_LABEL) && s.trim() !== '';
}

function okTitle(t: unknown): boolean {
  return t === undefined || t === null || (typeof t === 'string' && okText(t, MAX_TITLE));
}

function isCell(value: unknown): value is WidgetCell {
  if (typeof value === 'number') return Number.isFinite(value);
  if (typeof value === 'string') return okText(value, MAX_TEXT);
  return false;
}

function isStringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((item) => typeof item === 'string');
}

/**
 * Chaves exatas (`deny_unknown_fields`): nenhuma chave fora de `allowed`
 * e todas as de `required` presentes.
 */
function exactKeys(obj: Record<string, unknown>, allowed: string[], required: string[]): boolean {
  const keys = Object.keys(obj);
  if (!keys.every((key) => allowed.includes(key))) return false;
  return required.every((key) => key in obj);
}

/** Valida um valor JSON já parseado contra o vocabulário fechado. */
export function validateWidget(value: unknown): Widget | null {
  if (!isRecord(value) || typeof value.type !== 'string') return null;

  switch (value.type) {
    case 'line_chart':
    case 'bar_chart': {
      if (!exactKeys(value, ['type', 'title', 'labels', 'series'], ['type', 'labels', 'series'])) return null;
      if (!okTitle(value.title)) return null;
      const { labels, series } = value;
      if (!isStringArray(labels) || labels.length < 1 || labels.length > MAX_POINTS) return null;
      if (!labels.every((label) => okText(label, MAX_LABEL))) return null;
      if (!Array.isArray(series) || series.length < 1 || series.length > MAX_SERIES) return null;
      const parsed: ChartSeries[] = [];
      for (const item of series) {
        if (!isRecord(item) || !exactKeys(item, ['name', 'values'], ['name', 'values'])) return null;
        if (typeof item.name !== 'string' || !okText(item.name, MAX_LABEL)) return null;
        if (!Array.isArray(item.values) || item.values.length !== labels.length) return null;
        if (!item.values.every((v) => typeof v === 'number' && Number.isFinite(v))) return null;
        parsed.push({ name: item.name, values: item.values as number[] });
      }
      const title = typeof value.title === 'string' ? value.title : undefined;
      return value.type === 'line_chart'
        ? { type: 'line_chart', title, labels, series: parsed }
        : { type: 'bar_chart', title, labels, series: parsed };
    }
    case 'pie_chart': {
      if (!exactKeys(value, ['type', 'title', 'slices'], ['type', 'slices'])) return null;
      if (!okTitle(value.title)) return null;
      const { slices } = value;
      if (!Array.isArray(slices) || slices.length < 1 || slices.length > MAX_SLICES) return null;
      const parsed: PieSlice[] = [];
      let sum = 0;
      for (const item of slices) {
        if (!isRecord(item) || !exactKeys(item, ['label', 'value'], ['label', 'value'])) return null;
        if (typeof item.label !== 'string' || !okText(item.label, MAX_LABEL)) return null;
        if (typeof item.value !== 'number' || !Number.isFinite(item.value) || item.value < 0) return null;
        sum += item.value;
        parsed.push({ label: item.label, value: item.value });
      }
      if (!Number.isFinite(sum) || sum <= 0) return null;
      const title = typeof value.title === 'string' ? value.title : undefined;
      return { type: 'pie_chart', title, slices: parsed };
    }
    case 'table': {
      if (!exactKeys(value, ['type', 'title', 'columns', 'rows'], ['type', 'columns', 'rows'])) return null;
      if (!okTitle(value.title)) return null;
      const { columns, rows } = value;
      if (!isStringArray(columns) || columns.length < 1 || columns.length > MAX_COLUMNS) return null;
      if (!columns.every((c) => okText(c, MAX_LABEL))) return null;
      if (!Array.isArray(rows) || rows.length > MAX_ROWS) return null;
      for (const row of rows) {
        if (!Array.isArray(row) || row.length !== columns.length) return null;
        if (!row.every(isCell)) return null;
      }
      const title = typeof value.title === 'string' ? value.title : undefined;
      return { type: 'table', title, columns, rows: rows as WidgetCell[][] };
    }
    case 'metric': {
      if (!exactKeys(value, ['type', 'title', 'label', 'value', 'delta', 'trend'], ['type', 'label', 'value'])) {
        return null;
      }
      if (!okTitle(value.title)) return null;
      if (typeof value.label !== 'string' || !okText(value.label, MAX_LABEL)) return null;
      if (!isCell(value.value)) return null;
      if (value.delta !== undefined && value.delta !== null) {
        if (typeof value.delta !== 'string' || !okText(value.delta, MAX_TEXT)) return null;
      }
      if (value.trend !== undefined && value.trend !== null) {
        if (value.trend !== 'up' && value.trend !== 'down' && value.trend !== 'flat') return null;
      }
      const title = typeof value.title === 'string' ? value.title : undefined;
      const delta = typeof value.delta === 'string' ? value.delta : undefined;
      const trend = value.trend === 'up' || value.trend === 'down' || value.trend === 'flat' ? value.trend : undefined;
      return { type: 'metric', title, label: value.label, value: value.value, delta, trend };
    }
    case 'choices': {
      if (!exactKeys(value, ['type', 'title', 'prompt', 'options'], ['type', 'options'])) return null;
      if (!okTitle(value.title)) return null;
      if (value.prompt !== undefined && value.prompt !== null) {
        if (typeof value.prompt !== 'string' || !okText(value.prompt, MAX_TEXT)) return null;
      }
      const { options } = value;
      if (!isStringArray(options) || options.length < MIN_OPTIONS || options.length > MAX_OPTIONS) return null;
      if (!options.every(okClickable)) return null;
      const title = typeof value.title === 'string' ? value.title : undefined;
      const prompt = typeof value.prompt === 'string' ? value.prompt : undefined;
      return { type: 'choices', title, prompt, options };
    }
    case 'buttons': {
      if (!exactKeys(value, ['type', 'title', 'buttons'], ['type', 'buttons'])) return null;
      if (!okTitle(value.title)) return null;
      const { buttons } = value;
      if (!Array.isArray(buttons) || buttons.length < 1 || buttons.length > MAX_BUTTONS) return null;
      const parsed: { label: string }[] = [];
      for (const item of buttons) {
        if (!isRecord(item) || !exactKeys(item, ['label'], ['label'])) return null;
        if (typeof item.label !== 'string' || !okClickable(item.label)) return null;
        parsed.push({ label: item.label });
      }
      const title = typeof value.title === 'string' ? value.title : undefined;
      return { type: 'buttons', title, buttons: parsed };
    }
    default:
      return null;
  }
}

// -------------------------------------------------------------- helpers --

/** Rótulos clicáveis de um widget interativo, na ordem (vazio nos demais). */
export function widgetOptions(widget: Widget): string[] {
  if (widget.type === 'choices') return [...widget.options];
  if (widget.type === 'buttons') return widget.buttons.map((b) => b.label);
  return [];
}

/** Mensagem do usuário correspondente ao clique na opção `index`. */
export function widgetReply(widget: Widget, index: number): string | null {
  const label = widgetOptions(widget)[index];
  return label === undefined ? null : `escolhi: ${label}`;
}

/** Número legível em pt-BR (inteiros sem casas, decimais com vírgula). */
export function formatWidgetNumber(v: number): string {
  if (!Number.isFinite(v)) return '—';
  if (v === 0) return '0';
  if (Math.abs(v) >= 1e15 || Math.abs(v) < 1e-4) {
    return v.toExponential().replace('.', ',');
  }
  if (Number.isInteger(v)) return String(v);
  const s = v.toFixed(4).replace(/0+$/, '').replace(/\.$/, '');
  return s.replace('.', ',');
}

/** Texto de exibição de uma célula (`Cell` no Rust). */
export function cellText(cell: WidgetCell): string {
  return typeof cell === 'number' ? formatWidgetNumber(cell) : cell;
}

/** Resumo em texto do widget, para acessibilidade e leitores sem SVG. */
export function fallbackText(widget: Widget): string {
  const title = widget.title ? `${widget.title}: ` : '';
  switch (widget.type) {
    case 'line_chart':
    case 'bar_chart': {
      const kind = widget.type === 'line_chart' ? 'Gráfico de linhas' : 'Gráfico de barras';
      const series = widget.series
        .map((s) => `${s.name} (${s.values.map(formatWidgetNumber).join(', ')})`)
        .join('; ');
      return `${title}${kind} — ${series}`;
    }
    case 'pie_chart': {
      const total = widget.slices.reduce((acc, s) => acc + s.value, 0);
      const parts = widget.slices
        .map((s) => `${s.label} ${formatWidgetNumber((s.value / total) * 100)}%`)
        .join(', ');
      return `${title}Gráfico de pizza — ${parts}`;
    }
    case 'table':
      return `${title}Tabela com ${widget.columns.length} colunas e ${widget.rows.length} linhas.`;
    case 'metric':
      return `${title}${widget.label}: ${cellText(widget.value)}${widget.delta ? ` (${widget.delta})` : ''}`;
    case 'choices':
      return `${title}${widget.prompt ?? 'Escolha uma opção'}: ${widget.options.join(', ')}`;
    case 'buttons':
      return `${title}${widget.buttons.map((b) => b.label).join(', ')}`;
  }
}
