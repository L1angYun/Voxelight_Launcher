import { useEffect, useState, type ReactNode } from "react";
import { MOTION } from "../../design/motion";
import { cn } from "../../lib/utils";

export function LoadingStatus({ active, children, className, visuallyHidden = false }: {
  active: boolean;
  children: ReactNode;
  className?: string;
  /** Keep the live-region text for screen readers while the region draws its own skeleton. */
  visuallyHidden?: boolean;
}) {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!active) { setVisible(false); return; }
    const timer = window.setTimeout(() => setVisible(true), MOTION.delay.loadingMs);
    return () => window.clearTimeout(timer);
  }, [active]);
  return <p role="status" className={cn("vx-loading-status", className, (visuallyHidden || !(active && visible)) && "sr-only")}>{active && visible ? children : null}</p>;
}
