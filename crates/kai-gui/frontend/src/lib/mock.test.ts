import { describe, expect, it } from 'vitest';
import { mockRpc } from './mock';

interface MockProjectList {
  projects: { name: string; path: string; active?: boolean }[];
  active_project: string | null;
  workspace: string;
}

describe('mock · projetos', () => {
  it('project.list traz dois projetos, um ativo, e o workspace', async () => {
    const list = await mockRpc<MockProjectList>('project.list', {});
    expect(list.workspace).toContain('kAI_Assistant');
    expect(list.projects.map((p) => p.name)).toEqual(['kAI Assistant', 'notas']);
    expect(list.active_project).toBe('kAI Assistant');
    expect(list.projects.filter((p) => p.active)).toHaveLength(1);
  });

  it('project.add deriva o nome da pasta e project.use ativa', async () => {
    await mockRpc('project.add', { path: '/tmp/demo-projeto' });
    const afterAdd = await mockRpc<MockProjectList>('project.list', {});
    expect(afterAdd.projects.map((p) => p.name)).toContain('demo-projeto');

    await mockRpc('project.use', { name: 'notas' });
    const afterUse = await mockRpc<MockProjectList>('project.list', {});
    expect(afterUse.active_project).toBe('notas');
    expect(afterUse.projects.find((p) => p.name === 'notas')?.active).toBe(true);
    expect(afterUse.projects.find((p) => p.name === 'kAI Assistant')?.active).toBe(false);
  });

  it('project.remove tira da lista e o ativo recua para o primeiro', async () => {
    await mockRpc('project.remove', { name: 'notas' });
    const list = await mockRpc<MockProjectList>('project.list', {});
    expect(list.projects.map((p) => p.name)).not.toContain('notas');
    expect(list.active_project).toBe('kAI Assistant');
  });
});

describe('mock · completar / e @', () => {
  it('skills.list devolve nome, task_type e description', async () => {
    const skills = await mockRpc<{ name: string; task_type: string; description: string }[]>(
      'skills.list',
      {},
    );
    expect(skills.length).toBeGreaterThanOrEqual(2);
    for (const skill of skills) {
      expect(typeof skill.name).toBe('string');
      expect(typeof skill.task_type).toBe('string');
      expect(typeof skill.description).toBe('string');
    }
  });

  it('files.search filtra por trecho, respeita o limite e reporta truncated/root', async () => {
    const all = await mockRpc<{
      files: { path: string; name: string; dir: string }[];
      truncated: boolean;
      root: string;
    }>('files.search', { query: '', limit: 8 });
    expect(all.files.length).toBeLessThanOrEqual(8);
    expect(all.root).toContain('kAI_Assistant');
    expect(all.files[0].path).toBe('src/App.tsx');

    const filtered = await mockRpc<{
      files: { path: string }[];
      truncated: boolean;
    }>('files.search', { query: 'src/', limit: 2 });
    expect(filtered.files.every((f) => f.path.startsWith('src/'))).toBe(true);
    expect(filtered.files.length).toBeLessThanOrEqual(2);

    const none = await mockRpc<{ files: unknown[] }>('files.search', { query: 'zzzqqq' });
    expect(none.files).toEqual([]);
  });
});

describe('mock · sessões com cwd e limites novos', () => {
  it('session.create honra o cwd e a sessão aparece na lista', async () => {
    const created = await mockRpc<{ id: string; cwd: string; title: string }>(
      'session.create',
      { title: 'sessão de notas', cwd: '/home/joaopedrogms/notas' },
    );
    expect(created.cwd).toBe('/home/joaopedrogms/notas');
    expect(created.title).toBe('sessão de notas');
    const list = await mockRpc<{ id: string }[]>('session.list', {});
    expect(list.map((s) => s.id)).toContain(created.id);
  });

  it('config.get expõe os limites fortes novos e os projetos', async () => {
    const config = await mockRpc<{
      limits: Record<string, unknown>;
      projects: unknown[];
      active_project: string | null;
    }>('config.get', {});
    expect(config.limits.max_subagents).toBe(6);
    expect(config.limits.subagent_max_steps).toBe(32);
    expect(config.limits.max_steps).toBe(64);
    expect(config.limits.budget_tokens).toBe(4_000_000);
    expect(Array.isArray(config.projects)).toBe(true);
    expect(config.projects.length).toBeGreaterThanOrEqual(1);
  });
});
