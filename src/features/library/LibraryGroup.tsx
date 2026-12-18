import { Component, useCallback, useRef, type ReactNode, type Ref } from "react";
import { motion, useIsPresent, useMotionValue, type MotionValue } from "motion/react";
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

type ExitSnapshot = { transform: string; opacity: string; entering: Animation[] };

/**
 * Motion's popLayout measures a leaving element with offsetTop and offsetLeft,
 * which ignore a transform (a layout glide or the entry rise). Keep the
 * transform the element had when it left. When it was still arriving, its
 * entry stops where it was and the fade starts from the opacity it was seen
 * with, not from the 1 its own opacity holds under the entry. Reading happens
 * before any DOM mutation so a whole list leaves without a read per mutation,
 * and the fade is set before the element's own effects start it.
 */
export class ExitTransformProbe extends Component<{
  present: boolean;
  target: { current: HTMLElement | null };
  snapshot: { current: ExitSnapshot | null };
  opacity: MotionValue<number>;
}> {
  getSnapshotBeforeUpdate(prevProps: { present: boolean }) {
    if (!prevProps.present || this.props.present) return null;
    const element = this.props.target.current;
    if (!element) return null;
    const style = getComputedStyle(element);
    const entering = typeof element.getAnimations === "function"
      ? element.getAnimations().filter((animation) =>
          typeof CSSAnimation !== "undefined" && animation instanceof CSSAnimation)
      : [];
    this.props.snapshot.current = { transform: style.transform, opacity: style.opacity, entering };
    return null;
  }
  componentDidUpdate(prevProps: { present: boolean }) {
    const element = this.props.target.current;
    if (!element) return;
    if (this.props.present) {
      if (!prevProps.present) element.style.removeProperty("--vx-exit-transform");
      return;
    }
    if (!prevProps.present) return;
    const snapshot = this.props.snapshot.current;
    if (!snapshot) return;
    element.style.setProperty("--vx-exit-transform", snapshot.transform);
    if (snapshot.entering.length) {
      const seen = Number.parseFloat(snapshot.opacity);
      if (Number.isFinite(seen)) this.props.opacity.set(seen);
      element.setAttribute("data-vx-exit-arrived", "");
      for (const animation of snapshot.entering) animation.cancel();
    }
    this.props.snapshot.current = null;
  }
  render() {
    return null;
  }
}

export function useExitTransform<T extends HTMLElement>(ref: Ref<T> | undefined) {
  const node = useRef<T | null>(null);
  const snapshot = useRef<ExitSnapshot | null>(null);
  const opacity = useMotionValue(1);
  const mergedRef = useCallback((element: T | null) => {
    node.current = element;
    if (typeof ref === "function") return ref(element);
    if (ref) (ref as { current: T | null }).current = element;
  }, [ref]);
  return { mergedRef, target: node, snapshot, opacity };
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
  const exit = useExitTransform(ref);
  const heading = useRef<HTMLDivElement>(null);
  const glide = useRef<Animation | undefined>(undefined);
  return (
    <>
      <ExitTransformProbe present={present} target={exit.target} snapshot={exit.snapshot} opacity={exit.opacity} />
      <motion.section
        ref={exit.mergedRef}
        style={{ opacity: exit.opacity }}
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
    </>
  );
}
