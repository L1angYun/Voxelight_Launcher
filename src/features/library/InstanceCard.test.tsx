// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, createElement, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import type { Instance } from "../../lib/launcher";
import { InstanceCard } from "./InstanceCard";

vi.mock("../../lib/launcher", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/launcher")>()),
  command: vi.fn(async () => null),
  desktop: false,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "full", reducedMotion: false, reducedTransparency: false, highContrast: false }),
}));

const cardCss = readFileSync("src/features/library/library-grid.css", "utf8");

const instance: Instance = {
  id: "fixture-world",
  name: "Survival World",
  versionId: "fabric-loader-0.16.9-1.21.1",
  gameDirectory: "C:\\SyntheticFixture\\world",
  createdAt: "2026-10-25T08:00:00Z",
  lastPlayed: "2026-12-03T08:00:00Z",
  category: "",
  notes: "",
  totalPlayTime: 780,
  loader: "fabric",
  loaderVersion: "0.16.9",
  playDays: { "2026-12-03": 780 },
};

let container: HTMLDivElement;
let root: Root;

const noop = () => {};

async function render(overrides: Partial<ComponentProps<typeof InstanceCard>> = {}) {
  const i18n = createLauncherI18n("en-US", "en-US");
  await i18n.initPromise;
  const props = {
    instance,
    current: true,
    onOpen: noop,
    onLaunch: noop,
    onStop: noop,
    onCancel: noop,
    onLogs: noop,
    onOpenFolder: noop,
    onHide: noop,
    onRecycle: noop,
    onActivate: noop,
    onToggle: noop,
    ...overrides,
  } as ComponentProps<typeof InstanceCard>;
  await act(async () => root.render(createElement(I18nextProvider, { i18n }, createElement(InstanceCard, props))));
}

function button(label: string) {
  return [...container.querySelectorAll<HTMLButtonElement>("button")]
    .find((candidate) => candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
}

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.clearAllMocks();
});

describe("InstanceCard", () => {
  it("draws the PCL version line and a nowrap date on a 172 px md card", async () => {
    await render();
    const card = container.querySelector<HTMLElement>(".vx-instance-card")!;
    expect(card.dataset.instanceId).toBe("fixture-world");
    expect(card.querySelector(".vx-instance-card__version")?.textContent).toBe("Release 1.21.1");
    // The raw directory id is an internal identifier; it lives in the title.
    expect(card.querySelector(".vx-instance-card__versionline")?.getAttribute("title")).toBe("Release 1.21.1 fabric 0.16.9 (fabric-loader-0.16.9-1.21.1)");
    expect(card.querySelector(".vx-instance-card__loader")?.textContent).toBe("Fabric 0.16.9");
    const time = card.querySelector(".vx-instance-card__date time")!;
    expect(time.getAttribute("datetime")).toBe("2026-12-03T08:00:00Z");
    expect(card.querySelector(".vx-instance-card__weeks .vx-play-weeks")).not.toBeNull();
    const button = card.querySelector<HTMLButtonElement>(".vx-instance-card__select")!;
    expect(button.getAttribute("aria-current")).toBe("true");
    // A button hides the role of what is in it, so the chart describes the button.
    const description = document.getElementById(button.getAttribute("aria-describedby")!)!;
    expect(description.firstElementChild?.getAttribute("aria-label")).toMatch(/^Played .+ in the last 8 weeks$/);
    expect(card.querySelector(".vx-lattice-frame[data-selected='true']")).not.toBeNull();
    expect(cardCss).toMatch(/\.vx-instance-card \{[^}]*block-size: var\(--vx-library-card-h\);[^}]*border-radius: var\(--radius-md\);/s);
    expect(cardCss).toMatch(/\.vx-instance-card__date time \{[^}]*white-space: nowrap;/s);
    expect(cardCss).toMatch(/--vx-library-card-h: 172px;/);
  });

  it("lets the list columns ellipsise instead of hard-clipping their labels", () => {
    expect(cardCss).toMatch(/\.vx-instance-sheet--list \{[^}]*padding-inline: var\(--space-1\);/s);
    expect(cardCss).toMatch(/\.vx-instance-card--list \.vx-instance-card__loader \{[^}]*display: block;/s);
    expect(cardCss).toMatch(/\.vx-instance-card--list \.vx-instance-card__version \{[^}]*display: block;/s);
    expect(cardCss).toMatch(/\.vx-instance-card--list \.vx-instance-card__playtime > span \{[^}]*text-overflow: ellipsis;/s);
  });

  it("shows exactly one status mark, the elapsed time and Stop plus Logs while running", async () => {
    await render({ running: true, runningStartedAt: "2026-12-03T08:00:00Z", now: Date.parse("2026-12-03T08:00:12Z") });
    const card = container.querySelector<HTMLElement>(".vx-instance-card")!;
    expect(card.querySelectorAll(".vx-status-mark")).toHaveLength(1);
    expect(card.textContent).toContain("Running");
    expect(card.textContent).toContain("00:12");
    expect(card.querySelector("[data-launch]")).toBeNull();
    expect(button("Stop")).not.toBeUndefined();
    expect(button("Logs")).not.toBeUndefined();
  });

  it("blocks Play with the issue reason but keeps the card readable", async () => {
    await render({ instance: { ...instance, issue: "invalidMainClass" }, current: false });
    const launch = container.querySelector<HTMLButtonElement>("[data-launch]")!;
    expect(launch.disabled).toBe(true);
    expect(launch.title).toContain("main class");
    expect(container.querySelector(".vx-instance-card__status--problem")?.textContent).toContain("Launch blocked");
    expect(container.querySelectorAll(".vx-status-mark")).toHaveLength(1);
  });

  it("reveals the checkbox and selects through it in selection mode", async () => {
    const onToggle = vi.fn();
    await render({ selectionMode: true, checked: true, onToggle });
    const checkbox = container.querySelector<HTMLInputElement>(".vx-instance-card__check input")!;
    expect(checkbox.getAttribute("aria-label")).toBe("Select Survival World");
    expect(checkbox.checked).toBe(true);
    await act(async () => checkbox.click());
    expect(onToggle).toHaveBeenCalledTimes(1);
  });

  it("passes the pointer modifiers to the selection model instead of opening", async () => {
    const onActivate = vi.fn();
    await render({ onActivate });
    const select = container.querySelector<HTMLButtonElement>(".vx-instance-card__select")!;
    await act(async () => {
      select.dispatchEvent(new MouseEvent("click", { bubbles: true, ctrlKey: true }));
    });
    expect(onActivate).toHaveBeenCalledTimes(1);
    expect(onActivate.mock.calls[0][0].ctrlKey).toBe(true);
  });
});
