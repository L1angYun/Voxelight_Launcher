// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { Select, type SelectOption } from "./Select";
import { Dialog } from "./Dialog";
import { MotionConfig } from "motion/react";

vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className, style }: { children: React.ReactNode; className?: string; style?: React.CSSProperties }) => createElement("div", { className, style, "data-test-glass": true }, children),
}));
const appearance = vi.hoisted(() => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }));
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));

const options: SelectOption[] = [
  { value: "official", label: "Official only" },
  { value: "blocked", label: "Unavailable mirror", disabled: true },
  { value: "auto", label: "Automatic fallback" },
  { value: "bmclapi", label: "BMCLAPI preferred" },
];
let root: Root;
let container: HTMLDivElement;
let onChange: Mock<(value: string) => void>;
let dialogChanges: Mock<(open: boolean) => void>;
let openChanges: Mock<(open: boolean) => void>;
const anchor = { y: 600 };

function trigger() { return container.querySelector<HTMLButtonElement>('[role="combobox"]')!; }
function listbox() { return [...document.querySelectorAll<HTMLElement>('[role="listbox"]')].find((list) => !list.closest('[aria-hidden="true"]')) ?? null; }
function active() { return document.getElementById(trigger().getAttribute("aria-activedescendant") ?? ""); }
async function key(value: string) {
  await act(async () => trigger().dispatchEvent(new KeyboardEvent("keydown", { key: value, bubbles: true, cancelable: true })));
}
async function render({ choices = options, disabled = false, dialog = false, material, showSelectedMetadata, compact }: { choices?: SelectOption[]; disabled?: boolean; dialog?: boolean; material?: "flat" | "glass"; showSelectedMetadata?: boolean; compact?: boolean } = {}) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  const control = createElement(MotionConfig, { skipAnimations: appearance.effects !== "full", reducedMotion: appearance.reducedMotion ? "always" : "never" },
    createElement(Select, { id: "source", "aria-label": "Game download source", value: "official", options: choices, onChange, onOpenChange: openChanges, disabled, material, showSelectedMetadata, compact }));
  await act(async () => root.render(createElement(I18nextProvider, { i18n }, dialog
    ? createElement(Dialog, { open: true, onOpenChange: dialogChanges, title: "Install" }, control)
    : createElement("div", { style: { overflow: "hidden", transform: "translateX(0)" } }, control))));
}

it("shows a group's heading once above its options, and the keys pass it by", async () => {
  await render({ choices: [
    { value: "official", label: "Official only", group: "Mirrors" },
    { value: "bmcl", label: "BMCLAPI", group: "Mirrors" },
    { value: "auto", label: "Automatic", group: "Other" },
  ] });
  await key("ArrowDown");
  const headings = [...listbox()!.querySelectorAll(".vx-select__group")];
  expect(headings.map((item) => item.textContent)).toEqual(["Mirrors", "Other"]);
  expect(headings.every((item) => item.getAttribute("role") === "presentation" && item.getAttribute("aria-hidden") === "true")).toBe(true);
  expect(listbox()!.querySelectorAll('[role="option"]')).toHaveLength(3);
  await key("ArrowDown");
  await key("ArrowDown");
  await key("Enter");
  expect(onChange).toHaveBeenLastCalledWith("auto");
});

it("a surrounding label focuses the select without opening it, as a native one does", async () => {
  await render();
  await act(async () => root.render(createElement("label", null, createElement("span", { id: "hint" }, "Used for game files"),
    createElement(MotionConfig, { skipAnimations: true }, createElement(Select, { "aria-label": "Source", value: "official", options, onChange })))));
  await act(async () => document.getElementById("hint")!.click());
  expect(document.activeElement).toBe(trigger());
  expect(trigger().getAttribute("aria-expanded")).toBe("false");
  await act(async () => trigger().click());
  expect(trigger().getAttribute("aria-expanded")).toBe("true");
});

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  anchor.y = 600;
  appearance.effects = "lite"; appearance.reducedMotion = true;
  onChange = vi.fn<(value: string) => void>();
  dialogChanges = vi.fn<(open: boolean) => void>();
  openChanges = vi.fn<(open: boolean) => void>();
  Object.defineProperty(window, "innerWidth", { configurable: true, value: 1050 });
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 720 });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value: function () { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value: function () { this.open = false; } });
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", { configurable: true, value: () => {} });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return this.getAttribute("role") === "combobox" ? new DOMRect(24, anchor.y, 260, 48) : new DOMRect();
  });
  container = document.createElement("div");
  container.className = "vx-glass-provider";
  container.dataset.glassMode = "lite";
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("shared Select", () => {
  it("keeps the open notification until a pointer exit completes", async () => {
    vi.useFakeTimers(); appearance.effects = "full"; appearance.reducedMotion = false;
    await render();
    await act(async () => trigger().dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
    await act(async () => vi.advanceTimersByTimeAsync(220));
    await act(async () => document.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true })));
    expect(openChanges.mock.calls).toEqual([[true]]);
    await act(async () => vi.advanceTimersByTimeAsync(220));
    expect(openChanges.mock.calls).toEqual([[true], [false]]);
  });

  it("does not report a stale pointer exit after reopening and closes immediately for the keyboard", async () => {
    vi.useFakeTimers(); appearance.effects = "full"; appearance.reducedMotion = false;
    await render();
    const pointerToggle = () => act(async () => trigger().dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
    await pointerToggle(); await act(async () => vi.advanceTimersByTimeAsync(220));
    await pointerToggle(); await pointerToggle();
    await act(async () => vi.advanceTimersByTimeAsync(220));
    expect(trigger().getAttribute("aria-expanded")).toBe("true");
    expect(openChanges.mock.calls).toEqual([[true]]);
    await key("Escape");
    expect(openChanges.mock.calls).toEqual([[true], [false]]);
  });

  it("reports closure if an animated popup unmounts before its exit completes", async () => {
    vi.useFakeTimers(); appearance.effects = "full"; appearance.reducedMotion = false;
    await render();
    await act(async () => trigger().dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
    await act(async () => vi.advanceTimersByTimeAsync(220));
    await act(async () => trigger().dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
    expect(openChanges.mock.calls).toEqual([[true]]);
    await act(async () => root.render(null));
    expect(openChanges.mock.calls).toEqual([[true], [false]]);
  });

  it("reports a single open lifecycle while keyboard navigation changes the active option", async () => {
    await render();
    await key("ArrowDown");
    await key("ArrowDown");
    await key("Home");
    expect(openChanges.mock.calls).toEqual([[true]]);
    await key("Escape");
    expect(openChanges.mock.calls).toEqual([[true], [false]]);
  });

  it.each(["unmount", "disabled"])("reports closure when an open select becomes %s", async (reason) => {
    await render();
    await key("ArrowDown");
    expect(openChanges.mock.calls).toEqual([[true]]);
    if (reason === "unmount") await act(async () => root.render(null));
    else await render({ disabled: true });
    expect(openChanges.mock.calls).toEqual([[true], [false]]);
    expect(listbox()).toBeNull();
  });

  it("keeps ordinary triggers flat while every popup uses glass", async () => {
    await render();
    await key("ArrowDown");
    expect(document.querySelectorAll("[data-test-glass]")).toHaveLength(1);
    expect(trigger().closest("[data-test-glass]")).toBeNull();
    expect(listbox()?.closest("[data-test-glass]")?.classList.contains("vx-listbox-surface")).toBe(true);
    await key("Escape");
    await render({ material: "glass" });
    await key("ArrowDown");
    expect(document.querySelectorAll("[data-test-glass]")).toHaveLength(2);
    expect(listbox()).not.toBeNull();
  });
  it("has one visible control and no native select, and selects real rendered options", async () => {
    await render();
    expect(container.querySelector("select")).toBeNull();
    expect(trigger().textContent).toContain("Official only");
    await act(async () => trigger().click());
    const option = [...listbox()!.querySelectorAll<HTMLElement>('[role="option"]')].find((item) => item.textContent?.includes("BMCLAPI"))!;
    await act(async () => option.click());
    expect(onChange).toHaveBeenCalledExactlyOnceWith("bmclapi");
    expect(listbox()).toBeNull();
  });

  it("keeps focus on its trigger, skips disabled rows and commits with Enter", async () => {
    await render();
    trigger().focus();
    await key("ArrowDown");
    await key("ArrowDown");
    expect(active()?.textContent).toContain("Automatic fallback");
    expect(document.activeElement).toBe(trigger());
    expect(onChange).not.toHaveBeenCalled();
    await key("Enter");
    expect(onChange).toHaveBeenCalledExactlyOnceWith("auto");
  });

  it("does not open or emit selection when disabled or all options are unavailable", async () => {
    await render({ disabled: true });
    await act(async () => trigger().click());
    expect(listbox()).toBeNull();
    await render({ choices: [{ value: "official", label: "Unavailable", disabled: true }] });
    await act(async () => trigger().click());
    expect(listbox()).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("places a bounded shared popup above a low trigger outside its clipped wrapper", async () => {
    await render();
    await act(async () => trigger().click());
    const popup = document.querySelector<HTMLElement>(".vx-listbox-popover");
    expect(popup).not.toBeNull();
    expect(popup!.parentElement).toBe(container);
    expect(popup!.dataset.placement).toBe("top");
    expect(Number.parseFloat(popup!.style.top)).toBeGreaterThanOrEqual(16);
  });

  it("shows the chosen option's metadata in the closed control unless asked not to", async () => {
    const choices: SelectOption[] = [{ value: "official", label: "Official only", metadata: "Mojang" }, { value: "auto", label: "Automatic" }];
    await render({ choices });
    expect(trigger().textContent).toBe("Official onlyMojang");
    await render({ choices, showSelectedMetadata: false });
    expect(trigger().textContent).toBe("Official only");
    await act(async () => trigger().click());
    expect(listbox()?.textContent).toContain("Mojang");
  });

  it("keeps the compact closed control on one line with its metadata trailing", async () => {
    const choices: SelectOption[] = [{ value: "official", label: "Official only", metadata: "Mojang" }, { value: "auto", label: "Automatic" }];
    await render({ choices, compact: true });
    expect(container.querySelector(".vx-select")?.hasAttribute("data-compact")).toBe(true);
    expect(trigger().querySelector(".vx-select__text")?.textContent).toBe("Official onlyMojang");
    expect(trigger().querySelector(".vx-select__value")?.textContent).toBe("Official only");
    expect(trigger().querySelector(".vx-select__metadata")?.textContent).toBe("Mojang");
    await act(async () => trigger().click());
    expect(listbox()?.textContent).toContain("Mojang");
  });

  it("keeps a dialog menu inside that dialog and Escape closes only the menu", async () => {
    await render({ dialog: true });
    await key("ArrowDown");
    const popup = document.querySelector<HTMLElement>(".vx-listbox-popover");
    expect(popup?.parentElement).toBe(container.querySelector("dialog"));
    await key("Escape");
    expect(listbox()).toBeNull();
    expect(dialogChanges).not.toHaveBeenCalled();
    expect(container.querySelector("dialog")!.open).toBe(true);
  });
});
