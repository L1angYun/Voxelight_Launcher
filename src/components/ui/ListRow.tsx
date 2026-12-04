import type { KeyboardEvent, ReactNode } from "react";
import { cn } from "../../lib/utils";
import "./list-row.css";

export interface ListRowProps {
  leading?: ReactNode;
  title: ReactNode;
  description?: ReactNode;
  meta?: ReactNode;
  actions?: ReactNode;
  size?: "md" | "lg";
  selected?: boolean;
  disabled?: boolean;
  divider?: boolean;
  onClick?: () => void;
  as?: "div" | "li";
  className?: string;
}

function hasSlot(slot: ReactNode): boolean {
  return slot !== undefined && slot !== null && slot !== false;
}

/** Structured list row supporting optional interactive activation and sibling trailing actions. */
export function ListRow({
  leading,
  title,
  description,
  meta,
  actions,
  size = "md",
  selected = false,
  disabled = false,
  divider = true,
  onClick,
  as = "div",
  className,
}: ListRowProps) {
  const Tag = as;
  const interactive = typeof onClick === "function";

  function handleKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (disabled || event.repeat) return;
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      event.stopPropagation();
      onClick?.();
    }
  }

  const content = (
    <>
      {hasSlot(leading) ? <span className="vx-list-row__leading">{leading}</span> : null}
      <span className="vx-list-row__body">
        <span className="vx-list-row__title">{title}</span>
        {hasSlot(description) ? <span className="vx-list-row__description">{description}</span> : null}
      </span>
      {hasSlot(meta) ? <span className="vx-list-row__meta">{meta}</span> : null}
    </>
  );

  return (
    <Tag
      className={cn("vx-list-row", className)}
      data-size={size}
      data-selected={selected || undefined}
      data-disabled={disabled || undefined}
      data-divider={divider ? "true" : undefined}
      data-interactive={interactive ? "true" : undefined}
      aria-disabled={!interactive && disabled ? true : undefined}
    >
      {interactive ? (
        <button
          type="button"
          className="vx-list-row__button vx-row-interactive"
          disabled={disabled}
          data-selected={selected || undefined}
          data-focus-mode="inset"
          onClick={disabled ? undefined : onClick}
          onKeyDown={handleKeyDown}
        >
          {content}
        </button>
      ) : (
        <div className="vx-list-row__main">{content}</div>
      )}
      {hasSlot(actions) ? <div className="vx-list-row__actions">{actions}</div> : null}
    </Tag>
  );
}
