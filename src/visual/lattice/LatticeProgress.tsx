import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { DEFAULT_ACCENT } from "../../design/accent";
import { getColourSnapshot, subscribeColourState } from "../../design/colourStore";
import { cn } from "../../lib/utils";
import { LatticeProgressField, type ProgressPalette } from "./progressField";
import { observeLatticeSize, useLatticeStaticMotion } from "./staticMotion";
import type { LatticeStatus } from "./model";
import "./lattice.css";

type Frame = (seconds: number) => boolean;
const active = new Set<Frame>();
const policyListeners = new Set<() => void>();
let frame: number | null = null;
let lastTime: number | null = null;
let stopPolicy: (() => void) | undefined;
let suspended = false;
let palette: ProgressPalette;

function schedule() {
  if (frame === null && active.size) frame = requestAnimationFrame(tick);
}

function tick(time: number) {
  frame = null;
  const seconds = lastTime === null ? 1 / 60 : (time - lastTime) / 1000;
  if (seconds < 0.008) {
    schedule();
    return;
  }
  lastTime = time;
  for (const draw of active) if (!draw(seconds)) active.delete(draw);
  if (!active.size) lastTime = null;
  schedule();
}

function removeFrame(draw: Frame) {
  active.delete(draw);
  if (!active.size && frame !== null) {
    cancelAnimationFrame(frame);
    frame = lastTime = null;
  }
}

function watchPolicy(listener: () => void): () => void {
  policyListeners.add(listener);
  if (!stopPolicy) {
    const app = document.querySelector(".vx-app-body");
    let blurred = !document.hasFocus();
    const update = () => {
      suspended = document.hidden || blurred || Boolean(app?.hasAttribute("data-quiet-mode"));
      policyListeners.forEach(sync => sync());
    };
    const readTheme = () => {
      const style = getComputedStyle(document.documentElement);
      const token = (name: string) => style.getPropertyValue(name).trim();
      const colour = getColourSnapshot();
      palette = {
        gas: token("--text-tertiary") || "#a6a6a0",
        // The published accent: a new one leaves the root's attributes alone,
        // and the token still reads as the old one while it blends.
        lit: colour.published ? colour.scale.indicator : token("--accent-indicator") || token("--accent") || DEFAULT_ACCENT,
      };
    };
    const theme = new MutationObserver(() => { readTheme(); update(); });
    theme.observe(document.documentElement, {
      attributes: true, attributeFilter: ["data-theme", "data-color-scheme", "style", "class"],
    });
    const stopColour = subscribeColourState(() => { readTheme(); update(); });
    const quiet = new MutationObserver(update);
    if (app) quiet.observe(app, { attributes: true, attributeFilter: ["data-quiet-mode"] });
    const blur = () => { blurred = true; update(); };
    const focus = () => { blurred = false; update(); };
    window.addEventListener("blur", blur);
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", update);
    stopPolicy = () => {
      theme.disconnect();
      stopColour();
      quiet.disconnect();
      window.removeEventListener("blur", blur);
      window.removeEventListener("focus", focus);
      document.removeEventListener("visibilitychange", update);
    };
    readTheme();
    update();
  } else listener();
  return () => {
    policyListeners.delete(listener);
    if (!policyListeners.size) {
      stopPolicy?.();
      stopPolicy = undefined;
    }
  };
}

type ProgressValue = { fraction: number | null; running: boolean };

/** The dots around the bar, painted under it and hidden from assistive tech: a
 *  calm tier, a paused task or a hidden window loses nothing but the dots. */
function ProgressDots({ value }: { value: ProgressValue }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const current = useRef(value);
  current.current = value;
  const syncRef = useRef<() => void>(null);

  useLayoutEffect(() => {
    const node = canvas.current!;
    const context = node.getContext("2d");
    if (!context) return;
    const field = new LatticeProgressField(2);
    let collapsed = false;
    const paint = () => field.draw(context, palette);
    const draw: Frame = seconds => {
      const more = field.step(seconds);
      paint();
      return more;
    };
    const sync = () => {
      const { fraction, running } = current.current;
      if (fraction === null) field.setDrifting();
      else field.setTarget(fraction);
      const paused = !running || suspended;
      field.setPaused(paused);
      if (paused) {
        removeFrame(draw);
        if (field.dotCount) paint();
      } else if (field.dotCount && !collapsed) {
        active.add(draw);
        schedule();
      }
    };
    syncRef.current = sync;
    const stop = watchPolicy(sync);
    const unobserve = observeLatticeSize(node.parentElement!, (rect, dpr) => {
      const width = Math.round(rect.width * dpr), height = Math.round(rect.height * dpr);
      if (width <= 0 || height <= 0) {
        // A collapsed slot paints nothing; the next measurement starts it again.
        collapsed = true;
        removeFrame(draw);
        return;
      }
      collapsed = false;
      if (node.width !== width) node.width = width;
      if (node.height !== height) node.height = height;
      node.style.width = `${width / dpr}px`;
      node.style.height = `${height / dpr}px`;
      field.resize(width / dpr, height / dpr, dpr);
      sync();
      if (active.has(draw)) paint();
    });
    return () => {
      syncRef.current = null;
      removeFrame(draw);
      stop();
      unobserve();
    };
  }, []);

  useLayoutEffect(() => syncRef.current?.(), [value.fraction, value.running]);

  return <canvas ref={canvas} className="vx-lattice-progress__dots" data-visible={value.running} aria-hidden="true" />;
}

/** One solid bar shows the share; rows of small dots read as a dashed line. In a
 *  roomy slot the lattice's loose dots drift ahead of the bar and fly into it.
 *  `compact` is the bar alone. */
export function LatticeProgress({
  completed, total, status = "active", label, unit = "bytes", animated = true, className, variant = "default",
}: {
  completed: number;
  total: number;
  status?: LatticeStatus;
  label: string;
  unit?: "bytes" | "items";
  animated?: boolean;
  className?: string;
  variant?: "default" | "compact";
}) {
  const staticMotion = useLatticeStaticMotion();
  // A step without a known end has no share, even when the one before it had a total.
  const known = Number.isFinite(total) && total > 0 && status !== "unknown";
  const safeCompleted = known ? Math.max(0, Math.min(Number.isFinite(completed) ? completed : 0, total)) : 0;
  const fraction = known ? safeCompleted / total : 0;
  const percent = known ? Math.round(fraction * 100) : null;
  // A long list holds many rows that never move, so dots start with the first
  // animated state; they then stay mounted to fade out instead of vanishing.
  const [hasDots, setHasDots] = useState(animated);
  if (animated && !hasDots) setHasDots(true);

  return <div className="vx-lattice-progress-host" data-compact={variant === "compact" || undefined}>
    {variant === "default" && hasDots && !staticMotion
      ? <ProgressDots value={{ fraction: known ? fraction : null, running: animated && (status === "active" || status === "unknown") }} /> : null}
    <div
      className={cn("vx-lattice-progress", className)}
      role="progressbar"
      aria-label={label}
      aria-valuemin={known ? 0 : undefined}
      aria-valuemax={known ? total : undefined}
      aria-valuenow={known ? safeCompleted : undefined}
      aria-valuetext={percent !== null ? `${percent}%` : label}
      data-status={status}
      data-unit={unit}
      data-determinate={known}
      data-percent={percent ?? undefined}
      style={{ "--vx-progress": fraction } as CSSProperties}
    >
      <span className="vx-lattice-progress__fill" />
    </div>
  </div>;
}
