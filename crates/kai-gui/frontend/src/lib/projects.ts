// Projetos: tipos do protocolo (`project.*`) e agrupamento de sessões
// pela pasta (`cwd`). As sessões guardam o cwd em que foram criadas; um
// projeto é um nome para um caminho absoluto. A tela de Projetos só
// sugere e chama o daemon — quem valida pasta/nome é o daemon.

import { sortSessionsByUpdatedDesc, type SessionInfo } from './sessions';

/** Linha de `project.list` (`projects[]`). */
export interface ProjectInfo {
  name: string;
  path: string;
  /** Presente quando o daemon já marca o projeto ativo na própria lista. */
  active?: boolean;
}

/** Resposta completa de `project.list`. */
export interface ProjectListResponse {
  projects: ProjectInfo[];
  active_project: string | null;
  workspace: string;
}

/** Um projeto com as sessões cujo `cwd` cai dentro do caminho dele. */
export interface ProjectGroup {
  project: ProjectInfo;
  /** `project.active` ou nome igual a `active_project`. */
  active: boolean;
  sessions: SessionInfo[];
  count: number;
}

export interface ProjectGroups {
  groups: ProjectGroup[];
  /** Sessões fora de qualquer projeto (a tela mostra como "Sem projeto"). */
  ungrouped: SessionInfo[];
}

/**
 * Normaliza um caminho para comparar pastas no Linux: troca `\` por `/`,
 * colapsa barras repetidas, apara espaços e remove a barra final (exceto
 * na raiz `/`). A comparação é case-sensitive, como o sistema de arquivos.
 */
export function normalizeProjectPath(path: string): string {
  const slashed = (path ?? '').trim().replace(/\\/g, '/').replace(/\/{2,}/g, '/');
  if (slashed === '') return '';
  let out = slashed;
  while (out.length > 1 && out.endsWith('/')) out = out.slice(0, -1);
  return out;
}

/** O `cwd` pertence ao projeto? Igual ou numa subpasta do caminho dele. */
function sessionBelongsTo(cwdNormalized: string, projectPathNormalized: string): boolean {
  if (projectPathNormalized === '') return false;
  if (cwdNormalized === projectPathNormalized) return true;
  if (projectPathNormalized === '/') return cwdNormalized.startsWith('/');
  return cwdNormalized.startsWith(`${projectPathNormalized}/`);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/**
 * Lê a resposta de `project.list` sem quebrar com formato inesperado:
 * aceita o objeto do contrato e, por tolerância, um array puro de projetos.
 */
export function parseProjectList(raw: unknown): ProjectListResponse {
  const readProjects = (value: unknown): ProjectInfo[] => {
    if (!Array.isArray(value)) return [];
    const out: ProjectInfo[] = [];
    for (const item of value) {
      if (!isRecord(item)) continue;
      const name = typeof item.name === 'string' ? item.name : '';
      const path = typeof item.path === 'string' ? item.path : '';
      if (!name || !path) continue;
      out.push({ name, path, active: item.active === true });
    }
    return out;
  };

  if (Array.isArray(raw)) {
    const projects = readProjects(raw);
    const flagged = projects.find((p) => p.active);
    return { projects, active_project: flagged ? flagged.name : null, workspace: '' };
  }
  if (!isRecord(raw)) return { projects: [], active_project: null, workspace: '' };
  const projects = readProjects(raw.projects);
  const activeProject =
    typeof raw.active_project === 'string' && raw.active_project ? raw.active_project : null;
  const workspace = typeof raw.workspace === 'string' ? raw.workspace : '';
  return {
    projects: projects.map((p) =>
      activeProject !== null && p.name === activeProject ? { ...p, active: true } : p,
    ),
    active_project: activeProject,
    workspace,
  };
}

/**
 * Agrupa as sessões por projeto: o `cwd` (normalizado) igual ao caminho
 * do projeto ou dentro dele fica no grupo — em projetos aninhados vale o
 * caminho mais longo. Cada grupo sai ordenado por `updated_at` desc., na
 * ordem em que os projetos vieram; o resto vai para `ungrouped` (também
 * ordenado).
 */
export function groupSessionsByProject(
  projects: readonly ProjectInfo[],
  sessions: readonly SessionInfo[],
  activeProject?: string | null,
): ProjectGroups {
  const entries = projects.map((project) => ({
    project,
    normalized: normalizeProjectPath(project.path),
    active:
      project.active === true ||
      (activeProject !== undefined && activeProject !== null && project.name === activeProject),
    sessions: [] as SessionInfo[],
  }));

  const ungrouped: SessionInfo[] = [];
  for (const session of sessions) {
    const cwd = normalizeProjectPath(session.cwd ?? '');
    let best: (typeof entries)[number] | null = null;
    for (const entry of entries) {
      if (!sessionBelongsTo(cwd, entry.normalized)) continue;
      if (!best || entry.normalized.length > best.normalized.length) best = entry;
    }
    if (best) best.sessions.push(session);
    else ungrouped.push(session);
  }

  return {
    groups: entries.map((entry) => {
      const sorted = sortSessionsByUpdatedDesc(entry.sessions);
      return { project: entry.project, active: entry.active, sessions: sorted, count: sorted.length };
    }),
    ungrouped: sortSessionsByUpdatedDesc(ungrouped),
  };
}

/** Contagem de sessões por nome de projeto (mesma regra do agrupamento). */
export function projectSessionCounts(
  projects: readonly ProjectInfo[],
  sessions: readonly SessionInfo[],
  activeProject?: string | null,
): Record<string, number> {
  const { groups } = groupSessionsByProject(projects, sessions, activeProject);
  const out: Record<string, number> = {};
  for (const group of groups) out[group.project.name] = group.count;
  return out;
}

/** Parâmetros de `project.add { name?, path }`: nome vazio é omitido. */
export function projectAddParams(
  name: string,
  path: string,
): { name?: string; path: string } {
  const trimmedName = name.trim();
  const trimmedPath = path.trim();
  return trimmedName ? { name: trimmedName, path: trimmedPath } : { path: trimmedPath };
}

/** Parâmetros de `project.use { name }` (marca o projeto como ativo). */
export function projectUseParams(name: string): { name: string } {
  return { name };
}

/** Parâmetros de `project.remove { name }`. */
export function projectRemoveParams(name: string): { name: string } {
  return { name };
}

/** Título da sessão criada dentro de um projeto. */
export function projectSessionTitle(projectName: string): string {
  return `sessão de ${projectName}`;
}

/** Parâmetros de `session.create` já com o `cwd` do projeto. */
export function createProjectSessionParams(project: ProjectInfo): {
  title: string;
  cwd: string;
} {
  return { title: projectSessionTitle(project.name), cwd: project.path };
}
