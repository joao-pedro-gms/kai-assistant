// @vitest-environment jsdom
// Tools: Atualizar não apaga rascunho de roteamento (issue #26).
// Editar uma cadeia e clicar "Atualizar" deve preservar o rascunho e exibir
// o aviso de alterações não salvas mantidas; sem edição, Atualizar recarrega
// o valor do daemon em silêncio (sem aviso).

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Tools } from './Tools';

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

const PRESERVED_NOTICE =
  'Configuração recarregada. Suas alterações não salvas no roteamento foram mantidas; salve ou descarte para voltar ao arquivo.';

/** O que o daemon devolve em `routing.default` no `config.get`. */
let daemonDefault: { provider: string; model: string }[];

let container: HTMLDivElement;
let root: Root;

function configValue(): unknown {
  return {
    providers: [
      { name: 'prov-a', kind: 'mock', base_url: '', model: '', api_key_ref: '' },
      { name: 'prov-b', kind: 'mock', base_url: '', model: '', api_key_ref: '' },
    ],
    routing: {
      default: daemonDefault,
      local_only: [],
      rules: [],
      decision: null,
    },
    policy: { rules: [] },
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  daemonDefault = [{ provider: 'prov-a', model: 'modelo-inicial' }];
  hoisted.rpc.mockImplementation((method) => {
    if (method === 'tool.list') {
      return Promise.resolve([{ name: 'fs.read', description: 'Lê um arquivo' }]);
    }
    if (method === 'config.get') return Promise.resolve(configValue());
    if (method === 'provider.models') {
      return Promise.reject(new Error('sem lista de modelos'));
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

async function renderTools(): Promise<void> {
  await act(async () => {
    root.render(<Tools />);
  });
}

async function flush(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 10; i += 1) {
      await Promise.resolve();
    }
  });
}

function providerValue(id: string): string {
  const select = container.querySelector<HTMLSelectElement>(`#${id}`);
  if (!select) throw new Error(`select #${id} não encontrado`);
  return select.value;
}

function hasElement(id: string): boolean {
  return container.querySelector(`#${id}`) !== null;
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

async function setSelectValue(id: string, value: string): Promise<void> {
  const select = container.querySelector<HTMLSelectElement>(`#${id}`);
  if (!select) throw new Error(`select #${id} não encontrado`);
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(
      window.HTMLSelectElement.prototype,
      'value',
    )?.set;
    setter?.call(select, value);
    select.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await flush();
}

describe('Tools · Atualizar preserva rascunho de roteamento', () => {
  it('com rascunho sujo: Atualizar mantém a edição da cadeia, atualiza o carregado e avisa', async () => {
    await renderTools();
    await flush();
    expect(providerValue('tools-default-chain-0-provider')).toBe('prov-a');
    expect(hasElement('tools-default-chain-1-provider')).toBe(false);

    // O daemon passa a ter outra cadeia; o usuário edita a padrão (troca o
    // provedor da 1ª rota e adiciona uma 2ª) sem salvar.
    daemonDefault = [{ provider: 'prov-a', model: 'modelo-do-daemon' }];
    await setSelectValue('tools-default-chain-0-provider', 'prov-b');
    expect(providerValue('tools-default-chain-0-provider')).toBe('prov-b');
    await clickButton('Adicionar rota');
    expect(hasElement('tools-default-chain-1-provider')).toBe(true);

    await clickButton('Atualizar');
    await flush();

    // Rascunho preservado (não sobrescrito pelo daemon) e aviso visível.
    expect(providerValue('tools-default-chain-0-provider')).toBe('prov-b');
    expect(hasElement('tools-default-chain-1-provider')).toBe(true);
    expect(container.textContent).toContain(PRESERVED_NOTICE);

    // `loadedRouting` foi atualizado mesmo com o rascunho: Desfazer volta ao
    // valor novo do daemon, não ao inicial.
    await clickButton('Desfazer');
    await flush();
    expect(providerValue('tools-default-chain-0-provider')).toBe('prov-a');
    expect(hasElement('tools-default-chain-1-provider')).toBe(false);
    expect(container.textContent).not.toContain(PRESERVED_NOTICE);
  });

  it('sem rascunho: Atualizar recarrega normalmente e sem aviso', async () => {
    await renderTools();
    await flush();
    expect(providerValue('tools-default-chain-0-provider')).toBe('prov-a');

    daemonDefault = [{ provider: 'prov-b', model: 'modelo-novo' }];
    await clickButton('Atualizar');
    await flush();

    expect(providerValue('tools-default-chain-0-provider')).toBe('prov-b');
    expect(container.textContent).not.toContain(PRESERVED_NOTICE);
  });

  it('com decisão editada: Atualizar mantém o rascunho do modelo de decisão e avisa', async () => {
    await renderTools();
    await flush();
    const checkbox = container.querySelector<HTMLInputElement>('#decision-enabled');
    if (!checkbox) throw new Error('checkbox #decision-enabled não encontrado');
    expect(checkbox.checked).toBe(false);

    await act(async () => {
      checkbox.click();
    });
    await flush();
    expect(checkbox.checked).toBe(true);

    await clickButton('Atualizar');
    await flush();

    const after = container.querySelector<HTMLInputElement>('#decision-enabled');
    expect(after?.checked).toBe(true);
    expect(container.textContent).toContain(PRESERVED_NOTICE);
  });
});
