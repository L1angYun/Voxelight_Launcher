import { cn } from "../../lib/utils";
import "./corner-brackets.css";

/** Four 4px L-shaped voxel brackets that gently draw inward on pointer or keyboard intent. */
export function CornerBrackets({ className }: { className?: string }) {
  return (
    <span className={cn("vx-corner-brackets", className)} aria-hidden="true">
      <span className="vx-corner-brackets__corner vx-corner-brackets__corner--tl" />
      <span className="vx-corner-brackets__corner vx-corner-brackets__corner--tr" />
      <span className="vx-corner-brackets__corner vx-corner-brackets__corner--bl" />
      <span className="vx-corner-brackets__corner vx-corner-brackets__corner--br" />
    </span>
  );
}
