import type { HTMLAttributes, ReactNode } from "react";
import { motion, useIsPresent } from "motion/react";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import "./fold.css";

/**
 * A row or a part that comes and goes inside an `AnimatePresence`. In the Full
 * tier it folds open and shut while it fades, so the panel around it follows
 * and what stands below moves instead of jumping; Lite only fades it; reduced
 * motion drops it at once. Every fold takes the same time on the same curve:
 * what closes here while it opens there leaves a shared panel steady.
 *
 * The space to its neighbour belongs inside it (an `::after`, say): a gap or a
 * margin would appear in one frame. `whole` lets it come at its full height,
 * for rows a filter or a longer list brings. On its way out it is inert, and a
 * function child learns that it is leaving.
 */
export function Fold({ children, className, whole = false }: {
  children: ReactNode | ((leaving: boolean) => ReactNode);
  className?: HTMLAttributes<HTMLElement>["className"];
  whole?: boolean;
}) {
  const { tier } = useMotionTier();
  const leaving = !useIsPresent();
  const content = typeof children === "function" ? children(leaving) : children;
  if (tier === "none") return <div className={cn("vx-fold", className)}>{content}</div>;
  const folds = tier === "full", height = { duration: MOTION.duration.slow, ease: MOTION.ease };
  return <motion.div className={cn("vx-fold", className)} data-leaving={leaving ? "" : undefined} inert={leaving || undefined} aria-hidden={leaving || undefined}
    initial={folds && !whole ? { opacity: 0, height: 0 } : { opacity: 0 }} animate={folds ? { opacity: 1, height: "auto" } : { opacity: 1 }}
    exit={{ opacity: 0, ...(folds ? { height: 0 } : {}), transition: { duration: MOTION.duration.exit, height } }}
    transition={{ duration: MOTION.duration.content, ease: MOTION.ease, height }}>
    {content}
  </motion.div>;
}
