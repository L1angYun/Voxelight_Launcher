import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { motion } from "motion/react";
import { Plus } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Instance } from "../../lib/launcher";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { InstanceIcon } from "../../components/InstanceIcon";
import { Kbd } from "../../components/ui/Kbd";
import { SizeGlide } from "../../components/ui/SizeGlide";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { instanceVersionLine } from "./instanceSummary";
import "./home.css";

/**
 * The Home hotbar is the bottom twin of the window bar: one real bar-level
 * GlassSurface (never a CSS imitation), five circular instance slots and a
 * create slot. Slot 1 is always the current instance; keys 1–5 mirror the
 * visible order on Home only.
 */
export function HomeHotbar({
  instances,
  selectedId,
  onSelect,
  onCreate,
  disabled = false,
  hidden = false,
}: {
  instances: readonly Instance[];
  selectedId?: string;
  onSelect: (id: string) => void;
  onCreate: () => void;
  disabled?: boolean;
  hidden?: boolean;
}) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const [hovered, setHovered] = useState<string | null>(null);
  // Start at the first slot. Only the create button has a null id.
  const [focusId, setFocusId] = useState<string | null>();
  const [slotFocused, setSlotFocused] = useState(false);
  const slotRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const rootRef = useRef<HTMLDivElement>(null);
  // The tip stands over the slot it names. It keeps its words while it fades
  // out, and it glides from slot to slot only once it is already showing.
  const [tipX, setTipX] = useState<number | null>(null);
  const [lastTipId, setLastTipId] = useState<string | null>(null);
  const [tipWasOpen, setTipWasOpen] = useState(false);

  const slots = useMemo(() => {
    const current = instances.find(instance => instance.id === selectedId) ?? instances[0];
    if (!current) return [];
    const others = instances
      .filter(instance => instance.id !== current.id && !instance.hidden)
      .sort((a, b) => (b.lastPlayed ?? b.createdAt).localeCompare(a.lastPlayed ?? a.createdAt)
        || a.id.localeCompare(b.id))
      .slice(0, 4);
    return [current, ...others];
  }, [instances, selectedId]);

  // Disabled (a launch preparing) keeps the bar where it is, dimmed.
  const visible = !hidden && slots.length > 0;
  const totalStops = slots.length + 1;
  const focusIndex = slots.findIndex(instance => instance.id === focusId);
  const activeStop = focusId === null ? slots.length : Math.max(0, focusIndex);

  function focusAt(index: number) {
    const next = Math.max(0, Math.min(totalStops - 1, index));
    slotRefs.current[next]?.focus({ preventScroll: true });
  }

  function selectAt(index: number) {
    const instance = slots[index];
    if (!instance || disabled) return;
    onSelect(instance.id);
  }

  function onToolbarKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const key = event.key;
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(key)) return;
    event.preventDefault();
    const current = slotRefs.current.indexOf(document.activeElement as HTMLButtonElement);
    if (key === "Home") focusAt(0);
    else if (key === "End") focusAt(totalStops - 1);
    else focusAt(current + (key === "ArrowRight" ? 1 : -1));
  }

  useEffect(() => {
    if (!visible) return;
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || event.isComposing || event.ctrlKey || event.metaKey || event.altKey) return;
      if (!/^[1-5]$/.test(event.key)) return;
      const target = event.target;
      if (target instanceof Element
        && target.closest("input, textarea, select, [contenteditable='true'], [role='textbox']")) return;
      if (document.querySelector('[data-page-stage="home"][inert]')) return;
      if (document.querySelector("dialog[open], .vx-anchored-popup[data-present='true'], .vx-tour[data-present='true'], main[inert]")) return;
      const index = Number(event.key) - 1;
      if (index >= slots.length) return;
      event.preventDefault();
      selectAt(index);
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
    // selectAt reads the current render's slots/disabled/onSelect; the Home
    // owner recreates onSelect each render, so keep the listener on that commit.
  }, [disabled, onSelect, slots, visible]);

  const tipId = hovered ?? (slotFocused ? focusId : null);
  const tipIndex = slots.findIndex(instance => instance.id === tipId);
  const tip = slots[tipIndex];
  const tipOpen = Boolean(tip) && visible && !disabled;
  const shownIndex = tip ? tipIndex : slots.findIndex(instance => instance.id === lastTipId);
  const shown = slots[shownIndex];

  // The pointer or focus that opens the tip places it in the same update, so a
  // tip that was hidden appears over its slot instead of sliding there. A slot
  // that moves under an open tip (another instance chosen) takes the tip along.
  function aimTip(node: HTMLElement | null) {
    const root = rootRef.current;
    if (!node || !root) return;
    const slot = node.getBoundingClientRect();
    const box = root.getBoundingClientRect();
    // The rects are on screen; the tip is placed in the hotbar's own pixels,
    // which a larger window zooms (see --home-scale).
    const zoom = root.offsetWidth > 0 && box.width > 0 ? box.width / root.offsetWidth : 1;
    setTipX(Math.round((slot.left + slot.width / 2 - box.left) / zoom));
  }
  useLayoutEffect(() => {
    if (tipIndex >= 0) aimTip(slotRefs.current[tipIndex] ?? null);
  }, [tipIndex, slots]);
  useEffect(() => { if (tip) setLastTipId(tip.id); }, [tip]);
  useEffect(() => { setTipWasOpen(tipOpen); }, [tipOpen]);

  if (slots.length === 0) return null;

  return (
    <div
      className="vx-home-hotbar"
      data-visible={visible ? "true" : "false"}
      data-home-hotbar
      data-disabled={disabled ? "true" : undefined}
      // The slots show their own richer tip (name, version, key).
      data-no-tip
      ref={rootRef}
      inert={!visible ? true : undefined}
      onPointerLeave={() => setHovered(null)}
    >
      {shown ? (
        <div
          className="vx-home-hotbar__tip"
          role="tooltip"
          id="home-hotbar-tip"
          data-open={tipOpen ? "true" : "false"}
          data-glide={tipOpen && tipWasOpen ? "true" : "false"}
          style={tipX === null ? undefined : { "--home-hotbar-tip-x": `${tipX}px` } as CSSProperties}
        >
          <span className="vx-home-hotbar__tip-name">{shown.name}</span>
          <span className="vx-home-hotbar__tip-meta">{instanceVersionLine(shown, t)}</span>
          <Kbd>{shownIndex + 1}</Kbd>
        </div>
      ) : null}
      <GlassSurface variant="bar" className="vx-home-hotbar__bar">
        {/* A slot more or less: the bar widens or narrows with the slots sliding in it. */}
        <SizeGlide axis="width">
          <div
            className="vx-home-hotbar__slots"
            role="toolbar"
            aria-label={t("home:hotbar")}
            aria-orientation="horizontal"
            onKeyDown={onToolbarKeyDown}
          >
            {slots.map((instance, index) => (
              <motion.button
                key={instance.id}
                ref={node => { slotRefs.current[index] = node; }}
                type="button"
                layout={tier === "full"}
                transition={{ duration: tier === "full" ? MOTION.duration.slow : 0, ease: [0.23, 1, 0.32, 1] }}
                className="vx-home-hotbar__slot"
                data-instance-id={instance.id}
                data-current={instance.id === (selectedId ?? slots[0]?.id) ? "true" : undefined}
                aria-current={instance.id === (selectedId ?? slots[0]?.id) ? "true" : undefined}
                aria-disabled={disabled || undefined}
                aria-label={t("home:hotbarSlot", { name: instance.name, key: index + 1 })}
                aria-describedby={tipIndex === index ? "home-hotbar-tip" : undefined}
                tabIndex={index === activeStop ? 0 : -1}
                onMouseEnter={event => { setHovered(instance.id); aimTip(event.currentTarget); }}
                onFocus={event => { setFocusId(instance.id); setSlotFocused(true); aimTip(event.currentTarget); }}
                onBlur={() => { setSlotFocused(false); setHovered(null); }}
                onClick={() => selectAt(index)}
              >
                <span className="vx-home-hotbar__glyph" aria-hidden="true">
                  <InstanceIcon instance={instance} />
                </span>
              </motion.button>
            ))}
            <motion.button
              ref={node => { slotRefs.current[slots.length] = node; }}
              type="button"
              layout={tier === "full"}
              transition={{ duration: tier === "full" ? MOTION.duration.slow : 0, ease: [0.23, 1, 0.32, 1] }}
              className="vx-home-hotbar__slot vx-home-hotbar__slot--create"
              aria-label={t("home:createInstance")}
              aria-disabled={disabled || undefined}
              tabIndex={activeStop === slots.length ? 0 : -1}
              onMouseEnter={() => setHovered(null)}
              onFocus={() => setFocusId(null)}
              onBlur={() => setHovered(null)}
              onClick={() => { if (!disabled) onCreate(); }}
            >
              <Plus size={20} aria-hidden="true" />
            </motion.button>
          </div>
        </SizeGlide>
      </GlassSurface>
    </div>
  );
}
