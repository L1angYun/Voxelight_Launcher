// SPDX-License-Identifier: GPL-3.0-only
import type { CSSProperties } from "react";
import { cn } from "../../lib/utils";
import "./lumen-star.css";

const PITCH = 8;
const REACH = 4;

/** A four-armed star of square dots: bigger in the middle, fainter outwards. */
const DOTS = Array.from({ length: (REACH * 2 + 1) ** 2 }, (_, index) => {
  const x = index % (REACH * 2 + 1) - REACH;
  const y = Math.floor(index / (REACH * 2 + 1)) - REACH;
  return { x, y, distance: Math.abs(x) + Math.abs(y), onArm: x === 0 || y === 0 };
}).filter(({ distance, onArm }) => onArm || distance === 2 || distance === 4);

/** Lumen's mark over an empty conversation; its light spreads from the middle once. */
export function LumenStar({ className }: { className?: string }) {
  return (
    <svg className={cn("vx-lumen-star", className)} viewBox="0 0 80 80" shapeRendering="crispEdges" aria-hidden="true" focusable="false">
      {DOTS.map(({ x, y, distance }) => {
        const size = distance < 3 ? 6 : 4;
        return (
          <rect key={`${x},${y}`} data-core={distance < 2 || undefined}
            style={{ "--vx-star-step": distance } as CSSProperties}
            x={40 + x * PITCH - size / 2} y={40 + y * PITCH - size / 2} width={size} height={size} />
        );
      })}
    </svg>
  );
}
