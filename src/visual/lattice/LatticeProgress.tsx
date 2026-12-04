import { useLayoutEffect, useRef, useState, type ComponentProps } from "react";
import { DEFAULT_ACCENT } from "../../design/accent";
import { cn } from "../../lib/utils";
import { filledColumns, LatticeProgressField, progressGrid, type ProgressPalette } from "./progressField";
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
      palette = {
        gas: token("--text-tertiary") || "#a6a6a0",
        solid: token("--accent-indicator") || token("--accent") || DEFAULT_ACCENT,
        flash: token("--text-primary") || "#ece7da",
      };
    };
    const theme = new MutationObserver(() => { readTheme(); update(); });
    theme.observe(document.documentElement, {
      attributes: true, attributeFilter: ["data-theme", "data-color-scheme", "style", "class"],
    });
    const quiet = new MutationObserver(update);
    if (app) quiet.observe(app, { attributes: true, attributeFilter: ["data-quiet-mode"] });
    const blur = () => { blurred = true; update(); };
    const focus = () => { blurred = false; update(); };
    window.addEventListener("blur", blur);
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", update);
    stopPolicy = () => {
      theme.disconnect();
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

type ProgressValue = { determinate: boolean; fraction: number; status: LatticeStatus };
type SurfaceProps = ComponentProps<"svg"> & ComponentProps<"canvas">;

function AnimatedProgress({ value, attrs }: { value: ProgressValue; attrs: SurfaceProps }) {
  const host = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const current = useRef(value);
  current.current = value;
  const syncRef = useRef<() => void>(null);

  useLayoutEffect(() => {
    const node = canvas.current!;
    const context = node.getContext("2d");
    if (!context) return;
    const field = new LatticeProgressField(2);
    const paint = () => field.draw(context, palette);
    const draw: Frame = seconds => {
      const more = field.step(seconds);
      paint();
      return more;
    };
    const sync = () => {
      const { determinate, fraction, status } = current.current;
      if (determinate && status !== "unknown") field.setTarget(fraction);
      else field.setScanning();
      const paused = status === "paused" || status === "error" || status === "done" || suspended;
      field.setPaused(paused);
      if (paused) {
        removeFrame(draw);
        if (field.dotCount) paint();
      } else if (field.dotCount) {
        active.add(draw);
        schedule();
      }
    };
    syncRef.current = sync;
    const stop = watchPolicy(sync);
    const unobserve = observeLatticeSize(host.current!, (rect, dpr) => {
      const width = Math.round(rect.width * dpr), height = Math.round(rect.height * dpr);
      if (width <= 0 || height <= 0) return;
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

  useLayoutEffect(() => syncRef.current?.(), [value.determinate, value.fraction, value.status]);

  return <div ref={host} className="vx-lattice-progress-host"><canvas ref={canvas} {...attrs} /></div>;
}

function StaticProgress({ fraction, compact, attrs }: { fraction: number; compact: boolean; attrs: SurfaceProps }) {
  const host = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 0, height: 0, dpr: 1 });
  useLayoutEffect(() => {
    const node = host.current!;
    let stop: (() => void) | undefined;
    const start = () => {
      stop ??= observeLatticeSize(node, (rect, dpr) => {
        const width = Math.round(rect.width * dpr), height = Math.round(rect.height * dpr);
        setSize(previous => previous.width === width && previous.height === height && previous.dpr === dpr
          ? previous : { width, height, dpr });
      });
    };
    // A task list can keep hundreds of offscreen rows mounted.
    const intersection = typeof IntersectionObserver === "undefined" ? null : new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) { intersection?.disconnect(); start(); }
    }, { rootMargin: "120px 0px" });
    if (intersection) intersection.observe(node);
    else start();
    return () => { intersection?.disconnect(); stop?.(); };
  }, []);
  const { width, height, dpr } = size;
  const grid = progressGrid(width / dpr, height / dpr, dpr, compact);
  const filled = filledColumns(fraction, grid.columns);
  const half = grid.size / 2;

  return <div ref={host} className="vx-lattice-progress-host" data-compact={compact || undefined}>
    <svg {...attrs} width={width / dpr} height={height / dpr}
      viewBox={width && height ? `0 0 ${width} ${height}` : undefined} shapeRendering="crispEdges">
      {Array.from({ length: grid.rows * grid.columns }, (_, i) => {
        const column = i % grid.columns;
        return <rect key={i} data-built={column < filled}
          x={Math.round(grid.x - half + column * grid.pitchDp)}
          y={Math.round(grid.y - half + Math.floor(i / grid.columns) * grid.pitchDp)}
          width={grid.size} height={grid.size} />;
      })}
    </svg>
  </div>;
}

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
  const determinate = Number.isFinite(total) && total > 0;
  const safeCompleted = determinate ? Math.max(0, Math.min(Number.isFinite(completed) ? completed : 0, total)) : 0;
  const fraction = determinate ? safeCompleted / total : 0;
  const percent = determinate ? Math.round(fraction * 100) : null;
  const attrs = {
    className: cn("vx-lattice-progress", className),
    role: "progressbar",
    "aria-label": label,
    "aria-valuemin": determinate ? 0 : undefined,
    "aria-valuemax": determinate ? total : undefined,
    "aria-valuenow": determinate ? safeCompleted : undefined,
    "aria-valuetext": percent !== null ? `${percent}%` : label,
    "data-status": status,
    "data-unit": unit,
    "data-determinate": determinate,
    "data-percent": percent ?? undefined,
  } as const;
  return staticMotion || !animated || variant === "compact"
    ? <StaticProgress attrs={attrs} compact={variant === "compact"} fraction={status === "unknown" ? 0 : fraction} />
    : <AnimatedProgress attrs={attrs} value={{ determinate, fraction, status }} />;
}
