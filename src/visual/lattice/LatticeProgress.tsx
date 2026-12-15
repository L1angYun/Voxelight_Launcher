import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { PROGRESS_FLOW } from "../../app/lookMaterial";
import { DEFAULT_ACCENT } from "../../design/accent";
import { getColourSnapshot, subscribeColourState } from "../../design/colourStore";
import { MOTION } from "../../design/motion";
import { cn } from "../../lib/utils";
import { LatticeProgressField, MergeProgressField, mergeTints, progressTarget, type ProgressPalette } from "./progressField";
import { observeLatticeSize, useLatticeMotion, type LatticeMotion } from "./staticMotion";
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
      if (PROGRESS_FLOW === "merge") {
        palette.light = (colour.published ? colour.theme : document.documentElement.dataset.theme) === "light";
        palette.tints = mergeTints(palette.gas, palette.lit);
      }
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

type ProgressValue = {
  fraction: number | null;
  running: boolean;
  motion: LatticeMotion;
  status: LatticeStatus;
  bytesPerSecond?: number;
};

// Scrub two paused effects with the model's clock. No style reads, per-frame
// CSS strings or second transition between the motes and the rounded head.
function bindHead(host: HTMLElement) {
  const bar = host.querySelector<HTMLElement>(".vx-lattice-progress")!;
  const fill = bar.querySelector<HTMLElement>(".vx-lattice-progress__fill")!;
  const tip = fill.querySelector<HTMLElement>(".vx-lattice-progress__tip")!;
  bar.dataset.merge = "true";
  const timing = { duration: 1000, fill: "both" } as const;
  const slide = fill.animate({ translate: ["-100% 0", "0% 0"] }, timing);
  const light = tip.animate({ opacity: [0, 1] }, timing);
  slide.pause();
  light.pause();
  return {
    paint(field: MergeProgressField) {
      slide.currentTime = field.head * 1000;
      light.currentTime = field.flash * (palette.light ? 180 : 540);
    },
    release(settleTo?: number | null) {
      const from = Number(slide.currentTime) / 1000;
      const opacity = Number(light.currentTime) / 1000;
      slide.cancel();
      light.cancel();
      delete bar.dataset.merge;
      // On pause or error let the last fraction and flash settle alongside
      // the canvas fade. The shared frame can stop immediately.
      if (settleTo === undefined) return;
      const fade = { duration: MOTION.duration.slow * 1000, easing: `cubic-bezier(${MOTION.ease.join(",")})` };
      if (settleTo !== null && from < settleTo) {
        fill.animate({ translate: [`${(from - 1) * 100}% 0`, `${(settleTo - 1) * 100}% 0`] }, fade);
      }
      if (opacity > 0) tip.animate({ opacity: [opacity, 0] }, fade);
    },
  };
}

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
    const field = PROGRESS_FLOW === "merge" ? new MergeProgressField() : new LatticeProgressField(2);
    let head: ReturnType<typeof bindHead> | undefined;
    let collapsed = true;
    const paint = () => {
      field.draw(context, palette);
      if (field instanceof MergeProgressField) head?.paint(field);
    };
    const draw: Frame = seconds => {
      const more = field.step(seconds);
      paint();
      return more;
    };
    const sync = () => {
      const { fraction, running, status, motion, bytesPerSecond } = current.current;
      const paused = !running || suspended;
      if (field instanceof MergeProgressField) {
        field.setTarget(fraction, status, running ? motion : "none", bytesPerSecond);
        if (!running) {
          head?.release(suspended || collapsed ? undefined : fraction);
          head = undefined;
        } else if (!head && typeof node.animate === "function") {
          head = bindHead(node.parentElement!);
          head.paint(field);
        }
      } else {
        if (fraction === null) field.setDrifting();
        else field.setTarget(fraction);
        field.setPaused(paused);
      }
      if (paused || collapsed) {
        removeFrame(draw);
        // Leave the last bitmap in place for the opacity transition on stop.
        if (field instanceof LatticeProgressField && field.dotCount) paint();
      } else if (field instanceof MergeProgressField || field.dotCount) {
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
      head?.release();
      stop();
      unobserve();
    };
  }, []);

  useLayoutEffect(() => syncRef.current?.(), [value.fraction, value.running, value.status, value.motion, value.bytesPerSecond]);

  return <canvas ref={canvas} className="vx-lattice-progress__dots" data-visible={value.running} aria-hidden="true" />;
}

/** One solid bar shows the share; rows of small dots read as a dashed line. In a
 *  roomy slot the lattice's loose dots drift ahead of the bar and fly into it.
 *  `compact` is the bar alone. */
export function LatticeProgress({
  completed, total, status = "active", label, unit = "bytes", animated = true, className, variant = "default",
  bytesPerSecond, taskId,
}: {
  completed: number;
  total: number;
  status?: LatticeStatus;
  label: string;
  unit?: "bytes" | "items";
  animated?: boolean;
  className?: string;
  variant?: "default" | "compact";
  bytesPerSecond?: number;
  taskId?: string;
}) {
  const motion = useLatticeMotion();
  const merge = PROGRESS_FLOW === "merge";
  // A step without a known end has no share, even when the one before it had a total.
  const known = Number.isFinite(total) && total > 0 && status !== "unknown";
  const safeCompleted = known ? Math.max(0, Math.min(Number.isFinite(completed) ? completed : 0, total)) : 0;
  const fraction = known ? safeCompleted / total : 0;
  const percent = known ? Math.round(fraction * 100) : null;
  // Filter late samples only for the drawn fill. Accessibility and the
  // percentage continue to report the actual count, including corrections.
  const last = useRef({ taskId, unit, status, fraction });
  const previous = last.current;
  const reset = taskId !== previous.taskId || unit !== previous.unit ||
    (status === "active" && (previous.status === "done" || previous.status === "error"));
  const target = progressTarget(reset ? 0 : previous.fraction, fraction);
  useLayoutEffect(() => { last.current = { taskId, unit, status, fraction: target }; }, [taskId, unit, status, target]);
  // A long list holds many rows that never move, so dots start with the first
  // animated state; they then stay mounted to fade out instead of vanishing.
  const [hasDots, setHasDots] = useState(animated);
  if (animated && !hasDots) setHasDots(true);
  const showField = variant === "default" && hasDots && (motion === "full" || (merge && motion === "lite"));
  const running = animated && (merge ? known && (status === "active" || status === "done")
    : status === "active" || status === "unknown");

  return <div className="vx-lattice-progress-host" data-compact={variant === "compact" || undefined}>
    {showField ? <ProgressDots key={merge ? `${taskId ?? ""}:${unit}` : undefined} value={{
      fraction: known ? target : null, running, status, motion, bytesPerSecond: merge ? bytesPerSecond : undefined,
    }} /> : null}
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
      style={{ "--vx-progress": target } as CSSProperties}
    >
      <span className="vx-lattice-progress__fill">
        {merge && showField && <span className="vx-lattice-progress__tip" />}
      </span>
    </div>
  </div>;
}
