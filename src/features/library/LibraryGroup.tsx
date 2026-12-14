import { useState, type ReactNode, type Ref } from "react";
import { motion, useIsPresent } from "motion/react";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { LIST_GLIDE, motionDuration } from "../../design/motion";

/**
 * How the groups and the cards of a short list move. The opacity is spelled out
 * for every state: what a search dropped and brought back within the same fade
 * has to find its way from 0 again.
 */
export function listGlide(layoutOrder: string | undefined) {
  if (!layoutOrder) return {};
  return {
    layout: "position" as const,
    layoutDependency: layoutOrder,
    initial: { opacity: 1 },
    animate: { opacity: 1 },
    exit: { opacity: 0, transition: { duration: motionDuration("full", "exit") } },
    transition: { layout: LIST_GLIDE, opacity: { duration: motionDuration("full", "content") } },
  };
}

/** The instances of one loader, category or state under their heading. */
export function LibraryGroup({ ref, layoutOrder, headingId, label, count, children }: {
  ref?: Ref<HTMLElement>;
  layoutOrder: string | undefined;
  headingId: string;
  label?: string;
  count: number;
  children: ReactNode;
}) {
  // A group on its way out is only a picture: nobody reads it or reaches into it.
  const present = useIsPresent();
  const [gliding, setGliding] = useState(false);
  return (
    <motion.section
      ref={ref}
      {...listGlide(layoutOrder)}
      onLayoutAnimationStart={() => setGliding(true)}
      onLayoutAnimationComplete={() => setGliding(false)}
      className="vx-library-group"
      data-count={count}
      data-gliding={gliding || undefined}
      inert={!present || undefined}
      aria-labelledby={label ? headingId : undefined}
    >
      {label ? <SectionHeading id={headingId} className="vx-library-group__heading vx-settle" title={label} count={count} /> : null}
      {children}
    </motion.section>
  );
}
