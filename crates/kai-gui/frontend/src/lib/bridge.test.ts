// @vitest-environment jsdom
// bridge: transporte único (issue #111). Com `window.__TAURI_INTERNALS__`
// presente, cada export chama o comando Rust certo via `invoke`/`listen`;
// sem Tauri, cai no mock (fixtures, localStorage ou no-op). O flag é
// ligado/desligado entre chamadas para provar que `isTauri()` não é
// congelado na importação do módulo.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  connectionState,
  DEFAULT_PREFS,
  getPrefs,
  isTauri,
  listenConnection,
  listenEvents,
  openPath,
  pickFile,
  playSound,
  rpc,
  setPrefs,
  socketPath,
  startDaemon,
  type Connection,
  type InboundEvent,
  type Prefs,
} from './bridge';

const hoisted = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: hoisted.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: hoisted.listen }));

const MOCK_PREFS_KEY = 'kai-gui-prefs-mock';
const MOCK_SOCKET = '/run/user/1000/kai/daemon.sock';

const CUSTOM_PREFS: Prefs = {
  theme: 'dark',
  reduceMotion: true,
  sounds: false,
  volume: 0.25,
  sidebarCollapsed: true,
  onboardingDone: true,
};

const CUSTOM_WIRE = {
  theme: 'dark',
  reduce_motion: true,
  sounds: false,
  volume: 0.25,
  sidebar_collapsed: true,
  onboarding_done: true,
};

let unlisten: () => void;

function setTauri(on: boolean): void {
  const target = window as unknown as Record<string, unknown>;
  if (on) target.__TAURI_INTERNALS__ = {};
  else delete target.__TAURI_INTERNALS__;
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  setTauri(false);
  unlisten = vi.fn(() => undefined);
  hoisted.invoke.mockResolvedValue(undefined);
  hoisted.listen.mockResolvedValue(unlisten);
});

afterEach(() => {
  setTauri(false);
  localStorage.clear();
});

describe('bridge · caminho Tauri', () => {
  it('rpc chama o comando rpc com { method, params } (params padrão {})', async () => {
    setTauri(true);
    hoisted.invoke.mockResolvedValue({ ok: true, de: 'tauri' });

    await expect(rpc('daemon.status', { detalhe: 1 })).resolves.toEqual({
      ok: true,
      de: 'tauri',
    });
    expect(hoisted.invoke).toHaveBeenCalledWith('rpc', {
      method: 'daemon.status',
      params: { detalhe: 1 },
    });

    await rpc('session.list');
    expect(hoisted.invoke).toHaveBeenLastCalledWith('rpc', {
      method: 'session.list',
      params: {},
    });
  });

  it('getPrefs chama prefs_get e converte a wire para Prefs', async () => {
    setTauri(true);
    hoisted.invoke.mockResolvedValue(CUSTOM_WIRE);

    await expect(getPrefs()).resolves.toEqual(CUSTOM_PREFS);
    expect(hoisted.invoke).toHaveBeenCalledTimes(1);
    expect(hoisted.invoke).toHaveBeenCalledWith('prefs_get');
  });

  it('setPrefs chama prefs_set com a wire e não toca o localStorage', async () => {
    setTauri(true);

    await setPrefs(CUSTOM_PREFS);

    expect(hoisted.invoke).toHaveBeenCalledWith('prefs_set', { prefs: CUSTOM_WIRE });
    expect(localStorage.getItem(MOCK_PREFS_KEY)).toBeNull();
  });

  it('socketPath e connectionState chamam os comandos sem args', async () => {
    setTauri(true);
    const connection: Connection = { connected: false, note: 'sem daemon', socket: '/tmp/real.sock' };
    hoisted.invoke.mockResolvedValueOnce('/tmp/real.sock').mockResolvedValueOnce(connection);

    await expect(socketPath()).resolves.toBe('/tmp/real.sock');
    expect(hoisted.invoke).toHaveBeenCalledWith('socket_path');

    await expect(connectionState()).resolves.toEqual(connection);
    expect(hoisted.invoke).toHaveBeenCalledWith('connection_state');
  });

  it('playSound chama play_sound sem await e engole rejeição', async () => {
    setTauri(true);
    hoisted.invoke.mockResolvedValue(undefined);

    playSound('send', 0.5);
    expect(hoisted.invoke).toHaveBeenCalledWith('play_sound', { kind: 'send', volume: 0.5 });

    hoisted.invoke.mockRejectedValueOnce(new Error('sem áudio'));
    expect(() => playSound('error', 1)).not.toThrow();
    await Promise.resolve();
    await Promise.resolve();
  });

  it('startDaemon chama local_start_daemon com socket ou null', async () => {
    setTauri(true);
    hoisted.invoke.mockResolvedValue({ how: 'systemd' });

    await expect(startDaemon('/tmp/kai.sock')).resolves.toEqual({ how: 'systemd' });
    expect(hoisted.invoke).toHaveBeenCalledWith('local_start_daemon', {
      socket: '/tmp/kai.sock',
    });

    await startDaemon();
    expect(hoisted.invoke).toHaveBeenLastCalledWith('local_start_daemon', { socket: null });
  });

  it('pickFile e openPath chamam os comandos locais com os args dados', async () => {
    setTauri(true);
    hoisted.invoke.mockResolvedValue({ path: '/tmp/real.png' });

    await expect(pickFile('/home/joao', ['image', 'audio'])).resolves.toEqual({
      path: '/tmp/real.png',
    });
    expect(hoisted.invoke).toHaveBeenCalledWith('local_pick_file', {
      startDir: '/home/joao',
      kinds: ['image', 'audio'],
    });

    await openPath('/tmp/real.png');
    expect(hoisted.invoke).toHaveBeenLastCalledWith('local_open_path', {
      path: '/tmp/real.png',
    });
  });

  it('listenConnection escuta kai://connection e entrega o payload ao handler', async () => {
    setTauri(true);
    const handler = vi.fn();
    const connection: Connection = { connected: true, note: null, socket: '/tmp/real.sock' };

    const returned = await listenConnection(handler);

    expect(returned).toBe(unlisten);
    expect(hoisted.listen).toHaveBeenCalledTimes(1);
    expect(hoisted.listen.mock.calls[0]?.[0]).toBe('kai://connection');
    const callback = hoisted.listen.mock.calls[0]?.[1] as (event: {
      payload: Connection;
    }) => void;
    callback({ payload: connection });
    expect(handler).toHaveBeenCalledTimes(1);
    expect(handler).toHaveBeenCalledWith(connection);
  });

  it('listenEvents escuta kai://event e entrega o payload ao handler', async () => {
    setTauri(true);
    const handler = vi.fn();
    const inboundEvent: InboundEvent = {
      seq: 7,
      session_id: 'sess_1',
      kind: 'turn.done',
      payload: { ok: true },
      ts: '2026-12-11T10:00:00Z',
    };

    const returned = await listenEvents(handler);

    expect(returned).toBe(unlisten);
    expect(hoisted.listen.mock.calls[0]?.[0]).toBe('kai://event');
    const callback = hoisted.listen.mock.calls[0]?.[1] as (event: {
      payload: InboundEvent;
    }) => void;
    callback({ payload: inboundEvent });
    expect(handler).toHaveBeenCalledTimes(1);
    expect(handler).toHaveBeenCalledWith(inboundEvent);
  });

  it('avalia isTauri a cada chamada, sem congelar o ambiente no módulo', async () => {
    setTauri(false);
    expect(isTauri()).toBe(false);
    await expect(socketPath()).resolves.toBe(MOCK_SOCKET);
    expect(hoisted.invoke).not.toHaveBeenCalled();

    setTauri(true);
    hoisted.invoke.mockResolvedValue('/tmp/real.sock');
    await expect(socketPath()).resolves.toBe('/tmp/real.sock');
    expect(hoisted.invoke).toHaveBeenCalledWith('socket_path');

    setTauri(false);
    await expect(socketPath()).resolves.toBe(MOCK_SOCKET);
    expect(hoisted.invoke).toHaveBeenCalledTimes(1);
  });
});

describe('bridge · caminho mock (sem Tauri)', () => {
  it('rpc cai no mockRpc e não chama invoke', async () => {
    await expect(rpc<{ ok: boolean }>('job.cancel', {})).resolves.toEqual({ ok: true });
    expect(hoisted.invoke).not.toHaveBeenCalled();

    await expect(rpc('metodo.sem.fixture', {})).rejects.toThrow(
      'método sem fixture de demonstração: metodo.sem.fixture',
    );
    expect(hoisted.invoke).not.toHaveBeenCalled();
  });

  it('getPrefs lê do localStorage (padrão quando vazio) e não chama invoke', async () => {
    await expect(getPrefs()).resolves.toEqual(DEFAULT_PREFS);

    localStorage.setItem(MOCK_PREFS_KEY, JSON.stringify(CUSTOM_WIRE));
    await expect(getPrefs()).resolves.toEqual(CUSTOM_PREFS);
    expect(hoisted.invoke).not.toHaveBeenCalled();
  });

  it('setPrefs grava a wire no localStorage e getPrefs relê o valor', async () => {
    await setPrefs(CUSTOM_PREFS);

    expect(hoisted.invoke).not.toHaveBeenCalled();
    expect(JSON.parse(localStorage.getItem(MOCK_PREFS_KEY) ?? 'null')).toEqual(CUSTOM_WIRE);
    await expect(getPrefs()).resolves.toEqual(CUSTOM_PREFS);
  });

  it('socketPath e connectionState devolvem os valores de demonstração', async () => {
    await expect(socketPath()).resolves.toBe(MOCK_SOCKET);
    await expect(connectionState()).resolves.toEqual({
      connected: true,
      note: null,
      socket: MOCK_SOCKET,
    });
    expect(hoisted.invoke).not.toHaveBeenCalled();
  });

  it('playSound não chama invoke', () => {
    playSound('done', 0.8);
    expect(hoisted.invoke).not.toHaveBeenCalled();
  });

  it('startDaemon, pickFile e openPath devolvem os fallbacks do mock', async () => {
    await expect(startDaemon()).resolves.toEqual({ how: 'mock' });
    await expect(startDaemon('/tmp/qualquer.sock')).resolves.toEqual({ how: 'mock' });
    await expect(pickFile('/home/joao', ['image'])).resolves.toEqual({
      path: '/home/joao/arquivo.png',
    });
    await expect(openPath('/tmp/arquivo.png')).resolves.toEqual({
      ok: true,
      path: '/tmp/arquivo.png',
    });
    expect(hoisted.invoke).not.toHaveBeenCalled();
  });

  it('listenConnection e listenEvents são no-op e não chamam listen', async () => {
    const onConnection = vi.fn();
    const onEvent = vi.fn();

    const stopConnection = await listenConnection(onConnection);
    const stopEvents = await listenEvents(onEvent);

    expect(typeof stopConnection).toBe('function');
    expect(typeof stopEvents).toBe('function');
    expect(() => stopConnection()).not.toThrow();
    expect(() => stopEvents()).not.toThrow();
    expect(onConnection).not.toHaveBeenCalled();
    expect(onEvent).not.toHaveBeenCalled();
    expect(hoisted.listen).not.toHaveBeenCalled();
    expect(hoisted.invoke).not.toHaveBeenCalled();
  });
});
