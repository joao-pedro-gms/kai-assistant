// Barra de janela própria (decorations=false): controles minimizar/maximizar/
// fechar e alças de redimensionamento. Fora do Tauri (Vite/demonstração) os
// controles não aparecem: quem decora a janela ali é o navegador.
import { useEffect, useState, type PointerEvent as ReactPointerEvent } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Copy, Minus, Square, X } from 'lucide-react';
import { isTauri } from '../lib/bridge';

type ResizeDirection =
  | 'East'
  | 'North'
  | 'NorthEast'
  | 'NorthWest'
  | 'South'
  | 'SouthEast'
  | 'SouthWest'
  | 'West';

function useMaximized(): boolean {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!isTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    const window = getCurrentWindow();
    const refresh = () => {
      void window.isMaximized().then((value) => {
        if (!disposed) setMaximized(value);
      });
    };
    refresh();
    void window
      .onResized(refresh)
      .then((off) => {
        if (disposed) off();
        else unlisten = off;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  return maximized;
}

/** Alterna maximizado/restaurado; usado pelo duplo clique na barra. */
export function toggleWindowMaximize(): void {
  if (!isTauri()) return;
  void getCurrentWindow().toggleMaximize().catch(() => {});
}

/** Arrasta a janela sem decoração nativa (WebKitGTK não usa a barra do WM). */
export function startWindowDrag(event: React.PointerEvent): void {
  if (!isTauri() || event.button !== 0) return;
  void getCurrentWindow().startDragging().catch(() => {});
}

export function WindowControls() {
  const maximized = useMaximized();
  if (!isTauri()) return null;

  return (
    <div className="window-controls" role="group" aria-label="Controles da janela">
      <button
        type="button"
        className="window-control"
        aria-label="Minimizar"
        title="Minimizar"
        onClick={() => void getCurrentWindow().minimize().catch(() => {})}
      >
        <Minus size={16} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="window-control"
        aria-label={maximized ? 'Restaurar' : 'Maximizar'}
        title={maximized ? 'Restaurar' : 'Maximizar'}
        onClick={toggleWindowMaximize}
      >
        {maximized ? <Copy size={14} aria-hidden="true" /> : <Square size={14} aria-hidden="true" />}
      </button>
      <button
        type="button"
        className="window-control window-control--close"
        aria-label="Fechar"
        title="Fechar"
        onClick={() => void getCurrentWindow().close().catch(() => {})}
      >
        <X size={16} aria-hidden="true" />
      </button>
    </div>
  );
}

const HANDLES: { direction: ResizeDirection; className: string }[] = [
  { direction: 'North', className: 'n' },
  { direction: 'South', className: 's' },
  { direction: 'West', className: 'w' },
  { direction: 'East', className: 'e' },
  { direction: 'NorthWest', className: 'nw' },
  { direction: 'NorthEast', className: 'ne' },
  { direction: 'SouthWest', className: 'sw' },
  { direction: 'SouthEast', className: 'se' },
];

/**
 * Alças invisíveis nas bordas. Sem decoração nativa o window manager continua
 * oferecendo Alt+arrastar, mas as bordas precisam de um alvo explícito para o
 * redimensionamento normal.
 */
export function WindowResizeHandles() {
  const maximized = useMaximized();
  if (!isTauri() || maximized) return null;

  const start = (direction: ResizeDirection) => (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    void getCurrentWindow().startResizeDragging(direction).catch(() => {});
  };

  return (
    <div className="window-resize-layer" aria-hidden="true">
      {HANDLES.map((handle) => (
        <div
          key={handle.className}
          className={`window-resize-handle window-resize-handle--${handle.className}`}
          onPointerDown={start(handle.direction)}
        />
      ))}
    </div>
  );
}
