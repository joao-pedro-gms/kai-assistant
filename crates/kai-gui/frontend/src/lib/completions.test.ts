import { describe, expect, it } from 'vitest';
import {
  applyCompletion,
  detectCompletion,
  filterFiles,
  filterSkills,
  isDirectoryFile,
  parseFilesSearch,
  parseSkillsList,
  type FileItem,
  type SkillItem,
} from './completions';

const SKILLS: SkillItem[] = [
  { name: 'revisao', task_type: 'review', description: 'Revisa código com checklist' },
  { name: 'resumo', task_type: 'summarize', description: 'Resume textos longos' },
  { name: 'revisor-chefe', task_type: 'review', description: 'Revisão final de PRs' },
];

const FILES: FileItem[] = [
  { path: 'src/App.tsx', name: 'App.tsx', dir: 'src' },
  { path: 'src/screens/Chat.tsx', name: 'Chat.tsx', dir: 'src/screens' },
  { path: 'docs/adr/0017-composicao.md', name: '0017-composicao.md', dir: 'docs/adr' },
  { path: 'pasta/', name: 'pasta', dir: true },
];

describe('completions · detectCompletion (skill)', () => {
  it('"/" sozinho abre a lista de skills com query vazia', () => {
    expect(detectCompletion('/', 1)).toEqual({ kind: 'skill', query: '', start: 0, end: 1 });
  });

  it('"/sk" filtra pelo texto após a barra', () => {
    expect(detectCompletion('/sk', 3)).toEqual({ kind: 'skill', query: 'sk', start: 0, end: 3 });
    expect(detectCompletion('oi /sk', 6)).toEqual({ kind: 'skill', query: 'sk', start: 3, end: 6 });
  });

  it('"/skill na" detecta o nome em edição depois do prefixo', () => {
    const text = '/skill na';
    expect(detectCompletion(text, text.length)).toEqual({
      kind: 'skill',
      query: 'na',
      start: 7,
      end: text.length,
    });
    expect(detectCompletion('oi /skill na', 'oi /skill na'.length)).toMatchObject({
      kind: 'skill',
      query: 'na',
      start: 10,
    });
    // logo após o espaço do prefixo, a lista abre vazia
    expect(detectCompletion('/skill ', 7)).toMatchObject({ kind: 'skill', query: '' });
  });

  it('não dispara no meio da palavra nem sem token sob o caret', () => {
    expect(detectCompletion('oi/sk', 5)).toBeNull();
    expect(detectCompletion('caminho /tmp/x', 14)).toMatchObject({ kind: 'skill', query: 'tmp/x' });
    expect(detectCompletion('texto comum', 5)).toBeNull();
    expect(detectCompletion('/skill', 0)).toBeNull();
    expect(detectCompletion('oi ', 3)).toBeNull();
  });

  it('estende o fim até o fim da palavra quando o caret está no meio dela', () => {
    expect(detectCompletion('/skill revisar', 10)).toMatchObject({
      kind: 'skill',
      query: 'rev',
      start: 7,
      end: 14,
    });
  });
});

describe('completions · detectCompletion (arquivo)', () => {
  it('"@" abre a lista e "@src/" carrega a query com a barra', () => {
    expect(detectCompletion('@', 1)).toEqual({ kind: 'file', query: '', start: 0, end: 1 });
    expect(detectCompletion('@src/', 5)).toEqual({ kind: 'file', query: 'src/', start: 0, end: 5 });
    expect(detectCompletion('veja @src/Chat', 15)).toMatchObject({
      kind: 'file',
      query: 'src/Chat',
      start: 5,
    });
  });

  it('não dispara dentro de e-mail nem após o escape \\@', () => {
    expect(detectCompletion('foo@bar.com', 11)).toBeNull();
    expect(detectCompletion('escreva para foo@bar', 20)).toBeNull();
    expect(detectCompletion('oi \\@src', 8)).toBeNull();
  });
});

describe('completions · applyCompletion', () => {
  it('skill substitui o token por "/skill <nome> " e deixa o caret depois do espaço', () => {
    expect(applyCompletion('/re', 3, { name: 'revisao' })).toEqual({
      text: '/skill revisao ',
      caret: 15,
    });
    expect(applyCompletion('/', 1, { name: 'resumo' })).toEqual({
      text: '/skill resumo ',
      caret: 14,
    });
  });

  it('com "/skill " já digitado substitui só o nome', () => {
    expect(applyCompletion('/skill na', 9, { name: 'resumo' })).toEqual({
      text: '/skill resumo ',
      caret: 14,
    });
    expect(applyCompletion('/skill ', 7, { name: 'revisao' })).toEqual({
      text: '/skill revisao ',
      caret: 15,
    });
  });

  it('arquivo insere "@<path> " no lugar do token', () => {
    expect(applyCompletion('@src/Ch', 7, { path: 'src/screens/Chat.tsx' })).toEqual({
      text: '@src/screens/Chat.tsx ',
      caret: 22,
    });
  });

  it('aplica no meio do texto sem duplicar o espaço seguinte', () => {
    const text = 'oi /re tudo';
    const applied = applyCompletion(text, 6, { name: 'revisao' });
    expect(applied.text).toBe('oi /skill revisao tudo');
    expect(applied.caret).toBe(18);
    expect(applied.text.slice(applied.caret)).toBe('tudo');

    const fileApplied = applyCompletion('veja @src/Ch e siga', 12, {
      path: 'src/screens/Chat.tsx',
    });
    expect(fileApplied.text).toBe('veja @src/screens/Chat.tsx e siga');
  });

  it('sem detecção ou item inválido, devolve texto e caret como estão', () => {
    expect(applyCompletion('texto', 5, { name: 'revisao' })).toEqual({ text: 'texto', caret: 5 });
    expect(applyCompletion('/re', 3, { name: '' })).toEqual({ text: '/re', caret: 3 });
  });
});

describe('completions · filtros', () => {
  it('skills: sem query devolve tudo; prefixo primeiro, sem maiúsculas', () => {
    expect(filterSkills(SKILLS, '')).toEqual(SKILLS);
    expect(filterSkills(SKILLS, 'REV').map((s) => s.name)).toEqual(['revisao', 'revisor-chefe']);
    expect(filterSkills(SKILLS, 'resumo').map((s) => s.name)).toEqual(['resumo']);
    expect(filterSkills(SKILLS, 'nada')).toEqual([]);
  });

  it('skills: prefixo do nome vence ocorrência na descrição', () => {
    const items: SkillItem[] = [
      { name: 'outra', description: 'revisa tudo' },
      { name: 'revisao', description: 'qualquer' },
    ];
    expect(filterSkills(items, 'rev').map((s) => s.name)).toEqual(['revisao', 'outra']);
  });

  it('arquivos: prefixo do caminho primeiro, depois caminho e nome', () => {
    expect(filterFiles(FILES, '')).toEqual(FILES);
    expect(filterFiles(FILES, 'src/').map((f) => f.path)).toEqual([
      'src/App.tsx',
      'src/screens/Chat.tsx',
    ]);
    expect(filterFiles(FILES, 'CHAT').map((f) => f.path)).toEqual(['src/screens/Chat.tsx']);
    expect(filterFiles(FILES, 'adr').map((f) => f.path)).toEqual(['docs/adr/0017-composicao.md']);
    expect(filterFiles(FILES, 'zzz')).toEqual([]);
  });

  it('isDirectoryFile aceita dir:true e caminho terminado em barra', () => {
    expect(isDirectoryFile(FILES[3])).toBe(true);
    expect(isDirectoryFile({ path: 'pasta/', name: 'pasta' })).toBe(true);
    expect(isDirectoryFile(FILES[0])).toBe(false);
  });
});

describe('completions · leitura das respostas', () => {
  it('parseSkillsList ignora linhas sem nome', () => {
    expect(parseSkillsList([{ name: 'a' }, { name: 3 }, null, { description: 'x' }])).toEqual([
      { name: 'a', task_type: undefined, description: undefined },
    ]);
    expect(parseSkillsList({ skills: [] })).toEqual([]);
  });

  it('parseFilesSearch lê {files,truncated,root} e tolera array puro', () => {
    const raw = {
      files: [
        { path: 'src/App.tsx', name: 'App.tsx', dir: 'src' },
        { path: '', name: 'vazio' },
      ],
      truncated: false,
      root: '/home/joao/projeto',
    };
    expect(parseFilesSearch(raw)).toEqual([{ path: 'src/App.tsx', name: 'App.tsx', dir: 'src' }]);
    expect(parseFilesSearch([{ path: 'a.ts', dir: true }])).toEqual([
      { path: 'a.ts', name: undefined, dir: true },
    ]);
    expect(parseFilesSearch(null)).toEqual([]);
  });
});
