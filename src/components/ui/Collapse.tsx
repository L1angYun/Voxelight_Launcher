import type { ReactNode } from "react";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { MOTION, motionDuration, type MotionTier } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

/**
 * A part of a panel that only some choices have. In the Full tier it opens and
 * closes its height, so what stands below glides instead of jumping; Lite only
 * fades it. The outer element stays, and with it the gap the parent's grid
 * gives every child.
 */
export function Collapse({ open, children }: { open: boolean; children: ReactNode }) {
  const { tier } = useMotionTier();
  return (
    <div className="vx-collapse">
      <AnimatePresence initial={false}>
        {open ? <Content key="content" tier={tier}>{children}</Content> : null}
      </AnimatePresence>
    </div>
  );
}

function Content({ tier, children }: { tier: MotionTier; children: ReactNode }) {
  const present = useIsPresent();
  // Clipped only on the way: an open part must not cut a focus ring.
  const closed = tier === "full" ? { height: 0, opacity: 0, overflow: "clip" } : { opacity: 0 };
  return (
    <motion.div
      inert={!present || undefined}
      initial={closed}
      animate={{ height: "auto", opacity: 1, transitionEnd: { overflow: "visible" } }}
      exit={{ ...closed, transition: { duration: motionDuration(tier, tier === "full" ? "enter" : "exit"), ease: MOTION.ease } }}
      transition={{ duration: motionDuration(tier, "enter"), ease: MOTION.ease }}
    >
      {children}
    </motion.div>
  );
}
