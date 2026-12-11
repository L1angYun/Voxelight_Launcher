// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { HomeAnimationSelector } from "./HomeAnimationSelector";

const appearance = { effects: "lite", reducedMotion: false, reducedTransparency: false, highContrast: false };
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));
vi.mock("../../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children: React.ReactNode; className?: string }) => createElement("div", { className }, children),
}));

let root: Root, container: HTMLDivElement;
const onChange = vi.fn();
const group = () => container.querySelector<HTMLElement>('[role="group"]')!;
const poses = () => [...group().querySelectorAll<HTMLButtonElement>("button")];
async function render(locale = "zh-CN", props: Partial<Parameters<typeof HomeAnimationSelector>[0]> = {}) {
  const i18n = createLauncherI18n(locale, locale);
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n }, createElement(HomeAnimationSelector, {
    value: "idle", onChange, visible: true, ...props,
  }))));
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  appearance.effects = "lite"; appearance.reducedMotion = false;
  appearance.reducedTransparency = false; appearance.highContrast = false;
  onChange.mockReset();
  container = document.createElement("div"); container.className = "vx-glass-provider";
  document.body.append(container); root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount()); container.remove(); vi.restoreAllMocks();
});

describe("home animation selector", () => {
  it.each([
    ["zh-CN", "动画模式", "站立", "行走", "奔跑"],
    ["en-US", "Animation mode", "Idle", "Walk", "Run"],
  ])("shows every translated pose at once and picks one with a click in %s", async (locale, label, idle, walk, run) => {
    await render(locale);
    expect(group().getAttribute("aria-label")).toBe(label);
    expect(poses().map(pose => pose.textContent)).toEqual([idle, walk, run]);
    expect(poses().map(pose => pose.getAttribute("aria-pressed"))).toEqual(["true", "false", "false"]);
    // No menu: nothing opens over the character the poses preview.
    expect(container.querySelector('[role="combobox"], [role="listbox"]')).toBeNull();
    await act(async () => poses()[2].click());
    expect(onChange).toHaveBeenCalledExactlyOnceWith("run");
    await render(locale, { value: "run" });
    expect(poses().map(pose => pose.getAttribute("aria-pressed"))).toEqual(["false", "false", "true"]);
  });

  it("takes keyboard focus and a key press while its hover state is hidden", async () => {
    await render("en-US", { visible: false, "aria-label": "Preview pose" });
    expect(group().getAttribute("aria-label")).toBe("Preview pose");
    poses()[1].focus();
    expect(document.activeElement).toBe(poses()[1]);
    await act(async () => poses()[1].click());
    expect(onChange).toHaveBeenCalledExactlyOnceWith("walk");
  });

  it("cannot change the selected pose while disabled for a launch state", async () => {
    await render("en-US", { value: "run", disabled: true });
    expect(poses().every(pose => pose.disabled)).toBe(true);
    await act(async () => poses()[0].click());
    expect(onChange).not.toHaveBeenCalled();
    expect(poses()[2].getAttribute("aria-pressed")).toBe("true");
  });

  it.each(["lite", "reduced motion"])("keeps the poses on one glass pill under %s", async policy => {
    appearance.effects = policy === "lite" ? "lite" : "full";
    appearance.reducedMotion = policy === "reduced motion";
    await render("en-US");
    const selector = container.querySelector<HTMLElement>(".vx-home-animation-selector")!;
    expect(selector.dataset.motion).toBe("reduced");
    expect(selector.querySelector(".vx-home-animation-selector__surface .vx-segmented")).not.toBeNull();
    expect(poses()).toHaveLength(3);
  });
});
