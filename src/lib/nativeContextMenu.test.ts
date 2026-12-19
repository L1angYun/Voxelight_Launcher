// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { installContextMenuGuard } from "./nativeContextMenu";

function rightClick(target: Element): boolean {
  const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2 });
  target.dispatchEvent(event);
  return event.defaultPrevented;
}

function rightClickAt(target: Element, clientX: number, clientY: number): boolean {
  const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX, clientY });
  target.dispatchEvent(event);
  return event.defaultPrevented;
}

describe("native context menu guard", () => {
  let uninstall: (() => void) | null = null;

  afterEach(() => {
    uninstall?.();
    uninstall = null;
    document.getSelection()?.removeAllRanges();
    document.body.innerHTML = "";
  });

  it("hides the browser's page menu (Back, Refresh, Save as, Print) on the launcher's own surfaces", () => {
    document.body.innerHTML = `<main><div class="card"><span>Aurora</span></div><button type="button">Play</button><input type="checkbox"></main>`;
    uninstall = installContextMenuGuard(document);

    expect(rightClick(document.querySelector("span")!)).toBe(true);
    expect(rightClick(document.querySelector("button")!)).toBe(true);
    expect(rightClick(document.querySelector("input")!)).toBe(true);
    expect(rightClick(document.body)).toBe(true);
  });

  it("keeps cut, copy and paste in fields you can type in", () => {
    document.body.innerHTML = `
      <input type="text"><input type="search"><input type="url"><input type="password"><input>
      <input type="text" readonly><textarea></textarea><div contenteditable="true"><b>note</b></div>`;
    uninstall = installContextMenuGuard(document);

    for (const field of document.querySelectorAll("input, textarea")) {
      expect(rightClick(field), field.outerHTML).toBe(false);
    }
    expect(rightClick(document.querySelector("b")!)).toBe(false);
  });

  it("keeps Copy when you right-click text you selected, and only there", () => {
    document.body.innerHTML = `<p id="message">Lumen says hello</p><p id="other">Elsewhere</p>`;
    uninstall = installContextMenuGuard(document);
    const message = document.getElementById("message")!;
    const range = document.createRange();
    range.selectNodeContents(message);
    document.getSelection()!.addRange(range);

    expect(rightClick(message)).toBe(false);
    expect(rightClick(document.getElementById("other")!)).toBe(true);
  });

  it("hides the page menu beside the selected text, where the selection only lies inside what was clicked", () => {
    document.body.innerHTML = `<main><p id="message">Lumen says hello</p><p id="other">Elsewhere</p></main>`;
    uninstall = installContextMenuGuard(document);
    const message = document.getElementById("message")!;
    const range = document.createRange();
    range.setStart(message.firstChild!, 0);
    range.setEnd(message.firstChild!, 5);
    document.getSelection()!.addRange(range);
    // jsdom lays nothing out: "Lumen" stands at 10..60 x 10..30.
    const rects = vi.fn(() => [new DOMRect(10, 10, 50, 20)] as unknown as DOMRectList);
    Object.defineProperty(Range.prototype, "getClientRects", { configurable: true, value: rects });
    try {
      expect(rightClickAt(message, 30, 20)).toBe(false);
      // The menu key opens at the selection's first line, just above its bottom edge.
      expect(rightClickAt(message, 10, 29)).toBe(false);
      expect(rightClickAt(message, 140, 20)).toBe(true);
      expect(rightClickAt(document.querySelector("main")!, 400, 300)).toBe(true);
      expect(rightClickAt(document.body, 400, 300)).toBe(true);
      expect(rightClickAt(document.getElementById("other")!, 30, 60)).toBe(true);
      expect(rects).toHaveBeenCalled();
    } finally {
      delete (Range.prototype as { getClientRects?: unknown }).getClientRects;
    }
  });

  it("leaves a menu the launcher opens itself alone, and can be removed", () => {
    document.body.innerHTML = `<div id="folder"></div>`;
    uninstall = installContextMenuGuard(document);
    const folder = document.getElementById("folder")!;
    let opened = 0;
    folder.addEventListener("contextmenu", (event) => {
      event.preventDefault();
      opened += 1;
    });

    expect(rightClick(folder)).toBe(true);
    expect(opened).toBe(1);

    uninstall();
    uninstall = null;
    const plain = document.createElement("span");
    document.body.append(plain);
    expect(rightClick(plain)).toBe(false);
  });
});
