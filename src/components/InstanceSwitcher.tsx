import { useCallback, useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Instance } from "../lib/launcher";
import { ICON } from "../design/icons";
import { loaderDisplayName, loaderText } from "../lib/formatters";
import { GameVersion } from "../lib/useInstanceGameVersion";
import { GlassSurface } from "../visual/glass/GlassSystem";
import { InstanceIcon } from "./InstanceIcon";
import { AnchoredPopup, followTriggerRect, useAnchoredPopup } from "./ui/AnchoredListbox";
import { Button } from "./ui/Button";
import { EmptyState } from "./ui/Feedback";
import { ListRow } from "./ui/ListRow";
import { SearchField } from "./ui/SearchField";
import { SectionHeading } from "./ui/SectionHeading";
import { SizeGlide } from "./ui/SizeGlide";
import { StatusMark } from "./ui/StatusMark";
import "./instance-switcher.css";

export type PopupPlacement = "above" | "below";

export function useLauncherPopover({
  anchorRef, placement = "below", size, compactSize = size, align = "end", onClose,
}: {
  anchorRef: RefObject<HTMLButtonElement | null>;
  placement?: PopupPlacement;
  size: readonly [width: number, height: number];
  compactSize?: readonly [width: number, height: number];
  align?: "start" | "end";
  onClose?: () => void;
}) {
  const id = useId();
  const contentRef = useRef<HTMLElement>(null);
  const [geometry, setGeometry] = useState<ReturnType<typeof useAnchoredPopup>["placement"]>(null);
  const restore = useCallback(() => {
    const anchor = anchorRef.current;
    if (anchor?.isConnected && !anchor.closest("[inert]")) anchor.focus({ preventScroll: true });
  }, [anchorRef]);
  const popup = useAnchoredPopup({
    triggerRef: anchorRef, count: 1, row: "lg", align, minimumWidth: size[0],
    onClose: () => {
      if (contentRef.current?.contains(document.activeElement)) restore();
      onClose?.();
    },
  });
  const { open, openRef, show, close } = popup;
  const [width, height] = size;
  const [compactWidth, compactHeight] = compactSize;

  // DL-06 supplies the top layer, dismissal, and exit lifetime. The launcher
  // panels have a fixed width and a caller-chosen side, even for a wide dock row.
  useLayoutEffect(() => {
    if (!open || !anchorRef.current) return;
    const anchor = anchorRef.current;
    const position = () => {
      const viewportWidth = window.innerWidth;
      const viewportHeight = window.innerHeight;
      const tokens = getComputedStyle(document.documentElement);
      const margin = parseFloat(tokens.getPropertyValue("--space-4")) || 16;
      const gap = parseFloat(tokens.getPropertyValue("--space-2")) || 8;
      const shellHeight = parseFloat(tokens.getPropertyValue("--shell-height")) || 82;
      const compact = viewportWidth < 1280;
      const panelWidth = Math.min(compact ? compactWidth : width, Math.max(0, viewportWidth - 2 * margin));
      const rect = anchor.getBoundingClientRect();
      const alignEnd = (align === "end") !== (getComputedStyle(anchor).direction === "rtl");
      const left = Math.max(margin, Math.min(alignEnd ? rect.right - panelWidth : rect.left, viewportWidth - panelWidth - margin));
      const above = placement === "above";
      const edge = above ? rect.top - gap : rect.bottom + gap;
      // Opening upward from the Home dock must stop under the top bar, not at
      // the 16 px viewport margin: the bar is 58 px high at y=12.
      const ceiling = above ? shellHeight + gap : margin;
      const maxHeight = Math.max(0, Math.min(compact ? compactHeight : height, above ? edge - ceiling : viewportHeight - edge - margin));
      // Above its button the panel hangs from its bottom edge, so it grows and shrinks upwards and stays at the button.
      const vertical = above ? { bottom: viewportHeight - edge } : { top: edge };
      const anchorX = Math.max(0, Math.min(panelWidth, rect.left + rect.width / 2 - left));
      const side = above ? "top" : "bottom";
      setGeometry(previous => previous?.left === left && previous.top === vertical.top && previous.bottom === vertical.bottom && previous.width === panelWidth
        && previous.maxHeight === maxHeight && previous.anchorX === anchorX && previous.side === side
        ? previous : { left, ...vertical, width: panelWidth, maxHeight, anchorX, side });
    };
    position();
    window.addEventListener("resize", position);
    window.addEventListener("scroll", position, true);
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(position);
    observer?.observe(anchor);
    // The launcher panels position themselves instead of using the hook's
    // placement, so they must follow the rising Home dock here too.
    const stopFollowing = followTriggerRect(() => anchorRef.current, position);
    return () => {
      stopFollowing();
      window.removeEventListener("resize", position);
      window.removeEventListener("scroll", position, true);
      observer?.disconnect();
    };
  }, [align, anchorRef, compactHeight, compactWidth, height, open, placement, width]);

  const dismiss = useCallback(() => {
    restore();
    close();
  }, [close, restore]);

  return {
    id, anchorRef, contentRef, open, show, dismiss,
    /** The side this panel always opens on, for the trigger's chevron. */
    opens: placement === "above" ? "up" as const : "down" as const,
    toggle: () => openRef.current ? dismiss() : show(),
    popup: { ...popup, placement: geometry ?? popup.placement },
  };
}

export function LauncherPopover({ layer, id: controlledId, className, label, children, initialFocus }: {
  layer: ReturnType<typeof useLauncherPopover>;
  className: string;
  label: string;
  children: ReactNode;
  initialFocus?: RefObject<HTMLElement | null>;
  id?: string;
}) {
  const { open, contentRef, anchorRef, dismiss, id, popup } = layer;
  useLayoutEffect(() => {
    if (!open) return;
    let cancelled = false;
    const focusInitial = () => {
      if (cancelled) return;
      const target = initialFocus?.current ?? contentRef.current;
      if (target?.isConnected && !target.closest("[inert]")) target.focus({ preventScroll: true });
    };
    // Until the owning hook's layout effect calls showPopover() on the native
    // popover element, its content is display:none and focus() is a no-op. Run
    // again after the commit so the search field really owns focus, both from
    // the bar anchor (which mounts open) and from the Home picker (which opens
    // an already-mounted popover).
    focusInitial();
    queueMicrotask(focusInitial);
    return () => { cancelled = true; };
  }, [contentRef, initialFocus, open]);

  return <AnchoredPopup popup={popup} id={controlledId ?? id} className={className}>
    <GlassSurface variant="menu" className="vx-launcher-popover__surface vx-overlay-motion">
      <section ref={node => { contentRef.current = node; popup.scrollRef.current = node; }}
        role="dialog" aria-label={label} tabIndex={-1} className="vx-launcher-popover"
        onKeyDown={event => {
          if (event.key !== "Escape" || event.defaultPrevented || event.nativeEvent.isComposing) return;
          event.preventDefault();
          event.stopPropagation();
          dismiss();
        }}
        onBlur={event => {
          const next = event.relatedTarget as Node | null;
          if (next && next !== anchorRef.current && !event.currentTarget.contains(next)) popup.close();
        }}>
        {children}
      </section>
    </GlassSurface>
  </AnchoredPopup>;
}

export function useInstanceSwitcher(anchorRef: RefObject<HTMLButtonElement | null>, placement: PopupPlacement = "below") {
  return useLauncherPopover({ anchorRef, placement, align: placement === "above" ? "start" : "end",
    size: [400, 440], compactSize: [360, 400] });
}

interface InstanceSwitcherProps {
  layer: ReturnType<typeof useInstanceSwitcher>;
  instances: readonly Instance[];
  selectedId?: string;
  runningIds?: ReadonlySet<string>;
  folderName: string;
  /** The folder's path, shown on hover over its name. */
  folderPath?: string;
  disabled?: boolean;
  onSelect: (id: string) => void;
  onManageFolders: () => void;
  onViewDetails: (id: string) => void;
  onCreate: () => void;
}

function instanceGroup(instance: Instance, now: number) {
  if (instance.issue || instance.folderMissingSince) return "problems";
  if (/^(?:april[-_ ]?fools)$/i.test(instance.category) || /^(?:20w14infinite|22w13oneblockatatime|23w13a_or_b|24w14potato|25w14craftmine|26w14a|15w14a|1\.rv-pre1|3d shareware v1\.34)$/i.test(instance.versionId)) return "aprilFools";
  if (instance.lastPlayed && now - Date.parse(instance.lastPlayed) > 90 * 86_400_000) return "lessUsed";
  return instance.loader && instance.loader !== "vanilla" ? instance.loader.toLowerCase() : "regular";
}

export function InstanceSwitcher({
  layer, instances, selectedId, runningIds, folderName, folderPath, disabled, onSelect, onManageFolders, onViewDetails, onCreate,
}: InstanceSwitcherProps) {
  const { t } = useTranslation();
  const searchRef = useRef<HTMLInputElement>(null);
  const listId = useId();
  const [query, setQuery] = useState("");
  const [focusedId, setFocusedId] = useState<string>();
  const matched = instances.filter(instance => !instance.hidden && [instance.name, instance.versionId, loaderText(instance, t)]
    .some(value => value.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())));
  const now = Date.now();
  const recent = query.trim() ? [] : matched.filter(instance => instance.lastPlayed && instanceGroup(instance, now) !== "lessUsed")
    .sort((a, b) => b.lastPlayed!.localeCompare(a.lastPlayed!)).slice(0, 3);
  const groups = new Map<string, Instance[]>();
  for (const instance of matched) {
    if (recent.includes(instance)) continue;
    const key = instanceGroup(instance, now);
    const group = groups.get(key);
    if (group) group.push(instance);
    else groups.set(key, [instance]);
  }
  const order = ["regular", "lessUsed", "aprilFools", "problems"];
  const keys = [...groups.keys()].sort((a, b) => (order.indexOf(a) - order.indexOf(b)) || a.localeCompare(b));
  const sections = [
    ...(recent.length ? [{ name: t("shell:instanceSwitcher.recent"), items: recent }] : []),
    ...keys.map(key => ({
      name: order.includes(key) ? t(`shell:instanceSwitcher.${key}`) : loaderDisplayName(groups.get(key)![0].loader, t),
      items: groups.get(key)!,
    })),
  ];
  const { open, dismiss } = layer;
  useLayoutEffect(() => { if (open && disabled) dismiss(); }, [open, disabled, dismiss]);
  // Reset on entry, leaving the outgoing query visible through the exit.
  useLayoutEffect(() => {
    if (!open) return;
    setQuery("");
    setFocusedId(undefined);
  }, [open]);
  const tabStop = matched.some(instance => instance.id === focusedId)
    ? focusedId : sections[0]?.items[0]?.id;

  function finish(action: () => void) {
    dismiss();
    action();
  }

  function choose(id: string) {
    if (!disabled) finish(() => onSelect(id));
  }

  function move(event: KeyboardEvent<HTMLElement>) {
    const key = event.key;
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(key)) return;
    const fromSearch = event.target === searchRef.current;
    if (fromSearch && (key === "Home" || key === "End")) return;
    const options = [...layer.contentRef.current?.querySelectorAll<HTMLElement>('[role="option"]') ?? []];
    if (!options.length) return;
    event.preventDefault();
    const current = options.indexOf(document.activeElement as HTMLElement);
    if (key === "ArrowUp" && current === 0) {
      searchRef.current?.focus();
      return;
    }
    const index = key === "Home" || (fromSearch && key === "ArrowDown") ? 0
      : key === "End" || fromSearch ? options.length - 1
      : Math.min(options.length - 1, current + (key === "ArrowDown" ? 1 : -1));
    options[index]?.focus();
  }

  return <LauncherPopover layer={layer} className="vx-instance-switcher-popup" label={t("home:switchInstance")} initialFocus={searchRef}>
    <div className="vx-instance-switcher__search">
      <SearchField ref={searchRef} value={query} onChange={setQuery}
        label={t("shell:instanceSwitcher.search")} placeholder={t("shell:instanceSwitcher.search")}
        aria-controls={matched.length ? listId : undefined} onKeyDown={move} />
    </div>
    <SizeGlide className="vx-launcher-popover__body">
      <SectionHeading as="h2" variant="overline" keepCase title={<span title={folderPath}>{folderName}</span>}
        actions={<Button size="sm" variant="ghost" onClick={() => finish(onManageFolders)}>{t("shell:instanceSwitcher.manageFolders")}</Button>} />
      {sections.length ? <div id={listId} role="listbox" aria-label={t("shell:instanceSwitcher.listLabel")} onKeyDown={move}>
        {sections.map((section, index) => <div className="vx-instance-switcher__group" key={section.name}
          role="group" aria-labelledby={`${listId}-group-${index}`}>
          <SectionHeading as="div" variant="overline" keepCase id={`${listId}-group-${index}`} title={section.name} />
          {section.items.map(instance => <div key={instance.id} role="option" tabIndex={instance.id === tabStop ? 0 : -1} aria-selected={instance.id === selectedId}
            data-instance-id={instance.id} className="vx-instance-switcher__option"
            onFocus={() => setFocusedId(instance.id)} onClick={() => choose(instance.id)} onKeyDown={event => {
              if (event.repeat || (event.key !== "Enter" && event.key !== " ")) return;
              event.preventDefault();
              choose(instance.id);
            }}>
            <ListRow divider={false} title={<span title={instance.name}>{instance.name}</span>}
              leading={<span className="vx-instance-switcher__glyph" aria-hidden="true"><InstanceIcon instance={instance} /></span>}
              description={<span className="vx-instance-switcher__metadata"><GameVersion instance={instance} /><span>{loaderText(instance, t)}</span></span>}
              meta={<>{runningIds?.has(instance.id) ? <StatusMark state="running" label={t("library:running")} /> : null}
                <Check className="vx-instance-switcher__check" size={ICON.md} aria-hidden="true" /></>} />
          </div>)}
        </div>)}
      </div> : <EmptyState variant="inline" title={t(query ? "shell:instanceSwitcher.noResults" : "shell:instanceSwitcher.empty")} />}
    </SizeGlide>
    <footer className="vx-launcher-popover__footer">
      <Button variant="ghost" size="sm" disabled={!selectedId}
        onClick={() => { if (selectedId) finish(() => onViewDetails(selectedId)); }}>{t("shell:instanceSwitcher.viewDetails")}</Button>
      <Button variant="ghost" size="sm" onClick={() => finish(onCreate)}>{t("library:createInstance")}</Button>
    </footer>
  </LauncherPopover>;
}
