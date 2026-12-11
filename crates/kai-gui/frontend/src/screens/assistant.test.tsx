import { renderToString } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type { AssistantProposal } from '../lib/assistant';
import { AppProvider } from '../lib/store';
import { Assistant, ProposalJsonDetails } from './Assistant';
import { Onboarding } from './Onboarding';
import { Settings } from './Settings';

function render(node: React.ReactNode): string {
  return renderToString(<AppProvider>{node}</AppProvider>);
}

describe('smoke · Assistente de configuração (SSR)', () => {
  it('mostra cabeçalho, boas-vindas locais, chips e o painel atual', () => {
    const html = render(<Assistant />);
    expect(html).toContain('Assistente de configuração');
    expect(html).toContain('Nada é aplicado sem você confirmar');
    expect(html).toContain('Vou te fazer algumas perguntas');
    expect(html).toContain('Configurar provedor');
    expect(html).toContain('Ajustar limites');
    expect(html).toContain('Criar projeto');
    expect(html).toContain('Revisar workspace');
    expect(html).toContain('Revisar política');
    expect(html).toContain('Configuração atual');
    expect(html).toContain('Atualizar');
    expect(html).toContain('Checklist');
    expect(html).toContain('Abrir Configurações');
    expect(html).toContain('Abrir Projetos');
    expect(html).toContain('Abrir Provedores');
    expect(html).toContain('Enviar');
  });

  it('Configurações tem o atalho para o assistente', () => {
    const html = render(<Settings />);
    expect(html).toContain('Configurar com o assistente');
  });

  it('JSON completo mascara api_key literal e mantém secret:// visível', () => {
    const literal: AssistantProposal = {
      id: 'p1',
      kind: 'provider',
      provider: { name: 'x', kind: 'openai', api_key: 'sk-1234567890abcdef1234' },
      summary: '',
    };
    const literalHtml = render(<ProposalJsonDetails proposal={literal} />);
    expect(literalHtml).toContain('JSON completo');
    expect(literalHtml).not.toContain('sk-1234567890abcdef1234');
    expect(literalHtml).toContain('chave literal na proposta — omitida');

    const reference: AssistantProposal = {
      ...literal,
      provider: { name: 'x', kind: 'openai', api_key: 'secret://openai' },
    };
    const referenceHtml = render(<ProposalJsonDetails proposal={reference} />);
    expect(referenceHtml).toContain('secret://openai');
    expect(referenceHtml).not.toContain('omitida');
  });

  it('onboarding oferece conversar com o assistente na tela inicial', () => {
    const html = render(<Onboarding />);
    expect(html).toContain('Prefiro conversar com o assistente');
  });
});
