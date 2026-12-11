// Completar `/` e `@` no compositor: detecção pura do token em edição e
// aplicação da escolha. A GUI só sugere e insere o texto (`/skill nome`,
// `@caminho`); quem expande a gramática é o daemon (ADR-0017, compose.rs).

/** Linha de `skills.list` (`{name,task_type,description}`). */
export interface SkillItem {
  name: string;
  task_type?: string;
  description?: string;
}

/** Linha de `files.search` (`{path,name,dir}`); `dir` pode ser a pasta ou o sinal de diretório. */
export interface FileItem {
  path: string;
  name?: string;
  dir?: string | boolean;
}

export type CompletionKind = 'skill' | 'file';

/** Token em edição sob o caret: `query` é o que filtra; [start,end) é o que a escolha substitui. */
export interface CompletionDetection {
  kind: CompletionKind;
  query: string;
  start: number;
  end: number;
}

const WHITESPACE = /\s/;
const SKILL_MARKER = '/skill ';

function clampCaret(text: string, caret: number): number {
  if (!Number.isFinite(caret)) return text.length;
  return Math.min(text.length, Math.max(0, Math.trunc(caret)));
}

/** Há um `/skill ` imediatamente antes de `wordStart` (no início ou após espaço)? */
function hasSkillPrefix(text: string, wordStart: number): boolean {
  const from = wordStart - SKILL_MARKER.length;
  if (from < 0) return false;
  if (text.slice(from, wordStart) !== SKILL_MARKER) return false;
  return from === 0 || WHITESPACE.test(text[from - 1]);
}

/**
 * Detecta o completar no caret. `/` (início ou após espaço) abre skills —
 * com `/skill ` já digitado, a query é o nome em edição; `@` abre arquivos
 * (query vazia abre a lista). Não dispara dentro de palavra (`foo@bar`,
 * `oi/sk`) nem após o escape `\@`.
 */
export function detectCompletion(text: string, caret: number): CompletionDetection | null {
  const at = clampCaret(text, caret);
  if (at === 0) return null;

  // Fim do token: avança até o próximo espaço (o resto da palavra sob o caret).
  let end = at;
  while (end < text.length && !WHITESPACE.test(text[end])) end += 1;

  // Início da palavra sob o caret: recua até o espaço anterior.
  let wordStart = at;
  while (wordStart > 0 && !WHITESPACE.test(text[wordStart - 1])) wordStart -= 1;
  const word = text.slice(wordStart, at);
  const before = wordStart > 0 ? text[wordStart - 1] : '';

  // `/skill <nome…` em curso: a palavra atual é o nome da skill.
  if (hasSkillPrefix(text, wordStart)) {
    return { kind: 'skill', query: word, start: wordStart, end };
  }
  if (word === '') return null;

  if (word.startsWith('/')) {
    if (before !== '' && !WHITESPACE.test(before)) return null;
    return { kind: 'skill', query: word.slice(1), start: wordStart, end };
  }
  if (word.startsWith('@')) {
    if (before === '\\') return null; // \@ escapado
    if (before !== '' && !WHITESPACE.test(before)) return null;
    return { kind: 'file', query: word.slice(1), start: wordStart, end };
  }
  return null;
}

/**
 * Aplica a escolha: skill insere `/skill <nome> ` no lugar do token (se o
 * token já era `/skill …`, só o nome é substituído); arquivo insere
 * `@<path> `. Devolve o texto novo e o caret logo após o espaço inserido —
 * um espaço simples que já seguisse o token é consumido, sem duplicar.
 * Sem detecção (ou item sem o campo esperado), devolve o texto como está.
 */
export function applyCompletion(
  text: string,
  caret: number,
  item: SkillItem | FileItem,
): { text: string; caret: number } {
  const at = clampCaret(text, caret);
  const det = detectCompletion(text, at);
  if (!det) return { text, caret: at };

  let replacement: string;
  if (det.kind === 'skill') {
    const name = (item as SkillItem).name;
    if (typeof name !== 'string' || name === '') return { text, caret: at };
    replacement = hasSkillPrefix(text, det.start) ? `${name} ` : `/skill ${name} `;
  } else {
    const path = (item as FileItem).path;
    if (typeof path !== 'string' || path === '') return { text, caret: at };
    replacement = `@${path} `;
  }

  const tailFrom = text[det.end] === ' ' ? det.end + 1 : det.end;
  const next = text.slice(0, det.start) + replacement + text.slice(tailFrom);
  return { text: next, caret: det.start + replacement.length };
}

function lower(text: string | undefined): string {
  return (text ?? '').toLowerCase();
}

/** Filtro de skills: prefixo do nome primeiro, depois nome, descrição e tipo. */
export function filterSkills(items: readonly SkillItem[], query: string): SkillItem[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...items];
  const tier = (item: SkillItem): number => {
    const name = lower(item.name);
    if (name.startsWith(q)) return 0;
    if (name.includes(q)) return 1;
    if (lower(item.description).includes(q)) return 2;
    if (lower(item.task_type).includes(q)) return 3;
    return -1;
  };
  return items
    .map((item, index) => ({ item, index, tier: tier(item) }))
    .filter((entry) => entry.tier >= 0)
    .sort((a, b) => a.tier - b.tier || a.index - b.index)
    .map((entry) => entry.item);
}

/** Filtro de arquivos: prefixo do caminho primeiro, depois caminho e nome. */
export function filterFiles(items: readonly FileItem[], query: string): FileItem[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...items];
  const tier = (item: FileItem): number => {
    const path = lower(item.path);
    if (path.startsWith(q)) return 0;
    if (path.includes(q)) return 1;
    if (lower(item.name).includes(q)) return 2;
    return -1;
  };
  return items
    .map((item, index) => ({ item, index, tier: tier(item) }))
    .filter((entry) => entry.tier >= 0)
    .sort((a, b) => a.tier - b.tier || a.index - b.index)
    .map((entry) => entry.item);
}

/** É um diretório? (`dir: true` do daemon ou caminho terminado em `/`). */
export function isDirectoryFile(item: FileItem): boolean {
  return item.dir === true || item.path.endsWith('/');
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/** Lê `skills.list` (array) tolerando linhas inesperadas. */
export function parseSkillsList(raw: unknown): SkillItem[] {
  if (!Array.isArray(raw)) return [];
  const out: SkillItem[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const name = typeof item.name === 'string' ? item.name : '';
    if (!name) continue;
    out.push({
      name,
      task_type: typeof item.task_type === 'string' ? item.task_type : undefined,
      description: typeof item.description === 'string' ? item.description : undefined,
    });
  }
  return out;
}

/** Lê `files.search` (`{files:[{path,name,dir}],truncated,root}`) tolerando formato inesperado. */
export function parseFilesSearch(raw: unknown): FileItem[] {
  const list = isRecord(raw) ? raw.files : raw;
  if (!Array.isArray(list)) return [];
  const out: FileItem[] = [];
  for (const item of list) {
    if (!isRecord(item)) continue;
    const path = typeof item.path === 'string' ? item.path : '';
    if (!path) continue;
    out.push({
      path,
      name: typeof item.name === 'string' ? item.name : undefined,
      dir:
        typeof item.dir === 'boolean' || typeof item.dir === 'string' ? item.dir : undefined,
    });
  }
  return out;
}
