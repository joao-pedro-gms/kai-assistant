// @vitest-environment jsdom
// Memória: recarga pós-reindexação durante uma busca em voo (issue #117).
// O RPC é falso e atrasado (deferred): a busca inicial fica em voo enquanto
// o limite muda a cada tecla e a reindexação termina. A recarga deve ser
// enfileirada — não descartada — e rodar uma única vez quando a busca em
// voo terminar, com a consulta enviada e o limite mais recente da ref.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Memory } from './Memory';

const hoisted = vi.hoisted(() => ({
  rpc: vi.fn<(method: string, params?: Record<string, unknown>) => Promise<unknown>>(),
  playSound: vi.fn(),
  openPath: vi.fn(),
}));

vi.mock('../lib/bridge', () => ({
  rpc: hoisted.rpc,
  playSound: hoisted.playSound,
  openPath: hoisted.openPath,
}));

vi.mock('../lib/store', () => ({
  useApp: () => ({
    connection: {
      connected: true,
      note: null,
      socket: 'mock',
      version: null,
      workspace: null,
      provider: null,
      model: null,
    },
    prefs: {
      theme: 'light',
      reduceMotion: false,
      sounds: false,
      volume: 0.6,
      sidebarCollapsed: false,
      onboardingDone: true,
    },
  }),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

function hit(path: string, snippet: string): Record<string, unknown> {
  return { path, heading: '', snippet, via: 'fts5' };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => {
    root.unmount();
  });
  container.remove();
});

async function renderMemory(): Promise<void> {
  await act(async () => {
    root.render(<Memory />);
  });
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

async function setInputValue(id: string, value: string): Promise<void> {
  const input = container.querySelector<HTMLInputElement>(`#${id}`);
  if (!input) throw new Error(`input #${id} não encontrado`);
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(
      window.HTMLInputElement.prototype,
      'value',
    )?.set;
    setter?.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

async function clickButton(text: string): Promise<void> {
  const button = [...container.querySelectorAll('button')].find((b) =>
    b.textContent?.includes(text),
  );
  if (!button) throw new Error(`botão "${text}" não encontrado`);
  await act(async () => {
    button.click();
  });
  await flush();
}

describe('Memory · recarga pós-reindexação com busca em andamento', () => {
  it('busca em voo durante a reindexação: recarga roda depois, uma vez, com o limite mais recente', async () => {
    const firstSearch = deferred<unknown>();
    const reloadSearch = deferred<unknown>();
    const searches: Record<string, unknown>[] = [];
    let indexCalls = 0;
    hoisted.rpc.mockImplementation((method, params) => {
      if (method === 'memory.search') {
        searches.push(params ?? {});
        return searches.length === 1 ? firstSearch.promise : reloadSearch.promise;
      }
      if (method === 'memory.index') {
        indexCalls += 1;
        return Promise.resolve({ chunks: 4, files: 2 });
      }
      return Promise.reject(new Error(`método inesperado: ${method}`));
    });

    await renderMemory();

    // Busca inicial em voo (RPC atrasado, ainda sem resposta).
    await setInputValue('memory-query', 'nota');
    await clickButton('Buscar');
    expect(searches).toEqual([{ query: 'nota', limit: 10 }]);

    // O limite muda a cada tecla enquanto a busca está em voo.
    await setInputValue('memory-limit', '3');

    // Reindexa durante o voo — duas vezes, para provar que as recargas
    // enfileiradas coalescem numa só, sem duplicar.
    await clickButton('Indexar');
    await clickButton('Indexar');
    expect(indexCalls).toBe(2);
    expect(container.textContent).toContain('Memória reindexada: 4 trechos de 2 arquivos.');
    // A recarga foi enfileirada, não executada nem descartada.
    expect(searches).toHaveLength(1);

    // O limite muda de novo depois do enfileiramento, antes do voo acabar:
    // a recarga deve ler este valor da ref na hora de executar.
    await setInputValue('memory-limit', '5');

    // Libera a busca em voo com hits pré-reindexação: a recarga roda em
    // seguida, com a última consulta e o limite atualizado.
    await act(async () => {
      firstSearch.resolve([hit('antes.md', 'trecho antes da reindexação')]);
      await Promise.resolve();
    });
    expect(searches).toEqual([
      { query: 'nota', limit: 10 },
      { query: 'nota', limit: 5 },
    ]);

    // A recarga resolve com hits pós-reindexação: são eles que ficam na
    // tela — e nenhuma busca extra roda depois (sem loop).
    await act(async () => {
      reloadSearch.resolve([hit('depois.md', 'trecho depois da reindexação')]);
      await Promise.resolve();
    });
    await flush();
    expect(container.textContent).toContain('trecho depois da reindexação');
    expect(container.textContent).not.toContain('antes da reindexação');
    expect(searches).toHaveLength(2);
  });

  it('sem busca em voo, a reindexação recarga na hora com o limite corrente', async () => {
    const replies: unknown[] = [
      [hit('antes.md', 'trecho antes da reindexação')],
      [hit('depois.md', 'trecho depois da reindexação')],
    ];
    const searches: Record<string, unknown>[] = [];
    hoisted.rpc.mockImplementation((method, params) => {
      if (method === 'memory.search') {
        searches.push(params ?? {});
        return Promise.resolve(replies[searches.length - 1]);
      }
      if (method === 'memory.index') return Promise.resolve({ chunks: 4, files: 2 });
      return Promise.reject(new Error(`método inesperado: ${method}`));
    });

    await renderMemory();
    await setInputValue('memory-query', 'nota');
    await clickButton('Buscar');
    expect(container.textContent).toContain('antes da reindexação');

    await setInputValue('memory-limit', '7');
    await clickButton('Indexar');
    await flush();

    expect(searches).toEqual([
      { query: 'nota', limit: 10 },
      { query: 'nota', limit: 7 },
    ]);
    expect(container.textContent).toContain('trecho depois da reindexação');
    expect(container.textContent).not.toContain('antes da reindexação');
  });
});
