import type { ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { MOTION, motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import "./loading-swap.css";

/**
 * Stacks a loading placeholder over its content in one grid cell. While
 * loading, the content that is still there (the previous folder or result set)
 * fades out under the placeholder and is inert; when loading ends the
 * placeholder dissolves in place while the new content arrives under it, so a
 * list never cuts from its rows to a skeleton or from a skeleton to its rows.
 * The placeholder waits a moment first: an answer that is already there would
 * only make it flash.
 * A placeholder taller than the content closes up to it instead of letting the
 * panel snap shorter.
 */
export function LoadingSwap({ loading, placeholder, children, className }: {
  loading: boolean;
  placeholder: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  const { tier } = useMotionTier();
  return <div className={cn("vx-loading-swap", className)} data-loading={loading || undefined}>
    <div className="vx-loading-swap__content" inert={loading || undefined}>{children}</div>
    <AnimatePresence>
      {loading ? <motion.div key="placeholder" className="vx-loading-swap__placeholder" aria-hidden="true"
        initial={{ opacity: 0 }}
        animate={{ opacity: 1, transition: { delay: MOTION.delay.loadingMs / 1000, duration: motionDuration(tier, "enter"), ease: [0.23, 1, 0.32, 1] } }}
        exit={tier === "full" ? { opacity: 0, y: -4, height: 0 } : { opacity: 0 }}
        transition={{ duration: motionDuration(tier, "slow"), ease: [0.23, 1, 0.32, 1] }}>
        {placeholder}
      </motion.div> : null}
    </AnimatePresence>
  </div>;
}
