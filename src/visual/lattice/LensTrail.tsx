import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type MutableRefObject,
  type RefObject,
} from "react";
import { MOTION } from "../../design/motion";
import { LATTICE } from "./grammar";
import "./lens-trail.css";

export interface TrailDot {
  x: number;
  y: number;
  delayMs: number;
}

const SUPPRESS_MEDIA_QUERIES = [
  "(pointer: coarse)",
  "(prefers-reduced-motion: reduce)",
  "(forced-colors: active)",
] as const;

function shouldSuppressTrail(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false;
  return SUPPRESS_MEDIA_QUERIES.some((query) => window.matchMedia(query).matches);
}

/**
 * Generates up to `maxDots` quantized lattice trail points strictly between two
 * coordinates when the jump distance is meaningful.
 */
export function computeTrailDots(
  from: { x: number; y: number },
  to: { x: number; y: number },
  maxDots = MOTION.trailMaxDots,
  gridPx: number = LATTICE.fine,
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
  const sameRow = from.y === to.y;

  for (let i = 0; i < count; i++) {
    const t = (i + 1) / (count + 1);
    const x = Math.round((from.x + dx * t) / step) * step;
    const y = sameRow ? from.y : Math.round((from.y + dy * t) / step) * step;
    const key = `${x},${y}`;
    if (seen.has(key)) continue;
    seen.add(key);
    dots.push({ x, y, delayMs: dots.length * 10 });
  }
  return dots;
}

function hasMeasure(rect: DOMRect | undefined): rect is DOMRect {
  return Boolean(rect && (rect.width !== 0 || rect.height !== 0));
}

/**
 * Emits a transient quantized lattice dot trail along the navigation bar rail
 * when switching across more than one navigation item with a cooldown.
 */
export function LensTrail({
  activeId,
  orderedIds,
  itemRefs,
  navRef,
  enabled,
  cooldownMs = MOTION.trailCooldownMs,
}: {
  activeId: string;
  orderedIds: readonly string[];
  itemRefs: MutableRefObject<Map<string, HTMLButtonElement>>;
  navRef: RefObject<HTMLElement | null>;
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

  useEffect(() => {
    const prevId = prevIdRef.current;
    prevIdRef.current = activeId;

    if (!enabled) {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
      setDots((current) => (current.length === 0 ? current : []));
      return;
    }
    if (prevId === activeId || shouldSuppressTrail()) return;

    const prevIndex = orderedIds.indexOf(prevId);
    const nextIndex = orderedIds.indexOf(activeId);
    if (prevIndex < 0 || nextIndex < 0 || Math.abs(nextIndex - prevIndex) <= 1) return;

    const now = performance.now();
    if (now - lastBurstAtRef.current < cooldownMs) return;

    const navEl = navRef.current;
    const fromEl = itemRefs.current.get(prevId);
    const toEl = itemRefs.current.get(activeId);
    if (!navEl || !fromEl || !toEl) return;

    const navRect = navEl.getBoundingClientRect();
    const fromRect = fromEl.getBoundingClientRect();
    const toRect = toEl.getBoundingClientRect();
    if (!hasMeasure(navRect) || !hasMeasure(fromRect) || !hasMeasure(toRect)) return;

    const y = Math.max(0, navRect.height - 5);
    const from = { x: fromRect.left + fromRect.width / 2 - navRect.left, y };
    const to = { x: toRect.left + toRect.width / 2 - navRect.left, y };

    const nextDots = computeTrailDots(from, to);
    if (nextDots.length === 0) return;

    lastBurstAtRef.current = now;
    setDots(nextDots);
    setBurstKey((current) => current + 1);
    if (timerRef.current !== null) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      setDots([]);
    }, MOTION.sweepMs);
  }, [activeId, cooldownMs, enabled, itemRefs, navRef, orderedIds]);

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
