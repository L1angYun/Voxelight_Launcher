import { createContext, useCallback, useContext, useLayoutEffect, useMemo, useRef, type ReactNode } from "react";
import { motion } from "motion/react";
import { identityTransition, LIST_GLIDE, type MotionTier } from "../../design/motion";
import { InstanceIcon, type IconInstance } from "../../components/InstanceIcon";
import "../../components/ui/instance-crystallize.css";

const IdentityMotion = createContext<{
  tier: MotionTier;
  returningIdentity?: string;
} | null>(null);

export function InstanceIdentityProvider({ tier, returningIdentity, children }:
  { tier: MotionTier; returningIdentity?: string; children: ReactNode }) {
  // A stable value keeps every card icon from re-rendering with each Library render.
  const value = useMemo(() => ({ tier, returningIdentity }), [returningIdentity, tier]);
  return <IdentityMotion.Provider value={value}>{children}</IdentityMotion.Provider>;
}

/** Keep the Library's shared layout transition around the instance icon. */
export function InstanceIdentity({
  instance,
  kind = "instance",
  placement = "card",
  crystallize = false,
  sharedLayout = true,
}: {
  instance: IconInstance;
  kind?: "instance" | "version-directory";
  placement?: "card" | "detail";
  crystallize?: boolean;
  sharedLayout?: boolean;
}) {
  const identity = instance.id;
  const identityMotion = useContext(IdentityMotion);
  const tier = identityMotion?.tier ?? "none";
  const layoutId = tier === "full" ? `${kind}-identity-${identity}` : undefined;
  const identityKey = `${kind}:${identity}`;
  const returning = useRef(tier === "full" && placement === "card" && identityMotion?.returningIdentity === identityKey
    ? identityKey : undefined);
  const element = useRef<HTMLSpanElement>(null);
  const elevatedCard = useRef<HTMLElement | null>(null);
  const restoreCard = useCallback(() => {
    elevatedCard.current?.removeAttribute("data-identity-flight");
    elevatedCard.current = null;
  }, []);
  useLayoutEffect(() => {
    if (!layoutId || placement !== "card") returning.current = undefined;
    return restoreCard;
  }, [layoutId, placement, restoreCard]);
  return (
    <motion.span
      ref={element}
      className="vx-instance-identity"
      data-identity={identity}
      data-identity-kind={kind}
      data-crystallize={crystallize ? "true" : undefined}
      data-layout-id={layoutId}
      {...(layoutId && sharedLayout ? { layoutId, layoutDependency: `${identity}:${placement}`, 
        // Between the card and the details it flies on its own; inside the list it rides its card.
        transition: placement === "detail" || returning.current === identityKey ? identityTransition(tier) : LIST_GLIDE,
        onLayoutAnimationStart: () => {
          if (placement !== "card" || returning.current !== identityKey) return;
          const card = element.current?.closest<HTMLElement>(".vx-instance-card");
          if (card) {
            elevatedCard.current = card;
            card.setAttribute("data-identity-flight", "");
          }
        },
        onLayoutAnimationComplete: () => { returning.current = undefined; restoreCard(); },
      } : {})}
      aria-hidden="true"
    >
      <InstanceIcon instance={instance} />
    </motion.span>
  );
}
