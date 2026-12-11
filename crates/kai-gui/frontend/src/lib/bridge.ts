// Ponte tipada entre o webview e o processo Rust do Tauri.
//
// No app real, tudo passa pelos comandos do binário (`rpc`, `prefs_*`,
// `local_*`, `play_sound`) e pelos eventos `kai://event`/`kai://connection`.
// Fora do Tauri (Vite puro), `mock.ts` responde com fixtures e o app roda
// em modo demonstração, sem erro.

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { MOCK_SOCKET, mockRpc } from './mock';

/** Payload de `kai://connection`, emitido pelo lado Rust a cada mudança. */
export interface Connection {
  connected: boolean;
  note: string | null;
  socket: string;
}

/** Envelope genérico de evento do daemon (`EventEnvelope` serializado). */
export interface InboundEvent<T = unknown> {
  seq: number;
  session_id: string;
  kind: string;
  payload: T;
  ts: string;
}

/** Preferências no formato do arquivo Rust (`gui.json`, snake_case). */
export interface PrefsWire {
  theme: string;
  reduce_motion: boolean;
  sounds: boolean;
  volume: number;
  sidebar_collapsed: boolean;
  onboarding_done: boolean;
}

/** Preferências na interface, nomeadas para o React. */
export interface Prefs {
  theme: 'light' | 'dark';
  reduceMotion: boolean;
  sounds: boolean;
  volume: number;
  sidebarCollapsed: boolean;
  onboardingDone: boolean;
}

export const DEFAULT_PREFS: Prefs = {
  theme: 'light',
  reduceMotion: false,
  sounds: true,
  volume: 0.6,
  sidebarCollapsed: false,
  onboardingDone: false,
};

const MOCK_PREFS_KEY = 'kai-gui-prefs-mock';

/** Verdadeiro quando rodando dentro do app Tauri. */
export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function prefsFromWire(wire: Partial<PrefsWire> | null | undefined): Prefs {
  const theme = wire?.theme === 'dark' ? 'dark' : 'light';
  const volume = wire?.volume;
  return {
    theme,
    reduceMotion: wire?.reduce_motion ?? DEFAULT_PREFS.reduceMotion,
    sounds: wire?.sounds ?? DEFAULT_PREFS.sounds,
    volume:
      typeof volume === 'number' && Number.isFinite(volume)
        ? Math.min(1, Math.max(0, volume))
        : DEFAULT_PREFS.volume,
    sidebarCollapsed: wire?.sidebar_collapsed ?? DEFAULT_PREFS.sidebarCollapsed,
    onboardingDone: wire?.onboarding_done ?? DEFAULT_PREFS.onboardingDone,
  };
}

export function prefsToWire(prefs: Prefs): PrefsWire {
  return {
    theme: prefs.theme,
    reduce_motion: prefs.reduceMotion,
    sounds: prefs.sounds,
    volume: prefs.volume,
    sidebar_collapsed: prefs.sidebarCollapsed,
    onboarding_done: prefs.onboardingDone,
  };
}

function readMockPrefs(): Prefs {
  try {
    const raw = localStorage.getItem(MOCK_PREFS_KEY);
    return raw ? prefsFromWire(JSON.parse(raw) as Partial<PrefsWire>) : { ...DEFAULT_PREFS };
  } catch {
    return { ...DEFAULT_PREFS };
  }
}

function writeMockPrefs(prefs: Prefs): void {
  try {
    localStorage.setItem(MOCK_PREFS_KEY, JSON.stringify(prefsToWire(prefs)));
  } catch {
    // Armazenamento indisponível: a preferência vale só nesta sessão.
  }
}

/** Chama um método do protocolo do daemon (via Rust ou via fixtures). */
export async function rpc<T = unknown>(method: string, params: unknown = {}): Promise<T> {
  if (isTauri()) {
    return invoke<T>('rpc', { method, params });
  }
  return mockRpc<T>(method, params);
}

/** Preferências atuais da GUI (arquivo no Tauri, localStorage no mock). */
export async function getPrefs(): Promise<Prefs> {
  if (isTauri()) {
    const wire = await invoke<PrefsWire>('prefs_get');
    return prefsFromWire(wire);
  }
  return readMockPrefs();
}

/** Grava as preferências atuais da GUI. */
export async function setPrefs(prefs: Prefs): Promise<void> {
  if (isTauri()) {
    await invoke('prefs_set', { prefs: prefsToWire(prefs) });
    return;
  }
  writeMockPrefs(prefs);
}

/** Caminho do socket do daemon em uso (diagnóstico). */
export async function socketPath(): Promise<string> {
  if (isTauri()) {
    return invoke<string>('socket_path');
  }
  return MOCK_SOCKET;
}

/** Estado atual da conexão (o evento inicial pode ter passado antes do listener). */
export async function connectionState(): Promise<Connection> {
  if (isTauri()) {
    return invoke<Connection>('connection_state');
  }
  return { connected: true, note: null, socket: MOCK_SOCKET };
}

/** Toca um efeito sonoro local (`send|done|approval|error`), se houver. */
export function playSound(kind: string, volume: number): void {
  if (!isTauri()) return;
  void invoke('play_sound', { kind, volume }).catch(() => undefined);
}

/** Inicia o daemon localmente (systemd do usuário ou binário ao lado). */
export async function startDaemon(socket?: string): Promise<unknown> {
  if (isTauri()) {
    return invoke('local_start_daemon', { socket: socket ?? null });
  }
  return { how: 'mock' };
}

/** Abre o seletor de arquivos do sistema; tipos: `image`, `audio`. */
export async function pickFile(startDir: string, kinds: string[]): Promise<unknown> {
  if (isTauri()) {
    return invoke('local_pick_file', { startDir, kinds });
  }
  return { path: `${startDir}/arquivo.png` };
}

/** Abre um caminho com o aplicativo associado do sistema. */
export async function openPath(path: string): Promise<unknown> {
  if (isTauri()) {
    return invoke('local_open_path', { path });
  }
  return { ok: true, path };
}

/** Assina mudanças de conexão com o daemon. No mock, nunca dispara. */
export async function listenConnection(
  handler: (connection: Connection) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => undefined;
  return listen<Connection>('kai://connection', (event) => handler(event.payload));
}

/** Assina eventos do daemon. No mock, nunca dispara (fase 1). */
export async function listenEvents(
  handler: (event: InboundEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => undefined;
  return listen<InboundEvent>('kai://event', (event) => handler(event.payload));
}
