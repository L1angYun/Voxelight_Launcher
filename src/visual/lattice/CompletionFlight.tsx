import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import "./completion-flight.css";

export interface FlightTaskItem {
  id: string;
  status: string;
}

export interface FlightVector {
  x: number;
  y: number;
  dx: number;
  dy: number;
  arc: number;
}

interface FlightInstance extends FlightVector {
  key: string;
}

const MAX_FLIGHTS = 3;
const FLIGHT_TIMEOUT_MS = 600;
const DOTS: readonly [number, number][] = [
  [1, 1], [6, 1], [11, 1],
  [1, 6], [6, 6], [11, 6],
  [1, 11], [6, 11], [11, 11],
];

/** Computes the flight origin, displacement, and parabolic lift between two viewport centers. */
export function computeFlightVector(
  from: { x: number; y: number },
  to: { x: number; y: number },
): FlightVector | null {
  if (
    !Number.isFinite(from.x)
    || !Number.isFinite(from.y)
    || !Number.isFinite(to.x)
    || !Number.isFinite(to.y)
  ) {
    return null;
  }
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const dist = Math.hypot(dx, dy);
  if (dist < 8) return null;
  const arc = -Math.min(56, Math.max(18, dist * 0.16));
  return { x: from.x, y: from.y, dx, dy, arc };
}

/** Identifies items that transitioned from running/queued to completed. */
export function detectNewlyCompleted(
  previous: ReadonlyMap<string, string>,
  items: readonly FlightTaskItem[],
): string[] {
  const completed: string[] = [];
  for (const item of items) {
    const prev = previous.get(item.id);
    if ((prev === "running" || prev === "queued") && item.status === "completed") {
      completed.push(item.id);
    }
  }
  return completed;
}

function centerOfElement(element: Element | null): { x: number; y: number } | null {
  if (!element) return null;
  const rect = element.getBoundingClientRect();
  if (!rect || (rect.width === 0 && rect.height === 0)) return null;
  return {
    x: rect.left + rect.width / 2,
    y: rect.top + rect.height / 2,
  };
}

function findTaskRow(id: string): Element | null {
  const escaped = typeof CSS !== "undefined" && typeof CSS.escape === "function"
    ? CSS.escape(id)
    : id.replace(/["\\]/g, "\\$&");
  return document.querySelector(`[data-task-id="${escaped}"]`);
}

/**
 * Spawns up to three transient 3x3 voxel flights arcing from newly completed
 * download rows toward the Library navigation item in Full motion mode.
 */
export function CompletionFlight({
  items,
  targetSelector = '[data-page="library"]',
  enabled = true,
}: {
  items: readonly FlightTaskItem[];
  targetSelector?: string;
  enabled?: boolean;
}) {
  return enabled ? <ActiveCompletionFlight items={items} targetSelector={targetSelector} /> : null;
}

function ActiveCompletionFlight({ items, targetSelector }: {
  items: readonly FlightTaskItem[];
  targetSelector: string;
}) {
  const [flights, setFlights] = useState<FlightInstance[]>([]);
  const previousStatusRef = useRef<Map<string, string>>(new Map());
  const activeCentersRef = useRef<Map<string, { x: number; y: number }>>(new Map());
  const timersRef = useRef<Map<string, ReturnType<typeof setTimeout>>>(new Map());
  const seqRef = useRef(0);

  function removeFlight(key: string) {
    const timer = timersRef.current.get(key);
    if (timer !== undefined) {
      clearTimeout(timer);
      timersRef.current.delete(key);
    }
    setFlights((current) => current.filter((flight) => flight.key !== key));
  }

  useEffect(() => {
    const timers = timersRef.current;
    return () => {
      for (const timer of timers.values()) clearTimeout(timer);
      timers.clear();
    };
  }, []);

  useLayoutEffect(() => {
    const previous = previousStatusRef.current;
    const newlyCompleted = detectNewlyCompleted(previous, items);

    if (newlyCompleted.length > 0) {
      const targetCenter = centerOfElement(document.querySelector(targetSelector));
      if (targetCenter) {
        const spawned: FlightInstance[] = [];
        for (const id of newlyCompleted) {
          const originCenter =
            centerOfElement(findTaskRow(id))
            ?? activeCentersRef.current.get(id);
          if (!originCenter) continue;
          const vector = computeFlightVector(originCenter, targetCenter);
          if (!vector) continue;
          const key = `${id}-${++seqRef.current}`;
          spawned.push({ ...vector, key });
        }
        if (spawned.length > 0) {
          setFlights((current) => {
            const combined = [...current, ...spawned].slice(-MAX_FLIGHTS);
            const keepKeys = new Set(combined.map((entry) => entry.key));
            for (const [key, timer] of timersRef.current.entries()) {
              if (!keepKeys.has(key)) {
                clearTimeout(timer);
                timersRef.current.delete(key);
              }
            }
            for (const entry of combined) {
              if (!timersRef.current.has(entry.key)) {
                timersRef.current.set(
                  entry.key,
                  setTimeout(() => removeFlight(entry.key), FLIGHT_TIMEOUT_MS),
                );
              }
            }
            return combined;
          });
        }
      }
    }

    const nextStatus = new Map<string, string>();
    const nextCenters = new Map<string, { x: number; y: number }>();
    for (const item of items) {
      nextStatus.set(item.id, item.status);
      if (item.status === "running" || item.status === "queued") {
        const center = centerOfElement(findTaskRow(item.id)) ?? activeCentersRef.current.get(item.id);
        if (center) nextCenters.set(item.id, center);
      }
    }
    previousStatusRef.current = nextStatus;
    activeCentersRef.current = nextCenters;
  }, [items, targetSelector]);

  if (flights.length === 0) return null;

  return (
    <div className="vx-completion-flight-layer" aria-hidden="true">
      {flights.map((flight) => (
        <span
          key={flight.key}
          className="vx-completion-flight"
          style={{
            "--flight-x": `${flight.x}px`,
            "--flight-y": `${flight.y}px`,
            "--flight-dx": `${flight.dx}px`,
            "--flight-dy": `${flight.dy}px`,
            "--flight-arc": `${flight.arc}px`,
          } as CSSProperties}
          onAnimationEnd={() => removeFlight(flight.key)}
        >
          <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
            {DOTS.map(([x, y], index) => (
              <rect key={index} x={x} y={y} width="2" height="2" rx="0.5" fill="currentColor" />
            ))}
          </svg>
        </span>
      ))}
    </div>
  );
}
