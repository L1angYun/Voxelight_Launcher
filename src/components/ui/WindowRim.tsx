import { cn } from "../../lib/utils";
import "./window-rim.css";

/**
 * Context-free fixed 1 px inner window rim that dims when unfocused and
 * sweeps a single pulse along the bottom edge when downloads complete.
 */
export function WindowRim({
  quietMode = "none",
  pulseKey = 0,
  className,
}: {
  quietMode?: "none" | "unfocused" | "running";
  pulseKey?: number;
  className?: string;
}) {
  return (
    <div
      className={cn("vx-window-rim", className)}
      data-quiet={quietMode}
      aria-hidden="true"
    >
      {pulseKey > 0 && quietMode === "none" ? (
        <span key={pulseKey} className="vx-window-rim__pulse" data-pulsing="true" />
      ) : null}
    </div>
  );
}
