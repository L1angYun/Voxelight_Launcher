import { useOverlayGlass } from "../../visual/glass/glassContext";
import { solveSurfaceTint } from "../../visual/glass/contrastTint";
import { sheet } from "../../visual/glass/levels";
import { setOverlayPresence } from "../../app/modalPresence";
import {
  startTransition,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import { LayoutGroup, usePresence } from "motion/react";
import { ChevronDown, ChevronUp } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Instance } from "../../lib/launcher";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { IconButton } from "../../components/ui/Button";
import { focusOrder } from "../../components/ui/focusOrder";
import { InstanceDetailPage, type InstanceDetailPageProps } from "./InstanceDetailPage";
import { InstanceDiscardGuardContext, type InstanceDiscardGuard } from "./instanceDiscardGuard";
import "./instance-detail-drawer.css";
/** Two frames past the exit transition, in case `transitionend` never arrives. */
const EXIT_FALLBACK_EXTRA_MS = 40;
/**
 * A running exit transition ends the drawer itself, however slowly frames come
 * (the Home world can hold one frame for a long time on its first entry). This
 * limit only lets the drawer go when the transition never ends, as in a hidden
 * window.
 */
const EXIT_STALL_LIMIT_MS = 1500;

const ARROW_BLOCKED_SELECTOR = [
  "input",
  "textarea",
  "select",
  '[contenteditable="true"]',
  '[role="combobox"]',
  '[role="listbox"]',
  '[role="option"]',
  '[role="slider"]',
  '[role="spinbutton"]',
  '[role="menu"]',
  '[role="menuitem"]',
  '[role="tablist"]',
  '[role="tab"]',
  ".vx-log-view",
  ".vx-game-log__viewport",
].join(", ");

const BLOCKING_OVERLAY_SELECTOR = [
  "dialog[open]",
  "[popover]:popover-open",
  '.vx-anchored-popup[data-present="true"]',
  '.vx-tour[data-present="true"]',
].join(", ");

/** jsdom tests assert the full drawer in the commit; the one-frame shell is a capture concern. */
function mountsContentImmediately(): boolean {
  return typeof navigator !== "undefined" && navigator.userAgent.includes("jsdom");
}

function hasBlockingOverlay(): boolean {
  try {
    return Boolean(document.querySelector(BLOCKING_OVERLAY_SELECTOR));
  } catch {
    // Fallback for test environments that do not implement `:popover-open`.
    return Boolean(document.querySelector(
      'dialog[open], .vx-anchored-popup[data-present="true"], .vx-tour[data-present="true"]',
    ));
  }
}

function isArrowNavigationBlocked(target: EventTarget | null): boolean {
  const candidates = [target, document.activeElement];
  return candidates.some((candidate) => candidate instanceof Element && Boolean(candidate.closest(ARROW_BLOCKED_SELECTOR)));
}

function prefersReducedMotion(): boolean {
  return typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export interface InstanceDetailDrawerProps {
  open: boolean;
  instance?: Instance;
  instances: readonly Instance[];
  runningInstanceIds?: ReadonlySet<string>;
  discardGuard: InstanceDiscardGuard;
  tabRequest?: InstanceDetailPageProps["tabRequest"];
  onIdentityReady: (drawer: HTMLElement) => void;
  onExitComplete: () => void;
  onClose: () => void;
  onSelectInstance: (id: string) => void;
  onChanged: () => Promise<void>;
  onLaunch: (instance: Instance) => void;
  /** Replaces the drawer with the full-page workspace without losing the instance. */
  onOpenFullPage?: InstanceDetailPageProps["onOpenFullPage"];
  onBrowseContent?: (instanceId: string) => void;
  onOpenSettings?: () => void;
}

export function InstanceDetailDrawer({
  open,
  instance,
  instances,
  runningInstanceIds,
  discardGuard,
  tabRequest,
  onIdentityReady,
  onExitComplete,
  onClose,
  onSelectInstance,
  onChanged,
  onLaunch,
  onOpenFullPage,
  onBrowseContent,
  onOpenSettings,
}: InstanceDetailDrawerProps) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const titleId = useId();
  const layoutGroupId = useId();
  const drawerRef = useRef<HTMLElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const anchorRef = useRef<HTMLSpanElement>(null);
  const snapshotRef = useRef<Instance | undefined>(instance);
  const wasOpenRef = useRef(false);
  const prevInstanceIdRef = useRef<string | undefined>(undefined);
  const pendingDirectionRef = useRef<"up" | "down" | null>(null);
  const requestedIdRef = useRef<string | undefined>(undefined);
  // Set while a closing drawer is still on screen: opening again reverses it
  // instead of mounting a new one, so the content needs its own entrance.
  const closingRef = useRef(false);
  const switchAnimationRef = useRef<Animation | null>(null);
  const openRef = useRef(open);

  const [mounted, setMounted] = useState(() => open && Boolean(instance));
  // The sheet (scrim + transforming panel + header/tabs) mounts in the click
  // frame. Overview wells, preflight, rings and logs are the expensive part;
  // they mount on the next frame, after the shell has started sliding.
  const [contentReady, setContentReady] = useState(mountsContentImmediately);
  const [portalTarget, setPortalTarget] = useState<HTMLElement | null>(null);
  useOverlayGlass(drawerRef, "sheet", mounted && Boolean(instance || snapshotRef.current), true, portalTarget);
  useLayoutEffect(() => {
    if (!open || contentReady) return;
    if (typeof requestAnimationFrame === "undefined") {
      setContentReady(true);
      return;
    }
    const frame = requestAnimationFrame(() => { if (openRef.current) setContentReady(true); });
    return () => cancelAnimationFrame(frame);
  }, [contentReady, open]);
  useLayoutEffect(() => {
    // Once the sheet is fully gone the next opening defers again; resetting
    // while it is still closing would flash the skeleton through the exit.
    if (!mounted && contentReady) setContentReady(mountsContentImmediately());
  }, [contentReady, mounted]);
  useLayoutEffect(() => {
    openRef.current = open;
    // An interrupted switch can render ahead of the user. Exit with the
    // instance whose content actually reached the screen.
    if (open && instance) snapshotRef.current = instance;
    else if (!mounted) snapshotRef.current = undefined;
  }, [instance, mounted, open]);
  const [liveAnnouncement, setLiveAnnouncement] = useState("");

  useLayoutEffect(() => {
    const host = anchorRef.current?.closest<HTMLElement>(".vx-app-body") ?? null;
    setPortalTarget((current) => (current === host ? current : host));
  }, [mounted, open]);

  // The Library stage that owns this drawer is leaving. This participant holds
  // that stage in AnimatePresence until the drawer has really unmounted: the
  // stage may only disappear after the drawer's own 80 ms exit transition has
  // ended (or its fallback fired), never on the page's exit clock alone.
  const [, holdStageUntilExit] = usePresence();
  useLayoutEffect(() => {
    const drawer = drawerRef.current;
    if (!mounted || !drawer) return;
    return () => {
      setOverlayPresence(drawer, false, true);
    };
  }, [mounted]);

  useLayoutEffect(() => {
    const drawer = drawerRef.current;
    if (!mounted || !drawer) return;
    setOverlayPresence(drawer, open);
  }, [mounted, open]);

  // Opening mounts at once. Closing keeps the drawer until its own exit
  // transition has finished, so it leaves the screen instead of popping away.
  useLayoutEffect(() => {
    if (open && instance) {
      setMounted(true);
      return;
    }
    if (!mounted) return;
    if (tier === "none") {
      setMounted(false);
      return;
    }
    const drawer = drawerRef.current;
    let finished = false;
    let raf = 0;
    const finish = () => {
      if (finished) return;
      finished = true;
      setMounted(false);
    };
    const onTransitionEnd = (event: TransitionEvent) => {
      if (event.target !== drawer) return;
      if (event.propertyName === "transform" || event.propertyName === "opacity") finish();
    };
    drawer?.addEventListener("transitionend", onTransitionEnd);
    const baseDelay = MOTION.duration.exit * 1000 + EXIT_FALLBACK_EXTRA_MS;
    let timer = window.setTimeout(finish, baseDelay);
    const checkAnimations = () => {
      if (finished) return;
      const running = typeof drawer?.getAnimations === "function"
        ? drawer.getAnimations().filter((animation) => animation.playState !== "finished")
        : [];
      if (running.length > 0) {
        window.clearTimeout(timer);
        timer = window.setTimeout(finish, EXIT_STALL_LIMIT_MS);
        void Promise.all(running.map((animation) => animation.finished)).then(finish, finish);
      }
    };
    if (typeof requestAnimationFrame === "function") {
      raf = requestAnimationFrame(checkAnimations);
    } else {
      checkAnimations();
    }
    return () => {
      finished = true;
      if (raf) cancelAnimationFrame(raf);
      drawer?.removeEventListener("transitionend", onTransitionEnd);
      window.clearTimeout(timer);
    };
  }, [instance, mounted, open, tier]);

  useLayoutEffect(() => {
    if (open || mounted) return;
    // Release the drawer's own hold first; the page's release is the one that
    // completes the outgoing stage, so it runs last.
    holdStageUntilExit?.();
    onExitComplete();
  }, [holdStageUntilExit, mounted, onExitComplete, open]);

  const activeInstance = open ? instance : snapshotRef.current;
  const activeId = activeInstance?.id;
  const currentIndex = activeId ? instances.findIndex((item) => item.id === activeId) : -1;
  const canPrevious = open && currentIndex > 0;
  const canNext = open && currentIndex >= 0 && currentIndex < instances.length - 1;

  // Unsaved instance settings ask before the drawer closes or switches.
  const whenDiscardAllowed = useCallback((action: () => void) => {
    const allowed = discardGuard.confirm();
    if (allowed === true) {
      action();
      return;
    }
    void allowed.then((ok) => {
      if (ok && openRef.current) action();
    });
  }, [discardGuard]);

  const stepInstance = useCallback((delta: -1 | 1) => {
    if (!open || currentIndex < 0) return;
    const requestedIndex = instances.findIndex((item) => item.id === requestedIdRef.current);
    const nextIndex = (requestedIndex < 0 ? currentIndex : requestedIndex) + delta;
    const next = instances[nextIndex];
    if (!next) return;
    whenDiscardAllowed(() => {
      pendingDirectionRef.current = delta < 0 ? "up" : "down";
      requestedIdRef.current = next.id;
      startTransition(() => {
        setLiveAnnouncement(t("library:drawer.switched", { name: next.name }));
        onSelectInstance(next.id);
      });
    });
  }, [currentIndex, instances, onSelectInstance, open, t, whenDiscardAllowed]);

  // The content panel swaps in place: it never restarts from transparent, and
  // the header, switcher and tab rail stay mounted so focus stays where it was.
  const playSwitch = useCallback((direction: "up" | "down") => {
    switchAnimationRef.current?.cancel();
    switchAnimationRef.current = null;
    if (tier !== "full" || prefersReducedMotion()) return;
    const panel = drawerRef.current?.querySelector<HTMLElement>(".vx-detail-workspace");
    if (!panel || typeof panel.animate !== "function") return;
    const tokens = getComputedStyle(panel);
    const startOpacity = Number.parseFloat(tokens.getPropertyValue("--opacity-decor-strong")) || 1;
    const shift = tokens.getPropertyValue("--space-2").trim() || "0px";
    const offset = direction === "down" ? shift : `calc(${shift} * -1)`;
    const animation = panel.animate([
      { opacity: startOpacity, transform: `translateY(${offset})` },
      { opacity: 1, transform: "none" },
    ], {
      duration: MOTION.duration.content * 1000,
      easing: `cubic-bezier(${MOTION.ease.join(", ")})`,
    });
    switchAnimationRef.current = animation;
    animation.onfinish = () => {
      if (switchAnimationRef.current === animation) switchAnimationRef.current = null;
    };
  }, [tier]);

  // Turning the motion off stops what still moves.
  useEffect(() => () => switchAnimationRef.current?.cancel(), [tier]);

  useLayoutEffect(() => {
    if (!open || !instance) {
      wasOpenRef.current = false;
      prevInstanceIdRef.current = undefined;
      pendingDirectionRef.current = null;
      requestedIdRef.current = undefined;
      closingRef.current = mounted;
      setLiveAnnouncement("");
      return;
    }
    if (!mounted) return;
    const firstOpen = !wasOpenRef.current;
    const switched = !firstOpen && prevInstanceIdRef.current !== instance.id;
    wasOpenRef.current = true;
    prevInstanceIdRef.current = instance.id;

    if (firstOpen) {
      // Batch all geometry reads before DOM writes (scrollTop reset & focus).
      if (drawerRef.current) onIdentityReady(drawerRef.current);
      const heading = document.getElementById(titleId);
      if (scrollRef.current && scrollRef.current.scrollTop !== 0) {
        scrollRef.current.scrollTop = 0;
      }
      (heading ?? drawerRef.current)?.focus({ preventScroll: true });
      // A fresh drawer fades its content in as the panel mounts; a reversed
      // closing drawer keeps its panel, so it plays the same swap as a switch.
      if (closingRef.current) playSwitch("down");
      closingRef.current = false;
      return;
    }
    if (!switched) return;

    const direction = pendingDirectionRef.current ?? "down";
    pendingDirectionRef.current = null;
    if (scrollRef.current) scrollRef.current.scrollTop = 0;

    // The header and switcher stay mounted, so focus normally stays put. It
    // moves to the title only when its element left (content that was swapped
    // out) or became disabled (a chevron at either end of the list).
    const drawer = drawerRef.current;
    const active = document.activeElement;
    const focusLostOrDisabled = !active
      || active === document.body
      || !drawer?.contains(active)
      || (active instanceof HTMLButtonElement && active.disabled);
    if (focusLostOrDisabled) {
      const heading = document.getElementById(titleId);
      (heading ?? drawer)?.focus({ preventScroll: true });
    }
    playSwitch(direction);
  }, [instance, mounted, onIdentityReady, open, playSwitch, titleId]);

  const handleCloseAction = useCallback(() => {
    if (!open) return;
    whenDiscardAllowed(onClose);
  }, [onClose, open, whenDiscardAllowed]);

  const stepFocus = useCallback((backwards: boolean) => {
    const drawer = drawerRef.current;
    if (!drawer) return;
    const items = focusOrder(drawer);
    // The drawer scrolls on its own: the control that takes the focus is
    // brought into view there, and nothing around the drawer moves.
    const focusItem = (item: HTMLElement) => {
      item.focus({ preventScroll: true });
      if (scrollRef.current?.contains(item)) item.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    };
    if (!items.length) {
      drawer.focus({ preventScroll: true });
      return;
    }
    const active = document.activeElement as HTMLElement | null;
    const currentPos = active ? items.indexOf(active) : -1;
    if (currentPos < 0) {
      const direction = backwards ? Node.DOCUMENT_POSITION_PRECEDING : Node.DOCUMENT_POSITION_FOLLOWING;
      const candidates = backwards ? [...items].reverse() : items;
      const next = active && drawer.contains(active)
        ? candidates.find((item) => active.compareDocumentPosition(item) & direction)
        : undefined;
      focusItem(next ?? (backwards ? items[items.length - 1] : items[0]));
      return;
    }
    focusItem(items[(currentPos + (backwards ? items.length - 1 : 1)) % items.length]);
  }, []);

  const waitingTabs = useRef<{ from: Element | null; steps: number } | null>(null);
  const processKeyDown = useCallback((event: KeyboardEvent | ReactKeyboardEvent<HTMLElement>) => {
    if (!open || event.defaultPrevented || hasBlockingOverlay()) return;

    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      handleCloseAction();
      return;
    }

    if ((event.key === "ArrowUp" || event.key === "ArrowDown")
      && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey
      && !(event as KeyboardEvent).isComposing) {
      if (isArrowNavigationBlocked(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      stepInstance(event.key === "ArrowUp" ? -1 : 1);
      return;
    }

    if (event.key === "Tab") {
      const drawer = drawerRef.current;
      if (!drawer) return;
      event.preventDefault();
      if (!event.shiftKey && drawer.querySelector(".vx-detail-workspace[inert]")) {
        // The section of the tab that was just chosen comes after the last one
        // has left. Every press until then counts, unless the focus went elsewhere.
        const from = document.activeElement;
        if (waitingTabs.current?.from === from) {
          waitingTabs.current.steps += 1;
          return;
        }
        const waiting = { from, steps: 1 };
        waitingTabs.current = waiting;
        const wait = (tries: number) => window.setTimeout(() => {
          if (waitingTabs.current !== waiting) return;
          if (document.activeElement === from && tries > 0 && drawer.querySelector(".vx-detail-workspace[inert]")) {
            wait(tries - 1);
            return;
          }
          waitingTabs.current = null;
          if (document.activeElement !== from) return;
          for (let step = 0; step < waiting.steps; step += 1) stepFocus(false);
        }, EXIT_FALLBACK_EXTRA_MS);
        wait(8);
        return;
      }
      // The section can be there before the first press was carried out.
      const waiting = waitingTabs.current;
      waitingTabs.current = null;
      if (waiting && waiting.from === document.activeElement) for (let step = 0; step < waiting.steps; step += 1) stepFocus(false);
      stepFocus(event.shiftKey);
    }
  }, [handleCloseAction, open, stepFocus, stepInstance]);

  useEffect(() => {
    if (!open) return;
    const onDocumentKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const drawer = drawerRef.current;
      if (drawer && event.target instanceof Node && drawer.contains(event.target)) return;
      if (event.key === "Escape" || event.key === "ArrowUp" || event.key === "ArrowDown") {
        processKeyDown(event);
      }
    };
    document.addEventListener("keydown", onDocumentKeyDown);
    return () => document.removeEventListener("keydown", onDocumentKeyDown);
  }, [open, processKeyDown]);

  const initialSheetTint = useMemo(() => {
    if (!mounted || !activeInstance || typeof window === "undefined") return undefined;
    const theme = document.documentElement.dataset.theme === "light" ? "light" : "dark";
    const vw = Math.max(1, window.innerWidth || 1280);
    const vh = Math.max(1, window.innerHeight || 720);
    const width = Math.min(vw, Math.max(760, Math.min(1080, vw * 0.72)));
    return solveSurfaceTint({
      level: sheet,
      theme,
      rect: { x: vw - width, y: 82, width, height: Math.max(1, vh - 82) },
    }).alpha.toFixed(3);
  }, [activeInstance, mounted]);

  if (!mounted || !activeInstance) {
    return <span ref={anchorRef} hidden aria-hidden="true" />;
  }

  const switcher = instances.length > 1 && currentIndex >= 0 ? (
    <div
      className="vx-detail-drawer__switcher"
      role="group"
      aria-label={t("library:drawer.switchInstance")}
    >
      <IconButton
        size="sm"
        label={t("library:drawer.previousInstance")}
        icon={<ChevronUp />}
        disabled={!canPrevious}
        onClick={() => stepInstance(-1)}
      />
      <span className="vx-detail-drawer__position" aria-hidden="true">
        {t("library:drawer.position", { index: currentIndex + 1, total: instances.length })}
      </span>
      <IconButton
        size="sm"
        label={t("library:drawer.nextInstance")}
        icon={<ChevronDown />}
        disabled={!canNext}
        onClick={() => stepInstance(1)}
      />
    </div>
  ) : null;

  const drawerNode = (
    <LayoutGroup id={layoutGroupId} inherit={false}>
      <div
        className="vx-detail-drawer-layer"
        data-state={open ? "open" : "closing"}
        data-motion-tier={tier}
        data-portalled={portalTarget ? "true" : undefined}
        inert={!open || undefined}
        aria-hidden={!open || undefined}
      >
        <div
          className="vx-detail-drawer__scrim"
          aria-hidden="true"
          onClick={handleCloseAction}
        />
        <section
          ref={drawerRef}
          role="dialog"
          aria-modal="true"
          aria-labelledby={titleId}
          className="vx-detail-drawer"
          style={{
            "--vx-glass-tint": initialSheetTint,
            "--vx-sheet-min-tint": Math.min(sheet.tint.dark[0], sheet.tint.light[0]),
            "--vx-sheet-blur": sheet.blur,
            "--vx-sheet-radius": sheet.radius,
            "--shadow-overlay-sheet": sheet.shadow,
          } as React.CSSProperties}
          tabIndex={-1}
          onKeyDown={processKeyDown}
        >
          <span className="sr-only" aria-live="polite" aria-atomic="true">{liveAnnouncement}</span>
          <div ref={scrollRef} className="vx-detail-drawer__scroll">
            <div className="vx-detail-drawer__body">
              <InstanceDiscardGuardContext.Provider value={discardGuard}>
                <InstanceDetailPage
                  mode="drawer"
                  titleId={titleId}
                  headerSwitcher={switcher}
                  deferContent={!contentReady}
                  tabRequest={tabRequest}
                  instance={activeInstance}
                  running={runningInstanceIds?.has(activeInstance.id) ?? false}
                  onBack={handleCloseAction}
                  onDeleted={onClose}
                  onChanged={onChanged}
                  onLaunch={() => onLaunch(activeInstance)}
                  onOpenFullPage={onOpenFullPage ? (tab, report) => whenDiscardAllowed(() => onOpenFullPage(tab, report)) : undefined}
                  onBrowseContent={onBrowseContent ? () => onBrowseContent(activeInstance.id) : undefined}
                  onOpenSettings={onOpenSettings}
                />
              </InstanceDiscardGuardContext.Provider>
            </div>
          </div>
        </section>
      </div>
    </LayoutGroup>
  );

  return (
    <>
      <span ref={anchorRef} hidden aria-hidden="true" />
      {portalTarget ? createPortal(drawerNode, portalTarget) : drawerNode}
    </>
  );
}
