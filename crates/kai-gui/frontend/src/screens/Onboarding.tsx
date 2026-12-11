// Onboarding (fase 2B): daemon → provedor → chave → teste → primeira
// resposta → concluir, com paridade com o antigo `screens/onboarding.rs`.
// A chave sai do campo direto para `secret.set` e o campo é limpo na hora;
// provedor e rota só são gravados via `config.provider_upsert` e
// `config.section_set` (o daemon valida). Abertura automática na primeira
// conexão (`prefs.onboardingDone === false` + `needsOnboarding`) é da casca;
// este componente já busca `config.get` ao montar e guarda a resposta.

import {
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from 'react';
import {
  Check,
  CircleCheckBig,
  Eye,
  EyeOff,
  Info,
  KeyRound,
  LoaderCircle,
  Play,
  Power,
  Send,
  ShieldCheck,
  Sparkles,
  Square,
  TriangleAlert,
} from 'lucide-react';
import { ModelSelect } from '../components/ModelSelect';
import { Badge, Button, Field, Input } from '../components/ui';
import * as bridge from '../lib/bridge';
import type { InboundEvent } from '../lib/bridge';
import { useApp } from '../lib/store';
import {
  buildProviderUpsert,
  DEMO_TIMEOUT_MS,
  DEMO_TITLE,
  defaultRoute,
  FIRST_PROMPT,
  prepareSecretSubmit,
  presetNeedsKey,
  type ProviderPreset,
} from './onboarding-logic';
import './onboarding.css';

export {
  buildProviderUpsert,
  defaultRoute,
  needsOnboarding,
  prepareSecretSubmit,
  presetNeedsKey,
} from './onboarding-logic';
export { DEMO_TITLE, FIRST_PROMPT } from './onboarding-logic';

const DAEMON = 0;
const PROVIDER = 1;
const KEY = 2;
const TEST = 3;
const REPLY = 4;
const DONE = 5;

const STEP_LABELS = ['Daemon', 'Provedor', 'Chave', 'Teste', 'Resposta', 'Pronto'] as const;
const STEP_TITLES = [
  'O daemon local',
  'Escolha o provedor',
  'Guarde a chave',
  'Teste a conexão',
  'Primeira resposta',
  'Tudo pronto',
] as const;

interface ProviderTestResult {
  ok?: boolean;
  detail?: string;
  latency_ms?: number;
}

interface SessionGetResult {
  run?: { run_id?: string; status?: string } | null;
  events?: InboundEvent[];
}

type DemoEvent = InboundEvent;

function errText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function payloadOf(event: DemoEvent): Record<string, unknown> {
  const payload = event.payload;
  return payload && typeof payload === 'object' ? (payload as Record<string, unknown>) : {};
}

function Banner({
  level,
  spin = false,
  children,
}: {
  level: 'error' | 'info' | 'success';
  spin?: boolean;
  children: ReactNode;
}) {
  const Icon = level === 'error' ? TriangleAlert : level === 'success' ? CircleCheckBig : Info;
  return (
    <div
      className={`ob-banner ob-banner--${level}`}
      role={level === 'error' ? 'alert' : 'status'}
      aria-live={level === 'error' ? undefined : 'polite'}
    >
      {level === 'info' && spin ? (
        <LoaderCircle size={18} className="ob-spin" aria-hidden="true" />
      ) : (
        <Icon size={18} aria-hidden="true" />
      )}
      <span>{children}</span>
    </div>
  );
}

export interface PresetGridProps {
  presets: ProviderPreset[];
  chosenId: string;
  onPick: (preset: ProviderPreset) => void;
  disabled?: boolean;
}

/** Grade de presets do passo 1: cartões selecionáveis (nunca um select). */
export function PresetGrid({ presets, chosenId, onPick, disabled = false }: PresetGridProps) {
  return (
    <div className="ob-presets stagger" role="group" aria-label="Provedores disponíveis">
      {presets.map((preset) => {
        const selected = preset.id === chosenId;
        return (
          <button
            key={preset.id}
            type="button"
            className={`ob-preset${selected ? ' ob-preset--selected' : ''}`}
            aria-pressed={selected}
            aria-label={`Escolher provedor ${preset.id}`}
            disabled={disabled}
            onClick={() => onPick(preset)}
          >
            <span className="ob-preset-id">{preset.id}</span>
            <span className="ob-preset-url">
              {preset.base_url ? preset.base_url : 'sem rede (testes e demonstração)'}
            </span>
            <span className="ob-preset-foot">
              {preset.protocol ? <span className="mono ob-preset-proto">{preset.protocol}</span> : null}
              {preset.secret_configured ? <Badge tone="ok">chave guardada</Badge> : null}
            </span>
          </button>
        );
      })}
    </div>
  );
}

export function Onboarding() {
  const { connection, prefs, navigate, setPrefs } = useApp();
  const [step, setStep] = useState(DAEMON);
  const [presets, setPresets] = useState<ProviderPreset[]>([]);
  const [loadingPresets, setLoadingPresets] = useState(false);
  const [chosenId, setChosenId] = useState('');
  const [model, setModel] = useState('');
  const [keyValue, setKeyValue] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [keyConfigured, setKeyConfigured] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [info, setInfo] = useState('');
  const [testOk, setTestOk] = useState(false);
  const [testDetail, setTestDetail] = useState('');
  const [testFailed, setTestFailed] = useState(false);
  const [streamed, setStreamed] = useState('');
  const [reply, setReply] = useState('');
  const [canCancel, setCanCancel] = useState(false);

  const overlayRef = useRef<HTMLDivElement | null>(null);
  const titleRef = useRef<HTMLHeadingElement | null>(null);
  const generationRef = useRef(0);
  const configRef = useRef<unknown>(null);
  const modelRef = useRef(model);
  const connectedRef = useRef(connection.connected);
  const prefsRef = useRef(prefs);
  const waitingRef = useRef(false);
  const attemptRef = useRef(0);
  const sessionRef = useRef<string | null>(null);
  const runRef = useRef<string | null>(null);
  const earlyRef = useRef<DemoEvent[]>([]);
  const streamedRef = useRef('');
  const timerRef = useRef<number | null>(null);

  // Espelhos para callbacks assíncronos/eventos, que enxergam o último render.
  modelRef.current = model;
  connectedRef.current = connection.connected;
  prefsRef.current = prefs;

  const chosenPreset = presets.find((p) => p.id === chosenId) ?? null;

  // Provedor já configurado (lido do `config.get`): só ele tem lista buscável
  // em `provider.models`; preset ainda não configurado mantém o texto manual.
  const configuredNames = new Set<string>();
  if (configRef.current && typeof configRef.current === 'object') {
    const list = (configRef.current as Record<string, unknown>).providers;
    if (Array.isArray(list)) {
      for (const item of list) {
        if (item && typeof item === 'object') {
          const name = (item as Record<string, unknown>).name;
          if (typeof name === 'string' && name) configuredNames.add(name);
        }
      }
    }
  }
  const chosenIsConfigured = chosenId !== '' && configuredNames.has(chosenId);

  const stale = (generation: number) => generation !== generationRef.current;

  const play = (kind: string) => {
    const current = prefsRef.current;
    if (current.sounds) bridge.playSound(kind, current.volume);
  };

  const clearDemoTimer = () => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  };

  const goToStep = (next: number) => {
    setError('');
    setInfo('');
    setStep(next);
  };

  /** Erro do daemon com a ação que falhou, sem perder o passo atual. */
  const fail = (what: string, error: unknown) => {
    setBusy(false);
    setInfo('');
    setError(`Não foi possível ${what}: ${errText(error)}`);
    play('error');
  };

  const failDemo = (message: string, level: 'error' | 'info' = 'error') => {
    waitingRef.current = false;
    clearDemoTimer();
    earlyRef.current = [];
    sessionRef.current = null;
    runRef.current = null;
    setBusy(false);
    setCanCancel(false);
    setInfo('');
    if (level === 'error') {
      setError(message);
    } else {
      setInfo(message);
    }
  };

  // ---------------------------------------------------------- demonstração --

  const handleTerminal = (event: DemoEvent, payload: Record<string, unknown>) => {
    clearDemoTimer();
    if (event.kind === 'run.error') {
      const detail =
        typeof payload.error === 'string' && payload.error ? payload.error : 'erro desconhecido';
      failDemo(`Não foi possível obter a primeira resposta: ${detail}`);
      play('error');
      return;
    }
    // "cancelado" não é erro: volta como aviso de informação, no mesmo passo.
    if (event.kind === 'run.cancelled' || payload.status === 'cancelled') {
      failDemo('Demonstração cancelada. Você pode testar novamente.', 'info');
      return;
    }
    const payloadText = typeof payload.text === 'string' ? payload.text : '';
    const text = payloadText.trim() ? payloadText : streamedRef.current;
    waitingRef.current = false;
    earlyRef.current = [];
    sessionRef.current = null;
    runRef.current = null;
    if (!text.trim()) {
      failDemo('A demonstração terminou sem texto. Você pode testar novamente.');
      return;
    }
    setBusy(false);
    setCanCancel(false);
    streamedRef.current = text;
    setStreamed(text);
    setReply(text);
    goToStep(DONE);
  };

  const drainEarlyTerminal = () => {
    const runId = runRef.current;
    if (!runId) return;
    const index = earlyRef.current.findIndex((e) => payloadOf(e).run_id === runId);
    if (index < 0) return;
    const [event] = earlyRef.current.splice(index, 1);
    handleTerminal(event, payloadOf(event));
  };

  const processDemoEvent = (event: DemoEvent, opts?: { replay?: boolean }) => {
    if (!waitingRef.current) return;
    if (!sessionRef.current || event.session_id !== sessionRef.current) return;
    const payload = payloadOf(event);
    const runId = typeof payload.run_id === 'string' ? payload.run_id : null;
    switch (event.kind) {
      case 'run.started': {
        if (runId && !runRef.current) {
          runRef.current = runId;
          setCanCancel(connectedRef.current);
          drainEarlyTerminal();
        }
        return;
      }
      case 'text.delta': {
        if (runId && runRef.current && runId !== runRef.current) return;
        if (runId && !runRef.current) runRef.current = runId;
        // No replay (session.get) o texto já visto não é anexado de novo.
        if (opts?.replay) return;
        const text = typeof payload.text === 'string' ? payload.text : '';
        if (text) {
          streamedRef.current += text;
          setStreamed(streamedRef.current);
        }
        return;
      }
      case 'run.finished':
      case 'run.cancelled':
      case 'run.error': {
        if (!runRef.current || runId !== runRef.current) {
          if (earlyRef.current.length < 16) earlyRef.current.push(event);
          return;
        }
        handleTerminal(event, payload);
        return;
      }
      default:
        return;
    }
  };

  const eventHandlerRef = useRef((event: DemoEvent) => processDemoEvent(event));
  eventHandlerRef.current = (event: DemoEvent) => processDemoEvent(event);

  const scheduleDemoTimeout = (generation: number, attempt: number) => {
    clearDemoTimer();
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      if (stale(generation) || attempt !== attemptRef.current || !waitingRef.current) return;
      if (connectedRef.current && sessionRef.current) {
        void recoverDemo();
      } else {
        failDemo('Tempo esgotado. Uma nova tentativa usará outra conversa de demonstração.');
      }
    }, DEMO_TIMEOUT_MS);
  };

  const recoverDemo = async () => {
    const sessionId = sessionRef.current;
    if (!sessionId || !waitingRef.current) return;
    const generation = generationRef.current;
    const attempt = attemptRef.current;
    try {
      const result = await bridge.rpc<SessionGetResult>('session.get', {
        session_id: sessionId,
        after_event: 0,
      });
      if (stale(generation) || attempt !== attemptRef.current || !waitingRef.current) return;
      const events = Array.isArray(result?.events) ? result.events : [];
      for (const event of events) {
        processDemoEvent(event, { replay: true });
        if (!waitingRef.current) return;
      }
      const replayRunId =
        result?.run && typeof result.run.run_id === 'string' ? result.run.run_id : null;
      if (replayRunId && !runRef.current) {
        runRef.current = replayRunId;
        drainEarlyTerminal();
        if (!waitingRef.current) return;
      }
      if (runRef.current && replayRunId === runRef.current) {
        setCanCancel(result?.run?.status !== 'cancelling');
        setInfo('A execução continua. Aguarde ou solicite o cancelamento.');
        scheduleDemoTimeout(generation, attempt);
      } else {
        failDemo(
          'Não foi possível confirmar o resultado. Confira a conversa de demonstração ou faça um novo teste.',
        );
      }
    } catch (caught) {
      if (stale(generation) || attempt !== attemptRef.current) return;
      failDemo(`Não foi possível verificar a demonstração: ${errText(caught)}`);
    }
  };

  const sendFirst = async () => {
    if (busy || !connectedRef.current || step !== REPLY) return;
    const generation = generationRef.current;
    attemptRef.current += 1;
    const attempt = attemptRef.current;
    waitingRef.current = true;
    sessionRef.current = null;
    runRef.current = null;
    earlyRef.current = [];
    streamedRef.current = '';
    setStreamed('');
    setReply('');
    setError('');
    setBusy(true);
    setCanCancel(false);
    setInfo('Criando a conversa de demonstração…');
    scheduleDemoTimeout(generation, attempt);

    const stillCurrent = () =>
      !stale(generation) && attempt === attemptRef.current && waitingRef.current;

    try {
      const created = await bridge.rpc<{ id?: string }>('session.create', { title: DEMO_TITLE });
      if (!stillCurrent()) return;
      const sessionId = created?.id ?? '';
      if (!sessionId) {
        fail('criar a sessão', 'resposta inválida do daemon');
        waitingRef.current = false;
        clearDemoTimer();
        return;
      }
      sessionRef.current = sessionId;
      setInfo('Aguardando a resposta do modelo…');
      const sent = await bridge.rpc<{ run_id?: string }>('session.send', {
        session_id: sessionId,
        prompt: FIRST_PROMPT,
        request_id: `onboarding-${attempt}-${Date.now()}`,
      });
      if (!stillCurrent()) return;
      const runId = sent?.run_id;
      if (!runId) {
        failDemo(
          'O daemon não identificou a execução. Confira a conversa de demonstração antes de tentar novamente.',
        );
        return;
      }
      runRef.current = runId;
      setCanCancel(connectedRef.current);
      play('send');
      drainEarlyTerminal();
    } catch (caught) {
      if (!stillCurrent()) return;
      if (!sessionRef.current) {
        waitingRef.current = false;
        clearDemoTimer();
        fail('criar a sessão', caught);
      } else {
        failDemo(`Não foi possível confirmar a mensagem de teste: ${errText(caught)}`);
        play('error');
      }
    }
  };

  const cancelFirst = async () => {
    const sessionId = sessionRef.current;
    const runId = runRef.current;
    if (!sessionId || !runId || !canCancel || !connectedRef.current) return;
    const generation = generationRef.current;
    setCanCancel(false);
    setInfo('Cancelamento solicitado…');
    try {
      await bridge.rpc('session.cancel', { session_id: sessionId, run_id: runId });
      // O evento terminal (run.cancelled/run.finished) encerra a espera.
    } catch (caught) {
      if (stale(generation)) return;
      setError(`Não foi possível confirmar o cancelamento: ${errText(caught)}`);
      void recoverDemo();
    }
  };

  // ---------------------------------------------------------------- passos --

  const close = (finished: boolean) => {
    generationRef.current += 1;
    waitingRef.current = false;
    clearDemoTimer();
    sessionRef.current = null;
    runRef.current = null;
    earlyRef.current = [];
    setKeyValue('');
    setShowKey(false);
    setPrefs({ onboardingDone: true });
    navigate('chat');
    void finished;
  };
  const closeRef = useRef(close);
  closeRef.current = close;

  const fetchPresetsAndConfig = async () => {
    const generation = generationRef.current;
    setLoadingPresets(true);
    try {
      const list = await bridge.rpc<ProviderPreset[]>('provider.presets', {});
      if (stale(generation)) return;
      setPresets(Array.isArray(list) ? list : []);
    } catch (caught) {
      if (!stale(generation)) fail('listar os provedores', caught);
    } finally {
      if (!stale(generation)) setLoadingPresets(false);
    }
    try {
      const config = await bridge.rpc<unknown>('config.get', {});
      if (!stale(generation)) configRef.current = config;
    } catch {
      // Sem config.get o passo segue; a rota só vira a padrão com a lista lida.
    }
  };

  const upsertProvider = async (preset: ProviderPreset) => {
    setKeyValue('');
    setShowKey(false);
    setError('');
    setInfo('');
    setBusy(true);
    const generation = generationRef.current;
    try {
      await bridge.rpc('config.provider_upsert', {
        provider: buildProviderUpsert(preset, modelRef.current),
      });
      if (stale(generation)) return;
      const route = defaultRoute(configRef.current, preset.id, modelRef.current.trim());
      if (route) {
        try {
          await bridge.rpc('config.section_set', { section: 'routing', value: route });
          if (stale(generation)) return;
        } catch (caught) {
          if (stale(generation)) return;
          setBusy(false);
          goToStep(TEST);
          setError(`Provedor salvo, mas a rota padrão não mudou: ${errText(caught)}`);
          return;
        }
      }
      if (stale(generation)) return;
      setBusy(false);
      goToStep(TEST);
    } catch (caught) {
      if (!stale(generation)) fail('salvar o provedor', caught);
    }
  };

  const pickPreset = (preset: ProviderPreset) => {
    setChosenId(preset.id);
    setKeyConfigured(Boolean(preset.secret_configured));
    setTestOk(false);
    setTestDetail('');
    setTestFailed(false);
    setKeyValue('');
    setError('');
  };

  const next = () => {
    if (busy) return;
    if (step === DAEMON) {
      if (!connection.connected) return;
      goToStep(PROVIDER);
      void fetchPresetsAndConfig();
    } else if (step === PROVIDER) {
      if (!chosenPreset) return;
      if (!presetNeedsKey(chosenPreset)) {
        void upsertProvider(chosenPreset);
      } else {
        setKeyValue('');
        setShowKey(false);
        goToStep(KEY);
      }
    } else if (step === TEST) {
      if (!testOk) return;
      streamedRef.current = '';
      setStreamed('');
      setReply('');
      goToStep(REPLY);
    }
  };

  const back = () => {
    if (busy) return;
    setKeyValue('');
    setShowKey(false);
    if (step === TEST && chosenPreset && !presetNeedsKey(chosenPreset)) {
      goToStep(PROVIDER);
    } else if (step === REPLY) {
      setTestOk(false);
      setTestDetail('');
      setTestFailed(false);
      goToStep(TEST);
    } else if (step > DAEMON && step < DONE) {
      goToStep(step - 1);
    }
  };

  const saveKey = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !chosenPreset) return;
    const preset = chosenPreset;
    const { nextKeyValue, payload } = prepareSecretSubmit(keyValue, preset.secret_name ?? '');
    // O valor sai do estado já, antes do envio; nunca fica em variável de tela.
    setKeyValue(nextKeyValue);
    setShowKey(false);
    if (!payload) return;
    setError('');
    setBusy(true);
    const generation = generationRef.current;
    try {
      await bridge.rpc('secret.set', payload);
      if (stale(generation)) return;
      setKeyConfigured(true);
      setPresets((current) =>
        current.map((p) => (p.id === preset.id ? { ...p, secret_configured: true } : p)),
      );
      await upsertProvider(preset);
    } catch (caught) {
      if (stale(generation)) return;
      setKeyValue('');
      fail('guardar a chave', caught);
    }
  };

  const keepKey = () => {
    if (busy || !chosenPreset) return;
    setKeyValue('');
    setShowKey(false);
    void upsertProvider(chosenPreset);
  };

  const testConnection = async () => {
    if (busy || !chosenId) return;
    setError('');
    setTestOk(false);
    setTestFailed(false);
    setBusy(true);
    setInfo('Testando a conexão…');
    const generation = generationRef.current;
    try {
      const result = await bridge.rpc<ProviderTestResult>('provider.test', { name: chosenId });
      if (stale(generation)) return;
      setBusy(false);
      setInfo('');
      const detail = result?.detail ?? '';
      const latency = result?.latency_ms ?? 0;
      if (result?.ok) {
        setTestOk(true);
        setTestDetail(latency ? `${detail} (${latency} ms)` : detail);
      } else {
        setTestFailed(true);
        setError(
          `O teste falhou: ${detail}. Confira a chave e o modelo e tente de novo.`,
        );
        play('error');
      }
    } catch (caught) {
      if (stale(generation)) return;
      setTestFailed(true);
      fail('testar a conexão', caught);
    }
  };

  const startDaemon = async () => {
    if (busy) return;
    setError('');
    setBusy(true);
    setInfo('Iniciando o daemon…');
    const generation = generationRef.current;
    try {
      await bridge.startDaemon();
      if (stale(generation)) return;
      setBusy(false);
      setInfo('');
    } catch (caught) {
      if (!stale(generation)) fail('iniciar o daemon', caught);
    }
  };

  // ------------------------------------------------------------- efeitos --

  // Ao montar: lê config.get (decisão de abertura da casca + rota padrão) e
  // assina os eventos do daemon para o passo 4. Escape pula, como no antigo.
  useEffect(() => {
    const generation = generationRef.current;
    bridge
      .rpc<unknown>('config.get', {})
      .then((config) => {
        if (!stale(generation)) configRef.current = config;
      })
      .catch(() => undefined);

    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void bridge
      .listenEvents((event) => eventHandlerRef.current(event))
      .then((stop) => {
        if (cancelled) stop();
        else unlisten = stop;
      })
      .catch(() => undefined);

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') closeRef.current(false);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => {
      cancelled = true;
      generationRef.current += 1;
      waitingRef.current = false;
      clearDemoTimer();
      unlisten?.();
      window.removeEventListener('keydown', onKeyDown);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Foco vai para o título a cada mudança de passo (leitores de tela inclusos).
  useEffect(() => {
    titleRef.current?.focus({ preventScroll: true });
  }, [step]);

  // Queda/reconexão durante a demonstração: confere o resultado ao voltar.
  const prevConnectedRef = useRef(connection.connected);
  useEffect(() => {
    const wasConnected = prevConnectedRef.current;
    prevConnectedRef.current = connection.connected;
    if (wasConnected === connection.connected) return;
    if (!connection.connected) {
      if (waitingRef.current) {
        setCanCancel(false);
        setInfo('Conexão perdida. A resposta será verificada na reconexão.');
      }
    } else if (waitingRef.current && sessionRef.current) {
      void recoverDemo();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connection.connected]);

  // ------------------------------------------------------------------ UI --

  const subtitle =
    step === DAEMON
      ? 'O kAI roda num daemon local. A interface só conversa com ele.'
      : step === PROVIDER
        ? 'Escolha um provedor de modelos. Você pode adicionar outros depois em Provedores.'
        : step === KEY
          ? `Informe a chave de API de ${chosenId}. Ela vai direto ao Secret Service do sistema e não é mostrada de novo.`
          : step === TEST
            ? `Vamos ver se o daemon alcança ${chosenId}.`
            : step === REPLY
              ? 'Por fim, uma primeira conversa de verdade. Ela usa uma conversa de demonstração própria e fica salva em Sessões.'
              : null;

  const canContinue =
    !busy &&
    ((step === DAEMON && connection.connected) ||
      (step === PROVIDER && Boolean(chosenId)) ||
      (step === TEST && testOk));

  // O overlay cobre a casca: Tab fica dentro dele (como o foco capturado do antigo).
  const trapTab = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'Tab') return;
    const root = overlayRef.current;
    if (!root) return;
    const focusable = Array.from(
      root.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.offsetParent !== null || el === document.activeElement);
    if (focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  };

  return (
    <div
      className="ob-overlay"
      ref={overlayRef}
      role="dialog"
      aria-modal="true"
      aria-label="Configuração inicial"
      onKeyDown={trapTab}
    >
      <header className="ob-header">
        <span className="brand-mark" aria-hidden="true">
          kAI
        </span>
        <span className="ob-header-title">Configuração inicial</span>
        <span className="spacer" />
        <Button
          variant="ghost"
          onClick={() => close(false)}
          title={
            busy
              ? 'Fechar agora: a operação em andamento não continua nesta janela'
              : 'Fechar o assistente; dá para refazer nas Configurações'
          }
        >
          Pular
        </Button>
      </header>

      <div className="ob-shell">
        <ol className="ob-rail" aria-label="Progresso da configuração">
          {STEP_LABELS.map((label, index) => {
            const done = step > index;
            const current = step === index;
            return (
              <li
                key={label}
                className={`ob-rail-item${current ? ' ob-rail-item--current' : ''}${done ? ' ob-rail-item--done' : ''}`}
                aria-current={current ? 'step' : undefined}
              >
                <span className="ob-rail-num" aria-hidden="true">
                  {done ? <Check size={15} aria-hidden="true" /> : index}
                </span>
                <span className="ob-rail-label">{label}</span>
                <span className="ob-sr-only">
                  {done ? ' (feito)' : current ? ' (atual)' : ''}
                </span>
              </li>
            );
          })}
        </ol>

        <section key={step} className="ob-card ob-step" aria-labelledby="ob-title">
          <p className="ob-step-meta mono" aria-hidden="true">
            Passo {step} DE 5 · {STEP_LABELS[step]}
          </p>
          <h2 id="ob-title" ref={titleRef} tabIndex={-1} className="ob-title">
            {STEP_TITLES[step]}
          </h2>
          {subtitle ? <p className="ob-subtitle">{subtitle}</p> : null}

          {error ? <Banner level="error">{error}</Banner> : null}
          {info ? (
            <Banner level="info" spin={busy && info.endsWith('…')}>
              {info}
            </Banner>
          ) : null}

          {step === DAEMON ? (
            <div className="ob-step-body">
              <div className="ob-status-row">
                <span
                  className={`dot${connection.connected ? '' : ' dot--bad'}`}
                  aria-hidden="true"
                />
                <p className="ob-status-text" role="status">
                  {connection.connected
                    ? 'Daemon conectado.'
                    : `Daemon não encontrado.${connection.note ? ` ${connection.note}` : ''}`}
                </p>
              </div>
              {!connection.connected ? (
                <div className="ob-actions">
                  <Button onClick={() => void startDaemon()} disabled={busy}>
                    <Power size={16} aria-hidden="true" />
                    Iniciar o daemon
                  </Button>
                </div>
              ) : null}
              <div className="ob-actions">
                <Button onClick={() => navigate('assistant')}>
                  <Sparkles size={16} aria-hidden="true" />
                  Prefiro conversar com o assistente
                </Button>
              </div>
            </div>
          ) : null}

          {step === PROVIDER ? (
            <div className="ob-step-body">
              <PresetGrid
                presets={presets}
                chosenId={chosenId}
                onPick={pickPreset}
                disabled={busy || loadingPresets}
              />
              {loadingPresets ? <p className="muted">Carregando provedores…</p> : null}
              {!loadingPresets && presets.length === 0 && !error ? (
                <p className="muted">Nenhum provedor retornado pelo daemon.</p>
              ) : null}
              {chosenId && chosenId !== 'mock' ? (
                <Field
                  label="Modelo"
                  htmlFor="ob-model"
                  hint="Opcional; vira a rota padrão quando a atual está vazia ou só usa o mock."
                >
                  {chosenIsConfigured ? (
                    <ModelSelect
                      id="ob-model"
                      provider={chosenId}
                      value={model}
                      disabled={busy}
                      placeholder="ex.: gpt-4o-mini"
                      onChange={setModel}
                    />
                  ) : (
                    <Input
                      id="ob-model"
                      value={model}
                      onChange={(event) => setModel(event.target.value)}
                      placeholder="ex.: gpt-4o-mini"
                      autoComplete="off"
                      spellCheck={false}
                      disabled={busy}
                    />
                  )}
                </Field>
              ) : null}
            </div>
          ) : null}

          {step === KEY ? (
            <form className="ob-step-body" onSubmit={(event) => void saveKey(event)}>
              <div className="kv-rows">
                <div className="kv-row">
                  <b>Nome do segredo</b>
                  <code>{chosenPreset?.secret_name ?? ''}</code>
                </div>
                <div className="kv-row">
                  <b>Situação</b>
                  <span>{keyConfigured ? 'definido' : 'não definido'}</span>
                </div>
              </div>
              <Field label="Chave de API" htmlFor="ob-key">
                <div className="ob-key-row">
                  <Input
                    id="ob-key"
                    type={showKey ? 'text' : 'password'}
                    value={keyValue}
                    onChange={(event) => setKeyValue(event.target.value)}
                    placeholder="cole a chave aqui"
                    autoComplete="off"
                    spellCheck={false}
                    disabled={busy}
                  />
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={showKey ? 'Ocultar chave' : 'Mostrar chave'}
                    aria-pressed={showKey}
                    disabled={busy}
                    onClick={() => setShowKey((current) => !current)}
                  >
                    {showKey ? (
                      <EyeOff size={18} aria-hidden="true" />
                    ) : (
                      <Eye size={18} aria-hidden="true" />
                    )}
                  </Button>
                </div>
              </Field>
              <div className="ob-banner ob-banner--info" role="status">
                <ShieldCheck size={18} aria-hidden="true" />
                <span>
                  Aviso: o valor vai ao Secret Service do sistema e nunca volta para esta tela —
                  não fica no estado depois de salvo, em log nem em mensagem de erro.
                </span>
              </div>
              <div className="ob-actions">
                <Button type="submit" variant="primary" disabled={busy || !keyValue}>
                  <KeyRound size={16} aria-hidden="true" />
                  Salvar chave
                </Button>
                {keyConfigured ? (
                  <Button type="button" disabled={busy} onClick={keepKey}>
                    Usar a chave já guardada
                  </Button>
                ) : null}
              </div>
            </form>
          ) : null}

          {step === TEST ? (
            <div className="ob-step-body">
              <div className="ob-actions">
                <Button
                  variant={testOk ? 'default' : 'primary'}
                  disabled={busy}
                  onClick={() => void testConnection()}
                >
                  <Play size={16} aria-hidden="true" />
                  {testFailed ? 'Tentar de novo' : 'Testar conexão'}
                </Button>
              </div>
              {testOk ? (
                <Banner level="success">Conexão funcionando: {testDetail}</Banner>
              ) : null}
            </div>
          ) : null}

          {step === REPLY ? (
            <div className="ob-step-body">
              <div className="kv-rows">
                <div className="kv-row">
                  <b>Conversa</b>
                  <span>{DEMO_TITLE}</span>
                </div>
                <div className="kv-row">
                  <b>Mensagem</b>
                  <span>{FIRST_PROMPT}</span>
                </div>
              </div>
              <div className="ob-chat" aria-label="Conversa de demonstração">
                <div className="msg msg--user">
                  <span className="avatar avatar--user" aria-hidden="true">
                    Você
                  </span>
                  <div className="bubble bubble--user">{FIRST_PROMPT}</div>
                </div>
                <div className="msg">
                  <span className="avatar" aria-hidden="true">
                    IA
                  </span>
                  <div>
                    <div className="bubble bubble--plain ob-stream">
                      {streamed ? streamed : busy ? 'Aguardando a resposta do modelo…' : 'Nenhuma resposta ainda.'}
                      {busy ? <span className="ob-cursor" aria-hidden="true" /> : null}
                    </div>
                    <div className="msg-meta">{busy ? 'aguardando' : 'demonstração'}</div>
                  </div>
                </div>
              </div>
              <p className="muted ob-caption">
                {busy
                  ? 'Se a conexão cair, o resultado é conferido ao reconectar; não reenviamos sozinhos.'
                  : 'O envio cria a conversa, envia a mensagem e espera a resposta.'}
              </p>
              <div className="ob-actions">
                <Button
                  variant="primary"
                  disabled={busy || !connection.connected}
                  title={
                    connection.connected
                      ? 'Criar a demonstração e enviar'
                      : 'Sem conexão: inicie o daemon no primeiro passo'
                  }
                  onClick={() => void sendFirst()}
                >
                  <Send size={16} aria-hidden="true" />
                  Enviar mensagem de teste
                </Button>
                {busy ? (
                  <Button
                    variant="danger"
                    disabled={!canCancel}
                    title={canCancel ? 'Pedir o cancelamento desta demonstração' : 'Cancelamento já solicitado'}
                    onClick={() => void cancelFirst()}
                  >
                    <Square size={15} aria-hidden="true" />
                    Cancelar
                  </Button>
                ) : null}
              </div>
            </div>
          ) : null}

          {step === DONE ? (
            <div className="ob-step-body">
              <Banner level="success">Tudo pronto: o kAI respondeu.</Banner>
              <div className="ob-reply-wrap">
                <span className="label">Resposta</span>
                <div className="ob-reply">{reply}</div>
              </div>
              <p className="muted ob-caption">
                O provedor e a rota foram salvos. A conversa de demonstração continua em Sessões;
                Pular mantém o que já foi concluído.
              </p>
            </div>
          ) : null}

          <footer className="ob-footer">
            {step > DAEMON && step < DONE ? (
              <Button variant="ghost" disabled={busy} onClick={back}>
                Voltar
              </Button>
            ) : null}
            <span className="spacer" />
            {step === DONE ? (
              <Button variant="primary" onClick={() => close(true)}>
                <Check size={16} aria-hidden="true" />
                Concluir
              </Button>
            ) : step === DAEMON || step === PROVIDER || step === TEST ? (
              <Button variant="primary" disabled={!canContinue} onClick={next}>
                Continuar
              </Button>
            ) : null}
          </footer>
        </section>
      </div>
    </div>
  );
}
