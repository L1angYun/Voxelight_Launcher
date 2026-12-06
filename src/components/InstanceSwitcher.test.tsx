// @vitest-environment jsdom
import { act, useRef, type ReactNode } from "react";
import { readFileSync } from "node:fs";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../i18n";
import type { Instance } from "../lib/launcher";
import { InstanceSwitcher, useInstanceSwitcher } from "./InstanceSwitcher";

vi.mock("../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
  useOptionalAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: ReactNode; className?: string }) =>
    <div className={className}>{children}</div>,
}));

let anchor = { x: 900, y: 24, width: 176, height: 40 };
let root: Root;
let container: HTMLDivElement;
let onSelect = vi.fn();
let onManageFolders = vi.fn();
let onViewDetails = vi.fn();
let onCreate = vi.fn();

function instance(id: string, name: string, patch: Partial<Instance> = {}): Instance {
  return {
    id, name, versionId: "1.21.1", gameDirectory: `C:\\games\\${id}`, createdAt: "2026-10-25T08:00:00Z",
    category: "", iconPath: null, notes: "", maxMemoryMb: null, javaPath: null, jvmArguments: null,
    screenWidth: null, screenHeight: null, totalPlayTime: 0, loader: "vanilla", loaderVersion: "", ...patch,
  };
}

const recentDate = new Date(Date.now() - 86_400_000).toISOString();
const oldDate = new Date(Date.now() - 200 * 86_400_000).toISOString();
const instances = [
  instance("oak", "Oak", { lastPlayed: recentDate }),
  instance("quartz", "Quartz", { loader: "fabric", loaderVersion: "0.16.9" }),
  instance("plain", "Plain"),
  instance("broken", "Broken", { issue: "metadataInvalid" }),
  instance("fools", "Fools", { category: "aprilFools" }),
  instance("old", "Old", { lastPlayed: oldDate }),
  instance("hidden", "Hidden", { hidden: true }),
];

function Harness({ placement = "below", disabled = false }: { placement?: "above" | "below"; disabled?: boolean }) {
  const anchorRef = useRef<HTMLButtonElement>(null);
  const layer = useInstanceSwitcher(anchorRef, placement);
  return <>
    <button ref={anchorRef} type="button" data-testid="opener" aria-expanded={layer.open}
      onClick={() => layer.toggle()}>Open switcher</button>
    <InstanceSwitcher layer={layer} instances={instances} selectedId="oak" runningIds={new Set(["quartz"])}
      folderName="My Folder" disabled={disabled} onSelect={onSelect} onManageFolders={onManageFolders}
      onViewDetails={onViewDetails} onCreate={onCreate} />
  </>;
}

async function render(ui: ReactNode) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}>{ui}</I18nextProvider>));
}

function opener() {
  return container.querySelector<HTMLButtonElement>('[data-testid="opener"]')!;
}

function dialog() {
  return document.querySelector<HTMLElement>('[role="dialog"]');
}

function search() {
  return dialog()!.querySelector<HTMLInputElement>('input[type="search"]')!;
}

async function click(element: Element | null | undefined) {
  expect(element).toBeTruthy();
  await act(async () => { (element as HTMLElement).click(); });
}

function button(label: string) {
  return [...(dialog()?.querySelectorAll<HTMLButtonElement>("button") ?? [])]
    .find(element => element.textContent?.trim() === label);
}

async function press(target: Element, key: string) {
  await act(async () => {
    target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });
}

async function type(value: string) {
  const input = search();
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  anchor = { x: 900, y: 24, width: 176, height: 40 };
  Object.defineProperty(window, "innerWidth", { configurable: true, value: 1440 });
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 930 });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    if (this.dataset.testid === "opener") return new DOMRect(anchor.x, anchor.y, anchor.width, anchor.height);
    return new DOMRect();
  });
  onSelect = vi.fn();
  onManageFolders = vi.fn();
  onViewDetails = vi.fn();
  onCreate = vi.fn();
  container = document.createElement("div");
  container.className = "vx-glass-provider";
  container.dataset.glassMode = "lite";
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  document.querySelectorAll(".vx-anchored-popup").forEach(element => element.remove());
  container.remove();
  vi.restoreAllMocks();
});

describe("InstanceSwitcher", () => {
  it("groups the current folder into Recent, loaders, Regular, Less used, April Fools and Has problems", async () => {
    await render(<Harness />);
    await click(opener());

    const text = dialog()!.textContent ?? "";
    for (const label of ["My Folder", "Recent", "Fabric", "Regular", "Less used", "April Fools", "Has problems"]) {
      expect(text).toContain(label);
    }
    const options = [...dialog()!.querySelectorAll<HTMLElement>('[role="option"]')];
    expect(options).toHaveLength(6);
    expect(options.map(option => option.dataset.instanceId)).not.toContain("hidden");
    expect(dialog()!.querySelector('[role="option"][data-instance-id="oak"]')?.getAttribute("aria-selected")).toBe("true");
    expect(dialog()!.querySelector('[role="option"][data-instance-id="oak"] .vx-instance-switcher__check')).not.toBeNull();
    expect(dialog()!.querySelector('[role="option"][data-instance-id="quartz"] .vx-status-mark[data-state="running"]')).not.toBeNull();
    const glyph = dialog()!.querySelector<HTMLElement>('[role="option"][data-instance-id="oak"] .vx-instance-switcher__glyph')!;
    expect(glyph.querySelector("svg")).not.toBeNull();
    expect(search()).toBe(document.activeElement);
  });

  it("starts search at the top, enters options with ArrowDown and selects with Enter", async () => {
    await render(<Harness />);
    await click(opener());

    await type("quartz");
    const options = [...dialog()!.querySelectorAll<HTMLElement>('[role="option"]')];
    expect(options).toHaveLength(1);
    expect(options[0].dataset.instanceId).toBe("quartz");

    await press(search(), "ArrowDown");
    expect(document.activeElement).toBe(options[0]);
    await press(options[0], "Enter");
    expect(onSelect).toHaveBeenCalledWith("quartz");
    expect(dialog()).toBeNull();
    expect(opener().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(opener());
  });

  it("resets the search on reopen and closes with Escape back to the opener", async () => {
    await render(<Harness />);
    await click(opener());
    await type("quartz");
    expect(search().value).toBe("quartz");
    await press(search(), "Escape");
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(opener());

    await click(opener());
    expect(search().value).toBe("");
    expect(document.activeElement).toBe(search());
  });

  it("moves focus into the menu after the native popover is shown", async () => {
    const prototype = HTMLElement.prototype;
    const originalShow = prototype.showPopover;
    const originalFocus = prototype.focus;
    const shown = new Set<Element>();
    const order: Array<{ tag: string; shown: boolean }> = [];
    prototype.showPopover = function (this: HTMLElement) { shown.add(this); };
    prototype.focus = function (this: HTMLElement, options?: FocusOptions) {
      order.push({ tag: `${this.tagName}:${this.getAttribute("type") ?? ""}`, shown: shown.has(this.closest(".vx-anchored-popup")!) });
      originalFocus.call(this, options);
    };
    try {
      await render(<Harness />);
      await click(opener());
      expect(search()).toBe(document.activeElement);
      // The first focus attempt runs before showPopover() and is a no-op in the
      // browser; the retry after the commit must focus the search with the
      // popover already open.
      expect(order.some(entry => entry.tag === "INPUT:search" && entry.shown)).toBe(true);
    } finally {
      if (originalShow) prototype.showPopover = originalShow;
      else Reflect.deleteProperty(prototype, "showPopover");
      prototype.focus = originalFocus;
    }
  });

  it("routes View details, Manage folders and Create instance intents", async () => {
    await render(<Harness />);
    await click(opener());
    await click(button("View details"));
    expect(onViewDetails).toHaveBeenCalledWith("oak");
    expect(document.activeElement).toBe(opener());

    await click(opener());
    await click(button("Manage folders"));
    expect(onManageFolders).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(opener());

    await click(opener());
    await click(button("Create instance"));
    expect(onCreate).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(opener());
  });

  it("dismisses itself while the selected instance is preparing", async () => {
    await render(<Harness />);
    await click(opener());
    expect(dialog()).not.toBeNull();

    await render(<Harness disabled />);
    expect(dialog()).toBeNull();
    expect(opener().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(opener());
  });

  it("opens above a Home picker at 1050px and keeps 360px inside the viewport", async () => {
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 1050 });
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 720 });
    anchor = { x: 24, y: 460, width: 208, height: 48 };
    // A full-height panel would otherwise start at the top-bar edge (70 px).
    const original = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollHeight");
    Object.defineProperty(HTMLElement.prototype, "scrollHeight", {
      configurable: true,
      get() { return 1000; },
    });
    try {
      await render(<Harness placement="above" />);
      await click(opener());

      const panel = document.querySelector<HTMLElement>(".vx-instance-switcher-popup")!;
      expect(panel.dataset.placement).toBe("top");
      expect(panel.style.width).toBe("360px");
      expect(Number.parseFloat(panel.style.left)).toBeGreaterThanOrEqual(16);
      expect(Number.parseFloat(panel.style.left) + 360).toBeLessThanOrEqual(1050);
      expect(Number.parseFloat(panel.style.top)).toBeLessThan(anchor.y);
      // The upward panel stops below the 82 px shell (plus the 8 px gap), never
      // against the top bar's bottom edge.
      expect(Number.parseFloat(panel.style.top)).toBe(90);
    } finally {
      if (original) Object.defineProperty(HTMLElement.prototype, "scrollHeight", original);
      else Reflect.deleteProperty(HTMLElement.prototype, "scrollHeight");
    }
  });

  it("keeps the section heading row full width so Manage folders is trailing", () => {
    const css = readFileSync("src/components/instance-switcher.css", "utf8");
    expect(css).toContain(".vx-instance-switcher-popup .vx-section-heading__row { inline-size: 100%; }");
    expect(css).not.toMatch(/\.vx-instance-switcher-popup \.vx-section-heading \{[^}]*display: grid/);
  });

  it("reports no matching instances for a query without matches", async () => {
    await render(<Harness />);
    await click(opener());
    await type("zzzz");
    expect(dialog()!.textContent).toContain("No matching instances");
    expect(dialog()!.querySelectorAll('[role="option"]')).toHaveLength(0);
  });
});
