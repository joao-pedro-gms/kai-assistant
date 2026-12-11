// Casca do aplicativo: trilho de navegação (OPERAÇÃO/SISTEMA), barra
// superior com estado do daemon e área de conteúdo. Roteamento por estado
// (`screen` no store), atalhos Ctrl+1..9/D/U/P/G/0/, e gaveta abaixo de 768px.

import { useEffect, type ReactNode } from 'react';
import {
  Brain,
  Clock,
  Coins,
  FolderKanban,
  Image as ImageIcon,
  Info,
  Layers,
  Menu,
  Moon,
  PanelLeft,
  Plug,
  ScrollText,
  Server,
  ShieldCheck,
  Sparkles,
  Sun,
  Wrench,
  MessageSquare,
  Settings as SettingsIcon,
} from 'lucide-react';
import { Badge, IconButton, Toast } from './components/ui';
import { WindowControls, WindowResizeHandles, startWindowDrag, toggleWindowMaximize } from './components/WindowChrome';
import { About } from './screens/About';
import { Approvals } from './screens/Approvals';
import { Assistant } from './screens/Assistant';
import { Audit } from './screens/Audit';
import { Chat } from './screens/Chat';
import { Daemon } from './screens/Daemon';
import { Jobs } from './screens/Jobs';
import { Media } from './screens/Media';
import { Memory } from './screens/Memory';
import { Onboarding } from './screens/Onboarding';
import { Projects } from './screens/Projects';
import { Providers } from './screens/Providers';
import { Sessions } from './screens/Sessions';
import { Settings } from './screens/Settings';
import { Tokens } from './screens/Tokens';
import { Tools } from './screens/Tools';
import { useApp, type ScreenId } from './lib/store';

interface NavItem {
  id: ScreenId;
  label: string;
  icon: ReactNode;
  shortcut?: string;
  key?: string;
}

const OPERATION: NavItem[] = [
  { id: 'chat', label: 'Conversa', icon: <MessageSquare size={18} aria-hidden="true" />, shortcut: '1', key: '1' },
  { id: 'assistant', label: 'Assistente', icon: <Sparkles size={18} aria-hidden="true" />, shortcut: 'G', key: 'g' },
  { id: 'approvals', label: 'Aprovações', icon: <ShieldCheck size={18} aria-hidden="true" />, shortcut: '2', key: '2' },
  { id: 'sessions', label: 'Sessões', icon: <Layers size={18} aria-hidden="true" />, shortcut: '3', key: '3' },
  { id: 'projects', label: 'Projetos', icon: <FolderKanban size={18} aria-hidden="true" />, shortcut: 'P', key: 'p' },
  { id: 'jobs', label: 'Jobs', icon: <Clock size={18} aria-hidden="true" />, shortcut: '4', key: '4' },
  { id: 'memory', label: 'Memória', icon: <Brain size={18} aria-hidden="true" />, shortcut: '5', key: '5' },
  { id: 'media', label: 'Mídia', icon: <ImageIcon size={18} aria-hidden="true" />, shortcut: '6', key: '6' },
];

const SYSTEM: NavItem[] = [
  { id: 'providers', label: 'Provedores', icon: <Plug size={18} aria-hidden="true" />, shortcut: '7', key: '7' },
  { id: 'tools', label: 'Ferramentas', icon: <Wrench size={18} aria-hidden="true" />, shortcut: '8', key: '8' },
  { id: 'tokens', label: 'Tokens', icon: <Coins size={18} aria-hidden="true" />, shortcut: '9', key: '9' },
  { id: 'daemon', label: 'Daemon', icon: <Server size={18} aria-hidden="true" />, shortcut: 'D', key: 'd' },
  { id: 'audit', label: 'Auditoria', icon: <ScrollText size={18} aria-hidden="true" />, shortcut: 'U', key: 'u' },
];

const FOOTER: NavItem[] = [
  { id: 'settings', label: 'Configurações', icon: <SettingsIcon size={18} aria-hidden="true" />, shortcut: ',', key: ',' },
  { id: 'about', label: 'Sobre', icon: <Info size={18} aria-hidden="true" />, shortcut: '0', key: '0' },
];

const ALL_ITEMS = [...OPERATION, ...SYSTEM, ...FOOTER];

const TITLES: Record<ScreenId, string> = {
  chat: 'Conversa',
  assistant: 'Assistente de configuração',
  approvals: 'Aprovações',
  sessions: 'Sessões',
  projects: 'Projetos',
  jobs: 'Jobs',
  memory: 'Memória',
  media: 'Mídia',
  providers: 'Provedores',
  tools: 'Ferramentas e roteamento',
  tokens: 'Tokens',
  daemon: 'Daemon e diagnóstico',
  audit: 'Auditoria',
  settings: 'Configurações',
  about: 'Sobre',
  onboarding: 'Configuração inicial',
};

function NavEntry({ item }: { item: NavItem }) {
  const { screen, navigate } = useApp();
  const active = screen === item.id;
  return (
    <button
      type="button"
      className="nav-item"
      aria-current={active ? 'page' : undefined}
      aria-keyshortcuts={item.shortcut ? `Control+${item.shortcut}` : undefined}
      title={item.shortcut ? `${item.label} (Ctrl+${item.shortcut})` : item.label}
      onClick={() => navigate(item.id)}
    >
      {item.icon}
      <span className="txt">{item.label}</span>
      {item.shortcut ? <span className="nav-kbd" aria-hidden="true">Ctrl+{item.shortcut}</span> : null}
    </button>
  );
}

function Sidebar() {
  const { setDrawerOpen } = useApp();
  return (
    <aside className="sidebar" aria-label="Navegação principal">
      <div className="sidebar-head">
        <span className="brand-mark" aria-hidden="true">
          kAI
        </span>
        <span className="brand-meta">
          <span className="brand-name">kAI Assistant</span>
          <span className="brand-sub">gráfica de comando</span>
        </span>
      </div>
      <nav className="nav-group" aria-label="Operação">
        <div className="nav-group-title">Operação</div>
        {OPERATION.map((item) => (
          <NavEntry key={item.id} item={item} />
        ))}
      </nav>
      <nav className="nav-group" aria-label="Sistema">
        <div className="nav-group-title">Sistema</div>
        {SYSTEM.map((item) => (
          <NavEntry key={item.id} item={item} />
        ))}
      </nav>
      <div className="sidebar-foot">
        {FOOTER.map((item) => (
          <NavEntry key={item.id} item={item} />
        ))}
      </div>
      <button
        type="button"
        className="btn btn--ghost btn--sm only-mobile"
        style={{ margin: 8 }}
        onClick={() => setDrawerOpen(false)}
      >
        Fechar navegação
      </button>
    </aside>
  );
}

function Topbar() {
  const { connection, demo, prefs, setPrefs, screen, drawerOpen, setDrawerOpen } = useApp();
  const isProviderMock = connection.provider === 'mock';
  return (
    <header className="topbar">
      <span className="only-mobile">
        <IconButton label="Abrir navegação" onClick={() => setDrawerOpen(!drawerOpen)}>
          <Menu size={18} aria-hidden="true" />
        </IconButton>
      </span>
      <IconButton
        label={prefs.sidebarCollapsed ? 'Expandir navegação' : 'Recolher navegação'}
        onClick={() => setPrefs({ sidebarCollapsed: !prefs.sidebarCollapsed })}
      >
        <PanelLeft size={18} aria-hidden="true" />
      </IconButton>
      <div
        className="topbar-drag"
        data-tauri-drag-region
        onPointerDown={startWindowDrag}
        onDoubleClick={toggleWindowMaximize}
      >
        <span className="topbar-mark" aria-hidden="true">kAI</span>
        <h1 className="topbar-title" key={screen}>{TITLES[screen]}</h1>
      </div>
      <div className="topbar-actions">
        {isProviderMock ? <Badge tone="acid">provedor mock</Badge> : null}
        {demo ? <Badge tone="warn">modo demonstração</Badge> : null}
        <span className="chip" role="status" aria-label={connection.connected ? 'Daemon conectado' : 'Daemon desconectado'}>
          <span className={`dot${connection.connected ? '' : ' dot--bad'}`} aria-hidden="true" />
          <span className="chip-text-status">{connection.connected ? 'conectado' : 'desconectado'}</span>
        </span>
        <IconButton
          label={prefs.theme === 'dark' ? 'Tema claro' : 'Tema escuro'}
          onClick={() => setPrefs({ theme: prefs.theme === 'dark' ? 'light' : 'dark' })}
        >
          {prefs.theme === 'dark' ? (
            <Sun size={18} aria-hidden="true" />
          ) : (
            <Moon size={18} aria-hidden="true" />
          )}
        </IconButton>
        <WindowControls />
      </div>
    </header>
  );
}

const SCREENS: Record<ScreenId, ReactNode> = {
  chat: <Chat />,
  assistant: <Assistant />,
  approvals: <Approvals />,
  sessions: <Sessions />,
  projects: <Projects />,
  jobs: <Jobs />,
  memory: <Memory />,
  media: <Media />,
  providers: <Providers />,
  tools: <Tools />,
  tokens: <Tokens />,
  daemon: <Daemon />,
  audit: <Audit />,
  settings: <Settings />,
  about: <About />,
  onboarding: <Onboarding />,
};

export function App() {
  const { prefs, drawerOpen, setDrawerOpen, navigate, screen, toasts, dismissToast } = useApp();

  // Atalhos Ctrl+1..9/D/U/P/0/, — fora de campos de texto, como na GUI antiga.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
      if (event.isComposing) return;
      // Atalhos de navegação valem também com o foco no compositor: são
      // combinações com Ctrl, não texto — e o usuário espera trocar de tela
      // sem clicar fora do campo.
      const key = event.key.toLowerCase();
      const item = ALL_ITEMS.find((candidate) => candidate.key === key);
      if (item) {
        event.preventDefault();
        navigate(item.id);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [navigate]);

  const shellClass = [
    'shell',
    prefs.sidebarCollapsed ? 'shell--collapsed' : '',
    drawerOpen ? 'shell--drawer-open' : '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <div className={shellClass}>
      <a className="skip-link" href="#main-content">
        Ir para o conteúdo
      </a>
      {drawerOpen ? (
        <div className="drawer-overlay" onClick={() => setDrawerOpen(false)} aria-hidden="true" />
      ) : null}
      <Sidebar />
      <div className="main-col">
        <Topbar />
        <main id="main-content" className="content" tabIndex={-1}>
          {/* O key força a animação de entrada a cada navegação. No
              onboarding o wrapper não anima: o overlay fixed precisa do
              viewport como containing block, não de um ancestral com
              transform durante a entrada. */}
          <div className={screen === 'onboarding' ? undefined : 'screen-enter'} key={screen}>
            {SCREENS[screen]}
          </div>
        </main>
      </div>
      <div className="toast-stack" aria-live="polite">
        {toasts.map((item) => (
          <Toast key={item.id} item={item} onClose={dismissToast} />
        ))}
      </div>
      <WindowResizeHandles />
    </div>
  );
}
