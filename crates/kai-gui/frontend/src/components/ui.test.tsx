// @vitest-environment jsdom
// Hook `useLoadOnConnect`: carrega na montagem e ao reconectar
// (false -> true), sem redisparar por identidade nova de `fn` nem em
// dobro quando já nasce conectado. A conexão é controlada pelo mock de
// `lib/store` abaixo (o mesmo `useApp` que o hook lê).

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useLoadOnConnect } from './ui';

const appState = vi.hoisted(() => ({ connected: true }));

vi.mock('../lib/store', () => ({
  useApp: () => ({
    connection: {
      connected: appState.connected,
      note: null,
      socket: 'mock',
      version: null,
      workspace: null,
      provider: null,
      model: null,
    },
  }),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function Probe({ fn }: { fn: () => void }) {
  useLoadOnConnect(fn);
  return null;
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  appState.connected = true;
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

async function renderProbe(fn: () => void): Promise<void> {
  await act(async () => {
    root.render(<Probe fn={fn} />);
  });
}

describe('useLoadOnConnect', () => {
  it('na montagem com connected=true carrega uma vez só', async () => {
    const fn = vi.fn(() => undefined);
    await renderProbe(fn);
    expect(fn).toHaveBeenCalledTimes(1);

    // Re-render com o mesmo `connected` não redispara.
    await renderProbe(fn);
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('fn nova não recarrega sozinha; true→false→true recarrega com a fn mais recente', async () => {
    const first = vi.fn(() => undefined);
    const second = vi.fn(() => undefined);

    await renderProbe(first);
    expect(first).toHaveBeenCalledTimes(1);

    // Identidade nova de `fn`, mesma conexão: nada acontece.
    await renderProbe(second);
    expect(first).toHaveBeenCalledTimes(1);
    expect(second).not.toHaveBeenCalled();

    // Desconectar não carrega.
    appState.connected = false;
    await renderProbe(second);
    expect(second).not.toHaveBeenCalled();

    // Reconectar chama a fn mais recente, uma vez.
    appState.connected = true;
    await renderProbe(second);
    expect(second).toHaveBeenCalledTimes(1);
    expect(first).toHaveBeenCalledTimes(1);
  });

  it('monta desconectado carregando uma vez e recarrega ao conectar', async () => {
    appState.connected = false;
    const fn = vi.fn(() => undefined);

    await renderProbe(fn);
    expect(fn).toHaveBeenCalledTimes(1);

    appState.connected = true;
    await renderProbe(fn);
    expect(fn).toHaveBeenCalledTimes(2);
  });
});
