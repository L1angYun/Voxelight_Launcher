import type { HTMLAttributes, ReactNode } from "react";
import { cn } from "../../lib/utils";
import "./error-surface.css";

const FROST_VOXELS: readonly [number, number][] = [
  [12, 0],
  [16, 0],
  [20, 0],
  [20, 4],
  [16, 8],
  [20, 8],
  [20, 12],
];

/**
 * Context-free error container with a non-interfering optical prism frame and
 * optional voxel frost corners for offline/network failures.
 */
export function ErrorSurface({
  as = "div",
  variant = "default",
  retrying = false,
  className,
  children,
  ...rest
}: HTMLAttributes<HTMLElement> & {
  as?: "div" | "section" | "aside";
  variant?: "default" | "offline";
  retrying?: boolean;
  children?: ReactNode;
}) {
  const Tag = as;
  return (
    <Tag
      {...rest}
      className={cn("vx-error-surface", className)}
      data-error-variant={variant}
      data-retrying={retrying ? "true" : undefined}
    >
      <span className="vx-error-surface__prism" aria-hidden="true" />
      {variant === "offline" ? (
        <svg
          className="vx-error-surface__frost"
          viewBox="0 0 24 24"
          shapeRendering="crispEdges"
          aria-hidden="true"
          focusable="false"
        >
          {FROST_VOXELS.map(([x, y]) => (
            <rect key={`${x}-${y}`} x={x} y={y} width={3} height={3} fill="currentColor" />
          ))}
        </svg>
      ) : null}
      <div className="vx-error-surface__content">{children}</div>
    </Tag>
  );
}
