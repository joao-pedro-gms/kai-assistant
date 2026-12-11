// @vitest-environment jsdom
// Settings: recarregar a config não apaga rascunhos de workspace/limites/
// daemon (issue #16). Sujar um grupo e clicar "Recarregar" deve preservar o
// valor digitado e avisar quais campos foram mantidos; sem edição, a
// recarga vale normalmente e sem aviso.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Settings } from './Settings';

const hoisted = vi.hoisted(() => ({
  rpc: vi.fn<(method: string, params?: Record<string, unknown>) => Promise<unknown>>(),
  playSound: vi.fn(),
  navigate: vi.fn(),
  setPrefs: vi.fn(),
}));

vi.mock('../lib/bridge', () => ({
  rpc: hoisted.rpc,
  playSound: hoisted.playSound,
}));

vi.mock('../lib/store', () => ({
  useApp: () => ({
    navigate: hoisted.navigate,
    setPrefs: hoisted.setPrefs,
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

const PRESERVED_NOTICE = 'foram mantidas';

function initialConfig(): Record<string, unknown> {
  return {
    path: '/config/kai.yaml',
    workspace: '/projeto/inicial',
    workspace_path: '/projeto/inicial',
    daemon: { approval_timeout_secs: 180, notify: true },
    limits: {
      max_steps: 32,
      max_tokens_per_call: 8192,
      budget_tokens: 1000000,
      compact_at_tokens: 48000,
      max_subagents: 4,
      subagent_max_steps: 20,
    },
    policy: { rules: [] },
  };
}

function changedConfig(): Record<string, unknown> {
  return {
    path: '/config/kai.yaml',
    workspace: '/projeto/do-daemon',
    workspace_path: '/projeto/do-daemon',
    daemon: { approval_timeout_secs: 999, notify: false },
    limits: {
      max_steps: 99,
      max_tokens_per_call: 1111,
      budget_tokens: 2222,
      compact_at_tokens: 3333,
      max_subagents: 7,
      subagent_max_steps: 44,
    },
    policy: { rules: [] },
  };
}

/** Valor que o daemon devolve em `config.get` (trocar simula edição externa). */
let daemonConfig: Record<string, unknown>;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  daemonConfig = initialConfig();
  hoisted.rpc.mockImplementation((method) => {
    if (method === 'config.get') return Promise.resolve(daemonConfig);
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

async function renderSettings(): Promise<void> {
  await act(async () => {
    root.render(<Settings />);
  });
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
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

describe('Settings · Recarregar preserva rascunhos não salvos', () => {
  it('com limites e workspace sujos: Recarregar mantém os valores digitados e avisa', async () => {
    await renderSettings();
    await flush();
    expect(inputValue('cfg-workspace')).toBe('/projeto/inicial');
    expect(inputValue('cfg-max-steps')).toBe('32');

    // O daemon passa a ter outros valores; o usuário suja workspace e limites.
    daemonConfig = changedConfig();
    await setInputValue('cfg-max-steps', '77');
    await setInputValue('cfg-workspace', '/meu/workspace');
    expect(inputValue('cfg-max-steps')).toBe('77');
    expect(inputValue('cfg-workspace')).toBe('/meu/workspace');

    await clickButton('Recarregar');
    await flush();

    // Rascunhos preservados; o grupo daemon, não editado, recarrega normal.
    expect(inputValue('cfg-max-steps')).toBe('77');
    expect(inputValue('cfg-workspace')).toBe('/meu/workspace');
    expect(inputValue('cfg-approval-timeout')).toBe('999');
    expect(container.textContent).toContain(PRESERVED_NOTICE);
    expect(container.textContent).toContain('workspace');
    expect(container.textContent).toContain('limites');
  });

  it('sem edição: Recarregar recarrega normalmente e sem aviso', async () => {
    await renderSettings();
    await flush();
    expect(inputValue('cfg-workspace')).toBe('/projeto/inicial');
    expect(inputValue('cfg-max-steps')).toBe('32');

    daemonConfig = changedConfig();
    await clickButton('Recarregar');
    await flush();

    expect(inputValue('cfg-workspace')).toBe('/projeto/do-daemon');
    expect(inputValue('cfg-max-steps')).toBe('99');
    expect(inputValue('cfg-approval-timeout')).toBe('999');
    expect(container.textContent).not.toContain(PRESERVED_NOTICE);
  });

  it('com o daemon sujo: Recarregar mantém o tempo de aprovação digitado', async () => {
    await renderSettings();
    await flush();

    daemonConfig = changedConfig();
    await setInputValue('cfg-approval-timeout', '555');
    await clickButton('Recarregar');
    await flush();

    expect(inputValue('cfg-approval-timeout')).toBe('555');
    expect(inputValue('cfg-workspace')).toBe('/projeto/do-daemon');
    expect(container.textContent).toContain(PRESERVED_NOTICE);
    expect(container.textContent).toContain('daemon');
  });

  it('com preset de limites aplicado: Recarregar mantém os valores do preset', async () => {
    await renderSettings();
    await flush();

    await clickButton('Poderoso');
    expect(inputValue('cfg-max-steps')).toBe('64');

    daemonConfig = changedConfig();
    await clickButton('Recarregar');
    await flush();

    expect(inputValue('cfg-max-steps')).toBe('64');
    expect(container.textContent).toContain(PRESERVED_NOTICE);
    expect(container.textContent).toContain('limites');
  });
});
