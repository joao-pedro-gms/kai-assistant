import { renderToString } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { AppProvider } from '../lib/store';
import { Chat } from './Chat';
import { Projects } from './Projects';
import { Settings } from './Settings';

function render(node: React.ReactNode): string {
  return renderToString(<AppProvider>{node}</AppProvider>);
}

describe('smoke · telas novas renderizam sem erro (SSR)', () => {
  it('Projetos mostra o cabeçalho, o lead e a ação de criar', () => {
    const html = render(<Projects />);
    expect(html).toContain('Projetos');
    expect(html).toContain('Novo projeto');
    expect(html).toContain('Sem projeto');
  });

  it('Chat mostra o compositor com o hint de / e @', () => {
    const html = render(<Chat />);
    expect(html).toContain('id="chat-composer"');
    expect(html).toContain('use / para skills e @ para arquivos');
    expect(html).not.toContain('id="chat-completions"');
    expect(html).toContain('aria-expanded="false"');
  });

  it('Configurações mostra presets, Salvar agente e o Avançado recolhido', () => {
    const html = render(<Settings />);
    expect(html).toContain('Agente e execução');
    expect(html).toContain('Econômico');
    expect(html).toContain('Equilibrado');
    expect(html).toContain('Poderoso');
    expect(html).toContain('Salvar agente');
    expect(html).toContain('settings-advanced');
    expect(html).not.toContain('Salvar limites');
    expect(html).not.toContain('Salvar daemon');
  });
});
