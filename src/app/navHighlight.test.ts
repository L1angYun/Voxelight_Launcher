// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse, type AtRule, type Node } from "postcss";
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n, type LauncherI18n } from "../i18n";
import { FloatingNav, type NavigationPage } from "./FloatingNav";
import { isLayerPage } from "./navigation";

const appearanceState = vi.hoisted(() => ({
  effects: "full" as "full" | "lite",
  reducedMotion: false,
  reducedTransparency: false,
  highContrast: false,
}));

vi.mock("./AppearanceProvider", () => ({
  useAppearance: () => appearanceState,
  useOptionalAppearance: () => appearanceState,
}));

vi.mock("../visual/glass/GlassSystem", () => ({
  GlassSurface: ({ children, className }: { children?: ReactNode; className?: string }) =>
    createElement("div", { className }, children),
}));

const allPages = new Set<NavigationPage>([
  "home",
  "library",
  "discover",
  "multiplayer",
  "settings",
  "downloads",
  "accounts",
]);
const pageOrder: NavigationPage[] = [
  "home",
  "library",
  "discover",
  "multiplayer",
  "settings",
  "downloads",
  "accounts",
];

let i18n: LauncherI18n;
let container: HTMLDivElement;
let root: Root;
let originalGetBoundingClientRect: typeof HTMLElement.prototype.getBoundingClientRect;

function stubMatchMedia(activeQueries: ReadonlySet<string> = new Set()) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: (query: string) => ({
      matches: activeQueries.has(query),
      media: query,
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }),
  });
}

function makeRect(left: number, top: number, width: number, height: number): DOMRect {
  return {
    left,
    top,
    right: left + width,
    bottom: top + height,
    width,
    height,
    x: left,
    y: top,
    toJSON() {
      return this;
    },
  } as DOMRect;
}

async function renderNav(props: Partial<Parameters<typeof FloatingNav>[0]> & { page?: NavigationPage } = {}) {
  const page = props.page ?? "home";
  const fullProps: Parameters<typeof FloatingNav>[0] = {
    page,
    destination: isLayerPage(page) ? "library" : page,
    onOpenInstance: () => {},
    onSearch: () => {},
    onManageFolders: () => {},
    onNavigate: props.onNavigate ?? (() => {}),
    implemented: props.implemented ?? allPages,
    activeTaskCount: props.activeTaskCount ?? 0,
    libraryBadgeCount: props.libraryBadgeCount ?? 0,
    libraryArrivalKey: props.libraryArrivalKey ?? 0,
    ...props,
  };
  await act(async () => {
    root.render(createElement(I18nextProvider, { i18n }, createElement(FloatingNav, fullProps)));
  });
}

describe("floating nav highlight", () => {
  beforeEach(async () => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    appearanceState.effects = "full";
    appearanceState.reducedMotion = false;
    appearanceState.reducedTransparency = false;
    appearanceState.highContrast = false;
    stubMatchMedia();

    i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;

    originalGetBoundingClientRect = HTMLElement.prototype.getBoundingClientRect;
    HTMLElement.prototype.getBoundingClientRect = function mockBoundingRect() {
      if (this.classList?.contains("vx-floating-nav")) {
        return makeRect(0, 8, 700, 48);
      }
      const pageId = this.dataset?.page as NavigationPage | undefined;
      if (pageId) {
        const idx = pageOrder.indexOf(pageId);
        if (idx >= 0) return makeRect(20 + idx * 92, 14, 76, 36);
      }
      return makeRect(0, 0, 0, 0);
    };

    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    HTMLElement.prototype.getBoundingClientRect = originalGetBoundingClientRect;
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("shows only the lens on the destination while the lens is still moving", () => {
    const rules: { media: string | null; transparent: boolean }[] = [];
    parse(readFileSync("src/app/shell.css", "utf8")).walkRules((rule) => {
      if (!rule.selectors.includes('.vx-floating-nav[data-motion-settled="false"] .vx-floating-nav__item.is-active')) return;
      let media: string | null = null;
      for (let parent: Node["parent"] = rule.parent; parent; parent = parent.parent) {
        if (parent.type === "atrule" && (parent as AtRule).name === "media") { media = (parent as AtRule).params; break; }
      }
      rules.push({ media, transparent: rule.nodes.some((node) => node.type === "decl" && node.prop === "background-color" && node.value === "transparent") });
    });
    // Outside the hover media query, and more specific than `.vx-bar-control:hover`, so the
    // pointer's hover fill never shows as a second highlight under the travelling lens.
    expect(rules).toEqual([{ media: null, transparent: true }]);
  });

  it("clears the outgoing label while the lens travels", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", () => 1);
    vi.stubGlobal("cancelAnimationFrame", () => {});
    await renderNav({ page: "home" });
    expect(container.querySelector('[data-page="home"]')?.classList.contains("is-highlight")).toBe(true);
    await renderNav({ page: "settings" });
    expect(container.querySelectorAll(".vx-floating-nav__item.is-highlight")).toHaveLength(0);
  });

  it("switches the destination label at the midpoint of the layer lens fade", async () => {
    vi.useFakeTimers();
    await renderNav({ page: "library" });
    const library = () => container.querySelector<HTMLElement>('[data-page="library"]')!;
    expect(library().classList.contains("is-highlight")).toBe(true);

    await renderNav({ page: "downloads" });
    expect(library().classList.contains("is-highlight")).toBe(true);
    await act(async () => { vi.advanceTimersByTime(39); });
    expect(library().classList.contains("is-highlight")).toBe(true);
    await act(async () => { vi.advanceTimersByTime(1); });
    expect(library().classList.contains("is-highlight")).toBe(false);

    await renderNav({ page: "library" });
    expect(library().classList.contains("is-highlight")).toBe(false);
    await act(async () => { vi.advanceTimersByTime(39); });
    expect(library().classList.contains("is-highlight")).toBe(false);
    await act(async () => { vi.advanceTimersByTime(1); });
    expect(library().classList.contains("is-highlight")).toBe(true);
  });

  it("renders LensTrail as the first child inside <nav> on multi-item jumps", async () => {
    vi.useFakeTimers();
    await renderNav({ page: "home" });
    const nav = container.querySelector<HTMLElement>("nav.vx-floating-nav");
    expect(nav).not.toBeNull();
    expect(nav?.querySelector(".vx-lens-trail-layer")).toBeNull();

    await renderNav({ page: "settings" });
    const trail = nav?.firstElementChild;
    expect(trail?.classList.contains("vx-lens-trail-layer")).toBe(true);
    expect(nav?.querySelectorAll(".vx-floating-nav__indicator-slot")).toHaveLength(1);
    expect(trail?.querySelectorAll(".vx-lens-trail__dot").length).toBeGreaterThan(0);

    await act(async () => {
      vi.advanceTimersByTime(360);
    });
    expect(nav?.querySelector(".vx-lens-trail-layer")).toBeNull();
  });

  it("hides the existing lens on layer pages and marks the layer chip", async () => {
    await renderNav({ page: "library" });
    const lens = container.querySelector<HTMLElement>(".vx-floating-nav__indicator-slot")!;
    await renderNav({ page: "downloads" });
    expect(lens.dataset.activeId).toBe("library");
    expect(lens.dataset.visible).toBe("false");
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();
    expect(container.querySelector('[data-layer="downloads"]')?.getAttribute("aria-current")).toBe("page");
    await renderNav({ page: "library" });
    expect(lens.dataset.visible).toBe("true");
    expect(container.querySelector(".vx-floating-nav__indicator-slot")).toBe(lens);
  });

  it("renders libraryBadgeCount > 0 on [data-page='library'] and appends count to aria-label", async () => {
    await renderNav({ page: "home", libraryBadgeCount: 0 });
    const libraryBtn = container.querySelector<HTMLButtonElement>('[data-page="library"]');
    expect(libraryBtn).not.toBeNull();
    expect(libraryBtn?.querySelector(".vx-floating-nav__count")).toBeNull();
    const baseLabel = libraryBtn?.getAttribute("aria-label") ?? "";
    expect(baseLabel).not.toContain("(3)");

    await renderNav({ page: "home", libraryBadgeCount: 3 });
    const badge = libraryBtn?.querySelector(".vx-floating-nav__count");
    expect(badge?.textContent).toBe("3");
    expect(badge?.getAttribute("aria-hidden")).toBe("true");
    expect(libraryBtn?.getAttribute("aria-label")).toBe(`${baseLabel} (3)`);
  });

  it("pulses data-arrival-pulse for 180ms in Full mode and suppresses in Lite, RM, and HC", async () => {
    vi.useFakeTimers();
    await renderNav({ page: "home", libraryBadgeCount: 1, libraryArrivalKey: 0 });
    const libraryBtn = container.querySelector<HTMLButtonElement>('[data-page="library"]');
    expect(libraryBtn?.getAttribute("data-arrival-pulse")).toBeNull();

    await renderNav({ page: "home", libraryBadgeCount: 1, libraryArrivalKey: 1 });
    expect(libraryBtn?.getAttribute("data-arrival-pulse")).toBe("true");
    expect(libraryBtn?.querySelector(":scope > svg")).not.toBeNull();

    await act(async () => {
      vi.advanceTimersByTime(179);
    });
    expect(libraryBtn?.getAttribute("data-arrival-pulse")).toBe("true");

    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    expect(libraryBtn?.getAttribute("data-arrival-pulse")).toBeNull();

    // Suppressed in Lite, Reduced Motion, and High Contrast modes.
    for (const override of [
      { effects: "lite" as const },
      { reducedMotion: true },
      { highContrast: true },
    ]) {
      appearanceState.effects = override.effects ?? "full";
      appearanceState.reducedMotion = override.reducedMotion ?? false;
      appearanceState.highContrast = override.highContrast ?? false;
      const nextKey = override.effects ? 2 : override.reducedMotion ? 3 : 4;
      await renderNav({ page: "home", libraryBadgeCount: 1, libraryArrivalKey: nextKey });
      expect(libraryBtn?.getAttribute("data-arrival-pulse")).toBeNull();
    }

    // Suppressed when media query matches forced-colors or reduced motion.
    appearanceState.effects = "full";
    appearanceState.reducedMotion = false;
    appearanceState.highContrast = false;
    stubMatchMedia(new Set(["(prefers-reduced-motion: reduce)"]));
    await renderNav({ page: "home", libraryBadgeCount: 1, libraryArrivalKey: 5 });
    expect(libraryBtn?.getAttribute("data-arrival-pulse")).toBeNull();
  });
});
