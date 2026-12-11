// Tela de auditoria: últimos registros de `audit.list` (o daemon só aceita
// `limit`, mais recente primeiro). Filtro por texto e por tipo e a paginação
// acontecem aqui, sobre o que veio; selecionar uma linha abre o detalhe em
// JSON (o daemon nunca grava valores de segredo, e a tela não escreve nada).

import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  RefreshCw,
  ScrollText,
  TriangleAlert,
  X,
} from 'lucide-react';
import {
  Badge,
  Button,
  EmptyState,
  Field,
  Input,
  Panel,
  Select,
  useLoadOnConnect,
  type BadgeTone,
} from '../components/ui';
import * as bridge from '../lib/bridge';
import { dayTime } from '../lib/fmt';
import { useApp } from '../lib/store';
import {
  ALL_KINDS,
  auditRow,
  auditSummary,
  clampPage,
  distinctKinds,
  filterAudit,
  pageCount,
  pageSlice,
  parseAuditLimit,
  recordKind,
  type AuditRecord,
} from '../lib/auditLogic';
import './audit.css';

function errText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function kindTone(kind: string): BadgeTone {
  if (kind === 'deny' || kind === 'denied') return 'bad';
  if (kind === 'allow') return 'ok';
  if (kind === 'ask') return 'warn';
  return 'info';
}

export function Audit() {
  const { prefs, toast } = useApp();
  const [records, setRecords] = useState<AuditRecord[]>([]);
  const [limitText, setLimitText] = useState('200');
  const [loadedLimit, setLoadedLimit] = useState(200);
  const [query, setQuery] = useState('');
  const [kind, setKind] = useState(ALL_KINDS);
  const [page, setPage] = useState(0);
  const [selected, setSelected] = useState<number | null>(null);
  const [loading, setLoading] = useState(false);
  const [fetchError, setFetchError] = useState('');
  const [limitError, setLimitError] = useState('');

  const loadingRef = useRef(false);
  const kindRef = useRef(kind);
  kindRef.current = kind;

  const play = useCallback(
    (soundKind: string) => {
      if (prefs.sounds) bridge.playSound(soundKind, prefs.volume);
    },
    [prefs.sounds, prefs.volume],
  );

  const refresh = useCallback(async () => {
    if (loadingRef.current) return;
    const parsed = parseAuditLimit(limitText);
    if (!parsed.ok) {
      setLimitError(parsed.error);
      play('error');
      return;
    }
    setLimitError('');
    loadingRef.current = true;
    setLoading(true);
    setFetchError('');
    try {
      const reply = await bridge.rpc<unknown>('audit.list', { limit: parsed.limit });
      const all = Array.isArray(reply)
        ? (reply.filter(
            (item): item is AuditRecord =>
              !!item && typeof item === 'object' && !Array.isArray(item),
          ) as AuditRecord[])
        : [];
      setRecords(all);
      setLoadedLimit(parsed.limit);
      setPage(0);
      setSelected(null);
      // Mantém o tipo escolhido se ele ainda existir nos registros novos.
      const currentKind = kindRef.current;
      if (currentKind !== ALL_KINDS && !distinctKinds(all).includes(currentKind)) {
        setKind(ALL_KINDS);
      }
    } catch (error) {
      // Uma leitura que falhou não pode parecer auditoria vazia: esvazia de
      // propósito e avisa, para ninguém confundir o antigo com o atual.
      setRecords([]);
      setPage(0);
      setSelected(null);
      setFetchError(
        `Não foi possível ler a auditoria: ${errText(error)}. ` +
          'A lista exibida foi esvaziada para não confundir leitura antiga com falha atual; tente atualizar.',
      );
      play('error');
    } finally {
      loadingRef.current = false;
      setLoading(false);
    }
  }, [limitText, play]);

  // Na montagem e ao reconectar; o hook sempre chama a versão mais
  // recente de `refresh`, então a releitura usa o limite corrente.
  useLoadOnConnect(refresh);

  const kinds = useMemo(() => [ALL_KINDS, ...distinctKinds(records)], [records]);
  const filtered = useMemo(() => filterAudit(records, query, kind), [records, query, kind]);
  const pages = pageCount(filtered.length);
  const safePage = clampPage(page, filtered.length);
  const rows = pageSlice(filtered, safePage);
  const firstRowIndex = safePage * 50;

  const selectedRecord = selected !== null ? filtered[selected] : undefined;
  const detailJson = selectedRecord ? JSON.stringify(selectedRecord, null, 2) : '';
  const detailTitle = selectedRecord
    ? `${recordKind(selectedRecord)} · ${dayTime(typeof selectedRecord.ts === 'string' ? selectedRecord.ts : '')}`.toUpperCase()
    : '';

  const summary = fetchError
    ? 'Não carregado'
    : auditSummary(records.length, filtered.length, loadedLimit);

  const applyFilterChange = () => {
    setPage(0);
    setSelected(null);
  };

  const copyDetail = async () => {
    if (!detailJson) return;
    try {
      await navigator.clipboard.writeText(detailJson);
      toast('success', 'Detalhe copiado para a área de transferência.');
    } catch {
      toast('error', 'Não foi possível copiar o detalhe.');
    }
  };

  // Esc fecha o detalhe, como na GUI antiga.
  useEffect(() => {
    if (selected === null) return;
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') setSelected(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [selected]);

  const onRowKey = (event: KeyboardEvent<HTMLTableRowElement>, position: number) => {
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      setSelected(position);
    }
  };

  const noFilter = query.trim() === '' && kind === ALL_KINDS;

  return (
    <div className="page audit-page">
      <Panel
        title="Auditoria"
        meta={`${records.length} registro(s)`}
        action={
          <Button size="sm" variant="ghost" onClick={() => void refresh()} disabled={loading}>
            <RefreshCw size={15} aria-hidden="true" />
            Atualizar
          </Button>
        }
      >
        <p
          className="screen-lead audit-hint"
          title="Valores de segredo nunca são gravados; esta tela só lê."
        >
          O que o daemon decidiu e alterou.
        </p>

        <div className="audit-filters">
          <div className="audit-filter-grow">
            <Field htmlFor="audit-query" label="Filtrar por texto">
              <Input
                id="audit-query"
                placeholder="ator, ação, tipo ou detalhe"
                value={query}
                onChange={(event) => {
                  setQuery(event.target.value);
                  applyFilterChange();
                }}
              />
            </Field>
          </div>
          <Field htmlFor="audit-kind" label="Tipo">
            <Select
              id="audit-kind"
              value={kind}
              onChange={(event) => {
                setKind(event.target.value);
                applyFilterChange();
              }}
            >
              {kinds.map((option) => (
                <option key={option} value={option}>
                  {option}
                </option>
              ))}
            </Select>
          </Field>
          <Field
            htmlFor="audit-limit"
            label="Limite (1–1000)"
            error={limitError || undefined}
          >
            <Input
              id="audit-limit"
              inputMode="numeric"
              placeholder="200"
              value={limitText}
              aria-invalid={limitError ? true : undefined}
              onChange={(event) => {
                setLimitText(event.target.value);
                if (limitError) setLimitError('');
              }}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  void refresh();
                }
              }}
            />
          </Field>
        </div>

        {fetchError ? (
          <div className="audit-banner audit-banner--error" role="alert">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>{fetchError}</span>
            <span className="spacer" />
            <Button size="sm" onClick={() => void refresh()} disabled={loading}>
              Atualizar
            </Button>
          </div>
        ) : null}
        {loading ? (
          <p className="muted" role="status">
            Buscando registros…
          </p>
        ) : null}

        <div className="audit-list-head">
          <span className="muted audit-summary">{summary}</span>
          <span className="spacer" />
          {pages > 1 ? (
            <>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => setPage((current) => clampPage(current - 1, filtered.length))}
                disabled={safePage === 0}
              >
                <ChevronLeft size={15} aria-hidden="true" />
                Página anterior
              </Button>
              <span className="mono muted audit-page-label">
                Página {safePage + 1} de {pages}
              </span>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => setPage((current) => clampPage(current + 1, filtered.length))}
                disabled={safePage + 1 >= pages}
              >
                Próxima página
                <ChevronRight size={15} aria-hidden="true" />
              </Button>
            </>
          ) : null}
        </div>

        {selectedRecord ? (
          <section className="audit-detail" aria-label="Detalhe do registro">
            <div className="audit-detail-head">
              <h3 className="label audit-detail-title">{detailTitle}</h3>
              <span className="spacer" />
              <Button size="sm" onClick={() => void copyDetail()}>
                <Copy size={14} aria-hidden="true" />
                Copiar
              </Button>
              <Button size="sm" variant="ghost" onClick={() => setSelected(null)}>
                <X size={14} aria-hidden="true" />
                Fechar detalhe (Esc)
              </Button>
            </div>
            <pre className="audit-detail-json" aria-label="Detalhe em JSON">
              {detailJson}
            </pre>
          </section>
        ) : null}

        {!loading && !fetchError && filtered.length === 0 ? (
          <EmptyState
            icon={<ScrollText size={38} aria-hidden="true" />}
            title={noFilter ? 'Nenhum registro' : 'Nada corresponde ao filtro.'}
            description={
              noFilter
                ? 'Quando o daemon decidir ou alterar algo, o registro aparece aqui.'
                : undefined
            }
          >
            <Button size="sm" variant="ghost" onClick={() => void refresh()} disabled={loading}>
              <RefreshCw size={15} aria-hidden="true" /> Atualizar
            </Button>
          </EmptyState>
        ) : null}

        {rows.length > 0 ? (
          <div className="audit-table-wrap">
            <table className="data audit-table">
              <caption className="table-caption">Mais recentes primeiro.</caption>
              <thead>
                <tr>
                  <th scope="col">Data</th>
                  <th scope="col">Tipo</th>
                  <th scope="col">Ator / ferramenta</th>
                  <th scope="col">Resumo</th>
                </tr>
              </thead>
              <tbody className="stagger">
                {rows.map((record, offset) => {
                  const row = auditRow(record);
                  const position = firstRowIndex + offset;
                  const isSelected = selected === position;
                  return (
                    <tr
                      key={position}
                      className={isSelected ? 'row--selected audit-row' : 'audit-row'}
                      aria-selected={isSelected || undefined}
                      tabIndex={0}
                      onClick={() => setSelected(position)}
                      onKeyDown={(event) => onRowKey(event, position)}
                    >
                      <td className="num audit-nowrap">{row.tsLabel}</td>
                      <td>
                        <Badge tone={kindTone(row.kind)}>{row.kind || '—'}</Badge>
                      </td>
                      <td>
                        <span className="mono audit-actor">{row.actor}</span>
                        {row.tool ? (
                          <>
                            {' · '}
                            <span className="mono audit-tool">{row.tool}</span>
                          </>
                        ) : row.actionId ? (
                          <>
                            {' · '}
                            <span className="mono muted">{row.actionId}</span>
                          </>
                        ) : null}
                      </td>
                      <td className="audit-summary-cell">{row.summary}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : null}
      </Panel>
    </div>
  );
}
