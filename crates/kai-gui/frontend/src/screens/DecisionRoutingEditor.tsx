// Editor do roteamento por modelo de decisão (routing.decision). O modelo
// escolhe uma rota nomeada e um esforço de raciocínio; as rotas apontam para
// cadeias provedor/modelo que o daemon aplica no turno.
import { Plus, Trash2 } from 'lucide-react';
import { ModelSelect } from '../components/ModelSelect';
import { Badge, Button, Checkbox, Field, IconButton, Input, Select, Textarea } from '../components/ui';
import { RouteChainEditor } from './RouteChainEditor';
import {
  REASONING_EFFORT_OPTIONS,
  type DecisionDraft,
  type DecisionRouteDraft,
} from './decisionLogic';

export interface DecisionRoutingEditorProps {
  draft: DecisionDraft;
  onChange: (next: DecisionDraft) => void;
  providers: readonly string[];
  disabled?: boolean;
}

function toggleEffort(draft: DecisionDraft, effort: string, checked: boolean): DecisionDraft {
  const efforts = checked
    ? [...draft.efforts, effort]
    : draft.efforts.filter((value) => value !== effort);
  const defaultEffort =
    !checked && draft.defaultEffort === effort ? (efforts[0] ?? '') : draft.defaultEffort;
  return { ...draft, efforts, defaultEffort };
}

export function DecisionRoutingEditor({
  draft,
  onChange,
  providers,
  disabled = false,
}: DecisionRoutingEditorProps) {
  const update = (patch: Partial<DecisionDraft>) => onChange({ ...draft, ...patch });
  const updateRoute = (index: number, patch: Partial<DecisionRouteDraft>) => {
    onChange({
      ...draft,
      routes: draft.routes.map((route, i) => (i === index ? { ...route, ...patch } : route)),
    });
  };
  const removeRoute = (index: number) => {
    const routes = draft.routes.filter((_, i) => i !== index);
    const fallbackRoute = routes.some((route) => route.name === draft.fallbackRoute)
      ? draft.fallbackRoute
      : '';
    onChange({ ...draft, routes, fallbackRoute });
  };
  const addRoute = () => {
    onChange({
      ...draft,
      routes: [
        ...draft.routes,
        { name: '', description: '', effort: '', guards: {}, chain: [] },
      ],
    });
  };

  const enabled = draft.enabled;
  const effortChoices = draft.efforts;

  return (
    <section className="decision-editor" aria-label="Modelo de decisão">
      <div className="decision-head">
        <Checkbox
          id="decision-enabled"
          label="Usar modelo de decisão"
          checked={enabled}
          disabled={disabled}
          onChange={(event) => update({ enabled: event.target.checked })}
        />
        <Badge tone="info">OpenRouter Decisions</Badge>
      </div>
      <p className="muted tools-caption">
        O modelo escolhe uma rota pela descrição e, quando configurado, o esforço de
        raciocínio. Falha, baixa confiança ou resposta inválida voltam para as regras.
      </p>

      {!enabled ? (
        <p className="muted tools-caption">
          Desligado: vale só o roteamento determinístico. Ligue para deixar o modelo escolher
          rota e esforço.
        </p>
      ) : (
        <>
          <div className="decision-grid">
            <Field htmlFor="decision-provider" label="Provedor do classificador">
              <Select
                id="decision-provider"
                value={draft.provider}
                disabled={disabled}
                onChange={(event) => update({ provider: event.target.value })}
              >
                <option value="">automático (quem implementa decisions)</option>
                {draft.provider && !providers.includes(draft.provider) ? (
                  <option value={draft.provider}>{draft.provider}</option>
                ) : null}
                {providers.map((provider) => (
                  <option key={provider} value={provider}>
                    {provider}
                  </option>
                ))}
              </Select>
            </Field>
            <ModelSelect
              id="decision-model"
              label="Modelo de decisão"
              provider={draft.provider}
              value={draft.model}
              disabled={disabled}
              modality="decisions"
              placeholder="ex.: typesafe/jev-1.13"
              onChange={(model) => update({ model })}
            />
            <Field
              htmlFor="decision-confidence"
              label="Confiança mínima"
              hint="Abaixo disso, volta para as regras."
            >
              <Input
                id="decision-confidence"
                type="number"
                min="0"
                max="1"
                step="0.05"
                value={draft.minConfidence}
                disabled={disabled}
                onChange={(event) => update({ minConfidence: event.target.value })}
              />
            </Field>
            <Field htmlFor="decision-cache" label="Cache (segundos)">
              <Input
                id="decision-cache"
                type="number"
                min="0"
                max="86400"
                step="1"
                value={draft.cacheSecs}
                disabled={disabled}
                onChange={(event) => update({ cacheSecs: event.target.value })}
              />
            </Field>
          </div>

          <Field htmlFor="decision-instructions" label="Instruções de rota">
            <Textarea
              id="decision-instructions"
              rows={3}
              value={draft.instructions}
              disabled={disabled}
              placeholder="Ex.: prefira coding para código, deep para raciocínio longo e chat para o resto."
              onChange={(event) => update({ instructions: event.target.value })}
            />
          </Field>

          <fieldset className="decision-efforts" disabled={disabled}>
            <legend className="label">Esforços oferecidos ao modelo</legend>
            <div className="decision-efforts-grid">
              {REASONING_EFFORT_OPTIONS.map((option) => (
                <Checkbox
                  key={option.value}
                  id={`decision-effort-${option.value}`}
                  label={option.label}
                  checked={draft.efforts.includes(option.value)}
                  disabled={disabled}
                  onChange={(event) => {
                    const next = toggleEffort(draft, option.value, event.target.checked);
                    onChange(next);
                  }}
                />
              ))}
            </div>
            <p className="muted tools-caption">
              O modelo recebe esses níveis como opções; o escolhido vira{' '}
              <span className="mono">reasoning.effort</span> no chat.
            </p>
          </fieldset>

          <div className="decision-grid">
            <Field
              htmlFor="decision-default-effort"
              label="Esforço padrão"
              hint={draft.efforts.length === 0 ? 'Sem esforços oferecidos, a pergunta fica desligada.' : undefined}
            >
              <Select
                id="decision-default-effort"
                value={draft.defaultEffort}
                disabled={disabled || draft.efforts.length === 0}
                onChange={(event) => update({ defaultEffort: event.target.value })}
              >
                <option value="">sem padrão</option>
                {effortChoices.map((effort) => (
                  <option key={effort} value={effort}>
                    {REASONING_EFFORT_OPTIONS.find((o) => o.value === effort)?.label ?? effort}
                  </option>
                ))}
              </Select>
            </Field>
            <Field htmlFor="decision-fallback" label="Rota de fallback">
              <Select
                id="decision-fallback"
                value={draft.fallbackRoute}
                disabled={disabled}
                onChange={(event) => update({ fallbackRoute: event.target.value })}
              >
                <option value="">voltar para as regras</option>
                {draft.routes
                  .filter((route) => route.name.trim() !== '')
                  .map((route) => (
                    <option key={route.name} value={route.name}>
                      {route.name}
                    </option>
                  ))}
              </Select>
            </Field>
          </div>

          <Field htmlFor="decision-effort-instructions" label="Instruções de esforço">
            <Textarea
              id="decision-effort-instructions"
              rows={2}
              value={draft.effortInstructions}
              disabled={disabled}
              placeholder="Ex.: use high para arquitetura e debugging; low para conversa curta."
              onChange={(event) => update({ effortInstructions: event.target.value })}
            />
          </Field>

          <div className="decision-routes">
            <div className="decision-routes-head">
              <h3 className="label">Rotas nomeadas</h3>
              <span className="muted">{draft.routes.length} rota(s)</span>
            </div>
            {draft.routes.length === 0 ? (
              <p className="muted tools-caption">Nenhuma rota: o modelo não tem o que escolher.</p>
            ) : null}
            {draft.routes.map((route, index) => (
              <div className="decision-route" key={`decision-route-${index}`}>
                <div className="decision-route-head">
                  <Field htmlFor={`decision-route-name-${index}`} label="Nome">
                    <Input
                      id={`decision-route-name-${index}`}
                      value={route.name}
                      disabled={disabled}
                      placeholder="coding"
                      onChange={(event) => updateRoute(index, { name: event.target.value })}
                    />
                  </Field>
                  <Field htmlFor={`decision-route-effort-${index}`} label="Esforço">
                    <Select
                      id={`decision-route-effort-${index}`}
                      value={route.effort}
                      disabled={disabled}
                      onChange={(event) => updateRoute(index, { effort: event.target.value })}
                    >
                      <option value="">herdar o padrão</option>
                      {REASONING_EFFORT_OPTIONS.map((option) => (
                        <option key={option.value} value={option.value}>
                          {option.label}
                        </option>
                      ))}
                    </Select>
                  </Field>
                  <IconButton
                    label={`Remover rota ${route.name || index + 1}`}
                    size="sm"
                    variant="ghost"
                    disabled={disabled}
                    onClick={() => removeRoute(index)}
                  >
                    <Trash2 size={15} aria-hidden="true" />
                  </IconButton>
                </div>
                <Field
                  htmlFor={`decision-route-desc-${index}`}
                  label="Descrição para o classificador"
                >
                  <Textarea
                    id={`decision-route-desc-${index}`}
                    rows={2}
                    value={route.description}
                    disabled={disabled}
                    placeholder="editar código, compilar, rodar testes, depurar"
                    onChange={(event) => updateRoute(index, { description: event.target.value })}
                  />
                </Field>
                <RouteChainEditor
                  idPrefix={`decision-route-chain-${index}`}
                  title="Destinos desta rota"
                  entries={route.chain}
                  providers={providers}
                  disabled={disabled}
                  onChange={(chain) => updateRoute(index, { chain })}
                />
                {Object.keys(route.guards).length > 0 ? (
                  <p className="muted tools-caption">
                    Guardas preservadas: <span className="mono">{Object.keys(route.guards).join(', ')}</span>
                  </p>
                ) : null}
              </div>
            ))}
            <div>
              <Button size="sm" variant="ghost" disabled={disabled} onClick={addRoute}>
                <Plus size={15} aria-hidden="true" />
                Adicionar rota de decisão
              </Button>
            </div>
          </div>
        </>
      )}
    </section>
  );
}
