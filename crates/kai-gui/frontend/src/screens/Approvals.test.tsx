// @vitest-environment jsdom
// Carimbos da tela de aprovações (issue #118): o timer de cada carimbo sai
// do registro ao disparar, um carimbo repetido cancela o timer anterior e o
// unmount limpa os timers vivos. Tudo com fake timers — `getTimerCount()`
// conta os timers pendentes no relógio falso e os `.stamp` no DOM mostram o
// carimbo visível. Conexão e `rpc` são mocks de `lib/store`/`lib/bridge`;
// o `rpc` simula o daemon (decidir tira o pedido da lista servida).

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ApprovalInfo } from '../lib/protocol';
import { Approvals } from './Approvals';

const hoisted = vi.hoisted(() => ({
  rpc: vi.fn<(method: string, params?: Record<string, unknown>) => Promise<unknown>>(),
  listenEvents: vi.fn(),
  playSound: vi.fn(),
  navigate: vi.fn(),
}));

vi.mock('../lib/bridge', () => ({
  rpc: hoisted.rpc,
  listenEvents: hoisted.listenEvents,
  playSound: hoisted.playSound,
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
    navigate: hoisted.navigate,
    prefs: { sounds: false, volume: 0.6 },
  }),
}));

// O teste relista o mesmo id de propósito (carimbo repetido): o filtro de ACK
// da tela esconderia esse pedido, então o mock devolve os pendentes sem ele.
// O resto da lógica (params de decisão, risco) é o módulo real.
vi.mock('./approvalsLogic', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./approvalsLogic')>();
  return {
    ...actual,
    pendingApprovals: (list: readonly ApprovalInfo[]) =>
      list.filter((item) => item.state === 'pending'),
  };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeApproval(id: string): ApprovalInfo {
  return {
    id,
    action_id: `act-${id}`,
    session_id: 'sess_1234567890abcdef',
    tool: 'shell.exec',
    summary: 'cargo test --locked',
    state: 'pending',
    created_at: '2026-12-10T09:00:00Z',
    decided_by: '',
  };
}

let serverPending: ApprovalInfo[];
let container: HTMLDivElement;
let root: Root;
let mounted = false;

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  serverPending = [];
  hoisted.rpc.mockImplementation(async (method: string, params) => {
    if (method === 'approval.list') return [...serverPending];
    if (method === 'approval.decide') {
      const approvalId = (params as { approval_id: string }).approval_id;
      serverPending = serverPending.filter((item) => item.id !== approvalId);
      return {};
    }
    throw new Error(`método inesperado: ${method}`);
  });
  hoisted.listenEvents.mockImplementation(async () => () => undefined);
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  mounted = true;
});

afterEach(async () => {
  await unmountApprovals();
  container.remove();
  vi.useRealTimers();
});

async function unmountApprovals(): Promise<void> {
  if (!mounted) return;
  mounted = false;
  await act(async () => {
    root.unmount();
  });
}

async function renderApprovals(): Promise<void> {
  await act(async () => {
    root.render(<Approvals />);
  });
}

function buttonByLabel(label: string): HTMLButtonElement {
  const button = [...container.querySelectorAll('button')].find(
    (item) => item.getAttribute('aria-label') === label,
  );
  if (!button) throw new Error(`botão não encontrado: ${label}`);
  return button;
}

function buttonByText(text: string): HTMLButtonElement {
  const button = [...container.querySelectorAll('button')].find(
    (item) => item.textContent?.trim() === text,
  );
  if (!button) throw new Error(`botão não encontrado: ${text}`);
  return button;
}

async function click(button: HTMLButtonElement): Promise<void> {
  await act(async () => {
    button.click();
  });
}

async function approveOnce(id: string): Promise<void> {
  await click(buttonByLabel(`Aprovar uma vez o pedido ${id}`));
}

function stampLabels(): string[] {
  return [...container.querySelectorAll('.stamp')].map((item) => item.textContent ?? '');
}

async function advance(ms: number): Promise<void> {
  await act(async () => {
    vi.advanceTimersByTime(ms);
  });
}

describe('Approvals · timers de carimbo (#118)', () => {
  it('timers disparados não se acumulam: só pendentes seguem vivos e o relógio zera ao disparar', async () => {
    serverPending = [makeApproval('ap_1'), makeApproval('ap_2')];
    await renderApprovals();
    expect(vi.getTimerCount()).toBe(0);

    await approveOnce('ap_1');
    expect(stampLabels()).toEqual(['APROVADO']);
    expect(vi.getTimerCount()).toBe(1);

    await approveOnce('ap_2');
    expect(stampLabels()).toEqual(['APROVADO', 'APROVADO']);
    expect(vi.getTimerCount()).toBe(2);

    // Antes do prazo (4s), os dois carimbos e timers seguem vivos.
    await advance(3999);
    expect(stampLabels()).toHaveLength(2);
    expect(vi.getTimerCount()).toBe(2);

    // Ao disparar, os timers saem do registro: nada acumulado.
    await advance(1);
    expect(stampLabels()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);

    // Um novo ciclo começa do zero, sem resíduo dos disparados.
    serverPending.push(makeApproval('ap_3'));
    await click(buttonByText('Atualizar'));
    await approveOnce('ap_3');
    expect(stampLabels()).toEqual(['APROVADO']);
    expect(vi.getTimerCount()).toBe(1);

    await advance(4000);
    expect(stampLabels()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('showStamp repetido para o mesmo id cancela o timer anterior em vez de empilhar', async () => {
    serverPending = [makeApproval('ap_1')];
    await renderApprovals();

    await approveOnce('ap_1');
    expect(stampLabels()).toEqual(['APROVADO']);
    expect(vi.getTimerCount()).toBe(1);

    await advance(3000);
    expect(stampLabels()).toEqual(['APROVADO']);
    expect(vi.getTimerCount()).toBe(1);

    // O daemon relista o mesmo pedido e ele é aprovado de novo: o segundo
    // carimbo substitui o primeiro e cancela o timer antigo (não empilha).
    serverPending.push(makeApproval('ap_1'));
    await click(buttonByText('Atualizar'));
    await approveOnce('ap_1');
    expect(stampLabels()).toEqual(['APROVADO']);
    expect(vi.getTimerCount()).toBe(1);

    // No prazo do timer antigo (4s desde o primeiro), o carimbo continua:
    // quem manda é só o timer novo.
    await advance(1000);
    expect(stampLabels()).toEqual(['APROVADO']);
    expect(vi.getTimerCount()).toBe(1);

    // No prazo do timer novo, o carimbo sai e nenhum timer sobra.
    await advance(3000);
    expect(stampLabels()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('desmontar limpa todos os timers vivos', async () => {
    serverPending = [makeApproval('ap_1'), makeApproval('ap_2')];
    await renderApprovals();

    await approveOnce('ap_1');
    await approveOnce('ap_2');
    expect(stampLabels()).toHaveLength(2);
    expect(vi.getTimerCount()).toBe(2);

    await unmountApprovals();
    expect(vi.getTimerCount()).toBe(0);
  });
});
