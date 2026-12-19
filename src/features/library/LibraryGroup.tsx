import { Component, useCallback, useRef, useState, type ReactNode, type Ref } from "react";
import { motion, useIsPresent } from "motion/react";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { LIST_GLIDE, motionDuration } from "../../design/motion";

const GLIDE_DURATION_MS = LIST_GLIDE.duration * 1000;
const GLIDE_DELAY_MS = LIST_GLIDE.delay * 1000;
// Motion's own frame loop caps a slow frame at 40 ms; the list glide follows
// the same rule so a blocked frame cannot skip its way from start to finish.
const GLIDE_MAX_STEP_MS = 40;

function glideEase(progress: number) {
  const [x1, y1, x2, y2] = LIST_GLIDE.ease as readonly [number, number, number, number];
  let low = 0;
  let high = 1;
  for (let step = 0; step < 20; step += 1) {
    const mid = (low + high) / 2;
    const x = 3 * ((1 - mid) ** 2) * mid * x1 + 3 * (1 - mid) * mid * mid * x2 + mid ** 3;
    if (x < progress) low = mid;
    else high = mid;
  }
  const t = (low + high) / 2;
  return 3 * ((1 - t) ** 2) * t * y1 + 3 * (1 - t) * t * t * y2 + t ** 3;
}

/**
 * How the groups and the cards of a short list move. The opacity is spelled out
 * for every state, and for a long list too: what a search dropped and brought
 * back within the same fade has to find its way from 0 again, however many
 * cards come back with it. The position glide steps on the frame loop with the
 * same 40 ms cap as motion's own batcher, so a slow frame cannot skip its way
 * from start to finish before it is drawn. It moves the element's translate, not
 * its transform, so it adds to the entry rise of a card still on its way in
 * instead of being hidden under it. The fade out stays the browser's own
 * animation, which a busy frame cannot skip; what was still arriving fades from
 * the opacity it was seen with, which the leaving element's own exit target
 * holds.
 */
export function listGlide(layoutOrder: string | undefined, leave?: ExitTarget) {
  const visible = {
    initial: { opacity: 1 },
    animate: { opacity: 1 },
    transition: { opacity: { duration: motionDuration("full", "content") } },
  };
  if (!layoutOrder) return visible;
  return {
    ...visible,
    exit: leave ?? exitTarget(),
  };
}

type ExitTarget = { opacity: number | number[]; transition: { duration: number } };

function exitTarget(): ExitTarget {
  return { opacity: 0, transition: { duration: motionDuration("full", "exit") } };
}

type ExitSnapshot = { transform: string; opacity: string; entering: Animation[]; glide?: { left: number; top: number } };

/** Where an element is seen, transforms included, from its parent's corner. */
function placeInParent(element: HTMLElement) {
  const rect = element.getBoundingClientRect();
  const parentRect = element.parentElement?.getBoundingClientRect();
  return { left: rect.left - (parentRect?.left ?? 0), top: rect.top - (parentRect?.top ?? 0) };
}

/**
 * Motion's popLayout measures a leaving element with offsetTop and offsetLeft,
 * which ignore a transform (a layout glide or the entry rise). Keep the
 * transform the element had when it left, and the glide where it stopped. When
 * it was still arriving, its entry stops where it was and the fade starts from
 * the opacity it was seen with, not from the 1 its own opacity holds under the
 * entry. Brought back before its fade ends, it glides on from where it was
 * fading. Reading happens before any DOM mutation so a whole list leaves without
 * a read per mutation, and the fade is set before the element's own effects
 * start it.
 */
export class ExitTransformProbe extends Component<{
  present: boolean;
  target: { current: HTMLElement | null };
  snapshot: { current: ExitSnapshot | null };
  leave: ExitTarget;
  glideKey?: string;
  onGlideStart?: () => void;
}> {
  private frame: number | null = null;

  componentWillUnmount() {
    this.stopGlide(true);
  }

  private stopGlide(clearStyle: boolean, element = this.props.target.current) {
    if (this.frame !== null) {
      cancelAnimationFrame(this.frame);
      this.frame = null;
    }
    if (clearStyle && element) element.style.removeProperty("translate");
  }

  private startGlide(element: HTMLElement, from: { left: number; top: number }) {
    this.stopGlide(true, element);
    const parentRect = element.parentElement?.getBoundingClientRect();
    const to = element.getBoundingClientRect();
    const dx = from.left - (to.left - (parentRect?.left ?? 0));
    const dy = from.top - (to.top - (parentRect?.top ?? 0));
    if (!Number.isFinite(dx) || !Number.isFinite(dy) || (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5)) return;
    let started = false;
    let last = 0;
    let elapsed = 0;
    const step = () => {
      this.frame = null;
      if (!element.isConnected || !this.props.present) return;
      const now = performance.now();
      if (!started) {
        started = true;
        last = now;
        this.props.onGlideStart?.();
      } else {
        const delta = Math.min(Math.max(now - last, 0), GLIDE_MAX_STEP_MS);
        last = now;
        elapsed += delta;
      }
      if (elapsed >= GLIDE_DELAY_MS + GLIDE_DURATION_MS) {
        this.stopGlide(true, element);
        return;
      }
      const progress = elapsed <= GLIDE_DELAY_MS
        ? 0
        : Math.min(1, (elapsed - GLIDE_DELAY_MS) / GLIDE_DURATION_MS);
      const remaining = 1 - glideEase(progress);
      element.style.translate = `${dx * remaining}px ${dy * remaining}px`;
      this.frame = requestAnimationFrame(step);
    };
    element.style.translate = `${dx}px ${dy}px`;
    this.frame = requestAnimationFrame(step);
  }

  getSnapshotBeforeUpdate(prevProps: { present: boolean; glideKey?: string }) {
    const element = this.props.target.current;
    if (!element) return null;
    const glideKey = this.props.glideKey;
    if (!prevProps.present && this.props.present) {
      // Back before its fade ended: it glides on from where it was fading.
      if (glideKey !== undefined) {
        this.props.snapshot.current = { transform: "", opacity: "", entering: [], glide: placeInParent(element) };
      }
      return null;
    }
    if (prevProps.present && !this.props.present) {
      const style = getComputedStyle(element);
      const entering = typeof element.getAnimations === "function"
        ? element.getAnimations().filter((animation) =>
            typeof CSSAnimation !== "undefined" && animation instanceof CSSAnimation)
        : [];
      this.props.snapshot.current = { transform: style.transform, opacity: style.opacity, entering };
      return null;
    }
    const prevGlideKey = prevProps.glideKey;
    if (this.props.present && prevProps.present && glideKey !== undefined && prevGlideKey !== glideKey) {
      this.props.snapshot.current = { transform: "", opacity: "", entering: [], glide: placeInParent(element) };
    }
    return null;
  }
  componentDidUpdate(prevProps: { present: boolean; glideKey?: string }) {
    const element = this.props.target.current;
    if (!element) return;
    const snapshot = this.props.snapshot.current;
    if (this.props.present) {
      if (!prevProps.present) {
        element.style.removeProperty("--vx-exit-transform");
        this.props.leave.opacity = 0;
        this.props.snapshot.current = null;
        if (snapshot?.glide) this.startGlide(element, snapshot.glide);
        else this.stopGlide(true, element);
        return;
      }
    } else {
      if (prevProps.present) {
        this.stopGlide(false, element);
        this.props.leave.opacity = 0;
        if (snapshot) {
          element.style.setProperty("--vx-exit-transform", snapshot.transform);
          if (snapshot.entering.length) {
            const seen = Number.parseFloat(snapshot.opacity);
            if (Number.isFinite(seen)) this.props.leave.opacity = [seen, 0];
            element.setAttribute("data-vx-exit-arrived", "");
            for (const animation of snapshot.entering) animation.cancel();
          }
        }
        this.props.snapshot.current = null;
      }
      return;
    }
    const glideKey = this.props.glideKey;
    const prevGlideKey = prevProps.glideKey;
    if (prevProps.present && glideKey !== undefined && prevGlideKey !== glideKey && snapshot?.glide) {
      this.props.snapshot.current = null;
      this.startGlide(element, snapshot.glide);
    }
  }
  render() {
    return null;
  }
}

export function useExitTransform<T extends HTMLElement>(ref: Ref<T> | undefined) {
  const node = useRef<T | null>(null);
  const snapshot = useRef<ExitSnapshot | null>(null);
  // One exit target per element: the probe sets where its fade starts.
  const [leave] = useState(exitTarget);
  const mergedRef = useCallback((element: T | null) => {
    node.current = element;
    if (typeof ref === "function") return ref(element);
    if (ref) (ref as { current: T | null }).current = element;
  }, [ref]);
  return { mergedRef, target: node, snapshot, leave };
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
      <ExitTransformProbe
        present={present}
        target={exit.target}
        snapshot={exit.snapshot}
        leave={exit.leave}
        glideKey={layoutOrder}
        onGlideStart={() => { glide.current = hideOnTheWay(heading.current, glide.current); }}
      />
      <motion.section
        ref={exit.mergedRef}
        {...listGlide(layoutOrder, exit.leave)}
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
