// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse, type AtRule, type Rule } from "postcss";
import { act, createElement, type MutableRefObject, type RefObject } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MOTION } from "../../design/motion";
import { computeTrailDots, LensTrail } from "./LensTrail";

let container: HTMLDivElement;
let root: Root;

function mockRect(element: Element, left: number, top: number, width: number, height: number) {
  Object.defineProperty(element, "getBoundingClientRect", {
    configurable: true,
    value: () => ({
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
    }),
  });
}

function buttonAt(left: number, top = 12, width = 80, height = 36): HTMLButtonElement {
  const button = document.createElement("button");
  mockRect(button, left, top, width, height);
  return button;
}

function navAt(left = 0, top = 8, width = 640, height = 48): HTMLElement {
  const nav = document.createElement("nav");
  mockRect(nav, left, top, width, height);
  return nav;
}

function stubMatchMedia(activeQueries: ReadonlySet<string>) {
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

describe("LensTrail", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    stubMatchMedia(new Set());
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("quantizes trail coordinates to 6px grid, pins same-row y, and caps count at 10", () => {
    expect(computeTrailDots({ x: Number.NaN, y: 10 }, { x: 200, y: 10 })).toEqual([]);
    expect(computeTrailDots({ x: 10, y: 10 }, { x: 20, y: 10 })).toEqual([]);

    const sameRowY30 = computeTrailDots({ x: 40, y: 30 }, { x: 480, y: 30 });
    expect(sameRowY30.length).toBeGreaterThanOrEqual(3);
    expect(sameRowY30.length).toBeLessThanOrEqual(MOTION.trailMaxDots);
    expect(sameRowY30.length).toBeLessThanOrEqual(10);
    sameRowY30.forEach((dot, index) => {
      expect(dot.x % 6).toBe(0);
      expect(dot.y % 6).toBe(0);
      expect(dot.delayMs).toBe(index * 10);
    });

    const railPinned = computeTrailDots({ x: 40, y: 43 }, { x: 480, y: 43 });
    expect(railPinned.length).toBeGreaterThanOrEqual(3);
    expect(railPinned.every((dot) => dot.y === 43 && dot.x % 6 === 0)).toBe(true);

    const diagonal = computeTrailDots({ x: 10, y: 10 }, { x: 250, y: 90 });
    expect(diagonal.length).toBeGreaterThanOrEqual(3);
    expect(diagonal.every((dot) => dot.x % 6 === 0 && dot.y % 6 === 0)).toBe(true);
  });

  it("computes local navRef coordinates, gates |Δindex| > 1, enforces 400ms cooldown, and clears at 360ms", async () => {
    vi.useFakeTimers();
    const navRef = { current: navAt(100, 10, 600, 48) } as RefObject<HTMLElement | null>;
    const map = new Map<string, HTMLButtonElement>([
      ["home", buttonAt(140)],
      ["library", buttonAt(240)],
      ["discover", buttonAt(340)],
      ["downloads", buttonAt(520)],
    ]);
    const itemRefs = { current: map } as MutableRefObject<Map<string, HTMLButtonElement>>;
    const orderedIds = ["home", "library", "discover", "downloads"];

    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "home", orderedIds, itemRefs, navRef, enabled: true }));
    });
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();

    // Adjacent 1-step navigation should not emit a trail.
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "library", orderedIds, itemRefs, navRef, enabled: true }));
    });
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();

    // Multi-item jump emits trail dots in local coordinates with y = navRect.height - 5 = 43.
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "downloads", orderedIds, itemRefs, navRef, enabled: true }));
    });
    const dotNodes = [...container.querySelectorAll<HTMLElement>(".vx-lens-trail__dot")];
    expect(dotNodes.length).toBeGreaterThan(0);
    expect(dotNodes.length).toBeLessThanOrEqual(10);
    for (const dot of dotNodes) {
      expect(dot.style.getPropertyValue("--trail-y")).toBe("43px");
      const x = Number.parseFloat(dot.style.getPropertyValue("--trail-x"));
      // Relative to navRect.left = 100: centers are at 180 and 460.
      expect(x).toBeGreaterThan(180);
      expect(x).toBeLessThan(460);
    }

    // Immediate jump back within 400ms cooldown does not re-burst.
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "home", orderedIds, itemRefs, navRef, enabled: true }));
    });
    expect(container.querySelectorAll(".vx-lens-trail__dot")).toHaveLength(dotNodes.length);

    // After 360ms from first burst (200 + 160 = 360), dots clear.
    await act(async () => {
      vi.advanceTimersByTime(160);
    });
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();

    // At 400ms+ elapsed since first burst, a new jump emits again.
    await act(async () => {
      vi.advanceTimersByTime(40);
    });
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "downloads", orderedIds, itemRefs, navRef, enabled: true }));
    });
    expect(container.querySelectorAll(".vx-lens-trail__dot").length).toBeGreaterThan(0);
  });

  it("clears active trail when disabled and suppresses coarse pointer, reduced motion, and forced colors", async () => {
    vi.useFakeTimers();
    const navRef = { current: navAt(0, 0, 600, 48) } as RefObject<HTMLElement | null>;
    const map = new Map<string, HTMLButtonElement>([
      ["home", buttonAt(40)],
      ["library", buttonAt(140)],
      ["downloads", buttonAt(420)],
    ]);
    const itemRefs = { current: map } as MutableRefObject<Map<string, HTMLButtonElement>>;
    const orderedIds = ["home", "library", "downloads"];

    // Active burst clears immediately if enabled switches to false.
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "home", orderedIds, itemRefs, navRef, enabled: true }));
    });
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "downloads", orderedIds, itemRefs, navRef, enabled: true }));
    });
    expect(container.querySelectorAll(".vx-lens-trail__dot").length).toBeGreaterThan(0);
    await act(async () => {
      root.render(createElement(LensTrail, { activeId: "downloads", orderedIds, itemRefs, navRef, enabled: false }));
    });
    expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();

    for (const query of ["(pointer: coarse)", "(prefers-reduced-motion: reduce)", "(forced-colors: active)"]) {
      vi.advanceTimersByTime(500);
      stubMatchMedia(new Set([query]));
      await act(async () => {
        root.render(createElement(LensTrail, { activeId: "home", orderedIds, itemRefs, navRef, enabled: true }));
      });
      await act(async () => {
        root.render(createElement(LensTrail, { activeId: "downloads", orderedIds, itemRefs, navRef, enabled: true }));
      });
      expect(container.querySelector(".vx-lens-trail-layer")).toBeNull();
    }
  });

  it("uses valid primitives/overrides CSS layers and absolute positioning", () => {
    const css = readFileSync("src/visual/lattice/lens-trail.css", "utf8");
    expect(css).not.toContain("@layer visual");
    expect(css).not.toContain('[data-motion="static"]');

    const rootCss = parse(css);
    const layers = new Set<string>();
    const layerDecls: Record<string, string> = {};
    const dotDecls: Record<string, string> = {};
    const slotZ: string[] = [];
    const groupZ: string[] = [];

    rootCss.walkAtRules("layer", (atRule: AtRule) => {
      layers.add(atRule.params.trim());
    });
    rootCss.walkRules((rule: Rule) => {
      if (rule.selectors.includes(".vx-lens-trail-layer")) {
        rule.walkDecls((decl) => { layerDecls[decl.prop] = decl.value; });
      }
      if (rule.selectors.includes(".vx-lens-trail__dot")) {
        rule.walkDecls((decl) => { dotDecls[decl.prop] = decl.value; });
      }
      if (rule.selectors.includes(".vx-floating-nav > .vx-floating-nav__indicator-slot")) {
        rule.walkDecls("z-index", (decl) => { slotZ.push(decl.value); });
      }
      if (rule.selectors.includes(".vx-floating-nav > .vx-floating-nav__group")) {
        rule.walkDecls("z-index", (decl) => { groupZ.push(decl.value); });
      }
    });

    expect([...layers].sort()).toEqual(["overrides", "primitives"]);
    expect(layerDecls.position).toBe("absolute");
    expect(layerDecls["z-index"]).toBe("0");
    expect(layerDecls["pointer-events"]).toBe("none");
    expect(dotDecls.position).toBe("absolute");
    expect(dotDecls["border-radius"]).toBe("0");
    expect(slotZ).toEqual(["1"]);
    expect(groupZ).toEqual(["2"]);
  });
});
