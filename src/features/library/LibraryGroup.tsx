import { useRef, type ReactNode, type Ref } from "react";
import { motion, useIsPresent } from "motion/react";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { LIST_GLIDE, motionDuration } from "../../design/motion";

/**
 * How the groups and the cards of a short list move. The opacity is spelled out
 * for every state, and for a long list too: what a search dropped and brought
 * back within the same fade has to find its way from 0 again, however many
 * cards come back with it.
 */
export function listGlide(layoutOrder: string | undefined) {
  const visible = {
    initial: { opacity: 1 },
    animate: { opacity: 1 },
    transition: { layout: LIST_GLIDE, opacity: { duration: motionDuration("full", "content") } },
  };
  if (!layoutOrder) return visible;
  return {
    ...visible,
    layout: "position" as const,
    layoutDependency: layoutOrder,
    exit: { opacity: 0, transition: { duration: motionDuration("full", "exit") } },
  };
}

/** A gliding group may pass over another card's text. Its heading has no ground
    of its own, so it goes out for the way and comes back at the end. An
    animation over the heading's own one: replacing that would play it again. */
function hideOnTheWay(heading: HTMLElement | null, last: Animation | undefined) {
  if (!heading || typeof heading.animate !== "function") return undefined;
  const { opacity } = getComputedStyle(heading);
  last?.cancel();
  return heading.animate([{ opacity }, { opacity: 0, offset: .3 }, { opacity: 0, offset: .65 }, { opacity: 1 }],
    (motionDuration("full", "enter") + motionDuration("full", "exit")) * 1000);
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
  const heading = useRef<HTMLDivElement>(null);
  const glide = useRef<Animation | undefined>(undefined);
  return (
    <motion.section
      ref={ref}
      {...listGlide(layoutOrder)}
      onLayoutAnimationStart={() => { glide.current = hideOnTheWay(heading.current, glide.current); }}
      className="vx-library-group"
      data-count={count}
      inert={!present || undefined}
      aria-labelledby={label ? headingId : undefined}
    >
      {label ? <SectionHeading ref={heading} id={headingId} className="vx-library-group__heading vx-settle" title={label} count={count} /> : null}
      {children}
    </motion.section>
  );
}
