// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse, type AtRule } from "postcss";
import { act, useState } from "react";
import { flushSync } from "react-dom";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Dialog } from "./Dialog";
import { notifyDialogLayer, ToastProvider, useToast } from "./ToastProvider";

vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string) => key }) }));
const appearance = vi.hoisted(() => ({ effects: "lite", reducedMotion: true }));
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));
let root: Root, node: HTMLDivElement;
const launcherDismissed = vi.fn();
const launcherReplaced = vi.fn();
function Harness() {
  const { notify, dismiss } = useToast();
  const [first, setFirst] = useState(false), [second, setSecond] = useState(false);
  return <><button id="notify" onClick={() => notify({ message: "Download failed", kind: "error" })}>notify</button>
    <button id="kind-info" onClick={() => notify({ message: "Info", kind: "info" })}>info</button>
    <button id="kind-success" onClick={() => notify({ message: "Success", kind: "success" })}>success</button>
    <button id="kind-warning" onClick={() => notify({ message: "Warning", kind: "warning" })}>warning</button>
    <button id="kind-error" onClick={() => notify({ message: "Error", kind: "error" })}>error</button>
    <button id="replace" onClick={() => notify({ message: "Recovered" })}>replace</button>
    <button id="launcher" onClick={() => notify({ id: "launcher", message: "Preparing launch", onDismiss: launcherDismissed })}>launcher</button>
    <button id="launcher-replace" onClick={() => notify({ id: "launcher", message: "Launch failed", kind: "error", onDismiss: launcherDismissed, onReplace: launcherReplaced })}>launcher replace</button>
    <button id="launcher-dismiss" onClick={() => dismiss("launcher")}>launcher dismiss</button>
    <button id="first" onClick={() => setFirst(true)}>first</button><button id="second" onClick={() => setSecond(true)}>second</button>
    <Dialog open={first} onOpenChange={setFirst} title="First"><button id="other-tab" role="tab" tabIndex={-1}>other</button>
      <button id="selected-tab" role="tab" tabIndex={0}>selected</button><button id="close-first" onClick={() => setFirst(false)}>close</button></Dialog>
    <Dialog open={second} onOpenChange={setSecond} title="Second"><button id="close-second" onClick={() => setSecond(false)}>close</button></Dialog></>;
}
async function click(selector: string) { await act(async () => { node.querySelector<HTMLButtonElement>(selector)!.click(); }); }
beforeEach(async () => {
  launcherDismissed.mockClear(); launcherReplaced.mockClear();
  appearance.effects = "lite"; appearance.reducedMotion = true;
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  node = document.createElement("div"); document.body.append(node); root = createRoot(node);
  await act(async () => { root.render(<ToastProvider><Harness /></ToastProvider>); });
});
afterEach(async () => { await act(async () => root.unmount()); node.remove(); vi.restoreAllMocks(); vi.useRealTimers(); });
it("keeps one notification above the most recently opened dialog and rehosts it after closing", async () => {
  await click("#notify");
  expect(document.querySelectorAll(".vx-toast")).toHaveLength(1);
  await click("#first"); await click("#second");
  const dialogs = node.querySelectorAll("dialog");
  expect(dialogs[1].querySelector('[role="alert"]')?.textContent).toContain("Download failed");
  expect(dialogs[0].querySelector(".vx-toast")).toBeNull();
  await click("#close-second");
  expect(dialogs[0].querySelector(".vx-toast")?.textContent).toContain("Download failed");
  await click("#close-first");
  expect(document.querySelector(".vx-toast")?.closest("dialog")).toBeNull();
  expect(document.querySelectorAll(".vx-toast")).toHaveLength(1);
});
it("tells the owner when another notification takes its place, without calling it dismissed", async () => {
  await click("#launcher"); await click("#launcher-replace");
  expect(launcherReplaced).not.toHaveBeenCalled();
  await click("#replace");
  expect(launcherReplaced).toHaveBeenCalledTimes(1);
  expect(launcherDismissed).not.toHaveBeenCalled();
});
it("fades in a revised message and its icon, but not a first message or a renewal of the same text", async () => {
  await click("#launcher");
  const firstBody = document.querySelector(".vx-toast__body")!;
  expect(firstBody.hasAttribute("data-revised")).toBe(false);
  await click("#launcher-replace");
  const body = document.querySelector(".vx-toast__body")!;
  expect(body).not.toBe(firstBody);
  expect(body.textContent).toBe("Launch failed");
  expect(body.hasAttribute("data-revised")).toBe(true);
  expect(document.querySelector(".vx-toast__icon")!.hasAttribute("data-revised")).toBe(true);
  // The same message again only renews the timer: nothing fades.
  await click("#launcher-replace");
  expect(document.querySelector(".vx-toast__body")).toBe(body);
  const rules: Record<string, Record<string, string>> = {};
  const keyframes: string[] = [];
  parse(readFileSync("src/design/overlays.css", "utf8")).walk((item) => {
    if (item.type === "atrule" && item.name === "keyframes") keyframes.push(item.params);
    if (item.type !== "rule") return;
    for (const selector of item.selectors) {
      const declarations = rules[selector.trim()] ??= {};
      item.walkDecls((declaration) => { declarations[declaration.prop] = declaration.value; });
    }
  });
  // A duration token, so the still tier and reduced motion take the new text at once.
  const fade = rules[".vx-toast [data-revised]"]?.animation ?? "";
  expect(fade).toMatch(/^vx-toast-revised-in var\(--duration-[\w-]+\) var\(--ease-[\w-]+\) both$/);
  expect(keyframes).toContain("vx-toast-revised-in");
  // The semantic stripe changes colour with the kind instead of switching.
  expect(rules[".vx-toast__stripe"]?.transition).toMatch(/^background-color var\(--duration-[\w-]+\)/);
});
it("replaces a notification and lets the visible close action dismiss it", async () => {
  await click("#notify"); await click("#replace");
  expect(document.querySelectorAll(".vx-toast")).toHaveLength(1);
  expect(document.querySelector(".vx-toast")?.textContent).toContain("Recovered");
  await act(async () => document.querySelector<HTMLButtonElement>(".vx-toast button")!.click());
  expect(document.querySelector(".vx-toast")).toBeNull();
});
it.each([
  { kind: "info", icon: "lucide-info", role: "status" },
  { kind: "success", icon: "lucide-circle-check", role: "status" },
  { kind: "warning", icon: "lucide-triangle-alert", role: "status" },
  { kind: "error", icon: "lucide-circle-alert", role: "alert" },
] as const)("gives the $kind toast its 16px semantic icon and role", async ({ kind, icon, role }) => {
  await click(`#kind-${kind}`);
  const toast = document.querySelector<HTMLElement>(".vx-toast")!;
  expect(toast.classList.contains(`vx-toast--${kind}`)).toBe(true);
  expect(toast.getAttribute("role")).toBe(role);
  expect(toast.querySelector(".vx-toast__body")?.textContent).toMatch(new RegExp(kind, "i"));
  const glyph = toast.querySelector(".vx-toast__icon svg")!;
  expect(glyph.getAttribute("class")).toContain(icon);
  expect(glyph.getAttribute("width")).toBe("16");
  expect(glyph.getAttribute("height")).toBe("16");
});
it.each([
  { mode: "full", effects: "full", reducedMotion: false },
  { mode: "lite", effects: "lite", reducedMotion: false },
  { mode: "reduced motion", effects: "full", reducedMotion: true },
])("keeps the focused close button when the launcher's notification is replaced in $mode", async ({ effects, reducedMotion }) => {
  appearance.effects = effects; appearance.reducedMotion = reducedMotion;
  await click("#launcher");
  const previous = document.querySelector(".vx-toast")!;
  const close = previous.querySelector<HTMLButtonElement>("button")!;
  close.focus();
  await click("#launcher-replace");
  const replacement = document.querySelector('.vx-toast:not([aria-hidden="true"])');
  expect(replacement).toBe(previous);
  expect(document.activeElement).toBe(close);
  expect(close.disabled).toBe(false);
  expect(replacement?.textContent).toContain("Launch failed");
  expect(launcherDismissed).not.toHaveBeenCalled();
  await act(async () => close.click());
  expect(document.querySelector('.vx-toast:not([aria-hidden="true"])')).toBeNull();
  expect(launcherDismissed).toHaveBeenCalledTimes(1);
});
it("glides both dimensions when a wrapped launcher message shrinks to one line", async () => {
  appearance.effects = "full"; appearance.reducedMotion = false;
  const observers: (() => void)[] = [];
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { observers.push(callback); }
    observe() {}
    disconnect() {}
  });
  vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
  const animate = Element.prototype.animate;
  Element.prototype.animate = vi.fn(() => ({ cancel() {} }) as Animation);
  try {
    await click("#launcher");
    const box = document.querySelector<HTMLElement>(".vx-toast .vx-size-glide")!;
    const content = box.querySelector<HTMLElement>(".vx-size-glide__content")!;
    const dismiss = content.querySelector("button")!;
    await act(async () => dismiss.focus());
    const size: Record<string, string> = {};
    parse(readFileSync("src/design/overlays.css", "utf8")).walkRules(/^\.vx-toast__size/, rule => {
      if (!box.matches(rule.selector)) return;
      rule.walkDecls(decl => { size[decl.prop] = decl.value; });
    });
    // jsdom has no flex layout. A stretched row measures the pinned height until release.
    const stretches = size.display === "flex" && ["normal", "stretch"].includes(size["align-items"] ?? "normal");
    let width = 430, height = 80;
    Object.defineProperties(content, {
      offsetWidth: { get: () => width },
      offsetHeight: { get: () => stretches && box.style.height ? parseFloat(box.style.height) : height },
    });
    observers.forEach(report => report());
    width = 180; height = 40;
    await click("#launcher-replace");
    expect(box.style.width).toBe("430px");
    expect(box.style.height).toBe("80px");
    expect(content.offsetHeight).toBe(40);
    expect(content.querySelector(".vx-toast__body")?.textContent).toBe("Launch failed");
    expect(document.activeElement).toBe(dismiss);
    expect(box.style.overflow).toBe("clip");
    // The halo extends one pixel past the outer edge of the focus ring.
    // A plain length: Chromium drops calc() in overflow-clip-margin and clips at the edge.
    expect(size["overflow-clip-margin"]).toBe("var(--focus-reach)");
  } finally {
    if (animate) Element.prototype.animate = animate;
    else Reflect.deleteProperty(Element.prototype, "animate");
    vi.unstubAllGlobals();
  }
});

it("retires the outgoing announcement and close action when another logical notification replaces it", async () => {
  await click("#launcher");
  const previous = document.querySelector<HTMLElement>(".vx-toast")!;
  const previousClose = previous.querySelector<HTMLButtonElement>("button")!;
  await act(async () => {
    flushSync(() => node.querySelector<HTMLButtonElement>("#replace")!.click());
    expect(previous.getAttribute("aria-hidden")).toBe("true");
    expect(previous.hasAttribute("inert")).toBe(true);
    expect(previous.getAttribute("role")).toBeNull();
    expect(previousClose.disabled).toBe(true);
    previousClose.click();
  });
  expect(document.querySelector(".vx-toast")?.textContent).toContain("Recovered");
  expect(launcherDismissed).not.toHaveBeenCalled();
});
it("stands in the window's corner over a dialog and rises above the dialog's own actions", async () => {
  vi.spyOn(window, "innerHeight", "get").mockReturnValue(720);
  const actions = document.createElement("div"); actions.className = "vx-dialog__footer";
  let footer = new DOMRect(300, 640, 680, 40);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    if (this.matches(".vx-toast-host")) return new DOMRect(620, 632, 400, 64);
    return this === actions ? footer : new DOMRect();
  });
  node.querySelector("dialog")!.append(actions);
  await click("#notify");
  expect(document.querySelector<HTMLElement>(".vx-toast-host")!.hasAttribute("popover")).toBe(false);
  await click("#first");
  const host = document.querySelector<HTMLElement>("dialog[open] .vx-toast-host")!;
  expect(host.getAttribute("popover")).toBe("manual");
  // 24 px window inset, the footer's top edge at 640 and a 12 px gap above it.
  expect(host.style.getPropertyValue("--toast-lift")).toBe("68px");
  footer = new DOMRect(100, 400, 500, 40);
  await act(async () => { window.dispatchEvent(new Event("resize")); });
  expect(host.style.getPropertyValue("--toast-lift")).toBe("0px");
});
it("starts a fresh entrance when an existing notification moves into a dialog", async () => {
  appearance.effects = "full"; appearance.reducedMotion = false;
  await click("#notify");
  const dialog = node.querySelector<HTMLDialogElement>("dialog")!;
  dialog.setAttribute("open", "");
  node.querySelector<HTMLButtonElement>("#selected-tab")!.focus();
  await act(async () => {
    flushSync(() => notifyDialogLayer(dialog, true));
    const notification = dialog.querySelector<HTMLElement>(".vx-toast")!;
    expect(notification.classList.contains("vx-overlay-motion")).toBe(true);
    expect(notification.dataset.present).toBe("true");
  });
  expect(document.querySelectorAll(".vx-toast")).toHaveLength(1);
  expect(document.activeElement).toBe(node.querySelector("#selected-tab"));
});
it("keeps a notification's remaining lifetime when it is rehosted above a dialog", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  await click("#launcher");
  await act(async () => vi.advanceTimersByTimeAsync(4000));
  await click("#first");
  await act(async () => vi.advanceTimersByTimeAsync(999));
  expect(document.querySelector("dialog[open] .vx-toast")?.textContent).toContain("Preparing launch");
  await act(async () => vi.advanceTimersByTimeAsync(1));
  expect(document.querySelector(".vx-toast")).toBeNull();
  expect(node.querySelector<HTMLDialogElement>("dialog")?.open).toBe(true);
  expect(launcherDismissed).toHaveBeenCalledTimes(1);
});
it("stays while someone points at it or has focus in it, then leaves", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  await click("#launcher");
  await act(async () => vi.advanceTimersByTimeAsync(4000));
  const toast = () => document.querySelector<HTMLElement>(".vx-toast");
  await act(async () => toast()!.querySelector("button")!.focus());
  await act(async () => vi.advanceTimersByTimeAsync(60_000));
  expect(toast()?.contains(document.activeElement)).toBe(true);
  await act(async () => toast()!.dispatchEvent(new PointerEvent("pointerover", { bubbles: true })));
  await act(async () => node.querySelector<HTMLButtonElement>("#notify")!.focus());
  await act(async () => vi.advanceTimersByTimeAsync(60_000));
  expect(toast()).not.toBeNull();
  await act(async () => toast()!.dispatchEvent(new PointerEvent("pointerout", { bubbles: true })));
  await act(async () => vi.advanceTimersByTimeAsync(1499));
  expect(toast()).not.toBeNull();
  await act(async () => vi.advanceTimersByTimeAsync(1));
  expect(toast()).toBeNull();
});
it("gives a replacement error its full lifetime even when it reuses the launcher's id", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  await click("#launcher");
  await act(async () => vi.advanceTimersByTimeAsync(4900));
  await click("#launcher-replace");
  await act(async () => vi.advanceTimersByTimeAsync(100));
  expect(document.querySelector(".vx-toast")?.textContent).toContain("Launch failed");
  await act(async () => vi.advanceTimersByTimeAsync(10899));
  expect(document.querySelector(".vx-toast")?.textContent).toContain("Launch failed");
  expect(launcherDismissed).not.toHaveBeenCalled();
  await act(async () => vi.advanceTimersByTimeAsync(1));
  expect(document.querySelector(".vx-toast")).toBeNull();
  expect(launcherDismissed).toHaveBeenCalledTimes(1);
});
it("keeps inactive roving tabs out of the dialog Tab path", async () => {
  await click("#first");
  const tab = node.querySelector<HTMLButtonElement>("#selected-tab")!;
  expect(document.activeElement).toBe(tab);
  tab.focus();
  await act(async () => tab.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
  expect(document.activeElement).toBe(node.querySelector("#close-first"));
});
it("ignores a queued close event for a dialog that has already reopened", async () => {
  await click("#first"); await click("#notify");
  const dialog = node.querySelector<HTMLDialogElement>("dialog[open]")!;
  await act(async () => dialog.dispatchEvent(new Event("close")));
  expect(dialog.open).toBe(true);
  expect(dialog.querySelector(".vx-toast")?.textContent).toContain("Download failed");
});
it("names notification dismissal separately and leaves its hosting dialog open", async () => {
  await click("#first"); await click("#notify");
  const dialog = node.querySelector<HTMLDialogElement>("dialog[open]")!;
  const dismiss = dialog.querySelector<HTMLButtonElement>(".vx-toast button")!;
  expect(dismiss.getAttribute("aria-label")).toBe("common:a11y.dismissNotification");
  await act(async () => dismiss.click());
  expect(dialog.open).toBe(true);
  expect(dialog.querySelector(".vx-toast")).toBeNull();
});
it("marks a Full-tier notification for the shared CSS entrance", async () => {
  appearance.effects = "full"; appearance.reducedMotion = false;
  await act(async () => {
    flushSync(() => node.querySelector<HTMLButtonElement>("#notify")!.click());
    const notification = document.querySelector<HTMLElement>(".vx-toast")!;
    expect(notification.classList.contains("vx-overlay-motion")).toBe(true);
    expect(notification.dataset.present).toBe("true");
    expect(notification.style.transform).toBe("");
  });
});
it("keeps a Lite notification still on entry", async () => {
  await act(async () => {
    flushSync(() => node.querySelector<HTMLButtonElement>("#notify")!.click());
    const transform = document.querySelector<HTMLElement>(".vx-toast")!.style.transform;
    expect(transform === "" || transform === "none").toBe(true);
  });
});
it("draws the semantic bar as a straight clipped stripe, not a rounded border", async () => {
  await click("#notify");
  const toast = document.querySelector<HTMLElement>(".vx-toast")!;
  expect(toast.querySelector(".vx-toast__stripe")).not.toBeNull();
  const declarations: Record<string, string> = {};
  parse(readFileSync("src/design/overlays.css", "utf8")).walkRules((rule) => {
    if (rule.selectors.some(selector => selector.trim() === ".vx-toast")) {
      rule.walkDecls((declaration) => { declarations[declaration.prop] = declaration.value; });
    }
  });
  expect(declarations["border-inline-start"]).toBeUndefined();
  expect(declarations.overflow).toBe("hidden");
  const stripe: Record<string, string> = {};
  parse(readFileSync("src/design/overlays.css", "utf8")).walkRules((rule) => {
    if (rule.selectors.some(selector => selector.trim() === ".vx-toast__stripe")) {
      rule.walkDecls((declaration) => { stripe[declaration.prop] = declaration.value; });
    }
  });
  expect(stripe.position).toBe("absolute");
  expect(stripe.width).toBe("var(--overlay-toast-stripe)");
  expect(stripe.background).toBe("var(--toast-stripe)");
});

it("anchors the notification host to the bottom-right of every page", () => {
  const declarations: Record<string, string> = {};
  parse(readFileSync("src/design/overlays.css", "utf8")).walkRules((rule) => {
    // Read the base placement, not a media-query variant of it.
    if (rule.parent?.type === "atrule" && (rule.parent as AtRule).name === "media") return;
    if (!rule.selectors.some(selector => selector.trim() === ".vx-toast-host")) return;
    rule.walkDecls((declaration) => { declarations[declaration.prop] = declaration.value; });
  });
  expect(declarations.top).toBe("auto");
  expect(declarations.right).toBe("var(--space-5)");
  expect(declarations.bottom).toBe("var(--space-5)");
});
