import type { CSSProperties } from "react";
import { classifyLatency, type LatencyBand } from "../../features/multiplayer/latency";
import { cn } from "../../lib/utils";
import "./latency-radar.css";

export const MAX_RADAR_NODES = 8;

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

function verticalBandPosition(band: LatencyBand, latencyMs?: number): number {
  if (band === "good") return latencyMs === undefined || latencyMs <= 60 ? 20 : 38;
  if (band === "slow") return 54;
  return 68;
}

/** Returns true once at least one server has been queried in this session. */
export function hasQueriedServers(entries: readonly LatencyRadarEntry[]): boolean {
  return entries.some((entry) => entry.online !== undefined);
}

/** Maps up to 8 server entries onto normalized radar stage coordinates. */
export function layoutRadarPoints(entries: readonly LatencyRadarEntry[]): RadarPoint[] {
  const capped = entries.slice(0, MAX_RADAR_NODES);
  const total = capped.length;
  return capped.map((entry, index) => {
    const band = classifyLatency(entry.online, entry.latencyMs);
    const xPct = total === 1 ? 50 : Math.round(((index + 0.5) / total) * 1000) / 10;
    const yPct = verticalBandPosition(band, entry.latencyMs);
    return { ...entry, band, xPct, yPct };
  });
}

/**
 * Compact multiplayer latency radar: a quiet single-row bar while servers are
 * unchecked, expanding to a 4-band spatial arc stage once status is queried.
 */
export function LatencyRadar({
  entries,
  selectedId,
  onSelect,
  title,
  idleHint,
  metricText,
  scanKey = 0,
  className,
}: {
  entries: readonly LatencyRadarEntry[];
  selectedId?: string;
  onSelect: (id: string) => void;
  title: string;
  idleHint: string;
  metricText: (entry: LatencyRadarEntry) => string;
  scanKey?: number;
  className?: string;
}) {
  if (entries.length === 0) return null;

  if (!hasQueriedServers(entries)) {
    return (
      <section className={cn("vx-panel vx-latency-radar", className)} data-state="idle" aria-label={title}>
        <h3 className="vx-latency-radar__title">{title}</h3>
        <p className="vx-latency-radar__idle-hint">{idleHint}</p>
        <span className="vx-latency-radar__idle-strip" aria-hidden="true" />
      </section>
    );
  }

  const points = layoutRadarPoints(entries);
  const selectedPoint = points.find((point) => point.id === selectedId);
  const activeSummary = selectedPoint ? `${selectedPoint.name} — ${metricText(selectedPoint)}` : undefined;

  return (
    <section className={cn("vx-latency-radar", className)} data-state="active" aria-label={title}>
      <div className="vx-latency-radar__header">
        <h3 className="vx-latency-radar__title">{title}</h3>
        {activeSummary ? <span className="vx-latency-radar__legend">{activeSummary}</span> : null}
      </div>
      <div
        className="vx-latency-radar__stage"
        style={{ "--vx-radar-count": String(points.length) } as CSSProperties}
      >
        <svg
          className="vx-latency-radar__grid"
          viewBox="0 0 100 100"
          preserveAspectRatio="none"
          aria-hidden="true"
        >
          {points.map((point) => (
            <path
              key={point.id}
              className="vx-latency-radar__arc"
              data-state={point.band}
              d={`M 50 90 Q ${(50 + point.xPct) / 2} ${Math.max(8, point.yPct - 10)} ${point.xPct} ${point.yPct}`}
            />
          ))}
        </svg>
        {/* Outside the stretched drawing, so this computer stays a square. */}
        <span className="vx-latency-radar__hub" aria-hidden="true" />
        {scanKey > 0 ? (
          <div key={scanKey} className="vx-latency-radar__sweep" data-sweeping="true" aria-hidden="true" />
        ) : null}
        <div className="vx-latency-radar__nodes">
          {points.map((point) => {
            const selected = point.id === selectedId;
            const summary = metricText(point);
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
                <span className="vx-latency-radar__dot" data-state={point.band} aria-hidden="true" />
                <span className="vx-latency-radar__name" aria-hidden="true">{point.name}</span>
                <span className="vx-latency-radar__metric" aria-hidden="true">{summary}</span>
              </button>
            );
          })}
        </div>
      </div>
      <div className="vx-latency-radar__hc-list">
        {points.map((point) => {
          const selected = point.id === selectedId;
          const summary = metricText(point);
          return (
            <button
              key={point.id}
              type="button"
              className="vx-latency-radar__hc-chip"
              aria-pressed={selected}
              onClick={() => onSelect(point.id)}
            >
              <span className="vx-latency-radar__dot" data-state={point.band} aria-hidden="true" />
              <span className="vx-latency-radar__hc-name">{point.name}</span>
              <span className="vx-latency-radar__hc-metric">{summary}</span>
            </button>
          );
        })}
      </div>
    </section>
  );
}
