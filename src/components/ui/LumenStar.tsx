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

/** The same star at icon size: a core, two dots down each arm, four small diagonals. */
const MARK = [
  { x: 0, y: 0, size: 4 },
  ...[[1, 0], [-1, 0], [0, 1], [0, -1]].map(([x, y]) => ({ x, y, size: 3 })),
  ...[[2, 0], [-2, 0], [0, 2], [0, -2], [1, 1], [-1, 1], [1, -1], [-1, -1]].map(([x, y]) => ({ x, y, size: 2 })),
];

/** Lumen's mark where an icon goes (the top bar). It takes the current colour. */
export function LumenMark({ className, width = 16, height = 16, activity }: {
  className?: string;
  width?: number | string;
  height?: number | string;
  activity?: "waiting" | "writing" | null;
}) {
  return (
    <svg className={cn("vx-lumen-mark", className)} data-activity={activity ?? undefined} width={width} height={height} viewBox="0 0 20 20" shapeRendering="crispEdges" aria-hidden="true" focusable="false">
      {MARK.map(({ x, y, size }) => (
        <rect key={`${x},${y}`} data-core={x === 0 && y === 0 || undefined}
          style={{ "--vx-star-step": Math.abs(x) + Math.abs(y) } as CSSProperties}
          x={10 + x * 4 - size / 2} y={10 + y * 4 - size / 2} width={size} height={size} />
      ))}
    </svg>
  );
}

/** Lumen's mark over an empty conversation; its dots settle into a slow ripple. */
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
