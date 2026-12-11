// SPDX-License-Identifier: GPL-3.0-only
// One shared name tip for controls that show only an icon. Their names live in
// aria-label or screen-reader text, and the native title tooltip is slow and
// unstyled, so pointer hover (after a short delay, at once while another tip
// has just been showing) or keyboard focus shows the name in a small pill.
import "./icon-tip.css";

export const ICON_TIP_DELAY_MS = 450;
/** A tip hidden within this window lets the next one show without a delay. */
export const ICON_TIP_WARM_MS = 400;
const HIDE_MS = 140;
const GAP_PX = 8;
const EDGE_PX = 8;
const CONTROL = "button, a[href], [role='button'], [role='radio'], [role='tab'], [data-tip]";
const STASH = "data-vx-tip-title";

function hasVisibleText(element: Element) {
  const walker = element.ownerDocument.createTreeWalker(element, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (!node.textContent?.trim()) continue;
    const parent = node.parentElement;
    if (parent?.closest(".sr-only, svg")) continue;
    return true;
  }
  return false;
}

/** The name a control's tip shows, or null when it has visible text or opts out. */
export function iconTipLabel(element: Element): string | null {
  if (element.closest("[data-no-tip]")) return null;
  const explicit = element.getAttribute("data-tip");
  if (explicit) return explicit;
  if (hasVisibleText(element)) return null;
  const screenReader = Array.from(element.querySelectorAll(".sr-only"))
    .map((node) => node.textContent?.trim() ?? "").filter(Boolean).join(" ");
  const label = element.getAttribute("aria-label") || screenReader
    || element.getAttribute(STASH) || element.getAttribute("title");
  return label?.trim() || null;
}

function focusVisible(element: Element) {
  try { return element.matches(":focus-visible"); } catch { return false; }
}

export function mountIconTips(doc: Document = document): () => void {
  const view = doc.defaultView ?? window;
  const tip = doc.createElement("div");
  tip.className = "vx-icon-tip";
  // The control already carries this name for assistive technology.
  tip.setAttribute("aria-hidden", "true");
  // The top layer keeps the tip above modal dialogs and open popovers.
  tip.setAttribute("popover", "manual");
  doc.body.append(tip);

  let owner: HTMLElement | null = null;
  let pressed: Element | null = null;
  let showTimer: ReturnType<typeof setTimeout> | null = null;
  let hideTimer: ReturnType<typeof setTimeout> | null = null;
  let open = false;
  let hiddenAt = -Infinity;

  const stashTitle = (element: HTMLElement) => {
    const title = element.getAttribute("title");
    if (title === null) return;
    element.setAttribute(STASH, title);
    element.removeAttribute("title");
  };
  const restoreTitle = (element: HTMLElement) => {
    const title = element.getAttribute(STASH);
    if (title === null) return;
    element.removeAttribute(STASH);
    if (!element.hasAttribute("title")) element.setAttribute("title", title);
  };

  function place() {
    if (!owner) return;
    const rect = owner.getBoundingClientRect();
    const width = tip.offsetWidth, height = tip.offsetHeight;
    const viewportWidth = doc.documentElement.clientWidth || view.innerWidth;
    const viewportHeight = doc.documentElement.clientHeight || view.innerHeight;
    let top = rect.bottom + GAP_PX;
    let placement = "bottom";
    if (top + height > viewportHeight - EDGE_PX && rect.top - GAP_PX - height >= EDGE_PX) {
      top = rect.top - GAP_PX - height;
      placement = "top";
    }
    const left = Math.max(EDGE_PX, Math.min(rect.left + rect.width / 2 - width / 2, viewportWidth - EDGE_PX - width));
    tip.style.left = `${Math.round(left)}px`;
    tip.style.top = `${Math.round(top)}px`;
    tip.dataset.placement = placement;
  }

  function show(label: string, instant: boolean) {
    showTimer = null;
    if (!owner || !owner.isConnected || owner.getAttribute("aria-expanded") === "true") return;
    if (hideTimer !== null) { clearTimeout(hideTimer); hideTimer = null; }
    tip.textContent = label;
    if (instant) tip.dataset.instant = ""; else delete tip.dataset.instant;
    try { if (!tip.matches(":popover-open")) tip.showPopover?.(); } catch { /* not supported */ }
    place();
    tip.dataset.open = "true";
    open = true;
  }

  function release() {
    if (showTimer !== null) { clearTimeout(showTimer); showTimer = null; }
    if (owner) restoreTitle(owner);
    owner = null;
    if (!open) return;
    open = false;
    hiddenAt = performance.now();
    tip.dataset.open = "false";
    hideTimer = setTimeout(() => {
      hideTimer = null;
      if (open) return;
      try { tip.hidePopover?.(); } catch { /* already hidden */ }
    }, HIDE_MS);
  }

  function arm(element: HTMLElement, keyboard: boolean) {
    if (element === owner) return;
    release();
    const label = iconTipLabel(element);
    if (!label) return;
    owner = element;
    stashTitle(element);
    const warm = performance.now() - hiddenAt < ICON_TIP_WARM_MS;
    if (keyboard || warm) show(label, warm);
    else showTimer = setTimeout(() => show(label, false), ICON_TIP_DELAY_MS);
  }

  const controlOf = (target: EventTarget | null) =>
    target instanceof Element ? target.closest<HTMLElement>(CONTROL) : null;

  const pointerOver = (event: PointerEvent) => {
    if (event.pointerType === "touch") return;
    const control = controlOf(event.target);
    if (control && control === pressed) return;
    if (control) arm(control, false);
    else if (owner && !(event.target instanceof Node && owner.contains(event.target))) release();
  };
  const pointerOut = (event: PointerEvent) => {
    const next = event.relatedTarget;
    if (pressed && !(next instanceof Node && pressed.contains(next))) pressed = null;
    if (owner && !(next instanceof Node && owner.contains(next))) release();
  };
  const pointerDown = (event: PointerEvent) => {
    pressed = controlOf(event.target);
    release();
  };
  const focusIn = (event: FocusEvent) => {
    const control = controlOf(event.target);
    if (control && control === event.target && focusVisible(control)) arm(control, true);
  };
  const focusOut = (event: FocusEvent) => {
    if (owner && event.target === owner) release();
  };
  const keyDown = (event: KeyboardEvent) => {
    if (event.key === "Escape") release();
  };
  const dismiss = () => release();

  doc.addEventListener("pointerover", pointerOver, true);
  doc.addEventListener("pointerout", pointerOut, true);
  doc.addEventListener("pointerdown", pointerDown, true);
  doc.addEventListener("focusin", focusIn, true);
  doc.addEventListener("focusout", focusOut, true);
  doc.addEventListener("keydown", keyDown, true);
  doc.addEventListener("scroll", dismiss, true);
  view.addEventListener("resize", dismiss);
  view.addEventListener("blur", dismiss);

  return () => {
    release();
    if (hideTimer !== null) clearTimeout(hideTimer);
    doc.removeEventListener("pointerover", pointerOver, true);
    doc.removeEventListener("pointerout", pointerOut, true);
    doc.removeEventListener("pointerdown", pointerDown, true);
    doc.removeEventListener("focusin", focusIn, true);
    doc.removeEventListener("focusout", focusOut, true);
    doc.removeEventListener("keydown", keyDown, true);
    doc.removeEventListener("scroll", dismiss, true);
    view.removeEventListener("resize", dismiss);
    view.removeEventListener("blur", dismiss);
    tip.remove();
  };
}
