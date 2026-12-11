// Primitivas do design system ("A Gráfica de Comando"), sem framework de CSS.
// Tokens e estilos vivem em `src/app.css`, portados do styleguide.

import {
  useEffect,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type InputHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
  type TextareaHTMLAttributes,
} from 'react';
import { CircleCheckBig, Info, TriangleAlert, X, XCircle } from 'lucide-react';
import { useApp, type ToastItem } from '../lib/store';

/**
 * Carga inicial de tela que também se repete ao reconectar: executa `fn` na
 * montagem e de novo quando `connection.connected` transita de `false` para
 * `true`. Mantém a `fn` mais recente numa ref — identidade nova a cada
 * render não redispara — e não dispara em dobro quando já nasce conectado
 * (o efeito de transição só guarda o estado na primeira execução).
 */
export function useLoadOnConnect(fn: () => void | Promise<unknown>): void {
  const { connection } = useApp();
  const connected = connection.connected;

  const fnRef = useRef(fn);
  fnRef.current = fn;

  const prevConnectedRef = useRef<boolean | null>(null);

  // Montagem: carrega uma vez, conectado ou não — como as telas já faziam.
  useEffect(() => {
    void fnRef.current();
  }, []);

  // Reconexão (false -> true): relê os dados.
  useEffect(() => {
    const wasConnected = prevConnectedRef.current;
    prevConnectedRef.current = connected;
    if (wasConnected === null) return;
    if (!wasConnected && connected) {
      void fnRef.current();
    }
  }, [connected]);
}

export type ButtonVariant = 'primary' | 'default' | 'danger' | 'ghost';
export type ButtonSize = 'md' | 'sm' | 'icon';

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
}

export function Button({
  variant = 'default',
  size = 'md',
  className = '',
  type = 'button',
  ...props
}: ButtonProps) {
  const variantClass =
    variant === 'primary'
      ? ' btn--primary'
      : variant === 'danger'
        ? ' btn--danger'
        : variant === 'ghost'
          ? ' btn--ghost'
          : '';
  const sizeClass = size === 'sm' ? ' btn--sm' : size === 'icon' ? ' btn--icon' : '';
  return (
    <button type={type} className={`btn${variantClass}${sizeClass} ${className}`.trim()} {...props} />
  );
}

export interface IconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  /** Rótulo acessível obrigatório: ícone sem texto nunca fica mudo. */
  label: string;
  variant?: ButtonVariant;
  size?: ButtonSize;
}

export function IconButton({ label, variant = 'default', size = 'icon', ...props }: IconButtonProps) {
  return <Button variant={variant} size={size} aria-label={label} title={label} {...props} />;
}

export function Card({ children, className = '' }: { children: ReactNode; className?: string }) {
  return <div className={`card ${className}`.trim()}>{children}</div>;
}

export interface PanelProps {
  title: string;
  meta?: string;
  action?: ReactNode;
  children: ReactNode;
  className?: string;
}

export function Panel({ title, meta, action, children, className = '' }: PanelProps) {
  return (
    <section className={`panel ${className}`.trim()}>
      <div className="panel-head">
        <h2 className="label">{title}</h2>
        <span className="spacer" />
        {meta ? <span className="mono muted panel-meta">{meta}</span> : null}
        {action}
      </div>
      <div className="panel-body">{children}</div>
    </section>
  );
}

export interface FieldProps {
  htmlFor: string;
  label: string;
  hint?: string;
  error?: string;
  children: ReactNode;
}

/** Campo com rótulo sempre visível; ajuda em muted, erro com ícone e texto. */
export function Field({ htmlFor, label, hint, error, children }: FieldProps) {
  return (
    <div className={error ? 'field field--error' : 'field'}>
      <label className="label" htmlFor={htmlFor}>
        {label}
      </label>
      {children}
      {error ? (
        <span className="field-error" role="alert">
          <TriangleAlert size={14} aria-hidden="true" />
          {error}
        </span>
      ) : hint ? (
        <span className="field-help">{hint}</span>
      ) : null}
    </div>
  );
}

export function Input({ className = '', ...props }: InputHTMLAttributes<HTMLInputElement>) {
  return <input className={`input ${className}`.trim()} {...props} />;
}

export function Select({ className = '', children, ...props }: SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <select className={`select ${className}`.trim()} {...props}>
      {children}
    </select>
  );
}

export function Textarea({ className = '', ...props }: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return <textarea className={`textarea ${className}`.trim()} {...props} />;
}

export interface CheckboxProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'type'> {
  label: string;
}

export function Checkbox({ label, id, ...props }: CheckboxProps) {
  return (
    <label className="check" htmlFor={id}>
      <input id={id} type="checkbox" {...props} />
      {label}
    </label>
  );
}

export interface SwitchProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'type'> {
  label: string;
}

export function Switch({ label, id, ...props }: SwitchProps) {
  return (
    <label className="switch" htmlFor={id}>
      <input id={id} type="checkbox" role="switch" {...props} />
      {label}
    </label>
  );
}

export type BadgeTone = 'default' | 'acid' | 'warn' | 'bad' | 'ok' | 'info';

export function Badge({
  tone = 'default',
  children,
  className = '',
}: {
  tone?: BadgeTone;
  children: ReactNode;
  className?: string;
}) {
  const toneClass = tone === 'default' ? '' : ` badge--${tone}`;
  return <span className={`badge${toneClass} ${className}`.trim()}>{children}</span>;
}

export interface TabItem {
  value: string;
  label: string;
}

export function Tabs({
  items,
  value,
  onChange,
  ariaLabel,
  className,
}: {
  items: TabItem[];
  value: string;
  onChange: (value: string) => void;
  ariaLabel?: string;
  className?: string;
}) {
  return (
    <div className={`tabs${className ? ` ${className}` : ''}`} role="tablist" aria-label={ariaLabel}>
      {items.map((item) => (
        <button
          key={item.value}
          type="button"
          role="tab"
          aria-selected={item.value === value}
          className="tab"
          onClick={() => onChange(item.value)}
        >
          {item.label}
        </button>
      ))}
    </div>
  );
}

export interface EmptyStateProps {
  icon?: ReactNode;
  title: string;
  description?: string;
  children?: ReactNode;
}

export function EmptyState({ icon, title, description, children }: EmptyStateProps) {
  return (
    <div className="empty">
      {icon}
      <strong>{title}</strong>
      {description ? <p>{description}</p> : null}
      {children}
    </div>
  );
}

const TOAST_ICONS = {
  info: Info,
  success: CircleCheckBig,
  warning: TriangleAlert,
  error: XCircle,
} as const;

export function Toast({ item, onClose }: { item: ToastItem; onClose: (id: number) => void }) {
  const Icon = TOAST_ICONS[item.level];
  const levelClass = item.level === 'error' ? ' toast--error' : item.level === 'warning' ? ' toast--warn' : '';
  const [leaving, setLeaving] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    [],
  );

  const close = () => {
    if (leaving) return;
    const reduced =
      document.documentElement.dataset.reducedMotion === 'true' ||
      window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (reduced) {
      onClose(item.id);
      return;
    }
    setLeaving(true);
    timerRef.current = window.setTimeout(() => onClose(item.id), 160);
  };

  return (
    <div
      className={`toast${levelClass}${leaving ? ' toast--leaving' : ''}`}
      role={item.level === 'error' ? 'alert' : 'status'}
    >
      <Icon size={18} aria-hidden="true" />
      <span className="toast-message">{item.message}</span>
      <IconButton label="Fechar notificação" size="sm" variant="ghost" onClick={close}>
        <X size={15} aria-hidden="true" />
      </IconButton>
    </div>
  );
}

export function Table({
  children,
  className = '',
  caption,
}: {
  children: ReactNode;
  className?: string;
  caption?: string;
}) {
  return (
    <table className={`data ${className}`.trim()}>
      {caption ? <caption className="table-caption">{caption}</caption> : null}
      {children}
    </table>
  );
}

export function TableHead({ children }: { children: ReactNode }) {
  return <thead>{children}</thead>;
}

export function TableBody({ children, className = '' }: { children: ReactNode; className?: string }) {
  return <tbody className={className.trim() || undefined}>{children}</tbody>;
}

export function TableRow({ children, selected }: { children: ReactNode; selected?: boolean }) {
  return <tr aria-selected={selected || undefined} className={selected ? 'row--selected' : undefined}>{children}</tr>;
}

export function TableHeaderCell({
  children,
  num,
}: {
  children: ReactNode;
  num?: boolean;
}) {
  return <th scope="col" className={num ? 'num' : undefined}>{children}</th>;
}

export function TableCell({ children, num }: { children: ReactNode; num?: boolean }) {
  return <td className={num ? 'num' : undefined}>{children}</td>;
}
