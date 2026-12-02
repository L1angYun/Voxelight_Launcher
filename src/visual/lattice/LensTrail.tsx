import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type MutableRefObject } from "react";
import "./lens-trail.css";

export interface TrailDot {
  x: number;
  y: number;
  delayMs: number;
}

/**
 * Generates up to `maxDots` quantized lattice trail points strictly between two
 * navigation center coordinates when the jump distance is meaningful.
 */
export function computeTrailDots(
  from: { x: number; y: number },
  to: { x: number; y: number },
  maxDots = 12,
  gridPx = 6,
): TrailDot[] {
  if (
    !Number.isFinite(from.x)
    || !Number.isFinite(from.y)
    || !Number.isFinite(to.x)
    || !Number.isFinite(to.y)
  ) {
    return [];
  }
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const dist = Math.hypot(dx, dy);
  if (dist < 32) return [];

  const count = Math.min(maxDots, Math.max(3, Math.floor(dist / 24)));
  const dots: TrailDot[] = [];
  const seen = new Set<string>();
  const step = Math.max(1, gridPx);

  for (let i = 0; i < count; i++) {
    const t = (i + 1) / (count + 1);
    const x = Math.round((from.x + dx * t) / step) * step;
    const y = Math.round((from.y + dy * t) / step) * step;
    const key = `${x},${y}`;
    if (seen.has(key)) continue;
    seen.add(key);
    dots.push({ x, y, delayMs: dots.length * 10 });
  }
  return dots;
}

function centerOfElement(element: Element | undefined): { x: number; y: number } | null {
  if (!element) return null;
  const rect = element.getBoundingClientRect();
  if (!rect || (rect.width === 0 && rect.height === 0)) return null;
  return {
    x: rect.left + rect.width / 2,
    y: rect.top + rect.height / 2,
  };
}

/**
 * Emits a transient quantized lattice dot trail across the navigation bar when
 * switching across more than one navigation item with a 400ms cooldown.
 */
export function LensTrail({
  activeId,
  orderedIds,
  itemRefs,
  enabled,
  cooldownMs = 400,
}: {
  activeId: string;
  orderedIds: readonly string[];
  itemRefs: MutableRefObject<Map<string, HTMLButtonElement>>;
  enabled: boolean;
  cooldownMs?: number;
}) {
  const [dots, setDots] = useState<TrailDot[]>([]);
  const [burstKey, setBurstKey] = useState(0);
  const prevIdRef = useRef(activeId);
  const lastBurstAtRef = useRef(-Infinity);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => () => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  useLayoutEffect(() => {
    const prevId = prevIdRef.current;
    prevIdRef.current = activeId;
    if (!enabled || prevId === activeId) return;
    if (typeof window.matchMedia === "function" && window.matchMedia("(pointer: coarse)").matches) {
      return;
    }

    const prevIndex = orderedIds.indexOf(prevId);
    const nextIndex = orderedIds.indexOf(activeId);
    if (prevIndex < 0 || nextIndex < 0 || Math.abs(nextIndex - prevIndex) <= 1) return;

    const now = performance.now();
    if (now - lastBurstAtRef.current < cooldownMs) return;

    const from = centerOfElement(itemRefs.current.get(prevId));
    const to = centerOfElement(itemRefs.current.get(activeId));
    if (!from || !to) return;

    const nextDots = computeTrailDots(from, to);
    if (nextDots.length === 0) return;

    lastBurstAtRef.current = now;
    setDots(nextDots);
    setBurstKey((current) => current + 1);
    if (timerRef.current !== null) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      setDots([]);
    }, 380);
  }, [activeId, cooldownMs, enabled, itemRefs, orderedIds]);

  if (!enabled || dots.length === 0) return null;

  return (
    <div className="vx-lens-trail-layer" aria-hidden="true">
      {dots.map((dot, index) => (
        <span
          key={`${burstKey}-${index}`}
          className="vx-lens-trail__dot"
          style={{
            "--trail-x": `${dot.x}px`,
            "--trail-y": `${dot.y}px`,
            "--trail-delay": `${dot.delayMs}ms`,
          } as CSSProperties}
        />
      ))}
    </div>
  );
}
