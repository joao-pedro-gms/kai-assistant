// @vitest-environment jsdom
// Job na tela: monta carregando uma vez e, ao reconectar
// (false -> true), relê jobs e sessões mostrando o dado novo — o
// comportamento da issue #115 via `useLoadOnConnect`. Conexão e `rpc`
// são mocks de `lib/store`/`lib/bridge`.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Jobs } from './Jobs';

const hoisted = vi.hoisted(() => ({
  connected: true,
  rpc: vi.fn<(method: string, params?: Record<string, unknown>) => Promise<unknown>>(),
  toast: vi.fn(),
  openChatSession: vi.fn(),
}));

vi.mock('../lib/bridge', () => ({ rpc: hoisted.rpc }));

vi.mock('../lib/store', () => ({
  useApp: () => ({
    connection: {
      connected: hoisted.connected,
      note: null,
      socket: 'mock',
      version: null,
      workspace: null,
      provider: null,
      model: null,
    },
    openChatSession: hoisted.openChatSession,
    toast: hoisted.toast,
  }),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeJob(name: string): Record<string, unknown> {
  return {
    id: `id-${name}`,
    name,
    session_id: '',
    interval_secs: 3600,
    prompt: `prompt de ${name}`,
    profile: 'job',
    next_run_at: 0,
    enabled: true,
  };
}

let jobListReply: Record<string, unknown>[];

function callsTo(method: string): number {
  return hoisted.rpc.mock.calls.filter(([called]) => called === method).length;
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  hoisted.connected = true;
  jobListReply = [makeJob('job-um')];
  hoisted.rpc.mockImplementation(async (method: string) => {
    if (method === 'job.list') return jobListReply;
    if (method === 'session.list') return [];
    throw new Error(`método inesperado: ${method}`);
  });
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

async function renderJobs(): Promise<void> {
  await act(async () => {
    root.render(<Jobs />);
  });
}

describe('Jobs · recarregar ao reconectar', () => {
  it('montagem carrega uma vez; true→false→true recarrega e mostra o dado novo', async () => {
    await renderJobs();
    expect(callsTo('job.list')).toBe(1);
    expect(callsTo('session.list')).toBe(1);
    expect(container.textContent).toContain('job-um');

    // Desconectar não recarrega.
    hoisted.connected = false;
    await renderJobs();
    expect(callsTo('job.list')).toBe(1);
    expect(callsTo('session.list')).toBe(1);

    // Reconectar relê jobs e sessões, com a resposta atual do daemon.
    jobListReply = [makeJob('job-dois')];
    hoisted.connected = true;
    await renderJobs();
    expect(callsTo('job.list')).toBe(2);
    expect(callsTo('session.list')).toBe(2);
    expect(container.textContent).toContain('job-dois');
    expect(container.textContent).not.toContain('job-um');
  });

  it('monta desconectado carregando uma vez e recarrega ao conectar', async () => {
    hoisted.connected = false;
    await renderJobs();
    expect(callsTo('job.list')).toBe(1);

    hoisted.connected = true;
    await renderJobs();
    expect(callsTo('job.list')).toBe(2);
    expect(container.textContent).toContain('job-um');
  });
});
