import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { MOTION } from "../../design/motion";
import "./completion-flight.css";

export interface FlightTaskItem {
  id: string;
  kind: string;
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
const ARRIVE_MS = Math.max(0, MOTION.flightMs - 40);
const FLIGHT_TIMEOUT_MS = MOTION.flightMs + 120;
const COMET_CELLS: readonly [number, number, boolean][] = [
  [2.5, 2.5, false], [8.5, 2.5, false], [14.5, 2.5, false],
  [2.5, 8.5, false], [8.5, 8.5, true], [14.5, 8.5, false],
  [2.5, 14.5, false], [8.5, 14.5, false], [14.5, 14.5, false],
];
const ECHO_CELLS: readonly [number, number][] = [
  [1.5, 1.5], [7.5, 1.5],
  [1.5, 7.5], [7.5, 7.5],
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

const LIBRARY_KINDS: ReadonlySet<string> = new Set([
  "install", "instance-create", "modpack", "clone", "launcher-import", "resource", "local-resource-import", "world-import",
]);

/** Whether a finished task put something into the library: a launch, a server or an export does not. */
export function entersLibrary(item: FlightTaskItem): boolean {
  return LIBRARY_KINDS.has(item.kind);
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

function findActiveTaskRow(id: string): Element | null {
  const escaped = typeof CSS !== "undefined" && typeof CSS.escape === "function"
    ? CSS.escape(id)
    : id.replace(/["\\]/g, "\\$&");
  return document.querySelector(`.vx-task-section--active [data-task-id="${escaped}"]`)
    ?? document.querySelector(`[data-task-id="${escaped}"]:not(.vx-task-row--history)`);
}

/**
 * Spawns up to three transient 20x20 voxel comets arcing from newly completed
 * download rows toward the Library navigation item in Full motion mode.
 */
export function CompletionFlight({
  items,
  targetSelector = '[data-page="library"]',
  fallbackOriginSelector,
  enabled = true,
  onArrive,
}: {
  items: readonly FlightTaskItem[];
  targetSelector?: string;
  fallbackOriginSelector?: string;
  enabled?: boolean;
  onArrive?: () => void;
}) {
  const [flights, setFlights] = useState<FlightInstance[]>([]);
  const [orphanArrival, setOrphanArrival] = useState(0);
  const previousStatusRef = useRef<Map<string, string>>(new Map());
  const activeCentersRef = useRef<Map<string, { x: number; y: number }>>(new Map());
  const lastActiveIdsKeyRef = useRef<string>("");
  const timersRef = useRef<Map<string, ReturnType<typeof setTimeout>>>(new Map());
  const arrivalTimersRef = useRef<Map<string, ReturnType<typeof setTimeout>>>(new Map());
  const onArriveRef = useRef(onArrive);
  onArriveRef.current = onArrive;
  const seqRef = useRef(0);

  /** Flights that will not land after all, turned off or taken away on the
      way, still light the Library once: nothing else will. */
  function landPendingArrivals(arrivals: Map<string, ReturnType<typeof setTimeout>>) {
    if (arrivals.size === 0) return;
    for (const timer of arrivals.values()) clearTimeout(timer);
    arrivals.clear();
    onArriveRef.current?.();
  }

  function removeFlight(key: string) {
    const timer = timersRef.current.get(key);
    if (timer !== undefined) {
      clearTimeout(timer);
      timersRef.current.delete(key);
    }
    const arrivalTimer = arrivalTimersRef.current.get(key);
    if (arrivalTimer !== undefined) {
      clearTimeout(arrivalTimer);
      arrivalTimersRef.current.delete(key);
      // The flight's own end outlasts the arrival beat; if a slow frame kept
      // the arrival timer from running first, the pulse still arrives.
      onArriveRef.current?.();
    }
    setFlights((current) => current.filter((flight) => flight.key !== key));
  }

  useEffect(() => {
    const timers = timersRef.current;
    const arrivals = arrivalTimersRef.current;
    return () => {
      for (const timer of timers.values()) clearTimeout(timer);
      timers.clear();
      landPendingArrivals(arrivals);
    };
    // landPendingArrivals reads only refs, so the first one serves the unmount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!enabled) return;
    const keep = new Set(flights.map((flight) => flight.key));
    for (const [key, timer] of timersRef.current.entries()) {
      if (!keep.has(key)) {
        clearTimeout(timer);
        timersRef.current.delete(key);
      }
    }
    for (const [key, timer] of arrivalTimersRef.current.entries()) {
      if (!keep.has(key) && !key.startsWith("orphan-")) {
        clearTimeout(timer);
        arrivalTimersRef.current.delete(key);
      }
    }
    for (const flight of flights) {
      if (!arrivalTimersRef.current.has(flight.key)) {
        arrivalTimersRef.current.set(
          flight.key,
          setTimeout(() => {
            arrivalTimersRef.current.delete(flight.key);
            onArriveRef.current?.();
          }, ARRIVE_MS),
        );
      }
      if (!timersRef.current.has(flight.key)) {
        timersRef.current.set(
          flight.key,
          setTimeout(() => removeFlight(flight.key), FLIGHT_TIMEOUT_MS),
        );
      }
    }
  }, [enabled, flights]);

  useEffect(() => {
    if (!enabled || orphanArrival === 0) return;
    const key = `orphan-${orphanArrival}`;
    if (arrivalTimersRef.current.has(key)) return;
    arrivalTimersRef.current.set(
      key,
      setTimeout(() => {
        arrivalTimersRef.current.delete(key);
        onArriveRef.current?.();
      }, ARRIVE_MS),
    );
  }, [enabled, orphanArrival]);

  useLayoutEffect(() => {
    if (!enabled) {
      for (const timer of timersRef.current.values()) clearTimeout(timer);
      timersRef.current.clear();
      landPendingArrivals(arrivalTimersRef.current);
      lastActiveIdsKeyRef.current = "";
      activeCentersRef.current.clear();
      setOrphanArrival(0);
      previousStatusRef.current = new Map(items.map((item) => [item.id, item.status]));
      setFlights((current) => (current.length > 0 ? [] : current));
      return;
    }

    const previous = previousStatusRef.current;
    const newlyCompleted = detectNewlyCompleted(previous, items.filter(entersLibrary));

    if (newlyCompleted.length > 0) {
      const targetCenter = centerOfElement(document.querySelector(targetSelector));
      if (targetCenter) {
        const spawned: FlightInstance[] = [];
        for (const id of newlyCompleted.slice(-MAX_FLIGHTS)) {
          const originCenter =
            centerOfElement(findActiveTaskRow(id))
            ?? activeCentersRef.current.get(id)
            ?? (fallbackOriginSelector ? centerOfElement(document.querySelector(fallbackOriginSelector)) : null);
          if (!originCenter) continue;
          const vector = computeFlightVector(originCenter, targetCenter);
          if (!vector) continue;
          const key = `${id}-${++seqRef.current}`;
          spawned.push({ ...vector, key });
        }
        if (spawned.length > 0) {
          setFlights((current) => {
            return [...current, ...spawned].slice(-MAX_FLIGHTS);
          });
        }
        if (spawned.length === 0) setOrphanArrival((current) => current + 1);
      } else {
        setOrphanArrival((current) => current + 1);
      }
    }

    const nextStatus = new Map<string, string>();
    const activeIds: string[] = [];
    for (const item of items) {
      nextStatus.set(item.id, item.status);
      if (item.status === "running" || item.status === "queued") {
        activeIds.push(item.id);
      }
    }
    previousStatusRef.current = nextStatus;

    // Cache takeoff coordinates only when the active task ID set changes — never on progress ticks.
    const activeIdsKey = activeIds.join("\0");
    if (activeIdsKey !== lastActiveIdsKeyRef.current) {
      lastActiveIdsKeyRef.current = activeIdsKey;
      const nextCenters = new Map<string, { x: number; y: number }>();
      for (const id of activeIds) {
        const center = centerOfElement(findActiveTaskRow(id)) ?? activeCentersRef.current.get(id);
        if (center) nextCenters.set(id, center);
      }
      activeCentersRef.current = nextCenters;
    }
  }, [enabled, fallbackOriginSelector, items, targetSelector]);

  if (!enabled || flights.length === 0) return null;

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
        >
          <span
            className="vx-completion-flight__trail vx-completion-flight__trail--2"
            style={{ "--flight-trail-delay": "84ms" } as CSSProperties}
          >
            <svg width="6" height="6" viewBox="0 0 6 6" aria-hidden="true">
              <rect x="1.5" y="1.5" width="3" height="3" rx="0.5" fill="currentColor" />
            </svg>
          </span>
          <span
            className="vx-completion-flight__trail vx-completion-flight__trail--1"
            style={{ "--flight-trail-delay": "42ms" } as CSSProperties}
          >
            <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
              {ECHO_CELLS.map(([x, y], index) => (
                <rect key={index} x={x} y={y} width="3" height="3" rx="0.5" fill="currentColor" />
              ))}
            </svg>
          </span>
          <span
            className="vx-completion-flight__head"
            onAnimationEnd={() => removeFlight(flight.key)}
          >
            <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
              {COMET_CELLS.map(([x, y, core], index) => (
                <rect
                  key={index}
                  x={x}
                  y={y}
                  width="3"
                  height="3"
                  rx="0.5"
                  fill={core ? "var(--accent-foreground)" : "currentColor"}
                />
              ))}
            </svg>
          </span>
        </span>
      ))}
    </div>
  );
}
