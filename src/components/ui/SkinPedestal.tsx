import { useId } from "react";
import { cn } from "../../lib/utils";
import type { SkinLightingPreset } from "../../visual/character/lightingPresets";
import "./skin-pedestal.css";

interface PedestalDot {
  readonly key: string;
  readonly x: number;
  readonly y: number;
}

const CENTER_X = 110;
const CENTER_Y = 42;

function buildEllipticalDotRing(count: number, rx: number, ry: number, ring: string): PedestalDot[] {
  return Array.from({ length: count }, (_, i) => {
    const theta = (i / count) * 2 * Math.PI;
    return {
      key: `${ring}-${i}`,
      x: Math.round(CENTER_X + rx * Math.cos(theta)),
      y: Math.round(CENTER_Y + ry * Math.sin(theta)),
    };
  });
}

const PEDESTAL_DOTS: readonly PedestalDot[] = [
  ...buildEllipticalDotRing(24, 82, 25, "outer"),
  ...buildEllipticalDotRing(16, 52, 16, "inner"),
];

/** Rotationally symmetric concentric dot-lattice pedestal beneath the skin preview. */
export function SkinPedestal({
  lighting = "celadon",
  rotating = false,
  className,
}: {
  lighting?: SkinLightingPreset;
  rotating?: boolean;
  className?: string;
}) {
  const glowId = useId();

  return (
    <div
      className={cn("vx-skin-pedestal", className)}
      data-lighting={lighting}
      data-rotating={rotating ? "true" : "false"}
      aria-hidden="true"
    >
      <svg className="vx-skin-pedestal__svg" viewBox="0 0 220 84" aria-hidden="true" focusable="false">
        <defs>
          <radialGradient id={glowId} cx="50%" cy="50%" r="50%">
            <stop offset="0%" stopColor="currentColor" stopOpacity="0.22" />
            <stop offset="58%" stopColor="currentColor" stopOpacity="0.08" />
            <stop offset="100%" stopColor="currentColor" stopOpacity="0" />
          </radialGradient>
        </defs>
        <ellipse className="vx-skin-pedestal__glow" cx={CENTER_X} cy={CENTER_Y} rx={104} ry={36} fill={`url(#${glowId})`} />
        <ellipse className="vx-skin-pedestal__ring" cx={CENTER_X} cy={CENTER_Y} rx={98} ry={30} />
        <ellipse
          className="vx-skin-pedestal__dial"
          cx={CENTER_X}
          cy={CENTER_Y}
          rx={98}
          ry={30}
          pathLength={360}
          strokeDasharray="3 12"
        />
        <ellipse className="vx-skin-pedestal__inner-ring" cx={CENTER_X} cy={CENTER_Y} rx={66} ry={20} />
        <g className="vx-skin-pedestal__dots" shapeRendering="crispEdges">
          {PEDESTAL_DOTS.map((dot) => (
            <rect key={dot.key} x={dot.x - 1} y={dot.y - 1} width={2} height={2} />
          ))}
        </g>
      </svg>
    </div>
  );
}
