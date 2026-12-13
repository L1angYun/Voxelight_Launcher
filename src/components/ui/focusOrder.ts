const CONTROLS = ":is(button, input, select, textarea, a[href], summary, [contenteditable='true'], [tabindex])";

/** The controls Tab reaches inside a container, in reading order. */
export function focusOrder(container: ParentNode): HTMLElement[] {
  return [...container.querySelectorAll<HTMLElement>(CONTROLS)].filter((element) =>
    element.tabIndex >= 0
    && !element.matches(":disabled")
    && !element.closest("[inert], [hidden], [aria-hidden='true']")
    && (element.checkVisibility?.({ visibilityProperty: true }) ?? true));
}

/**
 * Tab out of a popup menu: focus goes to the control next to its trigger. The
 * popup itself sits at the end of its focus scope, so the browser's own order
 * would continue from there instead.
 */
export function focusBesideTrigger(trigger: HTMLElement | null, backwards: boolean): boolean {
  if (!trigger) return false;
  const modal = trigger.closest('dialog[open], [role="dialog"][aria-modal="true"]');
  const order = focusOrder(modal ?? document)
    .filter((element) => !element.closest(".vx-anchored-popup, dialog:not([open])"));
  const next = order[order.indexOf(trigger) + (backwards ? -1 : 1)];
  const target = next ?? (modal ? order.at(backwards ? -1 : 0) ?? trigger : undefined);
  target?.focus();
  return Boolean(target);
}
