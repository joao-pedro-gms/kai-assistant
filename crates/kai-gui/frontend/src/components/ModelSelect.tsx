// Seletor de modelo com busca: consulta `provider.models` ao trocar de
// provedor (cache em memória de 5 min por provedor|modalidade, resposta
// velha ignorada pelo id do pedido) e cai para o texto manual quando a
// lista não vem (erro, `source: "none"`, vazia ou provedor não configurado).
// As funções puras vivem em `modelSelectLogic.ts`.

import { useEffect, useRef, useState } from 'react';
import * as bridge from '../lib/bridge';
import { Input, Select } from './ui';
import {
  CUSTOM_MODEL_VALUE,
  MODEL_CACHE_TTL_MS,
  filterModels,
  hasUsableModels,
  isCacheFresh,
  modelCacheKey,
  modelOptionLabel,
  parseProviderModels,
  resolveSelectValue,
  type ProviderModelsResult,
} from './modelSelectLogic';
import './ModelSelect.css';

export {
  CUSTOM_MODEL_VALUE,
  MODEL_CACHE_TTL_MS,
  filterModels,
  formatContextLength,
  hasUsableModels,
  isCacheFresh,
  modelCacheKey,
  modelOptionLabel,
  parseProviderModels,
  resolveSelectValue,
  type ProviderModelInfo,
  type ProviderModelsResult,
  type ProviderModelsSource,
} from './modelSelectLogic';

export interface ModelSelectProps {
  id: string;
  /** Rótulo visível; omitido quando a tela já rotula com `Field`. */
  label?: string;
  /** Rótulo só para leitores de tela (linhas compactas do editor de rotas). */
  hideLabel?: boolean;
  provider: string;
  value: string;
  onChange: (next: string) => void;
  modality?: string;
  disabled?: boolean;
  hint?: string;
  /** Placeholder do campo manual. */
  placeholder?: string;
  /**`true` (padrão): sem lista, o campo vira texto livre. */
  allowManual?: boolean;
  /**
   * Limpa o valor uma única vez por provedor quando ele não está na lista
   * recém-buscada (uso da "Rota padrão", onde modelo de outro provedor não
   * pode sobrar). Não limpa quando a lista não veio (fallback manual).
   */
  clearIfMissing?: boolean;
  className?: string;
}

type LoadStatus = 'idle' | 'loading' | 'ready' | 'fallback';

interface CacheEntry {
  result: ProviderModelsResult;
  expiresAt: number;
}

// Cache do módulo: compartilhado entre seletores da mesma tela/sessão.
const modelCache = new Map<string, CacheEntry>();

/** Quantidade mínima de modelos para mostrar a caixinha de busca local. */
const SEARCH_THRESHOLD = 10;
/** Espera curta antes de buscar: provider digitado não dispara a cada tecla. */
const FETCH_DEBOUNCE_MS = 200;

export function ModelSelect({
  id,
  label,
  hideLabel = false,
  provider,
  value,
  onChange,
  modality,
  disabled = false,
  hint,
  placeholder = 'nome do modelo',
  allowManual = true,
  clearIfMissing = false,
  className = '',
}: ModelSelectProps) {
  const providerName = provider.trim();
  const [status, setStatus] = useState<LoadStatus>('idle');
  const [result, setResult] = useState<ProviderModelsResult | null>(null);
  const [warning, setWarning] = useState('');
  const [customOpen, setCustomOpen] = useState(false);
  const [query, setQuery] = useState('');
  const requestRef = useRef(0);
  const clearCheckedRef = useRef('');

  useEffect(() => {
    setCustomOpen(false);
    setQuery('');
    if (!providerName) {
      setResult(null);
      setWarning('');
      setStatus('idle');
      return;
    }
    const key = modelCacheKey(providerName, modality);
    const cached = modelCache.get(key);
    if (cached && isCacheFresh(cached.expiresAt, Date.now())) {
      setResult(cached.result);
      setWarning(cached.result.warning);
      setStatus(hasUsableModels(cached.result) ? 'ready' : 'fallback');
      return;
    }
    setStatus('loading');
    setResult(null);
    setWarning('');
    const requestId = ++requestRef.current;
    const timer = window.setTimeout(() => {
      const params: Record<string, string> = { name: providerName };
      if (modality?.trim()) params.modality = modality.trim();
      bridge
        .rpc<unknown>('provider.models', params)
        .then((raw) => {
          // Resposta velha (provider trocou no meio do caminho) é ignorada.
          if (requestRef.current !== requestId) return;
          const parsed = parseProviderModels(raw);
          if (!parsed) {
            setResult(null);
            setWarning('Não foi possível ler a lista de modelos; digite o nome manualmente.');
            setStatus('fallback');
            return;
          }
          modelCache.set(key, { result: parsed, expiresAt: Date.now() + MODEL_CACHE_TTL_MS });
          setResult(parsed);
          setWarning(parsed.warning);
          setStatus(hasUsableModels(parsed) ? 'ready' : 'fallback');
        })
        .catch(() => {
          if (requestRef.current !== requestId) return;
          setResult(null);
          setWarning('Não foi possível buscar os modelos; digite o nome manualmente.');
          setStatus('fallback');
        });
    }, FETCH_DEBOUNCE_MS);
    return () => {
      window.clearTimeout(timer);
      requestRef.current += 1;
    };
  }, [providerName, modality]);

  // Rota padrão: ao chegar a lista de um provedor novo, modelo que não está
  // nela é limpo — uma vez por provedor, para não brigar com o texto manual.
  useEffect(() => {
    if (!clearIfMissing || status !== 'ready' || !result) return;
    const checkKey = modelCacheKey(providerName, modality);
    if (clearCheckedRef.current === checkKey) return;
    clearCheckedRef.current = checkKey;
    const current = value.trim();
    if (current && !result.models.some((model) => model.id === current)) {
      onChange('');
    }
  }, [clearIfMissing, status, result, providerName, modality, value, onChange]);

  const models = status === 'ready' && result ? result.models : [];
  const shownModels = filterModels(models, query);
  const selectValue = resolveSelectValue(models, value);
  const isCustom = customOpen || selectValue === CUSTOM_MODEL_VALUE;
  const manualMode = status !== 'ready' && status !== 'loading';
  const fallbackNote =
    status === 'fallback'
      ? warning || 'Nenhuma lista de modelos disponível; digite o nome manualmente.'
      : status === 'ready' && warning
        ? warning
        : '';

  // Valor atual que não está na lista filtrada continua selecionável.
  const currentModel = models.find((model) => model.id === value.trim());
  const injectCurrent =
    value.trim() && !shownModels.some((model) => model.id === value.trim()) ? currentModel ?? null : null;

  const handleSelect = (next: string) => {
    if (next === CUSTOM_MODEL_VALUE) {
      setCustomOpen(true);
      return;
    }
    setCustomOpen(false);
    onChange(next);
  };

  const labelNode = label ? (
    <label className={hideLabel ? 'model-select-sr' : 'label'} htmlFor={id}>
      {label}
    </label>
  ) : null;
  // Sem `label`, quem nomeia o campo é o `<label htmlFor>` de fora (Field da
  // tela); com `label`, ele mesmo rotula — `aria-label` só no campo manual
  // secundário, que não tem `<label>` próprio.
  const accessibleLabel = label ?? 'Modelo';

  let note: { text: string; status: boolean } | null = null;
  if (status === 'loading') note = { text: 'buscando modelos…', status: true };
  else if (fallbackNote) note = { text: fallbackNote, status: true };
  else if (hint) note = { text: hint, status: false };

  return (
    <div className={`model-select ${className}`.trim()}>
      {labelNode}

      {status === 'ready' && models.length > SEARCH_THRESHOLD ? (
        <Input
          id={`${id}-search`}
          type="search"
          value={query}
          disabled={disabled}
          placeholder="Buscar modelo…"
          aria-label={`Buscar modelo${providerName ? ` em ${providerName}` : ''}`}
          autoComplete="off"
          onChange={(event) => setQuery(event.target.value)}
        />
      ) : null}

      {status === 'loading' ? (
        <Select id={id} disabled aria-busy="true" aria-label={label}>
          <option value="">Buscando modelos…</option>
        </Select>
      ) : manualMode ? (
        allowManual ? (
          <Input
            id={id}
            value={value}
            disabled={disabled}
            placeholder={placeholder}
            aria-label={label}
            aria-busy={false}
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => onChange(event.target.value)}
          />
        ) : (
          <Select id={id} disabled={disabled} aria-label={label}>
            <option value="">Sem lista de modelos disponíveis</option>
          </Select>
        )
      ) : (
        <>
          <Select
            id={id}
            value={isCustom ? CUSTOM_MODEL_VALUE : selectValue}
            disabled={disabled}
            aria-label={label}
            aria-busy={false}
            onChange={(event) => handleSelect(event.target.value)}
          >
            <option value="">Selecione o modelo…</option>
            {injectCurrent ? (
              <option key={`current-${injectCurrent.id}`} value={injectCurrent.id}>
                {modelOptionLabel(injectCurrent)}
              </option>
            ) : value.trim() && selectValue === CUSTOM_MODEL_VALUE ? (
              <option value={value.trim()}>{`${value.trim()} (valor atual)`}</option>
            ) : null}
            {shownModels.map((model) => (
              <option key={model.id} value={model.id}>
                {modelOptionLabel(model)}
              </option>
            ))}
            {shownModels.length === 0 ? (
              <option value="" disabled>
                Nenhum modelo encontrado
              </option>
            ) : null}
            {allowManual ? <option value={CUSTOM_MODEL_VALUE}>Outro modelo…</option> : null}
          </Select>
          {isCustom && allowManual ? (
            <Input
              id={`${id}-custom`}
              value={value}
              disabled={disabled}
              placeholder={placeholder}
              aria-label={`${accessibleLabel} personalizado`}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => onChange(event.target.value)}
            />
          ) : null}
        </>
      )}

      {note ? (
        <p className="model-select-note" role={note.status ? 'status' : undefined}>
          {note.text}
        </p>
      ) : null}
    </div>
  );
}
