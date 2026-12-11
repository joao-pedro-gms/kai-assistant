// @vitest-environment jsdom
// Tokens: Atualizar não apaga rascunho de compressão (issue #116).
// Sujar o form e clicar "Atualizar" deve preservar o rascunho e exibir o
// aviso de alterações não salvas mantidas; sem rascunho, Atualizar recarrega
// o valor do daemon em silêncio (sem aviso).

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Tokens } from './Tokens';

const hoisted = vi.hoisted(() => ({
  rpc: vi.fn<(method: string, params?: Record<string, unknown>) => Promise<unknown>>(),
  playSound: vi.fn(),
  toast: vi.fn(),
}));

vi.mock('../lib/bridge', () => ({
  rpc: hoisted.rpc,
  playSound: hoisted.playSound,
}));

vi.mock('../lib/store', () => ({
  useApp: () => ({
    toast: hoisted.toast,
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

const PRESERVED_NOTICE = 'Suas alterações não salvas na compressão foram mantidas';

/** Valor que o daemon devolve em `config.get` → `token_opt.rtk_binary`. */
let daemonRtkBinary: string;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  daemonRtkBinary = 'valor-inicial';
  hoisted.rpc.mockImplementation((method) => {
    if (method === 'tokens.stats') return Promise.resolve({});
    if (method === 'config.get') {
      return Promise.resolve({ token_opt: { rtk_binary: daemonRtkBinary } });
    }
    return Promise.reject(new Error(`método inesperado: ${method}`));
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

async function renderTokens(): Promise<void> {
  await act(async () => {
    root.render(<Tokens />);
  });
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

function inputValue(id: string): string {
  const input = container.querySelector<HTMLInputElement>(`#${id}`);
  if (!input) throw new Error(`input #${id} não encontrado`);
  return input.value;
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

describe('Tokens · Atualizar preserva rascunho de compressão', () => {
  it('com rascunho sujo: Atualizar mantém o valor digitado, atualiza o valor carregado e avisa', async () => {
    await renderTokens();
    await flush();
    expect(inputValue('tokens-opt-rtk-binary')).toBe('valor-inicial');

    // O daemon passa a ter outro valor; o usuário suja o form com um rascunho.
    daemonRtkBinary = 'valor-do-daemon';
    await setInputValue('tokens-opt-rtk-binary', 'meu-rascunho');
    expect(inputValue('tokens-opt-rtk-binary')).toBe('meu-rascunho');

    await clickButton('Atualizar');
    await flush();

    // Rascunho preservado (não sobrescrito pelo daemon) e aviso visível.
    expect(inputValue('tokens-opt-rtk-binary')).toBe('meu-rascunho');
    expect(container.textContent).toContain(PRESERVED_NOTICE);

    // `loadedOpt` foi atualizado mesmo com o rascunho: Desfazer volta ao
    // valor novo do daemon, não ao inicial.
    await clickButton('Desfazer');
    await flush();
    expect(inputValue('tokens-opt-rtk-binary')).toBe('valor-do-daemon');
    expect(container.textContent).not.toContain(PRESERVED_NOTICE);
  });

  it('sem rascunho: Atualizar recarrega normalmente e sem aviso', async () => {
    await renderTokens();
    await flush();
    expect(inputValue('tokens-opt-rtk-binary')).toBe('valor-inicial');

    daemonRtkBinary = 'valor-novo';
    await clickButton('Atualizar');
    await flush();

    expect(inputValue('tokens-opt-rtk-binary')).toBe('valor-novo');
    expect(container.textContent).not.toContain(PRESERVED_NOTICE);
  });
});
