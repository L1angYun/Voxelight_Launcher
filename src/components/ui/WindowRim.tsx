import { cn } from "../../lib/utils";
import "./window-rim.css";

/**
 * Context-free fixed 1 px inner window rim that dims when the window is unfocused.
 */
export function WindowRim({
  quietMode = "none",
  className,
}: {
  quietMode?: "none" | "unfocused" | "running";
  className?: string;
}) {
  return (
    <div
      className={cn("vx-window-rim", className)}
      data-quiet={quietMode}
      aria-hidden="true"
    />
  );
}
