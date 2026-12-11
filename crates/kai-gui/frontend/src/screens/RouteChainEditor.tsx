// Editor estruturado de uma cadeia de roteamento: lista ordenada de rotas
// provedor+modelo (a primeira é a principal; a ordem é o fallback), com
// subir/descer/remover por linha e o CTA "+ Adicionar rota" no fim. A
// serialização para o daemon vive em `routeChain.ts`.

import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react';
import { ModelSelect } from '../components/ModelSelect';
import { Button, IconButton, Select } from '../components/ui';
import type { RouteEntry } from './routeChain';

export interface RouteChainEditorProps {
  /** Prefixo dos ids (estável entre renders) e nome acessível do grupo. */
  idPrefix: string;
  /** Rótulo visível da cadeia ("Cadeia padrão", …). */
  title: string;
  entries: readonly RouteEntry[];
  onChange: (next: RouteEntry[]) => void;
  /** Nomes de provedor já carregados (`config.get`/`provider.list`). */
  providers: readonly string[];
  disabled?: boolean;
}

export function RouteChainEditor({
  idPrefix,
  title,
  entries,
  onChange,
  providers,
  disabled = false,
}: RouteChainEditorProps) {
  const update = (index: number, patch: Partial<RouteEntry>) => {
    onChange(entries.map((entry, i) => (i === index ? { ...entry, ...patch } : entry)));
  };

  const add = () => {
    onChange([...entries, { provider: providers[0] ?? '', model: '' }]);
  };

  const remove = (index: number) => {
    onChange(entries.filter((_, i) => i !== index));
  };

  const move = (index: number, direction: -1 | 1) => {
    const target = index + direction;
    if (target < 0 || target >= entries.length) return;
    const next = [...entries];
    [next[index], next[target]] = [next[target], next[index]];
    onChange(next);
  };

  return (
    <section className="route-chain-editor" aria-label={title}>
      <h3 className="label route-chain-title">{title}</h3>

      {entries.length === 0 ? (
        <p className="muted route-chain-empty">Nenhuma rota nesta cadeia.</p>
      ) : null}

      {entries.map((entry, index) => {
        const providerId = `${idPrefix}-${index}-provider`;
        const modelId = `${idPrefix}-${index}-model`;
        const currentProviderKnown =
          entry.provider !== '' && providers.includes(entry.provider);
        return (
          <div className="route-chain-row" key={`${idPrefix}-${index}`}>
            <span className="route-chain-pos mono" aria-hidden="true">
              {index + 1}
            </span>
            <span className="route-chain-provider">
              <label className="route-chain-sr" htmlFor={providerId}>
                Provedor da rota {index + 1} de {title}
              </label>
              <Select
                id={providerId}
                value={entry.provider}
                disabled={disabled}
                onChange={(event) => update(index, { provider: event.target.value })}
              >
                <option value="">Provedor…</option>
                {entry.provider && !currentProviderKnown ? (
                  <option value={entry.provider}>{entry.provider}</option>
                ) : null}
                {providers.map((name) => (
                  <option key={name} value={name}>
                    {name}
                  </option>
                ))}
              </Select>
            </span>
            <ModelSelect
              id={modelId}
              className="route-chain-model"
              label={`Modelo da rota ${index + 1} de ${title}`}
              hideLabel
              provider={entry.provider}
              value={entry.model}
              disabled={disabled}
              placeholder="nome do modelo"
              onChange={(next) => update(index, { model: next })}
            />
            <span className="route-chain-actions">
              <IconButton
                label={`Mover rota ${index + 1} para cima`}
                size="sm"
                disabled={disabled || index === 0}
                onClick={() => move(index, -1)}
              >
                <ArrowUp size={15} aria-hidden="true" />
              </IconButton>
              <IconButton
                label={`Mover rota ${index + 1} para baixo`}
                size="sm"
                disabled={disabled || index === entries.length - 1}
                onClick={() => move(index, 1)}
              >
                <ArrowDown size={15} aria-hidden="true" />
              </IconButton>
              <IconButton
                label={`Remover rota ${index + 1}`}
                size="sm"
                variant="ghost"
                disabled={disabled}
                onClick={() => remove(index)}
              >
                <Trash2 size={15} aria-hidden="true" />
              </IconButton>
            </span>
          </div>
        );
      })}

      {entries.length > 0 ? (
        <p className="muted route-chain-note">A primeira é a principal; a ordem é o fallback.</p>
      ) : null}

      <div className="route-chain-add">
        <Button size="sm" variant="ghost" disabled={disabled} onClick={add}>
          <Plus size={15} aria-hidden="true" />
          Adicionar rota
        </Button>
      </div>
    </section>
  );
}

export type { RouteEntry } from './routeChain';
