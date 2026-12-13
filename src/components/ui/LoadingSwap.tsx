import type { ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import "./loading-swap.css";

/**
 * Stacks a loading placeholder over its content in one grid cell. While
 * loading, the content that is still there (the previous folder or result set)
 * fades out under the placeholder and is inert; when loading ends the
 * placeholder dissolves in place while the new content arrives under it, so a
 * list never cuts from its rows to a skeleton or from a skeleton to its rows.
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
    <AnimatePresence initial={false}>
      {/* A placeholder already there on mount shows at once; one that comes in
          later (a folder switch) fades in while the old content fades out. */}
      {loading ? <motion.div key="placeholder" className="vx-loading-swap__placeholder" aria-hidden="true"
        initial={{ opacity: 0 }}
        animate={{ opacity: 1, transition: { duration: motionDuration(tier, "enter"), ease: [0.23, 1, 0.32, 1] } }}
        exit={tier === "full" ? { opacity: 0, y: -4, height: 0 } : { opacity: 0 }}
        transition={{ duration: motionDuration(tier, "slow"), ease: [0.23, 1, 0.32, 1] }}>
        {placeholder}
      </motion.div> : null}
    </AnimatePresence>
  </div>;
}
