import { LATTICE } from "../../visual/lattice/grammar";
import { cn } from "../../lib/utils";
import "./status-weave.css";

export type StatusWeaveKind = "ready" | "paused" | "downloading" | "error" | "running";

const WEAVE_CELLS: Record<StatusWeaveKind, readonly (readonly [number, number])[]> = {
  // Diagonal solid weave.
  ready: [
    [0, 0], [1, 0], [1, 1], [2, 1], [2, 2], [3, 2], [3, 3], [0, 2], [1, 3],
  ],
  // Sparse vertical dotted columns.
  paused: [
    [0, 0], [0, 2], [3, 0], [3, 2],
  ],
  // Horizontal short dash bars.
  downloading: [
    [0, 0], [1, 0], [2, 1], [3, 1], [0, 2], [1, 2], [2, 3], [3, 3],
  ],
  // Broken cross.
  error: [
    [0, 0], [3, 0], [1, 1], [2, 2], [0, 3], [3, 3],
  ],
  // Dense 12-cell active lattice.
  running: [
    [0, 0], [2, 0], [1, 1], [3, 1],
    [0, 1], [2, 1], [1, 2], [3, 2],
    [0, 2], [2, 2], [1, 3], [3, 3],
  ],
};

/** Compact 12px 4x4 non-color status lattice pattern paired with visible text labels. */
export function StatusWeave({
  status,
  className,
}: {
  status: StatusWeaveKind;
  className?: string;
}) {
  const cells = WEAVE_CELLS[status];
  return (
    <span
      className={cn("vx-status-weave", className)}
      data-weave-status={status}
      aria-hidden="true"
    >
      <svg viewBox="0 0 12 12" width={12} height={12} shapeRendering="crispEdges">
        {cells.map(([cx, cy]) => (
          <rect
            key={`${cx}-${cy}`}
            x={cx * 3}
            y={cy * 3}
            width={LATTICE.dot}
            height={LATTICE.dot}
            fill="currentColor"
          />
        ))}
      </svg>
    </span>
  );
}
