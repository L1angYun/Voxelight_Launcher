import { cn } from "../../lib/utils";
import { useOptionalAppearance } from "../../app/AppearanceProvider";
import "./latency-radar.css";

export type LatencyBand = "good" | "fair" | "slow" | "offline" | "unknown";

export interface LatencyRadarEntry {
  id: string;
  name: string;
  online?: boolean;
  latencyMs?: number;
}

export interface RadarPoint extends LatencyRadarEntry {
  band: LatencyBand;
  xPct: number;
  yPct: number;
}

const MAX_RADAR_NODES = 8;

const BAND_Y_PCT: Record<LatencyBand, number> = {
  good: 26,
  unknown: 46,
  fair: 52,
  slow: 72,
  offline: 78,
};

/** Maps ping state onto latency tiers without fabricating geography. */
export function classifyLatencyBand(online?: boolean, latencyMs?: number): LatencyBand {
  if (online === undefined) return "unknown";
  if (!online) return "offline";
  if (latencyMs === undefined) return "good";
  if (latencyMs <= 60) return "good";
  if (latencyMs <= 150) return "fair";
  return "slow";
}

/** Places up to 8 server nodes deterministically across the radar grid by latency tier. */
export function layoutRadarPoints(entries: readonly LatencyRadarEntry[]): RadarPoint[] {
  const capped = entries.slice(0, MAX_RADAR_NODES);
  const total = capped.length;
  return capped.map((entry, index) => {
    const band = classifyLatencyBand(entry.online, entry.latencyMs);
    const xPct = total === 1 ? 50 : 12 + Math.round((index / (total - 1)) * 76);
    const stagger = (index % 2) * 4 - 2;
    return {
      ...entry,
      band,
      xPct,
      yPct: Math.min(82, Math.max(18, BAND_Y_PCT[band] + stagger)),
    };
  });
}

/**
 * Enhancement radar showing saved server latency tiers as connected lattice nodes
 * above the primary server inventory.
 */
export function LatencyRadar({
  title,
  entries,
  selectedId,
  scanKey = 0,
  onSelect,
  statusText,
  className,
}: {
  title: string;
  entries: readonly LatencyRadarEntry[];
  selectedId?: string;
  scanKey?: number;
  onSelect: (id: string) => void;
  statusText: (entry: LatencyRadarEntry) => string;
  className?: string;
}) {
  const highContrast = useOptionalAppearance()?.highContrast ?? false;
  if (entries.length === 0) return null;
  const points = layoutRadarPoints(entries);
  const activePoint = points.find((point) => point.id === selectedId);
  const activeSummary = activePoint ? statusText(activePoint) : undefined;

  return (
    <section className={cn("vx-latency-radar", className)} aria-label={title}>
      <div className="vx-latency-radar__header">
        <h3 className="vx-latency-radar__title">{title}</h3>
        <div className="vx-latency-radar__legend">
          {activeSummary ? <span>{activeSummary}</span> : null}
        </div>
      </div>

      <div className="vx-latency-radar__stage">
        <svg className="vx-latency-radar__svg" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
          <rect className="vx-latency-radar__hub" x={49} y={91} width={2} height={4} />
          {points.map((point) => {
            const ctrlY = Math.max(8, point.yPct - 12);
            return (
              <path
                key={point.id}
                className="vx-latency-radar__arc"
                data-band={point.band}
                d={`M 50 94 Q ${(50 + point.xPct) / 2} ${ctrlY} ${point.xPct} ${point.yPct}`}
              />
            );
          })}
        </svg>

        {scanKey > 0 ? (
          <div key={scanKey} className="vx-latency-radar__sweep" data-sweeping="true" aria-hidden="true" />
        ) : null}

        <div className="vx-latency-radar__nodes">
          {points.map((point, index) => {
            const selected = point.id === selectedId;
            const summary = statusText(point);
            return (
              <button
                key={point.id}
                type="button"
                className="vx-latency-radar__node"
                style={{ left: `${point.xPct}%`, top: `${point.yPct}%` }}
                aria-pressed={selected}
                aria-label={`${point.name}: ${summary}`}
                title={`${point.name} — ${summary}`}
                onClick={() => onSelect(point.id)}
              >
                <span className="vx-latency-radar__dot" data-band={point.band} aria-hidden="true" />
                <span aria-hidden="true">
                  {point.latencyMs !== undefined && point.online ? `${point.latencyMs}` : `#${index + 1}`}
                </span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Only high-contrast users see this textual fallback. Rendering it in
          every other mode would duplicate every server name in the DOM as
          invisible text, shadowing the visible inventory for text queries. */}
      {highContrast ? (
        <div className="vx-latency-radar__hc-list" aria-hidden="true">
          {points.map((point) => (
            <span className="vx-latency-radar__hc-chip" key={point.id}>
              {`${point.name}: ${statusText(point)}`}
            </span>
          ))}
        </div>
      ) : null}
    </section>
  );
}
