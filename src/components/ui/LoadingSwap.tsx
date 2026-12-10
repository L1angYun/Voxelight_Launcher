import type { ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import "./loading-swap.css";

/**
 * Stacks a loading placeholder over its content in one grid cell. When loading
 * ends the placeholder dissolves in place while the content arrives under it,
 * so a list never cuts from its skeleton to its rows.
 */
export function LoadingSwap({ loading, placeholder, children, className }: {
  loading: boolean;
  placeholder: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  const { tier } = useMotionTier();
  return <div className={cn("vx-loading-swap", className)}>
    <div className="vx-loading-swap__content">{children}</div>
    <AnimatePresence initial={false}>
      {loading ? <motion.div key="placeholder" className="vx-loading-swap__placeholder" aria-hidden="true"
        exit={{ opacity: 0, y: tier === "full" ? -4 : 0 }}
        transition={{ duration: motionDuration(tier, "slow"), ease: [0.23, 1, 0.32, 1] }}>
        {placeholder}
      </motion.div> : null}
    </AnimatePresence>
  </div>;
}
