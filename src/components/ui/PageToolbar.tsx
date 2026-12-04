import type { ReactNode } from "react";
import { cn } from "../../lib/utils";
import "./page-toolbar.css";

export interface PageToolbarProps {
  search?: ReactNode;
  filters?: ReactNode;
  overflow?: ReactNode;
  secondary?: ReactNode;
  primary?: ReactNode;
  label?: string;
  className?: string;
}

function hasSlot(slot: ReactNode): boolean {
  return slot !== undefined && slot !== null && slot !== false;
}

/** Frameless single-row page toolbar with fixed slot order: search, filters, overflow, secondary, primary. */
export function PageToolbar({
  search,
  filters,
  overflow,
  secondary,
  primary,
  label,
  className,
}: PageToolbarProps) {
  return (
    <div
      role={label ? "toolbar" : undefined}
      aria-label={label || undefined}
      className={cn("vx-page-toolbar", className)}
    >
      {hasSlot(search) ? <div className="vx-page-toolbar__search">{search}</div> : null}
      {hasSlot(filters) ? <div className="vx-page-toolbar__filters">{filters}</div> : null}
      {hasSlot(overflow) ? <div className="vx-page-toolbar__overflow">{overflow}</div> : null}
      {hasSlot(secondary) ? <div className="vx-page-toolbar__secondary">{secondary}</div> : null}
      {hasSlot(primary) ? <div className="vx-page-toolbar__primary">{primary}</div> : null}
    </div>
  );
}
