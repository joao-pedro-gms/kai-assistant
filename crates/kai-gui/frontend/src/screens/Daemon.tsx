// Daemon e diagnóstico: estado (`daemon.status`), relatório
// (`daemon.doctor`), recarga da configuração (`daemon.reload`, em dois
// passos) e desligamento (`daemon.shutdown`, com confirmação explícita em
// dois passos — nada dispara sem confirmar). Desconectado, as ações são
// desabilitadas e a tela oferece iniciar o daemon localmente.
// Porte de `src/screens/daemon.rs` + `ui/screens/daemon.slint` (Slint).

import { useCallback, useEffect, useState, type ReactNode } from 'react';
import {
  CircleCheckBig,
  Copy,
  Info,
  Power,
  RefreshCw,
  Server,
  Stethoscope,
  TriangleAlert,
  XCircle,
} from 'lucide-react';
import { Badge, Button, Panel, type BadgeTone } from '../components/ui';
import { rpc, startDaemon } from '../lib/bridge';
import {
  armConfirm,
  cancelConfirm,
  CHECK_STATUS_LABEL,
  confirmGate,
  doctorChecks,
  IDLE_GATE,
  statusRows,
  stringList,
  type CheckStatus,
  type ConfirmGate,
  type DoctorCheck,
  type KvRow,
} from '../lib/daemon';
import { useApp } from '../lib/store';

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function Notice({
  level,
  children,
}: {
  level: 'error' | 'warn' | 'info' | 'success';
  children: ReactNode;
}) {
  const border =
    level === 'error'
      ? 'var(--tomato)'
      : level === 'warn'
        ? 'var(--amber)'
        : level === 'success'
          ? 'var(--success)'
          : 'var(--cobalt)';
  return (
    <div
      role={level === 'error' ? 'alert' : 'status'}
      style={{ border: `2px solid ${border}`, padding: '10px 12px', fontSize: 13, overflowWrap: 'anywhere' }}
    >
      {children}
    </div>
  );
}

const CHECK_ICON: Record<CheckStatus, typeof CircleCheckBig> = {
  ok: CircleCheckBig,
  warn: TriangleAlert,
  error: XCircle,
  info: Info,
};

const CHECK_TONE: Record<CheckStatus, BadgeTone> = {
  ok: 'ok',
  warn: 'warn',
  error: 'bad',
  info: 'info',
};

/* Rótulos de contador vindos de `statusRows` (ver lib/daemon) — a ficha do
   estado é exibida em dois grupos: processo e contadores. */
const COUNTER_KEYS = new Set([
  'Sessões',
  'Execuções',
  'Ações',
  'Aprovações pendentes',
  'Jobs ativos',
]);

function isCounterRow(row: KvRow): boolean {
  return COUNTER_KEYS.has(row.key) || row.key.startsWith('Contagem:');
}

function CheckRow({ check }: { check: DoctorCheck }) {
  const Icon = CHECK_ICON[check.status];
  const color =
    check.status === 'ok'
      ? 'var(--success)'
      : check.status === 'warn'
        ? 'var(--amber)'
        : check.status === 'error'
          ? 'var(--tomato)'
          : 'var(--cobalt)';
  return (
    <div
      style={{
        display: 'flex',
        gap: 10,
        alignItems: 'baseline',
        padding: '8px 2px',
        borderBottom: '1px solid var(--line)',
        flexWrap: 'wrap',
      }}
    >
      <Icon size={17} aria-hidden="true" style={{ color, flex: 'none', alignSelf: 'center' }} />
      <Badge tone={CHECK_TONE[check.status]}>{CHECK_STATUS_LABEL[check.status]}</Badge>
      <strong>{check.label}</strong>
      <span className="mono" style={{ fontSize: 12, overflowWrap: 'anywhere', flex: '1 1 200px' }}>
        {check.value}
      </span>
    </div>
  );
}

export function Daemon() {
  const { connection, demo, toast } = useApp();
  const connected = connection.connected;

  const [status, setStatus] = useState<KvRow[] | null>(null);
  const [statusLoading, setStatusLoading] = useState(false);
  const [checks, setChecks] = useState<DoctorCheck[] | null>(null);
  const [doctorError, setDoctorError] = useState('');
  const [doctorRaw, setDoctorRaw] = useState<unknown>(null);
  const [doctorLoading, setDoctorLoading] = useState(false);
  const [showJson, setShowJson] = useState(false);
  const [error, setError] = useState('');
  const [starting, setStarting] = useState(false);

  const [reloadGate, setReloadGate] = useState<ConfirmGate>(IDLE_GATE);
  const [reloading, setReloading] = useState(false);
  const [reloadNote, setReloadNote] = useState('');
  const [reloadWarnings, setReloadWarnings] = useState<string[]>([]);
  const [restartRequired, setRestartRequired] = useState<string[]>([]);

  const [shutdownGate, setShutdownGate] = useState<ConfirmGate>(IDLE_GATE);
  const [shutdownRequested, setShutdownRequested] = useState(false);
  const [shuttingDown, setShuttingDown] = useState(false);

  const refreshStatus = useCallback(async () => {
    setStatusLoading(true);
    setError('');
    try {
      const v = await rpc<unknown>('daemon.status', {});
      setStatus(statusRows(v));
    } catch (e) {
      setError(`Não foi possível ler o estado: ${errText(e)}`);
    } finally {
      setStatusLoading(false);
    }
  }, []);

  const runDoctor = useCallback(async () => {
    setDoctorLoading(true);
    setDoctorError('');
    try {
      const v = await rpc<unknown>('daemon.doctor', {});
      setChecks(doctorChecks(v));
      setDoctorRaw(v);
    } catch (e) {
      setDoctorError(`Não foi possível executar o diagnóstico: ${errText(e)}`);
    } finally {
      setDoctorLoading(false);
    }
  }, []);

  // Ao entrar (como na GUI antiga): estado + diagnóstico.
  useEffect(() => {
    if (!connected) return;
    void refreshStatus();
    void runDoctor();
  }, [connected, refreshStatus, runDoctor]);

  const copySocket = async () => {
    try {
      await navigator.clipboard.writeText(connection.socket);
      toast('success', 'Caminho do socket copiado.');
    } catch {
      toast('error', `Não foi possível copiar. O caminho está na tela: ${connection.socket}`);
    }
  };

  const onStart = async () => {
    setStarting(true);
    setError('');
    try {
      await startDaemon(connection.socket);
      toast('info', 'Daemon iniciado; aguardando a conexão…');
    } catch (e) {
      setError(`Não foi possível iniciar o daemon: ${errText(e)}`);
    } finally {
      setStarting(false);
    }
  };

  const doReload = async () => {
    setReloading(true);
    setError('');
    setReloadNote('');
    setReloadWarnings([]);
    setRestartRequired([]);
    try {
      const v = await rpc<Record<string, unknown>>('daemon.reload', {});
      const warnings = stringList(v, 'warnings');
      const restart = stringList(v, 'restart_required');
      setReloadWarnings(warnings);
      setRestartRequired(restart);
      setReloadNote(
        warnings.length === 0
          ? 'Configuração recarregada.'
          : `Configuração recarregada com ${warnings.length} aviso(s).`,
      );
      toast('success', 'Configuração recarregada.');
      void refreshStatus();
      void runDoctor();
    } catch (e) {
      setError(`Não foi possível recarregar a configuração: ${errText(e)}`);
    } finally {
      setReloading(false);
    }
  };

  const onConfirmReload = () => {
    const result = confirmGate(reloadGate);
    setReloadGate(result.gate);
    if (result.fire) void doReload();
  };

  const doShutdown = async () => {
    setShuttingDown(true);
    setError('');
    try {
      await rpc<unknown>('daemon.shutdown', {});
      // O comando foi aceito; o estado só muda quando a conexão cair.
      setShutdownRequested(true);
      toast('info', 'Desligamento solicitado ao daemon.');
    } catch (e) {
      setError(`Não foi possível desligar o daemon: ${errText(e)}`);
    } finally {
      setShuttingDown(false);
    }
  };

  const onConfirmShutdown = () => {
    // Sem o primeiro passo (armar), isto não chama o daemon — ver daemon.ts.
    const result = confirmGate(shutdownGate);
    setShutdownGate(result.gate);
    if (result.fire) void doShutdown();
  };

  const processRows = status ? status.filter((row) => !isCounterRow(row)) : [];
  const counterRows = status ? status.filter(isCounterRow) : [];
  // Um socket só: o da ficha, ou o conhecido da conexão quando ele falta.
  const processDisplay: KvRow[] = processRows.some((row) => row.key === 'Socket')
    ? processRows
    : [...processRows, { key: 'Socket', value: connection.socket }];

  return (
    <div className="page">
      {error ? <Notice level="error">{error}</Notice> : null}
      {!connected ? (
        <Notice level="warn">
          Daemon desconectado — diagnóstico, recarga e desligamento ficam desabilitados.
          {connection.note ? ` ${connection.note}` : ''}
        </Notice>
      ) : null}

      <Panel
        title="Estado"
        meta={connected ? 'ao vivo' : 'desconectado'}
        action={
          connected ? (
            <Button size="sm" onClick={() => void refreshStatus()} disabled={statusLoading}>
              <RefreshCw size={15} aria-hidden="true" /> Atualizar
            </Button>
          ) : undefined
        }
      >
        <div className="kv-rows">
          <div className="kv-row">
            <b>Estado</b>
            <span>
              <Badge tone={connected ? 'ok' : 'bad'}>
                {connected ? 'conectado' : 'desconectado'}
              </Badge>{' '}
              {demo ? <Badge tone="warn">modo demonstração</Badge> : null}
            </span>
          </div>
        </div>

        {!connected ? (
          <div style={{ display: 'grid', gap: 12, justifyItems: 'start' }}>
            <p className="mono muted" style={{ margin: 0, fontSize: 12 }}>
              Comando manual equivalente: <code>kai-daemon --socket {connection.socket}</code>
            </p>
            <Button variant="primary" onClick={() => void onStart()} disabled={starting}>
              <Power size={16} aria-hidden="true" /> {starting ? 'Iniciando…' : 'Iniciar o daemon'}
            </Button>
          </div>
        ) : statusLoading && status === null ? (
          <p className="mono muted" role="status" style={{ margin: 0 }}>
            Carregando estado do daemon…
          </p>
        ) : status ? (
          <div style={{ display: 'grid', gap: 12 }}>
            <div>
              <h3 className="label" style={{ margin: '0 0 6px' }}>
                Processo
              </h3>
              <div className="kv-rows">
                {processDisplay.map((row) => (
                  <div className="kv-row" key={row.key}>
                    <b>{row.key}</b>
                    {row.key === 'Socket' ? (
                      <span style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                        <code className="mono">{row.value}</code>
                        <Button size="sm" variant="ghost" onClick={() => void copySocket()} title="Copiar caminho do socket">
                          <Copy size={15} aria-hidden="true" /> Copiar caminho
                        </Button>
                      </span>
                    ) : (
                      <span className="mono" style={{ whiteSpace: 'pre-line' }}>
                        {row.value}
                      </span>
                    )}
                  </div>
                ))}
              </div>
            </div>
            {counterRows.length > 0 ? (
              <div>
                <h3 className="label" style={{ margin: '0 0 6px' }}>
                  Contadores
                </h3>
                <div className="kv-rows">
                  {counterRows.map((row) => (
                    <div className="kv-row" key={row.key}>
                      <b>{row.key}</b>
                      <span className="mono" style={{ whiteSpace: 'pre-line' }}>
                        {row.value}
                      </span>
                    </div>
                  ))}
                </div>
              </div>
            ) : null}
          </div>
        ) : null}
      </Panel>

      <Panel
        title="Diagnóstico"
        meta="verificações"
        action={
          <Button size="sm" variant="primary" onClick={() => void runDoctor()} disabled={doctorLoading || !connected}>
            <Stethoscope size={15} aria-hidden="true" /> {doctorLoading ? 'Verificando…' : 'Executar diagnóstico'}
          </Button>
        }
      >
        {doctorError ? <Notice level="error">{doctorError}</Notice> : null}
        {doctorLoading && checks === null ? (
          <p className="mono muted" role="status" style={{ margin: 0 }}>
            Verificando instalação, socket, permissões e provedores…
          </p>
        ) : checks && checks.length > 0 ? (
          <div>
            {checks.map((check, i) => (
              <CheckRow key={`${check.label}-${i}`} check={check} />
            ))}
          </div>
        ) : connected && !doctorError ? (
          <p className="muted" style={{ margin: 0 }}>
            Nenhuma checagem ainda — execute o diagnóstico.
          </p>
        ) : connected ? null : (
          <p className="muted" style={{ margin: 0 }}>
            Indisponível sem conexão com o daemon.
          </p>
        )}
        {doctorRaw !== null && doctorRaw !== undefined ? (
          <div style={{ display: 'grid', gap: 8 }}>
            <div>
              <Button size="sm" variant="ghost" onClick={() => setShowJson((v) => !v)}>
                {showJson ? 'Ocultar JSON completo' : 'Mostrar JSON completo'}
              </Button>
            </div>
            {showJson ? (
              <pre
                className="mono"
                style={{
                  margin: 0,
                  border: '2px solid var(--line)',
                  background: 'var(--paper)',
                  padding: 12,
                  fontSize: 11.5,
                  overflow: 'auto',
                  maxHeight: 320,
                  whiteSpace: 'pre',
                }}
              >
                {JSON.stringify(doctorRaw, null, 2)}
              </pre>
            ) : null}
          </div>
        ) : null}
      </Panel>

      <Panel title="Configuração" meta="aplicar config">
        <p className="soft" style={{ margin: 0, fontSize: 13 }}>
          Relê o arquivo e aplica o que dá sem reiniciar.
        </p>
        {reloadNote ? <Notice level="success">{reloadNote}</Notice> : null}
        {reloadWarnings.map((w, i) => (
          <Notice level="warn" key={`rw-${i}`}>
            {w}
          </Notice>
        ))}
        {restartRequired.length > 0 ? (
          <div style={{ display: 'grid', gap: 6 }}>
            <Notice level="warn">Exige reiniciar o daemon para valer:</Notice>
            <ul style={{ margin: 0, paddingLeft: 20 }}>
              {restartRequired.map((item, i) => (
                <li key={`rr-${i}`} className="mono" style={{ fontSize: 12.5 }}>
                  {item}
                </li>
              ))}
            </ul>
          </div>
        ) : null}
        {reloading ? (
          <p className="mono muted" role="status" style={{ margin: 0 }}>
            Recarregando; a confirmação só aparece depois da resposta do daemon.
          </p>
        ) : reloadGate !== 'confirming' ? (
          <div>
            <Button onClick={() => setReloadGate(armConfirm())} disabled={!connected}>
              <RefreshCw size={16} aria-hidden="true" /> Recarregar configuração
            </Button>
          </div>
        ) : (
          <div style={{ display: 'grid', gap: 10 }}>
            <Notice level="warn">
              Recarregar a configuração agora? O daemon relê o arquivo e aplica o que
              não exige reinício.
            </Notice>
            <div style={{ display: 'flex', gap: 8 }}>
              <Button variant="ghost" onClick={() => setReloadGate(cancelConfirm())}>
                Cancelar
              </Button>
              <Button variant="primary" onClick={onConfirmReload} disabled={!connected}>
                <RefreshCw size={16} aria-hidden="true" /> Confirmar recarga
              </Button>
            </div>
          </div>
        )}
      </Panel>

      <Panel title="Desligar" meta="confirmar">
        <p className="soft" style={{ margin: 0, fontSize: 13 }}>
          Encerra o daemon e interrompe execuções em andamento.
        </p>
        {shutdownRequested && shutdownGate !== 'confirming' ? (
          <Notice level="info">
            Desligamento solicitado. O estado só muda quando a conexão cair; use
            “Iniciar o daemon” para voltar.
          </Notice>
        ) : null}
        {shutdownGate !== 'confirming' ? (
          <div>
            <Button
              variant="danger"
              disabled={!connected || shutdownRequested || shuttingDown}
              onClick={() => setShutdownGate(armConfirm())}
            >
              <Power size={16} aria-hidden="true" /> Desligar o daemon
            </Button>
          </div>
        ) : (
          <div style={{ display: 'grid', gap: 10 }}>
            <Notice level="warn">
              Tem certeza? O daemon será encerrado agora, as execuções em andamento
              serão interrompidas e esta interface desconecta.
            </Notice>
            <div style={{ display: 'flex', gap: 8 }}>
              <Button variant="ghost" onClick={() => setShutdownGate(cancelConfirm())} disabled={shuttingDown}>
                Cancelar
              </Button>
              <Button variant="danger" onClick={onConfirmShutdown} disabled={!connected || shuttingDown}>
                <Power size={16} aria-hidden="true" />
                {shuttingDown ? 'Desligando…' : 'Confirmar desligamento'}
              </Button>
            </div>
          </div>
        )}
        {!connected && shutdownGate !== 'confirming' ? (
          <p className="muted" style={{ margin: 0, fontSize: 12 }}>
            <Server size={13} aria-hidden="true" /> Sem conexão, não há o que desligar por aqui.
          </p>
        ) : null}
      </Panel>
    </div>
  );
}
