import { Fragment, useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type AriaAttributes, type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown } from "lucide-react";
import { useAppearance } from "../../app/AppearanceProvider";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { prewarmGlassMap } from "../../visual/glass/refractionImage";
import { cn } from "../../lib/utils";
import { useJellyControl } from "./useJellyControl";
import { useMotionTier } from "../../design/useMotionTier";
import { menu } from "../../visual/glass/levels";
import { afterOverlayExit } from "../../app/modalPresence";
import "./AnchoredListbox.css";

export interface ListboxOption {
  value: string; label: string; metadata?: string; metadataTitle?: string; icon?: ReactNode; disabled?: boolean;
  dataAttributes?: Record<`data-${string}`, string>;
  /** A heading shown above the first of consecutive options that share it. Only a label: it is never chosen or focused. */
  group?: string;
}
export interface AnchoredListboxProps extends AriaAttributes {
  value: string; onChange: (value: string) => void; options: ListboxOption[];
  onOpenChange?: (open: boolean) => void;
  disabled?: boolean; required?: boolean; id?: string; className?: string;
  triggerClassName?: string; popupClassName?: string; embedded?: boolean; minimumMenuWidth?: number;
  material?: "flat" | "glass";
  /** Show the chosen option's metadata under its label in the closed control (the menu always shows it). */
  showSelectedMetadata?: boolean;
  /** One-line closed control: the value leads and its metadata sits at the inline end. */
  compact?: boolean;
  /** Fixed one-line label for the closed trigger, overriding the selected option's label. */
  triggerLabel?: string;
  /** Custom leading icon for the closed trigger, overriding the selected option's icon. */
  triggerIcon?: ReactNode;
  /** Tooltip for the closed trigger, when its text alone does not say what it does. */
  triggerTitle?: string;
}
/** The window edge a popup is laid out from: its top, or its bottom for a panel that grows upwards. */
interface Placement { left: number; top?: number; bottom?: number; width: number; maxHeight: number; anchorX: number; side: "top" | "bottom" }

interface AnchorOptions {
  triggerRef: RefObject<HTMLButtonElement | null>;
  count: number;
  row: "sm" | "md" | "lg";
  minimumWidth?: number;
  align?: "start" | "end";
  onClose?: (pointer: boolean) => void;
  onExit?: () => void;
}

function readLength(style: CSSStyleDeclaration, token: string, fallback: number) {
  return Number.parseFloat(style.getPropertyValue(token)) || fallback;
}

/**
 * Calls `position` once per frame until the trigger's rect has been unchanged
 * for two frames, capped at 400 ms. ResizeObserver does not fire for transform
 * animations, so this keeps a popup at its gap while the trigger rises into
 * place (the Home dock's entry). Returns the frame canceller.
 */
export function followTriggerRect(readTrigger: () => HTMLElement | null, position: () => void): () => void {
  let frame: number | undefined;
  let stableFrames = 0;
  let previous: { left: number; top: number; right: number; bottom: number } | null = null;
  const startedAt = performance.now();
  const follow = () => {
    const trigger = readTrigger();
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const unchanged = previous !== null
      && rect.left === previous.left && rect.top === previous.top
      && rect.right === previous.right && rect.bottom === previous.bottom;
    stableFrames = unchanged ? stableFrames + 1 : 0;
    previous = { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom };
    position();
    if (stableFrames >= 2 || performance.now() - startedAt >= 400) return;
    frame = requestAnimationFrame(follow);
  };
  if (typeof requestAnimationFrame === "function") frame = requestAnimationFrame(follow);
  return () => {
    if (frame !== undefined) cancelAnimationFrame(frame);
  };
}

export function useAnchoredPopup({ triggerRef, count, row, minimumWidth = 280, align = "start", onClose, onExit }: AnchorOptions) {
  const { tier } = useMotionTier();
  const popupRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLElement>(null);
  const openRef = useRef(false);
  const [open, setOpen] = useState(false);
  const [portalRoot, setPortalRoot] = useState<HTMLElement | null>(null);
  const [placement, setPlacement] = useState<Placement | null>(null);
  // Which side the menu opens on, known before it opens, so the trigger's
  // chevron can point there while closed and turn back once open.
  const [side, setSide] = useState<Placement["side"]>("bottom");
  const callbacks = useRef({ onClose, onExit });
  const prewarmSize = useRef("");
  const prewarmCleanup = useRef<(() => void) | undefined>(undefined);
  useLayoutEffect(() => { callbacks.current = { onClose, onExit }; }, [onClose, onExit]);

  const measure = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger) return null;
    const rect = trigger.getBoundingClientRect();
    const style = getComputedStyle(document.documentElement);
    const margin = readLength(style, "--space-4", 16);
    const gap = readLength(style, "--space-2", 8);
    const rowHeight = readLength(style, `--row-${row}`, { sm: 36, md: 44, lg: 56 }[row]);
    const maxPopupHeight = readLength(style, "--overlay-popup-max-height", 360);
    const chrome = 2 * gap + 2; // Glass padding and the two borders.
    if (rect.bottom <= margin || rect.top >= window.innerHeight - margin || rect.right <= margin || rect.left >= window.innerWidth - margin) return null;
    const width = Math.min(Math.max(rect.width, minimumWidth), Math.max(0, window.innerWidth - margin * 2));
    const naturalHeight = Math.min(maxPopupHeight, (scrollRef.current?.scrollHeight || count * rowHeight) + chrome);
    const below = Math.max(0, window.innerHeight - margin - rect.bottom - gap);
    const above = Math.max(0, rect.top - margin - gap);
    const side = below >= naturalHeight || below >= above ? "bottom" : "top";
    const maxHeight = Math.min(maxPopupHeight, side === "bottom" ? below : above);
    const height = Math.min(naturalHeight, maxHeight);
    const alignEnd = (align === "end") !== (getComputedStyle(trigger).direction === "rtl");
    const left = Math.max(margin, Math.min(alignEnd ? rect.right - width : rect.left, window.innerWidth - margin - width));
    return {
      height,
      placement: { left, width, maxHeight, side,
        top: Math.max(margin, side === "bottom" ? rect.bottom + gap : rect.top - gap - height),
        anchorX: Math.max(0, Math.min(width, rect.left + rect.width / 2 - left)) } satisfies Placement,
    };
  }, [align, count, minimumWidth, row, triggerRef]);

  const prewarm = useCallback((size = measure()) => {
    if (size) setSide(size.placement.side);
    if (!size || triggerRef.current?.closest(".vx-glass-provider")?.getAttribute("data-glass-mode") !== "full") return;
    const width = Math.round(size.placement.width);
    const height = Math.round(size.height);
    const key = `${width}x${height}`;
    if (key === prewarmSize.current) return;
    prewarmSize.current = key;
    prewarmCleanup.current?.();
    prewarmCleanup.current = prewarmGlassMap({
      width, height,
      radius: menu.radiusFallbackPx, bevel: menu.edgeWidthPx,
    });
  }, [measure, triggerRef]);
  useLayoutEffect(() => () => prewarmCleanup.current?.(), []);

  /** Re-reads which side the menu would open on, while it is closed. */
  const predictSide = useCallback(() => {
    if (openRef.current) return;
    const size = measure();
    if (size) setSide(size.placement.side);
  }, [measure]);

  const show = useCallback(() => {
    if (openRef.current) return;
    const size = measure();
    if (!size) return;
    prewarm(size);
    const trigger = triggerRef.current;
    setPortalRoot(trigger?.closest<HTMLDialogElement>("dialog[open]") ?? trigger?.closest<HTMLElement>(".vx-glass-provider") ?? document.body);
    setPlacement(size.placement);
    setSide(size.placement.side);
    openRef.current = true;
    setOpen(true);
  }, [measure, prewarm, triggerRef]);
  const close = useCallback((pointer = false) => {
    if (!openRef.current) return;
    openRef.current = false;
    setOpen(false);
    callbacks.current.onClose?.(pointer);
  }, []);

  useLayoutEffect(() => {
    const popup = popupRef.current;
    if (!popup) return;
    if (open) {
      popup.showPopover?.();
      return;
    }
    popup.hidePopover?.();
    const surface = popup.querySelector<HTMLElement>(".vx-overlay-motion") ?? popup;
    return afterOverlayExit(surface, () => {
      setPortalRoot(null);
      callbacks.current.onExit?.();
    }, tier === "none" ? 0 : undefined);
  }, [open, portalRoot, tier]);

  useLayoutEffect(() => {
    if (!open) return;
    const position = () => {
      const size = measure();
      if (!size) { close(); return; }
      const next: Placement = size.placement;
      setSide(next.side);
      setPlacement(previous => previous && Object.keys(next).every(key => previous[key as keyof Placement] === next[key as keyof Placement]) ? previous : next);
    };
    const outside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!triggerRef.current?.contains(target) && !popupRef.current?.contains(target)) close(true);
    };
    const scroll = (event: Event) => { if (!(event.target instanceof Node) || !popupRef.current?.contains(event.target)) position(); };
    position();
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("resize", position);
    window.addEventListener("scroll", scroll, true);
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(position);
    if (triggerRef.current) observer?.observe(triggerRef.current);
    if (scrollRef.current) observer?.observe(scrollRef.current);
    // A menu can open while its trigger is still rising into place (the Home
    // dock's entry); keep the popup at its gap for the rest of the rise.
    const stopFollowing = followTriggerRect(() => triggerRef.current, position);
    return () => {
      stopFollowing();
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("resize", position);
      window.removeEventListener("scroll", scroll, true);
      observer?.disconnect();
    };
  }, [close, measure, open, triggerRef]);
  return { open, openRef, show, close, prewarm, predictSide, portalRoot, placement, side, popupRef, scrollRef };
}

export function AnchoredPopup({ popup, id, className, children }: {
  popup: ReturnType<typeof useAnchoredPopup>; id?: string; className?: string; children: ReactNode;
}) {
  const { open, popupRef, portalRoot, placement } = popup;
  if (!portalRoot || !placement) return null;
  return createPortal(<div ref={popupRef} id={id} popover="manual" className={cn("vx-anchored-popup", className)}
    data-placement={placement.side} data-present={open} inert={!open || undefined} aria-hidden={!open || undefined}
    style={{
      position: "fixed", left: placement.left, top: placement.top, bottom: placement.bottom, width: placement.width,
      "--popup-max-height": `${placement.maxHeight}px`,
      "--popup-origin": `${placement.anchorX}px ${placement.side === "top" ? "bottom" : "top"}`,
    } as CSSProperties}
    onPointerDown={(event) => event.stopPropagation()}>{children}</div>, portalRoot);
}

function SelectSurface({ glass, className, children }: { glass: boolean; className: string; children: ReactNode }) {
  return glass ? <GlassSurface variant="control" className={className}>{children}</GlassSurface>
    : <div className={cn(className, "vx-select-flat-surface")}>{children}</div>;
}

export function AnchoredListbox({ value, onChange, onOpenChange, options, disabled = false, required, id, className,
  triggerClassName, popupClassName, embedded = false, minimumMenuWidth = 280, material = "flat", showSelectedMetadata = true,
  compact = false, triggerLabel, triggerIcon, triggerTitle,
  "aria-label": label, "aria-describedby": describedBy, ...aria }: AnchoredListboxProps) {
  const { effects, reducedMotion, reducedTransparency, highContrast } = useAppearance();
  const staticMotion = effects !== "full" || reducedMotion || reducedTransparency || highContrast;
  const jelly = useJellyControl<HTMLDivElement>(staticMotion || material === "flat");
  const generatedId = useId();
  const buttonId = id ?? `select-${generatedId}`;
  const listId = `${buttonId}-listbox`;
  const valueId = `${buttonId}-value`;
  const triggerRef = useRef<HTMLButtonElement>(null);
  const triggerValueRef = useRef<HTMLSpanElement>(null);
  const triggerMetaRef = useRef<HTMLSpanElement>(null);
  const [valueTruncated, setValueTruncated] = useState(false);
  const [metaTruncated, setMetaTruncated] = useState(false);
  const search = useRef({ value: "", time: -Infinity });
  const [activeIndex, setActiveIndex] = useState(0);
  const openChangeRef = useRef(onOpenChange);
  const announcedOpen = useRef(false);
  const notifyOpen = useCallback((next: boolean) => {
    if (announcedOpen.current === next) return;
    announcedOpen.current = next;
    openChangeRef.current?.(next);
  }, []);
  useLayoutEffect(() => { openChangeRef.current = onOpenChange; }, [onOpenChange]);
  const popup = useAnchoredPopup({
    triggerRef, count: options.length, row: options.some(option => option.metadata || option.icon) ? "lg" : "md",
    minimumWidth: minimumMenuWidth,
    onClose: (pointer) => { if (!pointer || staticMotion) notifyOpen(false); },
    onExit: () => notifyOpen(false),
  });
  const { open, openRef, show, close, placement, popupRef, scrollRef: listRef } = popup;
  // A select opens below unless there is more room above; its chevron shows
  // that side before it opens. Read before the first paint, so the chevron
  // never turns on arrival, then kept current on resize and scroll, once per
  // frame (every trigger's reads share one layout).
  const { predictSide } = popup;
  useLayoutEffect(() => predictSide(), [predictSide]);
  useEffect(() => {
    if (typeof requestAnimationFrame !== "function") return;
    let frame: number | undefined;
    const predict = () => {
      if (frame !== undefined) return;
      frame = requestAnimationFrame(() => { frame = undefined; predictSide(); });
    };
    window.addEventListener("resize", predict);
    window.addEventListener("scroll", predict, { capture: true, passive: true });
    return () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
      window.removeEventListener("resize", predict);
      window.removeEventListener("scroll", predict, { capture: true });
    };
  }, [predictSide]);
  // A label around a native select only focuses it. The browser clicks this
  // button instead, so reading a hint inside the label would open the list.
  useEffect(() => {
    const trigger = triggerRef.current;
    const host = trigger?.closest("label");
    if (!trigger || !host) return;
    const focusOnly = (event: MouseEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      if (!target || trigger.contains(target) || target.closest("a, button, input")) return;
      event.preventDefault();
      if (!target.closest('[role="listbox"]') && !trigger.disabled) trigger.focus();
    };
    host.addEventListener("click", focusOnly);
    return () => host.removeEventListener("click", focusOnly);
  }, []);
  useLayoutEffect(() => {
    if (open) notifyOpen(true);
    else search.current = { value: "", time: -Infinity };
  }, [notifyOpen, open]);
  useLayoutEffect(() => () => notifyOpen(false), [notifyOpen]);
  const enabled = options.flatMap((option, index) => option.disabled ? [] : [index]);
  const unavailable = disabled || enabled.length === 0;
  const selectedIndex = options.findIndex((option) => option.value === value);
  const selected = options[selectedIndex];
  const triggerLabelText = triggerLabel ?? selected?.label ?? value;
  const describedSelection = triggerLabel && selected ? selected.label : undefined;
  const triggerIconNode = triggerIcon ?? selected?.icon;
  const triggerMetaText = triggerLabel ? undefined : (showSelectedMetadata ? selected?.metadata : undefined);
  const triggerMetaTitle = triggerLabel ? undefined : (showSelectedMetadata ? selected?.metadataTitle ?? selected?.metadata : undefined);
  const measureTriggerTruncation = useCallback(() => {
    if (triggerRef.current?.closest("dialog:not([open])")) return;
    const valueEl = triggerValueRef.current;
    const metaEl = triggerMetaRef.current;
    setValueTruncated(Boolean(valueEl && valueEl.scrollWidth > valueEl.clientWidth));
    setMetaTruncated(Boolean(metaEl && metaEl.scrollWidth > metaEl.clientWidth));
  }, []);
  useEffect(() => {
    measureTriggerTruncation();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measureTriggerTruncation);
    if (triggerValueRef.current) observer?.observe(triggerValueRef.current);
    if (triggerMetaRef.current) observer?.observe(triggerMetaRef.current);
    window.addEventListener("resize", measureTriggerTruncation);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", measureTriggerTruncation);
    };
  }, [measureTriggerTruncation, triggerLabelText, triggerMetaText]);
  const active = enabled.includes(activeIndex) ? activeIndex : enabled.find((index) => index >= activeIndex) ?? enabled.at(-1) ?? -1;
  function openAt(index: number) {
    if (unavailable) return;
    setActiveIndex(enabled.includes(index) ? index : enabled[0]);
    show();
  }
  function choose(index: number, restoreFocus = true, pointer = false) {
    if (unavailable || !options[index] || options[index].disabled) return;
    onChange(options[index].value); close(pointer);
    if (restoreFocus && document.activeElement !== triggerRef.current) triggerRef.current?.focus({ preventScroll: true });
  }
  useLayoutEffect(() => { if (unavailable && openRef.current) close(); }, [close, openRef, unavailable]);
  useLayoutEffect(() => {
    const list = listRef.current;
    const option = list?.querySelector<HTMLElement>('[role="option"][data-active="true"]');
    if (!open || !list || !option) return;
    if (option.offsetTop < list.scrollTop) list.scrollTop = option.offsetTop;
    else if (option.offsetTop + option.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = option.offsetTop + option.offsetHeight - list.clientHeight;
  }, [active, open, placement?.maxHeight]);
  function onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (unavailable) return;
    const key = event.key;
    if (key === "Tab") { if (openRef.current) choose(active, false); return; }
    if (key === "Escape") { if (openRef.current) { event.preventDefault(); event.stopPropagation(); close(); } return; }
    if (key === "ArrowDown" || key === "ArrowUp") {
      event.preventDefault();
      if (event.altKey && key === "ArrowUp" && openRef.current) choose(active);
      else if (!openRef.current) openAt(selectedIndex);
      else setActiveIndex(enabled[Math.max(0, Math.min(enabled.length - 1, enabled.indexOf(active) + (key === "ArrowDown" ? 1 : -1)))]);
      return;
    }
    if (key === "Home" || key === "End") { event.preventDefault(); openAt(key === "Home" ? enabled[0] : enabled[enabled.length - 1]); return; }
    if (key === "Enter" || key === " ") { event.preventDefault(); if (openRef.current) choose(active); else openAt(selectedIndex); return; }
    if (key.length !== 1 || event.altKey || event.ctrlKey || event.metaKey || event.nativeEvent.isComposing) return;
    event.preventDefault();
    const time = performance.now();
    const character = key.toLocaleLowerCase();
    const fresh = time - search.current.time > 700;
    const buffer = fresh ? character : search.current.value + character;
    const repeated = [...buffer].every((letter) => letter === character);
    const prefix = repeated ? character : buffer;
    const current = openRef.current ? active : selectedIndex;
    const start = fresh || repeated ? current + 1 : current;
    search.current = { value: buffer, time };
    for (let offset = 0; offset < options.length; offset += 1) {
      const index = (Math.max(0, start) + offset) % options.length;
      if (!options[index].disabled && options[index].label.toLocaleLowerCase().startsWith(prefix)) { openAt(index); return; }
    }
    if (!openRef.current) openAt(selectedIndex);
  }
  const button = <button {...aria} ref={triggerRef} id={buttonId} type="button" role="combobox"
    className={cn("vx-select__button", triggerClassName)} data-has-icon={Boolean(triggerIconNode)} title={triggerTitle}
    data-opens={popup.side === "top" ? "up" : "down"}
    aria-label={label} aria-describedby={[valueId, describedBy].filter(Boolean).join(" ")} aria-haspopup="listbox"
    aria-expanded={open} aria-controls={open ? listId : undefined} aria-activedescendant={open && active >= 0 ? `${listId}-${active}` : undefined}
    aria-required={required || aria["aria-required"]} disabled={unavailable}
    onClick={(event) => openRef.current ? close(event.detail > 0) : openAt(selectedIndex)} onKeyDown={onKeyDown}
    onPointerEnter={() => { measureTriggerTruncation(); popup.prewarm(); }}
    onFocus={() => { measureTriggerTruncation(); popup.prewarm(); }}
    onBlur={(event) => { if (openRef.current && !popupRef.current?.contains(event.relatedTarget as Node | null)) close(); }}>
    {triggerIconNode}<span className="vx-select__text" id={valueId}>
      <span ref={triggerValueRef} className="vx-select__value" aria-hidden={describedSelection ? true : undefined}
        title={valueTruncated ? triggerLabelText : undefined}>{triggerLabelText}</span>
      {describedSelection ? <span className="sr-only">{describedSelection}</span> : null}
      {triggerMetaText ? <span ref={triggerMetaRef} className="vx-select__metadata" title={metaTruncated ? triggerMetaTitle : undefined}>{triggerMetaText}</span> : null}
    </span><ChevronDown className="vx-select__chevron vx-disclosure-chevron" size={16} aria-hidden="true" />
  </button>;
  return <div className={cn("vx-select", `vx-select--${material}`, embedded && "vx-select--embedded", className)}
    data-compact={compact || undefined} ref={embedded ? undefined : jelly.ref} {...(embedded ? {} : jelly.handlers)}>
    {embedded ? button : <SelectSurface glass={material === "glass"} className="vx-select__surface">{button}</SelectSurface>}
    <AnchoredPopup popup={popup} className={cn("vx-listbox-popover", popupClassName)}>
      <GlassSurface variant="menu" className="vx-listbox-surface vx-overlay-motion">
        <ul ref={element => { listRef.current = element; }} id={listId} role="listbox" aria-label={label} className="vx-select__listbox vx-anchored-popup__scroll">
          {options.map((option, index) => <Fragment key={option.value}>
            {option.group && option.group !== options[index - 1]?.group
              ? <li role="presentation" aria-hidden="true" className="vx-select__group">{option.group}</li> : null}
            <li {...option.dataAttributes} id={`${listId}-${index}`} role="option"
            aria-selected={index === selectedIndex} aria-disabled={option.disabled || undefined} data-active={index === active}
            data-value={option.value} data-has-icon={Boolean(option.icon)} className="vx-select__option"
            onPointerDown={(event) => event.preventDefault()}
            onPointerMove={(event) => { if (!option.disabled && (event.pointerType === "mouse" || event.pointerType === "pen")) setActiveIndex(index); }}
            onClick={(event) => choose(index, true, event.detail > 0)}>
            {option.icon}<span className="vx-select__text"><span className="vx-select__value" title={option.label}>{option.label}</span>
              {option.metadata ? <span className="vx-select__metadata" title={option.metadataTitle ?? option.metadata}>{option.metadata}</span> : null}</span>
            {index === selectedIndex ? <Check size={16} data-selected-mark aria-hidden="true" /> : null}
          </li></Fragment>)}
        </ul>
      </GlassSurface>
    </AnchoredPopup>
  </div>;
}
