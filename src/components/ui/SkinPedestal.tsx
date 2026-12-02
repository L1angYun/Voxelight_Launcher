import { cn } from "../../lib/utils";
import type { SkinLightingPreset } from "../../visual/character/lightingPresets";
import "./skin-pedestal.css";

// 5x5 isometric lattice points on the top face of a 176x76 SVG pedestal.
const PEDESTAL_DOTS: readonly [number, number][] = Array.from({ length: 25 }, (_, index) => {
  const row = Math.floor(index / 5) - 2;
  const col = (index % 5) - 2;
  return [
    Math.round(88 + (row - col) * 14),
    Math.round(32 + (row + col) * 6),
  ] as const;
});

/** Decorative 2.5D isometric lattice plinth anchored under the skin stage. */
export function SkinPedestal({
  lighting = "celadon",
  className,
}: {
  lighting?: SkinLightingPreset;
  className?: string;
}) {
  return (
    <div
      className={cn("vx-skin-pedestal", className)}
      data-lighting={lighting}
      aria-hidden="true"
    >
      <svg
        className="vx-skin-pedestal__svg"
        viewBox="0 0 176 76"
        shapeRendering="crispEdges"
        aria-hidden="true"
        focusable="false"
      >
        <polygon
          className="vx-skin-pedestal__plane"
          points="88,8 164,32 88,56 12,32"
        />
        <polygon
          className="vx-skin-pedestal__plane"
          points="12,32 88,56 88,68 12,44"
        />
        <polygon
          className="vx-skin-pedestal__plane"
          points="88,56 164,32 164,44 88,68"
        />
        <g className="vx-skin-pedestal__dots">
          {PEDESTAL_DOTS.map(([x, y]) => (
            <rect key={`${x}-${y}`} x={x - 1} y={y - 1} width={2} height={2} />
          ))}
        </g>
      </svg>
    </div>
  );
}
