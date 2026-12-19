/**
 * The launcher is a window, not a web page, so a right-click should not offer
 * the browser's Back, Refresh, Save as, Print and More tools. Two native menus
 * stay because they do real work: cut, copy and paste in a field you can type
 * in, and Copy on text you selected.
 */

const TEXT_INPUT_TYPES = new Set([
  "",
  "text",
  "search",
  "url",
  "email",
  "tel",
  "password",
  "number",
]);

function isTextField(element: Element): boolean {
  if (element instanceof HTMLTextAreaElement) return true;
  if (element instanceof HTMLInputElement) return TEXT_INPUT_TYPES.has(element.type);
  // isContentEditable is the browser's answer; the attribute covers hosts
  // that do not compute it.
  if (!(element instanceof HTMLElement)) return false;
  if (element.isContentEditable) return true;
  const editable = element.getAttribute("contenteditable");
  return editable !== null && editable !== "false";
}

/**
 * Whether the click lands on the selected text itself. A page or a card that
 * merely holds the selection is not on it, so the point has to fall on one of
 * the selection's own boxes. The menu key opens the menu at the selection's
 * first line, which lands there too.
 */
function isOnSelectedText(doc: Document, target: Node, x: number, y: number): boolean {
  const selection = doc.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return false;
  for (let index = 0; index < selection.rangeCount; index += 1) {
    const range = selection.getRangeAt(index);
    // Without layout (a test page), all that can be known is what the range touches.
    if (typeof range.getClientRects !== "function") {
      if (range.intersectsNode(target)) return true;
      continue;
    }
    for (const box of range.getClientRects()) {
      if (x >= box.left - 1 && x <= box.right + 1 && y >= box.top - 1 && y <= box.bottom + 1) return true;
    }
  }
  return false;
}

function keepsNativeMenu(doc: Document, event: MouseEvent): boolean {
  const { target } = event;
  if (!(target instanceof Node)) return false;
  const element = target instanceof Element ? target : target.parentElement;
  if (element) {
    const field = element.closest("input, textarea, [contenteditable]");
    if (field && isTextField(field)) return true;
  }
  return isOnSelectedText(doc, target, event.clientX, event.clientY);
}

/** Suppresses the page menu everywhere else; returns a function that removes the guard. */
export function installContextMenuGuard(doc: Document): () => void {
  const onContextMenu = (event: MouseEvent) => {
    if (event.defaultPrevented) return;
    if (keepsNativeMenu(doc, event)) return;
    event.preventDefault();
  };
  doc.addEventListener("contextmenu", onContextMenu);
  return () => doc.removeEventListener("contextmenu", onContextMenu);
}
