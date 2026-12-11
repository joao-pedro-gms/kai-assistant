import { describe, expect, it } from 'vitest';
import {
  createProjectSessionParams,
  groupSessionsByProject,
  normalizeProjectPath,
  parseProjectList,
  projectAddParams,
  projectRemoveParams,
  projectSessionCounts,
  projectSessionTitle,
  projectUseParams,
  type ProjectInfo,
} from './projects';
import type { SessionInfo } from './sessions';

function session(patch: Partial<SessionInfo>): SessionInfo {
  return {
    id: 'sess_1',
    title: 'Sessão um',
    cwd: '/home/joao/kAI_Assistant',
    profile: 'interactive',
    controller: '',
    summary: '',
    created_at: '2026-12-09T15:03:00Z',
    updated_at: '2026-12-10T09:41:00Z',
    turn_count: 2,
    ...patch,
  };
}

const PROJECTS: ProjectInfo[] = [
  { name: 'kAI Assistant', path: '/home/joao/kAI_Assistant' },
  { name: 'notas', path: '/home/joaopedrogms/notas/' },
];

const SESSIONS: SessionInfo[] = [
  session({ id: 'sess_widgets', cwd: '/home/joao/kAI_Assistant', updated_at: '2026-12-10T09:41:00Z' }),
  session({ id: 'sess_subpasta', cwd: '/home/joao/kAI_Assistant/crates/kai-gui', updated_at: '2026-12-10T10:00:00Z' }),
  session({ id: 'sess_notas', cwd: '/home/joaopedrogms/notas', updated_at: '2026-12-09T08:00:00Z' }),
  session({ id: 'sess_sem', cwd: '/tmp/rascunhos', updated_at: '2026-12-08T08:00:00Z' }),
  session({ id: 'sess_case', cwd: '/Home/joao/kAI_Assistant', updated_at: '2026-12-07T08:00:00Z' }),
];

describe('projects · normalizeProjectPath', () => {
  it('troca barras invertidas, colapsa repetidas e remove a final', () => {
    expect(normalizeProjectPath('/home\\joao\\projeto\\')).toBe('/home/joao/projeto');
    expect(normalizeProjectPath('/home//joao///projeto/')).toBe('/home/joao/projeto');
    expect(normalizeProjectPath('  /home/joao/projeto  ')).toBe('/home/joao/projeto');
  });

  it('preserva a raiz e trata vazio', () => {
    expect(normalizeProjectPath('/')).toBe('/');
    expect(normalizeProjectPath('\\')).toBe('/');
    expect(normalizeProjectPath('')).toBe('');
    expect(normalizeProjectPath('   ')).toBe('');
  });
});

describe('projects · groupSessionsByProject', () => {
  it('agrupa por cwd igual ou subpasta, ordena por updated_at desc e deixa o resto sem projeto', () => {
    const { groups, ungrouped } = groupSessionsByProject(PROJECTS, SESSIONS);
    expect(groups).toHaveLength(2);
    expect(groups[0].project.name).toBe('kAI Assistant');
    expect(groups[0].sessions.map((s) => s.id)).toEqual(['sess_subpasta', 'sess_widgets']);
    expect(groups[0].count).toBe(2);
    expect(groups[1].sessions.map((s) => s.id)).toEqual(['sess_notas']);
    expect(groups[1].count).toBe(1);
    expect(ungrouped.map((s) => s.id)).toEqual(['sess_sem', 'sess_case']);
  });

  it('compara case-sensitive no Linux: /Home não entra no projeto /home', () => {
    const { groups, ungrouped } = groupSessionsByProject(PROJECTS, SESSIONS);
    expect(groups[0].sessions.map((s) => s.id)).not.toContain('sess_case');
    expect(ungrouped.map((s) => s.id)).toContain('sess_case');
  });

  it('marca ativo pela flag do projeto ou pelo active_project informado', () => {
    const byName = groupSessionsByProject(PROJECTS, SESSIONS, 'notas');
    expect(byName.groups.map((g) => g.active)).toEqual([false, true]);

    const withFlag = groupSessionsByProject(
      [{ name: 'kAI Assistant', path: '/home/joao/kAI_Assistant', active: true }],
      SESSIONS,
    );
    expect(withFlag.groups[0].active).toBe(true);
  });

  it('em projetos aninhados vale o caminho mais longo', () => {
    const nested: ProjectInfo[] = [
      { name: 'pai', path: '/home/joao' },
      { name: 'filho', path: '/home/joao/kAI_Assistant' },
    ];
    const { groups, ungrouped } = groupSessionsByProject(nested, [
      session({ id: 'sess_filho', cwd: '/home/joao/kAI_Assistant/crates' }),
      session({ id: 'sess_pai', cwd: '/home/joao/outro' }),
      session({ id: 'sess_fora', cwd: '/var/tmp' }),
    ]);
    expect(groups[0].sessions.map((s) => s.id)).toEqual(['sess_pai']);
    expect(groups[1].sessions.map((s) => s.id)).toEqual(['sess_filho']);
    expect(ungrouped.map((s) => s.id)).toEqual(['sess_fora']);
  });

  it('sessão sem cwd e lista vazia caem em "Sem projeto"', () => {
    expect(groupSessionsByProject([], SESSIONS).ungrouped).toHaveLength(5);
    expect(groupSessionsByProject(PROJECTS, []).groups.map((g) => g.count)).toEqual([0, 0]);
    const semCwd = groupSessionsByProject(PROJECTS, [session({ id: 'sess_x', cwd: '' })]);
    expect(semCwd.ungrouped.map((s) => s.id)).toEqual(['sess_x']);
  });
});

describe('projects · contagens e leitura da resposta', () => {
  it('conta sessões por projeto reutilizando o agrupamento', () => {
    expect(projectSessionCounts(PROJECTS, SESSIONS)).toEqual({
      'kAI Assistant': 2,
      notas: 1,
    });
  });

  it('parseProjectList lê o contrato e marca o ativo por active_project', () => {
    const parsed = parseProjectList({
      projects: [
        { name: 'kAI Assistant', path: '/home/joao/kAI_Assistant' },
        { name: 'notas', path: '/home/joaopedrogms/notas' },
        { path: '/sem/nome' },
      ],
      active_project: 'notas',
      workspace: '/home/joao/kAI_Assistant',
    });
    expect(parsed.active_project).toBe('notas');
    expect(parsed.workspace).toBe('/home/joao/kAI_Assistant');
    expect(parsed.projects).toHaveLength(2);
    expect(parsed.projects[1].active).toBe(true);
    expect(parsed.projects[0].active).toBe(false);
  });

  it('parseProjectList tolera array puro e lixo', () => {
    expect(parseProjectList([{ name: 'a', path: '/a', active: true }]).active_project).toBe('a');
    expect(parseProjectList(null)).toEqual({ projects: [], active_project: null, workspace: '' });
    expect(parseProjectList({ projects: 'não-lista' }).projects).toEqual([]);
  });
});

describe('projects · parâmetros do protocolo', () => {
  it('project.add omite nome vazio e apara os textos', () => {
    expect(projectAddParams('  ', ' /tmp/x ')).toEqual({ path: '/tmp/x' });
    expect(projectAddParams(' meu ', ' /tmp/x ')).toEqual({ name: 'meu', path: '/tmp/x' });
  });

  it('use/remove levam só o nome; sessão de projeto leva título e cwd', () => {
    expect(projectUseParams('notas')).toEqual({ name: 'notas' });
    expect(projectRemoveParams('notas')).toEqual({ name: 'notas' });
    expect(projectSessionTitle('notas')).toBe('sessão de notas');
    expect(createProjectSessionParams({ name: 'notas', path: '/home/joao/notas' })).toEqual({
      title: 'sessão de notas',
      cwd: '/home/joao/notas',
    });
  });
});
