import { LayoutGroup, motion } from "motion/react";
import { createContext, useContext, useId, useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";
import { MOTION, sectionTransition } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

interface MarkPlace { x: number; y: number; width: number; height: number; host: HTMLElement }

const placeOf = (host: HTMLElement): MarkPlace => ({ x: host.offsetLeft, y: host.offsetTop, width: host.offsetWidth, height: host.offsetHeight, host });

const LastPlaceContext = createContext<RefObject<MarkPlace | null> | null>(null);

export function SelectionGroup({ children }: { children: ReactNode }) {
  const id = useId();
  const lastPlace = useRef<MarkPlace | null>(null);
  return (
    <LastPlaceContext.Provider value={lastPlace}>
      <LayoutGroup id={id}>{children}</LayoutGroup>
    </LastPlaceContext.Provider>
  );
}

/**
 * False inside a dialog: the switch often changes the dialog's height, and a
 * centred dialog then moves under a mark measured against the window. There the
 * mark glides between places measured inside its own group instead.
 */
export const SelectionProjectionContext = createContext(true);

const between = (from: number, to: number, progress: number) => from + (to - from) * progress;

function useLocalGlide(location: string, enabled: boolean, animated: boolean) {
  const ref = useRef<HTMLSpanElement>(null);
  const lastPlace = useContext(LastPlaceContext);
  useLayoutEffect(() => {
    const mark = ref.current;
    const host = mark?.parentElement;
    if (!enabled || !lastPlace || !mark || !host) return;
    const to = placeOf(host);
    let from = lastPlace.current;
    lastPlace.current = to;
    // A closed dialog has no measures; its first place is looked up now.
    if (from && !from.width) from = placeOf(from.host);
    if (!from?.width || !animated || typeof mark.animate !== "function" || (from.x === to.x && from.y === to.y)) return;
    const { width, height } = getComputedStyle(mark);
    const flight = mark.animate([
      { translate: `${from.x - to.x}px ${from.y - to.y}px`, width: `${from.width}px`, height: `${from.height}px` },
      { translate: "0px 0px", width, height },
    ], { duration: MOTION.duration.enter * 1000, easing: `cubic-bezier(${MOTION.ease.join(",")})` });
    return () => {
      // The next mark starts where this one is now, not where it was going.
      const progress = flight.effect?.getComputedTiming().progress ?? 1;
      lastPlace.current = {
        x: between(from.x, to.x, progress),
        y: between(from.y, to.y, progress),
        width: between(from.width, to.width, progress),
        height: between(from.height, to.height, progress),
        host,
      };
      flight.cancel();
    };
  }, [animated, enabled, lastPlace, location]);
  return ref;
}

export function SelectionMark({ location }: { location: string }) {
  const { tier } = useMotionTier();
  const sharedLayout = useContext(SelectionProjectionContext);
  const ref = useLocalGlide(location, !sharedLayout, tier === "full");
  return <motion.span ref={ref} aria-hidden="true" className="vx-selection__mark" data-selection-mark=""
    layoutId={tier === "full" && sharedLayout ? "selected" : undefined}
    layoutDependency={location} transition={sectionTransition(tier)} />;
}
