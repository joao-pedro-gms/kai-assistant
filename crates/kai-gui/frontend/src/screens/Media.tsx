// Mídia: as 9 operações `media.*` do daemon, cada uma com o próprio
// formulário e o próprio resultado (ocupado, erro, texto, arquivo gerado).
// Entradas vêm do seletor do sistema (`local_pick_file`, via bridge) ou do
// caminho digitado; o resultado abre pelo aplicativo do sistema
// (`local.open_path`). Porte de `src/screens/media.rs` +
// `ui/screens/media.slint` da GUI antiga (Slint).
//
// Ao entrar, os modelos disponíveis são carregados (`media.models {}`) para
// sugerir no campo "modelo"; se a listagem falhar, ela só avisa — as
// operações que não dependem dela seguem funcionando.

import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { FolderOpen, Play } from 'lucide-react';
import {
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
  Tabs,
  Textarea,
  useLoadOnConnect,
} from '../components/ui';
import { openPath, pickFile, rpc } from '../lib/bridge';
import {
  buildMediaParams,
  emptyMediaResults,
  EMPTY_MEDIA_FORM,
  mediaOpDef,
  MEDIA_OPS,
  parseMediaModels,
  summarizeMediaResult,
  type MediaForm,
  type MediaModelRow,
  type MediaOpId,
  type MediaOpResult,
} from '../lib/media';
import { useApp } from '../lib/store';

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function Notice({
  level,
  children,
}: {
  level: 'error' | 'warn' | 'info';
  children: ReactNode;
}) {
  const border =
    level === 'error' ? 'var(--tomato)' : level === 'warn' ? 'var(--amber)' : 'var(--cobalt)';
  return (
    <div
      role={level === 'error' ? 'alert' : 'status'}
      style={{ border: `2px solid ${border}`, padding: '10px 12px', fontSize: 13, overflowWrap: 'anywhere' }}
    >
      {children}
    </div>
  );
}

function MonoBlock({ text, muted }: { text: string; muted?: boolean }) {
  return (
    <div
      className="mono"
      style={{
        border: '2px solid var(--line)',
        background: 'var(--paper)',
        padding: '10px 12px',
        fontSize: 12.5,
        whiteSpace: 'pre-wrap',
        overflowWrap: 'anywhere',
        color: muted ? 'var(--muted)' : undefined,
      }}
    >
      {text}
    </div>
  );
}

interface FileRowProps {
  id: string;
  label: string;
  buttonLabel: string;
  value: string;
  picking: boolean;
  onChange: (value: string) => void;
  onPick: () => void;
}

function FileRow({ id, label, buttonLabel, value, picking, onChange, onPick }: FileRowProps) {
  return (
    <div style={{ display: 'flex', gap: 12, alignItems: 'flex-end', flexWrap: 'wrap' }}>
      <div style={{ flex: '1 1 260px' }}>
        <Field label={label} htmlFor={id} hint="Caminho dentro do workspace — ou use o seletor.">
          <Input
            id={id}
            className="mono"
            value={value}
            onChange={(e) => onChange(e.target.value)}
            placeholder="/caminho/arquivo"
          />
        </Field>
      </div>
      <Button onClick={onPick} disabled={picking}>
        <FolderOpen size={16} aria-hidden="true" /> {picking ? 'Escolhendo…' : buttonLabel}
      </Button>
    </div>
  );
}

export function Media() {
  const { connection, toast } = useApp();
  const [op, setOp] = useState<MediaOpId>('image');
  const [form, setForm] = useState<MediaForm>(EMPTY_MEDIA_FORM);
  const [results, setResults] = useState<Record<MediaOpId, MediaOpResult>>(emptyMediaResults);
  const [modelRows, setModelRows] = useState<MediaModelRow[]>([]);
  const [modelsLoading, setModelsLoading] = useState(true);
  const [modelsError, setModelsError] = useState('');
  const [picking, setPicking] = useState<'' | 'image' | 'audio'>('');
  const [pickError, setPickError] = useState('');
  const [openError, setOpenError] = useState('');

  const def = mediaOpDef(op);
  const result = results[op];

  const setField = <K extends keyof MediaForm>(key: K, value: MediaForm[K]) => {
    setForm((current) => ({ ...current, [key]: value }));
  };

  const patchResult = (target: MediaOpId, patch: Partial<MediaOpResult>) => {
    setResults((prev) => ({ ...prev, [target]: { ...prev[target], ...patch } }));
  };

  // Modelos disponíveis ao entrar (sugestões para o campo "modelo"); ao
  // reconectar, relê. O contador descarta a resposta se uma leitura mais
  // nova começou ou se a tela saiu (o `cancelled` do efeito original).
  const modelsRequestRef = useRef(0);
  const loadModels = useCallback(async () => {
    const request = ++modelsRequestRef.current;
    setModelsLoading(true);
    try {
      const v = await rpc<unknown>('media.models', {});
      if (request !== modelsRequestRef.current) return;
      setModelRows(parseMediaModels(v));
      setModelsError('');
    } catch (e) {
      if (request !== modelsRequestRef.current) return;
      setModelsError(
        `Não foi possível listar os modelos agora (${errText(e)}). As operações seguem disponíveis com provedor/modelo manuais.`,
      );
    } finally {
      if (request === modelsRequestRef.current) setModelsLoading(false);
    }
  }, []);

  useLoadOnConnect(loadModels);

  useEffect(
    () => () => {
      modelsRequestRef.current += 1;
    },
    [],
  );

  const onPick = async (kind: 'image' | 'audio') => {
    if (picking) return;
    setPicking(kind);
    setPickError('');
    try {
      const res = await pickFile(connection.workspace ?? '', [kind]);
      const path =
        typeof res === 'object' && res !== null && 'path' in res
          ? String((res as { path?: unknown }).path ?? '')
          : '';
      if (path) {
        setField(kind === 'image' ? 'imagePath' : 'audioPath', path);
      }
    } catch (e) {
      // Cancelar o diálogo não é erro (o Rust devolve "cancelado").
      if (!errText(e).includes('cancelado')) {
        const msg = `Não foi possível escolher o arquivo: ${errText(e)}`;
        setPickError(msg);
        toast('error', msg);
      }
    } finally {
      setPicking('');
    }
  };

  const onOpen = async (file: string) => {
    setOpenError('');
    try {
      await openPath(file);
    } catch (e) {
      const msg = `Não foi possível abrir ${file}: ${errText(e)}`;
      setOpenError(msg);
      toast('error', msg);
    }
  };

  const onRun = async () => {
    if (result.busy) return;
    const built = buildMediaParams(op, form);
    if (!built.ok) {
      // Validação local: o erro fica no resultado da operação, sem chamada.
      patchResult(op, { busy: false, error: built.error });
      return;
    }
    // Mantém o resultado anterior legível enquanto a nova execução aguarda.
    patchResult(op, { busy: true, error: '' });
    const target = op;
    try {
      const v = await rpc<unknown>(def.method, built.params);
      setResults((prev) => ({
        ...prev,
        [target]: { ...summarizeMediaResult(target, v), busy: false, error: '' },
      }));
    } catch (e) {
      setResults((prev) => ({
        ...prev,
        [target]: { ...prev[target], busy: false, error: `A operação falhou: ${errText(e)}` },
      }));
    }
  };

  const hasResult =
    result.busy || result.error !== '' || result.text !== '' || result.file !== '' ||
    result.models.length > 0 || result.rerank.length > 0;

  return (
    <div className="page">
      <Panel title="Operação">
        <Tabs
          ariaLabel="Operação de mídia"
          className="tabs--grid"
          items={MEDIA_OPS.map((o) => ({ value: o.id, label: o.label }))}
          value={op}
          onChange={(value) => setOp(value as MediaOpId)}
        />
        <p className="screen-lead">{def.hint}</p>
      </Panel>

      <Panel title="Parâmetros" meta={def.label}>
        {!connection.connected ? (
          <Notice level="warn">
            Daemon desconectado — as operações ficam indisponíveis até a conexão voltar.{' '}
            {connection.note ?? ''}
          </Notice>
        ) : null}
        {modelsError ? <Notice level="warn">{modelsError}</Notice> : null}
        {modelsLoading ? (
          <p className="mono muted" style={{ margin: 0, fontSize: 12 }} role="status">
            Carregando modelos disponíveis…
          </p>
        ) : null}

        <details className="screen-details">
          <summary>Avançado</summary>
          <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap', marginTop: 10 }}>
          <div style={{ flex: '1 1 200px' }}>
            <Field label="Provedor (opcional)" htmlFor="media-provider" hint="Padrão do daemon quando vazio.">
              <Input
                id="media-provider"
                value={form.provider}
                onChange={(e) => setField('provider', e.target.value)}
                placeholder="padrão do daemon"
              />
            </Field>
          </div>
          <div style={{ flex: '1 1 200px' }}>
            <Field
              label="Modelo (opcional)"
              htmlFor="media-model"
              hint="Padrão da configuração quando vazio."
            >
              <Input
                id="media-model"
                list="media-model-suggestions"
                value={form.model}
                onChange={(e) => setField('model', e.target.value)}
                placeholder="padrão da configuração"
              />
              <datalist id="media-model-suggestions">
                {modelRows.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.name && m.name !== m.id ? m.name : m.id}
                  </option>
                ))}
              </datalist>
            </Field>
          </div>
          </div>
        </details>

        {op === 'image' ? (
          <div style={{ display: 'grid', gap: 12 }}>
            <Field label="Descrição da imagem" htmlFor="media-image-prompt">
              <Textarea
                id="media-image-prompt"
                rows={3}
                value={form.imagePrompt}
                onChange={(e) => setField('imagePrompt', e.target.value)}
                placeholder="Um farol ao entardecer, aquarela…"
              />
            </Field>
            <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
              <div style={{ flex: '1 1 160px' }}>
                <Field label="Proporção (opcional)" htmlFor="media-image-aspect">
                  <Input id="media-image-aspect" value={form.imageAspect} onChange={(e) => setField('imageAspect', e.target.value)} placeholder="1:1, 16:9…" />
                </Field>
              </div>
              <div style={{ flex: '1 1 160px' }}>
                <Field label="Quantidade (opcional)" htmlFor="media-image-n" hint="De 1 a 10.">
                  <Input id="media-image-n" inputMode="numeric" value={form.imageN} onChange={(e) => setField('imageN', e.target.value)} placeholder="1" />
                </Field>
              </div>
            </div>
            <Field label="Salvar imagem como (opcional)" htmlFor="media-image-out">
              <Input id="media-image-out" value={form.imageOut} onChange={(e) => setField('imageOut', e.target.value)} placeholder="generated.png" />
            </Field>
          </div>
        ) : null}

        {op === 'tts' ? (
          <div style={{ display: 'grid', gap: 12 }}>
            <Field label="Texto para falar" htmlFor="media-tts-text">
              <Textarea id="media-tts-text" rows={3} value={form.ttsText} onChange={(e) => setField('ttsText', e.target.value)} placeholder="Olá! Este é o kAI." />
            </Field>
            <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
              <div style={{ flex: '1 1 160px' }}>
                <Field label="Voz (opcional)" htmlFor="media-tts-voice">
                  <Input id="media-tts-voice" value={form.ttsVoice} onChange={(e) => setField('ttsVoice', e.target.value)} placeholder="padrão da configuração" />
                </Field>
              </div>
              <div style={{ flex: '1 1 160px' }}>
                <Field label="Formato (opcional)" htmlFor="media-tts-format">
                  <Input id="media-tts-format" value={form.ttsFormat} onChange={(e) => setField('ttsFormat', e.target.value)} placeholder="mp3" />
                </Field>
              </div>
            </div>
            <Field label="Salvar áudio como (opcional)" htmlFor="media-tts-out">
              <Input id="media-tts-out" value={form.ttsOut} onChange={(e) => setField('ttsOut', e.target.value)} placeholder="speech.mp3" />
            </Field>
          </div>
        ) : null}

        {op === 'transcribe' ? (
          <div style={{ display: 'grid', gap: 12 }}>
            <FileRow
              id="media-audio-path"
              label="Arquivo de áudio"
              buttonLabel="Escolher áudio"
              value={form.audioPath}
              picking={picking === 'audio'}
              onChange={(v) => setField('audioPath', v)}
              onPick={() => void onPick('audio')}
            />
            <Field label="Idioma (opcional)" htmlFor="media-language">
              <Input id="media-language" value={form.language} onChange={(e) => setField('language', e.target.value)} placeholder="pt, en…" />
            </Field>
          </div>
        ) : null}

        {op === 'listen' ? (
          <div style={{ display: 'grid', gap: 12 }}>
            <FileRow
              id="media-audio-path"
              label="Arquivo de áudio"
              buttonLabel="Escolher áudio"
              value={form.audioPath}
              picking={picking === 'audio'}
              onChange={(v) => setField('audioPath', v)}
              onPick={() => void onPick('audio')}
            />
            <Field label="Instrução sobre o áudio (opcional)" htmlFor="media-listen-prompt">
              <Input id="media-listen-prompt" value={form.listenPrompt} onChange={(e) => setField('listenPrompt', e.target.value)} placeholder="Transcreva e resuma este áudio." />
            </Field>
          </div>
        ) : null}

        {op === 'describe' ? (
          <div style={{ display: 'grid', gap: 12 }}>
            <FileRow
              id="media-image-path"
              label="Arquivo de imagem"
              buttonLabel="Escolher imagem"
              value={form.imagePath}
              picking={picking === 'image'}
              onChange={(v) => setField('imagePath', v)}
              onPick={() => void onPick('image')}
            />
            <Field label="Pergunta sobre a imagem (opcional)" htmlFor="media-describe-prompt">
              <Input id="media-describe-prompt" value={form.describePrompt} onChange={(e) => setField('describePrompt', e.target.value)} placeholder="Descreva esta imagem em detalhes…" />
            </Field>
          </div>
        ) : null}

        {op === 'embed' ? (
          <Field
            label="Textos (um por linha)"
            htmlFor="media-embed-texts"
            hint="Ao menos um texto. O resultado mostra contagem, dimensão e uma prévia."
          >
            <Textarea id="media-embed-texts" rows={4} value={form.embedTexts} onChange={(e) => setField('embedTexts', e.target.value)} placeholder={'primeiro texto\nsegundo texto'} />
          </Field>
        ) : null}

        {op === 'decide' ? (
          <div style={{ display: 'grid', gap: 12 }}>
            <Field label="Estado (texto ou JSON)" htmlFor="media-decide-state">
              <Textarea id="media-decide-state" rows={3} value={form.decideState} onChange={(e) => setField('decideState', e.target.value)} placeholder="O usuário pediu para…" />
            </Field>
            <Field
              label="Perguntas (JSON)"
              htmlFor="media-decide-questions"
              hint='Obrigatório. Ex.: [{"id": "urgente", "type": "boolean", "question": "…"}]'
            >
              <Textarea id="media-decide-questions" rows={4} className="mono" value={form.decideQuestions} onChange={(e) => setField('decideQuestions', e.target.value)} placeholder='[{"id": "urgente", "type": "boolean", "question": "…"}]' />
            </Field>
          </div>
        ) : null}

        {op === 'models' ? (
          <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
            <div style={{ flex: '1 1 200px' }}>
              <Field label="Modalidade (opcional)" htmlFor="media-models-modality">
                <Input id="media-models-modality" value={form.modelsModality} onChange={(e) => setField('modelsModality', e.target.value)} placeholder="image, audio, embeddings…" />
              </Field>
            </div>
            <div style={{ flex: '1 1 200px' }}>
              <Field label="Busca (opcional)" htmlFor="media-models-query">
                <Input id="media-models-query" value={form.modelsQuery} onChange={(e) => setField('modelsQuery', e.target.value)} placeholder="nome do modelo" />
              </Field>
            </div>
          </div>
        ) : null}

        {op === 'rerank' ? (
          <div style={{ display: 'grid', gap: 12 }}>
            <Field label="Consulta" htmlFor="media-rerank-query">
              <Input id="media-rerank-query" value={form.rerankQuery} onChange={(e) => setField('rerankQuery', e.target.value)} placeholder="o que você procura" />
            </Field>
            <Field label="Documentos (um por linha)" htmlFor="media-rerank-docs">
              <Textarea id="media-rerank-docs" rows={4} value={form.rerankDocs} onChange={(e) => setField('rerankDocs', e.target.value)} placeholder={'documento 1\ndocumento 2'} />
            </Field>
            <Field label="Quantos manter (opcional)" htmlFor="media-rerank-top">
              <Input id="media-rerank-top" inputMode="numeric" value={form.rerankTop} onChange={(e) => setField('rerankTop', e.target.value)} placeholder="5" />
            </Field>
          </div>
        ) : null}

        <p className="muted" style={{ margin: 0, fontSize: 12 }}>
          Só sai deste computador ao executar.
        </p>
        {picking ? (
          <p className="mono muted" style={{ margin: 0 }} role="status">
            Abrindo o seletor de arquivo de {picking}…
          </p>
        ) : null}
        {pickError ? <Notice level="error">{pickError}</Notice> : null}
        {openError ? <Notice level="error">{openError}</Notice> : null}

        <div style={{ display: 'flex', gap: 10, justifyContent: 'flex-end', alignItems: 'center' }}>
          {result.busy ? (
            <span className="mono muted" role="status">
              Executando…
            </span>
          ) : null}
          <Button
            variant="primary"
            onClick={() => void onRun()}
            disabled={result.busy || !connection.connected}
            title="Executar a operação escolhida (o pedido só sai deste computador ao executar)"
          >
            <Play size={16} aria-hidden="true" /> Executar
          </Button>
        </div>
      </Panel>

      {hasResult ? (
        <Panel title="Resultado" meta={def.label}>
          {result.error ? <Notice level="error">{result.error}</Notice> : null}
          {result.busy && (result.text || result.file || result.models.length > 0 || result.rerank.length > 0) ? (
            <Notice level="info">
              Aguardando a nova execução; o resultado abaixo é o da execução anterior.
            </Notice>
          ) : null}

          {result.file ? (
            <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
              <code className="mono" style={{ flex: '1 1 240px', overflowWrap: 'anywhere' }}>
                {result.file}
              </code>
              <Button size="sm" onClick={() => void onOpen(result.file)}>
                <FolderOpen size={15} aria-hidden="true" /> Abrir arquivo gerado
              </Button>
            </div>
          ) : null}

          {result.models.length > 0 ? (
            <Table caption={`Modelos (${result.models.length})`}>
              <TableHead>
                <TableRow>
                  <TableHeaderCell>Modelo</TableHeaderCell>
                  <TableHeaderCell>Entrada</TableHeaderCell>
                  <TableHeaderCell>Saída</TableHeaderCell>
                  <TableHeaderCell num>Contexto</TableHeaderCell>
                  <TableHeaderCell>Gratuito</TableHeaderCell>
                </TableRow>
              </TableHead>
              <TableBody>
                {result.models.map((m) => (
                  <TableRow key={m.id}>
                    <TableCell>
                      <strong>{m.id}</strong>
                      {m.name && m.name !== m.id ? (
                        <>
                          <br />
                          <span className="mono muted">{m.name}</span>
                        </>
                      ) : null}
                    </TableCell>
                    <TableCell>{m.input || '—'}</TableCell>
                    <TableCell>{m.output || '—'}</TableCell>
                    <TableCell num>
                      {m.context !== null ? new Intl.NumberFormat('pt-BR').format(m.context) : '—'}
                    </TableCell>
                    <TableCell>{m.free ? 'sim' : '—'}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          ) : null}

          {result.rerank.length > 0 ? (
            <Table caption={`Ranking (${result.rerank.length})`}>
              <TableHead>
                <TableRow>
                  <TableHeaderCell num>#</TableHeaderCell>
                  <TableHeaderCell num>Nota</TableHeaderCell>
                  <TableHeaderCell>Documento</TableHeaderCell>
                </TableRow>
              </TableHead>
              <TableBody>
                {result.rerank.map((row) => (
                  <TableRow key={`${row.index}-${row.score}`}>
                    <TableCell num>{row.index}</TableCell>
                    <TableCell num>{row.score.toFixed(4)}</TableCell>
                    <TableCell>{row.document}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          ) : null}

          {result.text ? <MonoBlock text={result.text} /> : null}
          {result.detail ? (
            <div style={{ display: 'grid', gap: 6 }}>
              <span className="label">Detalhes</span>
              <MonoBlock text={result.detail} muted />
            </div>
          ) : null}
          {result.busy && !result.text && !result.file && result.models.length === 0 && result.rerank.length === 0 ? (
            <p className="mono muted" style={{ margin: 0 }} role="status">
              Executando…
            </p>
          ) : null}
        </Panel>
      ) : null}
    </div>
  );
}
