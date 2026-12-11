// Tela de tokens: estatísticas (`tokens.stats`), recuperação de original
// (`tokens.retrieve`), instalação do headroom externo e da skill ponytail e
// edição da seção `token_opt` (`config.section_set`; vale só depois de
// reiniciar o daemon). A lógica pura vive em `tokensLogic.ts`.

import { useCallback, useRef, useState, type FormEvent } from 'react';
import { Check, Coins, Download, Info, RefreshCw, Search, TriangleAlert } from 'lucide-react';
import {
  Badge,
  Button,
  Field,
  Input,
  Panel,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  useLoadOnConnect,
} from '../components/ui';
import * as bridge from '../lib/bridge';
import { dayTime } from '../lib/fmt';
import { count } from '../lib/fmt';
import { useApp } from '../lib/store';
import {
  buildTokenOptParams,
  errorMessage,
  headroomInstallNote,
  headroomLabel,
  optSaveNotice,
  parseRetrieved,
  parseTokenOpt,
  parseTokensStats,
  ponytailInstallNote,
  rtkGainLabel,
  rtkLabel,
  HEADROOM_OPTIONS,
  PONYTAIL_OPTIONS,
  RTK_OPTIONS,
  type RetrievedOriginal,
  type TokenOptForm,
  type TokensStats,
} from './tokensLogic';
import './tokens.css';

type BannerTone = 'error' | 'warn' | 'info' | 'ok';

function Banner({ text, tone = 'error' }: { text: string; tone?: BannerTone }) {
  if (!text) return null;
  const Icon = tone === 'ok' ? Check : tone === 'info' ? Info : TriangleAlert;
  const cls = tone === 'info' ? 'tokens-banner' : `tokens-banner tokens-banner--${tone}`;
  return (
    <div className={cls} role={tone === 'error' ? 'alert' : 'status'}>
      <Icon size={16} aria-hidden="true" />
      <span>{text}</span>
    </div>
  );
}

interface SegmentedProps {
  label: string;
  hint: string;
  options: readonly string[];
  value: string;
  onChange: (value: string) => void;
}

function Segmented({ label, hint, options, value, onChange }: SegmentedProps) {
  return (
    <div className="tokens-seg">
      <span className="label">{label}</span>
      <p className="muted tokens-seg-hint">{hint}</p>
      <div className="tokens-seg-row" role="group" aria-label={label}>
        {options.map((option) => (
          <Button
            key={option}
            size="sm"
            variant={value === option ? 'default' : 'ghost'}
            aria-pressed={value === option}
            aria-label={`${label}: ${option}`}
            onClick={() => onChange(option)}
          >
            {option}
          </Button>
        ))}
      </div>
    </div>
  );
}

function Metric({ label, value }: { label: string; value: string }) {
  return (
    <div className="tokens-metric">
      <span className="label muted">{label}</span>
      <span className="mono tokens-metric-value">{value}</span>
    </div>
  );
}

export function Tokens() {
  const { toast, prefs } = useApp();
  const [stats, setStats] = useState<TokensStats | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');

  const [optForm, setOptForm] = useState<TokenOptForm>(() => parseTokenOpt({}));
  const [loadedOpt, setLoadedOpt] = useState<TokenOptForm>(() => parseTokenOpt({}));
  const [optError, setOptError] = useState('');
  const [optNotice, setOptNotice] = useState('');
  const [optSaving, setOptSaving] = useState(false);
  const optDirtyRef = useRef(false);

  const [installing, setInstalling] = useState<'headroom' | 'ponytail' | null>(null);
  const [installNote, setInstallNote] = useState('');
  const [installError, setInstallError] = useState('');

  const [retrieveId, setRetrieveId] = useState('');
  const [retrieving, setRetrieving] = useState(false);
  const [retrieveError, setRetrieveError] = useState('');
  const [retrieved, setRetrieved] = useState<RetrievedOriginal | null>(null);

  const play = useCallback(
    (kind: string) => {
      if (prefs.sounds) bridge.playSound(kind, prefs.volume);
    },
    [prefs.sounds, prefs.volume],
  );

  const refreshStats = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const raw = await bridge.rpc('tokens.stats', {});
      setStats(parseTokensStats(raw));
    } catch (err) {
      setError(`Não foi possível carregar: ${errorMessage(err)}`);
      play('error');
    } finally {
      setLoading(false);
    }
  }, [play]);

  const refreshOpt = useCallback(
    async (force = false) => {
      try {
        const raw = await bridge.rpc('config.get', {});
        const section =
          typeof raw === 'object' && raw !== null
            ? (raw as Record<string, unknown>).token_opt
            : undefined;
        const parsed = parseTokenOpt(section);
        setLoadedOpt(parsed);
        if (force || !optDirtyRef.current) setOptForm(parsed);
      } catch (err) {
        setError(`Não foi possível carregar a configuração: ${errorMessage(err)}`);
        play('error');
      }
    },
    [play],
  );

  const refreshAll = useCallback(async () => {
    // Atualizar/reconexão nunca apaga rascunho não salvo: `refreshOpt()` sem
    // forçar mantém `optForm` sujo (mas atualiza `loadedOpt`) e o aviso
    // deixa claro que o rascunho foi mantido — mesmo tom do Settings.
    const hadDirtyOpt = optDirtyRef.current;
    await Promise.all([refreshStats(), refreshOpt()]);
    if (hadDirtyOpt) {
      setOptNotice(
        'Configuração recarregada. Suas alterações não salvas na compressão foram mantidas; salve-as ou descarte-as para voltar ao valor do daemon.',
      );
    }
  }, [refreshOpt, refreshStats]);

  useLoadOnConnect(refreshAll);

  const updateOpt = useCallback((patch: Partial<TokenOptForm>) => {
    optDirtyRef.current = true;
    setOptForm((current) => ({ ...current, ...patch }));
  }, []);

  const saveOpt = async (event: FormEvent) => {
    event.preventDefault();
    if (optSaving) return;
    const built = buildTokenOptParams(optForm);
    if (!built.ok) {
      setOptError(built.message);
      setOptNotice('');
      return;
    }
    setOptSaving(true);
    setOptError('');
    setOptNotice('');
    try {
      const out = await bridge.rpc('config.section_set', built.params);
      setOptNotice(optSaveNotice(out));
      toast('success', 'Configuração salva.');
      optDirtyRef.current = false;
      void refreshOpt(true);
    } catch (err) {
      setOptError(`O daemon recusou: ${errorMessage(err)}`);
      play('error');
    } finally {
      setOptSaving(false);
    }
  };

  const revertOpt = () => {
    optDirtyRef.current = false;
    setOptForm({ ...loadedOpt });
    setOptError('');
    setOptNotice('');
  };

  const install = async (what: 'headroom' | 'ponytail') => {
    if (installing) return;
    setInstalling(what);
    setInstallNote('');
    setInstallError('');
    try {
      const raw = await bridge.rpc(
        what === 'headroom' ? 'tokens.headroom_install' : 'tokens.ponytail_install',
        {},
      );
      setInstallNote(what === 'headroom' ? headroomInstallNote(raw) : ponytailInstallNote(raw));
      toast('success', what === 'headroom' ? 'Headroom instalado.' : 'Skill ponytail instalada.');
      void refreshStats();
    } catch (err) {
      setInstallError(`A instalação falhou: ${errorMessage(err)}`);
      play('error');
    } finally {
      setInstalling(null);
    }
  };

  const retrieve = async (event: FormEvent) => {
    event.preventDefault();
    if (retrieving) return;
    const id = retrieveId.trim();
    if (!id) {
      setRetrieveError('Informe o ID do original.');
      setRetrieved(null);
      return;
    }
    setRetrieving(true);
    setRetrieveError('');
    try {
      const raw = await bridge.rpc('tokens.retrieve', { id });
      setRetrieved(parseRetrieved(raw));
    } catch (err) {
      setRetrieved(null);
      setRetrieveError(`Não foi possível recuperar: ${errorMessage(err)}`);
      play('error');
    } finally {
      setRetrieving(false);
    }
  };

  const ready = stats !== null;
  const current = stats ?? parseTokensStats({});
  const metric = (formatted: string) => (ready ? formatted : loading ? '…' : 'indisponível');
  const savings = current.savings;
  const gainLabel = ready ? rtkGainLabel(current) : '';

  return (
    <div className="page">
      <div className="tokens-title-row">
        <div>
          <p className="screen-lead tokens-sub">Uso, economia e compressão de contexto.</p>
        </div>
        <div className="tokens-actions">
          <Button size="sm" variant="ghost" onClick={() => void refreshAll()} disabled={loading}>
            <RefreshCw size={15} aria-hidden="true" />
            Atualizar
          </Button>
        </div>
      </div>

      {error ? (
        <div className="tokens-banner tokens-banner--error" role="alert">
          <TriangleAlert size={16} aria-hidden="true" />
          <span>{error}</span>
          <span className="spacer" />
          <Button size="sm" onClick={() => void refreshAll()} disabled={loading}>
            Tentar de novo
          </Button>
        </div>
      ) : null}

      <div className="tokens-grid">
        <div className="tokens-col">
          <Panel title="Economia" meta="uso real">
            {loading && !ready ? (
              <p className="muted" role="status">
                Carregando métricas de tokens…
              </p>
            ) : null}
            {ready && savings.events === 0 ? (
              <p className="muted">Nenhuma compressão medida ainda.</p>
            ) : null}
            <div className="tokens-metrics stagger">
              <Metric label="Economizados" value={metric(count(savings.total_saved))} />
              <Metric label="Antes" value={metric(count(savings.total_before))} />
              <Metric label="Depois" value={metric(count(savings.total_after))} />
              <Metric label="Eventos" value={metric(String(savings.events))} />
            </div>
            <div className="kv-rows">
              <div className="kv-row">
                <b>Originais guardados</b>
                <span className="mono">{metric(String(savings.ccr_stored))}</span>
              </div>
              <div className="kv-row">
                <b>Ponytail</b>
                <span className="mono">{ready ? current.ponytail : metric('')}</span>
              </div>
              <div className="kv-row">
                <b>RTK</b>
                <span className="mono">{ready ? rtkLabel(current) : metric('')}</span>
              </div>
              {gainLabel ? (
                <div className="kv-row">
                  <b>Ganho do RTK</b>
                  <span className="mono">{gainLabel}</span>
                </div>
              ) : null}
              <div className="kv-row">
                <b>Headroom</b>
                <span className="mono">{ready ? headroomLabel(current) : metric('')}</span>
              </div>
            </div>
            {savings.by_kind.length > 0 ? (
              <Table caption="Por tipo">
                <TableHead>
                  <TableRow>
                    <TableHeaderCell>Tipo</TableHeaderCell>
                    <TableHeaderCell num>Economizados</TableHeaderCell>
                    <TableHeaderCell num>Eventos</TableHeaderCell>
                  </TableRow>
                </TableHead>
                <TableBody className="stagger">
                  {savings.by_kind.map((kind) => (
                    <TableRow key={kind.kind}>
                      <TableCell>
                        <Badge>{kind.kind}</Badge>
                      </TableCell>
                      <TableCell num>{`${count(kind.saved)} tokens`}</TableCell>
                      <TableCell num>{kind.events}</TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            ) : null}
          </Panel>

          <Panel title="Original guardado" meta="recuperação">
            <p className="muted">Informe o ID que aparece na conversa.</p>
            <form onSubmit={retrieve} noValidate>
              <Field label="ID do original" htmlFor="tokens-retrieve-id" error={retrieveError || undefined}>
                <Input
                  id="tokens-retrieve-id"
                  value={retrieveId}
                  placeholder="ex.: 3f9a…"
                  autoComplete="off"
                  onChange={(e) => setRetrieveId(e.target.value)}
                />
              </Field>
              <div className="tokens-form-actions">
                <Button type="submit" size="sm" disabled={retrieving}>
                  <Search size={14} aria-hidden="true" />
                  {retrieving ? 'Recuperando…' : 'Recuperar original'}
                </Button>
              </div>
            </form>
            <Banner text={retrieving ? 'Recuperando original…' : ''} tone="info" />
            {retrieved ? (
              <>
                <p className="mono muted" role="status">
                  {retrieved.id} · {retrieved.tool} · {dayTime(retrieved.ts)}
                </p>
                <pre className="mono tokens-original">{retrieved.original}</pre>
              </>
            ) : null}
          </Panel>

          <Panel title="Eventos recentes" meta="últimos eventos">
            {savings.recent.length === 0 ? (
              <p className="muted">Nenhuma compressão registrada ainda.</p>
            ) : (
              <Table caption="Recentes">
                <TableHead>
                  <TableRow>
                    <TableHeaderCell>Quando</TableHeaderCell>
                    <TableHeaderCell>Tipo</TableHeaderCell>
                    <TableHeaderCell>Detalhe</TableHeaderCell>
                    <TableHeaderCell num>Mudança</TableHeaderCell>
                  </TableRow>
                </TableHead>
                <TableBody className="stagger">
                  {savings.recent.map((row, index) => (
                    <TableRow key={`${row.ts}-${row.kind}-${index}`}>
                      <TableCell>{row.when}</TableCell>
                      <TableCell>
                        <Badge>{row.kind}</Badge>
                      </TableCell>
                      <TableCell>{row.detail}</TableCell>
                      <TableCell num>{row.change}</TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            )}
          </Panel>
        </div>

        <div className="tokens-col">
          <Panel title="Compressão" meta="compressão">
            <p className="muted" title="Gravada pelo daemon; só vale depois de reiniciar o daemon.">
              Vale depois de reiniciar o daemon.
            </p>
            <form onSubmit={saveOpt} noValidate>
              <Segmented
                label="Ponytail"
                hint="Pede ao modelo respostas e código mais enxutos."
                options={PONYTAIL_OPTIONS}
                value={optForm.ponytail}
                onChange={(ponytail) => updateOpt({ ponytail })}
              />
              <Segmented
                label="RTK"
                hint="Filtra a saída dos comandos do shell antes de ela ir ao modelo."
                options={RTK_OPTIONS}
                value={optForm.rtk}
                onChange={(rtk) => updateOpt({ rtk })}
              />
              <Field label="Binário do RTK" htmlFor="tokens-opt-rtk-binary">
                <Input
                  id="tokens-opt-rtk-binary"
                  value={optForm.rtk_binary}
                  placeholder="vazio = procurar no PATH"
                  autoComplete="off"
                  onChange={(e) => updateOpt({ rtk_binary: e.target.value })}
                />
              </Field>
              <Segmented
                label="Headroom"
                hint="Comprime resultados de ferramentas; o original continua recuperável."
                options={HEADROOM_OPTIONS}
                value={optForm.headroom}
                onChange={(headroom) => updateOpt({ headroom })}
              />
              <Field label="Python do headroom" htmlFor="tokens-opt-headroom-python">
                <Input
                  id="tokens-opt-headroom-python"
                  value={optForm.headroom_python}
                  placeholder="vazio = venv instalado pelo kAI"
                  autoComplete="off"
                  onChange={(e) => updateOpt({ headroom_python: e.target.value })}
                />
              </Field>
              <Field label="Modelo do headroom" htmlFor="tokens-opt-headroom-model">
                <Input
                  id="tokens-opt-headroom-model"
                  value={optForm.headroom_model}
                  placeholder="vazio = padrão"
                  autoComplete="off"
                  onChange={(e) => updateOpt({ headroom_model: e.target.value })}
                />
              </Field>
              <Field
                label="Mínimo de tokens do headroom"
                htmlFor="tokens-opt-headroom-min"
                hint="Vazio = padrão do daemon."
              >
                <Input
                  id="tokens-opt-headroom-min"
                  value={optForm.headroom_min_tokens}
                  placeholder="vazio = padrão"
                  inputMode="numeric"
                  autoComplete="off"
                  onChange={(e) => updateOpt({ headroom_min_tokens: e.target.value })}
                />
              </Field>
              <Banner text={optError} />
              <Banner text={optNotice} tone="warn" />
              <div className="tokens-form-actions">
                <Button
                  variant="ghost"
                  aria-label="Desfazer alterações da otimização"
                  onClick={revertOpt}
                  disabled={optSaving}
                >
                  Desfazer
                </Button>
                <Button type="submit" variant="primary" disabled={optSaving}>
                  <Check size={16} aria-hidden="true" />
                  {optSaving ? 'Salvando…' : 'Salvar compressão'}
                </Button>
              </div>
            </form>
          </Panel>

          <Panel title="Instalar" meta="opcional">
            <p className="muted">Nada é instalado antes do clique.</p>
            <Banner
              text={
                installing
                  ? `Instalando ${installing === 'headroom' ? 'headroom externo (venv Python)' : 'skill ponytail'}… (pode demorar)`
                  : ''
              }
              tone="info"
            />
            <div className="tokens-seg-row">
              <Button
                size="sm"
                disabled={installing !== null}
                aria-label="Instalar headroom externo"
                title="Instala o headroom externo no venv Python informado (ou no padrão do daemon); pode demorar"
                onClick={() => void install('headroom')}
              >
                <Download size={14} aria-hidden="true" />
                {installing === 'headroom' ? 'Instalando…' : 'Instalar headroom externo'}
              </Button>
              <Button
                size="sm"
                disabled={installing !== null}
                aria-label="Instalar skill ponytail"
                title="Grava ponytail.md na pasta de skills do daemon e reindexa a memória"
                onClick={() => void install('ponytail')}
              >
                <Download size={14} aria-hidden="true" />
                Instalar skill ponytail
              </Button>
            </div>
            <Banner text={installNote} tone="ok" />
            <Banner text={installError} />
          </Panel>

          <Panel title="Sobre a economia" meta="como funciona">
            <p className="muted">
              <Coins size={15} aria-hidden="true" /> Os originais comprimidos ficam guardados e
              podem ser recuperados pelo ID acima.
            </p>
          </Panel>
        </div>
      </div>
    </div>
  );
}
