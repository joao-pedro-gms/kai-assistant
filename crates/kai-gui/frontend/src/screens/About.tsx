// Sobre: identidade, versões (interface, daemon e protocolo), atalhos de
// teclado reais (os mesmos da casca em App.tsx), licenças/créditos e o
// endereço do repositório como texto copiável — nenhum link abre sozinho.
// Porte de `ui/screens/about.slint` da GUI antiga, sem o selo do Slint
// (a interface nova é Tauri v2 + React + Rust, não Slint).
//
// Versão da interface: não há comando `app_version` no binário Tauri atual,
// então vale a versão do pacote do frontend (a mesma de tauri.conf.json).
// "Verificar atualizações" não existe como método — por isso não há botão.

import { useEffect, useState } from 'react';
import { Copy, Info } from 'lucide-react';
import { Badge, Button, Panel } from '../components/ui';
import { rpc } from '../lib/bridge';
import { textOf } from '../lib/daemon';
import { useApp } from '../lib/store';
import pkg from '../../package.json';

const GUI_VERSION: string = pkg.version;

/** Endereço público do projeto (o mesmo da GUI antiga). */
const REPO_URL = 'https://github.com/joao-pedro-gms/kai-assistant';

/** Atalhos efetivamente ligados na casca (App.tsx) — nada além disso. */
const SHORTCUTS: ReadonlyArray<{ keys: string; action: string }> = [
  { keys: 'Ctrl+1', action: 'Conversa' },
  { keys: 'Ctrl+2', action: 'Aprovações' },
  { keys: 'Ctrl+3', action: 'Sessões' },
  { keys: 'Ctrl+4', action: 'Jobs' },
  { keys: 'Ctrl+5', action: 'Memória' },
  { keys: 'Ctrl+6', action: 'Mídia' },
  { keys: 'Ctrl+7', action: 'Provedores' },
  { keys: 'Ctrl+8', action: 'Ferramentas e roteamento' },
  { keys: 'Ctrl+9', action: 'Tokens' },
  { keys: 'Ctrl+D', action: 'Daemon e diagnóstico' },
  { keys: 'Ctrl+U', action: 'Auditoria' },
  { keys: 'Ctrl+0', action: 'Sobre' },
  { keys: 'Ctrl+,', action: 'Configurações' },
];

const LICENSES: ReadonlyArray<{ item: string; detail: string }> = [
  { item: 'kAI Assistant', detail: 'Licença MIT · Copyright © 2026 kAI Assistant contributors' },
  { item: 'Archivo', detail: 'SIL Open Font License 1.1 (fonte do texto)' },
  { item: 'Archivo Black', detail: 'SIL Open Font License 1.1 (títulos de cartaz)' },
  { item: 'JetBrains Mono', detail: 'SIL Open Font License 1.1 (dados e caminhos)' },
  { item: 'kai-widgets', detail: 'Crate do workspace (widgets declarativos do modelo) · licença MIT' },
];

export function About() {
  const { connection, demo, navigate, setPrefs, toast } = useApp();
  const [daemonVersion, setDaemonVersion] = useState<string | null>(null);
  const [protocol, setProtocol] = useState<string | null>(null);

  useEffect(() => {
    if (!connection.connected) return;
    let cancelled = false;
    (async () => {
      try {
        const status = await rpc<Record<string, unknown>>('daemon.status', {});
        if (cancelled) return;
        setDaemonVersion(textOf(status?.version) || null);
        setProtocol(textOf(status?.protocol) || null);
      } catch {
        // Sem daemon, a ficha mostra a versão que a casca já conhece.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [connection.connected]);

  const copy = async (value: string, what: string) => {
    try {
      await navigator.clipboard.writeText(value);
      toast('success', `${what} copiado.`);
    } catch {
      toast('error', `Não foi possível copiar. O endereço está na tela: ${value}`);
    }
  };

  const redoOnboarding = () => {
    setPrefs({ onboardingDone: false });
    navigate('onboarding');
  };

  const daemonLabel = daemonVersion ?? connection.version;

  return (
    <div className="page">
      <Panel title="kAI Assistant" meta={demo ? 'modo demonstração' : undefined}>
        <div style={{ display: 'flex', gap: 16, alignItems: 'flex-start', flexWrap: 'wrap' }}>
          <span className="brand-mark" aria-hidden="true" style={{ width: 56, height: 56, fontSize: 22 }}>
            kAI
          </span>
          <div style={{ flex: '1 1 280px', minWidth: 0 }}>
            <p className="screen-lead" style={{ margin: '6px 0 0' }}>
              Assistente local: a interface pede, mostra e audita — nenhum segredo
              passa por ela.
            </p>
          </div>
        </div>
        <p style={{ margin: 0 }}>
          kAI Assistant é software livre, distribuído sob a licença MIT.
        </p>
        <div style={{ display: 'grid', gap: 6 }}>
          <span className="label">Repositório (copiável)</span>
          <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
            <code className="mono" style={{ overflowWrap: 'anywhere', flex: '1 1 260px' }}>
              {REPO_URL}
            </code>
            <Button size="sm" variant="ghost" onClick={() => void copy(REPO_URL, 'Endereço do repositório')}>
              <Copy size={15} aria-hidden="true" /> Copiar
            </Button>
          </div>
          <p className="mono muted" style={{ margin: 0, fontSize: 12, overflowWrap: 'anywhere' }}>
            Licença: {REPO_URL}/blob/master/LICENSE · Problemas:{' '}
            {REPO_URL}/issues
          </p>
        </div>
      </Panel>

      <Panel title="Versões" meta="ficha técnica">
        <div className="kv-rows">
          <div className="kv-row">
            <b>Interface</b>
            <span className="mono">
              kai-gui {GUI_VERSION} · Tauri v2 + React 19 + Rust
            </span>
          </div>
          <div className="kv-row">
            <b>Daemon</b>
            <span className="mono">
              {daemonLabel ? `versão ${daemonLabel}` : 'não conectado / não informado'}
              {connection.provider ? ` · provedor ${connection.provider}` : ''}
              {connection.model ? ` · modelo ${connection.model}` : ''}
            </span>
          </div>
          <div className="kv-row">
            <b>Protocolo</b>
            <span className="mono">{protocol ? `versão ${protocol}` : '—'}</span>
          </div>
          <div className="kv-row">
            <b>Workspace</b>
            <span className="mono">{connection.workspace ?? '—'}</span>
          </div>
          <div className="kv-row">
            <b>Socket</b>
            <span className="mono">{connection.socket}</span>
          </div>
        </div>
        <p className="mono muted" style={{ margin: 0, fontSize: 12 }}>
          <Info size={13} aria-hidden="true" /> Aprovação sem resposta vira negação; o
          shell não é sandbox.
        </p>
      </Panel>

      <Panel title="Atalhos de teclado" meta="fora de campos de texto">
        <div className="kv-rows">
          {SHORTCUTS.map((s) => (
            <div className="kv-row" key={s.keys}>
              <b>{s.keys}</b>
              <span>{s.action}</span>
            </div>
          ))}
        </div>
      </Panel>

      <Panel title="Licenças e créditos">
        <div className="kv-rows">
          {LICENSES.map((l) => (
            <div className="kv-row" key={l.item}>
              <b>{l.item}</b>
              <span>{l.detail}</span>
            </div>
          ))}
        </div>
        <p className="muted" style={{ margin: 0, fontSize: 12.5 }}>
          As fontes Archivo, Archivo Black e JetBrains Mono são embutidas como
          woff2 (SIL OFL 1.1); nenhuma fonte é baixada da rede.
        </p>
      </Panel>

      <Panel title="Primeira execução" meta="configuração inicial">
        <p className="soft" style={{ margin: 0, fontSize: 13 }}>
          Reabre o assistente de configuração inicial (provedor, modelo e primeiro
          teste). A marca de “concluído” é apagada nas preferências da interface.
        </p>
        <div>
          <Button onClick={redoOnboarding}>Refazer onboarding</Button>{' '}
          {demo ? <Badge tone="warn">modo demonstração</Badge> : null}
        </div>
      </Panel>
    </div>
  );
}
