import { Children, createContext, useContext, useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { MoreHorizontal } from "lucide-react";
import { cn } from "../../lib/utils";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { AnchoredPopup, useAnchoredPopup } from "./AnchoredListbox";
import { IconButton } from "./Button";
import "./menu.css";

const MenuContext = createContext<{
  active: string;
  activate: (id: string) => void;
  choose: (action: () => void) => void;
} | null>(null);

export function MenuItem({ children, onSelect, tone = "default", disabled }: {
  children: ReactNode; onSelect: () => void; tone?: "default" | "danger"; disabled?: boolean;
}) {
  const menu = useContext(MenuContext);
  const id = useId();
  return (
    <button id={id} className="vx-menu__item" type="button" role="menuitem" data-tone={tone}
      tabIndex={menu?.active === id ? 0 : -1} disabled={disabled}
      onFocus={() => menu?.activate(id)} onClick={() => menu?.choose(onSelect)}>
      {children}
    </button>
  );
}

function menuItems(menu: HTMLElement | null) {
  return [...menu?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? []];
}

export function MenuButton({ label, title, size = "sm", className, popupClassName, surfaceClassName, minimumWidth = 168, children }: {
  label: string; title?: string; size?: "sm" | "md"; className?: string; popupClassName?: string;
  surfaceClassName?: string; minimumWidth?: number; children: ReactNode;
}) {
  const id = useId();
  const surfaceClass = cn("vx-menu__surface vx-overlay-motion", surfaceClassName);
  const trigger = useRef<HTMLButtonElement>(null);
  const focusLast = useRef(false);
  const [active, setActive] = useState("");
  const popup = useAnchoredPopup({ triggerRef: trigger, count: Children.toArray(children).length, row: "sm", minimumWidth, align: "end" });
  const { open, close, show, scrollRef } = popup;

  useLayoutEffect(() => {
    if (!open) return;
    const items = menuItems(scrollRef.current);
    (focusLast.current ? items.at(-1) : items[0])?.focus({ preventScroll: true });
  }, [open, scrollRef]);

  const openMenu = (last = false) => {
    focusLast.current = last;
    show();
  };
  const closeAndFocusTrigger = () => {
    close();
    trigger.current?.focus({ preventScroll: true });
  };
  const choose = (action: () => void) => {
    closeAndFocusTrigger();
    action();
  };

  function onKeyDown(event: KeyboardEvent<HTMLElement>) {
    const key = event.key;
    if (key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeAndFocusTrigger();
      return;
    }
    if (key === "Tab") {
      closeAndFocusTrigger();
      // Continue sequential navigation from the trigger's position. The
      // portalled menu is at the end of its focus scope in DOM order.
      const button = trigger.current;
      const scope = button?.closest('dialog[open], [role="dialog"][aria-modal="true"]') ?? document;
      const candidates = [...scope.querySelectorAll<HTMLElement>('button, input, textarea, select, a[href], summary, [tabindex]')]
        .filter(element => element.tabIndex >= 0 && !element.matches(":disabled")
          && !element.closest("[inert], [hidden], [aria-hidden='true'], .vx-anchored-popup")
          && (element.checkVisibility?.({ visibilityProperty: true }) ?? true));
      const next = candidates[candidates.indexOf(button!) + (event.shiftKey ? -1 : 1)];
      if (next) {
        event.preventDefault();
        next.focus({ preventScroll: true });
      }
      return;
    }
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(key)) return;
    event.preventDefault();
    const items = menuItems(scrollRef.current);
    if (!items.length) return;
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = key === "Home" ? 0 : key === "End" ? items.length - 1
      : (items.length + index + (key === "ArrowDown" ? 1 : -1)) % items.length;
    items[next]?.focus();
  }

  return <>
    <IconButton ref={trigger} className={cn("vx-menu__trigger", className)} size={size} variant="ghost"
      label={label} title={title ?? label} icon={<MoreHorizontal />} aria-haspopup="menu"
      aria-expanded={open} aria-controls={open ? id : undefined}
      onPointerEnter={() => popup.prewarm()} onFocus={() => popup.prewarm()}
      onClick={() => open ? close() : openMenu()}
      onKeyDown={event => {
        if (open && event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          closeAndFocusTrigger();
        } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          openMenu(event.key === "ArrowUp");
        }
      }} />
    <AnchoredPopup popup={popup} className={cn("vx-menu-popover", popupClassName)}>
      <GlassSurface variant="menu" className={surfaceClass}>
        <div id={id} ref={element => { scrollRef.current = element; }} role="menu" aria-label={label}
          className="vx-menu vx-anchored-popup__scroll" onKeyDown={onKeyDown}
          onBlur={event => {
            const target = event.relatedTarget as Node | null;
            if (!event.currentTarget.contains(target) && target !== trigger.current) close();
          }}>
          <MenuContext.Provider value={{ active, activate: setActive, choose }}>{children}</MenuContext.Provider>
        </div>
      </GlassSurface>
    </AnchoredPopup>
  </>;
}
