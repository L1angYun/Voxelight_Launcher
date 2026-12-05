import { useRef, type KeyboardEvent } from "react";
import "./version-ruler.css";

export interface VersionSeries {
  series: string;
  firstId: string;
  count: number;
  weight: 1 | 2 | 3;
}

/** Extracts the major.minor series (e.g. `1.21` from `1.21.4`) for standard release IDs. */
export function seriesForVersion(versionId: string): string | null {
  const match = /^(\d+\.\d+)(?:\.\d+)?$/.exec(versionId.trim());
  return match ? match[1] : null;
}

/** Groups ordered version IDs into concise series ticks capped at `maxTicks`. */
export function extractVersionSeries(
  versionIds: readonly string[],
  maxTicks = 16,
): VersionSeries[] {
  const ordered: { series: string; firstId: string; count: number }[] = [];
  const bySeries = new Map<string, { series: string; firstId: string; count: number }>();

  for (const id of versionIds) {
    const series = seriesForVersion(id);
    if (!series) continue;
    const existing = bySeries.get(series);
    if (existing) {
      existing.count += 1;
    } else {
      const entry = { series, firstId: id, count: 1 };
      bySeries.set(series, entry);
      ordered.push(entry);
    }
  }

  return ordered.slice(0, maxTicks).map((entry) => ({
    ...entry,
    weight: entry.count >= 5 ? 3 : entry.count >= 3 ? 2 : 1,
  }));
}

/**
 * Horizontal voxel ruler allowing quick keyboard and pointer jumps across
 * major Minecraft version series.
 */
export function VersionRuler({
  label,
  series,
  activeSeries,
  onSelect,
}: {
  label: string;
  series: readonly VersionSeries[];
  activeSeries: string | null;
  onSelect: (item: VersionSeries) => void;
}) {
  const rootRef = useRef<HTMLDivElement>(null);

  if (series.length < 2) return null;

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const buttons = Array.from(
      rootRef.current?.querySelectorAll<HTMLButtonElement>("button.vx-version-ruler__tick") ?? [],
    );
    if (!buttons.length) return;
    const currentIndex = buttons.indexOf(event.target as HTMLButtonElement);
    if (currentIndex < 0) return;

    let nextIndex = -1;
    if (event.key === "ArrowRight") nextIndex = (currentIndex + 1) % buttons.length;
    else if (event.key === "ArrowLeft") nextIndex = (currentIndex - 1 + buttons.length) % buttons.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = buttons.length - 1;
    else return;

    event.preventDefault();
    const targetButton = buttons[nextIndex];
    targetButton?.focus();
    const item = series[nextIndex];
    if (item) onSelect(item);
  }

  // One toolbar stop: the selected series, or the first one while the pick is
  // outside the ruler's range. Arrow keys then move through the series.
  const activeIndex = series.findIndex((item) => item.series === activeSeries);
  const tabStop = activeIndex >= 0 ? activeIndex : 0;

  return (
    <div
      ref={rootRef}
      className="vx-version-ruler"
      role="toolbar"
      aria-label={label}
      onKeyDown={handleKeyDown}
    >
      {series.map((item, index) => {
        const pressed = item.series === activeSeries;
        return (
          <button
            key={item.series}
            type="button"
            className="vx-version-ruler__tick"
            aria-pressed={pressed}
            data-series={item.series}
            data-focus-mode="inset"
            tabIndex={index === tabStop ? 0 : -1}
            onClick={() => onSelect(item)}
          >
            <span>{item.series}</span>
          </button>
        );
      })}
    </div>
  );
}
