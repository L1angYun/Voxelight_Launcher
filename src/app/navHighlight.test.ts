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

  describe("the lens on a click", () => {
    let frames: Map<number, FrameRequestCallback>;
    let now: number;
    let layoutChanged: () => void;

    /** Runs one display frame and returns the lens's place along the bar. */
    async function nextFrame(milliseconds = 16): Promise<number> {
      now += milliseconds;
      const due = [...frames.values()];
      frames.clear();
      await act(async () => { for (const run of due) run(now); });
      const transform = container.querySelector<HTMLElement>(".vx-floating-nav__indicator-slot")!.style.transform;
      return Number(/translate3d\(([-\d.]+)px/.exec(transform)?.[1]);
    }
    async function settle(): Promise<number> {
      let x = await nextFrame();
      for (let i = 0; i < 200 && frames.size; i += 1) x = await nextFrame();
      return x;
    }

    beforeEach(() => {
      frames = new Map();
      now = 1000;
      let id = 0;
      vi.stubGlobal("requestAnimationFrame", (run: FrameRequestCallback) => { frames.set(++id, run); return id; });
      vi.stubGlobal("cancelAnimationFrame", (handle: number) => { frames.delete(handle); });
      const observers: Array<() => void> = [];
      layoutChanged = () => observers.forEach((notify) => notify());
      vi.stubGlobal("ResizeObserver", class {
        constructor(notify: () => void) { observers.push(notify); }
        observe() {}
        unobserve() {}
        disconnect() {}
      });
      // Every font is loaded, as on any click after the launcher's start.
      Object.defineProperty(document, "fonts", { configurable: true, value: { ready: Promise.resolve(), addEventListener() {}, removeEventListener() {} } });
    });
    afterEach(() => { Reflect.deleteProperty(document, "fonts"); });

    it("travels to the clicked destination instead of appearing there", async () => {
      await renderNav({ page: "home" });
      expect(await settle()).toBe(20);
      await renderNav({ page: "settings" });
      const places = [await nextFrame(), await nextFrame(), await nextFrame(), await nextFrame(), await nextFrame()];
      expect(places.filter((x) => x > 21 && x < 387).length, JSON.stringify(places)).toBeGreaterThanOrEqual(3);
      expect(await settle()).toBe(388);
    });

    it("keeps travelling when the layout changes on the way", async () => {
      await renderNav({ page: "home" });
      await settle();
      await renderNav({ page: "settings" });
      // Once before the first step and once in flight: the bar got 10 px of new content.
      const measured = HTMLElement.prototype.getBoundingClientRect;
      let shift = 10;
      HTMLElement.prototype.getBoundingClientRect = function moved() {
        const rect = measured.call(this);
        return this.dataset?.page ? makeRect(rect.left + shift, rect.top, rect.width, rect.height) : rect;
      };
      layoutChanged();
      const places = [await nextFrame(), await nextFrame(), await nextFrame(), await nextFrame(), await nextFrame(), await nextFrame()];
      shift = 20;
      layoutChanged();
      for (let i = 0; i < 6; i += 1) places.push(await nextFrame());
      const steps = places.map((x, i) => x - (i ? places[i - 1] : 20));
      expect(Math.max(...steps), JSON.stringify(places)).toBeLessThan(120);
      expect(places.filter((x) => x > 21 && x < 390).length, JSON.stringify(places)).toBeGreaterThanOrEqual(3);
      expect(await settle()).toBe(408);
    });

    it("waits for a page that holds up one frame instead of arriving unseen", async () => {
      await renderNav({ page: "home" });
      await settle();
      await renderNav({ page: "settings" });
      const before = [await nextFrame(), await nextFrame(), await nextFrame()].at(-1)!;
      const after = await nextFrame(320);
      expect(after).toBeGreaterThan(before);
      expect(after, "the slide goes on where it was").toBeLessThan(250);
      const places = [after, await nextFrame(), await nextFrame(), await nextFrame()];
      expect(places.filter((x) => x < 387).length, JSON.stringify(places)).toBeGreaterThanOrEqual(3);
      expect(await settle()).toBe(388);
    });

    const highlighted = () => [...container.querySelectorAll<HTMLElement>(".is-highlight")].map((item) => item.dataset.page);
    const press = (id: NavigationPage, type: "keydown" | "keyup") => act(async () => {
      container.querySelector<HTMLElement>(`[data-page="${id}"]`)!.dispatchEvent(new KeyboardEvent(type, { key: "Enter", bubbles: true }));
    });

    it("marks the destination when the press is still moving as the page changes", async () => {
      await renderNav({ page: "home" });
      await settle();
      await press("library", "keydown");
      for (let i = 0; i < 4; i += 1) await nextFrame();
      await press("library", "keyup");
      await renderNav({ page: "library" });
      expect(highlighted()).toEqual([]);
      expect(await settle()).toBe(112);
      expect(highlighted()).toEqual(["library"]);
    });

    it("lights the destination once the slider covers it, not after its last small movement", async () => {
      await renderNav({ page: "home" });
      await settle();
      await renderNav({ page: "settings" });
      let x = 20;
      while (frames.size && highlighted().length === 0) x = await nextFrame();
      expect(highlighted()).toEqual(["settings"]);
      expect(x, "the slider is over the label").toBeGreaterThan(360);
      expect(frames.size, "and still coming to rest").toBeGreaterThan(0);
      expect(await settle()).toBe(388);
      expect(highlighted()).toEqual(["settings"]);
    });

    it.each([320, 300, 280, 260, 240])("lights no label that it only passes (turned at %i)", async (turn) => {
      await renderNav({ page: "settings" });
      await settle();
      await renderNav({ page: "home" });
      // At full speed towards the label that becomes the destination now.
      let x = 388;
      while (x > turn) x = await nextFrame();
      await renderNav({ page: "discover" });
      for (const places = [x]; places.length < 60 && frames.size;) {
        places.push(x = await nextFrame());
        if (highlighted().length) break;
      }
      expect(highlighted()).toEqual(["discover"]);
      const after = [];
      for (let i = 0; i < 200 && frames.size; i += 1) after.push(await nextFrame());
      expect(Math.max(...after.map((at) => Math.abs(at - 204))), "it stays on the label that it lit").toBeLessThan(16);
    });

    it("lights nothing when a layer page opens before it has arrived", async () => {
      await renderNav({ page: "home" });
      await settle();
      await renderNav({ page: "settings" });
      for (let i = 0; i < 4; i += 1) await nextFrame();
      await renderNav({ page: "downloads" });
      expect(highlighted()).toEqual([]);
    });

    it("marks the last destination when the page changes again on the way", async () => {
      await renderNav({ page: "home" });
      await settle();
      await renderNav({ page: "settings" });
      for (let i = 0; i < 8; i += 1) await nextFrame();
      await renderNav({ page: "library" });
      await nextFrame();
      expect(highlighted(), "no label is current while the lens travels").toEqual([]);
      expect(await settle()).toBe(112);
      expect(highlighted()).toEqual(["library"]);
    });

    it("stays where it is when a layer page hides it during a drag", async () => {
      const pointer = (type: string, id: NavigationPage) => act(async () => {
        const item = container.querySelector<HTMLElement>(`[data-page="${id}"]`)!;
        const { left, top } = item.getBoundingClientRect();
        const event = new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, buttons: 1, clientX: left + 30, clientY: top + 10 });
        Object.defineProperty(event, "pointerId", { value: 1 });
        item.dispatchEvent(event);
      });
      const slot = () => container.querySelector<HTMLElement>(".vx-floating-nav__indicator-slot")!;
      const onNavigate = vi.fn();
      await renderNav({ page: "home", onNavigate });
      await settle();
      await pointer("pointerdown", "home");
      await nextFrame();
      await pointer("pointermove", "library");
      for (let i = 0; i < 4; i += 1) await nextFrame();
      await renderNav({ page: "downloads", onNavigate });
      const hidden = slot().style.cssText;
      expect(slot().style.getPropertyValue("--jelly-energy"), "no deformation is left on the hidden lens").toBe("");
      await pointer("pointermove", "settings");
      await nextFrame();
      expect(slot().style.cssText).toBe(hidden);
      // The gesture ended with the page it belonged to: letting go goes nowhere.
      await pointer("pointerup", "settings");
      expect(onNavigate).not.toHaveBeenCalled();
      expect(container.querySelector<HTMLElement>(".vx-floating-nav")!.dataset.dragging).not.toBe("true");
      expect(container.querySelector(".is-drag-target")).toBeNull();
      // The next press is a press again.
      for (const type of ["pointerdown", "pointerup", "click"]) await pointer(type, "library");
      expect(onNavigate.mock.calls).toEqual([["library"]]);
    });

    it("follows a layout change at once while it rests", async () => {
      await renderNav({ page: "settings" });
      expect(await settle()).toBe(388);
      const measured = HTMLElement.prototype.getBoundingClientRect;
      HTMLElement.prototype.getBoundingClientRect = function moved() {
        const rect = measured.call(this);
        return this.dataset?.page ? makeRect(rect.left + 40, rect.top, rect.width, rect.height) : rect;
      };
      window.dispatchEvent(new Event("resize"));
      const places = new Set<number>();
      for (let i = 0; i < 12; i += 1) places.add(await nextFrame());
      expect([...places]).toEqual([388, 428]);
    });

    it("glides width and height on springs between items of different sizes", async () => {
      HTMLElement.prototype.getBoundingClientRect = function sizedRect() {
        if (this.classList?.contains("vx-floating-nav")) return makeRect(0, 8, 700, 48);
        if (this.dataset?.page === "home") return makeRect(20, 14, 72, 36);
        if (this.dataset?.page === "library") return makeRect(112, 11, 86, 42);
        return makeRect(0, 0, 0, 0);
      };
      const slot = () => container.querySelector<HTMLElement>(".vx-floating-nav__indicator-slot")!;
      await renderNav({ page: "home" });
      await settle();
      expect(slot().style.width).toBe("72px");
      expect(slot().style.height).toBe("36px");

      await renderNav({ page: "library" });
      const widths: number[] = [];
      const heights: number[] = [];
      for (let i = 0; i < 6; i += 1) {
        await nextFrame();
        widths.push(Number.parseFloat(slot().style.width));
        heights.push(Number.parseFloat(slot().style.height));
      }
      expect(widths.filter((w) => w > 72.5 && w < 85.5).length, JSON.stringify(widths)).toBeGreaterThanOrEqual(3);
      expect(heights.filter((h) => h > 36.2 && h < 41.8).length, JSON.stringify(heights)).toBeGreaterThanOrEqual(3);

      await settle();
      expect(slot().style.width).toBe("86px");
      expect(slot().style.height).toBe("42px");
    });

    it("clamps horizontal travel using the animated width", async () => {
      let settingsRect = makeRect(428, 14, 72, 36);
      HTMLElement.prototype.getBoundingClientRect = function boundedRect() {
        if (this.classList?.contains("vx-floating-nav")) return makeRect(0, 8, 500, 48);
        if (this.dataset?.page === "home") return makeRect(20, 14, 72, 36);
        if (this.dataset?.page === "settings") return settingsRect;
        return makeRect(0, 0, 0, 0);
      };
      const slot = () => container.querySelector<HTMLElement>(".vx-floating-nav__indicator-slot")!;
      await renderNav({ page: "home" });
      await settle();
      await renderNav({ page: "settings" });
      await settle();
      expect(slot().style.width).toBe("72px");

      // While travelling back toward home and widening settings near the right edge,
      // clamping with the animated width keeps the slider inside the bar without a jump.
      await renderNav({ page: "home" });
      await nextFrame();
      settingsRect = makeRect(380, 14, 120, 36);
      await renderNav({ page: "settings" });
      const widths: number[] = [];
      for (let i = 0; i < 12 && frames.size; i += 1) {
        const x = await nextFrame();
        const width = Number.parseFloat(slot().style.width);
        widths.push(width);
        expect(x + width).toBeLessThanOrEqual(500.01);
      }
      expect(widths.some((w) => w > 73 && w < 119), JSON.stringify(widths)).toBe(true);
      expect(await settle()).toBe(380);
      expect(slot().style.width).toBe("120px");
    });

    it.each([
      { reducedMotion: true, effects: "full" as const },
      { reducedMotion: false, effects: "lite" as const },
    ])("snaps width and height immediately in static motion (%j)", async (override) => {
      appearanceState.reducedMotion = override.reducedMotion;
      appearanceState.effects = override.effects;
      HTMLElement.prototype.getBoundingClientRect = function sizedRect() {
        if (this.classList?.contains("vx-floating-nav")) return makeRect(0, 8, 700, 48);
        if (this.dataset?.page === "home") return makeRect(20, 14, 72, 36);
        if (this.dataset?.page === "library") return makeRect(112, 11, 86, 42);
        return makeRect(0, 0, 0, 0);
      };
      const slot = () => container.querySelector<HTMLElement>(".vx-floating-nav__indicator-slot")!;
      await renderNav({ page: "home" });
      expect(slot().style.width).toBe("72px");
      expect(slot().style.height).toBe("36px");

      await renderNav({ page: "library" });
      expect(frames.size).toBe(0);
      expect(slot().style.width).toBe("86px");
      expect(slot().style.height).toBe("42px");
    });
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
