// @vitest-environment jsdom
// Assistente de configuração: smoke em SSR (renderToString) e o envio durante
// "pensando" (issue #27) — Enter com thinking ativo não apaga o rascunho nem
// envia nada; ao terminar o thinking, o mesmo Enter limpa e envia. Sem
// conexão, o rascunho também fica intacto.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { renderToString } from 'react-dom/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AssistantProposal } from '../lib/assistant';
import { Assistant, ProposalJsonDetails } from './Assistant';
import { Onboarding } from './Onboarding';
import { Settings } from './Settings';

const hoisted = vi.hoisted(() => ({
  rpc: vi.fn<(method: string, params?: Record<string, unknown>) => Promise<unknown>>(),
  playSound: vi.fn(),
  toast: vi.fn(),
  navigate: vi.fn(),
  connected: true,
}));

vi.mock('../lib/bridge', () => ({
  rpc: hoisted.rpc,
  playSound: hoisted.playSound,
}));

vi.mock('../lib/store', () => ({
  useApp: () => ({
    toast: hoisted.toast,
    navigate: hoisted.navigate,
    connection: {
      connected: hoisted.connected,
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

function render(node: React.ReactNode): string {
  return renderToString(node);
}

describe('smoke · Assistente de configuração (SSR)', () => {
  it('mostra cabeçalho, boas-vindas locais, chips e o painel atual', () => {
    const html = render(<Assistant />);
    expect(html).toContain('Assistente de configuração');
    expect(html).toContain('Nada é aplicado sem você confirmar');
    expect(html).toContain('Vou te fazer algumas perguntas');
    expect(html).toContain('Configurar provedor');
    expect(html).toContain('Ajustar limites');
    expect(html).toContain('Criar projeto');
    expect(html).toContain('Revisar workspace');
    expect(html).toContain('Revisar política');
    expect(html).toContain('Configuração atual');
    expect(html).toContain('Atualizar');
    expect(html).toContain('Checklist');
    expect(html).toContain('Abrir Configurações');
    expect(html).toContain('Abrir Provedores');
    expect(html).toContain('Enviar');
  });

  it('Configurações tem o atalho para o assistente', () => {
    const html = render(<Settings />);
    expect(html).toContain('Configurar com o assistente');
  });

  it('JSON completo mascara api_key literal e mantém secret:// visível', () => {
    const literal: AssistantProposal = {
      id: 'p1',
      kind: 'provider',
      provider: { name: 'x', kind: 'openai', api_key: 'sk-1234567890abcdef1234' },
      summary: '',
    };
    const literalHtml = render(<ProposalJsonDetails proposal={literal} />);
    expect(literalHtml).toContain('JSON completo');
    expect(literalHtml).not.toContain('sk-1234567890abcdef1234');
    expect(literalHtml).toContain('chave literal na proposta — omitida');

    const reference: AssistantProposal = {
      ...literal,
      provider: { name: 'x', kind: 'openai', api_key: 'secret://openai' },
    };
    const referenceHtml = render(<ProposalJsonDetails proposal={reference} />);
    expect(referenceHtml).toContain('secret://openai');
    expect(referenceHtml).not.toContain('omitida');
  });

  it('onboarding oferece conversar com o assistente na tela inicial', () => {
    const html = render(<Onboarding />);
    expect(html).toContain('Prefiro conversar com o assistente');
  });
});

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

function assistantReply(reply: string): unknown {
  return { reply, questions: [], proposals: [], warnings: [] };
}

describe('Assistant · envio durante thinking (issue #27)', () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.clearAllMocks();
    hoisted.connected = true;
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

  async function renderAssistant(): Promise<void> {
    await act(async () => {
      root.render(<Assistant />);
    });
  }

  async function flush(): Promise<void> {
    await act(async () => {
      for (let i = 0; i < 10; i += 1) {
        await Promise.resolve();
      }
    });
  }

  function composer(): HTMLTextAreaElement {
    const textarea = container.querySelector<HTMLTextAreaElement>('textarea');
    if (!textarea) throw new Error('textarea do compositor não encontrada');
    return textarea;
  }

  // O `textContent` do <textarea> inclui o valor digitado, então mensagem
  // enviada de verdade só aparece nas bolhas do usuário.
  function sentUserTexts(): string[] {
    return [...container.querySelectorAll('.msg--user')].map((el) => el.textContent ?? '');
  }

  async function typeDraft(value: string): Promise<void> {
    await act(async () => {
      const textarea = composer();
      const setter = Object.getOwnPropertyDescriptor(
        window.HTMLTextAreaElement.prototype,
        'value',
      )?.set;
      setter?.call(textarea, value);
      textarea.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await flush();
  }

  async function pressEnter(): Promise<void> {
    await act(async () => {
      composer().dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }),
      );
    });
    await flush();
  }

  it('Enter durante thinking mantém o rascunho e não envia; após o fim, Enter limpa e envia', async () => {
    const first = deferred<unknown>();
    const second = deferred<unknown>();
    const chatCalls: Record<string, unknown>[] = [];
    hoisted.rpc.mockImplementation((method, params) => {
      if (method === 'config.get') return Promise.resolve({});
      if (method === 'setup.chat') {
        chatCalls.push(params ?? {});
        return chatCalls.length === 1 ? first.promise : second.promise;
      }
      return Promise.reject(new Error(`método inesperado: ${method}`));
    });

    await renderAssistant();
    await flush();

    // Primeira mensagem: aceita, limpa o rascunho e entra em thinking.
    await typeDraft('primeira mensagem');
    await pressEnter();
    expect(composer().value).toBe('');
    expect(chatCalls).toEqual([
      { messages: [{ role: 'user', content: 'primeira mensagem' }], locale: 'pt-BR' },
    ]);
    expect(container.textContent).toContain('Pensando…');

    // Segunda mensagem digitada durante o thinking: Enter não apaga o
    // rascunho, não cria bolha do usuário e não chama o daemon de novo.
    await typeDraft('segunda mensagem');
    await pressEnter();
    expect(composer().value).toBe('segunda mensagem');
    expect(chatCalls).toHaveLength(1);
    expect(sentUserTexts().some((text) => text.includes('segunda mensagem'))).toBe(false);
    expect(container.textContent).not.toContain('Não foi possível falar com o assistente');

    // O thinking termina: o rascunho continua lá, intacto.
    await act(async () => {
      first.resolve(assistantReply('resposta um'));
      await Promise.resolve();
    });
    await flush();
    expect(container.textContent).not.toContain('Pensando…');
    expect(composer().value).toBe('segunda mensagem');

    // Agora o Enter limpa o rascunho e envia a segunda mensagem.
    await pressEnter();
    expect(composer().value).toBe('');
    expect(sentUserTexts().some((text) => text.includes('segunda mensagem'))).toBe(true);
    expect(chatCalls).toHaveLength(2);
    expect(chatCalls[1]).toEqual({
      messages: [
        { role: 'user', content: 'primeira mensagem' },
        { role: 'assistant', content: 'resposta um' },
        { role: 'user', content: 'segunda mensagem' },
      ],
      locale: 'pt-BR',
    });

    await act(async () => {
      second.resolve(assistantReply('resposta dois'));
      await Promise.resolve();
    });
    await flush();
    expect(container.textContent).toContain('resposta dois');
  });

  it('desconectado: Enter mantém o rascunho e nada é enviado', async () => {
    hoisted.connected = false;
    const chatCalls: Record<string, unknown>[] = [];
    hoisted.rpc.mockImplementation((method, params) => {
      if (method === 'config.get') return Promise.resolve({});
      if (method === 'setup.chat') {
        chatCalls.push(params ?? {});
        return Promise.resolve(assistantReply('resposta'));
      }
      return Promise.reject(new Error(`método inesperado: ${method}`));
    });

    await renderAssistant();
    await flush();
    expect(composer().disabled).toBe(true);

    await typeDraft('mensagem desconectada');
    await pressEnter();
    expect(composer().value).toBe('mensagem desconectada');
    expect(chatCalls).toHaveLength(0);
    expect(sentUserTexts().some((text) => text.includes('mensagem desconectada'))).toBe(false);
  });
});
