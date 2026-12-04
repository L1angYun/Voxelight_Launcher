import {
  useEffect,
  useRef,
  type FocusEvent,
  type HTMLAttributes,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { cn } from "../../lib/utils";
import "./workspace.css";

export interface WorkspaceProps extends HTMLAttributes<HTMLDivElement> {
  children?: ReactNode;
  className?: string;
}

/** Two-column reading workspace pairing a sticky rail with a fluid main pane. */
export function Workspace({ children, className, ...props }: WorkspaceProps) {
  return (
    <div {...props} className={cn("vx-workspace", className)}>
      {children}
    </div>
  );
}

export interface RailProps extends HTMLAttributes<HTMLElement> {
  children?: ReactNode;
  header?: ReactNode;
  label?: string;
  as?: "aside" | "nav" | "div";
  className?: string;
}

/** Sticky navigation or master-list rail container inside a Workspace. */
export function Rail({
  children,
  header,
  label,
  as = "aside",
  className,
  ...props
}: RailProps) {
  const Tag = as;
  const hasHeader = header !== undefined && header !== null && header !== false;
  return (
    <Tag
      {...props}
      aria-label={label}
      className={cn("vx-rail", className)}
    >
      {hasHeader ? <div className="vx-rail__header">{header}</div> : null}
      {children}
    </Tag>
  );
}

function enabledRailButtons(container: HTMLElement): HTMLButtonElement[] {
  return Array.from(
    container.querySelectorAll<HTMLButtonElement>(
      "button.vx-rail-list__button:not(:disabled):not([aria-disabled='true'])",
    ),
  );
}

function syncRovingTabStops(container: HTMLElement) {
  const buttons = enabledRailButtons(container);
  if (!buttons.length) return;
  const active =
    buttons.find((button) => button === document.activeElement)
    ?? buttons.find((button) => button.getAttribute("aria-selected") === "true")
    ?? buttons[0];
  for (const button of buttons) {
    button.tabIndex = button === active ? 0 : -1;
  }
}

export interface RailListProps extends HTMLAttributes<HTMLDivElement> {
  label: string;
  children?: ReactNode;
  className?: string;
}

/** Accessible listbox inside a Rail supporting ArrowUp/ArrowDown/Home/End roving focus. */
export function RailList({
  label,
  children,
  className,
  onKeyDown,
  onFocus,
  ...props
}: RailListProps) {
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (listRef.current) syncRovingTabStops(listRef.current);
  });

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    onKeyDown?.(event);
    if (event.defaultPrevented) return;
    const container = listRef.current;
    if (!container) return;
    const target = event.target instanceof HTMLElement
      ? event.target.closest<HTMLButtonElement>("button.vx-rail-list__button")
      : null;
    if (!target || !container.contains(target)) return;
    const buttons = enabledRailButtons(container);
    const index = buttons.indexOf(target);
    if (index < 0) return;

    let nextIndex: number | undefined;
    if (event.key === "ArrowDown") nextIndex = (index + 1) % buttons.length;
    else if (event.key === "ArrowUp") nextIndex = (index - 1 + buttons.length) % buttons.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = buttons.length - 1;
    if (nextIndex === undefined) return;

    event.preventDefault();
    const nextButton = buttons[nextIndex];
    for (const button of buttons) {
      button.tabIndex = button === nextButton ? 0 : -1;
    }
    nextButton.focus();
  }

  function handleFocus(event: FocusEvent<HTMLDivElement>) {
    onFocus?.(event);
    const container = listRef.current;
    if (!container) return;
    const target = event.target instanceof HTMLElement
      ? event.target.closest<HTMLButtonElement>("button.vx-rail-list__button")
      : null;
    if (!target || !container.contains(target)) return;
    const buttons = enabledRailButtons(container);
    if (!buttons.includes(target)) return;
    for (const button of buttons) {
      button.tabIndex = button === target ? 0 : -1;
    }
  }

  return (
    <div
      {...props}
      ref={listRef}
      role="listbox"
      aria-label={label}
      className={cn("vx-rail-list", className)}
      onKeyDown={handleKeyDown}
      onFocus={handleFocus}
    >
      {children}
    </div>
  );
}

export interface RailListItemProps {
  icon?: ReactNode;
  title: ReactNode;
  meta?: ReactNode;
  selected?: boolean;
  disabled?: boolean;
  actions?: ReactNode;
  onSelect?: () => void;
  className?: string;
}

/** Master-list option row with a non-nested primary option button and hover/focus actions. */
export function RailListItem({
  icon,
  title,
  meta,
  selected = false,
  disabled = false,
  actions,
  onSelect,
  className,
}: RailListItemProps) {
  const hasIcon = icon !== undefined && icon !== null && icon !== false;
  const hasMeta = meta !== undefined && meta !== null && meta !== false;
  const hasActions = actions !== undefined && actions !== null && actions !== false;

  return (
    <div
      className={cn("vx-rail-list__item", className)}
      data-selected={selected || undefined}
      data-disabled={disabled || undefined}
    >
      <button
        type="button"
        role="option"
        aria-selected={selected}
        disabled={disabled}
        data-selected={selected || undefined}
        data-focus-mode="inset"
        className="vx-rail-list__button vx-row-interactive"
        onClick={disabled ? undefined : onSelect}
      >
        {hasIcon ? (
          <span className="vx-rail-list__icon" aria-hidden="true">
            {icon}
          </span>
        ) : null}
        <span className="vx-rail-list__text">
          <span className="vx-rail-list__title">{title}</span>
          {hasMeta ? <span className="vx-rail-list__meta">{meta}</span> : null}
        </span>
      </button>
      {hasActions ? <div className="vx-rail-list__actions">{actions}</div> : null}
    </div>
  );
}
