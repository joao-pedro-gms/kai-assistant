// Tela de memória: busca (`memory.search`, FTS5/BM25 ranqueando trechos) e
// reindexação (`memory.index`) das notas em Markdown do usuário. A memória
// só indexa os arquivos — a GUI nunca os reescreve; abrir um resultado usa
// o comando local `local_open_path` do processo Tauri.

import { useRef, useState, type KeyboardEvent } from 'react';
import { Brain, FolderOpen, RefreshCw, Search, TriangleAlert } from 'lucide-react';
import {
  Badge,
  Button,
  Card,
  EmptyState,
  Field,
  Input,
  Panel,
} from '../components/ui';
import * as bridge from '../lib/bridge';
import { useApp } from '../lib/store';
import {
  clampLimit,
  hitSummary,
  parseMemoryHits,
  MEMORY_LIMIT_DEFAULT,
  type MemoryHit,
} from '../lib/memoryLogic';
import './memory.css';

function errText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

interface IndexReply {
  chunks?: unknown;
  files?: unknown;
}

export function Memory() {
  const { prefs } = useApp();
  const [query, setQuery] = useState('');
  const [limitText, setLimitText] = useState(String(MEMORY_LIMIT_DEFAULT));
  const [hits, setHits] = useState<MemoryHit[]>([]);
  const [searched, setSearched] = useState(false);
  const [loading, setLoading] = useState(false);
  const [resultQuery, setResultQuery] = useState('');
  const [searchError, setSearchError] = useState('');
  const [indexing, setIndexing] = useState(false);
  const [indexNote, setIndexNote] = useState('');
  const [indexError, setIndexError] = useState('');
  const [openingPath, setOpeningPath] = useState('');
  const [openError, setOpenError] = useState('');

  const loadingRef = useRef(false);
  const indexingRef = useRef(false);
  const openingRef = useRef(false);
  const lastQueryRef = useRef('');
  // Limite atualizado a cada tecla: a recarga pós-reindexação lê daqui na
  // hora de executar, nunca do `limitText` capturado no closure do clique.
  const limitRef = useRef(String(MEMORY_LIMIT_DEFAULT));
  // Busca pedida durante um voo (em geral a recarga pós-reindexação):
  // enfileirada em vez de descartada. A última intenção vence e chamadas
  // repetidas coalescem numa só recarga.
  const pendingQueryRef = useRef<string | null>(null);

  const play = (kind: string) => {
    if (prefs.sounds) bridge.playSound(kind, prefs.volume);
  };

  // Executa uma busca assumindo que não há outra em voo. Ao terminar, roda
  // a recarga enfileirada durante o voo, se houver — com o limite mais
  // recente da ref, lido só agora. O pending é consumido antes de rodar,
  // então a recarga não se repete em loop nem duplica.
  const runSearch = async (rawQuery: string, rawLimit: string) => {
    const trimmed = rawQuery.trim();
    if (!trimmed) return;
    const limit = clampLimit(rawLimit);
    lastQueryRef.current = trimmed;
    loadingRef.current = true;
    setLoading(true);
    setSearchError('');
    try {
      const reply = await bridge.rpc<unknown>('memory.search', {
        query: trimmed,
        limit,
      });
      setHits(parseMemoryHits(reply));
      setResultQuery(trimmed);
      setSearched(true);
    } catch (error) {
      setSearchError(`Não foi possível buscar “${trimmed}”: ${errText(error)}`);
      play('error');
    } finally {
      loadingRef.current = false;
      setLoading(false);
      const pendingQuery = pendingQueryRef.current;
      pendingQueryRef.current = null;
      if (pendingQuery) {
        void runSearch(pendingQuery, limitRef.current);
      }
    }
  };

  const search = async (rawQuery: string, rawLimit: string) => {
    const trimmed = rawQuery.trim();
    if (!trimmed) return;
    if (loadingRef.current) {
      // Busca em voo: enfileira a intenção em vez de descartar. Quem está
      // em voo roda até o fim e o `finally` de `runSearch` executa isto
      // uma única vez, com o estado mais recente.
      pendingQueryRef.current = trimmed;
      return;
    }
    await runSearch(trimmed, rawLimit);
  };

  const reindex = async () => {
    if (indexingRef.current) return;
    indexingRef.current = true;
    setIndexing(true);
    setIndexError('');
    setIndexNote('');
    try {
      const reply = (await bridge.rpc<IndexReply>('memory.index', {})) ?? {};
      const chunks = typeof reply.chunks === 'number' ? reply.chunks : 0;
      const files = typeof reply.files === 'number' ? reply.files : 0;
      setIndexNote(`Memória reindexada: ${chunks} trechos de ${files} arquivos.`);
      // Recarrega a busca com a última consulta enviada, se houver. Se
      // houver busca em voo, `search` enfileira a recarga em vez de
      // descartá-la — o limite é relido da ref quando ela executa.
      if (lastQueryRef.current) {
        void search(lastQueryRef.current, limitRef.current);
      }
    } catch (error) {
      setIndexError(`Não foi possível reindexar a memória: ${errText(error)}`);
      play('error');
    } finally {
      indexingRef.current = false;
      setIndexing(false);
    }
  };

  const openHit = async (hit: MemoryHit) => {
    if (openingRef.current || !hit.path) return;
    openingRef.current = true;
    setOpeningPath(hit.path);
    setOpenError('');
    try {
      await bridge.openPath(hit.path);
    } catch (error) {
      setOpenError(`Não foi possível abrir ${hit.path}: ${errText(error)}`);
      play('error');
    } finally {
      openingRef.current = false;
      setOpeningPath('');
    }
  };

  const onQueryKey = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      void search(query, limitRef.current);
    }
  };

  const showInitialEmpty = !searched && !loading && !searchError;
  const showNoResults = searched && hits.length === 0 && !loading && !searchError;

  return (
    <div className="page memory-page">
      <Panel
        title="Memória"
        meta="busca local"
        action={
          <Button size="sm" onClick={() => void reindex()} disabled={indexing}>
            <RefreshCw size={15} aria-hidden="true" />
            {indexing ? 'Reindexando…' : 'Indexar'}
          </Button>
        }
      >
        <p className="screen-lead">Busca nas suas notas — os arquivos nunca são alterados.</p>
        <div className="memory-search-row">
          <div className="memory-query-field">
            <Field htmlFor="memory-query" label="Buscar na memória">
              <Input
                id="memory-query"
                placeholder="palavras ou uma pergunta"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                onKeyDown={onQueryKey}
              />
            </Field>
          </div>
          <div className="memory-limit-field">
            <Field htmlFor="memory-limit" label="Resultados" hint="1–50">
              <Input
                id="memory-limit"
                type="number"
                min={1}
                max={50}
                inputMode="numeric"
                value={limitText}
                onChange={(event) => {
                  limitRef.current = event.target.value;
                  setLimitText(event.target.value);
                }}
              />
            </Field>
          </div>
          <div className="memory-search-action">
            <Button variant="primary" onClick={() => void search(query, limitRef.current)} disabled={loading}>
              <Search size={16} aria-hidden="true" />
              {loading ? 'Buscando…' : 'Buscar'}
            </Button>
          </div>
        </div>

        <details className="screen-details">
          <summary>Como funciona</summary>
          <p>
            A memória só indexa os seus arquivos Markdown — nunca os reescreve. A busca ranqueia
            os trechos com FTS5/BM25 e, se configurado, semelhança semântica. Para adicionar ou
            remover notas, edite os arquivos e indexe de novo.
          </p>
        </details>

        {searched && resultQuery ? (
          <p className="muted memory-summary" role="status">
            {hitSummary(hits.length)} Consulta: “{resultQuery}”
          </p>
        ) : null}

        {loading ? (
          <p className="muted" role="status">
            Buscando “{lastQueryRef.current}”…
          </p>
        ) : null}
        {searchError ? (
          <div className="memory-banner memory-banner--error" role="alert">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>{searchError}</span>
          </div>
        ) : null}
        {indexing ? (
          <p className="muted" role="status">
            Reindexando memória…
          </p>
        ) : null}
        {indexError ? (
          <div className="memory-banner memory-banner--error" role="alert">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>{indexError}</span>
          </div>
        ) : null}
        {indexNote ? (
          <div className="memory-banner" role="status">
            <span>{indexNote}</span>
          </div>
        ) : null}
        {openingPath ? (
          <p className="muted" role="status">
            Abrindo <span className="mono">{openingPath}</span>…
          </p>
        ) : null}
        {openError ? (
          <div className="memory-banner memory-banner--error" role="alert">
            <TriangleAlert size={16} aria-hidden="true" />
            <span>{openError}</span>
          </div>
        ) : null}
      </Panel>

      {showInitialEmpty ? (
        <EmptyState
          icon={<Brain size={38} aria-hidden="true" />}
          title="Busque na memória"
          description="Digite acima e aperte Buscar — ou Enter."
        >
          <Button
            onClick={() => document.getElementById('memory-query')?.focus()}
          >
            Ir para a busca
          </Button>
        </EmptyState>
      ) : null}

      {showNoResults ? (
        <EmptyState
          icon={<Search size={38} aria-hidden="true" />}
          title="Nada encontrado"
          description={`A consulta “${resultQuery}” não retornou trechos. Tente outras palavras.`}
        >
          <Button onClick={() => void reindex()} disabled={indexing}>
            <RefreshCw size={15} aria-hidden="true" /> Indexar de novo
          </Button>
        </EmptyState>
      ) : null}

      {hits.length > 0 ? (
        <div className="memory-hits stagger">
          {hits.map((hit, index) => (
            <Card key={`${hit.path} ${hit.heading} ${hit.snippet} ${index}`} className="memory-hit">
              <div className="memory-hit-head">
                <span className="mono muted memory-origin">{hit.origin}</span>
                <span className="spacer" />
                <Badge>{hit.viaLabel}</Badge>
                <Button
                  size="sm"
                  onClick={() => void openHit(hit)}
                  disabled={openingPath !== '' || !hit.path}
                  aria-label={`Abrir arquivo do resultado ${index + 1}`}
                  title="Abrir o arquivo de origem"
                >
                  <FolderOpen size={15} aria-hidden="true" />
                  Abrir arquivo
                </Button>
              </div>
              <p className="memory-snippet">{hit.snippet}</p>
            </Card>
          ))}
        </div>
      ) : null}
    </div>
  );
}
