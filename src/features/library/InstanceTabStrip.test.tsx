// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { InstanceTabStrip } from "./InstanceTabStrip";
import type { InstanceTab } from "./types";

vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));

const css = readFileSync(join(process.cwd(), "src/features/library/instance-tab-strip.css"), "utf8");
const rule = (selector: string) => new RegExp(`(?:^|[\\s,}])${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*\\{([^}]*)\\}`, "m").exec(css)?.[1] ?? "";
let root: Root;
let container: HTMLDivElement;

async function render(value: InstanceTab = "overview", onChange = vi.fn()) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  await act(async () => root.render(createElement(I18nextProvider, { i18n },
    createElement(InstanceTabStrip, { value, onChange }))));
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("InstanceTabStrip", () => {
  it("renders the five workspace tabs horizontally with 16 px icons", async () => {
    await render();
    const tabs = [...container.querySelectorAll<HTMLElement>('[role="tab"]')];
    expect(tabs.map((tab) => tab.dataset.tab)).toEqual(["overview", "content", "worlds", "logs", "settings"]);
    expect(tabs.map((tab) => tab.textContent)).toEqual(["Overview", "Content", "Worlds", "Logs", "Settings"]);
    expect(tabs.every((tab) => tab.getAttribute("aria-selected") === (tab.dataset.tab === "overview" ? "true" : "false"))).toBe(true);
    expect(tabs.find((tab) => tab.dataset.tab === "settings")?.getAttribute("aria-label")).toBe("Instance settings");
    expect(tabs.find((tab) => tab.dataset.tab === "overview")?.getAttribute("aria-label")).toBeNull();
    expect([...container.querySelectorAll<SVGElement>('[role="tab"] svg')].every((icon) => icon.getAttribute("width") === "16")).toBe(true);
    expect(container.querySelector('[role="tablist"]')?.getAttribute("aria-orientation")).toBe("horizontal");
  });

  it("moves the roving focus with the arrow keys and selects as it moves", async () => {
    const onChange = vi.fn();
    await render("overview", onChange);
    const first = container.querySelector<HTMLButtonElement>('[role="tab"][data-tab="overview"]')!;
    await act(async () => {
      first.focus();
      first.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(onChange).toHaveBeenLastCalledWith("content");
    expect(document.activeElement).toBe(container.querySelector('[role="tab"][data-tab="content"]'));
    await act(async () => {
      (document.activeElement as HTMLElement).dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    });
    expect(onChange).toHaveBeenLastCalledWith("settings");
  });

  it("keeps the band 44 px with a sticky top offset from its container", () => {
    expect(rule(".vx-instance-tabstrip")).toMatch(/position:\s*sticky;/);
    expect(rule(".vx-instance-tabstrip")).toMatch(/min-block-size:\s*var\(--row-md\);/);
    expect(rule(".vx-instance-tabstrip")).toMatch(/inset-block-start:\s*var\(--vx-instance-tabstrip-top, 0px\);/);
  });
});
