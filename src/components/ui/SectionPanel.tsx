import type { CSSProperties, HTMLAttributes, Key } from "react";
import { motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import "./selection.css";

/** The outgoing subtree unmounts at once and its replacement fades in from a
    visible start, so the panel is never empty between the two. */
export function SectionPanel({ selectionKey, inset, className, style, ...props }: HTMLAttributes<HTMLDivElement> & { selectionKey: Key; inset?: boolean }) {
  const { tier } = useMotionTier();
  return <div {...props} key={selectionKey} className={cn("vx-section-panel", className)}
    data-section-motion={tier} data-inset={inset ? "" : undefined}
    style={{ ...style, "--section-duration": `${motionDuration(tier, "content")}s` } as CSSProperties} />;
}
