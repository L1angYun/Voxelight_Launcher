import type { ReactNode } from "react";
import { cn } from "../../lib/utils";
import "./fluid-action-tray.css";

/** Sums finite non-negative byte sizes across selected items. */
export function sumSelectedBytes(items: readonly { size?: number }[]): number {
  let total = 0;
  for (const item of items) {
    if (typeof item.size === "number" && Number.isFinite(item.size) && item.size > 0) {
      total += item.size;
    }
  }
  return total;
}

/**
 * In-place batch action tray with live status count, total selected byte pill,
 * and inner reveal that avoids animating layout containers.
 */
export function FluidActionTray({
  empty,
  statusText,
  sizeLabel,
  sticky = false,
  className,
  children,
}: {
  empty: boolean;
  statusText: string;
  sizeLabel?: string;
  /** The Library's page-level tray stays in view at the bottom of its column. */
  sticky?: boolean;
  className?: string;
  children?: ReactNode;
}) {
  return (
    <div
      className={cn("vx-resource-batch", "vx-fluid-tray", sticky && "vx-fluid-tray--sticky", className)}
      data-empty={empty}
      data-sticky={sticky || undefined}
    >
      <div className="vx-fluid-tray__summary">
        <span role="status">{statusText}</span>
        {!empty && sizeLabel ? <span className="vx-fluid-tray__size">{sizeLabel}</span> : null}
      </div>
      <div className="vx-resource-batch__actions vx-fluid-tray__actions" aria-hidden={empty || undefined} inert={empty || undefined}>
        {children}
      </div>
    </div>
  );
}
