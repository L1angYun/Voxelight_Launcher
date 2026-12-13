import { LATTICE } from "../../visual/lattice/grammar";
import { cn } from "../../lib/utils";
import "./voxel-empty.css";

export type VoxelEmptyVariant = "voxel" | "blueprint" | "tray";

const LATTICE_POINTS: ReadonlyArray<readonly [number, number]> = [
  [32, 42],
  [24, 46],
  [40, 46],
  [16, 42],
  [48, 42],
  [24, 38],
  [40, 38],
];

/** Loose dots around the tray's arrow: x, y and edge length. */
const TRAY_DOTS: ReadonlyArray<readonly [number, number, number]> = [
  [38, 28, 4], [91, 25, 4], [81, 10, 3], [27, 38, 3], [46, 12, 3], [97, 41, 3],
];

/** The receiver files come down to: an isometric tray with its own footprint. */
function TrayGraphic({ className }: { className?: string }) {
  return (
    <svg className={cn("vx-empty-graphic vx-empty-graphic--tray", className)} data-empty-graphic="tray"
      width="130" height="92" viewBox="0 0 130 92" fill="none" aria-hidden="true" focusable="false">
      <path className="vx-empty-graphic__footprint" d="M6 54 65 28 124 54 65 81Z" strokeWidth="1.5" strokeDasharray="2 5" />
      <path className="vx-empty-graphic__tray" d="M21 56 65 37 109 56V65L65 84 21 65Z" strokeWidth="1.5" strokeLinejoin="round" />
      <path className="vx-empty-graphic__edge" d="M21 56 65 75 109 56M65 75V84" strokeWidth="1.5" strokeLinejoin="round" />
      <g className="vx-empty-graphic__landing">
        <path className="vx-empty-graphic__arrow" d="M65 11V48M53 36 65 48 77 36" strokeWidth="4" strokeLinecap="round" strokeLinejoin="round" />
        <g className="vx-empty-graphic__dots" shapeRendering="crispEdges">
          {TRAY_DOTS.map(([x, y, size]) => <rect key={`${x}-${y}`} x={x} y={y} width={size} height={size} />)}
        </g>
      </g>
    </svg>
  );
}

/**
 * Crisp 28px isometric voxel cube and 1px drafting blueprint empty-state mark.
 */
export function VoxelEmptyGraphic({
  variant = "voxel",
  className,
}: {
  variant?: VoxelEmptyVariant;
  className?: string;
}) {
  if (variant === "tray") return <TrayGraphic className={className} />;
  return (
    <svg
      className={cn("vx-empty-graphic", `vx-empty-graphic--${variant}`, className)}
      data-empty-graphic={variant}
      width="64"
      height="56"
      viewBox="0 0 64 56"
      fill="none"
      shapeRendering="geometricPrecision"
      aria-hidden="true"
      focusable="false"
    >
      {variant === "blueprint" ? (
        <g className="vx-empty-graphic__grid">
          <path
            d="M12 34 L32 45 L52 34 M12 24 L32 35 L52 24 M32 10 V48 M12 19 L32 8 L52 19"
            stroke="currentColor"
            strokeWidth="1"
            strokeDasharray="2 3"
            vectorEffect="non-scaling-stroke"
          />
          <path
            d="M12 19 V34 M52 19 V34"
            stroke="currentColor"
            strokeWidth="1"
            strokeDasharray="2 3"
            vectorEffect="non-scaling-stroke"
          />
          <path
            d="M32 48 L32 51 M11 35 L8 37 M53 35 L56 37"
            stroke="currentColor"
            strokeWidth="1"
            vectorEffect="non-scaling-stroke"
          />
        </g>
      ) : (
        <g className="vx-empty-graphic__lattice" shapeRendering="crispEdges">
          {LATTICE_POINTS.map(([cx, cy]) => (
            <rect
              key={`${cx}-${cy}`}
              x={cx - LATTICE.dot / 2}
              y={cy - LATTICE.dot / 2}
              width={LATTICE.dot}
              height={LATTICE.dot}
              fill="currentColor"
            />
          ))}
        </g>
      )}

      {variant === "voxel" ? (
        <g className="vx-empty-graphic__fill">
          <polygon points="32,12 45,19 32,26 19,19" />
          <polygon points="19,19 32,26 32,40 19,33" />
          <polygon points="45,19 32,26 32,40 45,33" />
        </g>
      ) : null}

      <path
        className="vx-empty-graphic__stroke"
        d="M32 12 L45 19 L45 33 L32 40 L19 33 L19 19 Z"
        stroke="currentColor"
        strokeWidth="1.2"
        strokeLinejoin="round"
        vectorEffect="non-scaling-stroke"
        pathLength={1}
      />
      <path
        className="vx-empty-graphic__stroke"
        d="M19 19 L32 26 L45 19 M32 26 L32 40"
        stroke="currentColor"
        strokeWidth="1.2"
        strokeLinecap="round"
        strokeLinejoin="round"
        vectorEffect="non-scaling-stroke"
        pathLength={1}
      />
    </svg>
  );
}
