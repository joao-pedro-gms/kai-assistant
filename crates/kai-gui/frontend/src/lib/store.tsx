// Estado global da casca: conexão, tela atual, preferências e toasts.
// Persistência via comandos `prefs_get`/`prefs_set` no Tauri e via
// `localStorage` no modo demonstração (ambos atrás de `bridge.ts`).

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import * as bridge from './bridge';
import type { Connection as ConnectionPayload, Prefs } from './bridge';
import { MOCK_SOCKET } from './mock';

export type ScreenId =
  | 'chat'
  | 'assistant'
  | 'approvals'
  | 'sessions'
  | 'projects'
  | 'jobs'
  | 'memory'
  | 'media'
  | 'providers'
  | 'tools'
  | 'tokens'
  | 'daemon'
  | 'audit'
  | 'settings'
  | 'about'
  | 'onboarding';

export type ToastLevel = 'info' | 'success' | 'warning' | 'error';

export interface ToastItem {
  id: number;
  level: ToastLevel;
  message: string;
}

export interface ConnectionState {
  connected: boolean;
  note: string | null;
  socket: string;
  version: string | null;
  workspace: string | null;
  provider: string | null;
  model: string | null;
}

interface DaemonStatus {
  version?: string;
  workspace?: string;
  provider?: string;
  model?: string;
  providers?: { name: string }[];
}

export interface AppStore {
  demo: boolean;
  connection: ConnectionState;
  screen: ScreenId;
  prefs: Prefs;
  /** Movimento reduzido efetivo (preferência interna ou do sistema). */
  reduceMotion: boolean;
  toasts: ToastItem[];
  drawerOpen: boolean;
  /** Sessão pedida pela tela de Jobs ("abrir sessão do job"); a tela de
   * conversa a consome quando for ligada às sessões reais. */
  chatSessionId: string | null;
  navigate: (screen: ScreenId) => void;
  openChatSession: (sessionId: string) => void;
  setDrawerOpen: (open: boolean) => void;
  toast: (level: ToastLevel, message: string) => void;
  dismissToast: (id: number) => void;
  setPrefs: (partial: Partial<Prefs>) => void;
  toggleTheme: () => void;
}

const AppContext = createContext<AppStore | null>(null);

const INITIAL_CONNECTION: ConnectionState = {
  connected: false,
  note: null,
  socket: MOCK_SOCKET,
  version: null,
  workspace: null,
  provider: null,
  model: null,
};

/**
 * Trata um evento bruto do daemon (`kai://event`): só processa payload
 * objeto com `kind` string; qualquer outra forma (ex.: `null` de uma
 * serialização falha na ponte) é ignorada sem exceção, para um payload
 * inválido nunca derrubar o listener do Tauri.
 */
export function handleInboundEvent(
  event: unknown,
  onApprovalRequested: () => void,
): void {
  if (typeof event !== 'object' || event === null) return;
  const kind = (event as { kind?: unknown }).kind;
  if (typeof kind !== 'string') return;
  if (kind === 'approval.requested') onApprovalRequested();
}

export function AppProvider({ children }: { children: ReactNode }) {
  const [demo] = useState(() => !bridge.isTauri());
  const [connection, setConnection] = useState<ConnectionState>(INITIAL_CONNECTION);
  const [screen, setScreen] = useState<ScreenId>('chat');
  const [prefs, setPrefsState] = useState<Prefs>(bridge.DEFAULT_PREFS);
  const [systemReduceMotion, setSystemReduceMotion] = useState(
    () =>
      typeof window !== 'undefined' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches,
  );
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [chatSessionId, setChatSessionId] = useState<string | null>(null);
  const toastId = useRef(0);

  const reduceMotion = prefs.reduceMotion || systemReduceMotion;

  const dismissToast = useCallback((id: number) => {
    setToasts((items) => items.filter((item) => item.id !== id));
  }, []);

  const toast = useCallback(
    (level: ToastLevel, message: string) => {
      toastId.current += 1;
      const id = toastId.current;
      setToasts((items) => [...items, { id, level, message }]);
      // Erro e aviso persistem até o usuário fechar (DESIGN.md).
      if (level === 'info' || level === 'success') {
        window.setTimeout(() => dismissToast(id), 4000);
      }
    },
    [dismissToast],
  );

  const navigate = useCallback((next: ScreenId) => {
    setScreen(next);
    setDrawerOpen(false);
  }, []);

  const openChatSession = useCallback((sessionId: string) => {
    setChatSessionId(sessionId);
    setScreen('chat');
    setDrawerOpen(false);
  }, []);

  const setPrefs = useCallback(
    (partial: Partial<Prefs>) => {
      setPrefsState((current) => {
        const next = { ...current, ...partial };
        void bridge.setPrefs(next).catch((error: unknown) => {
          toast('error', `Não foi possível salvar as preferências: ${String(error)}`);
        });
        return next;
      });
    },
    [toast],
  );

  const toggleTheme = useCallback(() => {
    setPrefs({ theme: prefs.theme === 'dark' ? 'light' : 'dark' });
  }, [prefs.theme, setPrefs]);

  // Aplica tema e movimento reduzido no <html> (data-theme / data-reduced-motion).
  useEffect(() => {
    const root = document.documentElement;
    root.dataset.theme = prefs.theme;
    root.dataset.reducedMotion = String(reduceMotion);
  }, [prefs.theme, reduceMotion]);

  useEffect(() => {
    const query = window.matchMedia('(prefers-reduced-motion: reduce)');
    const onChange = (event: MediaQueryListEvent) => setSystemReduceMotion(event.matches);
    query.addEventListener('change', onChange);
    return () => query.removeEventListener('change', onChange);
  }, []);

  // Carrega as preferências persistidas uma vez, na montagem.
  useEffect(() => {
    let cancelled = false;
    bridge
      .getPrefs()
      .then((loaded) => {
        if (!cancelled) setPrefsState(loaded);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  // Conexão: no mock nasce conectado; no Tauri segue `kai://connection`.
  // Ao conectar, busca versão/workspace/provedor em `daemon.status`.
  useEffect(() => {
    let cancelled = false;
    const unlisteners: Array<() => void> = [];

    const refreshStatus = async (socket: string) => {
      try {
        const status = await bridge.rpc<DaemonStatus>('daemon.status', {});
        if (cancelled) return;
        setConnection((current) => ({
          ...current,
          socket,
          version: status.version ?? current.version,
          workspace: status.workspace ?? current.workspace,
          provider: status.provider ?? status.providers?.[0]?.name ?? current.provider,
          model: status.model ?? current.model,
        }));
      } catch {
        // A nota de desconexão já explica o estado; nada a acrescentar.
      }
    };

    const applyPayload = (payload: ConnectionPayload) => {
      setConnection((current) => ({
        ...current,
        connected: payload.connected,
        note: payload.note,
        socket: payload.socket,
      }));
      if (payload.connected) void refreshStatus(payload.socket);
    };

    if (demo) {
      applyPayload({ connected: true, note: null, socket: MOCK_SOCKET });
    } else {
      void bridge
        .listenConnection(applyPayload)
        .then((unlisten) => {
          if (cancelled) unlisten();
          else unlisteners.push(unlisten);
        })
        .catch(() => undefined);
      void bridge
        .listenEvents((event) => {
          handleInboundEvent(event, () =>
            toast('warning', 'Nova aprovação pendente de decisão.'),
          );
        })
        .then((unlisten) => {
          if (cancelled) unlisten();
          else unlisteners.push(unlisten);
        })
        .catch(() => undefined);
      void bridge
        .socketPath()
        .then((path) => {
          if (!cancelled) {
            setConnection((current) => ({ ...current, socket: path }));
          }
        })
        .catch(() => undefined);
      // O binário pode conectar antes de o webview registrar o listener;
      // consulta o estado atual para não ficar preso em "desconectado".
      void bridge
        .connectionState()
        .then((state) => {
          if (!cancelled) applyPayload(state);
        })
        .catch(() => undefined);
    }

    return () => {
      cancelled = true;
      for (const unlisten of unlisteners) unlisten();
    };
  }, [demo, toast]);

  const value = useMemo<AppStore>(
    () => ({
      demo,
      connection,
      screen,
      prefs,
      reduceMotion,
      toasts,
      drawerOpen,
      chatSessionId,
      navigate,
      openChatSession,
      setDrawerOpen,
      toast,
      dismissToast,
      setPrefs,
      toggleTheme,
    }),
    [
      demo,
      connection,
      screen,
      prefs,
      reduceMotion,
      toasts,
      drawerOpen,
      chatSessionId,
      navigate,
      openChatSession,
      toast,
      dismissToast,
      setPrefs,
      toggleTheme,
    ],
  );

  return <AppContext.Provider value={value}>{children}</AppContext.Provider>;
}

export function useApp(): AppStore {
  const store = useContext(AppContext);
  if (!store) throw new Error('useApp fora do AppProvider');
  return store;
}
